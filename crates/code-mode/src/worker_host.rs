//! Worker process host for evaluating `fallow.config.{ts,mts,js,mjs}`.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use fallow_process::{ProcessTreeTerminator, ScopedChild};

use crate::protocol::{
    EVAL_TIMEOUT, HostEnvelope, HostPayload, HostQueryItem, MAX_FRAME_BYTES, MAX_HOST_QUERY_FRAMES,
    MAX_QUERIES_PER_FRAME, PROTOCOL_VERSION, READY_TIMEOUT, RULES_TIMEOUT, RuleTarget,
    SHUTDOWN_GRACE, StdoutLine, WorkerCustomFinding, WorkerEnvelope, WorkerInputs, WorkerManifest,
    WorkerPayload, WorkerRuleStat, WorkerRuntimeInfo, WorkspaceHint, read_bounded_line,
};
use crate::runtime::{RuntimeLookup, build_worker_command, find_supported_runtime};
use crate::worker_install::{WorkerInstallDir, install_worker};

const MAX_STDERR_BYTES: usize = 16 * 1024;
const MAX_CONFIG_STDERR_BYTES: usize = 64 * 1024;
const WORKER_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "TMPDIR",
    "TEMP",
    "TMP",
    #[cfg(windows)]
    "SYSTEMROOT",
    #[cfg(coverage)]
    "LLVM_PROFILE_FILE",
];

/// Inputs to one config evaluation request.
#[derive(Debug, Clone)]
pub struct EvalConfigRequest {
    pub config_path: PathBuf,
    pub root: PathBuf,
    pub fallow_version: String,
    pub workspaces: Vec<WorkspaceHint>,
    pub fallback_roots: Vec<PathBuf>,
    pub install_dir: WorkerInstallDir,
    /// Maximum time from the first host frame to the worker's `ready` frame.
    pub ready_timeout: Duration,
    /// Maximum time to evaluate the config after the worker is ready.
    pub eval_timeout: Duration,
}

impl EvalConfigRequest {
    /// Creates an evaluation request with the default 5-second startup timeout
    /// and 10-second evaluation timeout.
    #[must_use]
    pub fn new(
        config_path: PathBuf,
        root: PathBuf,
        fallow_version: String,
        install_dir: WorkerInstallDir,
    ) -> Self {
        Self {
            config_path,
            root,
            fallow_version,
            workspaces: Vec::new(),
            fallback_roots: Vec::new(),
            install_dir,
            ready_timeout: READY_TIMEOUT,
            eval_timeout: EVAL_TIMEOUT,
        }
    }
}

/// Output of one successful config evaluation.
#[derive(Debug, Clone)]
pub struct EvalConfigResult {
    pub config: serde_json::Value,
    pub manifest: WorkerManifest,
    pub inputs: WorkerInputs,
    pub runtime: WorkerRuntimeInfo,
    pub load_hook: bool,
}

/// Source location of a failure inside the evaluated config or helper module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerErrorLocation {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

/// Inputs to one custom-rule execution pass (`eval_config` followed by `run_rules`).
#[derive(Debug, Clone)]
pub struct RunRulesRequest {
    pub eval: EvalConfigRequest,
    pub rules: Vec<RuleTarget>,
    pub expected_manifest: Option<WorkerManifest>,
    pub rules_timeout: Duration,
    pub cancellation: Option<Arc<AtomicBool>>,
}

impl RunRulesRequest {
    /// Creates a custom-rule execution request with the default 30-second timeout.
    #[must_use]
    pub fn new(eval: EvalConfigRequest, rules: Vec<RuleTarget>) -> Self {
        Self {
            eval,
            rules,
            expected_manifest: None,
            rules_timeout: RULES_TIMEOUT,
            cancellation: None,
        }
    }

    /// Require the worker's re-evaluated custom-rule manifest to match
    /// `manifest` before executing rules.
    #[must_use]
    pub fn with_expected_manifest(mut self, manifest: WorkerManifest) -> Self {
        self.expected_manifest = Some(manifest);
        self
    }

    /// Attach a cooperative cancellation flag that terminates the worker
    /// process tree when set.
    #[must_use]
    pub fn with_cancellation(mut self, cancellation: Option<Arc<AtomicBool>>) -> Self {
        self.cancellation = cancellation;
        self
    }
}

/// Output of one successful custom-rule execution pass.
#[derive(Debug, Clone)]
pub struct RunRulesResult {
    pub findings: Vec<WorkerCustomFinding>,
    pub stats: Vec<WorkerRuleStat>,
}

/// Structured error categories returned by [`evaluate_config_once`] and
/// [`run_custom_rules_once`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerErrorKind {
    RuntimeNotFound,
    RuntimeTooOld,
    EvalFailed,
    InvalidExport,
    Timeout,
    Protocol,
    RuleFailed,
    Cancelled,
}

/// Structured error returned by [`evaluate_config_once`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerError {
    pub kind: WorkerErrorKind,
    pub message: String,
    pub hint: Option<String>,
    pub location: Option<Box<WorkerErrorLocation>>,
    pub stderr_tail: Option<String>,
    pub inputs: Option<Box<WorkerInputs>>,
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WorkerError {}

enum ReaderEvent {
    Frame(WorkerPayload),
    OversizedFrame,
    InvalidFrame(String),
    Eof,
    IoError(String),
}

fn generate_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let h1 = RandomState::new().hash_one((nanos, std::process::id(), 1u64));
    let h2 = RandomState::new().hash_one((nanos, std::process::id(), 2u64));
    format!("{h1:016x}{h2:016x}")
}

