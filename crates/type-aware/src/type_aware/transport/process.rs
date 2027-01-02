//! Bounded one-shot process IO shared with persistent sessions.

use super::*;

/// The companion to start.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SidecarTarget<'a> {
    pub(super) path: &'a Path,
    /// True when `FALLOW_TYPE_AWARE_BIN` names the companion. Only then does
    /// `FALLOW_TYPE_AWARE_SCRIPT` belong to it.
    pub(super) from_override: bool,
}

impl SidecarTarget<'_> {
    /// The companion module, when `path` is the Node.js executable that runs
    /// it.
    pub(super) fn script(self) -> Option<PathBuf> {
        self.from_override.then(sidecar_script).flatten()
    }
}

/// The longest pause between two checks for the exit of a companion.
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(20);

pub(super) fn run_sidecar_json<Request, Response>(
    target: SidecarTarget<'_>,
    root: &Path,
    request: &Request,
    timeout: Duration,
    max_response_bytes: usize,
    run_external_code: bool,
) -> Result<Response, String>
where
    Request: Serialize + ?Sized,
    Response: DeserializeOwned,
{
    let mut request_bytes = serde_json::to_vec(request)
        .map_err(|err| format!("failed to serialize type-aware request: {err}"))?;
    if request_bytes.len() > MAX_REQUEST_BYTES {
        return Err(format!(
            "type-aware request exceeded the {MAX_REQUEST_BYTES} byte limit"
        ));
    }
    request_bytes.push(b'\n');

    let termination_epoch = SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst);
    let mut command = sidecar_command(target, root, run_external_code)?;
    let mut child = fallow_process::ScopedChild::spawn_process_tree(&mut command)
        .map_err(|err| format!("failed to spawn {}: {err}", target.path.display()))?;
    let Some(terminator) = child.process_tree_terminator() else {
        return Err("type-aware sidecar process tree was not available".to_owned());
    };
    // An early return drops this guard before `child`, which then ends and
    // reaps the process.
    let active_sidecar = ActiveSidecarGuard::register(terminator);
    if SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst) != termination_epoch {
        return Err("type-aware sidecar start was cancelled during shutdown".to_owned());
    }
    let mut streams = SidecarStreams::start(
        &mut child,
        request_bytes,
        max_response_bytes,
        active_sidecar.id,
    )?;
    // A timeout past the range of the clock gives no deadline.
    let outcome = wait_for_exit(
        &mut child,
        &mut streams.stdout,
        Instant::now().checked_add(timeout),
    )
    .map_err(|err| format!("failed to wait for type-aware sidecar: {err}"))?;
    // The reap below frees the process group ID. From here on no other thread
    // can send a signal to it.
    drop(active_sidecar);
    let fallow_process::TreeWaitOutcome::Exited(reaped) = outcome else {
        child.terminate_tree();
        let _ = streams.writer.finish(fallow_process::POST_KILL_DRAIN_GRACE);
        return Err(timeout_error(timeout));
    };
    let output = collect_sidecar_streams(child, streams, reaped)?;
    serde_json::from_slice(&output)
        .map_err(|err| format!("failed to parse type-aware sidecar response: {err}"))
}

/// Wait until the companion exits. The end of stdout stops the pause between
/// two checks, so a normal exit does not cost a full poll interval.
fn wait_for_exit(
    child: &mut fallow_process::ScopedChild,
    stdout: &mut PipeTask<Vec<u8>>,
    deadline: Option<Instant>,
) -> std::io::Result<fallow_process::TreeWaitOutcome> {
    loop {
        let now = Instant::now();
        let remaining = deadline.map(|deadline| deadline.saturating_duration_since(now));
        if remaining.is_some_and(|remaining| remaining.is_zero())
            || stdout.ended_within(remaining.map_or(EXIT_POLL_INTERVAL, |remaining| {
                remaining.min(EXIT_POLL_INTERVAL)
            }))
        {
            return child.wait_tree_timeout(deadline);
        }
        let outcome = child.wait_tree_timeout(Some(now))?;
        if matches!(outcome, fallow_process::TreeWaitOutcome::Exited(_)) {
            return Ok(outcome);
        }
    }
}

