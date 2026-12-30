use core::pin::Pin;
use core::task::{Context, Poll};

use crossbeam_queue::ArrayQueue;
use futures_util::stream::{Stream, StreamExt};
use futures_util::task::AtomicWaker;
use pc_keyboard::{DecodedKey, HandleControl, Keyboard, ScancodeSet1, layouts};
use spin::{Lazy, Mutex, Once};
use x86_64::instructions::interrupts;
use x86_64::instructions::port::Port;

const PS2_DATA_PORT: u16 = 0x60;
const SCANCODE_QUEUE_CAPACITY: usize = 100;
const STDIN_QUEUE_CAPACITY: usize = 256;

static SCANCODE_QUEUE: Once<ArrayQueue<u8>> = Once::new();
static STDIN_QUEUE: Once<ArrayQueue<u8>> = Once::new();
static WAKER: AtomicWaker = AtomicWaker::new();

static KEYBOARD: Lazy<Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>>> = Lazy::new(|| {
    Mutex::new(Keyboard::new(
        ScancodeSet1::new(),
        layouts::Us104Key,
        HandleControl::Ignore,
    ))
});

/// Initializes the lock-free PS/2 scancode and `FD_STDIN` queues once the
/// kernel heap is available so IRQ 1 captures keystrokes immediately.
pub fn init_queues() {
    SCANCODE_QUEUE.call_once(|| ArrayQueue::new(SCANCODE_QUEUE_CAPACITY));
    STDIN_QUEUE.call_once(|| ArrayQueue::new(STDIN_QUEUE_CAPACITY));
}

/// Pushes a decoded input byte into the lock-free `FD_STDIN` buffer.
pub fn push_stdin_byte(byte: u8) {
    let queue = STDIN_QUEUE.call_once(|| ArrayQueue::new(STDIN_QUEUE_CAPACITY));
    let _ = queue.push(byte);
}

/// Pops a decoded input byte from `FD_STDIN` without blocking.
pub fn try_pop_stdin_byte() -> Option<u8> {
    STDIN_QUEUE.get().and_then(|q| q.pop())
}

/// Returns `true` if at least one decoded byte is waiting in `FD_STDIN`.
pub fn has_stdin_bytes() -> bool {
    STDIN_QUEUE.get().is_some_and(|q| !q.is_empty())
}

/// Drains any pending raw PS/2 scancodes captured by IRQ 1, decodes them into
/// UTF-8 bytes (`'\n'`, `'\x08'`, printable characters), and pushes them into
/// `STDIN_QUEUE` for Ring 3 `sys_read(FD_STDIN)`.
pub fn drain_scancodes_to_stdin() {
    let Some(queue) = SCANCODE_QUEUE.get() else {
        return;
    };
    while let Some(scancode) = queue.pop() {
        if let Some(DecodedKey::Unicode(character)) = decode_scancode(scancode) {
            let mut utf8 = [0u8; 4];
            for &b in character.encode_utf8(&mut utf8).as_bytes() {
                push_stdin_byte(b);
            }
        }
    }
}

/// Pushes a raw PS/2 scancode into the lock-free queue and wakes any waiting
/// stream consumer. Safe to invoke from IRQ 1 without locking VGA/UART.
pub fn add_scancode(scancode: u8) {
    if let Some(queue) = SCANCODE_QUEUE.get()
        && queue.push(scancode).is_ok()
    {
        WAKER.wake();
    }
}

pub struct ScancodeStream {
    _private: (),
}

impl Default for ScancodeStream {
    fn default() -> Self {
        Self::new()
    }
}

impl ScancodeStream {
    pub fn new() -> Self {
        SCANCODE_QUEUE.call_once(|| ArrayQueue::new(SCANCODE_QUEUE_CAPACITY));
        Self { _private: () }
    }
}

impl Stream for ScancodeStream {
    type Item = u8;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let queue = SCANCODE_QUEUE
            .get()
            .expect("SCANCODE_QUEUE must be initialized by ScancodeStream::new");

        if let Some(scancode) = queue.pop() {
            return Poll::Ready(Some(scancode));
        }

        WAKER.register(cx.waker());
        match queue.pop() {
            Some(scancode) => {
                WAKER.take();
                Poll::Ready(Some(scancode))
            }
            None => Poll::Pending,
        }
    }
}

pub fn decode_scancode(scancode: u8) -> Option<DecodedKey> {
    interrupts::without_interrupts(|| {
        let mut keyboard = KEYBOARD.lock();
        if let Ok(Some(key_event)) = keyboard.add_byte(scancode) {
            keyboard.process_keyevent(key_event)
        } else {
            None
        }
    })
}

pub(crate) fn on_interrupt() {
    // SAFETY: Port `0x60` is the standard PS/2 keyboard controller data port.
    // Reading it inside the IRQ 1 handler retrieves the pending scancode byte
    // and clears the controller output buffer without affecting kernel memory.
    let scancode: u8 = unsafe {
        let mut port = Port::new(PS2_DATA_PORT);
        port.read()
    };
    add_scancode(scancode);
}

/// Ring 0 diagnostic consumer task that decodes scancodes outside IRQ context.
pub async fn print_keypresses() {
    let mut scancodes = ScancodeStream::new();

    while let Some(scancode) = scancodes.next().await {
        if let Some(key) = decode_scancode(scancode) {
            match key {
                DecodedKey::Unicode(character) => {
                    let mut utf8 = [0u8; 4];
                    for &b in character.encode_utf8(&mut utf8).as_bytes() {
                        push_stdin_byte(b);
                    }
                    crate::print!("{character}");
                    crate::serial_print!("{character}");
                }
                DecodedKey::RawKey(raw_key) => {
                    crate::print!("{raw_key:?}");
                    crate::serial_print!("{raw_key:?}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_case]
    fn test_keyboard_scancode_decode() {
        // Set 1: 'a' press (0x1E), 'a' release (0x9E)
        assert_eq!(decode_scancode(0x1E), Some(DecodedKey::Unicode('a')));
        assert_eq!(decode_scancode(0x9E), None);

        // Set 1: Left Shift press (0x2A), 'a' press (0x1E) -> 'A', releases
        assert_eq!(
            decode_scancode(0x2A),
            Some(DecodedKey::RawKey(pc_keyboard::KeyCode::LShift))
        );
        assert_eq!(decode_scancode(0x1E), Some(DecodedKey::Unicode('A')));
        assert_eq!(decode_scancode(0x9E), None);
        assert_eq!(decode_scancode(0xAA), None);
    }
}
