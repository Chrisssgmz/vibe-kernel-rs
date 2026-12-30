#![no_std]
#![no_main]

use core::panic::PanicInfo;
use rust_kernel::qemu::{QemuExitCode, exit_qemu};
use rust_kernel::{hlt_loop, serial_print, serial_println};

// SAFETY: `_start` is the unique freestanding entry point for the
// `should_panic` integration test binary expected by `bootloader 0.9`.
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    should_fail();
    serial_println!("[test did not panic]");
    exit_qemu(QemuExitCode::Failed);
    hlt_loop();
}

fn should_fail() {
    serial_print!("should_panic::should_fail...\t");
    assert_eq!(0, 1);
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    serial_println!("[ok]");
    exit_qemu(QemuExitCode::Success);
    hlt_loop();
}