/// Reap the exited companion and return its response. `reaped` is the status
/// when the wait already reaped it.
fn collect_sidecar_streams(
    mut child: fallow_process::ScopedChild,
    mut streams: SidecarStreams,
    reaped: Option<std::process::ExitStatus>,
) -> Result<Vec<u8>, String> {
    if !streams.ended_within(fallow_process::POST_EXIT_DRAIN_GRACE) {
        // A descendant holds a pipe open. The leader is not reaped yet, so
        // the process group ID still belongs to this tree.
        child.terminate_registered_tree();
    }
    let status = child
        .finish_tree(reaped)
        .map_err(|err| format!("failed to wait for type-aware sidecar: {err}"));
    let grace = fallow_process::POST_KILL_DRAIN_GRACE;
    let written = streams.writer.finish(grace);
    let output = Output {
        stdout: streams.stdout.finish(grace)?,
        stderr: streams.stderr.finish(grace)?,
        status: status?,
    };
    // A sidecar that fails before it reads the whole request breaks the pipe
    // of the writer. Its exit status and stderr name the cause, so they come
    // before the write error (fallow-rs/fallow#6343).
    validate_process_output(&output)?;
    written?;
    Ok(output.stdout)
}

/// The threads that own the pipes of a one-shot companion.
struct SidecarStreams {
    writer: PipeTask<()>,
    stdout: PipeTask<Vec<u8>>,
    stderr: PipeTask<Vec<u8>>,
}

impl SidecarStreams {
    /// A stream past its limit ends the companion `sidecar_id` early.
    fn start(
        child: &mut fallow_process::ScopedChild,
        request: Vec<u8>,
        max_response_bytes: usize,
        sidecar_id: u64,
    ) -> Result<Self, String> {
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.take_stdin(), child.take_stdout(), child.take_stderr())
        else {
            return Err("type-aware sidecar pipes were not available".to_owned());
        };
        let end_sidecar = move || terminate_active_sidecar(sidecar_id);
        Ok(Self {
            writer: PipeTask::spawn("stdin", move || write_request(stdin, &request)),
            stdout: PipeTask::spawn("stdout", move || {
                read_bounded_stream(stdout, max_response_bytes, "response", end_sidecar)
            }),
            stderr: PipeTask::spawn("stderr", move || {
                read_bounded_stream(stderr, MAX_STDERR_BYTES, "stderr", end_sidecar)
            }),
        })
    }

    /// Wait up to `grace` for the end of all three pipes.
    fn ended_within(&mut self, grace: Duration) -> bool {
        let deadline = Instant::now() + grace;
        let remaining = || deadline.saturating_duration_since(Instant::now());
        self.stdout.ended_within(remaining())
            && self.stderr.ended_within(remaining())
            && self.writer.ended_within(remaining())
    }
}

/// A thread that owns one pipe. A process outside the tree can hold the other
/// end open, so each wait has a limit. A thread that is still blocked after
/// the last wait is detached.
struct PipeTask<T> {
    pipe: &'static str,
    receiver: mpsc::Receiver<Result<T, String>>,
    result: Option<Result<T, String>>,
}

impl<T: Send + 'static> PipeTask<T> {
    fn spawn(
        pipe: &'static str,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        Self {
            pipe,
            receiver,
            result: None,
        }
    }

    fn ended_within(&mut self, grace: Duration) -> bool {
        if self.result.is_none() {
            self.result = match self.receiver.recv_timeout(grace) {
                Ok(result) => Some(result),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => Some(Err(format!(
                    "type-aware sidecar {} thread panicked",
                    self.pipe
                ))),
            };
        }
        self.result.is_some()
    }

    fn finish(mut self, grace: Duration) -> Result<T, String> {
        self.ended_within(grace);
        self.result.unwrap_or_else(|| {
            Err(format!(
                "type-aware sidecar {} stayed open after the exit of the sidecar",
                self.pipe
            ))
        })
    }
}

pub(super) fn sidecar_command(
    target: SidecarTarget<'_>,
    root: &Path,
    run_external_code: bool,
) -> Result<Command, String> {
    selected_backend()?;
    sidecar_command_with_script(
        target.path,
        root,
        target.script().as_deref(),
        run_external_code,
    )
}

/// The companion module that the Node.js executable in
/// `FALLOW_TYPE_AWARE_BIN` runs. The npm launcher sets it only on Windows,
/// where a script is not an executable.
fn sidecar_script() -> Option<PathBuf> {
    if cfg!(windows) {
        non_empty_env(SIDECAR_SCRIPT_ENV).map(PathBuf::from)
    } else {
        None
    }
}

