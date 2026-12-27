//! Cross-platform execution of one user-supplied shell command with a timeout
//! and process-tree termination.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::scoped_child::{ScopedChild, TreeWaitOutcome};

const POST_EXIT_DRAIN_GRACE: Duration = Duration::from_millis(200);
const POST_KILL_DRAIN_GRACE: Duration = Duration::from_millis(500);
const CAPTURE_BUFFER_BYTES: usize = 8192;

/// How [`run_shell_command`] routes child stdout and stderr streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShellCommandOutput {
    /// Redirect both child stdout and child stderr directly to the current
    /// process's stderr handle. This keeps caller stdout clean for structured
    /// output such as JSON without blocking on a full parent stderr pipe.
    #[default]
    ForwardToStderr,
    /// Capture child stdout and stderr in memory and return them in
    /// [`ShellCommandOutcome`].
    Capture,
    /// Discard child stdout and stderr.
    Discard,
}

/// Configuration for [`run_shell_command`].
#[derive(Debug, Clone)]
pub struct ShellCommandOptions<'a> {
    /// Working directory for the shell process.
    pub cwd: &'a Path,
    /// Maximum wall-clock duration before the command's process tree is
    /// terminated.
    pub timeout: Duration,
    /// Output routing policy for child stdout and stderr.
    pub output: ShellCommandOutput,
}

impl<'a> ShellCommandOptions<'a> {
    /// Create options with [`ShellCommandOutput::ForwardToStderr`].
    #[must_use]
    pub fn new(cwd: &'a Path, timeout: Duration) -> Self {
        Self {
            cwd,
            timeout,
            output: ShellCommandOutput::ForwardToStderr,
        }
    }

    /// Select how child stdout and stderr are routed.
    #[must_use]
    pub fn output(mut self, output: ShellCommandOutput) -> Self {
        self.output = output;
        self
    }
}

/// Result of running a shell command with [`run_shell_command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommandOutcome {
    /// Process exit code when the command exited before the timeout.
    /// `None` when the command timed out or ended from a signal.
    pub exit_code: Option<i32>,
    /// True when the command exceeded its timeout and its process tree was
    /// terminated.
    pub timed_out: bool,
    /// Elapsed wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// Captured stdout bytes when [`ShellCommandOutput::Capture`] was selected;
    /// empty otherwise.
    pub stdout: Vec<u8>,
    /// Captured stderr bytes when [`ShellCommandOutput::Capture`] was selected;
    /// empty otherwise.
    pub stderr: Vec<u8>,
}

impl ShellCommandOutcome {
    /// True when the command finished within the timeout with exit code `0`.
    #[must_use]
    pub fn success(&self) -> bool {
        !self.timed_out && self.exit_code == Some(0)
    }
}

/// Run a single user-supplied shell command (`sh -c` on Unix, `cmd /C` on
/// Windows) in a dedicated process tree with a wall-clock timeout.
///
/// Stdin is always set to null so the command cannot block on interactive
/// input. When the timeout expires, the entire child process tree is
/// terminated (process group on Unix, Job Object on Windows) and
/// [`ShellCommandOutcome::timed_out`] is `true`. When the shell exits normally
/// in [`ShellCommandOutput::Capture`] mode while a descendant still holds
/// stdout or stderr open, the process tree is terminated after a short drain
/// grace so pipe readers stay bounded.
///
/// Inside an already-managed outer Fallow process tree, termination applies to
/// the direct shell child; the outer tree owns descendant cleanup.
pub fn run_shell_command(
    command: &str,
    options: &ShellCommandOptions<'_>,
) -> io::Result<ShellCommandOutcome> {
    let started = Instant::now();
    let deadline = started.checked_add(options.timeout);
    let mut cmd = build_shell_command(command, options.cwd);

    match options.output {
        ShellCommandOutput::ForwardToStderr => {
            cmd.stdout(duplicate_stderr_stdio())
                .stderr(duplicate_stderr_stdio());
            run_without_pipes(&mut cmd, started, deadline)
        }
        ShellCommandOutput::Discard => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
            run_without_pipes(&mut cmd, started, deadline)
        }
        ShellCommandOutput::Capture => run_with_capture(&mut cmd, started, deadline),
    }
}

