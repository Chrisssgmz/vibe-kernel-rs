#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use abi::{ABI_VERSION, Errno, decode_syscall_ret};
use bootloader::BootInfo;
use core::arch::global_asm;
use core::panic::PanicInfo;
use rust_kernel::allocator::{self, HEAP_START};
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::syscall::{MAX_WRITE_LEN, validate_user_buffer};
use rust_kernel::usermode::{self, USER_REGION_BASE};
use rust_kernel::{hlt_loop, test_panic_handler};
use spin::Mutex;
use x86_64::VirtAddr;
use x86_64::instructions::interrupts;
use x86_64::structures::paging::{OffsetPageTable, Page, Size4KiB};

struct MemState {
    mapper: OffsetPageTable<'static>,
    frame_allocator: BootInfoFrameAllocator,
}

static MEM: Mutex<Option<MemState>> = Mutex::new(None);

global_asm!(
    ".section .rodata",
    ".global ring3_test_start",
    ".global ring3_test_end",
    "ring3_test_start:",
    // 1. Verify CPL == 3 (CS & 3 == 3)
    "mov ax, cs",
    "and ax, 3",
    "cmp ax, 3",
    "jne 101f",
    // 2. Syscall GetAbiVersion (nr = 3) -> expect ABI_VERSION (1)
    "mov rax, 3",
    "syscall",
    "cmp rax, 1",
    "jne 102f",
    // 3. Syscall ClockTicks (nr = 2) -> expect non-negative value
    "mov rax, 2",
    "syscall",
    "test rax, rax",
    "js 103f",
    // 4. Syscall Write valid Ring 3 buffer (nr = 1, fd = 1, len = 19)
    "mov rax, 1",
    "mov rdi, 1",
    "lea rsi, [rip + 200f]",
    "mov rdx, 19",
    "syscall",
    "cmp rax, 19",
    "jne 104f",
    // 5. Syscall Write with kernel address -> expect -3 (-Errno::BadAddress)
    "mov rax, 1",
    "mov rdi, 1",
    "mov rsi, 0xFFFF800000000000",
    "mov rdx, 8",
    "syscall",
    "cmp rax, -3",
    "jne 105f",
    // 6. Syscall Write with invalid FD -> expect -4 (-Errno::BadFileDescriptor)
    "mov rax, 1",
    "mov rdi, 99",
    "lea rsi, [rip + 200f]",
    "mov rdx, 4",
    "syscall",
    "cmp rax, -4",
    "jne 106f",
    // 7. Invalid syscall number (999) -> expect -1 (-Errno::InvalidSyscall)
    "mov rax, 999",
    "syscall",
    "cmp rax, -1",
    "jne 107f",
    // 8. Success: Exit(42)
    "mov rax, 0",
    "mov rdi, 42",
    "syscall",
    "101:",
    "mov rax, 0",
    "mov rdi, 101",
    "syscall",
    "102:",
    "mov rax, 0",
    "mov rdi, 102",
    "syscall",
    "103:",
    "mov rax, 0",
    "mov rdi, 103",
    "syscall",
    "104:",
    "mov rax, 0",
    "mov rdi, 104",
    "syscall",
    "105:",
    "mov rax, 0",
    "mov rdi, 105",
    "syscall",
    "106:",
    "mov rax, 0",
    "mov rdi, 106",
    "syscall",
    "107:",
    "mov rax, 0",
    "mov rdi, 107",
    "syscall",
    "200:",
    ".ascii \"[ring3:syscall ok] \"",
    "ring3_test_end:",
);

unsafe extern "C" {
    static ring3_test_start: u8;
    static ring3_test_end: u8;
}

// SAFETY: `_start` is the unique freestanding entry point for the
// `usermode_syscalls` integration test binary expected by `bootloader 0.9`,
// receiving `&'static BootInfo` via the System V C ABI.
#[unsafe(no_mangle)]
pub extern "C" fn _start(boot_info: &'static BootInfo) -> ! {
    kernel_main(boot_info)
}

