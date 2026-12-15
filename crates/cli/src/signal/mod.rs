//! Process-wide signal handling and scoped child-process registry.
//!
//! On SIGINT or SIGTERM (Unix) and the equivalent console-control events on
//! Windows, fallow's default unwind drops `std::process::Child` handles
//! without killing the underlying children. The `fallow-cov` sidecar,
//! `npm install -g`, and self-invoked `fallow health` can run for minutes
//! and accumulate as orphan processes when the user hits Ctrl+C.
//!
//! This module installs a single handler (see `install_handlers`) that on
//! signal delivery: kills every `ScopedChild` currently registered, drains
//! them with a bounded budget (500ms Unix, 1500ms Windows), and exits with
//! the conventional 128+signum exit code (130 for SIGINT, 143 for SIGTERM).
//!
//! Watch mode opts into cooperative shutdown via `set_graceful_mode`: the
//! handler then only flips the shutdown flag and returns, letting the watch
//! loop exit cleanly with code 0 because Ctrl+C is its documented
//! termination path. Other commands keep the forceful 128+signum behavior.
//!
//! See `.plans/issue-477-signal-handlers.md` for the design rationale and
//! `crates/lsp/src/main.rs` for the LSP-side cooperative cancellation.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

pub use fallow_process::ScopedChild;

/// Compatibility namespace for existing CLI subprocess call sites. The
/// implementation is owned by the lower `fallow-process` crate.
pub mod scoped_child {
    pub use fallow_process::output;
    #[cfg(feature = "coverage")]
    pub use fallow_process::status;
}

/// True once a termination signal has been observed.
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

/// True when a cooperative consumer (`fallow watch`) is active. The handler
/// then flips `SHUTDOWN` and returns instead of killing children and
/// exiting; the consumer is responsible for clean teardown.
static GRACEFUL: AtomicBool = AtomicBool::new(false);

/// True once a signal handler decided to end the process with `exit`.
/// [`after_pending_exit`] reads it.
static SIGNAL_EXIT_PENDING: AtomicBool = AtomicBool::new(false);

/// True once a signal thread began to end the process.
static EXITING: AtomicBool = AtomicBool::new(false);

/// The count of termination signals that the process got.
static SIGNALS: AtomicUsize = AtomicUsize::new(0);

/// True once the main thread passed its exit code to [`after_pending_exit`].
/// A command that prints a report on a signal printed it by then.
static MAIN_DONE: AtomicBool = AtomicBool::new(false);

/// How long the signal handler waits for the report of a command that prints
/// one on a signal (see `fallow_process::report_on_signal`). The command
/// returns soon after the children end, so the wait ends early in practice.
/// A second signal ends the wait at once.
const REPORT_WAIT: Duration = Duration::from_secs(10);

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
    BACKGROUND_EXITING.load(Ordering::Acquire) || SHUTDOWN.load(Ordering::Acquire)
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

/// Idempotency guard for `install_handlers`. Repeated calls (e.g. when
/// `run_watch` reinstalls the handler) are silently no-ops.
static INSTALLED: OnceLock<()> = OnceLock::new();

/// Install the signal handler. Idempotent; safe to call multiple times.
/// Returns the original error from the underlying primitive on first call
/// failure.
pub fn install_handlers() -> std::io::Result<()> {
    if INSTALLED.get().is_some() {
        return Ok(());
    }
    let result = platform_install();
    if result.is_ok() {
        let _ = INSTALLED.set(());
    }
    result
}

/// Install a panic hook that kills every registered child after the previous
/// hook reports the panic. Idempotent.
///
/// The release binary aborts on a panic, so no `Drop` runs. A child in its
/// own process group, such as a mutation companion, then survives fallow
/// without this hook.
pub fn install_panic_drain() {
    static PANIC_HOOK: OnceLock<()> = OnceLock::new();
    PANIC_HOOK.get_or_init(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            previous(info);
            fallow_process::try_drain_and_kill();
        }));
    });
}

/// True after a signal has been observed. Read by long-running loops
/// (currently `fallow watch`) to break out cooperatively.
pub fn is_shutting_down() -> bool {
    SHUTDOWN.load(Ordering::SeqCst)
}

/// Enter cooperative shutdown mode. Subsequent signals set `SHUTDOWN`
/// without killing children or calling `exit()`. The caller is responsible
/// for polling `is_shutting_down()` and exiting cleanly.
pub fn set_graceful_mode() {
    GRACEFUL.store(true, Ordering::SeqCst);
}

/// Leave cooperative shutdown mode. Subsequent signals revert to the
/// forceful behavior (kill registered children, `exit(128 + signum)`).
pub fn clear_graceful_mode() {
    GRACEFUL.store(false, Ordering::SeqCst);
}

/// RAII guard that calls `set_graceful_mode` on construction and
/// `clear_graceful_mode` on drop. Used by `run_watch` so any return path
/// (success, panic-with-unwind in debug, early return on config error)
/// restores forceful-exit behavior for the next command.
pub struct GracefulModeGuard;

impl GracefulModeGuard {
    pub fn new() -> Self {
        set_graceful_mode();
        Self
    }
}

impl Default for GracefulModeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GracefulModeGuard {
    fn drop(&mut self) {
        clear_graceful_mode();
    }
}

/// Sets `SIGNAL_EXIT_PENDING` and clears it again on a drop. A panic in the drain
/// of a debug build unwinds the signal thread, and the drop then frees a
/// main thread that waits in [`after_pending_exit`].
struct PendingExit {
    drained: bool,
}