pub(super) fn sidecar_command_with_script(
    sidecar: &Path,
    root: &Path,
    script: Option<&Path>,
    run_external_code: bool,
) -> Result<Command, String> {
    let install_dir = sidecar.parent().ok_or_else(|| {
        format!(
            "type-aware sidecar {} has no trusted parent directory",
            sidecar.display()
        )
    })?;
    let mut command = Command::new(sidecar);
    #[cfg(windows)]
    let launch_via_script = if let Some(script) = script {
        let script = canonical_sidecar_path(script)?;
        command.arg(script);
        true
    } else {
        false
    };
    #[cfg(not(windows))]
    let _ = script;
    command
        .current_dir(install_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    fallow_process::close_inherited_descriptors(&mut command);
    restrict_sidecar_environment(&mut command, root, run_external_code);
    #[cfg(windows)]
    if launch_via_script {
        // VS Code supplies its Electron executable as `process.execPath`.
        // Node ignores this variable, while Electron needs it to run the
        // bundled module as a plain Node process.
        command.env("ELECTRON_RUN_AS_NODE", "1");
    }
    Ok(command)
}

/// The environment variable that names the read scope base of the checker.
/// The companion accepts it only when it is the root or a directory above it.
const SCOPE_ROOT_ENV: &str = "FALLOW_TYPE_AWARE_SCOPE_ROOT";

/// The environment variable that gives the checkout relation of an audit
/// base snapshot (see [`fallow_config::snapshot_checkout`]) as JSON. fallow
/// sets it only for a root inside a base snapshot.
const BASE_SNAPSHOT_ENV: &str = "FALLOW_TYPE_AWARE_BASE_SNAPSHOT";

fn snapshot_pair(link: &fallow_config::SnapshotLink) -> Option<[&str; 2]> {
    Some([link.snapshot.to_str()?, link.checkout.to_str()?])
}

/// The JSON value of [`BASE_SNAPSHOT_ENV`] for the analysis root `root`:
/// `{"links": [[snapshot, checkout], ...], "tree": [snapshot, checkout] | null}`.
/// A pair with a path that is not UTF-8 is left out.
fn base_snapshot_env(root: &Path) -> Option<String> {
    let relation = fallow_config::snapshot_checkout(root)?;
    let links = relation
        .links
        .iter()
        .filter_map(snapshot_pair)
        .collect::<Vec<_>>();
    let tree = relation.tree.as_ref().and_then(snapshot_pair);
    serde_json::to_string(&serde_json::json!({ "links": links, "tree": tree })).ok()
}

fn restrict_sidecar_environment(command: &mut Command, root: &Path, run_external_code: bool) {
    const ALLOWED_ENV: &[&str] = &[
        "HOME",
        "PATHEXT",
        "COMSPEC",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "USERPROFILE",
        "WINDIR",
    ];
    let values = ALLOWED_ENV
        .iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (*key, value)))
        .collect::<Vec<_>>();
    let scope_root = fallow_config::project_scope_base(root);
    let path = fallow_process::HostPaths::from_env()
        .search_path
        .and_then(|value| sanitize_search_path(root, &scope_root, &value));
    let base_snapshot = base_snapshot_env(root);
    command.env_clear();
    command.envs(values);
    command.env(SCOPE_ROOT_ENV, scope_root);
    if let Some(base_snapshot) = base_snapshot {
        command.env(BASE_SNAPSHOT_ENV, base_snapshot);
    }
    if let Ok(backend) = selected_backend() {
        command.env(BACKEND_ENV, backend.family);
    }
    if run_external_code {
        command.env(RUN_EXTERNAL_CODE_ENV, "1");
    }
    if let Some(path) = path {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    command.env("NoDefaultCurrentDirectoryInExePath", "1");
}

