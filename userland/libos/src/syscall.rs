use core::arch::asm;

use abi::SyscallNumber;

#[inline]
pub(crate) fn syscall0(nr: SyscallNumber) -> u64 {
    let ret: u64;
    // SAFETY: Invokes the x86_64 `syscall` instruction per ABI v2 (`RAX` =
    // syscall number, `RCX`/`R11` clobbered by hardware, `RAX` = return value).
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as u64 => ret,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    ret
}

#[inline]
pub(crate) fn syscall1(nr: SyscallNumber, arg0: u64) -> u64 {
    let ret: u64;
    // SAFETY: Invokes the x86_64 `syscall` instruction per ABI v2 (`RAX` =
    // syscall number, `RDI` = argument 0, `RCX`/`R11` clobbered by hardware).
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as u64 => ret,
            in("rdi") arg0,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    ret
}

#[inline]
pub(crate) fn syscall1_noreturn(nr: SyscallNumber, arg0: u64) -> ! {
    // SAFETY: Invokes `SyscallNumber::Exit` via `syscall` per ABI v2; the
    // kernel terminates the Ring 3 context and never returns here.
    unsafe {
        asm!(
            "syscall",
            in("rax") nr as u64,
            in("rdi") arg0,
            options(noreturn),
        );
    }
}

#[inline]
pub(crate) fn syscall2(nr: SyscallNumber, arg0: u64, arg1: u64) -> u64 {
    let ret: u64;
    // SAFETY: Invokes the x86_64 `syscall` instruction per ABI v2 (`RAX` =
    // syscall number, `RDI`/`RSI` = arguments 0..1, `RCX`/`R11` clobbered by
    // hardware, memory may be read by the kernel).
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as u64 => ret,
            in("rdi") arg0,
            in("rsi") arg1,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    ret
}

#[inline]
pub(crate) fn syscall3(nr: SyscallNumber, arg0: u64, arg1: u64, arg2: u64) -> u64 {
    let ret: u64;
    // SAFETY: Invokes the x86_64 `syscall` instruction per ABI v3 (`RAX` =
    // syscall number, `RDI`/`RSI`/`RDX` = arguments 0..2, `RCX`/`R11` clobbered
    // by hardware, memory may be read or written by the kernel).
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as u64 => ret,
            in("rdi") arg0,
            in("rsi") arg1,
            in("rdx") arg2,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    ret
}

#[inline]
pub(crate) fn syscall4(nr: SyscallNumber, arg0: u64, arg1: u64, arg2: u64, arg3: u64) -> u64 {
    let ret: u64;
    // SAFETY: Invokes the x86_64 `syscall` instruction per ABI v3 (`RAX` =
    // syscall number, `RDI`/`RSI`/`RDX`/`R10` = arguments 0..3, `RCX`/`R11`
    // clobbered by hardware, memory may be read or written by the kernel).
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") nr as u64 => ret,
            in("rdi") arg0,
            in("rsi") arg1,
            in("rdx") arg2,
            in("r10") arg3,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    ret
}
