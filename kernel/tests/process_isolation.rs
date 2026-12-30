#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use abi::Errno;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::memory::{self, GlobalFrameAllocator};
use rust_kernel::process::Pid;
use rust_kernel::syscall::validate_user_buffer_mut;
use rust_kernel::usermode::USER_REGION_BASE;
use rust_kernel::vfs::FileSystem;
use rust_kernel::{hlt_loop, keyboard, process, test_panic_handler, vfs};
use x86_64::VirtAddr;
use x86_64::structures::paging::{Page, Size4KiB};

#[cfg(has_userland_init)]
static INIT_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/init");
#[cfg(has_userland_hello)]
static HELLO_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/hello");

// SAFETY: `_start` is the unique freestanding entry point for the
// `process_isolation` integration test binary expected by `bootloader 0.9`.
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
fn test_rodata_write_rejected_and_rw_accepted() {
    // SAFETY: `init_kernel_memory` completed; allocates an isolated L4 frame.
    let isolated_l4 = unsafe { memory::create_user_address_space() }
        .expect("create_user_address_space failed");
    assert_ne!(isolated_l4, memory::kernel_l4_frame());

    let ro_addr = VirtAddr::new(USER_REGION_BASE);
    let rw_addr = VirtAddr::new(USER_REGION_BASE + 0x1000);
    let ro_page = Page::<Size4KiB>::containing_address(ro_addr);
    let rw_page = Page::<Size4KiB>::containing_address(rw_addr);

    // SAFETY: `isolated_l4` is exclusively owned by this test and `PML4[1]` is empty.
    unsafe {
        let mut mapper = memory::mapper_for_l4(isolated_l4);
        let mut alloc = GlobalFrameAllocator;
        memory::map_user_page_with_flags(&mut mapper, &mut alloc, ro_page, false, false)
            .expect("failed to map RO user page");
        memory::map_user_page_with_flags(&mut mapper, &mut alloc, rw_page, true, false)
            .expect("failed to map RW user page");
        memory::switch_address_space(isolated_l4);
    }

    assert!(memory::is_user_readable(ro_addr, 64));
    assert!(!memory::is_user_writable(ro_addr, 64));
    assert_eq!(
        validate_user_buffer_mut(ro_addr.as_u64(), 64),
        Err(Errno::BadAddress)
    );

    assert!(memory::is_user_readable(rw_addr, 64));
    assert!(memory::is_user_writable(rw_addr, 64));
    assert!(validate_user_buffer_mut(rw_addr.as_u64(), 64).is_ok());

    // SAFETY: Restores the master kernel L4 table before leaving the test.
    unsafe {
        memory::switch_address_space(memory::kernel_l4_frame());
    }
}

#[test_case]
fn test_cr3_isolation_spawn_vfs_brk_and_stdin() {
    #[cfg(not(all(has_userland_init, has_userland_hello)))]
    panic!("userland ELFs not built; run `cd userland && cargo build --release` first");

    #[cfg(all(has_userland_init, has_userland_hello))]
    {
        vfs::with_root_fs(|fs| {
            fs.create_dir("/bin").expect("create /bin failed");
            fs.create_dir("/etc").expect("create /etc failed");
            fs.create_dir("/tmp").expect("create /tmp failed");
            fs.create_file("/etc/motd").expect("create /etc/motd failed");
            fs.write("/etc/motd", 0, b"Rust OS isolation test\n")
                .expect("write /etc/motd failed");
            fs.create_file("/bin/init").expect("create /bin/init failed");
            fs.write("/bin/init", 0, INIT_ELF)
                .expect("write /bin/init failed");
            fs.create_file("/bin/hello")
                .expect("create /bin/hello failed");
            fs.write("/bin/hello", 0, HELLO_ELF)
                .expect("write /bin/hello failed");
        });

        // Pre-seed FD_STDIN queue so `/bin/init`'s `sys_read(FD_STDIN)` drains it
        keyboard::push_stdin_byte(b'o');
        keyboard::push_stdin_byte(b'k');

        let pid = process::spawn_from_vfs("/bin/init").expect("spawn /bin/init failed");
        assert_eq!(pid, Pid(1));
        assert_eq!(process::wait_pid(pid), Ok(0));
        // Second reap must report NotFound
        assert_eq!(process::wait_pid(pid), Err(Errno::NotFound));

        // Confirm Ring 3 `sys_read(FD_STDIN)` consumed the queued bytes
        assert_eq!(keyboard::try_pop_stdin_byte(), None);

        // Confirm VFS persistence from Ring 3 `open(O_CREATE)` + `write`
        let mut buf = [0u8; 64];
        let n = vfs::with_root_fs(|fs| fs.read("/tmp/init.txt", 0, &mut buf))
            .expect("read /tmp/init.txt failed");
        assert_eq!(&buf[..n], b"hello from init via ABI v2");

        // Confirm missing binary returns Errno::NotFound
        assert_eq!(
            process::spawn_from_vfs("/bin/nonexistent"),
            Err(Errno::NotFound)
        );
    }
}
