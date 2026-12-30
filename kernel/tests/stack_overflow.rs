#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

use core::panic::PanicInfo;
use rust_kernel::qemu::{QemuExitCode, exit_qemu};
use rust_kernel::{gdt, hlt_loop, serial_print, serial_println};
use spin::Lazy;
use volatile::Volatile;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame};

static TEST_IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    // SAFETY: `gdt::DOUBLE_FAULT_IST_INDEX` (0) points to a valid, 16-byte
    // aligned 20 KiB IST stack configured by `gdt::init()` before this IDT is
    // loaded.
    unsafe {
        idt.double_fault
            .set_handler_fn(test_double_fault_handler)
            .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
    }
    idt
});

fn init_test_idt() {
    TEST_IDT.load();
}

// SAFETY: `_start` is the unique freestanding entry point for the
// `stack_overflow` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    serial_print!("stack_overflow::stack_overflow...\t");

    gdt::init();
    init_test_idt();

    stack_overflow();

    panic!("Execution continued after stack overflow");
}

#[allow(unconditional_recursion)]
fn stack_overflow() {
    stack_overflow();
    let dummy = Volatile::new(0u64);
    let _ = dummy.read();
}

extern "x86-interrupt" fn test_double_fault_handler(
    _stack_frame: InterruptStackFrame,
    _error_code: u64,
) -> ! {
    serial_println!("[ok]");
    exit_qemu(QemuExitCode::Success);
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    rust_kernel::test_panic_handler(info)
}