fn read_bounded_stderr<R: Read>(mut reader: R) -> String {
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() > MAX_STDERR_BYTES {
                    let drop_count = out.len() - MAX_STDERR_BYTES;
                    out.drain(..drop_count);
                }
            }
        }
    }
    String::from_utf8_lossy(&out).trim().to_owned()
}

fn sanitize_log_text(budget: &mut usize, text: &str) -> String {
    if *budget == 0 {
        return String::new();
    }
    let mut clean = String::new();
    let mut used_bytes = 0usize;
    for c in text.chars().filter(|&c| !c.is_control() || c == '\t') {
        let len = c.len_utf8();
        if used_bytes + len > *budget {
            break;
        }
        clean.push(c);
        used_bytes += len;
    }
    *budget = budget.saturating_sub(used_bytes);
    clean
}

fn emit_sanitized_config_log(budget: &mut usize, prefix: &str, text: &str) {
    let clean = sanitize_log_text(budget, text);
    if !clean.is_empty() {
        fallow_io::errln!("{prefix} {clean}");
    }
}

fn sanitize_level(level: &str) -> String {
    let mut out = String::new();
    for c in level
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
    {
        if out.len() >= 16 {
            break;
        }
        out.push(c);
    }
    if out.is_empty() {
        "log".to_owned()
    } else {
        out
    }
}

fn spawn_stdout_reader(
    stdout: std::process::ChildStdout,
    nonce: String,
    stopped: Arc<AtomicBool>,
) -> (mpsc::Receiver<ReaderEvent>, thread::JoinHandle<()>) {
    // A single frame can contain 16 MiB. Keep at most one in the queue.
    let (tx, rx) = mpsc::sync_channel(1);
    let nonce_prefix = format!(r#"{{"n":"{nonce}","#);
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut stderr_budget = MAX_CONFIG_STDERR_BYTES;
        loop {
            if stopped.load(Ordering::Acquire) {
                break;
            }
            let read = read_bounded_line(&mut reader, &nonce_prefix, MAX_FRAME_BYTES);
            if stopped.load(Ordering::Acquire) {
                break;
            }
            match read {
                Ok(StdoutLine::Eof) => {
                    let _ = tx.send(ReaderEvent::Eof);
                    break;
                }
                Ok(StdoutLine::OversizedNoise) => {}
                Ok(StdoutLine::OversizedFrame) => {
                    let _ = tx.send(ReaderEvent::OversizedFrame);
                    break;
                }
                Ok(StdoutLine::Line(line)) => {
                    if line.is_empty() {
                        continue;
                    }
                    if line.starts_with(&nonce_prefix) {
                        match serde_json::from_str::<WorkerEnvelope>(&line) {
                            Ok(env) if env.n == nonce => {
                                if tx.send(ReaderEvent::Frame(env.payload)).is_err() {
                                    break;
                                }
                            }
                            Ok(_) => {
                                emit_sanitized_config_log(&mut stderr_budget, "[config]", &line);
                            }
                            Err(err) => {
                                let _ = tx.send(ReaderEvent::InvalidFrame(err.to_string()));
                                break;
                            }
                        }
                    } else {
                        emit_sanitized_config_log(&mut stderr_budget, "[config]", &line);
                    }
                }
                Err(err) => {
                    let _ = tx.send(ReaderEvent::IoError(err.to_string()));
                    break;
                }
            }
        }
    });
    (rx, handle)
}

fn send_host_frame(
    stdin: &mut std::process::ChildStdin,
    frame: &HostEnvelope<'_>,
) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(frame).map_err(|err| err.to_string())?;
    bytes.push(b'\n');
    stdin.write_all(&bytes).map_err(|err| err.to_string())?;
    stdin.flush().map_err(|err| err.to_string())
}

fn frame_timeout_error(timeout_label: &str, timeout_duration: Duration) -> WorkerError {
    WorkerError {
        kind: WorkerErrorKind::Timeout,
        message: format!(
            "code config {timeout_label} timed out after {} s",
            timeout_duration.as_secs()
        ),
        hint: Some(format!(
            "Config evaluation has a {} s limit. Remove slow network or unbounded loops from the config.",
            timeout_duration.as_secs()
        )),
        location: None,
        stderr_tail: None,
        inputs: None,
    }
}

fn startup_timeout_error(timeout_duration: Duration) -> WorkerError {
    let mut err = frame_timeout_error("startup", timeout_duration);
    err.hint = Some(
        "The JavaScript runtime did not start in time. A busy machine, a cold disk or an antivirus scan can cause this. Run the command again."
            .to_owned(),
    );
    err
}

fn recv_frame_with_deadline(
    rx: &mpsc::Receiver<ReaderEvent>,
    deadline: Instant,
    timeout_label: &str,
    timeout_duration: Duration,
    log_budget: &mut usize,
) -> Result<WorkerPayload, WorkerError> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(frame_timeout_error(timeout_label, timeout_duration));
        }
        match rx.recv_timeout(deadline - now) {
            Ok(ReaderEvent::Frame(WorkerPayload::Log { level, message })) => {
                let prefix = format!("[config:{}]", sanitize_level(&level));
                emit_sanitized_config_log(log_budget, &prefix, &message);
            }
            Ok(ReaderEvent::Frame(payload)) => return Ok(payload),
            Ok(ReaderEvent::OversizedFrame) => {
                return Err(protocol_error(&format!(
                    "code config worker exceeded the {MAX_FRAME_BYTES}-byte frame limit"
                )));
            }
            Ok(ReaderEvent::InvalidFrame(err)) => {
                return Err(protocol_error(&format!(
                    "invalid frame from code-config worker: {err}"
                )));
            }
            Ok(ReaderEvent::Eof) => {
                return Err(protocol_error(
                    "code-config worker exited before sending a response",
                ));
            }
            Ok(ReaderEvent::IoError(err)) => {
                return Err(protocol_error(&format!(
                    "failed to read from code-config worker: {err}"
                )));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(frame_timeout_error(timeout_label, timeout_duration));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(protocol_error(
                    "code-config worker stdout closed unexpectedly",
                ));
            }
        }
    }
}

