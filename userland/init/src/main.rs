#![no_std]
#![no_main]

use libos::{
    ABI_VERSION, BrkBuffer, Errno, FD_STDIN, O_CREATE, O_RDONLY, O_RDWR, abi_version, clock_ticks,
    close, entry, getpid, open, println, read, spawn, waitpid, write,
};

entry!(main);

const EXPECTED_HEAP_BASE: u64 = 0x0000_0080_0040_0000;
const PARENT_SENTINEL: u64 = 0xCAFE_BABE_1234_5678;
const TEST_PAYLOAD: &[u8] = b"hello from init via ABI v2";

fn main() -> u64 {
    let ver = abi_version();
    let ticks = clock_ticks();
    let pid = getpid();
    println!("[init] Ring 3 userland started (pid={pid}, ABI v{ver}, ticks={ticks})");

    if ver != ABI_VERSION {
        println!("[init] ABI mismatch: expected v{ABI_VERSION}, got v{ver}");
        return 2;
    }
    if pid != 1 {
        println!("[init] expected pid=1, got pid={pid}");
        return 3;
    }

    // 1. Test VFS syscalls: open(O_CREATE) -> write -> close -> reopen -> read -> verify
    let fd = match open("/tmp/init.txt", O_RDWR | O_CREATE) {
        Ok(fd) => fd,
        Err(err) => {
            println!("[init] open(/tmp/init.txt, O_CREATE) failed: {err:?}");
            return 4;
        }
    };
    match write(fd, TEST_PAYLOAD) {
        Ok(n) if n == TEST_PAYLOAD.len() => {}
        other => {
            println!("[init] write(/tmp/init.txt) unexpected result: {other:?}");
            return 5;
        }
    }
    if let Err(err) = close(fd) {
        println!("[init] close(/tmp/init.txt) failed: {err:?}");
        return 6;
    }

    let fd = match open("/tmp/init.txt", O_RDONLY) {
        Ok(fd) => fd,
        Err(err) => {
            println!("[init] reopen(/tmp/init.txt) failed: {err:?}");
            return 7;
        }
    };
    let mut read_buf = [0u8; 64];
    let n = match read(fd, &mut read_buf) {
        Ok(n) => n,
        Err(err) => {
            println!("[init] read(/tmp/init.txt) failed: {err:?}");
            return 8;
        }
    };
    if let Err(err) = close(fd) {
        println!("[init] close after read failed: {err:?}");
        return 9;
    }
    if &read_buf[..n] != TEST_PAYLOAD {
        println!("[init] VFS readback mismatch");
        return 10;
    }
    println!("[init] VFS /tmp/init.txt write/read/close verified ({n} bytes)");

    // 2. Allocate private heap via sys_brk and store parent sentinel
    let mut heap = match BrkBuffer::alloc(64) {
        Ok(buf) => buf,
        Err(err) => {
            println!("[init] brk alloc failed: {err:?}");
            return 11;
        }
    };
    if heap.addr() != EXPECTED_HEAP_BASE {
        println!(
            "[init] unexpected brk base: {:#x} != {:#x}",
            heap.addr(),
            EXPECTED_HEAP_BASE
        );
        return 12;
    }
    heap.as_mut_slice()[..8].copy_from_slice(&PARENT_SENTINEL.to_le_bytes());

    // 3. Spawn /bin/hello (which writes a DIFFERENT sentinel at the SAME virtual address)
    let child_pid = match spawn("/bin/hello") {
        Ok(pid) => pid,
        Err(err) => {
            println!("[init] spawn(/bin/hello) failed: {err:?}");
            return 13;
        }
    };
    let child_code = match waitpid(child_pid) {
        Ok(code) => code,
        Err(err) => {
            println!("[init] waitpid({child_pid}) failed: {err:?}");
            return 14;
        }
    };
    if child_pid <= 1 || child_code != 7 {
        println!("[init] unexpected child result: pid={child_pid}, code={child_code}");
        return 15;
    }

    // 4. Verify non-blocking FD_STDIN read path (consumes queued bytes or returns WouldBlock)
    let mut stdin_buf = [0u8; 8];
    match read(FD_STDIN, &mut stdin_buf) {
        Ok(_) | Err(Errno::WouldBlock) => {}
        Err(err) => {
            println!("[init] read(FD_STDIN) unexpected error: {err:?}");
            return 17;
        }
    }

    // 5. Verify parent sentinel at 0x80_0040_0000 is untouched after child ran
    let mut verify = [0u8; 8];
    verify.copy_from_slice(&heap.as_slice()[..8]);
    let observed = u64::from_le_bytes(verify);
    if observed != PARENT_SENTINEL {
        println!(
            "[init] CR3 ISOLATION FAILURE: expected {PARENT_SENTINEL:#x}, got {observed:#x}"
        );
        return 16;
    }

    println!(
        "[init] CR3 isolation verified (child pid={child_pid} exited {child_code}, brk sentinel intact), exiting with code 0"
    );
    0
}
