//! RAII wrapper around `std::process::Child` that registers the child's
//! PID with the process-wide signal registry on spawn and deregisters
//! on drop or explicit consume (`wait_with_output`, `wait`).
//!
//! Storage model: the wrapper owns the `Child` outright. Regular subprocesses
//! register their PID. Top-level process-tree subprocesses share an owned
//! process group or Windows Job Object handle with the signal registry and
//! timeout watchers. Nested subprocesses inherit that outer tree and retain a
//! direct-process terminator for their local timeout.
//!
//! Why PID-based and not Child-based: the wrapper needs to call
//! `Child::wait_with_output(self)` which consumes the Child by value.
//! If the registry also held the Child, there would be no clean way to
//! transfer ownership for the wait while still letting the signal
//! handler kill it. Storing the PID sidesteps the problem entirely:
//! kill-by-PID is a side channel that does not interfere with wait.
//!
//! Known race (small window, low consequence): a child that completes
//! naturally is reaped inside `wait_with_output` BEFORE we deregister
//! its PID from the registry. If a signal arrives in the microseconds-
//! wide window between `wait_with_output` returning and `deregister`
//! running, the drain snapshots a now-recycled PID and sends `kill -9`
//! to whatever process the kernel assigned that PID to. The window is
//! small (one async-write to a Mutex), the consequence is one stray
//! SIGKILL during shutdown, and recovery requires a more invasive
//! design (an `Arc<Mutex<Option<Child>>>` shared with the registry).