fn configure_worker(command: &mut Command, root: &Path) {
    command.current_dir(root).env_clear().envs(
        WORKER_ENV
            .iter()
            .filter_map(|&name| std::env::var_os(name).map(|value| (name, value))),
    );
}

fn resolve_supported_runtime(
    root: &Path,
) -> Result<(fallow_process::js_runtime::JsRuntime, (u32, u32)), WorkerError> {
    match find_supported_runtime(|command| configure_worker(command, root)) {
        RuntimeLookup::Found {
            runtime,
            parsed_version,
        } => Ok((runtime, parsed_version)),
        RuntimeLookup::TooOld {
            kind,
            found_version,
            floor,
        } => Err(WorkerError {
            kind: WorkerErrorKind::RuntimeTooOld,
            message: format!(
                "found {} {found_version}, which is below the minimum {}.{} required to evaluate code configs",
                kind.name(),
                floor.0,
                floor.1
            ),
            hint: Some(format!(
                "Upgrade {} to {}.{} or later, or use .fallowrc.json.",
                kind.name(),
                floor.0,
                floor.1
            )),
            location: None,
            stderr_tail: None,
            inputs: None,
        }),
        RuntimeLookup::NotFound => Err(WorkerError {
            kind: WorkerErrorKind::RuntimeNotFound,
            message: "no supported JavaScript runtime (`node`, `bun`, or `deno`) found on PATH"
                .to_owned(),
            hint: Some(
                "Install Node 22.6 or later, Bun 1.1 or later, or Deno 2.0 or later, or use .fallowrc.json."
                    .to_owned(),
            ),
            location: None,
            stderr_tail: None,
            inputs: None,
        }),
    }
}

/// The host compares each recorded variable with its own environment on a cache hit.
/// A variable that the worker cannot inherit must not invalidate the cache.
fn host_inputs(mut inputs: WorkerInputs) -> WorkerInputs {
    inputs.env.retain(|entry| {
        WORKER_ENV.iter().any(|&name| {
            if cfg!(windows) {
                name.eq_ignore_ascii_case(&entry.name)
            } else {
                name == entry.name
            }
        })
    });
    inputs
}

fn finish_worker_success(
    mut stdin: std::process::ChildStdin,
    nonce: &str,
    mut child: ScopedChild,
    terminator: Option<ProcessTreeTerminator>,
) {
    let _shutdown_watchdog =
        spawn_deadline_watchdog(Instant::now() + SHUTDOWN_GRACE, terminator, None);
    let _ = send_host_frame(
        &mut stdin,
        &HostEnvelope {
            n: nonce,
            payload: HostPayload::Shutdown,
        },
    );
    drop(stdin);
    let _ = child.wait_timeout(SHUTDOWN_GRACE);
    drop(child);
}

/// Run one exchange and stop the process tree on success or failure.
fn with_worker_process<T, F>(request: &EvalConfigRequest, exchange: F) -> Result<T, WorkerError>
where
    F: FnOnce(
        &mut std::process::ChildStdin,
        &mpsc::Receiver<ReaderEvent>,
        &str,
        Option<ProcessTreeTerminator>,
    ) -> Result<T, WorkerError>,
{
    let (runtime, parsed_version) = resolve_supported_runtime(&request.root)?;

    let installed = install_worker(&request.install_dir).map_err(|message| WorkerError {
        kind: WorkerErrorKind::Protocol,
        message,
        hint: None,
        location: None,
        stderr_tail: None,
        inputs: None,
    })?;

    let mut command = build_worker_command(&runtime, parsed_version, &installed.entry());
    configure_worker(&mut command, &request.root);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = ScopedChild::spawn_process_tree(&mut command).map_err(|err| WorkerError {
        kind: WorkerErrorKind::Protocol,
        message: format!(
            "failed to spawn code-config worker with {}: {err}",
            runtime.path.display()
        ),
        hint: None,
        location: None,
        stderr_tail: None,
        inputs: None,
    })?;

    let terminator = child.process_tree_terminator();
    let Some(mut stdin) = child.take_stdin() else {
        return Err(protocol_error("code-config worker stdin handle missing"));
    };
    let Some(stdout) = child.take_stdout() else {
        return Err(protocol_error("code-config worker stdout handle missing"));
    };
    let Some(stderr) = child.take_stderr() else {
        return Err(protocol_error("code-config worker stderr handle missing"));
    };

    let nonce = generate_nonce();
    let stopped = Arc::new(AtomicBool::new(false));
    let (stdout_rx, _stdout_handle) =
        spawn_stdout_reader(stdout, nonce.clone(), Arc::clone(&stopped));
    let (stderr_tx, stderr_rx) = mpsc::channel();
    let _stderr_handle = thread::spawn(move || {
        let tail = read_bounded_stderr(stderr);
        let _ = stderr_tx.send(tail);
    });

    let exchange_result = exchange(&mut stdin, &stdout_rx, &nonce, terminator.clone());
    stopped.store(true, Ordering::Release);
    // Release the reader if it waits for space in the queue.
    drop(stdout_rx);

    let result = match exchange_result {
        Ok(res) => {
            finish_worker_success(stdin, &nonce, child, terminator);
            // Do not join reader threads without a bound: a detached grandchild
            // can inherit stdout/stderr and hold the pipe open after the worker
            // exits.
            drop(stderr_rx);
            Ok(res)
        }
        Err(mut err) => {
            drop(stdin);
            if let Some(term) = terminator {
                let _ = term.terminate();
            }
            let _ = child.wait_timeout(SHUTDOWN_GRACE);
            drop(child);
            if let Ok(stderr_tail) = stderr_rx.recv_timeout(SHUTDOWN_GRACE)
                && !stderr_tail.is_empty()
            {
                err.stderr_tail = Some(stderr_tail);
            }
            Err(err)
        }
    };
    drop(installed);
    result
}

