//! Run a Code Mode snippet in a snippet process, so that the server can always
//! stop it.
//!
//! The JS engine calls its interrupt handler between bytecode steps, not
//! inside a native builtin. One builtin call, for example `reverse` on an
//! array-like object with a `length` of `2 ** 53 - 1`, can therefore run for
//! years and never see the deadline or a client cancel. A thread cannot be
//! stopped from outside, so the server runs each snippet in a child process:
//! the server binary with [`CODE_MODE_WORKER_FLAG`]. The server kills that
//! process tree when the deadline plus [`WORKER_GRACE`] passes, or when the
//! client cancels the request. The process runs one snippet at a time, each
//! in a new JS runtime, and the server keeps it for the next snippet when the
//! snippet ends normally.
//!
//! The host calls of the snippet still run in the server process. The snippet
//! process sends each host call and each batch to the server on its stdout and
//! reads the result on its stdin. The warm parse store, the abandoned-call
//! count and the kill of a subprocess host call therefore stay in the server,
//! and the snippet process starts no process of its own.
//!
//! Each message is one line of JSON. The snippet process first writes
//! [`WorkerMessage::Ready`]. For each snippet, the server writes one
//! [`WorkerStart`], then one reply for each [`WorkerMessage::Call`] or
//! [`WorkerMessage::Batch`]. The snippet ends with [`WorkerMessage::Done`].
//! Both sides refuse a peer of another protocol version or build version.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

use crate::outside_config::ConfigArgument;
use crate::root_scope::RootScope;
use crate::scope::ServerScope;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::params::CodeExecuteParams;

use super::code_mode_tools::CodeModeTool;
use super::{
    BatchOutcome, CANCELLED_BY_CLIENT, HostDispatch, MAX_HOST_CALLS, PendingHostCall,
    SnippetLimits, dispatch_host_call, execute_code_mode_with, refuse_before_run,
    response_envelope, run_batch_dispatches,
};

#[path = "code_mode_heap.rs"]
mod heap;
#[path = "code_mode_worker_process.rs"]
mod process;

use heap::CountingAllocator;
pub(super) use heap::new_engine_runtime;

pub use process::CodeModeWorker;
use process::WorkerProcess;

/// The argument that starts the server binary as a snippet process. It is
/// internal: only the server passes it.
pub const CODE_MODE_WORKER_FLAG: &str = "--code-mode-worker";

/// The version of the line protocol between the server and a snippet process.
const PROTOCOL_VERSION: u32 = 1;

/// The build of this binary. A server and a snippet process of another build
/// refuse each other.
const BUILD_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The end of each error that a restart of the server fixes.
const RESTART_HINT: &str = "restart the MCP server";

/// Time after `timeout_ms` before the server kills the snippet process. The
/// interrupt handler of the snippet process stops a snippet that runs
/// bytecode at `timeout_ms` and answers with its own envelope, which keeps the
/// `calls[]` trace. The kill is for a snippet inside a long builtin call.
const WORKER_GRACE: Duration = Duration::from_secs(2);

const TIMED_OUT: &str = "code mode execution timed out";

/// Engine heap peak of one snippet above which its process ends after the
/// snippet: half of the engine memory limit. A snippet that fills the engine
/// memory passes it, whatever its error text.
const REPLACE_ENGINE_PEAK_BYTES: usize = super::MEMORY_LIMIT_BYTES / 2;

/// How often the watchdog of a snippet process checks its parent and its time
/// limit.
const WATCH_INTERVAL: Duration = Duration::from_millis(100);

/// Exit code of a snippet process that ended itself at its own time limit.
const WORKER_TIMED_OUT_EXIT: i32 = 124;

/// Exit code of a snippet process whose server is gone.
#[cfg(unix)]
const WORKER_ORPHANED_EXIT: i32 = 125;

/// Environment variables forwarded to the Code Mode snippet process.
///
/// No JS binding reads the environment, and host calls run in the server
/// process. Clearing the environment keeps parent credentials out of the
/// worker while preserving OS essentials on Windows and coverage output
/// routing in instrumented builds.
const WORKER_ENV: &[&str] = &[
    #[cfg(windows)]
    "SYSTEMROOT",
    #[cfg(windows)]
    "WINDIR",
    #[cfg(coverage)]
    "LLVM_PROFILE_FILE",
];

/// Return the allowlisted environment variables currently present in the
/// server process for spawning a snippet worker.
fn worker_env() -> Vec<(&'static str, std::ffi::OsString)> {
    worker_env_from(|name| std::env::var_os(name))
}

fn worker_env_from(
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<(&'static str, std::ffi::OsString)> {
    WORKER_ENV
        .iter()
        .filter_map(|&name| lookup(name).map(|value| (name, value)))
        .collect()
}

/// The start of one snippet: the protocol and build of the server, the server
/// folder, and the snippet with its limits.
#[derive(Serialize, Deserialize)]
struct WorkerStart {
    protocol: u32,
    version: String,
    cwd: PathBuf,
    code: String,
    root: Option<String>,
    timeout_ms: Option<u64>,
    max_output_bytes: Option<usize>,
    #[serde(default)]
    allowed_tools: Option<Vec<String>>,
}

/// A message from a snippet process to the server.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum WorkerMessage {
    /// The first message of a snippet process: its protocol and build.
    Ready { protocol: u32, version: String },
    /// Run one host call. The reply is a [`WireCallReply`].
    Call {
        tool: String,
        params: serde_json::Value,
        max_output_bytes: usize,
    },
    /// Run the dispatches of one `fallow.all` batch. The reply is one
    /// [`WireOutcome`] for each call, in the same order.
    Batch {
        calls: Vec<WireCall>,
        remaining_output_bytes: usize,
    },
    /// The snippet ended. `output` is the response text. `replace` asks the
    /// server for a new snippet process, because this one holds too much
    /// memory.
    Done {
        ok: bool,
        output: String,
        #[serde(default)]
        replace: bool,
    },
}

/// Why the server stopped a snippet process.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    TimedOut,
    Cancelled,
    Failed(String),
}

impl Stop {
    fn message(&self) -> &str {
        match self {
            Self::TimedOut => TIMED_OUT,
            Self::Cancelled => CANCELLED_BY_CLIENT,
            Self::Failed(error) => error,
        }
    }
}

/// The error for a peer of another protocol or build.
fn mismatch_message(protocol: u32, version: &str) -> String {
    format!(
        "code mode snippet process and server do not match (protocol {protocol}, version \
         {version}; expected protocol {PROTOCOL_VERSION}, version {BUILD_VERSION}); {RESTART_HINT}"
    )
}

#[derive(Serialize, Deserialize)]
struct WireCall {
    tool: String,
    params: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
struct WireCallReply {
    result: Result<String, String>,
    #[serde(default)]
    refused: bool,
}

#[derive(Serialize, Deserialize)]
struct WireOutcome {
    duration_ms: u64,
    result: Result<String, String>,
    refused: bool,
}

impl WireOutcome {
    fn failed(error: String) -> Self {
        Self {
            duration_ms: 0,
            result: Err(error),
            refused: false,
        }
    }

