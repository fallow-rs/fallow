//! Process-wide registry of live spawned-child PIDs.
//!
//! Keyed by a monotonic `AtomicU64` counter rather than `Child::id()`
//! because POSIX recycles PIDs aggressively on long-running runners; a
//! recycled PID would collide with a previously-deregistered entry.
//!
//! Stores termination targets (not `Child` handles): the `ScopedChild` wrapper
//! owns the `Child` outright so it can call `wait_with_output` / `wait`
//! normally. Most children register one PID; subprocess wrappers can register
//! a dedicated process tree so signal cleanup also terminates descendants.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use crate::process_tree::ProcessTree;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static REGISTRY: OnceLock<Mutex<FxHashMap<u64, KillTarget>>> = OnceLock::new();

#[derive(Clone)]
enum KillTarget {
    Process(u32),
    ProcessTree(ProcessTreeHandle),
}

pub type ProcessTreeHandle = Arc<ProcessTree>;

/// One-shot guard: repeated signals during drain (signal storm) no-op
/// the second-and-onwards entries.
static DRAINING: AtomicU64 = AtomicU64::new(0);

/// True after a drain deleted the registered paths.
static DRAINED: AtomicBool = AtomicBool::new(false);

/// The time that a second drain waits for the first one, on top of the drain
/// budget: the path deletion tries each path for up to half a second.
const DRAIN_WAIT_EXTRA: Duration = Duration::from_secs(2);

fn registry() -> &'static Mutex<FxHashMap<u64, KillTarget>> {
    REGISTRY.get_or_init(|| Mutex::new(FxHashMap::default()))
}

/// Register `pid`. Returns a monotonic key the caller stores in their
/// `ScopedChild` for deregister at wait/drop time.
pub fn register(pid: u32) -> u64 {
    register_target(KillTarget::Process(pid))
}

/// Register an owned process tree for process-wide signal cleanup.
pub fn register_process_tree(process_tree: ProcessTreeHandle) -> u64 {
    register_target(KillTarget::ProcessTree(process_tree))
}

/// A target that registers after a drain began misses the drain snapshot,
/// so it is killed at once. The drain sets `DRAINING` before it takes the
/// registry lock for the snapshot, so each target is in the snapshot or
/// sees the flag.
fn register_target(target: KillTarget) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    if let Some(late) = insert_unless_draining(registry(), &DRAINING, id, target) {
        kill_target(&late);
    }
    id
}

/// Inserts `target`, or gives it back when `draining` is set.
fn insert_unless_draining(
    registry: &Mutex<FxHashMap<u64, KillTarget>>,
    draining: &AtomicU64,
    id: u64,
    target: KillTarget,
) -> Option<KillTarget> {
    let mut registry = registry.lock().unwrap_or_else(|e| e.into_inner());
    if draining.load(Ordering::SeqCst) != 0 {
        return Some(target);
    }
    registry.insert(id, target);
    None
}

/// Remove the registry entry for `id`. Idempotent.
pub fn deregister(id: u64) {
    registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id);
}

#[cfg(test)]
pub fn is_registered(id: u64) -> bool {
    registry()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains_key(&id)
}

/// Snapshot every registered PID and kill each. Polls for liveness
/// with a bounded budget. Caller is the platform signal handler thread.
///
/// First-call-wins via the `DRAINING` guard: subsequent invocations
/// during the same shutdown skip the body to avoid re-entering the
/// lock under signal storm.
pub fn drain_and_kill() {
    if !begin_drain() {
        wait_for_drain();
        return;
    }
    crate::cleanup_paths::close_registry();
    let targets: Vec<KillTarget> = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .map(|(_id, target)| target)
        .collect();
    kill_and_wait(&targets);
    crate::cleanup_paths::delete_registered();
    DRAINED.store(true, Ordering::SeqCst);
}