fn run_without_pipes(
    cmd: &mut Command,
    started: Instant,
    deadline: Option<Instant>,
) -> io::Result<ShellCommandOutcome> {
    let mut scoped = ScopedChild::spawn_process_tree(cmd)?;
    match scoped.wait_tree_timeout(deadline)? {
        TreeWaitOutcome::Exited(reaped) => {
            let status = scoped.finish_tree(reaped)?;
            Ok(build_outcome(Some(status), started, Vec::new(), Vec::new()))
        }
        TreeWaitOutcome::TimedOut => {
            scoped.terminate_tree();
            Ok(build_outcome(None, started, Vec::new(), Vec::new()))
        }
    }
}

fn run_with_capture(
    cmd: &mut Command,
    started: Instant,
    deadline: Option<Instant>,
) -> io::Result<ShellCommandOutcome> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut scoped = ScopedChild::spawn_process_tree(cmd)?;
    let stdout_reader = spawn_pipe_collector(scoped.take_stdout());
    let stderr_reader = spawn_pipe_collector(scoped.take_stderr());

    let wait_outcome = match scoped.wait_tree_timeout(deadline) {
        Ok(outcome) => outcome,
        Err(error) => {
            scoped.terminate_tree();
            let _ = stdout_reader.finish(POST_KILL_DRAIN_GRACE);
            let _ = stderr_reader.finish(POST_KILL_DRAIN_GRACE);
            return Err(error);
        }
    };

    match wait_outcome {
        TreeWaitOutcome::TimedOut => {
            scoped.terminate_tree();
            let drain_deadline = Instant::now() + POST_KILL_DRAIN_GRACE;
            let stdout =
                stdout_reader.finish(drain_deadline.saturating_duration_since(Instant::now()));
            let stderr =
                stderr_reader.finish(drain_deadline.saturating_duration_since(Instant::now()));
            Ok(build_outcome(None, started, stdout, stderr))
        }
        TreeWaitOutcome::Exited(reaped) => {
            let drain_deadline = Instant::now() + POST_EXIT_DRAIN_GRACE;
            let stdout_done =
                stdout_reader.wait_done(drain_deadline.saturating_duration_since(Instant::now()));
            let stderr_done =
                stderr_reader.wait_done(drain_deadline.saturating_duration_since(Instant::now()));
            if !stdout_done || !stderr_done {
                // Keep the leader unreaped (Unix) and registered until the
                // process tree is terminated so the PGID/Job Object stays valid.
                scoped.terminate_registered_tree();
            }
            let status = scoped.finish_tree(reaped)?;
            let post_kill = Instant::now() + POST_KILL_DRAIN_GRACE;
            let stdout = if stdout_done {
                stdout_reader.take_bytes()
            } else {
                stdout_reader.finish(post_kill.saturating_duration_since(Instant::now()))
            };
            let stderr = if stderr_done {
                stderr_reader.take_bytes()
            } else {
                stderr_reader.finish(post_kill.saturating_duration_since(Instant::now()))
            };
            Ok(build_outcome(Some(status), started, stdout, stderr))
        }
    }
}

struct PipeCollector {
    bytes: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    done_rx: Option<mpsc::Receiver<()>>,
}

impl PipeCollector {
    fn wait_done(&self, timeout: Duration) -> bool {
        let Some(done_rx) = self.done_rx.as_ref() else {
            return true;
        };
        done_rx.recv_timeout(timeout).is_ok()
    }

    fn take_bytes(&self) -> Vec<u8> {
        let mut guard = self.bytes.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    fn finish(self, timeout: Duration) -> Vec<u8> {
        if !self.wait_done(timeout) {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.take_bytes()
    }
}

fn spawn_pipe_collector<R: Read + Send + 'static>(pipe: Option<R>) -> PipeCollector {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let Some(mut pipe) = pipe else {
        return PipeCollector {
            bytes,
            stop,
            done_rx: None,
        };
    };

