#![no_std]
#![cfg_attr(test, no_main)]
#![feature(abi_x86_interrupt)]
#![feature(custom_test_frameworks)]
#![test_runner(crate::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use core::panic::PanicInfo;

pub mod allocator;
pub mod elf;
pub mod gdt;
pub mod interrupts;
pub mod keyboard;
pub mod memory;
pub mod pipe;
pub mod process;
pub mod qemu;
pub mod serial;
pub mod storage;
pub mod syscall;
pub mod task;
pub mod timer;
pub mod usermode;
pub mod vfs;
pub mod vga_buffer;

/// Prints a line to both VGA text output and COM1 serial (`[kernel] ` prefix).
#[macro_export]
macro_rules! kprintln {
    ($($arg:tt)*) => {{
        $crate::println!($($arg)*);
        $crate::serial_println!("[kernel] {}", format_args!($($arg)*));
    }};
}

pub fn init() {
    gdt::init();
    interrupts::init_idt();
    timer::init();
    interrupts::init_pics();
    syscall::init();
    x86_64::instructions::interrupts::enable();
}

pub trait Testable {
    fn run(&self);
}

impl<T> Testable for T
where
    T: Fn(),
{
    fn run(&self) {
        serial_print!("{}...\t", core::any::type_name::<T>());
        self();
        serial_println!("[ok]");
    }
}

pub fn test_runner(tests: &[&dyn Testable]) {
    serial_println!("Running {} tests", tests.len());
    for test in tests {
        test.run();
    }
    qemu::exit_qemu(qemu::QemuExitCode::Success);
}

pub fn test_panic_handler(info: &PanicInfo) -> ! {
    serial_println!("[failed]\n");
    serial_println!("Error: {info}\n");
    qemu::exit_qemu(qemu::QemuExitCode::Failed);
    hlt_loop();
}

pub fn hlt_loop() -> ! {
    loop {
        x86_64::instructions::hlt();
    }
}

#[cfg(test)]
// SAFETY: `_start` is the unique freestanding entry point expected by
// `bootloader 0.9` for the library test binary. It has the C ABI and never
// returns (`!`).
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    init();
    test_main();
    hlt_loop();
}

#[cfg(test)]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}
