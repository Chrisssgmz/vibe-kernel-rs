#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use abi::Errno;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::vfs::{FileSystem, VfsError};
use rust_kernel::{hlt_loop, keyboard, memory, process, test_panic_handler, vfs, vga_buffer};
use x86_64::instructions::interrupts;

#[cfg(has_userland_hello)]
static HELLO_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/hello");
#[cfg(has_userland_sh)]
static SH_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/sh");

// SAFETY: `_start` is the unique freestanding entry point for the
// `shell_tty` integration test binary expected by `bootloader 0.9`.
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
fn test_vga_tty_backspace_and_clear() {
    interrupts::without_interrupts(|| {
        let mut writer = vga_buffer::WRITER.lock();
        writer.write_string("ab\x08 \x08c\n");
        writer.write_string("\x0c");
    });
}

#[test_case]
fn test_vfs_truncate_and_abi_v3_dir_ops() {
    process::create_dir("/v3dir").expect("create_dir failed");
    assert_eq!(process::create_dir("/v3dir"), Err(Errno::AlreadyExists));

    vfs::with_root_fs(|fs| {
        fs.create_file("/v3dir/file.txt").expect("create_file failed");
        fs.write("/v3dir/file.txt", 0, b"1234567890")
            .expect("write failed");
        assert_eq!(fs.truncate("/v3dir"), Err(VfsError::IsDirectory));
        fs.truncate("/v3dir/file.txt").expect("truncate failed");
        assert_eq!(fs.stat("/v3dir/file.txt").unwrap().size, 0);
    });

    let mut list_buf = [0u8; 64];
    let n = process::list_dir("/v3dir", &mut list_buf).expect("list_dir failed");
    assert_eq!(&list_buf[..n], b"file.txt\n");

    // Non-empty directory cannot be unlinked
    assert_eq!(process::unlink("/v3dir"), Err(Errno::InvalidArgument));
    process::unlink("/v3dir/file.txt").expect("unlink file failed");
    process::unlink("/v3dir").expect("unlink dir failed");
}

#[test_case]
fn test_shell_interactive_session_in_ring3() {
    #[cfg(not(all(has_userland_hello, has_userland_sh)))]
    panic!("userland ELFs not built; run `cd userland && cargo build --release` first");

    #[cfg(all(has_userland_hello, has_userland_sh))]
    {
        vfs::with_root_fs(|fs| {
            fs.create_dir("/bin").expect("create /bin failed");
            fs.create_dir("/etc").expect("create /etc failed");
            fs.create_dir("/tmp").expect("create /tmp failed");
            fs.create_file("/etc/motd").expect("create /etc/motd failed");
            fs.write("/etc/motd", 0, b"Rust OS Shell Test\n")
                .expect("write /etc/motd failed");
            fs.create_file("/bin/hello")
                .expect("create /bin/hello failed");
            fs.write("/bin/hello", 0, HELLO_ELF)
                .expect("write /bin/hello failed");
            fs.create_file("/bin/sh").expect("create /bin/sh failed");
            fs.write("/bin/sh", 0, SH_ELF)
                .expect("write /bin/sh failed");
        });

        let script = concat!(
            "ecxh\x08\x08ho ok\n",
            "mkdir /tmp/d\n",
            "write /tmp/d/f first_longer\n",
            "write /tmp/d/f ok\n",
            "cat /tmp/d/f\n",
            "ls /tmp/d\n",
            "rm /tmp/d/f\n",
            "rm /tmp/d\n",
            "write /tmp/ok done\n",
            "/bin/hello\n",
            "exit 42\n",
        );
        assert!(script.len() < 256);
        for &b in script.as_bytes() {
            keyboard::push_stdin_byte(b);
        }

        let pid = process::spawn_from_vfs("/bin/sh").expect("spawn /bin/sh failed");
        assert_eq!(process::wait_pid(pid), Ok(42));

        // Verify directory cleanup and truncated/created file state in ROOT_FS
        vfs::with_root_fs(|fs| {
            assert_eq!(fs.stat("/tmp/d"), Err(VfsError::NotFound));
            let mut out = [0u8; 32];
            let n = fs.read("/tmp/ok", 0, &mut out).expect("read /tmp/ok failed");
            assert_eq!(&out[..n], b"done");
        });
    }
}