    let (done_tx, done_rx) = mpsc::channel();
    let shared_bytes = Arc::clone(&bytes);
    let shared_stop = Arc::clone(&stop);
    std::thread::spawn(move || {
        let mut buffer = [0_u8; CAPTURE_BUFFER_BYTES];
        loop {
            if shared_stop.load(Ordering::Relaxed) {
                break;
            }
            match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    let mut guard = shared_bytes.lock().unwrap_or_else(|e| e.into_inner());
                    guard.extend_from_slice(&buffer[..read]);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done_tx.send(());
    });

    PipeCollector {
        bytes,
        stop,
        done_rx: Some(done_rx),
    }
}

fn duplicate_stderr_stdio() -> Stdio {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsFd;

        io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_or_else(|_| Stdio::null(), Stdio::from)
    }

    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;

        io::stderr()
            .as_handle()
            .try_clone_to_owned()
            .map_or_else(|_| Stdio::null(), Stdio::from)
    }

    #[cfg(not(any(unix, windows)))]
    {
        Stdio::null()
    }
}

fn build_shell_command(command: &str, cwd: &Path) -> Command {
    #[cfg(unix)]
    let mut cmd = {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    };

    #[cfg(windows)]
    let mut cmd = {
        use std::ffi::OsString;
        use std::os::windows::process::CommandExt;

        let comspec = std::env::var_os("ComSpec")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| OsString::from("cmd.exe"));
        let mut cmd = Command::new(comspec);
        // `/D` disables AutoRun registry commands. `/S /C` with a single outer
        // quote pair via `raw_arg` strips only the outer quotes and passes
        // internal quotes in `command` to cmd.exe unchanged.
        cmd.args(["/D", "/S", "/C"])
            .raw_arg(format!("\"{command}\""));
        cmd
    };

    #[cfg(not(any(unix, windows)))]
    let mut cmd = {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    };

    cmd.current_dir(cwd).stdin(Stdio::null());
    cmd
}

fn build_outcome(
    status: Option<std::process::ExitStatus>,
    started: Instant,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
) -> ShellCommandOutcome {
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match status {
        Some(status) => ShellCommandOutcome {
            exit_code: status.code(),
            timed_out: false,
            duration_ms,
            stdout,
            stderr,
        },
        None => ShellCommandOutcome {
            exit_code: None,
            timed_out: true,
            duration_ms,
            stdout,
            stderr,
        },
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "test setup failures should fail at the exact setup operation"
)]
mod tests {
    use super::*;
    use crate::registry;

    #[test]
    fn passing_command_exits_zero_and_measures_duration() {
        let dir = tempfile::tempdir().expect("temporary directory");
        #[cfg(unix)]
        let script = "printf out; printf err >&2";
        #[cfg(windows)]
        let script = "echo out & echo err 1>&2";

        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(10))
            .output(ShellCommandOutput::Capture);
        let outcome = run_shell_command(script, &options).expect("run passing shell command");

