#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use abi::Errno;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::vfs::FileSystem;
use rust_kernel::{hlt_loop, keyboard, memory, pipe, process, test_panic_handler, vfs};

#[cfg(has_userland_hello)]
static HELLO_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/hello");
#[cfg(has_userland_sh)]
static SH_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/sh");
#[cfg(has_userland_upper)]
static UPPER_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/upper");

// SAFETY: `_start` is the unique freestanding entry point for the
// `preemptive_pipes` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    rust_kernel::init();

    // SAFETY: `boot_info` is supplied once by `bootloader 0.9` (`map_physical_memory`).
    let _ = unsafe { memory::init_kernel_memory(boot_info) };

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_pipe_unit_eof_and_broken_pipe() {
    let (reader, writer) = pipe::create_pipe();
    let mut buf = [0u8; 32];

    // Empty pipe with live writer returns WouldBlock
    assert_eq!(reader.read(&mut buf), Err(Errno::WouldBlock));

    // Write and read back
    assert_eq!(writer.write(b"rust-ipc-ok"), Ok(11));
    let n = reader.read(&mut buf).expect("pipe read failed");
    assert_eq!(&buf[..n], b"rust-ipc-ok");

    // Closing last writer produces EOF (Ok(0))
    drop(writer);
    assert_eq!(reader.read(&mut buf), Ok(0));

    // Closing last reader produces BrokenPipe on write
    let (reader2, writer2) = pipe::create_pipe();
    drop(reader2);
    assert_eq!(writer2.write(b"x"), Err(Errno::BrokenPipe));
}

#[test_case]
fn test_preemptive_pipeline_hello_to_upper() {
    #[cfg(not(all(has_userland_hello, has_userland_sh, has_userland_upper)))]
    panic!("userland ELFs not built; run `cd userland && cargo build --release` first");

    #[cfg(all(has_userland_hello, has_userland_sh, has_userland_upper))]
    {
        vfs::with_root_fs(|fs| {
            fs.create_dir("/bin").expect("create /bin failed");
            fs.create_dir("/etc").expect("create /etc failed");
            fs.create_dir("/tmp").expect("create /tmp failed");
            fs.create_file("/etc/motd").expect("create /etc/motd failed");
            fs.write("/etc/motd", 0, b"Preemptive Pipe Test\n")
                .expect("write /etc/motd failed");
            fs.create_file("/bin/hello")
                .expect("create /bin/hello failed");
            fs.write("/bin/hello", 0, HELLO_ELF)
                .expect("write /bin/hello failed");
            fs.create_file("/bin/upper")
                .expect("create /bin/upper failed");
            fs.write("/bin/upper", 0, UPPER_ELF)
                .expect("write /bin/upper failed");
            fs.create_file("/bin/sh").expect("create /bin/sh failed");
            fs.write("/bin/sh", 0, SH_ELF)
                .expect("write /bin/sh failed");
        });

        let script = b"/bin/hello | /bin/upper\nexit 0\n";
        for &b in script {
            keyboard::push_stdin_byte(b);
        }

        let pid = process::spawn_from_vfs("/bin/sh").expect("spawn /bin/sh failed");
        assert_eq!(process::wait_pid(pid), Ok(0));
        assert!(!process::has_ready_processes());
    }
}