/// Waits until the drain of another thread deleted the registered paths.
/// On Windows each console event calls the handler on its own thread, so a
/// second Ctrl+C can come while the first drain runs. Its exit must not cut
/// that drain short. The wait is bounded: a drain that hangs must not keep
/// the process alive.
fn wait_for_drain() {
    let deadline = Instant::now() + drain_budget() + DRAIN_WAIT_EXTRA;
    while !DRAINED.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Like [`drain_and_kill`], but returns at once when another thread holds
/// the registry lock. A panic hook calls this: a blocking lock would
/// deadlock when the panicking thread itself holds the lock.
pub fn try_drain_and_kill() {
    let targets = match registry().try_lock() {
        Ok(mut guard) => drain_targets(&mut guard),
        Err(TryLockError::Poisoned(error)) => drain_targets(&mut error.into_inner()),
        Err(TryLockError::WouldBlock) => return,
    };
    // Another drain owns the shutdown and deletes the paths after its
    // children end. A deletion here could run under live children.
    let Some(targets) = targets else {
        return;
    };
    kill_and_wait(&targets);
    crate::cleanup_paths::try_delete_registered();
    DRAINED.store(true, Ordering::SeqCst);
}

/// The targets of the registry, or `None` when another drain already began.
fn drain_targets(registry: &mut FxHashMap<u64, KillTarget>) -> Option<Vec<KillTarget>> {
    if !begin_drain() {
        return None;
    }
    crate::cleanup_paths::close_registry();
    Some(registry.drain().map(|(_id, target)| target).collect())
}

/// True after a drain began.
pub fn is_draining() -> bool {
    DRAINING.load(Ordering::SeqCst) != 0
}

fn begin_drain() -> bool {
    DRAINING
        .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

fn kill_and_wait(targets: &[KillTarget]) {
    for target in targets {
        kill_target(target);
    }

    let deadline = Instant::now() + drain_budget();
    while Instant::now() < deadline {
        if !targets.iter().any(target_is_alive) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn kill_target(target: &KillTarget) {
    match target {
        KillTarget::Process(pid) => kill_pid(*pid),
        KillTarget::ProcessTree(process_tree) => {
            let _ = process_tree.terminate();
        }
    }
}

fn target_is_alive(target: &KillTarget) -> bool {
    match target {
        KillTarget::Process(pid) => pid_is_alive(*pid),
        KillTarget::ProcessTree(process_tree) => process_tree.is_alive(),
    }
}

/// The positive process ID for `pid`. `kill` gives `0` and each negative value
/// the meaning of a process group or of all processes.
#[cfg(unix)]
fn signal_pid(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "sending a signal requires libc::kill")]
pub fn kill_pid(pid: u32) {
    let Some(pid) = signal_pid(pid) else {
        return;
    };
    // SAFETY: `kill` takes plain values, and `pid` names one process.
    let _ = unsafe { libc::kill(pid, libc::SIGKILL) };
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "FFI to Win32 OpenProcess/TerminateProcess/CloseHandle; preconditions documented inline"
)]
pub fn kill_pid(pid: u32) {
    use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: OpenProcess takes plain values and returns null on failure.
    let handle: HANDLE = unsafe { OpenProcess(PROCESS_TERMINATE, FALSE, pid) };
    if handle.is_null() {
        return;
    }
    // SAFETY: `handle` is a valid process handle opened with PROCESS_TERMINATE.
    let _ = unsafe { TerminateProcess(handle, crate::process_tree::TERMINATION_EXIT_CODE) };
    // SAFETY: `handle` is valid and this is its only close.
    let _ = unsafe { CloseHandle(handle) };
}

#[cfg(not(any(unix, windows)))]
pub fn kill_pid(_pid: u32) {}

/// Whether `pid` is still running. A zombie counts as exited on Linux and
/// macOS. On another Unix system only a zombie child of this process does.
#[cfg(unix)]
#[expect(unsafe_code, reason = "a process liveness check requires libc::kill")]
pub fn pid_is_alive(pid: u32) -> bool {
    let Some(raw_pid) = signal_pid(pid) else {
        return false;
    };
    #[cfg(target_os = "linux")]
    let running = crate::proc_state::process_is_running(pid);
    #[cfg(target_vendor = "apple")]
    let running = crate::proc_state_apple::process_is_running(raw_pid);
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    let running = None;
    if let Some(running) = running {
        return running;
    }
    if matches!(
        crate::process_tree::child_exited_without_reaping(raw_pid),
        Ok(true)
    ) {
        return false;
    }
    // SAFETY: Signal 0 checks existence without delivering a signal.
    let signaled = unsafe { libc::kill(raw_pid, 0) } == 0;
    // `EPERM` means that the process exists and belongs to another user.
    signaled || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "FFI to Win32 OpenProcess/WaitForSingleObject/CloseHandle; preconditions documented inline"
)]
pub fn pid_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // Without `PROCESS_SYNCHRONIZE` the wait always fails, and an exited
    // process looks alive while another handle to it is open.
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: OpenProcess takes plain values and returns null on failure.
    let handle: HANDLE = unsafe { OpenProcess(access, FALSE, pid) };
    if handle.is_null() {
        return false;
    }
    // SAFETY: `handle` is a valid process handle; a zero timeout only polls.
    let result = unsafe { WaitForSingleObject(handle, 0) };
    // SAFETY: `handle` is valid and this is its only close.
    let _ = unsafe { CloseHandle(handle) };
    result != WAIT_OBJECT_0
}

