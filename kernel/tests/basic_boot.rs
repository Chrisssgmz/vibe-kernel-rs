#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

use core::panic::PanicInfo;
use rust_kernel::{hlt_loop, println, test_panic_handler};

// SAFETY: `_start` is the unique freestanding entry point for the `basic_boot`
// integration test binary expected by `bootloader 0.9`. It diverges (`!`).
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
fn test_println() {
    println!("test_println output");
}
