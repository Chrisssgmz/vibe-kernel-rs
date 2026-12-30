#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::allocator;
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::storage::BlockDevice;
use rust_kernel::storage::ata_pio::AtaPioDrive;
use rust_kernel::{hlt_loop, println, serial_println};
use x86_64::VirtAddr;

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
    println!("Rust Kernel booted (x86_64 bare-metal)");
    serial_println!("[kernel] Rust Kernel booted (x86_64 bare-metal)");

    rust_kernel::init();
    println!("CPU GDT/TSS, IDT, PIC 8259, PIT (100 Hz) & PS/2 Keyboard initialized");
    serial_println!("[kernel] CPU GDT/TSS, IDT, PIC 8259, PIT (100 Hz) & PS/2 Keyboard initialized");
    println!(
        "Ring 3 & Syscall ABI v{} (EFER/STAR/LSTAR/SFMASK) initialized",
        abi::ABI_VERSION
    );
    serial_println!(
        "[kernel] Ring 3 & Syscall ABI v{} (EFER/STAR/LSTAR/SFMASK) initialized",
        abi::ABI_VERSION
    );

    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    // SAFETY: `bootloader 0.9` (`map_physical_memory`) maps all physical
    // memory at `boot_info.physical_memory_offset`, and `memory::init` is
    // called exactly once during kernel startup.
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    // SAFETY: `boot_info.memory_map` is provided by the bootloader and all
    // `Usable` regions are free at startup.
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    let heap_check = Box::new(42u64);
    let mut vec_check = Vec::with_capacity(4);
    for i in 0..4u64 {
        vec_check.push(*heap_check + i);
    }
    assert_eq!(vec_check.len(), 4);

    println!("Memory (4-level paging, frame allocator & 100 KiB heap) initialized");
    serial_println!("[kernel] Memory (4-level paging, frame allocator & 100 KiB heap) initialized");

    match AtaPioDrive::probe_primary_master(true) {
        Ok(drive) => {
            println!(
                "Storage (ATA PIO '{}' {} sectors [RO] + VFS RamFs) initialized",
                drive.model(),
                drive.sector_count()
            );
            serial_println!(
                "[kernel] Storage (ATA PIO '{}' {} sectors [RO] + VFS RamFs) initialized",
                drive.model(),
                drive.sector_count()
            );
        }
        Err(err) => {
            println!("Storage (ATA PIO unavailable: {err:?}; VFS RamFs ready)");
            serial_println!("[kernel] Storage (ATA PIO unavailable: {err:?}; VFS RamFs ready)");
        }
    }

    #[cfg(test)]
    {
        test_main();
        hlt_loop();
    }

    #[cfg(not(test))]
    {
        use rust_kernel::keyboard;
        use rust_kernel::task::Task;
        use rust_kernel::task::executor::Executor;

        println!("Multitasking (async Executor, IRQ-decoupled PS/2 & timer futures) initialized");
        serial_println!(
            "[kernel] Multitasking (async Executor, IRQ-decoupled PS/2 & timer futures) initialized"
        );

        let mut executor = Executor::new();
        executor.spawn(Task::new(keyboard::print_keypresses()));
        executor.run();
    }
}

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("KERNEL PANIC: {info}");
    serial_println!("[kernel] PANIC: {info}");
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