#[cfg(not(any(unix, windows)))]
pub fn pid_is_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
const fn drain_budget() -> Duration {
    Duration::from_millis(500)
}

#[cfg(windows)]
const fn drain_budget() -> Duration {
    Duration::from_millis(1500)
}

#[cfg(not(any(unix, windows)))]
const fn drain_budget() -> Duration {
    Duration::from_millis(500)
}

#[cfg(test)]
#[cfg_attr(
    any(unix, windows),
    expect(
        clippy::expect_used,
        reason = "test setup failures should fail at the exact setup operation"
    )
)]
mod tests {
    use super::*;

    #[test]
    fn register_deregister_roundtrip() {
        let id = register(42);
        assert!(id > 0);
        assert!(is_registered(id));
        deregister(id);
        assert!(!is_registered(id));
        deregister(id);
        assert!(!is_registered(id));
    }

    /// `Child` keeps its handle after `wait`, so the process object still
    /// exists when the check runs.
    #[cfg(windows)]
    #[test]
    fn an_exited_process_with_an_open_handle_is_not_alive() {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit 0"])
            .spawn()
            .expect("spawn cmd");
        child.wait().expect("wait for cmd");
        assert!(!pid_is_alive(child.id()));
        assert!(pid_is_alive(std::process::id()));
    }

    /// A panic on a thread that holds the registry lock must not deadlock
    /// the panic hook. The hook then skips the cleanup.
    #[test]
    fn try_drain_returns_while_the_lock_is_held() {
        let id = register(42);
        let guard = registry().lock().unwrap_or_else(|error| error.into_inner());
        try_drain_and_kill();
        let still_registered = guard.contains_key(&id);
        drop(guard);
        deregister(id);
        assert!(
            still_registered,
            "a held lock must leave the registry as is"
        );
    }