        assert!(outcome.success());
        assert!(!outcome.timed_out);
        assert_eq!(outcome.exit_code, Some(0));
        assert!(
            outcome.duration_ms < 10_000,
            "passing command took {}ms",
            outcome.duration_ms
        );
        let stdout = String::from_utf8_lossy(&outcome.stdout);
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        assert!(stdout.contains("out"), "unexpected stdout: {stdout:?}");
        assert!(stderr.contains("err"), "unexpected stderr: {stderr:?}");
    }

    #[test]
    fn failing_command_reports_exact_nonzero_exit_code() {
        let dir = tempfile::tempdir().expect("temporary directory");
        #[cfg(unix)]
        let script = "exit 7";
        #[cfg(windows)]
        let script = "exit /b 7";

        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(10))
            .output(ShellCommandOutput::Discard);
        let outcome = run_shell_command(script, &options).expect("run failing shell command");

        assert!(!outcome.success());
        assert!(!outcome.timed_out);
        assert_eq!(outcome.exit_code, Some(7));
    }

    #[test]
    fn working_directory_is_respected() {
        let dir = tempfile::tempdir().expect("temporary directory");
        std::fs::write(dir.path().join("marker.txt"), "fallow-cwd-check")
            .expect("write marker file");

        #[cfg(unix)]
        let script = "cat marker.txt";
        #[cfg(windows)]
        let script = "type marker.txt";

        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(10))
            .output(ShellCommandOutput::Capture);
        let outcome = run_shell_command(script, &options).expect("run command in cwd");

        assert!(outcome.success());
        assert_eq!(
            String::from_utf8_lossy(&outcome.stdout).trim(),
            "fallow-cwd-check"
        );
    }

    #[test]
    fn nonexistent_working_directory_returns_io_error() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let missing = dir.path().join("does-not-exist");
        let options = ShellCommandOptions::new(&missing, Duration::from_secs(5))
            .output(ShellCommandOutput::Discard);
        let error = run_shell_command("echo hi", &options)
            .expect_err("missing working directory must fail");
        #[cfg(unix)]
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        #[cfg(windows)]
        assert!(
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ),
            "unexpected error kind for missing working directory on Windows: {error:?}"
        );
    }

    #[test]
    fn max_timeout_duration_does_not_panic() {
        let dir = tempfile::tempdir().expect("temporary directory");
        #[cfg(unix)]
        let script = "exit 0";
        #[cfg(windows)]
        let script = "exit /b 0";

        let options =
            ShellCommandOptions::new(dir.path(), Duration::MAX).output(ShellCommandOutput::Discard);
        let outcome = run_shell_command(script, &options).expect("run command with Duration::MAX");
        assert!(outcome.success());
    }

    #[test]
    fn discard_mode_returns_empty_captured_streams() {
        let dir = tempfile::tempdir().expect("temporary directory");
        #[cfg(unix)]
        let script = "printf out; printf err >&2";
        #[cfg(windows)]
        let script = "echo out & echo err 1>&2";

        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(10))
            .output(ShellCommandOutput::Discard);
        let outcome = run_shell_command(script, &options).expect("run discarded command");

        assert!(outcome.success());
        assert!(outcome.stdout.is_empty());
        assert!(outcome.stderr.is_empty());
    }

    #[test]
    fn forward_to_stderr_keeps_caller_stdout_clean() {
        const HELPER_ENV: &str = "FALLOW_SHELL_FORWARD_STDERR_HELPER";
        const TEST_NAME: &str = "shell_command::tests::forward_to_stderr_keeps_caller_stdout_clean";

        if std::env::var_os(HELPER_ENV).is_some() {
            let dir = tempfile::tempdir().expect("helper temporary directory");
            #[cfg(unix)]
            let script = "printf from-stdout; printf from-stderr >&2";
            #[cfg(windows)]
            let script = "echo from-stdout & echo from-stderr 1>&2";

            let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(10));
            let outcome = run_shell_command(script, &options).expect("helper shell command");
            assert!(outcome.success());
            assert!(outcome.stdout.is_empty());
            assert!(outcome.stderr.is_empty());
            return;
        }

        let output = Command::new(std::env::current_exe().expect("current test executable"))
            .args(["--exact", TEST_NAME, "--nocapture", "--quiet"])
            .env(HELPER_ENV, "1")
            .output()
            .expect("spawn forward_to_stderr helper");

        assert!(
            output.status.success(),
            "helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stdout.contains("from-stdout") && !stdout.contains("from-stderr"),
            "child output leaked into caller stdout: {stdout:?}"
        );
        assert!(
            stderr.contains("from-stdout"),
            "child stdout was not forwarded to stderr: {stderr:?}"
        );
        assert!(
            stderr.contains("from-stderr"),
            "child stderr was not forwarded to stderr: {stderr:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn forward_to_stderr_timeout_does_not_block_on_full_stderr_pipe() {
        const HELPER_ENV: &str = "FALLOW_SHELL_FULL_STDERR_HELPER";
        const TEST_NAME: &str =
            "shell_command::tests::forward_to_stderr_timeout_does_not_block_on_full_stderr_pipe";

        if std::env::var_os(HELPER_ENV).is_some() {
            let dir = tempfile::tempdir().expect("helper temporary directory");
            let options = ShellCommandOptions::new(dir.path(), Duration::from_millis(300));
            // Write more than a standard OS pipe buffer so the child blocks on
            // stderr while the parent test leaves stderr undrained.
            let script = "head -c 1048576 /dev/zero | tr '\\0' 'a'; sleep 30";
            let outcome = run_shell_command(script, &options).expect("helper full stderr command");
            assert!(outcome.timed_out, "full-stderr command did not time out");
            assert_eq!(outcome.exit_code, None);
            return;
        }

        let mut helper_cmd =
            Command::new(std::env::current_exe().expect("current test executable"));
        helper_cmd
            .args(["--exact", TEST_NAME, "--nocapture", "--quiet"])
            .env(HELPER_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut helper = ScopedChild::spawn(&mut helper_cmd).expect("spawn full-stderr helper");

        // Deliberately do NOT drain helper's stderr pipe until it exits.
        let status = helper
            .wait_timeout(Duration::from_secs(5))
            .expect("wait for full-stderr helper");
        let status = status.expect("helper blocked past timeout on full stderr pipe");
        assert!(status.success(), "helper failed with {status}");
    }

    #[test]
    #[cfg(unix)]
    fn nested_managed_tree_lingering_grandchild_does_not_hang_capture() {
        const HELPER_ENV: &str = "FALLOW_SHELL_NESTED_CAPTURE_HELPER";
        const TEST_NAME: &str =
            "shell_command::tests::nested_managed_tree_lingering_grandchild_does_not_hang_capture";

        if std::env::var_os(HELPER_ENV).is_some() {
            let dir = tempfile::tempdir().expect("helper temporary directory");
            let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(5))
                .output(ShellCommandOutput::Capture);
            let started = Instant::now();
            let outcome = run_shell_command("printf hi; (sleep 30) &", &options)
                .expect("run nested capture command");
            let elapsed = started.elapsed();
            assert!(outcome.success());
            assert!(
                elapsed < Duration::from_secs(3),
                "nested capture hung for {elapsed:?}"
            );
            return;
        }

        let mut helper_cmd =
            Command::new(std::env::current_exe().expect("current test executable"));
        helper_cmd
            .args(["--exact", TEST_NAME, "--nocapture", "--quiet"])
            .env(HELPER_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Spawning via spawn_process_tree sets FALLOW_MANAGED_PROCESS_TREE=1
        // in the helper and ensures the outer tree cleans up the lingering
        // sleep 30 when this test finishes.
        let mut helper =
            ScopedChild::spawn_process_tree(&mut helper_cmd).expect("spawn nested capture helper");
        let status = helper
            .wait_timeout(Duration::from_secs(5))
            .expect("wait for nested capture helper")
            .expect("nested capture helper timed out");
        assert!(status.success(), "nested capture helper failed: {status}");
        helper.terminate_tree();
    }

    #[test]
    #[cfg(unix)]
    fn timeout_terminates_shell_and_grandchild_process_tree() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let script = "printf partial; echo $$ > shell.pid.tmp && mv shell.pid.tmp shell.pid; sleep 30 & echo $! > grandchild.pid.tmp && mv grandchild.pid.tmp grandchild.pid; wait";
        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(2))
            .output(ShellCommandOutput::Capture);

        let started = Instant::now();
        let outcome = run_shell_command(script, &options).expect("run timed-out shell command");
        let elapsed = started.elapsed();

        assert!(outcome.timed_out, "hanging command did not time out");
        assert!(!outcome.success());
        assert_eq!(outcome.exit_code, None);
        assert_eq!(outcome.stdout, b"partial");
        assert!(
            elapsed < Duration::from_secs(10),
            "timeout cleanup took {elapsed:?}"
        );
        assert!(
            outcome.duration_ms >= 1_500,
            "expected measured timeout duration, got {}ms",
            outcome.duration_ms
        );

        let shell_pid: u32 = std::fs::read_to_string(dir.path().join("shell.pid"))
            .expect("shell should have published its PID before timeout")
            .trim()
            .parse()
            .expect("parse shell PID");
        let grandchild_pid: u32 = std::fs::read_to_string(dir.path().join("grandchild.pid"))
            .expect("grandchild should have published its PID before timeout")
            .trim()
            .parse()
            .expect("parse grandchild PID");

        let exit_deadline = Instant::now() + Duration::from_secs(5);
        while (registry::pid_is_alive(shell_pid) || registry::pid_is_alive(grandchild_pid))
            && Instant::now() < exit_deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !registry::pid_is_alive(shell_pid),
            "shell process {shell_pid} survived timeout"
        );
        assert!(
            !registry::pid_is_alive(grandchild_pid),
            "grandchild process {grandchild_pid} survived shell timeout"
        );
    }

    #[test]
    #[cfg(unix)]
    fn lingering_grandchild_holding_pipe_is_terminated_after_exit() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let script = "printf done; (sleep 30) &";
        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(5))
            .output(ShellCommandOutput::Capture);

        let started = Instant::now();
        let outcome =
            run_shell_command(script, &options).expect("run command with lingering grandchild");
        let elapsed = started.elapsed();

        assert!(outcome.success());
        assert!(!outcome.timed_out);
        assert_eq!(outcome.stdout, b"done");
        assert!(
            elapsed < Duration::from_secs(3),
            "grandchild held pipe open for {elapsed:?}"
        );
    }

    #[test]
    #[cfg(windows)]
    fn windows_timeout_terminates_shell_and_grandchild_process_tree() {
        const HELPER_PID_ENV: &str = "FALLOW_SHELL_TREE_TEST_PID";
        const TEST_NAME: &str =
            "shell_command::tests::windows_timeout_terminates_shell_and_grandchild_process_tree";

        if let Some(pid_path) = std::env::var_os(HELPER_PID_ENV) {
            let pid_path = std::path::PathBuf::from(pid_path);
            let tmp_path = pid_path.with_extension("pid.tmp");
            std::fs::write(&tmp_path, std::process::id().to_string())
                .expect("write temporary grandchild PID");
            std::fs::rename(&tmp_path, &pid_path).expect("publish grandchild PID");
            std::thread::sleep(Duration::from_secs(60));
            return;
        }

        let dir = tempfile::tempdir().expect("temporary directory");
        let pid_path = dir.path().join("grandchild.pid");
        let exe = std::env::current_exe().expect("current test executable");
        let script = format!(
            "set \"{HELPER_PID_ENV}={}\" && start \"\" /B \"{}\" --exact {TEST_NAME} --nocapture && ping.exe -n 60 127.0.0.1 >NUL",
            pid_path.display(),
            exe.display(),
        );
        // Five seconds leaves startup headroom on loaded Windows CI runners
        // while staying far below the 60-second ping and helper sleep.
        let options = ShellCommandOptions::new(dir.path(), Duration::from_secs(5))
            .output(ShellCommandOutput::Discard);

        let started = Instant::now();
        let outcome =
            run_shell_command(&script, &options).expect("run timed-out Windows shell command");
        let elapsed = started.elapsed();

        assert!(
            outcome.timed_out,
            "hanging Windows command did not time out"
        );
        assert!(!outcome.success());
        assert_eq!(outcome.exit_code, None);
        assert!(
            elapsed < Duration::from_secs(20),
            "Windows timeout cleanup took {elapsed:?}"
        );

        let pid_text = std::fs::read_to_string(&pid_path)
            .expect("Windows grandchild should have published its PID before timeout");
        let grandchild_pid: u32 = pid_text.trim().parse().expect("parse grandchild PID");

        let exit_deadline = Instant::now() + Duration::from_secs(10);
        while registry::pid_is_alive(grandchild_pid) && Instant::now() < exit_deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !registry::pid_is_alive(grandchild_pid),
            "Windows grandchild process {grandchild_pid} survived shell timeout"
        );
    }
}