fn kernel_main(boot_info: &'static BootInfo) -> ! {
    rust_kernel::init();

    let phys_mem_offset = VirtAddr::new(boot_info.physical_memory_offset);
    // SAFETY: `bootloader 0.9` (`map_physical_memory`) maps all physical
    // memory at `phys_mem_offset` and `memory::init` is called once.
    let mut mapper = unsafe { memory::init(phys_mem_offset) };
    // SAFETY: `boot_info.memory_map` is provided by the bootloader and all
    // `Usable` regions are free at startup.
    let mut frame_allocator = unsafe { BootInfoFrameAllocator::init(&boot_info.memory_map) };

    allocator::init_heap(&mut mapper, &mut frame_allocator).expect("heap initialization failed");

    interrupts::without_interrupts(|| {
        *MEM.lock() = Some(MemState {
            mapper,
            frame_allocator,
        });
    });

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_validate_user_buffer_defensive() {
    assert_eq!(ABI_VERSION, 1);
    assert_eq!(
        decode_syscall_ret(Errno::BadAddress.to_syscall_ret()),
        Err(Errno::BadAddress)
    );
    assert_eq!(decode_syscall_ret(42), Ok(42));

    // Null pointer, low VGA memory, kernel heap (supervisor-only), and high-half kernel address
    assert_eq!(validate_user_buffer(0, 16), Err(Errno::BadAddress));
    assert_eq!(validate_user_buffer(0xb8000, 16), Err(Errno::BadAddress));
    assert_eq!(
        validate_user_buffer(HEAP_START as u64, 16),
        Err(Errno::BadAddress)
    );
    assert_eq!(
        validate_user_buffer(0xFFFF_8000_0000_0000, 16),
        Err(Errno::BadAddress)
    );
    // Unmapped address inside user space range
    assert_eq!(
        validate_user_buffer(USER_REGION_BASE + 0x10_0000, 16),
        Err(Errno::BadAddress)
    );
    // Excessive length
    assert_eq!(
        validate_user_buffer(USER_REGION_BASE, (MAX_WRITE_LEN as u64) + 1),
        Err(Errno::InvalidArgument)
    );
}

#[test_case]
fn test_ring3_execution_and_syscalls() {
    let code_addr = VirtAddr::new(USER_REGION_BASE);
    let stack_base = VirtAddr::new(USER_REGION_BASE + 0x1000);
    let stack_top = VirtAddr::new(USER_REGION_BASE + 0x2000);

    interrupts::without_interrupts(|| {
        let mut guard = MEM.lock();
        let mem = guard.as_mut().expect("memory state not initialized");

        let code_page = Page::<Size4KiB>::containing_address(code_addr);
        let stack_page = Page::<Size4KiB>::containing_address(stack_base);

        // SAFETY: `USER_REGION_BASE` (PML4 index 1) is an unused canonical
        // user-space region disjoint from kernel mappings.
        unsafe {
            memory::map_user_page(&mut mem.mapper, &mut mem.frame_allocator, code_page, true)
                .expect("failed to map user code page");
            memory::map_user_page(&mut mem.mapper, &mut mem.frame_allocator, stack_page, true)
                .expect("failed to map user stack page");
        }
    });

    let start_ptr = &raw const ring3_test_start;
    let end_ptr = &raw const ring3_test_end;
    let payload_len = (end_ptr as usize) - (start_ptr as usize);
    assert!(payload_len > 0 && payload_len <= 4096);

    // SAFETY: `start_ptr..end_ptr` is a valid `.rodata` slice of our assembled
    // Ring 3 test payload, and `code_addr` was just mapped as writable 4 KiB.
    unsafe {
        core::ptr::copy_nonoverlapping(start_ptr, code_addr.as_mut_ptr::<u8>(), payload_len);
    }

    assert!(memory::is_user_readable(code_addr, payload_len));

    // SAFETY: `code_addr` holds our verified position-independent x86_64
    // Ring 3 payload and `stack_top` is a 16-byte aligned mapped user stack.
    let exit_code = unsafe { usermode::enter_user_mode(code_addr, stack_top) };
    assert_eq!(exit_code, 42);
}