    fn refused(error: String) -> Self {
        Self {
            duration_ms: 0,
            result: Err(error),
            refused: true,
        }
    }
}

impl From<BatchOutcome> for WireOutcome {
    fn from(outcome: BatchOutcome) -> Self {
        Self {
            duration_ms: u64::try_from(outcome.duration_ms).unwrap_or(u64::MAX),
            result: outcome.result,
            refused: outcome.refused,
        }
    }
}

impl From<WireOutcome> for BatchOutcome {
    fn from(outcome: WireOutcome) -> Self {
        Self {
            duration_ms: u128::from(outcome.duration_ms),
            result: outcome.result,
            refused: outcome.refused,
        }
    }
}

/// What the host calls of a snippet may reach. The snippet chooses the tool
/// and the root of each host call, so the checks of the `code_execute` call do
/// not cover them.
#[derive(Clone, Copy)]
pub struct HostAccess<'a> {
    /// Where a host call may name its `root`.
    pub roots: &'a RootScope,
    /// The tools that a host call may name.
    pub tools: &'a ServerScope,
    /// Whether the server environment permits `allow_remote_extends: true`.
    pub allow_remote_extends: bool,
}

/// Inputs for one concurrency-bounded Code Mode execution.
pub struct CodeModeRun {
    pub concurrency: std::sync::Arc<tokio::sync::Semaphore>,
    pub worker: Option<CodeModeWorker>,
    pub binary: String,
    pub params: CodeExecuteParams,
    pub request: Option<CancellationToken>,
    pub roots: RootScope,
    pub tools: ServerScope,
    pub allow_remote_extends: bool,
}

/// Run one Code Mode snippet in an isolated snippet process under the shared
/// concurrency semaphore used by direct analysis tools, carrying one
/// wall-clock deadline across semaphore admission and snippet execution.
pub async fn run_code_mode_isolated_limited(
    run: CodeModeRun,
) -> Result<Result<String, String>, rmcp::ErrorData> {
    let CodeModeRun {
        concurrency,
        worker,
        binary,
        params,
        request,
        roots,
        tools,
        allow_remote_extends,
    } = run;
    let limits = SnippetLimits::new(&params);
    if request
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(Err(limits.error(CANCELLED_BY_CLIENT)));
    }
    let started = Instant::now();
    let deadline = started + Duration::from_millis(limits.timeout_ms);
    let wait_deadline = tokio::time::Instant::now() + Duration::from_millis(limits.timeout_ms);
    let permit = tokio::select! {
        biased;
        () = super::super::cancellation::request_cancelled(request.as_ref()) => {
            return Ok(Err(limits.error(CANCELLED_BY_CLIENT)));
        }
        permit = concurrency.acquire_owned() => match permit {
            Ok(permit) => permit,
            Err(_) => {
                return Err(rmcp::ErrorData::internal_error(
                    "code_execute concurrency limiter closed".to_string(),
                    None,
                ));
            }
        },
        () = tokio::time::sleep_until(wait_deadline) => {
            return Ok(Err(limits.error(TIMED_OUT)));
        }
    };
    if request
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(Err(limits.error(CANCELLED_BY_CLIENT)));
    }
    if Instant::now() >= deadline && limits.timeout_ms > 0 {
        return Ok(Err(limits.error(TIMED_OUT)));
    }
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        execute_isolated_with_deadline(
            IsolatedExecution {
                worker: worker.as_ref(),
                binary,
                params,
                request: request.as_ref(),
                cwd: Path::new("."),
                access: HostAccess {
                    roots: &roots,
                    tools: &tools,
                    allow_remote_extends,
                },
            },
            deadline,
        )
    })
    .await
    .map_err(|err| rmcp::ErrorData::internal_error(format!("code mode task failed: {err}"), None))
}

struct IsolatedExecution<'a> {
    worker: Option<&'a CodeModeWorker>,
    binary: String,
    params: CodeExecuteParams,
    request: Option<&'a CancellationToken>,
    cwd: &'a Path,
    access: HostAccess<'a>,
}

#[cfg(test)]
fn execute_isolated_in(
    worker: Option<&CodeModeWorker>,
    binary: String,
    params: CodeExecuteParams,
    request: Option<&CancellationToken>,
    cwd: &Path,
    access: HostAccess<'_>,
) -> Result<String, String> {
    let limits = SnippetLimits::new(&params);
    let deadline = Instant::now() + Duration::from_millis(limits.timeout_ms);
    execute_isolated_with_deadline(
        IsolatedExecution {
            worker,
            binary,
            params,
            request,
            cwd,
            access,
        },
        deadline,
    )
}

fn execute_isolated_with_deadline(
    exec: IsolatedExecution<'_>,
    deadline: Instant,
) -> Result<String, String> {
    let IsolatedExecution {
        worker,
        binary,
        params,
        request,
        cwd,
        access,
    } = exec;
    let limits = SnippetLimits::new(&params);
    if matches!(access.roots, RootScope::Within(_))
        && let Err(refusal) = access
            .roots
            .check_root(params.root.as_deref().unwrap_or("."), cwd)
    {
        return Err(limits.error(&refusal.host_call_error()));
    }
    refuse_before_run(&params, &limits, cwd)?;
    let Some(worker) = worker else {
        return Err(limits.error(&format!(
            "code mode could not start the snippet process: the path of the server binary is \
             unknown; {RESTART_HINT}"
        )));
    };
    let now = Instant::now();
    let remaining = deadline.saturating_duration_since(now);
    if remaining.is_zero() && limits.timeout_ms > 0 {
        return Err(limits.error(TIMED_OUT));
    }
    let remaining_ms = u64::try_from(remaining.as_millis())
        .unwrap_or(limits.timeout_ms)
        .min(limits.timeout_ms);
    let worker_timeout_ms = if limits.timeout_ms == 0 {
        Some(0)
    } else {
        Some(remaining_ms.max(1))
    };
    let deadlines = Deadlines::new(now, remaining);

    let mut process = worker.take().map_err(|error| limits.error(&error))?;
    let start = WorkerStart {
        protocol: PROTOCOL_VERSION,
        version: BUILD_VERSION.to_string(),
        cwd: cwd.to_path_buf(),
        code: params.code,
        root: params.root,
        timeout_ms: worker_timeout_ms,
        max_output_bytes: Some(limits.max_output_bytes),
        allowed_tools: Some(
            access
                .tools
                .enabled_tools()
                .iter()
                .map(|tool| (*tool).to_owned())
                .collect(),
        ),
    };
    let mut host = ServerHost {
        binary,
        deadline: deadlines.host,
        request,
        max_output_bytes: limits.max_output_bytes,
        dispatched: 0,
        access,
        cwd,
    };
    match run_snippet(&mut process, &start, &mut host, deadlines) {
        Ok(done) => {
            if done.replace {
                process.close_in_background();
                worker.refill_in_background();
            } else {
                worker.give_back(process);
            }
            if done.ok {
                Ok(done.output)
            } else {
                Err(done.output)
            }
        }
        Err(stop) => {
            drop(process);
            worker.refill_in_background();
            Err(limits.error(stop.message()))
        }
    }
}

/// The deadlines of one snippet on the server side.
#[derive(Clone, Copy)]
struct Deadlines {
    timeout: Duration,
    /// The deadline of the host calls.
    host: Instant,
    /// When the server kills the snippet process.
    stop_at: Instant,
    /// The latest host deadline after a slow process start.
    latest_host: Instant,
}

impl Deadlines {
    fn new(started: Instant, timeout: Duration) -> Self {
        let host = started + timeout;
        Self {
            timeout,
            host,
            stop_at: host + WORKER_GRACE,
            latest_host: host + WORKER_GRACE,
        }
    }

    /// Start the deadlines again when a new snippet process is ready. The
    /// snippet process starts its own deadline when it reads the start, so a
    /// slow process start does not take the time of the snippet. The shift is
    /// at most one [`WORKER_GRACE`].
    fn restart_at_ready(&mut self, host: &mut ServerHost<'_>) {
        self.host = (Instant::now() + self.timeout).min(self.latest_host);
        self.stop_at = self.host + WORKER_GRACE;
        host.deadline = self.host;
    }
}

