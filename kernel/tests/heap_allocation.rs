#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::boxed::Box;
use alloc::vec::Vec;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use rust_kernel::allocator::{self, HEAP_SIZE, HEAP_START};
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::{hlt_loop, test_panic_handler};
use spin::Mutex;
use x86_64::instructions::interrupts;
use x86_64::structures::paging::{OffsetPageTable, Translate};
use x86_64::{PhysAddr, VirtAddr};

static MAPPER: Mutex<Option<OffsetPageTable<'static>>> = Mutex::new(None);

// SAFETY: `_start` is the unique freestanding entry point for the
// `heap_allocation` integration test binary expected by `bootloader 0.9`,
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
        *MAPPER.lock() = Some(mapper);
    });

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn simple_allocation() {
    let heap_value_1 = Box::new(41);
    let heap_value_2 = Box::new(13);
    assert_eq!(*heap_value_1, 41);
    assert_eq!(*heap_value_2, 13);
}

#[test_case]
fn large_vec() {
    let n = 1000u64;
    let mut vec = Vec::new();
    for i in 0..n {
        vec.push(i);
    }
    assert_eq!(vec.iter().sum::<u64>(), (n - 1) * n / 2);
}

#[test_case]
fn many_boxes() {
    for i in 0..HEAP_SIZE {
        let x = Box::new(i);
        assert_eq!(*x, i);
    }
}

#[test_case]
fn many_boxes_long_lived() {
    let long_lived = Box::new(1usize);
    for i in 0..HEAP_SIZE {
        let x = Box::new(i);
        assert_eq!(*x, i);
    }
    assert_eq!(*long_lived, 1);
}

#[test_case]
fn fallback_large_allocation() {
    // 4096 bytes exceeds the 2048-byte max fixed block size, exercising the
    // linked_list_allocator::Heap fallback path and verifying deallocation reuse.
    for round in 0u8..4 {
        let mut buf = Vec::with_capacity(4096);
        for i in 0..4096usize {
            buf.push((i as u8).wrapping_add(round));
        }
        assert_eq!(buf.len(), 4096);
        assert_eq!(buf[0], round);
        assert_eq!(buf[4095], (4095usize as u8).wrapping_add(round));
    }
}

#[test_case]
fn page_translation_check() {
    interrupts::without_interrupts(|| {
        let guard = MAPPER.lock();
        let mapper = guard.as_ref().expect("mapper not initialized");

        let heap_phys = mapper.translate_addr(VirtAddr::new(HEAP_START as u64));
        assert!(heap_phys.is_some(), "HEAP_START must be mapped");

        let vga_phys = mapper.translate_addr(VirtAddr::new(0xb8000));
        assert_eq!(vga_phys, Some(PhysAddr::new(0xb8000)));
    });
}
