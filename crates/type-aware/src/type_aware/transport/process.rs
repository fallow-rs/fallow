//! Bounded one-shot process IO shared with persistent sessions.

use super::*;

pub(super) fn run_sidecar_json<Request, Response>(
    sidecar: &Path,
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
    let mut command = sidecar_command(sidecar, root, run_external_code)?;
    let mut child = fallow_process::ScopedChild::spawn_process_tree(&mut command)
        .map_err(|err| format!("failed to spawn {}: {err}", sidecar.display()))?;
    let Some(terminator) = child.process_tree_terminator() else {
        return Err("type-aware sidecar process tree was not available".to_owned());
    };
    let _active_sidecar = ActiveSidecarGuard::register(terminator.clone());
    if SIDECAR_TERMINATION_EPOCH.load(Ordering::SeqCst) != termination_epoch {
        let _ = terminator.terminate();
        return Err("type-aware sidecar start was cancelled during shutdown".to_owned());
    }
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.take_stdin(), child.take_stdout(), child.take_stderr())
    else {
        let _ = terminator.terminate();
        let _ = child.wait();
        return Err("type-aware sidecar pipes were not available".to_owned());
    };
    let timeout_guard = SidecarTimeout::start(terminator.clone(), timeout);

    let writer = std::thread::spawn(move || write_request(stdin, &request_bytes));
    let stdout_terminator = terminator.clone();
    let stdout_reader = std::thread::spawn(move || {
        read_bounded_stream(
            stdout,
            max_response_bytes,
            "response",
            Some(stdout_terminator),
        )
    });
    let stderr_reader = std::thread::spawn(move || {
        read_bounded_stream(stderr, MAX_STDERR_BYTES, "stderr", Some(terminator))
    });

    let status = child
        .wait()
        .map_err(|err| format!("failed to wait for type-aware sidecar: {err}"));
    let write_result = join_sidecar_worker("stdin writer", writer);
    let stdout_result = join_sidecar_worker("stdout reader", stdout_reader);
    let stderr_result = join_sidecar_worker("stderr reader", stderr_reader);
    let timeout_result = timeout_guard.finish();

    timeout_result?;
    let stdout = stdout_result?;
    let stderr = stderr_result?;
    let status = status?;
    let output = Output {
        status,
        stdout,
        stderr,
    };
    // A sidecar that fails before it reads the whole request breaks the pipe
    // of the writer. Its exit status and stderr name the cause, so they come
    // before the write error (fallow-rs/fallow#6343).
    validate_process_output(&output)?;
    write_result?;
    serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("failed to parse type-aware sidecar response: {err}"))
}

pub(super) fn sidecar_command(
    sidecar: &Path,
    root: &Path,
    run_external_code: bool,
) -> Result<Command, String> {
    selected_backend()?;
    sidecar_command_with_script(
        sidecar,
        root,
        sidecar_script().as_deref(),
        run_external_code,
    )
}

/// The companion module that the Node.js executable in
/// `FALLOW_TYPE_AWARE_BIN` runs. The npm launcher sets it only on Windows,
/// where a script is not an executable.
pub(super) fn sidecar_script() -> Option<PathBuf> {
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
    let path = fallow_process::HostPaths::from_env()
        .search_path
        .and_then(|value| sanitize_search_path(root, &value));
    let scope_root = fallow_config::project_scope_base(root);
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

pub(super) fn sanitize_search_path(root: &Path, value: &OsStr) -> Option<OsString> {
    let mut safe = Vec::new();
    for entry in std::env::split_paths(value) {
        if !entry.is_absolute() {
            continue;
        }
        let Ok(canonical) = dunce::canonicalize(entry) else {
            continue;
        };
        if canonical.starts_with(root) || safe.contains(&canonical) {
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
    terminator: Option<fallow_process::ProcessTreeTerminator>,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::with_capacity(limit.min(16 * 1024));
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read type-aware sidecar {stream}: {err}"))?;
    if bytes.len() > limit {
        if let Some(terminator) = terminator {
            let _ = terminator.terminate();
        }
        return Err(format!(
            "type-aware sidecar {stream} exceeded the {limit}-byte limit"
        ));
    }
    Ok(bytes)
}

pub(super) fn join_sidecar_worker<T>(
    name: &str,
    worker: std::thread::JoinHandle<Result<T, String>>,
) -> Result<T, String> {
    worker
        .join()
        .map_err(|_| format!("type-aware sidecar {name} panicked"))?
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
            return Err(format!(
                "type-aware sidecar timed out after {} seconds",
                self.duration.as_secs_f64()
            ));
        }
        Ok(())
    }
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

        let command = sidecar_command(&sidecar, &root, false).expect("configure sidecar command");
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

        let command = sidecar_command(&sidecar, &root, true).expect("configure sidecar command");
        let value = command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new(RUN_EXTERNAL_CODE_ENV))
            .and_then(|(_, value)| value);
        assert_eq!(value, Some(std::ffi::OsStr::new("1")));
    }
}
