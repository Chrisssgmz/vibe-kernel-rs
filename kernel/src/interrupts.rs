use core::arch::naked_asm;

use pic8259::ChainedPics;
use spin::{Lazy, Mutex};
use x86_64::VirtAddr;
use x86_64::instructions::interrupts;
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

use crate::usermode::TrapFrame;
use crate::{gdt, keyboard, println, process, serial_println, timer};

pub const PIC_1_OFFSET: u8 = 32;
pub const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;

/// Unmask only IRQ 0 (Timer) and IRQ 1 (Keyboard) on PIC 1; mask all on PIC 2.
const INITIAL_PIC1_MASK: u8 = 0b1111_1100;
const INITIAL_PIC2_MASK: u8 = 0b1111_1111;

// SAFETY: Offsets 32 and 40 remap the dual 8259 PIC IRQs (0..15) onto vectors
// 32..47, avoiding any overlap with x86_64 CPU exceptions (vectors 0..31).
// Exclusive access is guaranteed by `spin::Mutex`.
pub static PICS: Mutex<ChainedPics> =
    Mutex::new(unsafe { ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET) });

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InterruptIndex {
    Timer = PIC_1_OFFSET,
    Keyboard,
}

impl InterruptIndex {
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn as_usize(self) -> usize {
        usize::from(self.as_u8())
    }
}

static IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    idt.breakpoint.set_handler_fn(breakpoint_handler);
    idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
    // SAFETY: `gdt::DOUBLE_FAULT_IST_INDEX` (0) is configured in `gdt::TSS`
    // with a valid, 16-byte aligned 20 KiB stack reserved exclusively for
    // Double Faults.
    unsafe {
        idt.double_fault
            .set_handler_fn(double_fault_handler)
            .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
    }
    idt.page_fault.set_handler_fn(page_fault_handler);
    idt.general_protection_fault
        .set_handler_fn(general_protection_fault_handler);
    // SAFETY: `timer_irq_entry` is a naked x86_64 interrupt handler that saves
    // all 15 GPRs, preserves 16-byte stack alignment for `timer_irq_dispatch`,
    // optionally loads a returned `CR3`, restores all GPRs, and returns via `iretq`.
    unsafe {
        idt[InterruptIndex::Timer.as_usize()]
            .set_handler_addr(VirtAddr::new(timer_irq_entry as *const () as u64));
    }
    idt[InterruptIndex::Keyboard.as_usize()].set_handler_fn(keyboard_interrupt_handler);
    idt
});

pub fn init_idt() {
    IDT.load();
}

pub fn init_pics() {
    interrupts::without_interrupts(|| {
        let mut pics = PICS.lock();
        // SAFETY: `PICS` was constructed with non-overlapping offsets (32, 40)
        // and this runs with interrupts disabled before enabling hardware IRQs.
        // Masking sets only IRQ 0 (Timer) and IRQ 1 (Keyboard) active.
        unsafe {
            pics.initialize();
            pics.write_masks(INITIAL_PIC1_MASK, INITIAL_PIC2_MASK);
        }
    });
}

pub fn set_irq_mask(irq: InterruptIndex, masked: bool) {
    let line = irq.as_u8() - PIC_1_OFFSET;
    interrupts::without_interrupts(|| {
        let mut pics = PICS.lock();
        // SAFETY: Reading and updating the 8259 IMR registers under
        // `without_interrupts` and the `PICS` mutex atomically masks or
        // unmasks only the requested valid IRQ line (`0..15`).
        unsafe {
            let mut masks = pics.read_masks();
            let (slot, bit) = if line < 8 {
                (0usize, 1u8 << line)
            } else {
                (1usize, 1u8 << (line - 8))
            };
            if masked {
                masks[slot] |= bit;
            } else {
                masks[slot] &= !bit;
            }
            pics.write_masks(masks[0], masks[1]);
        }
    });
}

extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    println!("EXCEPTION: BREAKPOINT\n{stack_frame:#?}");
    serial_println!("[interrupt] EXCEPTION: BREAKPOINT\n{stack_frame:#?}");
}

extern "x86-interrupt" fn invalid_opcode_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: INVALID OPCODE\n{stack_frame:#?}");
}

extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    panic!("EXCEPTION: DOUBLE FAULT (error_code={error_code})\n{stack_frame:#?}");
}

extern "x86-interrupt" fn page_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    let accessed_addr = Cr2::read();
    panic!(
        "EXCEPTION: PAGE FAULT\nAccessed Address: {accessed_addr:?}\nError Code: {error_code:?}\n{stack_frame:#?}"
    );
}

extern "x86-interrupt" fn general_protection_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    panic!(
        "EXCEPTION: GENERAL PROTECTION FAULT (error_code={error_code:#x})\n{stack_frame:#?}"
    );
}

// SAFETY: Entered exclusively by hardware IRQ 0 (vector 32) with `IF=0`.
// Hardware has already pushed `[ss, rsp, rflags, cs, rip]` (40 bytes, leaving
// `RSP % 16 == 8`). Pushing all 15 GPRs (120 bytes) forms a 160-byte
// 16-byte-aligned `TrapFrame` at `RSP`. Calls `timer_irq_dispatch(frame)`; if a
// non-zero physical `CR3` is returned (Ring 3 preemptive switch), updates `CR3`
// before popping the (possibly switched) `TrapFrame` and executing `iretq`.
#[unsafe(naked)]
unsafe extern "C" fn timer_irq_entry() {
    naked_asm!(
        "push rax",
        "push rbx",
        "push rcx",
        "push rdx",
        "push rsi",
        "push rdi",
        "push rbp",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov rdi, rsp",
        "call {dispatch}",
        "test rax, rax",
        "jz 2f",
        "mov cr3, rax",
        "2:",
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
        dispatch = sym timer_irq_dispatch,
    );
}

extern "C" fn timer_irq_dispatch(frame: *mut TrapFrame) -> u64 {
    timer::on_tick();
    // SAFETY: `InterruptIndex::Timer` is the exact vector currently being
    // serviced; EOI is always acknowledged before any Ring 3 context switch.
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Timer.as_u8());
    }

    // SAFETY: `frame` points to the valid 160-byte `TrapFrame` pushed onto the
    // active kernel stack by hardware + `timer_irq_entry`.
    let frame_ref = unsafe { &mut *frame };
    if (frame_ref.cs & 3) == 3 {
        process::on_ring3_timer_tick(frame_ref)
    } else {
        0
    }
}

extern "x86-interrupt" fn keyboard_interrupt_handler(_stack_frame: InterruptStackFrame) {
    keyboard::on_interrupt();
    // SAFETY: `InterruptIndex::Keyboard` is the exact vector currently being
    // serviced, so sending EOI releases only this IRQ on the 8259 PIC.
    unsafe {
        PICS.lock()
            .notify_end_of_interrupt(InterruptIndex::Keyboard.as_u8());
    }
}

#[cfg(test)]
mod tests {
    #[test_case]
    fn test_breakpoint_exception() {
        x86_64::instructions::interrupts::int3();
    }
}