use std::io;
use std::process::{
    Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::pipe_collector::{
    DEFAULT_MAX_CAPTURE_BYTES, POST_EXIT_DRAIN_GRACE, POST_KILL_DRAIN_GRACE, spawn_pipe_collector,
};
use super::registry;
use super::spawn_retry::spawn_retrying_busy_executable;

/// RAII handle wrapping a spawned `Child` with registry tracking.
pub struct ScopedChild {
    /// `None` after the wrapper has consumed the child (`wait_with_output`,
    /// `wait`). Drop checks this and terminates a still-running child,
    /// then reaps it with bounded cleanup retries.
    inner: Option<Child>,
    /// Registry key. `None` after deregister so Drop does not redo it.
    id: Option<u64>,
    /// Shared ownership of the reserved process-tree identity, when requested.
    process_tree: Option<registry::ProcessTreeHandle>,
    /// PID of a child that inherited an already-managed outer process tree.
    inherited_tree_pid: Option<u32>,
}

/// Cloneable process-tree termination capability for timeout and I/O guards.
#[derive(Clone)]
pub struct ProcessTreeTerminator {
    target: TerminationTarget,
    direct_pid: u32,
}

#[derive(Clone)]
enum TerminationTarget {
    ProcessTree(registry::ProcessTreeHandle),
    Process(u32),
}

impl ProcessTreeTerminator {
    pub fn terminate(&self) -> io::Result<()> {
        let result = match &self.target {
            TerminationTarget::ProcessTree(process_tree) => process_tree.terminate(),
            TerminationTarget::Process(pid) => {
                registry::kill_pid(*pid);
                Ok(())
            }
        };
        if result.is_err() {
            registry::kill_pid(self.direct_pid);
        }
        result
    }

    #[cfg(all(test, windows))]
    fn is_alive(&self) -> bool {
        match &self.target {
            TerminationTarget::ProcessTree(process_tree) => process_tree.is_alive(),
            TerminationTarget::Process(pid) => registry::pid_is_alive(*pid),
        }
    }
}

impl ScopedChild {
    /// Spawn the command and register the resulting child's PID.
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let child = spawn_retrying_busy_executable(command)?;
        let id = registry::register(child.id());
        Ok(Self {
            inner: Some(child),
            id: Some(id),
            process_tree: None,
            inherited_tree_pid: None,
        })
    }

    /// Spawn a subprocess wrapper in a dedicated process tree and register the
    /// tree for process-wide signal cleanup.
    pub fn spawn_process_tree(command: &mut Command) -> io::Result<Self> {
        if crate::process_tree::inherits_managed_process_tree() {
            let child = spawn_retrying_busy_executable(command)?;
            let pid = child.id();
            let id = registry::register(pid);
            return Ok(Self {
                inner: Some(child),
                id: Some(id),
                process_tree: None,
                inherited_tree_pid: Some(pid),
            });
        }

        crate::process_tree::configure_std_command(command);
        let mut child = spawn_retrying_busy_executable(command)?;
        let process_tree = match crate::process_tree::ProcessTree::for_std_child(&child) {
            Ok(process_tree) => Arc::new(process_tree),
            Err(error) => {
                terminate_failed_setup(&mut child);
                return Err(error);
            }
        };
        let id = registry::register_process_tree(Arc::clone(&process_tree));
        Ok(Self {
            inner: Some(child),
            id: Some(id),
            process_tree: Some(process_tree),
            inherited_tree_pid: None,
        })
    }

    /// Return a cloneable handle that terminates the owned tree, or the direct
    /// child when it inherited a tree from a Fallow parent.
    pub fn process_tree_terminator(&self) -> Option<ProcessTreeTerminator> {
        let direct_pid = self.inner.as_ref().map(Child::id)?;
        if let Some(process_tree) = self.process_tree.as_ref() {
            return Some(ProcessTreeTerminator {
                target: TerminationTarget::ProcessTree(Arc::clone(process_tree)),
                direct_pid,
            });
        }
        self.inherited_tree_pid.map(|pid| ProcessTreeTerminator {
            target: TerminationTarget::Process(pid),
            direct_pid,
        })
    }

    /// OS-level process id of the underlying child. Returns `0` if the
    /// child has been consumed.
    pub fn id(&self) -> u32 {
        self.inner.as_ref().map_or(0, Child::id)
    }

    /// Take the child's stdin handle, if it was piped. Same semantics
    /// as `Child::stdin.take()`. Returns `None` if stdin was not piped
    /// or the child has been consumed.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.inner.as_mut().and_then(|c| c.stdin.take())
    }

    /// Take the child's stdout handle, if it was piped. Same semantics as
    /// `Child::stdout.take()`. Returns `None` if stdout was not piped or the
    /// child has been consumed. Used by long-lived readers (e.g. the audit
    /// base-file `cat-file --batch` reader) that drive both pipes while leaving
    /// the wrapper owning the child for registry tracking and the terminal wait.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.inner.as_mut().and_then(|c| c.stdout.take())
    }

    /// Take the child's stderr handle, if it was piped. Same semantics as
    /// `Child::stderr.take()`.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.inner.as_mut().and_then(|child| child.stderr.take())
    }

    /// Consume self and wait for the child to exit, collecting stdout
    /// and stderr. The signal handler may have already killed the
    /// child via the registered termination target; in that case wait returns
    /// normally with a non-zero status.
    ///
    /// # Panics
    ///
    /// Does not panic in practice: only the terminal wait methods take the
    /// child, and each consumes `self`.
    #[expect(
        clippy::expect_used,
        reason = "ScopedChild owns inner until one terminal wait method consumes it"
    )]
    pub fn wait_with_output(mut self) -> io::Result<Output> {
        let child = self.inner.take().expect("inner already taken");
        let id = self.id.take();
        let result = child.wait_with_output();
        if let Some(id) = id {
            registry::deregister(id);
        }
        result
    }

    /// Wait for the child to exit, returning the status. Same signal-cleanup
    /// semantics as `wait_with_output`.
    ///
    /// # Panics
    ///
    /// Does not panic in practice: only the terminal wait methods take the
    /// child, and each consumes `self`.
    #[expect(
        clippy::expect_used,
        reason = "ScopedChild owns inner until one terminal wait method consumes it"
    )]
    pub fn wait(mut self) -> io::Result<ExitStatus> {
        let mut child = self.inner.take().expect("inner already taken");
        let id = self.id.take();
        let result = child.wait();
        if let Some(id) = id {
            registry::deregister(id);
        }
        result
    }

    /// Wait for the child to exit within `timeout`.
    ///
    /// Returns `Ok(Some(status))` when the child exits before the deadline,
    /// consuming the inner handle and deregistering the PID. Returns
    /// `Ok(None)` when the child is still running at the deadline; the caller
    /// keeps ownership so [`Drop`] can still terminate and reap it.
    pub fn wait_timeout(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        let mut sleep = Duration::from_millis(1);
        loop {
            let Some(child) = self.inner.as_mut() else {
                return Ok(None);
            };
            if let Some(status) = child.try_wait()? {
                self.inner.take();
                if let Some(id) = self.id.take() {
                    registry::deregister(id);
                }
                return Ok(Some(status));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep(sleep.min(deadline - now));
            sleep = (sleep * 2).min(Duration::from_millis(20));
        }
    }

    /// Wait for the child to exit before `deadline` while keeping process-tree
    /// ownership and signal-registry registration active. `None` waits without
    /// a limit.
    ///
    /// End the wait with [`ScopedChild::finish_tree`] or
    /// [`ScopedChild::terminate_tree`].
    pub fn wait_tree_timeout(&mut self, deadline: Option<Instant>) -> io::Result<TreeWaitOutcome> {
        let mut sleep = Duration::from_millis(1);
        loop {
            if self.inner.is_none() {
                return Ok(TreeWaitOutcome::TimedOut);
            }
            if let Some(exited) = self.poll_tree_exit()? {
                return Ok(exited);
            }

            if let Some(deadline) = deadline {
                let now = Instant::now();
                if now >= deadline {
                    return Ok(TreeWaitOutcome::TimedOut);
                }
                std::thread::sleep(sleep.min(deadline - now));
            } else {
                std::thread::sleep(sleep);
            }
            sleep = (sleep * 2).min(Duration::from_millis(20));
        }
    }

    /// [`TreeWaitOutcome::Exited`] when the child exited.
    fn poll_tree_exit(&mut self) -> io::Result<Option<TreeWaitOutcome>> {
        let Some(child) = self.inner.as_mut() else {
            return Ok(None);
        };
        // A reap frees the PID and the PGID of the child, so on Unix the wait
        // only observes the exit. A terminator of another thread then cannot
        // hit a new process with the same ID.
        #[cfg(unix)]
        {
            let exited = match self.process_tree.as_ref() {
                Some(process_tree) => process_tree.has_exited_without_reaping()?,
                None => crate::process_tree::child_exited_without_reaping(
                    libc::pid_t::try_from(child.id())
                        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
                )?,
            };
            Ok(exited.then_some(TreeWaitOutcome::Exited(None)))
        }
        #[cfg(not(unix))]
        {
            let Some(status) = child.try_wait()? else {
                return Ok(None);
            };
            self.inner.take();
            // Another process can get the PID of a reaped child, so the signal
            // cleanup must not kill it. A Job Object stays valid.
            if self.process_tree.is_none() {
                self.deregister();
            }
            Ok(Some(TreeWaitOutcome::Exited(Some(status))))
        }
    }

    fn deregister(&mut self) {
        if let Some(id) = self.id.take() {
            registry::deregister(id);
        }
    }

    /// Terminate the owned process tree (or direct child when inheriting an
    /// outer tree) without reaping `self.inner`.
    ///
    /// After the child is reaped, another process can have its PID or its
    /// PGID. Then the call does nothing, except for a Windows Job Object.
    pub fn terminate_registered_tree(&self) {
        let reaped = self.inner.is_none();
        match (self.process_tree.as_ref(), self.inherited_tree_pid) {
            (Some(process_tree), _) if !(reaped && cfg!(unix)) => {
                let _ = process_tree.terminate();
            }
            (None, Some(pid)) if !reaped => registry::kill_pid(pid),
            _ => {}
        }
    }

    /// Unconditionally terminate the owned process tree, reap the leader, and
    /// deregister from the signal registry.
    pub fn terminate_tree(&mut self) {
        if let Some(mut child) = self.inner.take() {
            let _ =
                crate::process_tree::cleanup_std_child(self.process_tree.as_deref(), &mut child);
        } else {
            self.terminate_registered_tree();
        }
        self.deregister();
    }

    /// Reap an already-exited child (when not yet reaped) and deregister it
    /// from the signal registry.
    pub fn finish_tree(&mut self, reaped: Option<ExitStatus>) -> io::Result<ExitStatus> {
        let result = match (reaped, self.inner.take()) {
            (_, Some(mut child)) => child.wait(),
            (Some(status), None) => Ok(status),
            (None, None) => Err(io::Error::other("child process handle already consumed")),
        };
        self.deregister();
        result
    }
}

