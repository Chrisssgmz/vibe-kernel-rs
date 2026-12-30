use alloc::string::{String, ToString};
use core::arch::naked_asm;
use core::sync::atomic::{AtomicU64, Ordering};

use abi::{ABI_VERSION, Errno, FD_STDERR, FD_STDIN, FD_STDOUT, SyscallNumber};
use x86_64::VirtAddr;
use x86_64::registers::model_specific::{Efer, EferFlags, LStar, SFMask, Star};
use x86_64::registers::rflags::RFlags;

use crate::process::{self, Pid};
use crate::vfs::{CharDevice, SerialConsole, VgaConsole};
use crate::{gdt, keyboard, memory, timer, usermode};

/// Maximum single `Read` / `Write` syscall buffer length accepted from Ring 3.
pub const MAX_WRITE_LEN: usize = 4096;
/// Maximum UTF-8 path length accepted in `Open` / `Spawn` syscalls.
pub const MAX_PATH_LEN: usize = 256;
/// Number of isolated Ring 0 syscall stacks for nested `sys_spawn` execution.
pub const MAX_SYSCALL_DEPTH: usize = usermode::MAX_NESTED_PROCESSES;

const SYSCALL_STACK_SIZE: usize = 4096 * 4; // 16 KiB per nesting level

#[allow(dead_code)]
#[repr(align(16))]
struct SyscallStackPool([[u8; SYSCALL_STACK_SIZE]; MAX_SYSCALL_DEPTH]);

static mut SYSCALL_STACKS: SyscallStackPool =
    SyscallStackPool([[0; SYSCALL_STACK_SIZE]; MAX_SYSCALL_DEPTH]);
static KERNEL_SYSCALL_RSP: AtomicU64 = AtomicU64::new(0);
static USER_RSP_SCRATCH: AtomicU64 = AtomicU64::new(0);

/// Returns the 16-byte aligned top address of the Ring 0 syscall stack for `depth`.
pub fn stack_top_for_depth(depth: usize) -> VirtAddr {
    assert!(depth < MAX_SYSCALL_DEPTH, "syscall stack depth out of range");
    // SAFETY: `&raw const SYSCALL_STACKS` forms a raw pointer without creating
    // a Rust reference to `static mut` (Edition 2024). Each 16 KiB slot is
    // 16-byte aligned and `'static`.
    let base = VirtAddr::from_ptr(&raw const SYSCALL_STACKS);
    base + ((depth + 1) * SYSCALL_STACK_SIZE) as u64
}

/// Updates the active Ring 0 stack top loaded by `syscall_entry`.
pub fn set_kernel_syscall_rsp(rsp: VirtAddr) {
    assert!(
        rsp.as_u64().is_multiple_of(16),
        "kernel syscall RSP must be 16-byte aligned"
    );
    KERNEL_SYSCALL_RSP.store(rsp.as_u64(), Ordering::Release);
}

/// Returns the currently configured Ring 0 syscall stack top.
pub fn current_kernel_syscall_rsp() -> VirtAddr {
    VirtAddr::new(KERNEL_SYSCALL_RSP.load(Ordering::Acquire))
}

/// Configures x86_64 `syscall`/`sysretq` MSRs (`EFER.SCE`, `STAR`, `LSTAR`,
/// `SFMASK`) and initializes the level-0 Ring 0 syscall stack.
pub fn init() {
    set_kernel_syscall_rsp(stack_top_for_depth(0));

    let sel = gdt::selectors();

    // SAFETY: Enabling `EFER.SCE` activates the architectural `syscall` and
    // `sysretq` instructions in 64-bit Long Mode; `STAR`, `LSTAR`, and `SFMASK`
    // are programmed immediately afterwards before any Ring 3 code runs.
    unsafe {
        Efer::update(|flags| flags.insert(EferFlags::SYSTEM_CALL_EXTENSIONS));
    }

    Star::write(
        sel.user_code,
        sel.user_data,
        sel.kernel_code,
        sel.kernel_data,
    )
    .expect("GDT selector layout incompatible with STAR MSR");

    LStar::write(VirtAddr::new(syscall_entry as *const () as u64));
    SFMask::write(RFlags::INTERRUPT_FLAG | RFlags::DIRECTION_FLAG);
}