    #[cfg(unix)]
    #[test]
    fn register_process_tree_roundtrip() {
        let process_tree = Arc::new(ProcessTree::for_pid(42).expect("test process tree"));
        let id = register_process_tree(Arc::clone(&process_tree));
        assert!(id > 0);
        assert!(matches!(
            registry()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&id),
            Some(KillTarget::ProcessTree(registered))
                if Arc::ptr_eq(registered, &process_tree)
        ));
        deregister(id);
    }

    #[cfg(unix)]
    #[test]
    fn process_tree_target_terminates_descendants() {
        use std::fs;

        let root = tempfile::tempdir().expect("temporary process-tree root");
        let mut command = std::process::Command::new("sh");
        command
            .args([
                "-c",
                "sleep 600 & child=$!; printf '%s' \"$child\" > child.pid.tmp && mv child.pid.tmp child.pid; wait \"$child\"",
            ])
            .current_dir(root.path());
        crate::process_tree::configure_std_command(&mut command);
        let mut leader = command.spawn().expect("spawn process tree");
        let process_tree = Arc::new(ProcessTree::for_std_child(&leader).expect("own process tree"));
        let pid_path = root.path().join("child.pid");
        // Loaded CI runners can take multi-second pauses before the shell
        // writes the pid file; poll with generous headroom and require
        // non-empty content so a mid-write read cannot race the parse
        // (issue #2112 family, Linux leg).
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut pid_text = String::new();
        while Instant::now() < deadline {
            if let Ok(contents) = fs::read_to_string(&pid_path)
                && !contents.trim().is_empty()
            {
                pid_text = contents;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let child_pid = pid_text
            .trim()
            .parse::<u32>()
            .expect("numeric descendant pid");

        kill_target(&KillTarget::ProcessTree(process_tree));
        let _ = leader.wait();
        let deadline = Instant::now() + Duration::from_secs(10);
        while pid_is_alive(child_pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!pid_is_alive(child_pid), "descendant survived tree cleanup");
    }

    /// Poll `alive` for a bounded time and return its last answer.
    #[cfg(unix)]
    fn still_alive_after_grace(alive: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        alive()
    }

    // The drain loop must not wait for a killed child that nobody has reaped
    // yet: a zombie has already exited.
    #[cfg(unix)]
    #[test]
    fn killed_unreaped_process_target_is_not_alive() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let target = KillTarget::Process(child.id());
        assert!(target_is_alive(&target), "running target counts as exited");

        kill_target(&target);
        let alive = still_alive_after_grace(|| target_is_alive(&target));
        let _ = child.wait();

        assert!(!alive, "killed and unreaped child still counts as alive");
    }

    #[cfg(unix)]
    #[test]
    fn killed_unreaped_process_tree_target_is_not_alive() {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "sleep 30 & wait"]);
        crate::process_tree::configure_std_command(&mut command);
        let mut leader = command.spawn().expect("spawn process tree");
        let target = KillTarget::ProcessTree(Arc::new(
            ProcessTree::for_std_child(&leader).expect("own process tree"),
        ));
        assert!(target_is_alive(&target), "running target counts as exited");

        kill_target(&target);
        let alive = still_alive_after_grace(|| target_is_alive(&target));
        let _ = leader.wait();

        assert!(
            !alive,
            "killed and unreaped process tree still counts as alive"
        );
    }

    /// The parent of this zombie is another process that never reaps it, so
    /// only the process table shows the state.
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    #[test]
    fn a_zombie_of_another_parent_is_not_alive() {
        use std::io::Read as _;

        let mut parent = std::process::Command::new("sh")
            .args([
                "-c",
                "sleep 30 >/dev/null & echo $!; exec sleep 30 >/dev/null",
            ])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn parent");
        let mut pid_text = String::new();
        parent
            .stdout
            .take()
            .expect("parent stdout")
            .read_to_string(&mut pid_text)
            .expect("read the child PID");
        let pid = pid_text.trim().parse::<u32>().expect("numeric child PID");
        assert!(pid_is_alive(pid), "running process counts as exited");

        kill_pid(pid);
        let alive = still_alive_after_grace(|| pid_is_alive(pid));
        let _ = parent.kill();
        let _ = parent.wait();

        assert!(!alive, "zombie of another parent still counts as alive");
    }

    /// A search for a `kill` program in `PATH` finds nothing, or finds a
    /// program of the analyzed project.
    #[cfg(unix)]
    #[test]
    fn kill_and_liveness_need_no_program_in_path() {
        const HELPER_ENV: &str = "FALLOW_REGISTRY_EMPTY_PATH_HELPER";
        const TEST_NAME: &str = "registry::tests::kill_and_liveness_need_no_program_in_path";

        if std::env::var_os(HELPER_ENV).is_some() {
            let mut child = std::process::Command::new("/bin/sleep")
                .arg("30")
                .spawn()
                .expect("spawn sleep");
            let pid = child.id();
            assert!(pid_is_alive(pid), "running child counts as exited");
            kill_pid(pid);
            let alive = still_alive_after_grace(|| pid_is_alive(pid));
            let _ = child.kill();
            let _ = child.wait();
            assert!(!alive, "child survived kill_pid");
            return;
        }

        let output =
            std::process::Command::new(std::env::current_exe().expect("current test executable"))
                .args(["--exact", TEST_NAME, "--nocapture"])
                .env(HELPER_ENV, "1")
                .env("PATH", "")
                .output()
                .expect("run the helper");
        assert!(
            output.status.success(),
            "helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// `kill(0)` and `kill(-1)` signal a group and all processes.
    #[cfg(unix)]
    #[test]
    fn a_pid_that_names_no_single_process_is_not_alive() {
        assert!(!pid_is_alive(0));
        assert!(!pid_is_alive(u32::MAX));
    }

    /// A mutation companion can start while the signal thread kills the
    /// drained children. It is not in the drain snapshot, so the
    /// registration must give it back for an immediate kill.
    #[test]
    fn a_target_that_registers_during_a_drain_is_given_back() {
        let local = Mutex::new(FxHashMap::default());
        let draining = AtomicU64::new(0);
        assert!(insert_unless_draining(&local, &draining, 1, KillTarget::Process(42)).is_none());
        draining.store(1, Ordering::SeqCst);
        let late = insert_unless_draining(&local, &draining, 2, KillTarget::Process(43));
        assert!(matches!(late, Some(KillTarget::Process(43))));
        let registered: Vec<u64> = local
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .keys()
            .copied()
            .collect();
        assert_eq!(registered, vec![1]);
    }

    #[test]
    fn ids_are_monotonic() {
        let a = register(100);
        let b = register(200);
        assert!(b > a);
        deregister(a);
        deregister(b);
    }
}