/// Result of [`ScopedChild::wait_tree_timeout`].
pub enum TreeWaitOutcome {
    /// The direct child exited before the deadline. On Unix the child remains
    /// unreaped (`None`) so its PID and PGID stay reserved until [`ScopedChild::finish_tree`] or
    /// [`ScopedChild::terminate_tree`].
    Exited(Option<ExitStatus>),
    /// The deadline expired before the child exited.
    TimedOut,
}

/// Captured bytes from a child process that hit its wait limit.
#[derive(Debug)]
pub struct TimedOutOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Result of [`output_with_timeout`].
#[derive(Debug)]
pub enum BoundedOutput {
    /// The child exited before the timeout.
    Exited(Output),
    /// The child did not exit in time and its process tree was terminated.
    TimedOut(TimedOutOutput),
}

/// Spawn `command` in a process tree and collect its output within `timeout`.
///
/// Sets stdin to null and pipes stdout and stderr, mirroring [`output`]. When
/// the child does not exit within `timeout`, terminates its process tree and
/// returns the output captured up to that point. When the child exits normally
/// but a descendant still holds stdout or stderr open, terminates the process
/// tree after a short drain grace.
///
/// Inside an already-managed outer process tree, termination applies to the
/// direct child only; the outer tree owns descendant cleanup. A descendant
/// that survives and holds a pipe open does not block the call: the call
/// returns the output captured up to that point.
///
/// Keeps the first [`DEFAULT_MAX_CAPTURE_BYTES`] bytes of each stream and
/// discards the rest.
pub fn output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<BoundedOutput> {
    let deadline = Instant::now().checked_add(timeout);
    let captured = capture_tree(
        command,
        deadline,
        DEFAULT_MAX_CAPTURE_BYTES,
        Lingering::EndPipeHolders,
    )?;
    let CapturedTree {
        status,
        stdout,
        stderr,
    } = captured;
    Ok(match status {
        Some(status) => BoundedOutput::Exited(Output {
            status,
            stdout,
            stderr,
        }),
        None => BoundedOutput::TimedOut(TimedOutOutput { stdout, stderr }),
    })
}

