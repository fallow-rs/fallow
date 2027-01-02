//! Bounded collection of a child's output pipe on a background thread.
//!
//! A descendant that left the process tree can hold a pipe open after the
//! child exits, so a reader that waits for the end of the pipe can block
//! forever. The collector waits for a limited time and then detaches its
//! thread. It also limits the memory that a noisy child can use.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The number of bytes that a capture keeps from one pipe by default.
pub const DEFAULT_MAX_CAPTURE_BYTES: usize = 16 * 1024 * 1024;
/// How long a capture waits for the end of the pipes after the child exits.
/// A pipe that is still open then belongs to a descendant.
pub const POST_EXIT_DRAIN_GRACE: Duration = Duration::from_millis(200);
/// How long a capture waits for the end of the pipes after it terminates the
/// process tree. A pipe that is still open then belongs to a process outside
/// the tree.
pub const POST_KILL_DRAIN_GRACE: Duration = Duration::from_millis(500);

const READ_BUFFER_BYTES: usize = 8192;

/// The output of one pipe, which a background thread reads. Drop detaches the
/// thread, which then closes the pipe after its next read.
pub struct PipeCollector {
    shared: Arc<Shared>,
    /// Disconnects at the end of the pipe. `None` when there is no pipe.
    done: Option<mpsc::Receiver<()>>,
}

#[derive(Default)]
struct Shared {
    bytes: Mutex<Vec<u8>>,
    stop: AtomicBool,
    truncated: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Vec<u8>> {
        self.bytes.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Keeps the part of `chunk` that fits in `max_bytes`.
    fn push(&self, chunk: &[u8], max_bytes: usize) {
        let mut bytes = self.lock();
        let kept = chunk.len().min(max_bytes.saturating_sub(bytes.len()));
        // Set the flag under the lock, so that a reader of the bytes sees it.
        if kept < chunk.len() {
            self.truncated.store(true, Ordering::Relaxed);
        }
        bytes.extend_from_slice(&chunk[..kept]);
    }
}

impl PipeCollector {
    /// Waits up to `timeout` for the end of the pipe. True when the pipe
    /// ended, also on a later call.
    #[must_use]
    pub fn wait_done(&self, timeout: Duration) -> bool {
        self.done
            .as_ref()
            .is_none_or(|done| done.recv_timeout(timeout) != Err(RecvTimeoutError::Timeout))
    }

    /// Takes the bytes that the collector kept so far.
    #[must_use]
    pub fn take_bytes(&self) -> Vec<u8> {
        std::mem::take(&mut *self.shared.lock())
    }

    /// Waits up to `timeout` for the end of the pipe, returns the kept bytes
    /// and detaches the reader thread. A caller that needs
    /// [`PipeCollector::truncated`] calls [`PipeCollector::wait_done`] and
    /// [`PipeCollector::take_bytes`] instead.
    #[must_use]
    pub fn finish(self, timeout: Duration) -> Vec<u8> {
        let _ = self.wait_done(timeout);
        self.take_bytes()
    }

    /// True when the child wrote more bytes than the collector keeps.
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.shared.truncated.load(Ordering::Relaxed)
    }
}

impl Drop for PipeCollector {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts a thread that reads `pipe` to its end and keeps the first
/// `max_bytes` bytes.
///
/// The thread reads and discards the remaining bytes, so a child that writes
/// more does not block on a full pipe and does not get `SIGPIPE`. Without a
/// pipe, the collector is done at once and holds no bytes.
pub fn spawn_pipe_collector<R: Read + Send + 'static>(
    pipe: Option<R>,
    max_bytes: usize,
) -> PipeCollector {
    let shared = Arc::new(Shared::default());
    let done = pipe.map(|pipe| {
        let (done_tx, done) = mpsc::channel::<()>();
        let shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            read_to_end(pipe, max_bytes, &shared);
            drop(done_tx);
        });
        done
    });
    PipeCollector { shared, done }
}

fn read_to_end(mut pipe: impl Read, max_bytes: usize, shared: &Shared) {
    let mut buffer = [0_u8; READ_BUFFER_BYTES];
    while !shared.stop.load(Ordering::Relaxed) {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => shared.push(&buffer[..read], max_bytes),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn a_noisy_pipe_keeps_the_first_bytes_and_drains_the_rest() {
        let limit = READ_BUFFER_BYTES + 10;
        let noisy = io::repeat(b'a').take(1024 * 1024);
        let collector = spawn_pipe_collector(Some(noisy), limit);
        assert!(collector.wait_done(WAIT), "the reader stops at the limit");
        assert!(collector.wait_done(Duration::ZERO), "done is not stable");
        assert!(collector.truncated());
        assert_eq!(collector.take_bytes(), vec![b'a'; limit]);
    }

    #[test]
    fn output_of_exactly_the_limit_is_not_truncated() {
        let collector = spawn_pipe_collector(Some(&b"four"[..]), 4);
        assert!(collector.wait_done(WAIT));
        assert!(!collector.truncated());
        assert_eq!(collector.finish(WAIT), b"four");
    }
}
