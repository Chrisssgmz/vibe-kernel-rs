use alloc::collections::VecDeque;
use alloc::sync::Arc;

use abi::Errno;
use spin::Mutex;
use x86_64::instructions::interrupts;

/// Maximum buffered bytes held inside an anonymous kernel pipe.
pub const PIPE_CAPACITY: usize = 4096;

#[derive(Debug)]
struct PipeInner {
    buf: VecDeque<u8>,
    readers: usize,
    writers: usize,
}

/// Read end of an anonymous kernel IPC pipe. Dropping the last reader causes
/// subsequent writes to return [`Errno::BrokenPipe`].
#[derive(Debug)]
pub struct PipeReader(Arc<Mutex<PipeInner>>);

/// Write end of an anonymous kernel IPC pipe. Dropping the last writer causes
/// subsequent reads on an empty pipe to return `Ok(0)` (EOF).
#[derive(Debug)]
pub struct PipeWriter(Arc<Mutex<PipeInner>>);

impl Clone for PipeReader {
    fn clone(&self) -> Self {
        interrupts::without_interrupts(|| {
            self.0.lock().readers += 1;
        });
        Self(Arc::clone(&self.0))
    }
}

impl Drop for PipeReader {
    fn drop(&mut self) {
        interrupts::without_interrupts(|| {
            let mut inner = self.0.lock();
            inner.readers = inner.readers.saturating_sub(1);
        });
    }
}

impl Clone for PipeWriter {
    fn clone(&self) -> Self {
        interrupts::without_interrupts(|| {
            self.0.lock().writers += 1;
        });
        Self(Arc::clone(&self.0))
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        interrupts::without_interrupts(|| {
            let mut inner = self.0.lock();
            inner.writers = inner.writers.saturating_sub(1);
        });
    }
}

/// Allocates a new anonymous pipe returning its `(read_end, write_end)` handles.
pub fn create_pipe() -> (PipeReader, PipeWriter) {
    let inner = Arc::new(Mutex::new(PipeInner {
        buf: VecDeque::with_capacity(256),
        readers: 1,
        writers: 1,
    }));
    (PipeReader(Arc::clone(&inner)), PipeWriter(inner))
}

impl PipeReader {
    /// Reads up to `dst.len()` bytes from the pipe without blocking.
    /// Returns `Ok(0)` on EOF (`writers == 0` and buffer empty), or
    /// `Err(Errno::WouldBlock)` when empty with live writers remaining.
    pub fn read(&self, dst: &mut [u8]) -> Result<usize, Errno> {
        if dst.is_empty() {
            return Ok(0);
        }
        interrupts::without_interrupts(|| {
            let mut inner = self.0.lock();
            if !inner.buf.is_empty() {
                let mut count = 0usize;
                for slot in dst.iter_mut() {
                    match inner.buf.pop_front() {
                        Some(b) => {
                            *slot = b;
                            count += 1;
                        }
                        None => break,
                    }
                }
                Ok(count)
            } else if inner.writers == 0 {
                Ok(0)
            } else {
                Err(Errno::WouldBlock)
            }
        })
    }
}

impl PipeWriter {
    /// Writes up to `src.len()` bytes into the pipe without blocking.
    /// Returns `Err(Errno::BrokenPipe)` if all readers have closed, or
    /// `Err(Errno::WouldBlock)` if the pipe buffer is currently full.
    pub fn write(&self, src: &[u8]) -> Result<usize, Errno> {
        interrupts::without_interrupts(|| {
            let mut inner = self.0.lock();
            if inner.readers == 0 {
                return Err(Errno::BrokenPipe);
            }
            if src.is_empty() {
                return Ok(0);
            }
            let space = PIPE_CAPACITY.saturating_sub(inner.buf.len());
            if space == 0 {
                return Err(Errno::WouldBlock);
            }
            let to_write = src.len().min(space);
            inner.buf.extend(&src[..to_write]);
            Ok(to_write)
        })
    }
}
