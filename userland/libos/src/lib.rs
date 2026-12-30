#![no_std]

use core::fmt;
use core::panic::PanicInfo;

pub use abi::{ABI_VERSION, Errno, FD_STDERR, FD_STDOUT, SyscallNumber, decode_syscall_ret};

mod syscall;

/// Terminates the current Ring 3 program with `code`.
pub fn exit(code: u64) -> ! {
    syscall::syscall1_noreturn(SyscallNumber::Exit, code)
}

/// Writes `buf` to file descriptor `fd` (`FD_STDOUT` or `FD_STDERR`).
pub fn write(fd: u64, buf: &[u8]) -> Result<usize, Errno> {
    let raw = syscall::syscall3(
        SyscallNumber::Write,
        fd,
        buf.as_ptr() as u64,
        buf.len() as u64,
    );
    decode_syscall_ret(raw).map(|n| n as usize)
}

/// Returns the kernel PIT tick counter (`100 Hz`).
pub fn clock_ticks() -> u64 {
    syscall::syscall0(SyscallNumber::ClockTicks)
}

/// Returns the active kernel syscall ABI version.
pub fn abi_version() -> u32 {
    syscall::syscall0(SyscallNumber::GetAbiVersion) as u32
}

pub struct Stdout;

impl fmt::Write for Stdout {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write(FD_STDOUT, s.as_bytes()).map(|_| ()).map_err(|_| fmt::Error)
    }
}

pub struct Stderr;

impl fmt::Write for Stderr {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write(FD_STDERR, s.as_bytes()).map(|_| ()).map_err(|_| fmt::Error)
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments<'_>) {
    use core::fmt::Write;
    let _ = Stdout.write_fmt(args);
}

#[doc(hidden)]
pub fn _eprint(args: fmt::Arguments<'_>) {
    use core::fmt::Write;
    let _ = Stderr.write_fmt(args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}

#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => ($crate::_eprint(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! eprintln {
    () => ($crate::eprint!("\n"));
    ($($arg:tt)*) => ($crate::eprint!("{}\n", format_args!($($arg)*)));
}

/// Defines the Ring 3 `_start` entry point wrapping `fn main() -> u64`.
#[macro_export]
macro_rules! entry {
    ($path:path) => {
        // SAFETY: `_start` is the unique ELF64 entry point declared in
        // `userland/linker.ld` and invoked by the kernel in Ring 3.
        #[unsafe(no_mangle)]
        pub extern "C" fn _start() -> ! {
            let main_fn: fn() -> u64 = $path;
            let exit_code = main_fn();
            $crate::exit(exit_code);
        }
    };
}

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    eprintln!("[userland] PANIC: {info}");
    exit(1);
}
