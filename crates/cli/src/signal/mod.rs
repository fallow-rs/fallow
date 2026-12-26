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
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

#[cfg(all(debug_assertions, unix))]
pub use fallow_process::ScopedChild;

/// Compatibility namespace for existing CLI subprocess call sites. The
/// implementation is owned by the lower `fallow-process` crate.
pub mod scoped_child {
    pub use fallow_process::output;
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

/// The side that decided the exit code of the process first. A report names
/// the exit code, so the code must not change after the command wrote it.
#[derive(Clone, Copy)]
enum ExitOwner {
    /// The command wrote this code in its report.
    Command,
    /// A signal ends the process with this code.
    Signal(i32),
}

static EXIT_OWNER: Mutex<Option<ExitOwner>> = Mutex::new(None);

fn exit_owner() -> MutexGuard<'static, Option<ExitOwner>> {
    EXIT_OWNER.lock().unwrap_or_else(PoisonError::into_inner)
}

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

/// Decides the exit code that a command writes in its report, and gives it.
///
/// A signal that came first wins, so the result is then `128 + signum`. A
/// first signal after this call lets the command finish its output and end the
/// process with `code`. The command can call this again with another code when
/// its output fails.
pub fn commit_exit_code(code: u8) -> u8 {
    let mut owner = exit_owner();
    if let Some(ExitOwner::Signal(signal)) = *owner {
        return u8::try_from(signal).unwrap_or(code);
    }
    *owner = Some(ExitOwner::Command);
    code
}

/// Makes a signal the owner of the exit code. `None` for the first signal when
/// the command wrote its exit code before it. A later signal always ends the
/// process.
fn claim_exit(exit_code: i32, first: bool) -> Option<PendingExit> {
    let mut owner = exit_owner();
    if first && matches!(*owner, Some(ExitOwner::Command)) {
        return None;
    }
    owner.get_or_insert(ExitOwner::Signal(exit_code));
    // Under the lock: a command that gets the code of the signal must also see
    // the pending exit, or it can end the process with its own code.
    let pending = PendingExit::start();
    drop(owner);
    Some(pending)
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
/// thread after the drain. A second signal ends the process at once. When the
/// command already wrote its exit code in a report, the first signal lets it
/// end with that code.
fn handle_signal(exit_code: i32) {
    let first = SIGNALS.fetch_add(1, Ordering::SeqCst) == 0;
    // Read the mode before the shutdown flag: the watch loop ends on the
    // flag and leaves graceful mode, and this signal must still count as a
    // graceful one.
    let graceful = GRACEFUL.load(Ordering::SeqCst);
    SHUTDOWN.store(true, Ordering::SeqCst);
    if graceful {
        fallow_process::drain_and_kill();
        return;
    }
    let pending = claim_exit(exit_code, first);
    fallow_process::drain_and_kill();
    if let Some(mut pending) = pending {
        // The drain returned, so the exit below follows.
        pending.drained = true;
        if first && fallow_process::reports_on_signal() && !wait_for_report(REPORT_WAIT) {
            // A later signal ends the process.
            park_forever();
        }
    } else {
        outlast_command();
    }
    // Each signal runs on its own thread. Two threads in `exit` at one time
    // are undefined behavior, so only the first thread here ends the
    // process.
    if EXITING.swap(true, Ordering::SeqCst) {
        park_forever();
    }
    let _ = crate::ext_dispatch::wait_for_background_tls(std::process::ExitCode::FAILURE);
    #[expect(
        clippy::exit,
        reason = "signal handler MUST terminate the process; that is the entire point of the path"
    )]
    std::process::exit(exit_code);
}

/// Lets a command that wrote its exit code end the process with that code.
/// Returns only when the command does not end in time, for example because
/// nothing reads its stdout. The signal then ends the process.
fn outlast_command() {
    if !wait_for_report(REPORT_WAIT) {
        park_forever();
    }
    let mut pending = PendingExit::start();
    if MAIN_DONE.load(Ordering::SeqCst) {
        drop(pending);
        park_forever();
    }
    pending.drained = true;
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
}
