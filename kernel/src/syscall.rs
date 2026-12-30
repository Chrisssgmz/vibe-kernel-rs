use core::arch::naked_asm;
use core::sync::atomic::{AtomicU64, Ordering};

use abi::{ABI_VERSION, Errno, FD_STDERR, FD_STDOUT, SyscallNumber};
use x86_64::VirtAddr;
use x86_64::registers::model_specific::{Efer, EferFlags, LStar, SFMask, Star};
use x86_64::registers::rflags::RFlags;

use crate::vfs::{CharDevice, SerialConsole, VgaConsole};
use crate::{gdt, memory, timer, usermode};

/// Maximum single `Write` syscall buffer length accepted from Ring 3.
pub const MAX_WRITE_LEN: usize = 4096;

const SYSCALL_STACK_SIZE: usize = 4096 * 5;

#[allow(dead_code)]
#[repr(align(16))]
struct SyscallStack([u8; SYSCALL_STACK_SIZE]);

static mut SYSCALL_STACK: SyscallStack = SyscallStack([0; SYSCALL_STACK_SIZE]);
static KERNEL_SYSCALL_RSP: AtomicU64 = AtomicU64::new(0);
static USER_RSP_SCRATCH: AtomicU64 = AtomicU64::new(0);

/// Configures x86_64 `syscall`/`sysretq` MSRs (`EFER.SCE`, `STAR`, `LSTAR`,
/// `SFMASK`) and initializes the dedicated Ring 0 syscall stack.
pub fn init() {
    // SAFETY: `&raw const SYSCALL_STACK` takes a raw pointer without forming a
    // Rust reference to `static mut` (Edition 2024). `SYSCALL_STACK` is
    // 16-byte aligned and `'static`.
    let stack_top = VirtAddr::from_ptr(&raw const SYSCALL_STACK) + SYSCALL_STACK_SIZE as u64;
    KERNEL_SYSCALL_RSP.store(stack_top.as_u64(), Ordering::Release);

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

/// Defensively validates a user-space buffer pointer and length before Ring 0
/// reads any bytes from it.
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

extern "C" fn syscall_dispatch(
    nr: u64,
    arg0: u64,
    arg1: u64,
    arg2: u64,
    _arg3: u64,
    _arg4: u64,
) -> u64 {
    let Some(syscall) = SyscallNumber::from_u64(nr) else {
        return Errno::InvalidSyscall.to_syscall_ret();
    };

    match syscall {
        SyscallNumber::GetAbiVersion => u64::from(ABI_VERSION),
        SyscallNumber::ClockTicks => timer::ticks(),
        SyscallNumber::Write => handle_write(arg0, arg1, arg2),
        SyscallNumber::Exit => {
            // SAFETY: We are in Ring 0 handling `SyscallNumber::Exit` triggered
            // by an active Ring 3 context launched via `usermode::enter_user_mode`.
            unsafe { usermode::exit_from_user_mode(arg0) }
        }
    }
}

fn handle_write(fd: u64, ptr: u64, len: u64) -> u64 {
    if fd != FD_STDOUT && fd != FD_STDERR {
        return Errno::BadFileDescriptor.to_syscall_ret();
    }
    let (validated_ptr, validated_len) = match validate_user_buffer(ptr, len) {
        Ok(valid) => valid,
        Err(errno) => return errno.to_syscall_ret(),
    };

    // SAFETY: `validate_user_buffer` verified `validated_len <= MAX_WRITE_LEN`,
    // bounds within `[USER_SPACE_START, USER_SPACE_END]`, and active page-table
    // `PRESENT | USER_ACCESSIBLE` mappings across every spanned page.
    let slice = unsafe { core::slice::from_raw_parts(validated_ptr, validated_len) };

    let serial = SerialConsole;
    let vga = VgaConsole;
    let _ = vga.write_bytes(slice);
    match serial.write_bytes(slice) {
        Ok(written) => written as u64,
        Err(_) => Errno::InvalidArgument.to_syscall_ret(),
    }
}

// SAFETY: Entered exclusively via the `x86_64` `syscall` instruction with
// `IF=0` and `DF=0` guaranteed by `SFMask`. Saves user `RSP` to
// `USER_RSP_SCRATCH`, switches immediately to the 16-byte aligned Ring 0
// `KERNEL_SYSCALL_RSP`, preserves `RCX` (user `RIP`), `R11` (user `RFLAGS`),
// user `RSP`, and all callee-saved registers, maintains 16-byte alignment
// before `call syscall_dispatch`, restores all registers, and returns to
// Ring 3 with `sysretq`.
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
        "sub rsp, 8",
        "mov r9, r8",
        "mov r8, r10",
        "mov rcx, rdx",
        "mov rdx, rsi",
        "mov rsi, rdi",
        "mov rdi, rax",
        "call {dispatch}",
        "add rsp, 8",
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