/// Defensively validates a read-only user-space buffer pointer and length before
/// Ring 0 reads any bytes from it.
pub fn validate_user_buffer(ptr: u64, len: u64) -> Result<(*const u8, usize), Errno> {
    if len > MAX_WRITE_LEN as u64 {
        return Err(Errno::InvalidArgument);
    }
    let len_usize = len as usize;
    if len_usize == 0 {
        return Ok((core::ptr::dangling(), 0));
    }
    if ptr == 0 || ptr < abi::USER_SPACE_START as u64 {
        return Err(Errno::BadAddress);
    }
    let end = ptr.checked_add(len).ok_or(Errno::BadAddress)?;
    if end > abi::USER_SPACE_END as u64 {
        return Err(Errno::BadAddress);
    }
    if !memory::is_user_readable(VirtAddr::new(ptr), len_usize) {
        return Err(Errno::BadAddress);
    }
    Ok((ptr as *const u8, len_usize))
}

/// Defensively validates a writable user-space buffer pointer and length before
/// Ring 0 writes any bytes into it (prevents overwriting `.text`/`.rodata`).
pub fn validate_user_buffer_mut(ptr: u64, len: u64) -> Result<(*mut u8, usize), Errno> {
    if len > MAX_WRITE_LEN as u64 {
        return Err(Errno::InvalidArgument);
    }
    let len_usize = len as usize;
    if len_usize == 0 {
        return Ok((core::ptr::dangling_mut(), 0));
    }
    if ptr == 0 || ptr < abi::USER_SPACE_START as u64 {
        return Err(Errno::BadAddress);
    }
    let end = ptr.checked_add(len).ok_or(Errno::BadAddress)?;
    if end > abi::USER_SPACE_END as u64 {
        return Err(Errno::BadAddress);
    }
    if !memory::is_user_writable(VirtAddr::new(ptr), len_usize) {
        return Err(Errno::BadAddress);
    }
    Ok((ptr as *mut u8, len_usize))
}

fn read_user_path(ptr: u64, len: u64) -> Result<String, Errno> {
    if len == 0 || len > MAX_PATH_LEN as u64 {
        return Err(Errno::InvalidArgument);
    }
    let (validated_ptr, validated_len) = validate_user_buffer(ptr, len)?;
    // SAFETY: `validate_user_buffer` verified range `[USER_SPACE_START, USER_SPACE_END)`
    // and active `PRESENT | USER_ACCESSIBLE` page mappings for `validated_len` bytes.
    let bytes = unsafe { core::slice::from_raw_parts(validated_ptr, validated_len) };
    let path = core::str::from_utf8(bytes).map_err(|_| Errno::InvalidArgument)?;
    Ok(path.to_string())
}

extern "C" fn syscall_dispatch(
    nr: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    arg3: u64,
    _arg4: u64,
) -> u64 {
    let Some(syscall) = SyscallNumber::from_u64(nr) else {
        return Errno::InvalidSyscall.to_syscall_ret();
    };

    match syscall {
        SyscallNumber::GetAbiVersion => u64::from(ABI_VERSION),
        SyscallNumber::ClockTicks => timer::ticks(),
        SyscallNumber::Write => handle_write(arg0, arg1, arg2),
        SyscallNumber::Read => handle_read(arg0, arg1, arg2),
        SyscallNumber::Open => handle_open(arg0, arg1, arg2),
        SyscallNumber::Close => handle_close(arg0),
        SyscallNumber::GetPid => process::current_pid().map_or(0, |p| p.0),
        SyscallNumber::Brk => match process::adjust_brk(arg0) {
            Ok(brk) => brk,
            Err(errno) => errno.to_syscall_ret(),
        },
        SyscallNumber::Spawn => handle_spawn(arg0, arg1),
        SyscallNumber::WaitPid => match process::wait_pid(Pid(arg0)) {
            Ok(code) => code,
            Err(errno) => errno.to_syscall_ret(),
        },
        SyscallNumber::ListDir => handle_list_dir(arg0, arg1, arg2, arg3),
        SyscallNumber::Mkdir => handle_mkdir(arg0, arg1),
        SyscallNumber::Unlink => handle_unlink(arg0, arg1),
        SyscallNumber::Yield => handle_yield(),
        SyscallNumber::SpawnAsync => handle_spawn_async(arg0, arg1, arg2, arg3),
        SyscallNumber::Pipe => handle_pipe(arg0),
        SyscallNumber::PowerOff => crate::qemu::power_off(),
        SyscallNumber::Exit => process::exit_current(arg0),
    }
}

