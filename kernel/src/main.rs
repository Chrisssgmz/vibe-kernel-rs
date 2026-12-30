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
    #[allow(unused_variables, unused_mut)]
    let (mut mapper, mut frame_allocator) = unsafe { memory::init_kernel_memory(boot_info) };
    kprintln!("Memory (4-level paging, frame allocator & 100 KiB heap) initialized");

    match AtaPioDrive::probe_primary_master(true) {
        Ok(drive) => {
            kprintln!(
                "Storage (ATA PIO '{}' {} sectors [RO] + VFS RamFs) initialized",
                drive.model(),
                drive.sector_count()
            );
        }
        Err(err) => {
            kprintln!("Storage (ATA PIO unavailable: {err:?}; VFS RamFs ready)");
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
            extern crate alloc;
            use alloc::vec;
            use rust_kernel::vfs::FileSystem;
            use rust_kernel::vfs::ramfs::RamFs;
            use rust_kernel::{elf, usermode};

            let mut fs = RamFs::new();
            fs.create_dir("/bin").expect("create /bin failed");
            fs.create_file("/bin/init").expect("create /bin/init failed");
            fs.write("/bin/init", 0, INIT_ELF)
                .expect("write /bin/init failed");

            let meta = fs.stat("/bin/init").expect("stat /bin/init failed");
            let mut elf_buf = vec![0u8; meta.size];
            let read_len = fs
                .read("/bin/init", 0, &mut elf_buf)
                .expect("read /bin/init failed");
            assert_eq!(read_len, meta.size);

            kprintln!("Loading /bin/init ({read_len} bytes) into Ring 3...");
            // SAFETY: `mapper` and `frame_allocator` are initialized and
            // `/bin/init` is loaded once into an unused user-space region.
            let loaded = unsafe { elf::load_elf(&elf_buf, &mut mapper, &mut frame_allocator) }
                .expect("failed to load /bin/init ELF");
            // SAFETY: `loaded` points to the validated Ring 3 ELF entry and
            // 16-byte aligned guarded user stack.
            let exit_code = unsafe { usermode::enter_user_mode(loaded.entry, loaded.stack_top) };
            kprintln!("/bin/init exited with code {exit_code}");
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
