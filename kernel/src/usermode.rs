use core::arch::naked_asm;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use x86_64::VirtAddr;

use crate::gdt;

/// Full saved x86_64 Ring 3 register state pushed by `timer_irq_entry` and
/// restored by `iretq` during preemptive round-robin context switches.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl TrapFrame {
    /// Constructs an initial clean Ring 3 context with all GPRs zeroed and `IF=1`.
    pub fn new_user(entry: VirtAddr, user_stack_top: VirtAddr) -> Self {
        let sel = gdt::selectors();
        Self {
            rip: entry.as_u64(),
            cs: u64::from(sel.user_code.0),
            rflags: 0x202,
            rsp: user_stack_top.as_u64(),
            ss: u64::from(sel.user_data.0),
            ..Self::default()
        }
    }
}

/// Dedicated canonical lower-half virtual base in PML4 index 1 (512 GiB),
/// completely disjoint from the kernel image (PML4 0) and kernel heap (PML4 136).
pub const USER_REGION_BASE: u64 = 0x0000_0080_0000_0000;

/// Maximum nested `enter_user_mode` contexts supported (for synchronous `sys_spawn`).
pub const MAX_NESTED_PROCESSES: usize = 4;

static KERNEL_RETURN_STACK: [AtomicU64; MAX_NESTED_PROCESSES] =
    [const { AtomicU64::new(0) }; MAX_NESTED_PROCESSES];
static NESTING_DEPTH: AtomicUsize = AtomicUsize::new(0);

/// Transitions from Ring 0 to Ring 3 at `entry` with user stack `user_stack_top`
/// via `iretq`, returning the exit code passed by Ring 3 to `SyscallNumber::Exit`.
///
/// Supports bounded nesting (`MAX_NESTED_PROCESSES`) for synchronous `sys_spawn`.
///
/// # Safety
/// - `entry` must point to valid `x86_64` user-mode code mapped `USER_ACCESSIBLE`
///   in the currently active `CR3`.
/// - `user_stack_top` must be 16-byte aligned and point to the top of a writable
///   `USER_ACCESSIBLE` user stack.
/// - `gdt::init()` and `syscall::init()` must have completed before calling.
pub unsafe fn enter_user_mode(entry: VirtAddr, user_stack_top: VirtAddr) -> u64 {
    assert!(
        entry.as_u64() >= abi::USER_SPACE_START as u64
            && entry.as_u64() < abi::USER_SPACE_END as u64,
        "Ring 3 entry address outside user space"
    );
    assert!(
        user_stack_top.as_u64() > abi::USER_SPACE_START as u64
            && user_stack_top.as_u64() <= abi::USER_SPACE_END as u64
            && user_stack_top.as_u64().is_multiple_of(16),
        "Ring 3 stack pointer invalid or misaligned"
    );

    let slot = NESTING_DEPTH.fetch_add(1, Ordering::AcqRel);
    assert!(
        slot < MAX_NESTED_PROCESSES,
        "Exceeded maximum nested Ring 3 process depth"
    );

    let slot_ptr = &KERNEL_RETURN_STACK[slot] as *const AtomicU64 as u64;
    let sel = gdt::selectors();

    // SAFETY: Caller upholds mapped `entry` and `user_stack_top`; GDT user
    // selectors carry RPL=3 (`0x23` / `0x1B`); `slot_ptr` points to this
    // nesting level's exclusive `'static` return-RSP slot.
    unsafe {
        enter_user_mode_asm(
            entry.as_u64(),
            user_stack_top.as_u64(),
            u64::from(sel.user_code.0),
            u64::from(sel.user_data.0),
            slot_ptr,
        )
    }
}

/// Restores the most recent saved Ring 0 context from [`enter_user_mode`] and
/// returns `exit_code` to its caller.
///
/// # Safety
/// Must be called exclusively from Ring 0 syscall handling (`SyscallNumber::Exit`)
/// while a corresponding [`enter_user_mode`] frame is active on the kernel stack.
pub(crate) unsafe fn exit_from_user_mode(exit_code: u64) -> ! {
    let prev_depth = NESTING_DEPTH.fetch_sub(1, Ordering::AcqRel);
    assert!(
        prev_depth > 0,
        "SyscallNumber::Exit invoked with no active Ring 0 return context"
    );
    let saved_rsp = KERNEL_RETURN_STACK[prev_depth - 1].swap(0, Ordering::AcqRel);
    assert!(
        saved_rsp != 0,
        "Saved Ring 0 RSP slot unexpectedly empty on Exit"
    );
    // SAFETY: `saved_rsp` was written by `enter_user_mode_asm` and points to
    // the exact saved callee-saved register frame and return address on the
    // caller's Ring 0 stack.
    unsafe { exit_user_mode_asm(exit_code, saved_rsp) }
}

// SAFETY: Saves all System V AMD64 callee-saved registers and current Ring 0
// `RSP` into `[r8]` (`KERNEL_RETURN_STACK[slot]`), constructs a valid 64-bit
// `iretq` frame with Ring 3 selectors and `RFLAGS = 0x202` (`IF=1`), zeroes
// all general-purpose registers to prevent leaking kernel data to Ring 3, and
// executes `iretq`.
#[unsafe(naked)]
unsafe extern "C" fn enter_user_mode_asm(
    _entry: u64,
    _user_rsp: u64,
    _user_cs: u64,
    _user_ss: u64,
    _slot_ptr: u64,
) -> u64 {
    naked_asm!(
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [r8], rsp",
        "push rcx",
        "push rsi",
        "push 0x202",
        "push rdx",
        "push rdi",
        "xor rax, rax",
        "xor rbx, rbx",
        "xor rcx, rcx",
        "xor rdx, rdx",
        "xor rsi, rsi",
        "xor rdi, rdi",
        "xor rbp, rbp",
        "xor r8, r8",
        "xor r9, r9",
        "xor r10, r10",
        "xor r11, r11",
        "xor r12, r12",
        "xor r13, r13",
        "xor r14, r14",
        "xor r15, r15",
        "iretq",
    );
}

// SAFETY: Restores the Ring 0 `RSP` and callee-saved registers pushed by
// `enter_user_mode_asm`, places `exit_code` into `RAX`, re-enables interrupts
// (`sti` after `SFMask` masked `IF` on `syscall` entry), and returns cleanly
// to the caller of `enter_user_mode_asm`.
#[unsafe(naked)]
unsafe extern "C" fn exit_user_mode_asm(_exit_code: u64, _saved_rsp: u64) -> ! {
    naked_asm!(
        "mov rax, rdi",
        "mov rsp, rsi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "sti",
        "ret",
    );
}

/// Switches `CR3` to `cr3_phys`, loads all 15 GPRs from `frame`, and enters
/// Ring 3 via `iretq`.
///
/// # Safety
/// - `frame` must point to a valid [`TrapFrame`] residing in kernel memory
///   mapped identically across `cr3_phys` (e.g. Ring 0 stack).
/// - `cr3_phys` must be a valid L4 page-table physical frame containing cloned
///   kernel mappings plus the target Ring 3 process's user pages.
#[unsafe(naked)]
pub unsafe extern "C" fn resume_trap_frame(_frame: *const TrapFrame, _cr3_phys: u64) -> ! {
    naked_asm!(
        "cli",
        "mov cr3, rsi",
        "mov rsp, rdi",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rbp",
        "pop rdi",
        "pop rsi",
        "pop rdx",
        "pop rcx",
        "pop rbx",
        "pop rax",
        "iretq",
    );
}