fn handle_write(fd: u64, ptr: u64, len: u64) -> u64 {
    if process::current_pid().is_some() {
        let (validated_ptr, validated_len) = match validate_user_buffer(ptr, len) {
            Ok(valid) => valid,
            Err(errno) => return errno.to_syscall_ret(),
        };
        // SAFETY: `validate_user_buffer` verified user-space range and readable mappings.
        let slice = unsafe { core::slice::from_raw_parts(validated_ptr, validated_len) };
        return match process::write_fd(fd, slice) {
            Ok(written) => written as u64,
            Err(errno) => errno.to_syscall_ret(),
        };
    }

    if fd != FD_STDOUT && fd != FD_STDERR {
        return Errno::BadFileDescriptor.to_syscall_ret();
    }
    let (validated_ptr, validated_len) = match validate_user_buffer(ptr, len) {
        Ok(valid) => valid,
        Err(errno) => return errno.to_syscall_ret(),
    };
    // SAFETY: `validate_user_buffer` verified range and active `PRESENT | USER_ACCESSIBLE` pages.
    let slice = unsafe { core::slice::from_raw_parts(validated_ptr, validated_len) };

    let serial = SerialConsole;
    let vga = VgaConsole;
    let _ = vga.write_bytes(slice);
    match serial.write_bytes(slice) {
        Ok(written) => written as u64,
        Err(_) => Errno::InvalidArgument.to_syscall_ret(),
    }
}

fn handle_read(fd: u64, ptr: u64, len: u64) -> u64 {
    let (validated_ptr, validated_len) = match validate_user_buffer_mut(ptr, len) {
        Ok(valid) => valid,
        Err(errno) => return errno.to_syscall_ret(),
    };
    // SAFETY: `validate_user_buffer_mut` verified user-space range and active
    // `PRESENT | WRITABLE | USER_ACCESSIBLE` mappings across all 4 levels.
    let slice = unsafe { core::slice::from_raw_parts_mut(validated_ptr, validated_len) };

    if process::current_pid().is_some() {
        return match process::read_fd(fd, slice) {
            Ok(read) => read as u64,
            Err(errno) => errno.to_syscall_ret(),
        };
    }

    if fd != FD_STDIN {
        return Errno::BadFileDescriptor.to_syscall_ret();
    }
    keyboard::drain_scancodes_to_stdin();
    let mut count = 0usize;
    for slot in slice.iter_mut() {
        match keyboard::try_pop_stdin_byte() {
            Some(byte) => {
                *slot = byte;
                count += 1;
            }
            None => break,
        }
    }
    if count == 0 && validated_len > 0 {
        Errno::WouldBlock.to_syscall_ret()
    } else {
        count as u64
    }
}

