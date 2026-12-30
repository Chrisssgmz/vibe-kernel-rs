#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

use core::panic::PanicInfo;
use rust_kernel::interrupts::{InterruptIndex, set_irq_mask};
use rust_kernel::{hlt_loop, test_panic_handler, timer};

// SAFETY: `_start` is the unique freestanding entry point for the
// `hardware_interrupts` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    rust_kernel::init();
    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_pit_ticks_advance() {
    let start = timer::ticks();
    while timer::ticks() < start + 3 {
        x86_64::instructions::hlt();
    }
    assert!(timer::ticks() >= start + 3);
}

#[test_case]
fn test_timer_irq_mask_and_unmask() {
    set_irq_mask(InterruptIndex::Timer, true);
    let frozen = timer::ticks();

    // Busy-wait briefly while IRQ 0 is masked (avoid `hlt` with IRQs silenced).
    for _ in 0..500_000 {
        core::hint::spin_loop();
    }
    assert_eq!(timer::ticks(), frozen);

    set_irq_mask(InterruptIndex::Timer, false);
    while timer::ticks() <= frozen {
        x86_64::instructions::hlt();
    }
    assert!(timer::ticks() > frozen);
}