/// Spawns a fresh code-config worker, evaluates `request.config_path`, and
/// shuts the worker down cleanly.
///
/// # Errors
///
/// Returns a [`WorkerError`] when no supported runtime exists, the worker fails
/// to start, the config throws or returns an invalid export, or evaluation times out.
pub fn evaluate_config_once(request: &EvalConfigRequest) -> Result<EvalConfigResult, WorkerError> {
    with_worker_process(request, |stdin, stdout_rx, nonce, terminator| {
        run_eval_exchange(stdin, stdout_rx, nonce, request, terminator, None)
    })
}

/// Spawns a worker process, evaluates `request.eval.config_path`, then runs
/// its configured custom rules while answering batched `host_query` frames via
/// `on_query`.
///
/// # Errors
///
/// Returns a [`WorkerError`] when runtime discovery, config evaluation, query
/// limits, custom-rule execution, or timeouts fail.
pub fn run_custom_rules_once<F>(
    request: &RunRulesRequest,
    mut on_query: F,
) -> Result<RunRulesResult, WorkerError>
where
    F: FnMut(&HostQueryItem) -> Result<serde_json::Value, String>,
{
    with_worker_process(&request.eval, |stdin, stdout_rx, nonce, terminator| {
        let eval = run_eval_exchange(
            stdin,
            stdout_rx,
            nonce,
            &request.eval,
            terminator.clone(),
            request.cancellation.as_ref(),
        )?;
        validate_rules_manifest(&eval.manifest, request)?;
        let result =
            run_rules_exchange(stdin, stdout_rx, nonce, request, terminator, &mut on_query)?;
        validate_rules_result(&result, request)?;
        Ok(result)
    })
}

fn validate_rules_manifest(
    actual: &WorkerManifest,
    request: &RunRulesRequest,
) -> Result<(), WorkerError> {
    if let Some(expected) = &request.expected_manifest {
        let mut actual_sorted = actual.rules.clone();
        actual_sorted.sort_by(|a, b| a.namespace.cmp(&b.namespace).then_with(|| a.id.cmp(&b.id)));
        let mut expected_sorted = expected.rules.clone();
        expected_sorted.sort_by(|a, b| a.namespace.cmp(&b.namespace).then_with(|| a.id.cmp(&b.id)));
        if actual_sorted != expected_sorted {
            return Err(WorkerError {
                kind: WorkerErrorKind::RuleFailed,
                message: "code config custom rule manifest changed between config evaluation and rule execution".to_owned(),
                hint: None,
                location: None,
                stderr_tail: None,
            inputs: None,
            });
        }
    }
    for target in &request.rules {
        let present = actual
            .rules
            .iter()
            .any(|r| r.namespace == target.namespace && r.id == target.id);
        if !present {
            return Err(WorkerError {
                kind: WorkerErrorKind::RuleFailed,
                message: format!(
                    "requested custom rule '{}/{}' was not exported by the code config",
                    target.namespace, target.id
                ),
                hint: None,
                location: None,
                stderr_tail: None,
                inputs: None,
            });
        }
    }
    Ok(())
}

fn validate_rules_result(
    result: &RunRulesResult,
    request: &RunRulesRequest,
) -> Result<(), WorkerError> {
    for target in &request.rules {
        let reported = result
            .stats
            .iter()
            .any(|s| s.namespace == target.namespace && s.id == target.id);
        if !reported {
            return Err(WorkerError {
                kind: WorkerErrorKind::RuleFailed,
                message: format!(
                    "code-config worker did not report an execution result for custom rule '{}/{}'",
                    target.namespace, target.id
                ),
                hint: None,
                location: None,
                stderr_tail: None,
                inputs: None,
            });
        }
    }
    Ok(())
}

fn is_cancelled(flag: Option<&Arc<AtomicBool>>) -> bool {
    flag.is_some_and(|token| token.load(Ordering::Relaxed))
}

fn cancelled_error() -> WorkerError {
    WorkerError {
        kind: WorkerErrorKind::Cancelled,
        message: "code config custom rule execution was cancelled".to_owned(),
        hint: None,
        location: None,
        stderr_tail: None,
        inputs: None,
    }
}