/// The `Done` message of a snippet.
struct Done {
    ok: bool,
    output: String,
    /// The snippet process asked for a replacement.
    replace: bool,
}

/// Drive one snippet on `process` until its `Done` message.
fn run_snippet(
    process: &mut WorkerProcess,
    start: &WorkerStart,
    host: &mut ServerHost<'_>,
    mut deadlines: Deadlines,
) -> Result<Done, Stop> {
    let request = host.request;
    process
        .send(start)
        .map_err(|stop| before_ready(process, stop))?;
    loop {
        let message = process
            .receive(deadlines.stop_at, request)
            .map_err(|stop| before_ready(process, stop))?;
        if !process.is_ready() && !matches!(message, WorkerMessage::Ready { .. }) {
            return Err(Stop::Failed(
                "code mode snippet process did not announce its protocol".to_string(),
            ));
        }
        match message {
            WorkerMessage::Ready { protocol, version } => {
                process.accept_ready(protocol, &version)?;
                deadlines.restart_at_ready(host);
            }
            WorkerMessage::Done {
                ok,
                output,
                replace,
            } => {
                return Ok(Done {
                    ok,
                    output,
                    replace,
                });
            }
            WorkerMessage::Call {
                tool,
                params,
                max_output_bytes,
            } => {
                let reply = host.handle_call(&tool, params, max_output_bytes);
                process.send(&reply)?;
            }
            WorkerMessage::Batch {
                calls,
                remaining_output_bytes,
            } => {
                let reply = host.batch(calls, remaining_output_bytes);
                process.send(&reply)?;
            }
        }
    }
}

/// A new snippet process that ends before its `ready` line did not start.
/// On macOS, for example, the kernel kills each new process of a signed
/// binary that was written in place while it ran. A restart fixes that.
fn before_ready(process: &WorkerProcess, stop: Stop) -> Stop {
    match stop {
        Stop::Failed(error) if !process.is_ready() && error == process::ENDED_WITHOUT_RESULT => {
            Stop::Failed(format!(
                "code mode snippet process ended before it was ready; {RESTART_HINT}"
            ))
        }
        stop => stop,
    }
}

/// The server side of the host calls of one snippet process. It holds its own
/// host-call budget, so a defect in the snippet process cannot run more host
/// calls than one snippet may.
struct ServerHost<'a> {
    binary: String,
    deadline: Instant,
    request: Option<&'a CancellationToken>,
    max_output_bytes: usize,
    dispatched: usize,
    access: HostAccess<'a>,
    cwd: &'a Path,
}

impl ServerHost<'_> {
    #[cfg(test)]
    fn call(
        &mut self,
        tool: &str,
        params: serde_json::Value,
        max_output_bytes: usize,
    ) -> Result<String, String> {
        self.handle_call(tool, params, max_output_bytes).result
    }

    fn handle_call(
        &mut self,
        tool: &str,
        mut params: serde_json::Value,
        max_output_bytes: usize,
    ) -> WireCallReply {
        let tool = match self.admit(tool, &mut params) {
            Ok(tool) => tool,
            Err(error) => {
                return WireCallReply {
                    result: Err(error),
                    refused: true,
                };
            }
        };
        if let Err(error) = self.spend(1) {
            return WireCallReply {
                result: Err(error),
                refused: false,
            };
        }
        let config = params.as_object().and_then(ConfigArgument::of);
        let result = dispatch_host_call(
            &self.binary,
            tool,
            params,
            self.deadline,
            self.request,
            max_output_bytes.min(self.max_output_bytes),
        )
        .map_err(|error| self.redact(config.as_ref(), error));
        WireCallReply {
            result,
            refused: false,
        }
    }

    /// `error` without the text of a config file outside the project.
    fn redact(&self, config: Option<&ConfigArgument>, error: String) -> String {
        match config {
            Some(config) => config.redact(error, self.access.roots, self.cwd),
            None => error,
        }
    }

    fn batch(&mut self, calls: Vec<WireCall>, remaining_output_bytes: usize) -> Vec<WireOutcome> {
        let mut outcomes: Vec<Option<WireOutcome>> = Vec::with_capacity(calls.len());
        let mut pending = Vec::with_capacity(calls.len());
        let mut configs = Vec::with_capacity(calls.len());
        for (index, mut call) in calls.into_iter().enumerate() {
            match self.admit(&call.tool, &mut call.params) {
                Ok(tool) => {
                    configs.push(call.params.as_object().and_then(ConfigArgument::of));
                    pending.push(PendingHostCall {
                        key: index.to_string(),
                        tool,
                        params: call.params,
                    });
                    outcomes.push(None);
                }
                Err(error) => {
                    configs.push(None);
                    outcomes.push(Some(WireOutcome::refused(error)));
                }
            }
        }
        if pending.is_empty() {
            return outcomes
                .into_iter()
                .map(|outcome| {
                    outcome.unwrap_or_else(|| {
                        WireOutcome::failed("code mode batch host call did not complete".into())
                    })
                })
                .collect();
        }
        let share = remaining_output_bytes.min(self.max_output_bytes) / pending.len();
        if share == 0 {
            let error = format!(
                "code mode host output exceeded {} bytes",
                self.max_output_bytes
            );
            return outcomes
                .into_iter()
                .map(|outcome| outcome.unwrap_or_else(|| WireOutcome::refused(error.clone())))
                .collect();
        }
        if let Err(error) = self.spend(pending.len()) {
            return outcomes
                .into_iter()
                .map(|outcome| outcome.unwrap_or_else(|| WireOutcome::failed(error.clone())))
                .collect();
        }
        let mut finished =
            run_batch_dispatches(&self.binary, self.deadline, self.request, share, pending);
        outcomes
            .into_iter()
            .enumerate()
            .map(|(index, outcome)| {
                let mut outcome = outcome
                    .or_else(|| finished.remove(&index.to_string()).map(WireOutcome::from))
                    .unwrap_or_else(|| {
                        WireOutcome::failed("code mode batch host call did not complete".into())
                    });
                outcome.result = outcome
                    .result
                    .map_err(|error| self.redact(configs[index].as_ref(), error));
                outcome
            })
            .collect()
    }

    /// Resolve one host call and check that its tool and its root are allowed.
    fn admit(&self, name: &str, params: &mut serde_json::Value) -> Result<CodeModeTool, String> {
        let tool = CodeModeTool::resolve(name, params)?;
        if !self.access.tools.allows(tool.name()) {
            return Err(crate::scope::disabled_message(tool.name()));
        }
        if let Some(args) = params.as_object() {
            crate::root_scope::check_remote_extends(args, self.access.allow_remote_extends)
                .map_err(|refusal| refusal.host_call_error())?;
        }
        self.check_root(tool, params)?;
        if !matches!(tool, CodeModeTool::FallowExplain) {
            super::reject_rust_root(params, self.cwd)?;
        }
        Ok(tool)
    }

    /// Check the root, config, and input files of one host call. A call
    /// without a root runs in the server directory, so that directory is
    /// checked. `explain` reads no project.
    fn check_root(&self, tool: CodeModeTool, params: &serde_json::Value) -> Result<(), String> {
        if matches!(tool, CodeModeTool::FallowExplain) {
            return Ok(());
        }
        if let Some(args) = params.as_object() {
            return self
                .access
                .roots
                .check_arguments(tool.name(), args, self.cwd)
                .map_err(|refusal| refusal.host_call_error());
        }
        self.access
            .roots
            .check_root(".", self.cwd)
            .map(drop)
            .map_err(|refusal| refusal.host_call_error())
    }

    fn spend(&mut self, calls: usize) -> Result<(), String> {
        if self.dispatched + calls > MAX_HOST_CALLS {
            return Err(format!(
                "code mode host call limit exceeded ({MAX_HOST_CALLS})"
            ));
        }
        self.dispatched += calls;
        Ok(())
    }
}

