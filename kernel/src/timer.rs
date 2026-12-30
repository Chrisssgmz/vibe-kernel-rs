use alloc::vec::Vec;
use core::future::Future;
use core::pin::Pin;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::{Context, Poll, Waker};

use spin::{Lazy, Mutex};
use x86_64::instructions::interrupts;
use x86_64::instructions::port::Port;

const PIT_BASE_FREQUENCY_HZ: u32 = 1_193_182;
pub const PIT_FREQUENCY_HZ: u32 = 100;

const PIT_COMMAND_PORT: u16 = 0x43;
const PIT_CHANNEL0_PORT: u16 = 0x40;
/// Channel 0, access mode lobyte/hibyte, mode 3 (square wave), binary mode.
const PIT_CHANNEL0_MODE3_CMD: u8 = 0x36;

const MAX_WAKE_BATCH: usize = 16;

static TICKS: AtomicU64 = AtomicU64::new(0);
static NEXT_WAKE_TICK: AtomicU64 = AtomicU64::new(u64::MAX);
static WAITERS: Lazy<Mutex<Vec<(u64, Waker)>>> = Lazy::new(|| Mutex::new(Vec::new()));

pub fn init() {
    let divisor = (PIT_BASE_FREQUENCY_HZ / PIT_FREQUENCY_HZ) as u16;
    let low = (divisor & 0xFF) as u8;
    let high = (divisor >> 8) as u8;

    interrupts::without_interrupts(|| {
        // SAFETY: Ports `0x43` and `0x40` are the standard x86 8253/8254 PIT
        // command and channel 0 data ports. Executing inside
        // `without_interrupts` ensures the 3-byte programming sequence
        // (command, LSB, MSB) is atomic and cannot be preempted by an IRQ.
        unsafe {
            let mut cmd_port: Port<u8> = Port::new(PIT_COMMAND_PORT);
            let mut data_port: Port<u8> = Port::new(PIT_CHANNEL0_PORT);
            cmd_port.write(PIT_CHANNEL0_MODE3_CMD);
            data_port.write(low);
            data_port.write(high);
        }
    });
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub struct SleepTicks {
    target_tick: u64,
}

/// Returns a future that resolves after at least `ticks` PIT ticks have elapsed.
pub fn sleep_ticks(ticks: u64) -> SleepTicks {
    let target_tick = self::ticks().saturating_add(ticks);
    SleepTicks { target_tick }
}

impl Future for SleepTicks {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if ticks() >= self.target_tick {
            return Poll::Ready(());
        }

        interrupts::without_interrupts(|| {
            if ticks() >= self.target_tick {
                return Poll::Ready(());
            }

            let mut waiters = WAITERS.lock();
            let already_registered = waiters
                .iter()
                .any(|(tick, waker)| *tick == self.target_tick && waker.will_wake(cx.waker()));
            if !already_registered {
                waiters.push((self.target_tick, cx.waker().clone()));
            }
            NEXT_WAKE_TICK.fetch_min(self.target_tick, Ordering::Relaxed);
            Poll::Pending
        })
    }
}

pub(crate) fn on_tick() {
    let current = TICKS.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    if current < NEXT_WAKE_TICK.load(Ordering::Relaxed) {
        return;
    }

    let mut to_wake: [Option<Waker>; MAX_WAKE_BATCH] = [const { None }; MAX_WAKE_BATCH];
    let mut wake_count = 0usize;

    if let Some(mut waiters) = WAITERS.try_lock() {
        let mut next_min = u64::MAX;
        let mut idx = 0;
        while idx < waiters.len() {
            if waiters[idx].0 <= current && wake_count < MAX_WAKE_BATCH {
                let (_, waker) = waiters.swap_remove(idx);
                to_wake[wake_count] = Some(waker);
                wake_count += 1;
            } else {
                if waiters[idx].0 < next_min {
                    next_min = waiters[idx].0;
                }
                idx += 1;
            }
        }
        NEXT_WAKE_TICK.store(next_min, Ordering::Relaxed);
    }

    for waker in to_wake.into_iter().take(wake_count).flatten() {
        waker.wake();
    }
}