impl PendingExit {
    fn start() -> Self {
        SIGNAL_EXIT_PENDING.store(true, Ordering::SeqCst);
        Self { drained: false }
    }
}

impl Drop for PendingExit {
    fn drop(&mut self) {
        if !self.drained {
            SIGNAL_EXIT_PENDING.store(false, Ordering::SeqCst);
        }
    }
}

/// True when a signal handler is about to end the process.
///
/// The handler sets this before it kills the child processes. An error that
/// the command sees after that point (for example a child that exited) comes
/// from the signal, so the command must not report it.
pub fn exit_pending() -> bool {
    SIGNAL_EXIT_PENDING.load(Ordering::SeqCst)
}

/// Blocks for good when a signal handler is about to end the process.
///
/// The drain can take up to its budget. In that time the command can end
/// quickly, because no new child process can start. A return from `main`
/// would then end the process with the exit code of the command instead
/// of `128 + signum`. The main thread passes its exit code through this
/// before it returns.
pub fn after_pending_exit(code: std::process::ExitCode) -> std::process::ExitCode {
    MAIN_DONE.store(true, Ordering::SeqCst);
    while SIGNAL_EXIT_PENDING.load(Ordering::SeqCst) {
        std::thread::park_timeout(std::time::Duration::from_millis(50));
    }
    code
}

#[cfg(unix)]
fn platform_install() -> std::io::Result<()> {
    unix::install()
}

#[cfg(windows)]
fn platform_install() -> std::io::Result<()> {
    windows::install()
}

#[cfg(not(any(unix, windows)))]
fn platform_install() -> std::io::Result<()> {
    Ok(())
}

/// Mark shutdown, drain the registry (kills every registered child
/// regardless of mode so in-flight subprocesses do not survive the
/// signal), then either exit (default) or return for cooperative
/// consumers in graceful mode (`fallow watch`).
///
/// Graceful mode MUST still drain children: watch's `analyze_and_
/// report` spawns git subprocesses (via `fallow_engine::changed_files`
/// and `fallow_engine::churn`) that need reaping mid-analysis. Without
/// drain, a Ctrl+C during analysis would let the parent return from
/// the inner pass only after every git child completed naturally,
/// defeating the entire "Ctrl+C reaps in-flight git work" contract.
/// Invoked by the platform-specific handler thread, one thread for each
/// signal.
///
/// A command that prints a report on a signal (`fallow mutation` during its
/// mutant runs) gets time to print it: the first signal waits for the main
/// thread after the drain. A second signal ends the process at once.
fn handle_signal(exit_code: i32) {
    let first = SIGNALS.fetch_add(1, Ordering::SeqCst) == 0;
    // Read the mode before the shutdown flag: the watch loop ends on the
    // flag and leaves graceful mode, and this signal must still count as a
    // graceful one.
    let graceful = GRACEFUL.load(Ordering::SeqCst);
    SHUTDOWN.store(true, Ordering::SeqCst);
    let mut pending = (!graceful).then(PendingExit::start);
    fallow_process::drain_and_kill();
    // The drain returned, so the exit below follows.
    if let Some(pending) = pending.as_mut() {
        pending.drained = true;
    }
    if graceful {
        return;
    }
    if first && fallow_process::reports_on_signal() && !wait_for_report(REPORT_WAIT) {
        // A later signal ends the process.
        park_forever();
    }
    // Each signal runs on its own thread. Two threads in `exit` at one time
    // are undefined behavior, so only the first thread here ends the
    // process.
    if EXITING.swap(true, Ordering::SeqCst) {
        park_forever();
    }
    BACKGROUND_EXITING.store(true, Ordering::Release);
    wait_for_background_tls_for(BACKGROUND_TLS_EXIT_WAIT);
    #[expect(
        clippy::exit,
        reason = "signal handler MUST terminate the process; that is the entire point of the path"
    )]
    std::process::exit(exit_code);
}

/// Blocks the calling thread until the process ends.
fn park_forever() -> ! {
    loop {
        std::thread::park();
    }
}

/// Waits until the main thread printed its report, at most `limit`. False
/// when a later signal came first: its thread ends the process.
fn wait_for_report(limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    while !MAIN_DONE.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        if SIGNALS.load(Ordering::SeqCst) > 1 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn graceful_mode_guard_sets_and_clears() {
        assert!(!GRACEFUL.load(Ordering::SeqCst));
        {
            let _g = GracefulModeGuard::new();
            assert!(GRACEFUL.load(Ordering::SeqCst));
        }
        assert!(!GRACEFUL.load(Ordering::SeqCst));
    }

    /// A drain that panics must not leave the main thread waiting forever.
    #[test]
    fn a_pending_exit_that_unwinds_frees_the_main_thread() {
        let unwound = std::panic::catch_unwind(|| {
            let _pending = PendingExit::start();
            assert!(SIGNAL_EXIT_PENDING.load(Ordering::SeqCst));
            panic!("the drain panics");
        });
        assert!(unwound.is_err());
        assert!(!SIGNAL_EXIT_PENDING.load(Ordering::SeqCst));
        let _ = after_pending_exit(std::process::ExitCode::SUCCESS);
    }

    #[test]
    fn install_handlers_is_idempotent() {
        let _ = install_handlers();
        assert!(install_handlers().is_ok());
    }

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