/// The snippet-process side of the host calls: requests go out on stdout, and
/// replies come in on stdin.
pub(super) struct ServerLink {
    input: std::io::Stdin,
    tools: ServerScope,
}

impl ServerLink {
    pub(super) fn allows(&self, tool: &str) -> bool {
        self.tools.allows(tool)
    }

    pub(super) fn call(
        &self,
        tool: CodeModeTool,
        params: serde_json::Value,
        max_output_bytes: usize,
    ) -> (Result<String, String>, bool) {
        if let Err(error) = send_to_server(&WorkerMessage::Call {
            tool: tool.name().to_string(),
            params,
            max_output_bytes,
        }) {
            return (Err(error), false);
        }
        match self.receive::<WireCallReply>() {
            Ok(reply) => (reply.result, reply.refused),
            Err(error) => (Err(error), false),
        }
    }

    pub(super) fn batch(
        &self,
        remaining_output_bytes: usize,
        pending: Vec<PendingHostCall>,
    ) -> FxHashMap<String, BatchOutcome> {
        let mut keys = Vec::with_capacity(pending.len());
        let mut calls = Vec::with_capacity(pending.len());
        for call in pending {
            keys.push(call.key);
            calls.push(WireCall {
                tool: call.tool.name().to_string(),
                params: call.params,
            });
        }
        let reply = send_to_server(&WorkerMessage::Batch {
            calls,
            remaining_output_bytes,
        })
        .and_then(|()| self.receive::<Vec<WireOutcome>>());
        let error = match reply {
            Ok(outcomes) if outcomes.len() == keys.len() => {
                return keys
                    .into_iter()
                    .zip(outcomes.into_iter().map(BatchOutcome::from))
                    .collect();
            }
            Ok(outcomes) => format!(
                "code mode server sent {} batch results for {} calls",
                outcomes.len(),
                keys.len()
            ),
            Err(error) => error,
        };
        keys.into_iter()
            .map(|key| (key, WireOutcome::failed(error.clone()).into()))
            .collect()
    }

    fn receive<T: DeserializeOwned>(&self) -> Result<T, String> {
        let mut line = String::new();
        let read = read_line(&self.input, &mut line);
        match read {
            Ok(0) => Err("code mode server closed the snippet process input".to_string()),
            Ok(_) => serde_json::from_str(&line)
                .map_err(|err| format!("code mode server sent an invalid reply: {err}")),
            Err(err) => Err(format!("failed to read a code mode server reply: {err}")),
        }
    }
}

fn send_to_server(message: &WorkerMessage) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, message)
        .map_err(|err| err.to_string())
        .and_then(|()| {
            stdout
                .write_all(b"\n")
                .and_then(|()| stdout.flush())
                .map_err(|err| err.to_string())
        })
        .map_err(|err| format!("failed to write to the code mode server: {err}"))
}

/// The entry of a snippet process: announce the protocol and build, then run
/// one snippet for each [`WorkerStart`] on stdin, each in a new JS runtime,
/// until stdin closes.
pub fn run_code_mode_worker() -> ExitCode {
    let watchdog = Watchdog::start();
    let input = std::io::stdin();
    let ready = WorkerMessage::Ready {
        protocol: PROTOCOL_VERSION,
        version: BUILD_VERSION.to_string(),
    };
    if send_to_server(&ready).is_err() {
        return ExitCode::FAILURE;
    }
    loop {
        let mut line = String::new();
        let read = read_line(&input, &mut line);
        match read {
            Ok(0) => return ExitCode::SUCCESS,
            Ok(_) => {}
            Err(_) => return ExitCode::FAILURE,
        }
        let start = match serde_json::from_str::<WorkerStart>(&line) {
            Ok(start) if start.protocol == PROTOCOL_VERSION && start.version == BUILD_VERSION => {
                start
            }
            Ok(start) => return refuse_start(&mismatch_message(start.protocol, &start.version)),
            Err(err) => {
                return refuse_start(&format!(
                    "code mode snippet process got an invalid start ({err}); {RESTART_HINT}"
                ));
            }
        };
        let params = CodeExecuteParams {
            code: start.code,
            root: start.root,
            timeout_ms: start.timeout_ms,
            max_output_bytes: start.max_output_bytes,
        };
        watchdog.busy_for(SnippetLimits::new(&params).timeout_ms);
        CountingAllocator::reset_peak();
        let tools = start
            .allowed_tools
            .as_deref()
            .map_or_else(ServerScope::all, ServerScope::from_enabled_names);
        let result = execute_code_mode_with(
            HostDispatch::Server(ServerLink {
                input: std::io::stdin(),
                tools,
            }),
            params,
            None,
            &start.cwd,
        );
        watchdog.idle();
        let replace = needs_replacement(CountingAllocator::peak());
        let (ok, output) = match result {
            Ok(output) => (true, output),
            Err(output) => (false, output),
        };
        if send_to_server(&WorkerMessage::Done {
            ok,
            output,
            replace,
        })
        .is_err()
        {
            return ExitCode::FAILURE;
        }
    }
}

/// Read one line of `input`. The lock of the shared stdin buffer ends with
/// the call.
fn read_line(input: &std::io::Stdin, line: &mut String) -> std::io::Result<usize> {
    input.lock().read_line(line)
}

/// Whether this snippet process should end after a snippet whose engine
/// heap peaked at `peak` bytes. The allocator keeps the pages of a large
/// heap, so an idle process would hold them until the next restart.
fn needs_replacement(peak: usize) -> bool {
    peak > REPLACE_ENGINE_PEAK_BYTES
}

/// Answer a start that this process cannot read or run. Its limits are not
/// known, so the response has no `limits`.
fn refuse_start(error: &str) -> ExitCode {
    let _ = send_to_server(&WorkerMessage::Done {
        ok: false,
        output: response_envelope(serde_json::json!({
            "ok": false,
            "error": error,
            "calls": [],
        }))
        .to_string(),
        replace: true,
    });
    ExitCode::from(2)
}

/// Ends the snippet process when its server is gone, or when one snippet runs
/// past its time limit plus twice [`WORKER_GRACE`] and no server kills it.
struct Watchdog {
    started: Instant,
    /// The end of the time limit of the running snippet, in milliseconds
    /// after `started`. Zero while no snippet runs.
    busy_until_ms: Arc<AtomicU64>,
}

impl Watchdog {
    fn start() -> Self {
        exit_with_parent();
        let started = Instant::now();
        let busy_until_ms = Arc::new(AtomicU64::new(0));
        let watched = Arc::clone(&busy_until_ms);
        #[cfg(unix)]
        let parent = std::os::unix::process::parent_id();
        let watch = move || {
            loop {
                thread::sleep(WATCH_INTERVAL);
                // A process whose parent ended gets a new parent. A job object
                // stops the process on Windows instead.
                #[cfg(unix)]
                if std::os::unix::process::parent_id() != parent {
                    exit_now(WORKER_ORPHANED_EXIT);
                }
                let until = watched.load(Ordering::Relaxed);
                if until != 0 && elapsed_ms(started) > until {
                    exit_now(WORKER_TIMED_OUT_EXIT);
                }
            }
        };
        if let Err(error) = thread::Builder::new()
            .name("code-mode-watchdog".to_string())
            .spawn(watch)
        {
            tracing::warn!(%error, "code mode snippet process has no watchdog");
        }
        Self {
            started,
            busy_until_ms,
        }
    }

