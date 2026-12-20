//! Stop background requests before TLS teardown.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;
/// True once the main command finished and background TLS threads should stop
/// starting new requests before process exit.
static BACKGROUND_EXITING: AtomicBool = AtomicBool::new(false);

/// Count of active background threads that may execute `aws-lc` TLS calls.
/// Checked lock-free on the common exit path when no background thread ran.
static ACTIVE_BACKGROUND_TLS: AtomicUsize = AtomicUsize::new(0);

/// Synchronization for waiting until active background TLS threads leave
/// `aws-lc` before `exit()` runs C destructors.
static BACKGROUND_TLS_DONE: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();

/// Maximum time to wait for an in-flight background TLS request at exit.
/// Both telemetry and update-check requests cap their total timeout at 1s.
const BACKGROUND_TLS_EXIT_WAIT: Duration = Duration::from_secs(2);

fn background_tls_sync() -> &'static (Mutex<usize>, Condvar) {
    BACKGROUND_TLS_DONE.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

/// True when the process is exiting and background HTTP loops should stop.
pub fn background_exiting() -> bool {
    BACKGROUND_EXITING.load(Ordering::Acquire)
}

/// Guard that tracks a detached thread running `aws-lc` TLS operations.
///
/// Acquire the guard before spawning the thread and move it into the thread
/// closure so [`wait_for_background_tls`] waits until the thread finishes.
pub struct BackgroundTlsGuard;

impl BackgroundTlsGuard {
    #[must_use]
    pub fn enter() -> Self {
        let (lock, _) = background_tls_sync();
        let mut active = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active += 1;
        ACTIVE_BACKGROUND_TLS.fetch_add(1, Ordering::AcqRel);
        drop(active);
        Self
    }
}

impl Drop for BackgroundTlsGuard {
    fn drop(&mut self) {
        let (lock, cvar) = background_tls_sync();
        let mut active = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = active.saturating_sub(1);
        let remaining = *active;
        ACTIVE_BACKGROUND_TLS.fetch_sub(1, Ordering::AcqRel);
        drop(active);
        if remaining == 0 {
            cvar.notify_all();
        }
    }
}

/// Signal background HTTP loops to stop and wait until in-flight background
/// TLS threads leave `aws-lc`.
///
/// On Unix, libc `exit()` runs C destructors while other threads still run.
/// `aws-lc` destroys its global `CRYPTO_MUTEX` during `exit()`, which causes
/// an active background TLS thread to abort with `SIGABRT`.
pub fn wait_for_background_tls(code: std::process::ExitCode) -> std::process::ExitCode {
    BACKGROUND_EXITING.store(true, Ordering::Release);
    wait_for_background_tls_for(BACKGROUND_TLS_EXIT_WAIT);
    code
}

fn wait_for_background_tls_for(timeout: Duration) {
    if ACTIVE_BACKGROUND_TLS.load(Ordering::Acquire) == 0 {
        return;
    }
    let (lock, cvar) = background_tls_sync();
    let active = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _ = cvar
        .wait_timeout_while(active, timeout, |count| *count > 0)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    #[test]
    fn background_tls_wait_blocks_until_active_guard_drops() {
        let guard = BackgroundTlsGuard::enter();
        let started = Instant::now();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            drop(guard);
        });
        wait_for_background_tls_for(Duration::from_secs(2));
        let elapsed = started.elapsed();
        releaser.join().expect("join releaser");
        assert!(
            elapsed >= Duration::from_millis(30),
            "returned before the active guard dropped ({elapsed:?})"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "waited past the guard drop ({elapsed:?})"
        );
    }
}
