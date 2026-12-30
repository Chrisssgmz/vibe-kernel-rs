#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(rust_kernel::test_runner)]
#![reexport_test_harness_main = "test_main"]

extern crate alloc;

use alloc::sync::Arc;
use alloc::vec::Vec;
use bootloader::BootInfo;
use core::panic::PanicInfo;
use futures_util::stream::StreamExt;
use pc_keyboard::DecodedKey;
use rust_kernel::allocator;
use rust_kernel::keyboard::{self, ScancodeStream};
use rust_kernel::memory::{self, BootInfoFrameAllocator};
use rust_kernel::task::executor::Executor;
use rust_kernel::task::{Task, yield_now};
use rust_kernel::{hlt_loop, test_panic_handler, timer};
use spin::Mutex;
use x86_64::VirtAddr;

// SAFETY: `_start` is the unique freestanding entry point for the
// `multitasking` integration test binary expected by `bootloader 0.9`,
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

    test_main();
    hlt_loop();
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    test_panic_handler(info)
}

#[test_case]
fn test_cooperative_tasks_interleave() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_a = log.clone();
    let log_b = log.clone();

    let mut executor = Executor::new();
    executor.spawn(Task::new(async move {
        log_a.lock().push(1u8);
        yield_now().await;
        log_a.lock().push(3u8);
    }));
    executor.spawn(Task::new(async move {
        log_b.lock().push(2u8);
        yield_now().await;
        log_b.lock().push(4u8);
    }));

    executor.run_until_empty();
    assert_eq!(*log.lock(), [1, 2, 3, 4]);
}

#[test_case]
fn test_async_timer_sleep_concurrent() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let slow_order = order.clone();
    let fast_order = order.clone();
    let start = timer::ticks();

    let mut executor = Executor::new();
    executor.spawn(Task::new(async move {
        timer::sleep_ticks(5).await;
        slow_order.lock().push("slow");
    }));
    executor.spawn(Task::new(async move {
        timer::sleep_ticks(2).await;
        fast_order.lock().push("fast");
    }));

    executor.run_until_empty();
    assert!(timer::ticks() >= start + 5);
    assert_eq!(*order.lock(), ["fast", "slow"]);
}

#[test_case]
fn test_scancode_stream_async() {
    let received = Arc::new(Mutex::new(Vec::new()));
    let consumer_out = received.clone();

    let mut executor = Executor::new();
    executor.spawn(Task::new(async move {
        let mut scancodes = ScancodeStream::new();
        while let Some(scancode) = scancodes.next().await {
            if let Some(DecodedKey::Unicode(c)) = keyboard::decode_scancode(scancode) {
                let mut guard = consumer_out.lock();
                guard.push(c);
                if guard.len() == 2 {
                    break;
                }
            }
        }
    }));
    executor.spawn(Task::new(async {
        // Yield once so the consumer initializes `SCANCODE_QUEUE` and registers `WAKER`.
        yield_now().await;
        // Set 1: 'o' press (0x18), release (0x98), 'k' press (0x25), release (0xA5)
        keyboard::add_scancode(0x18);
        keyboard::add_scancode(0x98);
        keyboard::add_scancode(0x25);
        keyboard::add_scancode(0xA5);
    }));

    executor.run_until_empty();
    assert_eq!(*received.lock(), ['o', 'k']);
}