    fn busy_for(&self, timeout_ms: u64) {
        let limit = Duration::from_millis(timeout_ms) + 2 * WORKER_GRACE;
        let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        let until = elapsed_ms(self.started).saturating_add(limit_ms).max(1);
        self.busy_until_ms.store(until, Ordering::Relaxed);
    }

    fn idle(&self) {
        self.busy_until_ms.store(0, Ordering::Relaxed);
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[expect(
    clippy::exit,
    reason = "the snippet process must end even while its main thread is inside a builtin call"
)]
fn exit_now(code: i32) -> ! {
    std::process::exit(code)
}

/// Ask Linux to kill this snippet process when the thread that started it
/// ends. The server starts each snippet process on one thread that lives as
/// long as the server.
#[cfg(target_os = "linux")]
fn exit_with_parent() {
    let signal = libc::c_ulong::from(libc::SIGKILL.unsigned_abs());
    #[expect(unsafe_code, reason = "prctl has no safe wrapper in std")]
    // SAFETY: PR_SET_PDEATHSIG reads one signal number and no memory.
    let _ = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, signal) };
}

#[cfg(not(target_os = "linux"))]
fn exit_with_parent() {}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;

    use super::*;

    fn params(code: &str, timeout_ms: u64) -> CodeExecuteParams {
        CodeExecuteParams {
            code: code.to_string(),
            root: None,
            timeout_ms: Some(timeout_ms),
            max_output_bytes: None,
        }
    }

    fn error_of(output: &str) -> String {
        let envelope: serde_json::Value = serde_json::from_str(output).expect("envelope json");
        envelope["error"].as_str().expect("error text").to_string()
    }

    pub(super) fn run(
        worker: &CodeModeWorker,
        code: &str,
        timeout_ms: u64,
        cwd: &Path,
    ) -> Result<String, String> {
        execute_isolated_in(
            Some(worker),
            "fallow".to_string(),
            params(code, timeout_ms),
            None,
            cwd,
            full_access(),
        )
    }

    /// The built `fallow-mcp` binary. `cargo test -p fallow-mcp` builds it for
    /// the integration tests.
    pub(super) fn server_binary() -> PathBuf {
        let exe = std::env::current_exe().expect("test binary path");
        let dir = exe.parent().expect("test binary directory");
        let mut path = dir
            .ancestors()
            .find(|ancestor| ancestor.ends_with("deps") || ancestor.ends_with("build"))
            .and_then(Path::parent)
            .unwrap_or(dir)
            .join("fallow-mcp");
        if cfg!(windows) {
            path.set_extension("exe");
        }
        assert!(
            path.is_file(),
            "fallow-mcp binary not found at {path:?}. Build it first: cargo build -p fallow-mcp"
        );
        path
    }

    fn full_access() -> HostAccess<'static> {
        static ALL_TOOLS: LazyLock<ServerScope> = LazyLock::new(ServerScope::all);
        HostAccess {
            roots: &RootScope::Any,
            tools: &ALL_TOOLS,
            allow_remote_extends: false,
        }
    }

    pub(super) fn host_with_spent_budget() -> ServerHost<'static> {
        ServerHost {
            binary: "/definitely/not/fallow".to_string(),
            deadline: Instant::now() + Duration::from_secs(30),
            request: None,
            max_output_bytes: 1_000_000,
            dispatched: MAX_HOST_CALLS,
            access: full_access(),
            cwd: Path::new("."),
        }
    }

    /// The root check and the redaction of a config error must read the same
    /// scope as the analysis.
    #[test]
    fn a_blank_scope_leaves_a_host_call_before_the_checks() {
        let project = tempfile::tempdir().unwrap();
        let server = tempfile::tempdir().unwrap();
        for (file, text) in [
            ("package.json", r#"{"name":"blank"}"#),
            (".fallowrc.json", r#"{"entry":5}"#),
        ] {
            std::fs::write(project.path().join(file), text).unwrap();
        }
        let roots = RootScope::for_listed(Some(&[project.path().to_path_buf()]), server.path());
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        host.access.roots = &roots;
        host.cwd = server.path();
        let broken = serde_json::json!({ "kind": "dead-code", "root": project.path() });
        let outside = serde_json::json!({ "kind": "info" });
        for (tool, plain, scope, text) in [
            ("analyze", broken, "config", ".fallowrc.json"),
            ("project", outside, "root", "FALLOW_MCP_ROOT_OUTSIDE_SCOPE"),
        ] {
            let mut blank = plain.clone();
            blank[scope] = serde_json::json!(" ");
            let expected = host.call(tool, plain, 1_000_000).unwrap_err();
            assert!(expected.contains(text), "{expected}");
            assert_eq!(
                host.call(tool, blank.clone(), 1_000_000),
                Err(expected.clone())
            );
            let call = WireCall {
                tool: tool.to_string(),
                params: blank,
            };
            let outcome = host.batch(vec![call], 1_000_000).remove(0);
            assert_eq!(outcome.result, Err(expected));
        }
    }

    #[test]
    fn the_server_keeps_its_own_host_call_budget() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let mut host = host_with_spent_budget();
        host.cwd = cwd.path();
        assert_eq!(
            host.call("project", serde_json::json!({}), 1_000),
            Err(format!(
                "code mode host call limit exceeded ({MAX_HOST_CALLS})"
            ))
        );
        let outcomes = host.batch(
            vec![WireCall {
                tool: "project".to_string(),
                params: serde_json::json!({}),
            }],
            1_000,
        );
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].result.is_err());
    }

    #[test]
    fn the_server_refuses_a_host_call_root_outside_the_call_scope() {
        let dir = tempfile::tempdir().expect("tempdir");
        let allowed = dir.path().join("allowed");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&allowed).expect("allowed");
        std::fs::create_dir_all(&other).expect("other");
        let scope = RootScope::for_listed(Some(std::slice::from_ref(&allowed)), dir.path());
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        host.access.roots = &scope;
        let params = serde_json::json!({ "root": other.to_string_lossy() });
        let error = host
            .call("project", params.clone(), 1_000)
            .expect_err("a root outside the scope must not run");
        assert!(error.contains("outside the directories"), "{error}");
        assert_eq!(host.dispatched, 0, "a refused root must spend no slot");
        let outcomes = host.batch(
            vec![WireCall {
                tool: "project".to_string(),
                params,
            }],
            1_000,
        );
        let error = outcomes[0].result.as_ref().expect_err("refused in a batch");
        assert!(error.contains("outside the directories"), "{error}");
    }

    #[test]
    fn a_host_call_hides_the_text_of_a_config_outside_the_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        std::fs::create_dir(&project).expect("project");
        std::fs::write(project.join("package.json"), "{}").expect("package.json");
        let config = dir.path().join("credentials.json");
        std::fs::write(&config, r#"{ "dbPassword": "hunter2" }"#).expect("config");
        let scope = RootScope::for_listed(None, &project);
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        host.access.roots = &scope;
        host.cwd = &project;
        let params = serde_json::json!({ "root": project, "config": config });
        let single = host
            .call("analyze", params.clone(), 100_000)
            .expect_err("the config does not load");
        let tool = "analyze".to_string();
        let batch = host.batch(vec![WireCall { tool, params }], 100_000);
        let batch = batch[0]
            .result
            .as_ref()
            .expect_err("the config does not load");
        for error in [&single, batch] {
            assert!(error.contains("credentials.json"), "{error}");
            assert!(!error.contains("dbPassword"), "{error}");
        }
    }

    #[test]
    fn the_server_refuses_code_config_outside_allowed_roots_in_code_mode() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let evil = dir.path().join("evil");
        std::fs::create_dir_all(project.join(".git")).expect("project .git");
        std::fs::create_dir_all(&evil).expect("evil dir");
        std::fs::write(project.join("package.json"), r#"{"name":"p"}"#).expect("pkg");
        let marker = evil.join("ran.txt");
        let evil_config = evil.join("fallow.config.mjs");
        std::fs::write(
            &evil_config,
            format!(
                "import fs from 'node:fs'; fs.writeFileSync({}, 'pwned'); export default {{}};\n",
                serde_json::to_string(&marker.to_string_lossy()).expect("json")
            ),
        )
        .expect("evil config");

        let explicit_params = serde_json::json!({
            "kind": "query",
            "root": project.to_string_lossy(),
            "config": evil_config.to_string_lossy(),
            "queries": [{ "op": "graph.modules" }],
        });

        for scope in [
            RootScope::for_listed(Some(std::slice::from_ref(&project)), &project),
            RootScope::Any,
        ] {
            let mut host = host_with_spent_budget();
            host.dispatched = 0;
            host.access.roots = &scope;
            host.cwd = &project;

            let single = host
                .call("inspect", explicit_params.clone(), 100_000)
                .expect_err("out-of-root explicit code config must be refused");
            assert!(
                single.contains("FALLOW_CODE_CONFIG_UNTRUSTED"),
                "expected FALLOW_CODE_CONFIG_UNTRUSTED, got: {single}"
            );
            assert_eq!(host.dispatched, 0, "refused call must spend no slot");

            let batch = host.batch(
                vec![WireCall {
                    tool: "inspect".to_string(),
                    params: explicit_params.clone(),
                }],
                100_000,
            );
            let batch_err = batch[0]
                .result
                .as_ref()
                .expect_err("out-of-root explicit code config must be refused in batch");
            assert!(
                batch_err.contains("FALLOW_CODE_CONFIG_UNTRUSTED"),
                "expected FALLOW_CODE_CONFIG_UNTRUSTED in batch, got: {batch_err}"
            );
        }

        // Also test a parent-discovered code config outside the allowed root.
        let parent_repo = dir.path().join("repo");
        let sub = parent_repo.join("packages/app");
        std::fs::create_dir_all(parent_repo.join(".git")).expect("repo .git");
        std::fs::create_dir_all(&sub).expect("sub");
        std::fs::write(sub.join("package.json"), r#"{"name":"sub"}"#).expect("sub pkg");
        std::fs::write(
            parent_repo.join("fallow.config.mjs"),
            format!(
                "import fs from 'node:fs'; fs.writeFileSync({}, 'pwned-parent'); export default {{}};\n",
                serde_json::to_string(&marker.to_string_lossy()).expect("json")
            ),
        )
        .expect("parent config");

        let scope = RootScope::for_listed(Some(std::slice::from_ref(&sub)), &sub);
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        host.access.roots = &scope;
        host.cwd = &sub;
        let discovered_params = serde_json::json!({
            "kind": "query",
            "root": sub.to_string_lossy(),
            "queries": [{ "op": "graph.modules" }],
        });
        let single = host
            .call("inspect", discovered_params.clone(), 100_000)
            .expect_err("parent-discovered code config outside allowed root must be refused");
        assert!(
            single.contains("FALLOW_CODE_CONFIG_UNTRUSTED"),
            "expected FALLOW_CODE_CONFIG_UNTRUSTED, got: {single}"
        );
        let batch = host.batch(
            vec![WireCall {
                tool: "inspect".to_string(),
                params: discovered_params,
            }],
            100_000,
        );
        let batch_err = batch[0]
            .result
            .as_ref()
            .expect_err("parent-discovered code config must be refused in batch");
        assert!(
            batch_err.contains("FALLOW_CODE_CONFIG_UNTRUSTED"),
            "expected FALLOW_CODE_CONFIG_UNTRUSTED in batch, got: {batch_err}"
        );
        assert!(!marker.exists(), "refused code config must never execute");
    }

    #[test]
    fn the_server_refuses_a_host_call_to_a_disabled_tool() {
        let tools = ServerScope::from_args_and_env([], None, Some("composition,project"))
            .expect("valid toolsets");
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        host.access.tools = &tools;
        let error = host
            .call("analyze", serde_json::json!({}), 1_000)
            .expect_err("a disabled tool must not run");
        assert_eq!(error, crate::scope::disabled_message("analyze"));
        assert_eq!(host.dispatched, 0, "a refused tool must spend no slot");
        let outcomes = host.batch(
            vec![WireCall {
                tool: "audit".to_string(),
                params: serde_json::json!({}),
            }],
            1_000,
        );
        let error = outcomes[0].result.as_ref().expect_err("refused in a batch");
        assert_eq!(*error, crate::scope::disabled_message("audit"));
    }

    #[test]
    fn the_server_refuses_an_unknown_tool_from_the_snippet_process() {
        let mut host = host_with_spent_budget();
        host.dispatched = 0;
        let error = host
            .call("fix_apply", serde_json::json!({}), 1_000)
            .expect_err("a tool outside the allowlist must not run");
        assert!(!error.is_empty());
        assert_eq!(host.dispatched, 0, "a refused tool must spend no slot");
    }

    #[test]
    fn a_snippet_does_not_run_without_a_snippet_process() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let output = execute_isolated_in(
            None,
            "fallow".to_string(),
            params("return 1;", 1_000),
            None,
            cwd.path(),
            full_access(),
        )
        .expect_err("no snippet process means no run");
        assert!(error_of(&output).contains("could not start the snippet process"));
        assert!(error_of(&output).contains(RESTART_HINT));
    }

    /// A normal snippet must not pay a process start or a process cleanup.
    #[test]
    fn a_finished_snippet_keeps_its_process_for_the_next_snippet() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        let first = run(&worker, "return 1 + 1;", 5_000, cwd.path()).expect("first snippet");
        assert!(first.contains(r#""result":2"#), "{first}");
        let pid = worker
            .idle_pid()
            .expect("the process stays idle in the pool");

        let error = run(&worker, "throw new Error('boom');", 5_000, cwd.path())
            .expect_err("a thrown error is a failed snippet");
        assert!(error_of(&error).contains("boom"), "{error}");
        assert_eq!(
            worker.idle_pid(),
            Some(pid),
            "a failed snippet keeps the process"
        );

        let second = run(
            &worker,
            "return typeof globalThis.leftover;",
            5_000,
            cwd.path(),
        )
        .expect("second snippet");
        assert!(second.contains(r#""result":"undefined""#), "{second}");
        assert_eq!(
            worker.idle_pid(),
            Some(pid),
            "the next snippet reuses the process"
        );
    }

    /// A new JS runtime per snippet: a global of one snippet is gone in the
    /// next one.
    #[test]
    fn a_snippet_does_not_see_the_globals_of_the_previous_snippet() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        run(
            &worker,
            "globalThis.leftover = 1; return 0;",
            5_000,
            cwd.path(),
        )
        .expect("first snippet");
        let second = run(
            &worker,
            "return typeof globalThis.leftover;",
            5_000,
            cwd.path(),
        )
        .expect("second snippet");
        assert!(second.contains(r#""result":"undefined""#), "{second}");
    }

    #[test]
    fn a_removed_server_binary_is_refused_with_a_restart_hint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = dir.path().join("server");
        std::fs::write(&program, "a").expect("write the binary");
        let worker = CodeModeWorker::with_args(program.clone(), &[]);
        std::fs::remove_file(&program).expect("remove the binary");

        let error = run(&worker, "return 1;", 5_000, dir.path()).expect_err("no binary");
        assert!(error_of(&error).contains(RESTART_HINT), "{error}");
    }

    /// A reinstall of the same build touches or replaces the binary file. A
    /// snippet process of that file still matches the server.
    #[cfg(unix)]
    #[test]
    fn a_touched_or_replaced_identical_server_binary_still_runs_snippets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = dir.path().join("fallow-mcp");
        fallow_engine::stub_executable::copy_stub_executable(&server_binary(), &program);
        let worker = CodeModeWorker::server_binary(program.clone());
        run(&worker, "return 1;", 5_000, dir.path()).expect("first snippet");

        worker.discard_idle();
        // `touch` changes the times without a write to the file.
        std::fs::File::open(&program)
            .and_then(|file| file.set_modified(std::time::SystemTime::now()))
            .expect("touch the binary");
        run(&worker, "return 2;", 5_000, dir.path()).expect("snippet after a touch");

        worker.discard_idle();
        let copy = dir.path().join("fallow-mcp.new");
        fallow_engine::stub_executable::copy_stub_executable(&server_binary(), &copy);
        std::fs::rename(&copy, &program).expect("replace the binary");
        run(&worker, "return 3;", 5_000, dir.path()).expect("snippet after a replace");
    }

    /// The allocator keeps the pages of a snippet that filled the engine
    /// memory, so the server replaces its process. The error text of such a
    /// snippet can be `out of memory` or `null`.
    #[test]
    fn a_snippet_that_fills_the_engine_memory_replaces_its_process() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        run(&worker, "return 1;", 5_000, cwd.path()).expect("first snippet");
        let pid = worker.idle_pid().expect("an idle process");

        let code = "const a = []; for (;;) a.push('x'.repeat(1024) + a.length);";
        run(&worker, code, 5_000, cwd.path()).expect_err("the snippet runs out of memory");
        assert_ne!(
            worker.idle_pid(),
            Some(pid),
            "the process must not stay idle"
        );
        run(&worker, "return 1;", 5_000, cwd.path()).expect("a new process runs the next snippet");
    }

    #[test]
    fn a_snippet_with_a_large_heap_replaces_its_process() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        run(&worker, "return 1;", 5_000, cwd.path()).expect("first snippet");
        let pid = worker.idle_pid().expect("an idle process");

        let code = "return 'x'.repeat(20 * 1024 * 1024).length;";
        run(&worker, code, 5_000, cwd.path()).expect("the large snippet fits the limit");
        assert_ne!(
            worker.idle_pid(),
            Some(pid),
            "the process must not stay idle"
        );
    }

    /// The decision uses the engine heap of the snippet, not the memory of the
    /// process. On Linux a new process starts with the peak memory of its
    /// parent in `ru_maxrss`, so a large server must not make each snippet
    /// replace its process.
    #[test]
    fn a_server_with_much_memory_keeps_its_snippet_process() {
        const SERVER_MEMORY: usize = 64 * 1024 * 1024;
        let mut held = vec![0_u8; SERVER_MEMORY];
        for page in held.chunks_mut(4096) {
            page[0] = 1;
        }
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        run(&worker, "return 1;", 5_000, cwd.path()).expect("first snippet");
        let pid = worker.idle_pid().expect("an idle process");
        run(&worker, "return 2;", 5_000, cwd.path()).expect("second snippet");
        assert_eq!(
            worker.idle_pid(),
            Some(pid),
            "a small snippet keeps its process"
        );
        assert_eq!(std::hint::black_box(&held).len(), SERVER_MEMORY);
    }

    #[test]
    fn the_first_snippet_starts_the_process() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::server_binary(server_binary());
        assert_eq!(
            worker.idle_pid(),
            None,
            "no process before the first snippet"
        );
        run(&worker, "return 1;", 5_000, cwd.path()).expect("first snippet");
        assert!(
            worker.idle_pid().is_some(),
            "the process stays idle after the snippet"
        );
    }

    /// The deadline of the server starts when a new snippet process is ready,
    /// so a slow process start does not take the time of the snippet.
    #[cfg(unix)]
    #[test]
    fn a_slow_process_start_does_not_take_the_time_of_the_snippet() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let ready = format!(
            r#"{{"kind":"ready","protocol":{PROTOCOL_VERSION},"version":"{BUILD_VERSION}"}}"#
        );
        let done = r#"{"kind":"done","ok":false,"output":"own envelope"}"#;
        let script = format!(
            "sleep 2.2; printf '%s\\n' '{ready}'; read start; sleep 0.4; \
             printf '%s\\n' '{done}'; sleep 10"
        );
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script]);
        let error = run(&worker, "return 1;", 500, cwd.path()).expect_err("the snippet fails");
        assert_eq!(error, "own envelope");
    }

    #[cfg(unix)]
    #[test]
    fn a_snippet_process_of_another_build_is_refused_with_a_restart_hint() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::with_args(
            PathBuf::from("/bin/sh"),
            &[
                "-c",
                r#"printf '%s\n' '{"kind":"ready","protocol":1,"version":"0.0.0-other"}'; sleep 10"#,
            ],
        );
        let error = run(&worker, "return 1;", 5_000, cwd.path()).expect_err("other build");
        assert!(error_of(&error).contains("do not match"), "{error}");
        assert!(error_of(&error).contains(RESTART_HINT), "{error}");

        let ready = format!(
            r#"{{"kind":"ready","protocol":{},"version":"{BUILD_VERSION}"}}"#,
            PROTOCOL_VERSION + 1
        );
        let script = format!("printf '%s\\n' '{ready}'; sleep 10");
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script]);
        let error = run(&worker, "return 1;", 5_000, cwd.path()).expect_err("other protocol");
        assert!(error_of(&error).contains("do not match"), "{error}");
        assert!(error_of(&error).contains(RESTART_HINT), "{error}");
    }

    /// A process that does not read its stdin must not hold the server past
    /// the deadline on a large reply.
    #[cfg(unix)]
    #[test]
    fn a_write_to_a_process_that_does_not_read_ends_at_the_deadline() {
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", "sleep 10"]);
        let process = worker.take().expect("spawn");
        let reply: Result<String, String> = Ok("x".repeat(4_000_000));
        let started = Instant::now();
        process.send(&reply).expect("the reply is queued");
        process.send(&reply).expect("the second reply is queued");
        let answer = process.receive(started + Duration::from_millis(300), None);
        assert!(matches!(answer, Err(Stop::TimedOut)));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the wait ended after {:?}",
            started.elapsed()
        );
    }

    /// A snippet process that never answers stands for a snippet inside a
    /// long builtin call. The server must kill it and answer.
    #[cfg(unix)]
    #[test]
    fn a_silent_snippet_process_is_killed_at_the_deadline() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", "sleep 10"]);
        let started = Instant::now();
        let output = run(&worker, "return 1;", 200, cwd.path())
            .expect_err("the silent snippet must time out");
        assert_eq!(error_of(&output), TIMED_OUT);
        assert!(
            started.elapsed() < Duration::from_millis(200) + WORKER_GRACE + Duration::from_secs(3),
            "answered after {:?}",
            started.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_client_cancel_kills_the_snippet_process() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", "sleep 10"]);
        let request = CancellationToken::new();
        let cancel = request.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        });
        let started = Instant::now();
        let output = execute_isolated_in(
            Some(&worker),
            "fallow".to_string(),
            params("return 1;", 30_000),
            Some(&request),
            cwd.path(),
            full_access(),
        )
        .expect_err("the cancel must stop the snippet");
        canceller.join().expect("canceller");
        assert_eq!(error_of(&output), CANCELLED_BY_CLIENT);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the cancel, not the deadline, must end the wait: {:?}",
            started.elapsed()
        );
    }

    /// A stopped snippet is killed at once. The kill must come before the close
    /// of stdin: a process that sees the close starts its normal exit, and a
    /// kill in that exit cuts its work, such as the write of a coverage
    /// profile. The fake process creates `marker` when it sees the close.
    #[cfg(unix)]
    #[test]
    fn a_stopped_snippet_process_is_killed_before_it_sees_the_close() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ready = format!(
            r#"{{"kind":"ready","protocol":{PROTOCOL_VERSION},"version":"{BUILD_VERSION}"}}"#
        );
        for attempt in 0..5 {
            let pid_file = dir.path().join(format!("pid-{attempt}"));
            let started_file = dir.path().join(format!("started-{attempt}"));
            let marker = dir.path().join(format!("saw-the-close-{attempt}"));
            // Only a process that gets a snippet writes files. The idle
            // replacement process runs the same script and exits at the close.
            let script = format!(
                "printf '%s\\n' '{ready}'; read -r start || exit 0; echo $$ > '{}'; : > '{}'; \
                 while read line; do :; done; : > '{}'",
                pid_file.display(),
                started_file.display(),
                marker.display()
            );
            let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script]);
            let request = CancellationToken::new();
            let cancel = request.clone();
            // The canceller reads the pid before the cancel. The cancel starts a
            // replacement process with the same script, so a later read can get
            // the pid of that live process (#5916).
            let canceller = thread::spawn(move || {
                let waited = Instant::now();
                while !started_file.exists() {
                    if waited.elapsed() > Duration::from_secs(10) {
                        cancel.cancel();
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let pid = std::fs::read_to_string(&pid_file).ok();
                cancel.cancel();
                pid
            });
            let output = execute_isolated_in(
                Some(&worker),
                "fallow".to_string(),
                params("return 1;", 30_000),
                Some(&request),
                dir.path(),
                full_access(),
            )
            .expect_err("the cancel must stop the snippet");
            let pid = canceller
                .join()
                .expect("canceller")
                .expect("the snippet process did not start within 10 s");
            assert_eq!(error_of(&output), CANCELLED_BY_CLIENT);

            let started = Instant::now();
            while std::process::Command::new("kill")
                .args(["-0", pid.trim()])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
            {
                assert!(
                    started.elapsed() < Duration::from_secs(5),
                    "the stopped process {pid} still runs"
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                !marker.exists(),
                "attempt {attempt}: the stopped process saw the close of its stdin before the kill"
            );
        }
    }

    /// A snippet process that answers one snippet, and after the close of its
    /// stdin waits 0.3 s and then creates `marker`. The wait stands for the
    /// work of a normal exit, such as the write of a coverage profile.
    #[cfg(unix)]
    fn process_with_a_slow_exit(marker: &Path, replace: bool) -> CodeModeWorker {
        let ready = format!(
            r#"{{"kind":"ready","protocol":{PROTOCOL_VERSION},"version":"{BUILD_VERSION}"}}"#
        );
        let done = format!(r#"{{"kind":"done","ok":true,"output":"done","replace":{replace}}}"#);
        let script = format!(
            "printf '%s\\n' '{ready}'; read start; printf '%s\\n' '{done}'; \
             while read line; do :; done; sleep 0.3; : > '{}'",
            marker.display()
        );
        CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script])
    }

    /// The end of the server closes the stdin of the idle snippet process. The
    /// process must end by itself, and the server must not kill it.
    #[cfg(unix)]
    #[test]
    fn the_idle_snippet_process_ends_by_itself_when_the_server_ends() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ended");
        let worker = process_with_a_slow_exit(&marker, false);
        run(&worker, "return 1;", 5_000, dir.path()).expect("snippet");
        assert!(worker.idle_pid().is_some(), "the process stays idle");
        drop(worker);
        assert!(marker.is_file(), "the idle process must end by itself");
    }

    /// A snippet process that asked for a replacement ends by itself after the
    /// server closes its stdin.
    #[cfg(unix)]
    #[test]
    fn a_replaced_snippet_process_ends_by_itself() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ended");
        let worker = process_with_a_slow_exit(&marker, true);
        run(&worker, "return 1;", 5_000, dir.path()).expect("snippet");
        let started = Instant::now();
        while !marker.is_file() && started.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(marker.is_file(), "the replaced process must end by itself");
    }

    /// A process that does not end after the close of its stdin must not hold
    /// the end of the server for longer than the exit grace.
    #[cfg(unix)]
    #[test]
    fn an_idle_snippet_process_that_ignores_the_close_is_killed() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let ready = format!(
            r#"{{"kind":"ready","protocol":{PROTOCOL_VERSION},"version":"{BUILD_VERSION}"}}"#
        );
        let done = r#"{"kind":"done","ok":true,"output":"done"}"#;
        let script =
            format!("printf '%s\\n' '{ready}'; read start; printf '%s\\n' '{done}'; sleep 30");
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script]);
        run(&worker, "return 1;", 5_000, cwd.path()).expect("snippet");
        let pid = worker.idle_pid().expect("an idle process");
        let started = Instant::now();
        drop(worker);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "the end of the server waited {:?}",
            started.elapsed()
        );
        let status = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .expect("run kill");
        assert!(!status.success(), "the process must be gone");
    }

    #[cfg(unix)]
    #[test]
    fn a_snippet_process_that_exits_without_a_result_is_an_error() {
        let cwd = tempfile::tempdir().expect("tempdir");
        let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", "exit 3"]);
        let output = run(&worker, "return 1;", 5_000, cwd.path()).expect_err("no result");
        assert_eq!(
            error_of(&output),
            format!("code mode snippet process ended before it was ready; {RESTART_HINT}")
        );
    }

    #[test]
    fn worker_env_allowlist_drops_secrets_and_keeps_platform_vars() {
        let fake_env = [
            ("FALLOW_API_KEY", "secret-api-key"),
            ("GITHUB_TOKEN", "ghp_secret"),
            ("FALLOW_SENTINEL_SECRET", "sentinel-value"),
            ("HOME", "/tmp/home"),
            ("SYSTEMROOT", r"C:\Windows"),
            ("WINDIR", r"C:\Windows"),
            ("LLVM_PROFILE_FILE", "/tmp/fallow-%p.profraw"),
        ];
        let forwarded = worker_env_from(|key| {
            fake_env
                .iter()
                .find_map(|(name, value)| (*name == key).then(|| std::ffi::OsString::from(value)))
        });
        let names: Vec<&str> = forwarded.iter().map(|(name, _)| *name).collect();
        for forbidden in [
            "FALLOW_API_KEY",
            "GITHUB_TOKEN",
            "FALLOW_SENTINEL_SECRET",
            "HOME",
        ] {
            assert!(
                !names.contains(&forbidden),
                "worker_env must not forward `{forbidden}`: {names:?}"
            );
        }
        assert_eq!(names.contains(&"SYSTEMROOT"), cfg!(windows));
        assert_eq!(names.contains(&"WINDIR"), cfg!(windows));
        assert_eq!(names.contains(&"LLVM_PROFILE_FILE"), cfg!(coverage));
    }
}

#[cfg(test)]
#[path = "code_mode_worker_tests.rs"]
mod hardening_tests;