/// Which descendants [`capture_tree`] ends when the child exits by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lingering {
    /// End the process tree only when a descendant holds stdout or stderr
    /// open. Another descendant can continue on Unix. On Windows the Job
    /// Object ends it.
    EndPipeHolders,
    /// Always end the process tree.
    EndAll,
}

/// The output of a process tree that [`capture_tree`] ran.
pub struct CapturedTree {
    /// `None` when the deadline expired.
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs `command` in a process tree until `deadline` and keeps the first
/// `max_bytes` bytes of stdout and of stderr. Stdin is null.
pub fn capture_tree(
    command: &mut Command,
    deadline: Option<Instant>,
    max_bytes: usize,
    lingering: Lingering,
) -> io::Result<CapturedTree> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut scoped = ScopedChild::spawn_process_tree(command)?;
    let stdout = spawn_pipe_collector(scoped.take_stdout(), max_bytes);
    let stderr = spawn_pipe_collector(scoped.take_stderr(), max_bytes);

    // An error drops `scoped`, which terminates the tree, and then the
    // collectors, which detach their threads.
    let status = match scoped.wait_tree_timeout(deadline)? {
        TreeWaitOutcome::TimedOut => {
            scoped.terminate_tree();
            None
        }
        TreeWaitOutcome::Exited(reaped) => {
            let drain_deadline = Instant::now() + POST_EXIT_DRAIN_GRACE;
            let drained = [&stdout, &stderr].into_iter().all(|collector| {
                collector.wait_done(drain_deadline.saturating_duration_since(Instant::now()))
            });
            if !drained || lingering == Lingering::EndAll {
                // On Unix the leader is still unreaped here, so its PGID
                // cannot belong to another process group.
                scoped.terminate_registered_tree();
            }
            Some(scoped.finish_tree(reaped)?)
        }
    };

    let drain_deadline = Instant::now() + POST_KILL_DRAIN_GRACE;
    let stdout = stdout.finish(drain_deadline.saturating_duration_since(Instant::now()));
    let stderr = stderr.finish(drain_deadline.saturating_duration_since(Instant::now()));
    Ok(CapturedTree {
        status,
        stdout,
        stderr,
    })
}

fn terminate_failed_setup(child: &mut Child) {
    let _ = crate::process_tree::cleanup_std_child(None, child);
}

