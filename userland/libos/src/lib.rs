#![no_std]

use core::fmt;
use core::panic::PanicInfo;

pub use abi::{
    ABI_VERSION, Errno, FD_INHERIT, FD_STDERR, FD_STDIN, FD_STDOUT, O_CREATE, O_RDONLY, O_RDWR,
    O_TRUNC, O_WRONLY, SyscallNumber, decode_syscall_ret,
};

mod syscall;

/// Terminates the current Ring 3 program with `code`.
pub fn exit(code: u64) -> ! {
    syscall::syscall1_noreturn(SyscallNumber::Exit, code)
}

/// Writes `buf` to file descriptor `fd` (`FD_STDOUT`, `FD_STDERR`, or open VFS file).
pub fn write(fd: u64, buf: &[u8]) -> Result<usize, Errno> {
    let raw = syscall::syscall3(
        SyscallNumber::Write,
        fd,
        buf.as_ptr() as u64,
        buf.len() as u64,
    );
    decode_syscall_ret(raw).map(|n| n as usize)
}

/// Reads up to `buf.len()` bytes from `fd` (`FD_STDIN` or open VFS file).
pub fn read(fd: u64, buf: &mut [u8]) -> Result<usize, Errno> {
    let raw = syscall::syscall3(
        SyscallNumber::Read,
        fd,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
    );
    decode_syscall_ret(raw).map(|n| n as usize)
}

/// Opens a file in the kernel VFS and returns its file descriptor.
pub fn open(path: &str, flags: u64) -> Result<u64, Errno> {
    let raw = syscall::syscall3(
        SyscallNumber::Open,
        path.as_ptr() as u64,
        path.len() as u64,
        flags,
    );
    decode_syscall_ret(raw)
}

/// Closes a previously opened file descriptor.
pub fn close(fd: u64) -> Result<(), Errno> {
    let raw = syscall::syscall1(SyscallNumber::Close, fd);
    decode_syscall_ret(raw).map(|_| ())
}

/// Returns the PID of the current Ring 3 process.
pub fn getpid() -> u64 {
    syscall::syscall0(SyscallNumber::GetPid)
}

/// Queries (`addr == 0`) or adjusts the process program break (`sys_brk`).
pub fn brk(addr: u64) -> Result<u64, Errno> {
    let raw = syscall::syscall1(SyscallNumber::Brk, addr);
    decode_syscall_ret(raw)
}

/// Spawns a child ELF process from the VFS at `path` and returns its PID.
pub fn spawn(path: &str) -> Result<u64, Errno> {
    let raw = syscall::syscall2(SyscallNumber::Spawn, path.as_ptr() as u64, path.len() as u64);
    decode_syscall_ret(raw)
}

/// Spawns a child ELF process concurrently on the kernel's preemptive run queue,
/// optionally redirecting its `FD_STDIN`/`FD_STDOUT` from the caller's FDs
/// (pass [`FD_INHERIT`] to keep defaults).
pub fn spawn_async(path: &str, stdin_fd: u64, stdout_fd: u64) -> Result<u64, Errno> {
    let raw = syscall::syscall4(
        SyscallNumber::SpawnAsync,
        path.as_ptr() as u64,
        path.len() as u64,
        stdin_fd,
        stdout_fd,
    );
    decode_syscall_ret(raw)
}

/// Creates an anonymous kernel IPC pipe, returning `(read_fd, write_fd)`.
pub fn pipe() -> Result<(u64, u64), Errno> {
    let mut fds = [0u64; 2];
    let raw = syscall::syscall1(SyscallNumber::Pipe, fds.as_mut_ptr() as u64);
    decode_syscall_ret(raw)?;
    Ok((fds[0], fds[1]))
}

/// Requests an immediate clean machine shutdown (ACPI poweroff in QEMU).
pub fn poweroff() -> ! {
    syscall::syscall1_noreturn(SyscallNumber::PowerOff, 0)
}

/// Waits for and reaps child process `pid`, yielding cleanly while it is still
/// running concurrently, and returns its exit code.
pub fn waitpid(pid: u64) -> Result<u64, Errno> {
    loop {
        let raw = syscall::syscall1(SyscallNumber::WaitPid, pid);
        match decode_syscall_ret(raw) {
            Err(Errno::WouldBlock) => yield_cpu(),
            other => return other,
        }
    }
}