fn handle_open(path_ptr: u64, path_len: u64, flags: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    match process::open_file(&path, flags) {
        Ok(fd) => fd,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_close(fd: u64) -> u64 {
    match process::close_fd(fd) {
        Ok(()) => 0,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_spawn(path_ptr: u64, path_len: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    match process::spawn_from_vfs(&path) {
        Ok(pid) => pid.0,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_list_dir(path_ptr: u64, path_len: u64, out_ptr: u64, out_len: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    let (validated_ptr, validated_len) = match validate_user_buffer_mut(out_ptr, out_len) {
        Ok(valid) => valid,
        Err(errno) => return errno.to_syscall_ret(),
    };
    // SAFETY: `validate_user_buffer_mut` verified user-space range and active
    // `PRESENT | WRITABLE | USER_ACCESSIBLE` mappings across all 4 levels.
    let dst = unsafe { core::slice::from_raw_parts_mut(validated_ptr, validated_len) };
    match process::list_dir(&path, dst) {
        Ok(written) => written as u64,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_mkdir(path_ptr: u64, path_len: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    match process::create_dir(&path) {
        Ok(()) => 0,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_unlink(path_ptr: u64, path_len: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    match process::unlink(&path) {
        Ok(()) => 0,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_yield() -> u64 {
    process::request_yield_current();
    keyboard::drain_scancodes_to_stdin();
    if !process::has_ready_processes() && !keyboard::has_stdin_bytes() {
        x86_64::instructions::interrupts::enable_and_hlt();
        x86_64::instructions::interrupts::disable();
        keyboard::drain_scancodes_to_stdin();
    }
    0
}

fn handle_spawn_async(path_ptr: u64, path_len: u64, stdin_fd: u64, stdout_fd: u64) -> u64 {
    let path = match read_user_path(path_ptr, path_len) {
        Ok(p) => p,
        Err(errno) => return errno.to_syscall_ret(),
    };
    match process::spawn_async_from_vfs(&path, stdin_fd, stdout_fd) {
        Ok(pid) => pid.0,
        Err(errno) => errno.to_syscall_ret(),
    }
}

fn handle_pipe(out_fds_ptr: u64) -> u64 {
    let (validated_ptr, _) = match validate_user_buffer_mut(out_fds_ptr, 16) {
        Ok(valid) => valid,
        Err(errno) => return errno.to_syscall_ret(),
    };
    let (read_fd, write_fd) = match process::create_pipe_for_current() {
        Ok(pair) => pair,
        Err(errno) => return errno.to_syscall_ret(),
    };
    // SAFETY: `validate_user_buffer_mut(out_fds_ptr, 16)` verified user-space
    // bounds and `PRESENT | WRITABLE | USER_ACCESSIBLE` mappings across all 4
    // levels; writing two `u64` values as raw little-endian bytes avoids any
    // alignment assumption on the Ring 3 pointer.
    let dst = unsafe { core::slice::from_raw_parts_mut(validated_ptr, 16) };
    dst[..8].copy_from_slice(&read_fd.to_le_bytes());
    dst[8..16].copy_from_slice(&write_fd.to_le_bytes());
    0
}

// SAFETY: Entered exclusively via the `x86_64` `syscall` instruction with
// `IF=0` and `DF=0` guaranteed by `SFMask`. Saves user `RSP` to
// `USER_RSP_SCRATCH`, switches immediately to the active 16-byte aligned Ring 0
// `KERNEL_SYSCALL_RSP`, preserves `RCX` (user `RIP`), `R11` (user `RFLAGS`),
// user `RSP`, and all GPRs other than `RAX`/`RCX`/`R11` (System V syscall ABI),
// maintains 16-byte alignment before `call syscall_dispatch`, clears `IF` (`cli`)
// before restoring user `RSP` (in case a nested `sys_spawn` re-enabled
// interrupts), and returns to Ring 3 with `sysretq`.
#[unsafe(naked)]
unsafe extern "C" fn syscall_entry() {
    naked_asm!(
        "mov [rip + {user_rsp}], rsp",
        "mov rsp, [rip + {kernel_rsp}]",
        "push qword ptr [rip + {user_rsp}]",
        "push rcx",
        "push r11",
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "push rdi",
        "push rsi",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "sub rsp, 8",
        "mov r9, r8",
        "mov r8, r10",
        "mov rcx, rdx",
        "mov rdx, rsi",
        "mov rsi, rdi",
        "mov rdi, rax",
        "call {dispatch}",
        "cli",
        "add rsp, 8",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rsi",
        "pop rdi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "pop r11",
        "pop rcx",
        "pop rsp",
        "sysretq",
        user_rsp = sym USER_RSP_SCRATCH,
        kernel_rsp = sym KERNEL_SYSCALL_RSP,
        dispatch = sym syscall_dispatch,
    );
}