impl Drop for ScopedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.inner.take() {
            let needs_cleanup =
                self.process_tree.is_some() || !matches!(child.try_wait(), Ok(Some(_)));
            if needs_cleanup {
                let _ = crate::process_tree::cleanup_std_child(
                    self.process_tree.as_deref(),
                    &mut child,
                );
            }
        } else if self.id.is_some() {
            self.terminate_registered_tree();
        }
        if let Some(id) = self.id.take() {
            registry::deregister(id);
        }
    }
}

/// Convenience: spawn and wait for exit, returning the status.
pub fn status(command: &mut Command) -> io::Result<ExitStatus> {
    let scoped = ScopedChild::spawn(command)?;
    scoped.wait()
}

/// Convenience: spawn and collect full output (stdout + stderr).
///
/// Mirrors `Command::output` semantics by unconditionally setting
/// stdout / stderr to piped and stdin to null. Callers that need
/// different stdio (e.g. inherited stdin for interactive prompts)
/// must use `ScopedChild::spawn` directly and drive the wait
/// themselves.
pub fn output(command: &mut Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ScopedChild::spawn(command)?.wait_with_output()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "test setup failures should fail at the exact setup operation"
)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn scoped_child_drop_deregisters() {
        let mut cmd = Command::new("true");
        let child = ScopedChild::spawn(&mut cmd).expect("spawn true");
        let id = child.id.expect("freshly spawned wrapper has an id");
        assert!(registry::is_registered(id));
        drop(child);
        assert!(!registry::is_registered(id));
    }

    #[test]
    #[cfg(unix)]
    fn scoped_child_drop_terminates_and_reaps_a_running_child() {
        let mut command = Command::new("sleep");
        command.arg("30");
        let child = ScopedChild::spawn(&mut command).expect("spawn sleep");
        let pid = child.id();

        drop(child);

        assert!(
            !registry::pid_is_alive(pid),
            "running child {pid} survived ScopedChild::drop"
        );
    }

    #[test]
    #[cfg(unix)]
    fn scoped_child_wait_deregisters_and_succeeds() {
        let mut cmd = Command::new("true");
        let child = ScopedChild::spawn(&mut cmd).expect("spawn true");
        let id = child.id.expect("freshly spawned wrapper has an id");
        assert!(registry::is_registered(id));
        let status = child.wait().expect("wait true");
        assert!(status.success());
        assert!(!registry::is_registered(id));
    }

    #[test]
    #[cfg(unix)]
    fn scoped_child_wait_with_output_deregisters_and_collects_stdout() {
        let mut cmd = Command::new("echo");
        cmd.arg("hello").stdout(Stdio::piped());
        let child = ScopedChild::spawn(&mut cmd).expect("spawn echo");
        let id = child.id.expect("freshly spawned wrapper has an id");
        assert!(registry::is_registered(id));
        let output = child.wait_with_output().expect("wait echo");
        assert!(output.status.success());
        assert_eq!(output.stdout, b"hello\n");
        assert!(!registry::is_registered(id));
    }

    #[test]
    #[cfg(unix)]
    fn output_helper_collects_stdout() {
        let mut cmd = Command::new("echo");
        cmd.arg("hello")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = output(&mut cmd).expect("echo");
        assert!(output.status.success());
        assert_eq!(output.stdout, b"hello\n");
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn nested_managed_process_tree_terminates_inherited_child() {
        const HELPER_ENV: &str = "FALLOW_NESTED_PROCESS_TREE_TEST";
        const ROOT_ENV: &str = "FALLOW_NESTED_PROCESS_TREE_ROOT";
        const TEST_NAME: &str =
            "scoped_child::tests::nested_managed_process_tree_terminates_inherited_child";
        // Loaded Windows CI runners can take more than ten seconds to spawn the
        // nested helper chain, and termination can need several seconds to
        // settle. Sleep longer than STARTUP_BOUND + TERMINATION_BOUND so the
        // nested helper cannot exit naturally before outer cleanup runs.
        const STARTUP_BOUND: Duration = Duration::from_secs(30);
        const TERMINATION_BOUND: Duration = Duration::from_secs(10);
        const NESTED_SLEEP: Duration = Duration::from_secs(60);

        match std::env::var(HELPER_ENV).ok().as_deref() {
            Some("nested") => {
                let root = std::path::PathBuf::from(
                    std::env::var_os(ROOT_ENV).expect("nested helper root"),
                );
                let tmp_path = root.join("nested.pid.tmp");
                let pid_path = root.join("nested.pid");
                std::fs::write(&tmp_path, std::process::id().to_string())
                    .expect("write temporary nested PID");
                std::fs::rename(&tmp_path, &pid_path).expect("publish nested PID");
                std::thread::sleep(NESTED_SLEEP);
                return;
            }
            Some("outer") => {
                let root = std::env::var_os(ROOT_ENV).expect("outer helper root");
                let mut command =
                    Command::new(std::env::current_exe().expect("current test executable"));
                command
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(HELPER_ENV, "nested")
                    .env(ROOT_ENV, root);
                let child =
                    ScopedChild::spawn_process_tree(&mut command).expect("spawn nested helper");
                let _ = child.wait();
                return;
            }
            _ => {}
        }

        let root = tempfile::tempdir().expect("temporary nested process-tree root");
        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(HELPER_ENV, "outer")
            .env(ROOT_ENV, root.path());
        let outer = ScopedChild::spawn_process_tree(&mut command).expect("spawn outer helper");
        let terminator = outer
            .process_tree_terminator()
            .expect("outer process-tree terminator");
        let pid_path = root.path().join("nested.pid");
        let ready_deadline = Instant::now() + STARTUP_BOUND;
        let mut nested_pid = None;
        let mut last_read = None;
        while Instant::now() < ready_deadline {
            match std::fs::read_to_string(&pid_path) {
                Ok(contents) => match contents.trim().parse::<u32>() {
                    Ok(pid) => {
                        nested_pid = Some(pid);
                        break;
                    }
                    Err(error) => {
                        last_read = Some(format!("invalid PID {contents:?}: {error}"));
                    }
                },
                Err(error) => {
                    last_read = Some(error.to_string());
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            pid_path.exists(),
            "nested helper did not publish {} within {STARTUP_BOUND:?} (last_read={last_read:?})",
            pid_path.display(),
        );
        let nested_pid = nested_pid.unwrap_or_else(|| {
            panic!(
                "nested helper did not write a valid PID to {} within {STARTUP_BOUND:?} (last_read={last_read:?})",
                pid_path.display(),
            )
        });

        terminator.terminate().expect("terminate outer tree");
        let status = outer.wait().expect("reap outer helper");
        assert!(!status.success(), "outer helper was not terminated");

        let exit_deadline = Instant::now() + TERMINATION_BOUND;
        while registry::pid_is_alive(nested_pid) && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !registry::pid_is_alive(nested_pid),
            "nested managed child {nested_pid} survived outer cleanup for {TERMINATION_BOUND:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_object_terminates_descendants_without_taskkill_lookup() {
        const HELPER_ENV: &str = "FALLOW_WINDOWS_JOB_OBJECT_TEST_ROOT";
        const TASKKILL_MARKER_ENV: &str = "FALLOW_FAKE_TASKKILL_MARKER";
        const TEST_NAME: &str = "scoped_child::tests::windows_job_object_terminates_descendants_without_taskkill_lookup";

        if let Some(root) = std::env::var_os(HELPER_ENV) {
            run_windows_job_object_helper(std::path::Path::new(&root));
            return;
        }

        let root = tempfile::tempdir().expect("temporary Windows Job Object root");
        compile_fake_taskkill(root.path(), TASKKILL_MARKER_ENV);
        std::fs::write(
            root.path().join("descendant.cmd"),
            "@echo off\r\necho ready>descendant-ready\r\nping.exe -n 60 127.0.0.1 >NUL\r\n",
        )
        .expect("write descendant script");
        std::fs::write(
            root.path().join("leader.cmd"),
            "@echo off\r\nstart \"\" /B cmd.exe /D /S /C call descendant.cmd\r\nping.exe -n 60 127.0.0.1 >NUL\r\n",
        )
        .expect("write leader script");
        let mut search_paths = vec![root.path().to_path_buf()];
        if let Some(path) = std::env::var_os("PATH") {
            search_paths.extend(std::env::split_paths(&path));
        }
        let search_path =
            std::env::join_paths(search_paths).expect("prepend fake taskkill to PATH");

        let output = Command::new(std::env::current_exe().expect("current test executable"))
            .args(["--exact", TEST_NAME, "--nocapture"])
            .current_dir(root.path())
            .env(HELPER_ENV, root.path())
            .env(TASKKILL_MARKER_ENV, root.path().join("taskkill-invoked"))
            .env("PATH", search_path)
            .env_remove("NoDefaultCurrentDirectoryInExePath")
            .output()
            .expect("run Windows Job Object helper");

        assert!(
            output.status.success(),
            "helper failed with {}\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !root.path().join("taskkill-invoked").exists(),
            "cleanup executed project-local taskkill"
        );
    }

    #[cfg(windows)]
    fn compile_fake_taskkill(root: &std::path::Path, marker_env: &str) {
        let source = root.join("fake-taskkill.rs");
        let executable = root.join("taskkill.exe");
        std::fs::write(
            &source,
            format!(
                "fn main() {{ let marker = std::env::var_os({marker_env:?}).expect(\"marker path\"); std::fs::write(marker, b\"invoked\").expect(\"write marker\"); }}"
            ),
        )
        .expect("write fake taskkill source");
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let output = Command::new(rustc)
            .args(["--edition=2024", "-o"])
            .arg(&executable)
            .arg(&source)
            .output()
            .expect("compile fake taskkill executable");
        assert!(
            output.status.success(),
            "fake taskkill compilation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(windows)]
    fn run_windows_job_object_helper(root: &std::path::Path) {
        use std::time::{Duration, Instant};

        // TerminateJobObject only starts termination. On a loaded CI runner the
        // kernel can need several seconds before the leader handle signals.
        const TERMINATION_BOUND: Duration = Duration::from_secs(10);
        // The nested cmd.exe chain writes `descendant-ready` only when both
        // shells run. A loaded runner can need more than ten seconds for that
        // (#4326). The scripts ping for about 59 seconds, which is longer than
        // this bound plus TERMINATION_BOUND. So the leader cannot exit
        // naturally before the termination, and a fast wait proves that the
        // termination ended it.
        const STARTUP_BOUND: Duration = Duration::from_secs(30);

        let mut command = Command::new("cmd.exe");
        command
            .args(["/D", "/S", "/C", "call leader.cmd"])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = ScopedChild::spawn_process_tree(&mut command).expect("spawn Windows job tree");
        let terminator = child
            .process_tree_terminator()
            .expect("Windows process-tree terminator");
        let ready = root.join("descendant-ready");
        let ready_deadline = Instant::now() + STARTUP_BOUND;
        while !ready.exists() && Instant::now() < ready_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            ready.exists(),
            "descendant did not start inside the job within {STARTUP_BOUND:?}"
        );

        let started = Instant::now();
        terminator
            .terminate()
            .expect("terminate Windows Job Object");
        let status = child.wait().expect("reap Windows job leader");
        assert!(
            !status.success(),
            "terminated job leader exited successfully"
        );
        let waited = started.elapsed();
        assert!(
            waited < TERMINATION_BOUND,
            "wait remained blocked for {waited:?} after Job Object termination"
        );

        let exit_deadline = Instant::now() + TERMINATION_BOUND;
        while terminator.is_alive() && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !terminator.is_alive(),
            "job descendants survived termination for {:?}",
            started.elapsed()
        );
    }

    #[test]
    #[cfg(unix)]
    fn output_with_timeout_returns_output_for_fast_command() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf out; printf err >&2"]);
        let result =
            output_with_timeout(&mut command, Duration::from_secs(5)).expect("run fast command");
        let BoundedOutput::Exited(output) = result else {
            panic!("fast command timed out");
        };
        assert!(output.status.success());
        assert_eq!(output.stdout, b"out");
        assert_eq!(output.stderr, b"err");
    }

    #[test]
    #[cfg(unix)]
    fn output_with_timeout_kills_process_tree_and_returns_partial_output() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf partial; sleep 30 & wait"]);
        let started = Instant::now();
        let result = output_with_timeout(&mut command, Duration::from_millis(200))
            .expect("run timed-out command");
        let elapsed = started.elapsed();
        let BoundedOutput::TimedOut(captured) = result else {
            panic!("hanging command did not time out");
        };
        assert!(
            elapsed < Duration::from_secs(5),
            "timeout cleanup took {elapsed:?}"
        );
        assert_eq!(captured.stdout, b"partial");
    }

    #[test]
    #[cfg(unix)]
    fn output_with_timeout_terminates_grandchild_holding_stdout_after_exit() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf hi; (sleep 30) &"]);
        let started = Instant::now();
        let result = output_with_timeout(&mut command, Duration::from_secs(5))
            .expect("run command with lingering grandchild");
        let elapsed = started.elapsed();
        let BoundedOutput::Exited(output) = result else {
            panic!("parent exited normally and should not time out");
        };
        assert!(output.status.success());
        assert_eq!(output.stdout, b"hi");
        assert!(
            elapsed < Duration::from_secs(3),
            "grandchild held pipe open for {elapsed:?}"
        );
    }

    /// A nested run does not own the process tree, so it cannot end the
    /// descendant that holds the pipe.
    #[test]
    #[cfg(unix)]
    fn output_with_timeout_returns_in_a_managed_tree_with_a_pipe_holder() {
        const HELPER_ENV: &str = "FALLOW_NESTED_OUTPUT_HELPER";
        const TEST_NAME: &str =
            "scoped_child::tests::output_with_timeout_returns_in_a_managed_tree_with_a_pipe_holder";

        if std::env::var_os(HELPER_ENV).is_some() {
            let started = Instant::now();
            let mut command = Command::new("sh");
            command.args(["-c", "printf hi; sleep 30 &"]);
            let result = output_with_timeout(&mut command, Duration::from_secs(10))
                .expect("run nested command");
            let BoundedOutput::Exited(output) = result else {
                panic!("parent exited normally and should not time out");
            };
            assert_eq!(output.stdout, b"hi");

            let mut command = Command::new("sh");
            command.args(["-c", "printf partial; sleep 30 & wait"]);
            let result = output_with_timeout(&mut command, Duration::from_secs(2))
                .expect("run nested timed-out command");
            let BoundedOutput::TimedOut(captured) = result else {
                panic!("hanging command did not time out");
            };
            assert_eq!(captured.stdout, b"partial");
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(10),
                "the pipe holder blocked the capture for {elapsed:?}"
            );
            return;
        }

        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(HELPER_ENV, "1")
            .stdin(Stdio::null());
        // The outer tree ends the remaining `sleep` processes.
        let mut helper = ScopedChild::spawn_process_tree(&mut command).expect("spawn helper");
        let outcome = helper
            .wait_tree_timeout(Instant::now().checked_add(Duration::from_secs(20)))
            .expect("wait for the helper");
        helper.terminate_registered_tree();
        let TreeWaitOutcome::Exited(reaped) = outcome else {
            panic!("the nested capture hung");
        };
        let status = helper.finish_tree(reaped).expect("reap the helper");
        assert!(status.success(), "helper failed with {status}");
    }

    /// Another process group can have the PGID after the leader is reaped.
    #[test]
    #[cfg(unix)]
    fn a_reaped_tree_gets_no_signal() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 30 & echo $!"])
            .stdout(Stdio::piped());
        let mut child = ScopedChild::spawn_process_tree(&mut command).expect("spawn tree");
        let stdout = spawn_pipe_collector(child.take_stdout(), DEFAULT_MAX_CAPTURE_BYTES);
        let status = child
            .wait_timeout(Duration::from_secs(10))
            .expect("wait for the leader");
        assert!(status.is_some(), "the leader did not exit");
        let _ = stdout.wait_done(POST_EXIT_DRAIN_GRACE);
        let pid: u32 = String::from_utf8_lossy(&stdout.take_bytes())
            .trim()
            .parse()
            .expect("parse the member PID");

        // The member keeps the PGID in use, so the test stays in its own group.
        child.terminate_registered_tree();
        child.terminate_tree();
        std::thread::sleep(Duration::from_millis(100));
        let alive = registry::pid_is_alive(pid);
        registry::kill_pid(pid);
        assert!(alive, "the PGID got a signal after the reap");
    }

    #[test]
    #[cfg(unix)]
    fn a_capture_limits_the_output_of_a_noisy_child() {
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 1048576 /dev/zero; printf end >&2"]);
        let captured = capture_tree(
            &mut command,
            Instant::now().checked_add(Duration::from_secs(10)),
            1000,
            Lingering::EndPipeHolders,
        )
        .expect("run noisy command");
        assert!(
            captured.status.is_some_and(|status| status.success()),
            "the limit broke the child"
        );
        assert_eq!(captured.stdout, vec![0; 1000]);
        assert_eq!(captured.stderr, b"end");
    }
}
