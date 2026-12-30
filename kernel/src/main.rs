#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::memory;
use rust_kernel::storage::BlockDevice;
use rust_kernel::storage::ata_pio::AtaPioDrive;
use rust_kernel::{hlt_loop, kprintln};

#[cfg(all(not(test), has_userland_init))]
static INIT_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/init");
#[cfg(all(not(test), has_userland_hello))]
static HELLO_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/hello");
#[cfg(all(not(test), has_userland_sh))]
static SH_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/sh");
#[cfg(all(not(test), has_userland_upper))]
static UPPER_ELF: &[u8] = include_bytes!("../../userland/target/x86_64-userland/release/upper");

// SAFETY: `_start` is the unique freestanding entry point expected by
// `bootloader 0.9` and the linker. Under the x86_64 System V C ABI, the
// bootloader passes a valid `&'static BootInfo` pointer in `RDI`. Using an
// explicit `#[unsafe(no_mangle)]` entry avoids `bootloader::entry_point!`,
// whose `#[export_name]` expansion is rejected in Rust Edition 2024.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    kprintln!("Rust Kernel booted (x86_64 bare-metal)");

    rust_kernel::init();
    kprintln!("CPU GDT/TSS, IDT, PIC 8259, PIT (100 Hz) & PS/2 Keyboard initialized");
    kprintln!(
        "Ring 3 & Syscall ABI v{} (EFER/STAR/LSTAR/SFMASK) initialized",
        abi::ABI_VERSION
    );

    // SAFETY: `boot_info` is supplied once by `bootloader 0.9` (`map_physical_memory`).
    let _ = unsafe { memory::init_kernel_memory(boot_info) };
    kprintln!("Memory (4-level paging, frame allocator & 512 KiB heap) initialized");

    match AtaPioDrive::probe_primary_master(true) {
        Ok(drive) => {
            kprintln!(
                "Storage (ATA PIO '{}' {} sectors [RO] + VFS RamFs) initialized",
                drive.model(),
                drive.sector_count()
            );
        }
        Err(err) => {
            kprintln!("Storage (ATA PIO master unavailable: {err:?}; VFS RamFs ready)");
        }
    }

    if let Ok(slave) = AtaPioDrive::probe_primary_slave(false) {
        let sectors = slave.sector_count();
        match rust_kernel::vfs::diskfs::DiskFs::mount_or_format(slave) {
            Ok(disk_fs) => {
                rust_kernel::vfs::mount_disk_fs(disk_fs);
                kprintln!(
                    "Persistent disk mounted at /disk (RUSTFS01, {sectors} sectors [RW])"
                );
            }
            Err(err) => {
                kprintln!("Persistent disk mount failed: {err:?}");
            }
        }
    }

    #[cfg(test)]
    {
        test_main();
        hlt_loop();
    }

    #[cfg(not(test))]
    {
        #[cfg(has_userland_init)]
        {
            use rust_kernel::vfs::FileSystem;
            use rust_kernel::{process, vfs};

            vfs::with_root_fs(|fs| {
                fs.create_dir("/bin").expect("create /bin failed");
                fs.create_dir("/etc").expect("create /etc failed");
                fs.create_dir("/tmp").expect("create /tmp failed");

                fs.create_file("/etc/motd").expect("create /etc/motd failed");
                fs.write("/etc/motd", 0, b"Welcome to Rust OS (ABI v4)\n")
                    .expect("write /etc/motd failed");

                fs.create_file("/bin/init").expect("create /bin/init failed");
                fs.write("/bin/init", 0, INIT_ELF)
                    .expect("write /bin/init failed");

                #[cfg(has_userland_hello)]
                {
                    fs.create_file("/bin/hello")
                        .expect("create /bin/hello failed");
                    fs.write("/bin/hello", 0, HELLO_ELF)
                        .expect("write /bin/hello failed");
                }

                #[cfg(has_userland_sh)]
                {
                    fs.create_file("/bin/sh").expect("create /bin/sh failed");
                    fs.write("/bin/sh", 0, SH_ELF)
                        .expect("write /bin/sh failed");
                }

                #[cfg(has_userland_upper)]
                {
                    fs.create_file("/bin/upper")
                        .expect("create /bin/upper failed");
                    fs.write("/bin/upper", 0, UPPER_ELF)
                        .expect("write /bin/upper failed");
                }
            });

            kprintln!("Spawning /bin/init ({} bytes) in isolated CR3...", INIT_ELF.len());
            let pid = process::spawn_from_vfs("/bin/init").expect("failed to spawn /bin/init");
            let exit_code = process::wait_pid(pid).expect("wait_pid(/bin/init) failed");
            kprintln!("/bin/init (pid={}) exited with code {exit_code}", pid.0);

            #[cfg(has_userland_sh)]
            if exit_code == 0 {
                kprintln!("Spawning /bin/sh ({} bytes) in isolated CR3...", SH_ELF.len());
                let sh_pid = process::spawn_from_vfs("/bin/sh").expect("failed to spawn /bin/sh");
                let sh_code = process::wait_pid(sh_pid).expect("wait_pid(/bin/sh) failed");
                kprintln!("/bin/sh (pid={}) exited with code {sh_code}", sh_pid.0);
                kprintln!("System shutting down...");
                rust_kernel::qemu::power_off();
            }
        }

        use rust_kernel::keyboard;
        use rust_kernel::task::Task;
        use rust_kernel::task::executor::Executor;

        kprintln!("Multitasking (async Executor, IRQ-decoupled PS/2 & timer futures) initialized");

        let mut executor = Executor::new();
        executor.spawn(Task::new(keyboard::print_keypresses()));
        executor.run();
    }
}

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    kprintln!("PANIC: {info}");
    hlt_loop();
}

#[cfg(test)]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    rust_kernel::test_panic_handler(info)
}

#[test_case]
fn trivial_assertion() {
    assert_eq!(rust_kernel::vga_buffer::BUFFER_WIDTH, 80);
    assert_eq!(rust_kernel::vga_buffer::BUFFER_HEIGHT, 25);
}