/// Lists entries of directory `path` as newline-separated UTF-8 names into `buf`.
pub fn list_dir(path: &str, buf: &mut [u8]) -> Result<usize, Errno> {
    let raw = syscall::syscall4(
        SyscallNumber::ListDir,
        path.as_ptr() as u64,
        path.len() as u64,
        buf.as_mut_ptr() as u64,
        buf.len() as u64,
    );
    decode_syscall_ret(raw).map(|n| n as usize)
}

/// Creates a new directory at `path` in the kernel VFS.
pub fn mkdir(path: &str) -> Result<(), Errno> {
    let raw = syscall::syscall2(SyscallNumber::Mkdir, path.as_ptr() as u64, path.len() as u64);
    decode_syscall_ret(raw).map(|_| ())
}

/// Removes a file or empty directory at `path` in the kernel VFS.
pub fn unlink(path: &str) -> Result<(), Errno> {
    let raw = syscall::syscall2(
        SyscallNumber::Unlink,
        path.as_ptr() as u64,
        path.len() as u64,
    );
    decode_syscall_ret(raw).map(|_| ())
}

/// Yields the CPU until the next hardware interrupt when waiting for input.
pub fn yield_cpu() {
    let _ = syscall::syscall0(SyscallNumber::Yield);
}

/// Reads a single byte from `FD_STDIN`, yielding cleanly via `hlt` while idle.
pub fn read_byte_blocking() -> Result<u8, Errno> {
    let mut byte = [0u8; 1];
    loop {
        match read(FD_STDIN, &mut byte) {
            Ok(1) => return Ok(byte[0]),
            Ok(_) | Err(Errno::WouldBlock) => yield_cpu(),
            Err(err) => return Err(err),
        }
    }
}

/// Interactive line editor reading from `FD_STDIN` with echo, `Backspace`
/// (`\x08`/`\x7f`), and `Enter` (`\n`/`\r`). Returns the number of bytes stored.
pub fn read_line(buf: &mut [u8]) -> usize {
    let mut len = 0usize;
    while let Ok(byte) = read_byte_blocking() {
        match byte {
            b'\n' | b'\r' => {
                let _ = write(FD_STDOUT, b"\n");
                break;
            }
            b'\x08' | 0x7f if len > 0 => {
                len -= 1;
                let _ = write(FD_STDOUT, b"\x08 \x08");
            }
            0x20..=0x7e if len < buf.len() => {
                buf[len] = byte;
                len += 1;
                let _ = write(FD_STDOUT, &[byte]);
            }
            _ => {}
        }
    }
    len
}

/// Safe owned view over a contiguous region allocated from the process heap via [`brk`].
pub struct BrkBuffer {
    ptr: *mut u8,
    len: usize,
}

impl BrkBuffer {
    /// Grows the process break by `len` bytes and wraps the newly mapped zeroed region.
    pub fn alloc(len: usize) -> Result<Self, Errno> {
        let old_brk = brk(0)?;
        if old_brk == 0 {
            return Err(Errno::OutOfMemory);
        }
        let new_brk = old_brk.checked_add(len as u64).ok_or(Errno::OutOfMemory)?;
        let actual = brk(new_brk)?;
        if actual < new_brk {
            return Err(Errno::OutOfMemory);
        }
        Ok(Self {
            ptr: old_brk as *mut u8,
            len,
        })
    }

    /// Starting virtual address of this heap allocation.
    pub fn addr(&self) -> u64 {
        self.ptr as u64
    }

    /// Shared slice view over the allocated bytes.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `self.ptr..self.ptr + self.len` is a non-null region freshly
        // mapped and zeroed by the kernel via `sys_brk` exclusively for this
        // process; `&self` prevents aliasing mutable borrows.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Mutable slice view over the allocated bytes.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `self.ptr..self.ptr + self.len` is a non-null region freshly
        // mapped and zeroed by the kernel via `sys_brk` exclusively for this
        // process; `&mut self` guarantees exclusive access.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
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