/// The `PATH` of the companion: the absolute entries of `value` outside the
/// project. A project can put its own `node` in `node_modules/.bin`, also at
/// the workspace root above the analysis root.
pub(super) fn sanitize_search_path(
    root: &Path,
    scope_root: &Path,
    value: &OsStr,
) -> Option<OsString> {
    let project = [root, scope_root]
        .map(|dir| dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    let mut safe = Vec::new();
    for entry in std::env::split_paths(value) {
        if !entry.is_absolute() {
            continue;
        }
        let Ok(canonical) = dunce::canonicalize(entry) else {
            continue;
        };
        if project.iter().any(|dir| canonical.starts_with(dir)) || safe.contains(&canonical) {
            continue;
        }
        safe.push(canonical);
    }
    std::env::join_paths(fallow_process::without_bun_node_dirs(safe)).ok()
}

fn write_request(mut stdin: std::process::ChildStdin, request: &[u8]) -> Result<(), String> {
    stdin
        .write_all(request)
        .and_then(|()| stdin.flush())
        .map_err(|err| format!("failed to write type-aware request: {err}"))
}

pub(super) fn read_bounded_stream(
    reader: impl Read,
    limit: usize,
    stream: &str,
    on_overflow: impl FnOnce(),
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(limit.min(16 * 1024));
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read type-aware sidecar {stream}: {err}"))?;
    if bytes.len() > limit {
        on_overflow();
        return Err(format!(
            "type-aware sidecar {stream} exceeded the {limit}-byte limit"
        ));
    }
    Ok(bytes)
}

pub(super) struct SidecarTimeout {
    done: mpsc::Sender<()>,
    timed_out: Arc<AtomicBool>,
    watcher: std::thread::JoinHandle<()>,
    duration: Duration,
}

impl SidecarTimeout {
    pub(super) fn start(
        terminator: fallow_process::ProcessTreeTerminator,
        duration: Duration,
    ) -> Self {
        let timed_out = Arc::new(AtomicBool::new(false));
        let watcher_timed_out = Arc::clone(&timed_out);
        let (done, done_rx) = mpsc::channel();
        let watcher = std::thread::spawn(move || match done_rx.recv_timeout(duration) {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                watcher_timed_out.store(true, Ordering::Release);
                let _ = terminator.terminate();
            }
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
        });
        Self {
            done,
            timed_out,
            watcher,
            duration,
        }
    }

    pub(super) fn finish(self) -> Result<(), String> {
        let _ = self.done.send(());
        let _ = self.watcher.join();
        if self.timed_out.load(Ordering::Acquire) {
            return Err(timeout_error(self.duration));
        }
        Ok(())
    }
}

fn timeout_error(timeout: Duration) -> String {
    format!(
        "type-aware sidecar timed out after {} seconds",
        timeout.as_secs_f64()
    )
}

/// The error text of a companion that refuses the protocol of the request.
/// A companion of an older release exits with it before it answers, so the
/// version check of the response never runs.
const UNSUPPORTED_PROTOCOL: &str = "unsupported protocol_version";

fn validate_process_output(output: &Output) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = bounded_text(&output.stderr, MAX_STDERR_CHARS);
    let suffix = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    let mut message = format!(
        "type-aware sidecar exited with status {}{suffix}",
        output.status
    );
    if stderr.contains(UNSUPPORTED_PROTOCOL) {
        message.push_str(". The companion speaks another type-aware protocol. ");
        message.push_str(&super::discovery::protocol_mismatch_hint());
    }
    Err(message)
}

pub(super) fn bounded_text(bytes: &[u8], max_chars: usize) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The last `max_chars` characters of `bytes`. A long session writes warnings
/// before the error that ends it, so the end names the cause.
pub(super) fn bounded_text_tail(bytes: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let skipped = text.chars().count().saturating_sub(max_chars);
    text.chars().skip(skipped).collect()
}

#[cfg(test)]
mod scope_root_tests {
    use super::*;

    /// The companion gets the Git work tree of the root as its read scope
    /// base, so a package root can read the shared configs of the work tree.
    #[test]
    fn the_sidecar_command_names_the_work_tree_as_the_scope_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dunce::canonicalize(dir.path()).expect("canonical");
        std::fs::create_dir(top.join(".git")).expect("mkdir");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        let sidecar = top.join("install/fallow-type-aware.mjs");

        let command =
            sidecar_command(sibling(&sidecar), &root, false).expect("configure sidecar command");
        let scope_root = command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new(SCOPE_ROOT_ENV))
            .and_then(|(_, value)| value)
            .map(PathBuf::from);

        assert_eq!(scope_root, Some(top));
        assert!(
            command
                .get_envs()
                .all(|(key, _)| key != std::ffi::OsStr::new(BASE_SNAPSHOT_ENV)),
            "a root outside a base snapshot gets no checkout relation",
        );
        assert!(
            command
                .get_envs()
                .all(|(key, _)| key != std::ffi::OsStr::new(RUN_EXTERNAL_CODE_ENV)),
            "external code execution stays off by default",
        );
    }

    #[test]
    fn sidecar_command_forwards_run_external_code_only_when_opted_in() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        let sidecar = root.join("install/fallow-type-aware.mjs");

        let command =
            sidecar_command(sibling(&sidecar), &root, true).expect("configure sidecar command");
        let value = command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new(RUN_EXTERNAL_CODE_ENV))
            .and_then(|(_, value)| value);
        assert_eq!(value, Some(std::ffi::OsStr::new("1")));
    }
}
