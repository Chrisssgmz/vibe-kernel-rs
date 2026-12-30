#![no_std]
#![no_main]

use libos::{BrkBuffer, O_RDONLY, close, entry, getpid, open, println, read};

entry!(main);

const EXPECTED_HEAP_BASE: u64 = 0x0000_0080_0040_0000;
const CHILD_SENTINEL: u64 = 0xDEAD_BEEF_0000_0002;

fn main() -> u64 {
    let pid = getpid();
    println!("[hello] child process started (pid={pid})");

    // 1. Read /etc/motd via VFS syscalls
    let fd = match open("/etc/motd", O_RDONLY) {
        Ok(fd) => fd,
        Err(err) => {
            println!("[hello] open(/etc/motd) failed: {err:?}");
            return 10;
        }
    };
    let mut motd_buf = [0u8; 128];
    let n = match read(fd, &mut motd_buf) {
        Ok(n) => n,
        Err(err) => {
            println!("[hello] read(/etc/motd) failed: {err:?}");
            return 11;
        }
    };
    if let Err(err) = close(fd) {
        println!("[hello] close(/etc/motd) failed: {err:?}");
        return 12;
    }
    if let Ok(text) = core::str::from_utf8(&motd_buf[..n]) {
        println!("[hello] /etc/motd: {}", text.trim());
    }

    // 2. Allocate private heap at the exact same virtual address as /bin/init
    //    and write a distinct sentinel to prove CR3 isolation.
    let mut heap = match BrkBuffer::alloc(64) {
        Ok(buf) => buf,
        Err(err) => {
            println!("[hello] brk alloc failed: {err:?}");
            return 13;
        }
    };
    if heap.addr() != EXPECTED_HEAP_BASE {
        println!(
            "[hello] unexpected brk base: {:#x} != {:#x}",
            heap.addr(),
            EXPECTED_HEAP_BASE
        );
        return 14;
    }
    heap.as_mut_slice()[..8].copy_from_slice(&CHILD_SENTINEL.to_le_bytes());

    let mut check = [0u8; 8];
    check.copy_from_slice(&heap.as_slice()[..8]);
    if u64::from_le_bytes(check) != CHILD_SENTINEL {
        println!("[hello] brk sentinel readback mismatch");
        return 15;
    }

    println!(
        "[hello] private brk @ {:#x} verified (pid={pid}), exiting with code 7",
        heap.addr()
    );
    7
}