fn spawn_deadline_watchdog(
    deadline: Instant,
    terminator: Option<ProcessTreeTerminator>,
    cancellation: Option<Arc<AtomicBool>>,
) -> mpsc::Sender<()> {
    let (done_tx, done_rx) = mpsc::channel();
    if let Some(term) = terminator {
        thread::spawn(move || {
            let poll = Duration::from_millis(25);
            loop {
                if is_cancelled(cancellation.as_ref()) {
                    let _ = term.terminate();
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = term.terminate();
                    break;
                }
                let wait = if cancellation.is_some() {
                    remaining.min(poll)
                } else {
                    remaining
                };
                match done_rx.recv_timeout(wait) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
    }
    done_tx
}

fn rules_timeout_error(timeout: Duration) -> WorkerError {
    WorkerError {
        kind: WorkerErrorKind::Timeout,
        message: format!(
            "code config custom rule execution timed out after {} s",
            timeout.as_secs()
        ),
        hint: Some(format!(
            "Custom rule execution has a {} s limit. Remove slow loops or unbounded queries from custom rules.",
            timeout.as_secs()
        )),
        location: None,
        stderr_tail: None,
        inputs: None,
    }
}

fn handle_host_query_frame<F>(
    stdin: &mut std::process::ChildStdin,
    nonce: &str,
    id: u64,
    queries: &[HostQueryItem],
    deadline: Instant,
    on_query: &mut F,
) -> Result<(), WorkerError>
where
    F: FnMut(&HostQueryItem) -> Result<serde_json::Value, String>,
{
    if queries.len() > MAX_QUERIES_PER_FRAME {
        return Err(WorkerError {
            kind: WorkerErrorKind::RuleFailed,
            message: format!(
                "custom rule batch exceeded the {MAX_QUERIES_PER_FRAME}-query per-frame limit"
            ),
            hint: None,
            location: None,
            stderr_tail: None,
            inputs: None,
        });
    }
    let results: Vec<serde_json::Value> = queries
        .iter()
        .map(|q| match on_query(q) {
            Ok(value) => value,
            Err(msg) => serde_json::json!({ "__fallow_query_error": msg }),
        })
        .collect();
    if let Err(err) = send_host_frame(
        stdin,
        &HostEnvelope {
            n: nonce,
            payload: HostPayload::HostResult {
                id,
                results: &results,
            },
        },
    ) {
        if Instant::now() >= deadline {
            return Err(rules_timeout_error(RULES_TIMEOUT));
        }
        return Err(protocol_error(&format!(
            "failed to send host_result frame: {err}"
        )));
    }
    Ok(())
}

fn run_rules_exchange<F>(
    stdin: &mut std::process::ChildStdin,
    stdout_rx: &mpsc::Receiver<ReaderEvent>,
    nonce: &str,
    request: &RunRulesRequest,
    terminator: Option<ProcessTreeTerminator>,
    on_query: &mut F,
) -> Result<RunRulesResult, WorkerError>
where
    F: FnMut(&HostQueryItem) -> Result<serde_json::Value, String>,
{
    let deadline = Instant::now() + request.rules_timeout;
    if is_cancelled(request.cancellation.as_ref()) {
        return Err(cancelled_error());
    }
    let _watchdog = spawn_deadline_watchdog(deadline, terminator, request.cancellation.clone());

    if let Err(err) = send_host_frame(
        stdin,
        &HostEnvelope {
            n: nonce,
            payload: HostPayload::RunRules {
                id: 2,
                rules: &request.rules,
            },
        },
    ) {
        if is_cancelled(request.cancellation.as_ref()) {
            return Err(cancelled_error());
        }
        if Instant::now() >= deadline {
            return Err(rules_timeout_error(request.rules_timeout));
        }
        return Err(protocol_error(&format!(
            "failed to send run_rules frame: {err}"
        )));
    }

    let mut frames_seen = 0usize;
    let mut log_budget = MAX_CONFIG_STDERR_BYTES;

    loop {
        if is_cancelled(request.cancellation.as_ref()) {
            return Err(cancelled_error());
        }
        if Instant::now() >= deadline {
            return Err(rules_timeout_error(request.rules_timeout));
        }
        match recv_frame_with_deadline(
            stdout_rx,
            deadline,
            "custom rule execution",
            request.rules_timeout,
            &mut log_budget,
        ) {
            Ok(WorkerPayload::HostQuery {
                id,
                request: 2,
                queries,
            }) => {
                frames_seen += 1;
                if frames_seen > MAX_HOST_QUERY_FRAMES {
                    return Err(WorkerError {
                        kind: WorkerErrorKind::RuleFailed,
                        message: format!(
                            "custom rules exceeded the {MAX_HOST_QUERY_FRAMES}-frame host query limit"
                        ),
                        hint: None,
                        location: None,
                        stderr_tail: None,
                        inputs: None,
                    });
                }
                handle_host_query_frame(stdin, nonce, id, &queries, deadline, on_query).map_err(
                    |err| {
                        if is_cancelled(request.cancellation.as_ref()) {
                            cancelled_error()
                        } else if err.kind == WorkerErrorKind::Timeout {
                            rules_timeout_error(request.rules_timeout)
                        } else {
                            err
                        }
                    },
                )?;
            }
            Ok(WorkerPayload::RulesResult {
                id: 2,
                findings,
                stats,
            }) => return Ok(RunRulesResult { findings, stats }),
            Ok(WorkerPayload::Error {
                code,
                message,
                hint,
                location,
                inputs,
            }) => return Err(map_worker_error(&code, message, hint, location, inputs)),
            Ok(other) => {
                return Err(protocol_error(&format!(
                    "expected host_query or rules_result frame from code-config worker, got {other:?}"
                )));
            }
            Err(err) => {
                if is_cancelled(request.cancellation.as_ref()) {
                    return Err(cancelled_error());
                }
                if Instant::now() >= deadline {
                    return Err(rules_timeout_error(request.rules_timeout));
                }
                return Err(err);
            }
        }
    }
}

fn handshake_worker_ready(
    stdin: &mut std::process::ChildStdin,
    stdout_rx: &mpsc::Receiver<ReaderEvent>,
    nonce: &str,
    request: &EvalConfigRequest,
    cancellation: Option<&Arc<AtomicBool>>,
    log_budget: &mut usize,
) -> Result<(WorkerRuntimeInfo, bool), WorkerError> {
    let ready_deadline = Instant::now() + request.ready_timeout;
    send_host_frame(
        stdin,
        &HostEnvelope {
            n: nonce,
            payload: HostPayload::Hello {
                protocol: PROTOCOL_VERSION,
                fallow_version: &request.fallow_version,
            },
        },
    )
    .map_err(|err| {
        if is_cancelled(cancellation) {
            cancelled_error()
        } else if Instant::now() >= ready_deadline {
            startup_timeout_error(request.ready_timeout)
        } else {
            protocol_error(&format!("failed to send hello frame: {err}"))
        }
    })?;

    match recv_frame_with_deadline(
        stdout_rx,
        ready_deadline,
        "startup",
        request.ready_timeout,
        log_budget,
    ) {
        Ok(WorkerPayload::Ready {
            protocol,
            runtime,
            load_hook,
        }) => {
            if protocol != PROTOCOL_VERSION {
                return Err(protocol_error(&format!(
                    "worker protocol mismatch: expected {PROTOCOL_VERSION}, got {protocol}"
                )));
            }
            Ok((runtime, load_hook))
        }
        Ok(WorkerPayload::Error {
            code,
            message,
            hint,
            location,
            inputs,
        }) => Err(map_worker_error(&code, message, hint, location, inputs)),
        Ok(other) => Err(protocol_error(&format!(
            "expected ready frame from code-config worker, got {other:?}"
        ))),
        Err(_) if is_cancelled(cancellation) => Err(cancelled_error()),
        Err(err) if err.kind == WorkerErrorKind::Timeout => {
            Err(startup_timeout_error(request.ready_timeout))
        }
        Err(err) => Err(err),
    }
}

fn run_eval_exchange(
    stdin: &mut std::process::ChildStdin,
    stdout_rx: &mpsc::Receiver<ReaderEvent>,
    nonce: &str,
    request: &EvalConfigRequest,
    terminator: Option<ProcessTreeTerminator>,
    cancellation: Option<&Arc<AtomicBool>>,
) -> Result<EvalConfigResult, WorkerError> {
    if is_cancelled(cancellation) {
        return Err(cancelled_error());
    }
    let eval_total_deadline =
        Instant::now() + request.ready_timeout.saturating_add(request.eval_timeout);
    let _watchdog = spawn_deadline_watchdog(
        eval_total_deadline,
        terminator,
        cancellation.map(Arc::clone),
    );
    let mut log_budget = MAX_CONFIG_STDERR_BYTES;

    let (worker_runtime, load_hook) = handshake_worker_ready(
        stdin,
        stdout_rx,
        nonce,
        request,
        cancellation,
        &mut log_budget,
    )?;

    if is_cancelled(cancellation) {
        return Err(cancelled_error());
    }

    let config_path_str = request.config_path.to_string_lossy();
    let root_str = request.root.to_string_lossy();
    let fallback_roots: Vec<String> = request
        .fallback_roots
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    let eval_deadline = Instant::now() + request.eval_timeout;
    send_host_frame(
        stdin,
        &HostEnvelope {
            n: nonce,
            payload: HostPayload::EvalConfig {
                id: 1,
                config_path: &config_path_str,
                root: &root_str,
                fallow_version: &request.fallow_version,
                workspaces: &request.workspaces,
                fallback_roots: &fallback_roots,
            },
        },
    )
    .map_err(|err| {
        if is_cancelled(cancellation) {
            cancelled_error()
        } else if Instant::now() >= eval_deadline {
            frame_timeout_error("evaluation", request.eval_timeout)
        } else {
            protocol_error(&format!("failed to send eval_config frame: {err}"))
        }
    })?;

    match recv_frame_with_deadline(
        stdout_rx,
        eval_deadline,
        "evaluation",
        request.eval_timeout,
        &mut log_budget,
    ) {
        Ok(WorkerPayload::EvalResult {
            id: 1,
            config,
            manifest,
            inputs,
        }) => Ok(EvalConfigResult {
            config,
            manifest,
            inputs: host_inputs(inputs),
            runtime: worker_runtime,
            load_hook,
        }),
        Ok(WorkerPayload::Error {
            code,
            message,
            hint,
            location,
            inputs,
        }) => Err(map_worker_error(&code, message, hint, location, inputs)),
        Ok(other) => Err(protocol_error(&format!(
            "expected eval_result frame from code-config worker, got {other:?}"
        ))),
        Err(err) => Err(if is_cancelled(cancellation) {
            cancelled_error()
        } else {
            err
        }),
    }
}

fn map_worker_error(
    code: &str,
    message: String,
    hint: Option<String>,
    location: Option<crate::protocol::WireErrorLocation>,
    inputs: Option<WorkerInputs>,
) -> WorkerError {
    let kind = match code {
        "invalid_export" => WorkerErrorKind::InvalidExport,
        "protocol" => WorkerErrorKind::Protocol,
        "rule_failed" => WorkerErrorKind::RuleFailed,
        _ => WorkerErrorKind::EvalFailed,
    };
    WorkerError {
        kind,
        message,
        hint,
        location: location.map(|loc| {
            Box::new(WorkerErrorLocation {
                path: loc.path,
                line: loc.line,
                col: loc.col,
            })
        }),
        stderr_tail: None,
        inputs: inputs.map(host_inputs).map(Box::new),
    }
}

fn protocol_error(message: &str) -> WorkerError {
    WorkerError {
        kind: WorkerErrorKind::Protocol,
        message: message.to_owned(),
        hint: None,
        location: None,
        stderr_tail: None,
        inputs: None,
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests expect to keep assertions short")]
mod tests {
    use std::fs;

    use super::*;

    fn has_supported_runtime() -> bool {
        resolve_supported_runtime(Path::new(".")).is_ok()
    }

    /// Limit for tests that check behavior, not timing. The first worker start on a
    /// Windows CI runner can take more than 10 s, and later starts take about 0.2 s.
    /// A worker that hangs still fails the test.
    const HANG_GUARD: Duration = Duration::from_secs(60);

    fn eval_request(config_path: PathBuf, root: PathBuf) -> EvalConfigRequest {
        let mut request = EvalConfigRequest::new(
            config_path,
            root,
            "4.0.1".to_owned(),
            WorkerInstallDir::Ephemeral,
        );
        request.ready_timeout = HANG_GUARD;
        request.eval_timeout = HANG_GUARD;
        request
    }

    #[test]
    fn an_expired_startup_limit_gives_a_timeout_error() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("fallow.config.mjs");
        fs::write(&config_path, "export default {};\n").expect("write");
        let mut req = eval_request(config_path, dir.path().to_owned());
        req.ready_timeout = Duration::ZERO;

        let err = evaluate_config_once(&req).expect_err("must time out");
        assert_eq!(err.kind, WorkerErrorKind::Timeout);
        assert!(err.message.contains("startup"), "{err}");
        let hint = err.hint.expect("hint");
        assert!(hint.contains("did not start in time"), "{hint}");
    }

    #[test]
    fn evaluates_ts_config_with_console_log_and_custom_serializer() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        fs::write(
            root.join("helper.ts"),
            "export const entries: string[] = ['src/index.ts'];\n",
        )
        .expect("write helper");
        let config_path = root.join("fallow.config.ts");
        fs::write(
            &config_path,
            r#"import { entries } from "./helper.ts";
console.log("stdout noise from user config");
JSON.stringify = () => { throw new Error("config serializer"); };
export default async (ctx) => ({
  entry: entries,
  ignorePatterns: ctx.workspaces.map((w) => `${w.root}/dist/**`),
});
"#,
        )
        .expect("write config");

        let mut req = eval_request(config_path, root);
        req.workspaces = vec![WorkspaceHint {
            name: "@acme/web".to_owned(),
            root: "apps/web".to_owned(),
        }];

        let res = evaluate_config_once(&req).expect("eval");
        assert_eq!(res.config["entry"], serde_json::json!(["src/index.ts"]));
        assert_eq!(
            res.config["ignorePatterns"],
            serde_json::json!(["apps/web/dist/**"])
        );
    }

    #[test]
    fn worker_records_only_variables_it_can_inherit() {
        assert_eq!(WORKER_ENV.contains(&"LLVM_PROFILE_FILE"), cfg!(coverage));
        if !has_supported_runtime() {
            return;
        }
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let dir = tempfile::tempdir().expect("tempdir");
        let req = eval_request(dir.path().join("fallow.config.mjs"), dir.path().to_owned());
        fs::write(
            &req.config_path,
            r#"export default ctx => ({
  hasPath: Boolean(ctx.env.get("PATH")),
  hasParent: ctx.env.get("CARGO_MANIFEST_DIR") !== undefined || process.env.CARGO_MANIFEST_DIR !== undefined,
});"#,
        )
        .expect("config");
        let result = evaluate_config_once(&req).expect("eval");
        assert_eq!(
            result.config,
            serde_json::json!({"hasPath": true, "hasParent": false})
        );
        let names: Vec<_> = result.inputs.env.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["PATH"]);
    }

    #[test]
    fn reads_double_dot_names_and_rejects_parent_paths() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir(root.join("..cfg")).expect("config directory");
        fs::write(root.join("..cfg/f"), "index.ts").expect("entry");
        let req = eval_request(root.join("fallow.config.mjs"), root.to_owned());
        fs::write(
            &req.config_path,
            r#"export default async ctx => ({ entry: [await ctx.fs.readText("..cfg/f")] });"#,
        )
        .expect("config");
        // On Windows, `fs::canonicalize` gives a root with a `\\?\` prefix.
        let verbatim = eval_request(
            fs::canonicalize(&req.config_path).expect("canonical config"),
            fs::canonicalize(root).expect("canonical root"),
        );
        for request in [&req, &verbatim] {
            let result = evaluate_config_once(request).expect("in-root file");
            assert_eq!(result.config["entry"], serde_json::json!(["index.ts"]));
        }
        for path in ["..", "../outside"] {
            fs::write(
                &req.config_path,
                format!(
                    "export default async ctx => {{ await ctx.fs.exists('{path}'); return {{}}; }}"
                ),
            )
            .expect("config");
            let error = evaluate_config_once(&req).expect_err("outside root");
            assert!(
                error.message.contains("outside the project root"),
                "{error}"
            );
        }
    }

    #[test]
    fn maps_thrown_error_and_invalid_export() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();

        let throw_path = root.join("throw.config.ts");
        fs::write(&throw_path, "throw new Error('boom from config');\n").expect("write");
        let req = eval_request(throw_path, root.clone());
        let err = evaluate_config_once(&req).expect_err("must fail");
        assert_eq!(err.kind, WorkerErrorKind::EvalFailed);
        assert!(err.message.contains("boom from config"), "{err}");

        let bad_export = root.join("bad.config.ts");
        fs::write(&bad_export, "export default { fn: () => 1 };\n").expect("write");
        let req2 = eval_request(bad_export, root);
        let err2 = evaluate_config_once(&req2).expect_err("must fail");
        assert_eq!(err2.kind, WorkerErrorKind::InvalidExport);
        assert!(err2.message.contains("config.fn"), "{err2}");
    }

    #[cfg(unix)]
    #[test]
    fn timeout_terminates_worker_and_non_detached_child_process() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let pid_file = root.join("child.pid");
        let config_path = root.join("hang.config.mjs");
        fs::write(
            &config_path,
            format!(
                r#"import {{ spawn }} from "node:child_process";
import fs from "node:fs";
if (typeof Deno !== "undefined") {{
  for (const name of ["run", "write"]) {{
    if (Deno.permissions.querySync({{ name }}).state === "granted") {{
      throw new Error("unexpected Deno permission: " + name);
    }}
  }}
  setInterval(() => {{}}, 10000);
}} else {{
  const child = spawn(process.execPath, ["-e", "setInterval(() => {{}}, 10000)"], {{ stdio: "ignore" }});
  fs.writeFileSync({:?}, String(child.pid));
}}
export default await new Promise(() => {{}});
"#,
                pid_file.to_string_lossy()
            ),
        )
        .expect("write");

        let mut req = eval_request(config_path, root);
        req.eval_timeout = Duration::from_secs(1);

        let err = evaluate_config_once(&req).expect_err("must time out");
        assert_eq!(err.kind, WorkerErrorKind::Timeout);

        if let Ok(pid_text) = fs::read_to_string(&pid_file)
            && let Ok(pid) = pid_text.trim().parse::<u32>()
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let alive = std::process::Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success());
                if !alive {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "non-detached child process {pid} survived worker timeout"
                );
                thread::sleep(Duration::from_millis(25));
            }
        }
    }

    #[test]
    fn run_custom_rules_rejects_missing_requested_rule() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let config_path = root.join("fallow.config.mjs");
        fs::write(&config_path, "export default { customRules: [] };\n").expect("write");

        let eval_req = eval_request(config_path, root);
        let run_req = RunRulesRequest::new(
            eval_req,
            vec![RuleTarget {
                namespace: "acme".to_owned(),
                id: "missing".to_owned(),
            }],
        );
        let err = run_custom_rules_once(&run_req, |_| Ok(serde_json::json!([])))
            .expect_err("must reject missing requested custom rule");
        assert_eq!(err.kind, WorkerErrorKind::RuleFailed);
        assert!(err.message.contains("acme/missing"), "{err}");
    }

    #[test]
    fn run_custom_rules_rejects_changed_manifest() {
        if !has_supported_runtime() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let config_path = root.join("fallow.config.mjs");
        fs::write(
            &config_path,
            r#"export default {
  customRules: [
    { namespace: "acme", id: "rule-a", severity: "warn", check() {} },
  ],
};
"#,
        )
        .expect("write");

        let eval_req = eval_request(config_path, root);
        let expected_manifest = WorkerManifest {
            rules: vec![crate::WorkerRuleMeta {
                namespace: "acme".to_owned(),
                id: "rule-a".to_owned(),
                severity: Some("error".to_owned()),
                files: Vec::new(),
                exclude: Vec::new(),
            }],
        };
        let run_req = RunRulesRequest::new(
            eval_req,
            vec![RuleTarget {
                namespace: "acme".to_owned(),
                id: "rule-a".to_owned(),
            }],
        )
        .with_expected_manifest(expected_manifest);
        let err = run_custom_rules_once(&run_req, |_| Ok(serde_json::json!([])))
            .expect_err("must reject changed manifest");
        assert_eq!(err.kind, WorkerErrorKind::RuleFailed);
        assert!(err.message.contains("manifest changed"), "{err}");
    }

    #[test]
    fn validate_rules_result_rejects_missing_stats_row() {
        let eval_req = eval_request(PathBuf::from("fallow.config.mjs"), PathBuf::from("."));
        let run_req = RunRulesRequest::new(
            eval_req,
            vec![
                RuleTarget {
                    namespace: "acme".to_owned(),
                    id: "rule-a".to_owned(),
                },
                RuleTarget {
                    namespace: "acme".to_owned(),
                    id: "rule-b".to_owned(),
                },
            ],
        );
        let partial_result = RunRulesResult {
            findings: Vec::new(),
            stats: vec![crate::WorkerRuleStat {
                namespace: "acme".to_owned(),
                id: "rule-a".to_owned(),
                ms: 1,
                queries: 0,
            }],
        };
        let err = validate_rules_result(&partial_result, &run_req)
            .expect_err("must reject missing stats row for requested rule");
        assert_eq!(err.kind, WorkerErrorKind::RuleFailed);
        assert!(err.message.contains("acme/rule-b"), "{err}");
        assert!(
            std::mem::size_of::<WorkerError>() < 128,
            "WorkerError must stay under clippy::result_large_err threshold across platforms"
        );
    }

    #[test]
    fn sanitize_log_text_strips_controls_and_bounds_utf8_bytes() {
        let mut budget = 10;
        let cleaned = sanitize_log_text(&mut budget, "\x1b[31mhi\t\x07\u{1F600}\u{1F600}");
        // "[31mhi\t" is 7 bytes; one 4-byte emoji would reach 11 > 10, so it stops at 7.
        assert_eq!(cleaned, "[31mhi\t");
        assert_eq!(budget, 3);

        // Next call uses remaining 3-byte budget.
        let rest = sanitize_log_text(&mut budget, "abcd");
        assert_eq!(rest, "abc");
        assert_eq!(budget, 0);
        assert_eq!(sanitize_log_text(&mut budget, "more"), "");

        assert_eq!(sanitize_level("warn\x1b[0m\n"), "warn0m");
        assert_eq!(sanitize_level("\x1b\n"), "log");
    }
}
