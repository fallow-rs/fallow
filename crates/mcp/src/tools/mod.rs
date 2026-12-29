mod analyze;
mod api_runtime;
mod architecture;
mod audit;
#[cfg(test)]
mod base_root_fixture;
mod call_counts;
mod call_telemetry;
mod cancellation;
mod check_runtime_coverage;
mod cloud_reads;
mod cloud_runtime_context;
mod code_mode;
#[cfg(test)]
mod coverage_fixture;
mod decision_surface;
mod duplication;
mod embedded;
mod explain;
mod fallback_policy;
mod feedback;
mod fix;
mod fix_confirm;
mod flags;

mod guard;
mod health;
mod impact;
mod inspect_target;
mod list_boundaries;
mod mutation;
mod narrow;
#[cfg(test)]
mod param_mapping_tests;
mod project_info;
mod query;
mod run_inputs;
mod rust;
mod security;
mod semantic;
#[cfg(test)]
mod shared_settings;
mod similar_code;
mod suppressions;
mod telemetry_consent;
mod trace;

pub use analyze::{analyze_runs_type_aware, run_analyze};
pub use architecture::run_architecture;
pub use audit::run_audit;
pub use audit::run_brief;
pub use call_telemetry::track_call;
pub use cancellation::ANALYSIS_CONCURRENCY;
pub use cancellation::request_cancellation;
pub use cancellation::with_call_concurrency;
pub use cancellation::with_request_cancellation;
pub use check_runtime_coverage::run_check_runtime_coverage;
#[cfg(test)]
pub use cloud_reads::{
    build_get_cloud_deployment_changes_args, build_get_cloud_review_packet_args,
};
pub use cloud_reads::{run_get_cloud_deployment_changes, run_get_cloud_review_packet};
#[cfg(test)]
pub use cloud_runtime_context::build_get_cloud_runtime_context_args;
pub use cloud_runtime_context::run_get_cloud_runtime_context;
#[cfg(test)]
pub use code_mode::code_mode_subprocess_aliases;
#[cfg(test)]
pub use code_mode::execute_code_mode;
pub use code_mode::run_combined_tool;
pub use code_mode::{
    CODE_MODE_WORKER_FLAG, CodeModeRun, CodeModeWorker, run_code_mode_isolated_limited,
    run_code_mode_worker,
};
pub use decision_surface::run_decision_surface;
pub use duplication::run_find_duplication;
pub use explain::run_explain;
pub use fallback_policy::{bundled_provider_invocation, run_bundled_provider};
pub use feedback::{
    FeedbackConfirmContext, PendingFeedbackConfirmations, run_submit_feedback_confirmed,
};
#[cfg(test)]
pub use fix::run_fix_apply;

pub use fix::{run_fix_apply_confirmed, run_fix_preview};
#[cfg(test)]
pub use fix_confirm::CONFIRM_INPUT_KEY;
pub use fix_confirm::CONFIRM_TIMEOUT;
pub use fix_confirm::confirm_route;
pub use flags::run_feature_flags;
pub use guard::run_guard;
pub use health::run_health;
pub use impact::run_impact_closure;
pub use inspect_target::inspect_target;
pub use list_boundaries::run_list_boundaries;
pub use mutation::{run_mutation_inspect, run_mutation_plan, run_mutation_tasks};
pub use project_info::run_project_info;
pub use query::run_graph_query;
#[cfg(all(test, unix))]
pub use rust::contract as cargo_contract;
pub use rust::{
    analyze_call, architecture_call, duplication_call, health_call, mutation_inspect_call,
    mutation_plan_call, resolve_cargo_fallow, run_rust_call, rust_manifest, unsupported_tool_body,
    with_mixed_root_warning,
};
pub use security::run_security_candidates;
pub use semantic::{run_symbol_impact, run_symbol_trace};
pub use similar_code::{run_find_similar_code, run_inspect_similar_code};
pub use suppressions::run_list_suppressions;
#[cfg(feature = "testing")]
pub use telemetry_consent::install_test_idle_timing as install_test_telemetry_consent_idle_timing;
pub use telemetry_consent::offer_after_call as offer_telemetry_consent;
pub use trace::{
    run_trace_chain_tool, run_trace_clone_tool, run_trace_dependency_tool, run_trace_error_tool,
    run_trace_export_tool, run_trace_file_tool, run_trace_import_path_tool,
};

use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use fallow_process::{
    ChildCleanup, ProcessTree, cleanup_tokio_child, configure_tokio_command,
    spawn_tokio_retrying_busy_executable,
};

/// Default subprocess timeout in seconds.
const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// Default response cap of one tool call. It is the default result cap of
/// Code Mode too, so both surfaces refuse at the same size. The cap does not
/// make a response fit a context window: 1,000,000 bytes of JSON is more than
/// 200,000 tokens. A host applies its own limit below the cap, and saves or
/// cuts a large result. Over the cap, the caller gets a valid refusal that
/// names the parameters that narrow the call.
const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_000_000;
/// The highest server cap that [`MAX_OUTPUT_BYTES_ENV`] can set. The server
/// keeps the retained bytes in memory, so the cap also bounds memory.
const MAX_OUTPUT_BYTES_CEILING: usize = 16 * 1024 * 1024;
/// Environment variable that sets the server cap for every tool call.
const MAX_OUTPUT_BYTES_ENV: &str = "FALLOW_MCP_MAX_OUTPUT_BYTES";
const PIPE_READ_CHUNK_BYTES: usize = 8 * 1024;

/// Push a `--flag VALUE` pair onto `args` only when `value` is `Some(s)` and
/// `s` is non-empty.
fn push_str_flag(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(s) = value
        && !s.is_empty()
    {
        args.extend([flag.to_string(), s.to_string()]);
    }
}

/// Forward the per-request remote config trust opt-in to CLI-backed tools.
fn push_remote_extends(args: &mut Vec<String>, allow: Option<bool>) {
    if allow == Some(true) {
        args.push("--allow-remote-extends".to_string());
    }
}

/// Push root directory and config file flags (shared by all tools).
fn push_global(
    args: &mut Vec<String>,
    root: Option<&str>,
    config: Option<&str>,
    no_cache: Option<bool>,
    threads: Option<usize>,
) {
    push_str_flag(args, "--root", root);
    push_str_flag(args, "--config", config);
    if no_cache == Some(true) {
        args.push("--no-cache".to_string());
    }
    if let Some(threads) = threads {
        args.extend(["--threads".to_string(), threads.to_string()]);
    }
}

/// Push the production choice of a call. `false` is an explicit opt-out, as
/// `production_override: Some(false)` is on the typed route, so it overrides
/// a config that turns production mode on. `None` leaves the environment and config in effect.
fn push_production(args: &mut Vec<String>, production: Option<bool>) {
    match production {
        Some(true) => args.push("--production".to_string()),
        Some(false) => args.push("--no-production".to_string()),
        None => {}
    }
}

/// Detection modes for `analyze` with `kind = duplication`.
pub const VALID_DUPLICATION_MODES: &[&str] = &["exact", "structural", "loose"];

/// Map the `mode` parameter to a duplication mode. An absent or empty value
/// keeps the configured default.
fn duplication_mode_from_param(
    mode: Option<&str>,
) -> Result<Option<fallow_config::DetectionMode>, String> {
    use fallow_config::DetectionMode as DuplicationMode;
    match mode {
        None | Some("") => Ok(None),
        Some("exact") => Ok(Some(DuplicationMode::Exact)),
        Some("structural") => Ok(Some(DuplicationMode::Structural)),
        Some("loose") => Ok(Some(DuplicationMode::Loose)),
        Some(mode) => {
            if let Some(replacement) = fallow_config::removed_v3_mode_replacement(mode) {
                Err(validation_error_body(format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )))
            } else {
                Err(validation_error_body(format!(
                    "Invalid mode '{mode}'. Valid values: {}",
                    VALID_DUPLICATION_MODES.join(", ")
                )))
            }
        }
    }
}

fn min_occurrences_from_param(value: Option<u32>) -> Result<Option<usize>, String> {
    match value {
        Some(value) if value < 2 => Err(validation_error_body(format!(
            "min_occurrences must be at least 2 (got {value})"
        ))),
        Some(value) => Ok(Some(value as usize)),
        None => Ok(None),
    }
}

fn min_tokens_from_param(value: Option<u32>) -> Result<Option<usize>, String> {
    let value = value.map(|value| value as usize);
    if let Some(tokens) = value {
        fallow_config::validate_min_tokens(tokens)
            .map_err(|reason| validation_error_body(format!("min_tokens {reason}")))?;
    }
    Ok(value)
}

fn duplication_threshold_from_param(value: Option<f64>) -> Result<Option<f64>, String> {
    fallow_engine::programmatic::validate_duplication_threshold(value)
        .map_err(|err| validation_error_body(err.message))
}

fn test_duplication_profile_from_param(
    value: Option<&str>,
) -> Result<Option<fallow_config::TestDuplicationProfile>, String> {
    api_runtime::non_empty_string(value)
        .map(|raw| {
            raw.parse::<fallow_config::TestDuplicationProfile>()
                .map_err(validation_error_body)
        })
        .transpose()
}

fn max_crap_from_param(value: Option<f64>) -> Result<Option<f64>, String> {
    value
        .map(fallow_engine::resolved_run::validate_max_crap)
        .transpose()
        .map_err(|reason| validation_error_body(format!("Invalid max_crap: {reason}")))
}

fn since_from_param(value: Option<&str>) -> Result<Option<String>, String> {
    let value = api_runtime::non_empty_string(value);
    if let Some(since) = &value {
        fallow_engine::churn::parse_since(since).map_err(validation_error_body)?;
    }
    Ok(value)
}

/// Reject an empty or whitespace-only required string. The error is the plain
/// message; the caller picks the response body.
fn require_non_empty(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(())
}

/// Build a structured validation error body matching the shape `run_tool` emits
/// for CLI-level errors.
pub fn validation_error_body(message: impl Into<String>) -> String {
    serde_json::json!({
        "error": true,
        "message": message.into(),
        "exit_code": 2,
    })
    .to_string()
}

/// [`validation_error_body`] plus the three fields the API-backed refusals
/// carry, so an agent can branch on a stable `code` instead of matching prose.
pub fn typed_validation_error_body(
    message: impl Into<String>,
    code: &str,
    help: &str,
    context: &str,
) -> String {
    serde_json::json!({
        "error": true,
        "message": message.into(),
        "exit_code": 2,
        "code": code,
        "help": help,
        "context": context,
    })
    .to_string()
}

fn timeout_duration_from(value: Option<&str>, default_secs: u64) -> Duration {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .map_or_else(|| Duration::from_secs(default_secs), Duration::from_secs)
}

/// Read the subprocess timeout from `FALLOW_TIMEOUT_SECS` or use the supplied
/// tool-specific default. A call that runs as an MCP task has
/// [`crate::tasks::TASK_DEFAULT_TIMEOUT_SECS`] as its default, the same
/// deadline that sets the `ttlMs` of the task.
fn timeout_duration_with_default(default_secs: u64) -> Duration {
    let configured = std::env::var("FALLOW_TIMEOUT_SECS").ok();
    let in_task = crate::tasks::current_task().is_some();
    timeout_duration_from(
        configured.as_deref(),
        call_default_secs(default_secs, in_task),
    )
}

const fn call_default_secs(default_secs: u64, in_task: bool) -> u64 {
    if in_task {
        crate::tasks::TASK_DEFAULT_TIMEOUT_SECS
    } else {
        default_secs
    }
}

/// The deadline of a tool call that runs as an MCP task.
pub fn task_timeout() -> Duration {
    let configured = std::env::var("FALLOW_TIMEOUT_SECS").ok();
    timeout_duration_from(
        configured.as_deref(),
        crate::tasks::TASK_DEFAULT_TIMEOUT_SECS,
    )
}

fn timeout_duration() -> Duration {
    timeout_duration_with_default(DEFAULT_TIMEOUT_SECS)
}

/// Execute the fallow CLI for a named MCP tool. Tags the spawned process so its
/// telemetry event is attributed to the `mcp` integration surface and the
/// specific tool, instead of looking like any other `cli_json` run. The CLI
/// only reads these when telemetry is enabled; they carry no paths or
/// identifiers, and the tool name is allowlist-validated CLI-side.
#[cfg(test)]
pub async fn run_tool(
    binary: &str,
    tool: &'static str,
    args: &[String],
) -> Result<CallToolResult, McpError> {
    run_tool_with_limit(binary, tool, args, None).await
}

/// Parse the server cap from the value of [`MAX_OUTPUT_BYTES_ENV`]. A value
/// that is not a positive integer gives the default. A value over the ceiling
/// gives the ceiling.
fn server_output_limit_from(value: Option<&str>) -> usize {
    value
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|bytes| *bytes > 0)
        .map_or(DEFAULT_MAX_OUTPUT_BYTES, |bytes| {
            bytes.min(MAX_OUTPUT_BYTES_CEILING)
        })
}

/// The server cap for every tool call: [`MAX_OUTPUT_BYTES_ENV`] or the
/// default.
fn server_output_limit() -> usize {
    let configured = std::env::var(MAX_OUTPUT_BYTES_ENV).ok();
    server_output_limit_from(configured.as_deref())
}

/// Resolve one call's response cap. A request may only lower the server cap.
/// The server cap keeps a large response out of the caller's context, so it
/// is a bound, not a suggestion.
fn output_limit_within(requested: Option<usize>, server_limit: usize) -> usize {
    requested
        .filter(|bytes| *bytes > 0)
        .map_or(server_limit, |bytes| bytes.min(server_limit))
}

fn output_limit(requested: Option<usize>) -> usize {
    output_limit_within(requested, server_output_limit())
}

/// Execute one named MCP tool with a caller-supplied response cap.
pub async fn run_tool_with_limit(
    binary: &str,
    tool: &'static str,
    args: &[String],
    max_output_bytes: Option<usize>,
) -> Result<CallToolResult, McpError> {
    #[cfg(test)]
    if !matches!(
        args.first().map(String::as_str),
        Some("feedback" | "coverage")
    ) {
        return run_tool_with_timeout(binary, tool, args, timeout_duration(), max_output_bytes)
            .await;
    }
    let command = match fallback_policy::prepare(binary, args).await {
        Ok(command) => command,
        Err(error) => return Ok(CallToolResult::error(vec![ContentBlock::text(error)])),
    };
    run_child(
        command,
        false,
        ChildOutputMode::Standard,
        timeout_duration(),
        output_limit(max_output_bytes),
        tool,
    )
    .await
}

/// Execute one named MCP tool with a tool-specific bounded timeout.
#[cfg(test)]
pub async fn run_tool_with_timeout(
    binary: &str,
    tool: &'static str,
    args: &[String],
    timeout: Duration,
    max_output_bytes: Option<usize>,
) -> Result<CallToolResult, McpError> {
    let mut command = Command::new(binary);
    command.args(args);
    run_child(
        command,
        type_aware_complete_required(args),
        ChildOutputMode::Standard,
        timeout,
        output_limit(max_output_bytes),
        tool,
    )
    .await
}

/// How [`run_child`] validates completed subprocess stdout.
#[derive(Clone, Copy)]
enum ChildOutputMode {
    /// Standard extension output (JSON report, raw JSON packet, or plain text).
    Standard,
    /// `cargo-fallow` output: exit 0 and exit 1 must carry a valid Cargo JSON report object.
    CargoJsonReport,
}

/// Presentation options belong to one request, including concurrent Code Mode calls.
#[derive(Clone, Copy)]
pub struct Presentation {
    report_only: bool,
    summary: bool,
}

impl Presentation {
    pub(crate) fn from_args(args: &crate::routes::Arguments) -> Self {
        Self {
            report_only: args.get("report_only").is_some_and(|value| value == true),
            summary: args.get("summary").is_some_and(|value| value == true),
        }
    }

    fn apply(self, value: &mut serde_json::Value) {
        if self.report_only {
            apply_report_only(value);
        }
        if self.summary {
            fallow_output::wire::retain_summary(value);
        }
    }
}

tokio::task_local! {pub(crate) static PRESENTATION: Presentation;}

/// The process flag is global. Apply the request flag only to its own report.
fn apply_report_only(value: &mut serde_json::Value) {
    if let Some(gates) = value
        .get_mut("gate_outcomes")
        .and_then(serde_json::Value::as_object_mut)
    {
        for gate in gates.values_mut() {
            if gate.get("enforced").is_some() {
                gate["enforced"] = false.into();
            }
        }
        if matches!(value["exit_code"].as_u64(), Some(1 | 8)) {
            value["exit_code"] = 0.into();
        }
    }
}

async fn run_child(
    mut command: Command,
    type_aware_complete_required: bool,
    output_mode: ChildOutputMode,
    timeout: Duration,
    max_output_bytes: usize,
    tool: &'static str,
) -> Result<CallToolResult, McpError> {
    let (tool, operation) = call_telemetry::ROUTE
        .try_with(|route| *route)
        .unwrap_or((tool, ""));
    let path = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let binary = path.as_str();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
        .env("FALLOW_INTEGRATION_SURFACE", "mcp")
        .env("FALLOW_MCP_TOOL", tool)
        .env("FALLOW_MCP_OPERATION", operation);
    configure_tokio_command(&mut command);

    let mut child = spawn_tokio_retrying_busy_executable(&mut command)
        .await
        .map_err(|error| subprocess_error(binary, error))?;
    let process_tree = match ProcessTree::for_tokio_child(&child) {
        Ok(process_tree) => process_tree,
        Err(error) => {
            let cleanup = cleanup_tokio_child(None, &mut child).await;
            return Err(subprocess_error_with_cleanup(
                binary,
                error,
                &cleanup.errors,
            ));
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let cleanup = cleanup_tokio_child(Some(&process_tree), &mut child).await;
        return Err(subprocess_error_with_cleanup(
            binary,
            io::Error::other("stdout pipe unavailable"),
            &cleanup.errors,
        ));
    };
    let Some(stderr) = child.stderr.take() else {
        let cleanup = cleanup_tokio_child(Some(&process_tree), &mut child).await;
        return Err(subprocess_error_with_cleanup(
            binary,
            io::Error::other("stderr pipe unavailable"),
            &cleanup.errors,
        ));
    };
    let stdout_task = tokio::spawn(drain_pipe(stdout, max_output_bytes));
    let stderr_task = tokio::spawn(drain_pipe(stderr, max_output_bytes));
    let process = RunningFallowProcess {
        child,
        process_tree: OwnedProcessTree::new(process_tree),
        stdout_task,
        stderr_task,
        exit_one_is_error: type_aware_complete_required,
        output_mode,
    };
    let stop = ProcessStop {
        deadline: tokio::time::Instant::now() + timeout,
        timeout,
        request: cancellation::request_cancellation(),
    };
    complete_fallow_process(binary, process, &stop, max_output_bytes, tool).await
}

/// The two ends of a subprocess call: its response deadline and the
/// cancellation of the request that started it.
struct ProcessStop {
    deadline: tokio::time::Instant,
    timeout: Duration,
    request: Option<tokio_util::sync::CancellationToken>,
}

/// How a bounded wait on the subprocess ended.
enum Waited<T> {
    Done(T),
    TimedOut,
    Cancelled,
}

impl ProcessStop {
    /// Wait for `work` until the deadline passes or the client cancels the
    /// request, whichever comes first.
    async fn wait<F: std::future::Future>(&self, work: F) -> Waited<F::Output> {
        tokio::select! {
            biased;
            output = work => Waited::Done(output),
            () = tokio::time::sleep_until(self.deadline) => Waited::TimedOut,
            () = cancellation::request_cancelled(self.request.as_ref()) => Waited::Cancelled,
        }
    }

    /// The result of a call that stopped before the subprocess finished.
    fn stopped_result(&self, cancelled: bool, cleanup_errors: &[String]) -> CallToolResult {
        if cancelled {
            cancelled_result(cleanup_errors)
        } else {
            timeout_result(self.timeout, cleanup_errors)
        }
    }
}

/// The process tree of a running call. It ends the tree when the call
/// future is dropped before its cleanup ran. The server drops the future of
/// each call that still runs when the client disconnects, or when a task
/// outlives its time to live. The child runs in its own process group, so
/// without this guard the CLI keeps running after the server is gone.
struct OwnedProcessTree {
    tree: ProcessTree,
    armed: bool,
}

impl OwnedProcessTree {
    const fn new(tree: ProcessTree) -> Self {
        Self { tree, armed: true }
    }

    /// End and reap the child. After the reap, a kill of the process group
    /// could reach a group that reused the id, so the drop no longer kills.
    async fn cleanup(&mut self, child: &mut tokio::process::Child) -> ChildCleanup {
        let cleanup = cleanup_tokio_child(Some(&self.tree), child).await;
        self.armed = false;
        cleanup
    }
}

impl Drop for OwnedProcessTree {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.tree.terminate();
        }
    }
}

struct RunningFallowProcess {
    child: tokio::process::Child,
    process_tree: OwnedProcessTree,
    stdout_task: tokio::task::JoinHandle<io::Result<CapturedPipe>>,
    stderr_task: tokio::task::JoinHandle<io::Result<CapturedPipe>>,
    exit_one_is_error: bool,
    output_mode: ChildOutputMode,
}

async fn complete_fallow_process(
    binary: &str,
    process: RunningFallowProcess,
    stop: &ProcessStop,
    max_output_bytes: usize,
    tool: &str,
) -> Result<CallToolResult, McpError> {
    let RunningFallowProcess {
        mut child,
        mut process_tree,
        mut stdout_task,
        mut stderr_task,
        exit_one_is_error,
        output_mode,
    } = process;

    #[cfg(unix)]
    let (status, cleanup_errors) = match stop
        .wait(process_tree.tree.wait_for_exit_without_reaping())
        .await
    {
        Waited::Done(Ok(())) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            let Some(status) = cleanup.status else {
                abort_process_tasks(&stdout_task, &stderr_task);
                return Err(subprocess_error_with_cleanup(
                    binary,
                    io::Error::other("completed subprocess status unavailable"),
                    &cleanup.errors,
                ));
            };
            (status, cleanup.errors)
        }
        Waited::Done(Err(error)) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            abort_process_tasks(&stdout_task, &stderr_task);
            return Err(subprocess_error_with_cleanup(
                binary,
                error,
                &cleanup.errors,
            ));
        }
        stopped @ (Waited::TimedOut | Waited::Cancelled) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            abort_process_tasks(&stdout_task, &stderr_task);
            return Ok(stop.stopped_result(matches!(stopped, Waited::Cancelled), &cleanup.errors));
        }
    };

    #[cfg(not(unix))]
    let (status, cleanup_errors) = match stop.wait(child.wait()).await {
        Waited::Done(Ok(status)) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            (status, cleanup.errors)
        }
        Waited::Done(Err(error)) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            abort_process_tasks(&stdout_task, &stderr_task);
            return Err(subprocess_error_with_cleanup(
                binary,
                error,
                &cleanup.errors,
            ));
        }
        stopped @ (Waited::TimedOut | Waited::Cancelled) => {
            let cleanup = process_tree.cleanup(&mut child).await;
            abort_process_tasks(&stdout_task, &stderr_task);
            return Ok(stop.stopped_result(matches!(stopped, Waited::Cancelled), &cleanup.errors));
        }
    };

    let drain_output = async {
        let stdout = (&mut stdout_task).await.map_err(io::Error::other)??;
        let stderr = (&mut stderr_task).await.map_err(io::Error::other)??;
        Ok::<_, io::Error>((stdout, stderr))
    };
    let (stdout, stderr) = match stop.wait(drain_output).await {
        Waited::Done(Ok(output)) => output,
        Waited::Done(Err(error)) => {
            abort_process_tasks(&stdout_task, &stderr_task);
            return Err(subprocess_error_with_cleanup(
                binary,
                error,
                &cleanup_errors,
            ));
        }
        stopped @ (Waited::TimedOut | Waited::Cancelled) => {
            abort_process_tasks(&stdout_task, &stderr_task);
            return Ok(stop.stopped_result(matches!(stopped, Waited::Cancelled), &cleanup_errors));
        }
    };
    if !cleanup_errors.is_empty() {
        return Ok(cleanup_failure_result(&cleanup_errors));
    }

    Ok(captured_output_result(
        binary,
        &CapturedOutput {
            status,
            stdout,
            stderr,
        },
        max_output_bytes,
        exit_one_is_error,
        output_mode,
        tool,
    ))
}

fn cleanup_failure_result(cleanup_errors: &[String]) -> CallToolResult {
    let error_json = serde_json::json!({
        "error": true,
        "message": "failed to clean completed fallow subprocess tree",
        "exit_code": 2,
        "code": "FALLOW_MCP_SUBPROCESS_CLEANUP",
        "context": "subprocess",
        "cleanup_errors": cleanup_errors,
    });
    CallToolResult::error(vec![ContentBlock::text(error_json.to_string())])
}

/// Check the version before the caller can use a report from another binary.
fn check_protocol(binary: &str, stdout: &str) -> Result<(), String> {
    use fallow_output::wire::REPORT_PROTOCOL_VERSION;
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout) else {
        return Ok(());
    };
    if value["protocol_version"] == REPORT_PROTOCOL_VERSION {
        return Ok(());
    }
    // Cloud packets and feedback can contain raw JSON. Only Fallow reports
    // carry the protocol header. Check any explicit version, even on raw data.
    if value.get("protocol_version").is_none()
        && ![
            "kind",
            "schema_version",
            "fixes",
            "findings",
            "gate_outcomes",
        ]
        .iter()
        .any(|field| value.get(*field).is_some())
        && (value.get("exit_code").is_none() || value["error"] == true)
    {
        return Ok(());
    }
    let path = rust::locate(binary, fallow_process::HostPaths::from_env().search_path);
    let binary = path
        .as_deref()
        .and_then(std::path::Path::to_str)
        .unwrap_or(binary);
    let actual = value
        .get("protocol_version")
        .map_or_else(|| "missing".into(), ToString::to_string);
    Err(typed_validation_error_body(
        format!(
            "Binary '{binary}' returned protocol_version {actual}. Expected {REPORT_PROTOCOL_VERSION}."
        ),
        "FALLOW_MCP_PROTOCOL_MISMATCH",
        "Install the extension for this version of Fallow.",
        "protocol_version",
    ))
}

fn captured_output_result(
    binary: &str,
    output: &CapturedOutput,
    max_output_bytes: usize,
    exit_one_is_error: bool,
    output_mode: ChildOutputMode,
    tool: &str,
) -> CallToolResult {
    if output.stdout.exceeded || output.stderr.exceeded {
        return output_limit_result(output, max_output_bytes, tool);
    }

    let stdout = String::from_utf8_lossy(&output.stdout.bytes);
    let stderr = String::from_utf8_lossy(&output.stderr.bytes);

    if let Err(error) = fallback_policy::check_version(binary, &stderr) {
        return CallToolResult::error(vec![ContentBlock::text(error)]);
    }
    let exit_code = if output.status.success() {
        0
    } else {
        output.status.code().unwrap_or(-1)
    };
    if let Err(error) = check_protocol(binary, &stdout) {
        return CallToolResult::error(vec![ContentBlock::text(error)]);
    }
    if matches!(output_mode, ChildOutputMode::CargoJsonReport)
        && let Err(error) = rust::validate_cargo_stdout(binary, exit_code, &stdout, &stderr)
    {
        return CallToolResult::error(vec![ContentBlock::text(error)]);
    }
    cli_exit_result(exit_code, &stdout, &stderr, exit_one_is_error)
}

struct CapturedOutput {
    status: ExitStatus,
    stdout: CapturedPipe,
    stderr: CapturedPipe,
}

struct CapturedPipe {
    bytes: Vec<u8>,
    exceeded: bool,
    /// Bytes the stream produced, including the ones past the cap that were
    /// read and dropped. Reported as `result_bytes` so a caller that hits the
    /// limit learns how much it asked for.
    total: usize,
}

async fn drain_pipe(
    mut pipe: impl AsyncRead + Unpin,
    max_output_bytes: usize,
) -> io::Result<CapturedPipe> {
    let mut bytes = Vec::with_capacity(max_output_bytes.min(PIPE_READ_CHUNK_BYTES));
    let mut buffer = [0; PIPE_READ_CHUNK_BYTES];
    let mut exceeded = false;
    let mut total = 0;

    loop {
        let read = pipe.read(&mut buffer).await?;
        if read == 0 {
            break;
        }

        total += read;
        let retained = read.min(max_output_bytes.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..retained]);
        exceeded |= retained < read;
    }

    Ok(CapturedPipe {
        bytes,
        exceeded,
        total,
    })
}

fn abort_process_tasks(
    stdout_task: &tokio::task::JoinHandle<io::Result<CapturedPipe>>,
    stderr_task: &tokio::task::JoinHandle<io::Result<CapturedPipe>>,
) {
    stdout_task.abort();
    stderr_task.abort();
}

fn subprocess_error(binary: &str, error: impl std::fmt::Display) -> McpError {
    McpError::internal_error(
        format!(
            "Failed to execute extension '{binary}': {error}. Check the extension installation."
        ),
        None,
    )
}

fn subprocess_error_with_cleanup(
    binary: &str,
    error: impl std::fmt::Display,
    cleanup_errors: &[String],
) -> McpError {
    if cleanup_errors.is_empty() {
        return subprocess_error(binary, error);
    }
    subprocess_error(
        binary,
        format!("{error}; cleanup errors: {}", cleanup_errors.join("; ")),
    )
}

/// Static documentation keys stripped from `_meta` on MCP responses.
/// MCP callers read rule and field documentation through `explain` and
/// `fallow://` resources instead of repeating it on every tool call.
/// `feature_flags` is an optional documentation-only object (`FeatureFlagsMetaDetails`)
/// whose `docs` key is required when the object is present, so it is omitted as a unit.
const STATIC_MCP_META_KEYS: &[&str] = &[
    "docs",
    "field_definitions",
    "metrics",
    "rules",
    "feature_flags",
];

/// Sub-report keys that can carry their own static documentation block inside
/// a parent `_meta` object alongside runtime fields such as `type_aware`.
const NESTED_MCP_META_SECTIONS: &[&str] = &[
    "dead_code",
    "duplication",
    "health",
    "architecture",
    "security",
];

/// Strip static documentation keys from `_meta` objects on an MCP report while
/// keeping runtime metadata such as `_meta.type_aware` and `_meta.telemetry`.
///
/// Walks the report root and nested sub-reports (for example `dead_code`,
/// `duplication`, `health`, `architecture`, `security`, and `evidence.*.data`).
/// Removes `_meta` when stripping leaves the object empty.
pub fn strip_static_mcp_meta(value: &mut serde_json::Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Some(meta) = obj
        .get_mut("_meta")
        .and_then(serde_json::Value::as_object_mut)
    {
        strip_static_meta_object(meta);
        if meta.is_empty() {
            obj.remove("_meta");
        }
    }
    for (key, child) in obj.iter_mut() {
        if key != "_meta" {
            strip_static_mcp_meta(child);
        }
    }
}

fn strip_static_meta_object(meta: &mut serde_json::Map<String, serde_json::Value>) {
    for key in STATIC_MCP_META_KEYS {
        meta.remove(*key);
    }
    for section in NESTED_MCP_META_SECTIONS {
        if let Some(nested) = meta
            .get_mut(*section)
            .and_then(serde_json::Value::as_object_mut)
        {
            for key in STATIC_MCP_META_KEYS {
                nested.remove(*key);
            }
            if nested.is_empty() {
                meta.remove(*section);
            }
        }
    }
}

/// Translate one CLI exit into the MCP result envelope through [`cli_exit_body`].
fn cli_exit_result(
    exit_code: i32,
    stdout: &str,
    stderr: &str,
    type_aware_complete_required: bool,
) -> CallToolResult {
    match cli_exit_body(exit_code, stdout, stderr, type_aware_complete_required) {
        Ok(text) => {
            if let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) {
                if value.is_object() {
                    strip_static_mcp_meta(&mut value);
                    let mut result =
                        CallToolResult::success(vec![ContentBlock::text(value.to_string())]);
                    result.structured_content = Some(value);
                    return result;
                }
                let mut result = CallToolResult::success(vec![ContentBlock::text(text)]);
                result.structured_content = Some(value);
                return result;
            }
            CallToolResult::success(vec![ContentBlock::text(text)])
        }
        Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
    }
}

/// The exit-code policy of one completed CLI run, shared by the direct tool
/// route and Code Mode so the two cannot drift: `Ok` is a success body and
/// `Err` an error body.
///
/// Exit 0 and exit 1 carry results. Exit 1 is an error only when the caller
/// required complete type-aware evidence and the run reports it incomplete.
/// Every other exit is an error that keeps a JSON stdout envelope, or else
/// wraps stderr in one.
fn cli_exit_body(
    exit_code: i32,
    stdout: &str,
    stderr: &str,
    type_aware_complete_required: bool,
) -> Result<String, String> {
    let body_or_empty = || {
        if stdout.is_empty() {
            "{}".to_string()
        } else {
            stdout.to_string()
        }
    };
    if exit_code == 0 {
        return Ok(body_or_empty());
    }
    if exit_code == 1 {
        let complete_required =
            type_aware_complete_required || type_aware_output_requires_complete(stdout);
        if complete_required && type_aware_evidence_is_incomplete(stdout) {
            if stdout.is_empty() || serde_json::from_str::<serde_json::Value>(stdout).is_err() {
                // A plain-text format (`inspect --format compact`) has no
                // envelope, so the typed body carries the text as `output`.
                let mut body = serde_json::json!({
                    "error": true,
                    "message": "type-aware completeness was required, but the semantic query was incomplete",
                    "exit_code": 1,
                    "code": "FALLOW_TYPE_AWARE_INCOMPLETE",
                    "context": "analysis.typeAware",
                });
                if !stdout.is_empty() {
                    body["output"] = serde_json::Value::from(stdout);
                }
                return Err(body.to_string());
            }
            return Err(stdout.to_string());
        }
        return Ok(body_or_empty());
    }

    if !stdout.is_empty() && serde_json::from_str::<serde_json::Value>(stdout).is_ok() {
        return Err(stdout.to_string());
    }

    let message = if stderr.is_empty() {
        format!("fallow exited with code {exit_code}")
    } else {
        stderr.trim().to_string()
    };

    Err(serde_json::json!({
        "error": true,
        "message": message,
        "exit_code": exit_code,
    })
    .to_string())
}

fn type_aware_complete_required(args: &[String]) -> bool {
    args.windows(2)
        .any(|pair| pair == ["--type-aware-require", "complete"])
        || is_semantic_dead_code_trace(args)
        || is_compact_inspect(args)
}

/// `inspect` exits 1 only when type-aware evidence was required complete and
/// is not (`run_inspect` in the CLI). The JSON envelope shows the requirement,
/// but the compact text does not, and the requirement can come from the
/// config. So exit 1 of a compact inspect run is the requirement.
fn is_compact_inspect(args: &[String]) -> bool {
    args.first().is_some_and(|command| command == "inspect")
        && args.windows(2).any(|pair| pair == ["--format", "compact"])
}

/// `dead-code --trace` and `dead-code --symbol-impact` exit 1 only when
/// type-aware evidence was required complete and is not
/// (`semantic_completeness_exit` in the CLI); every other failure exits 2.
/// The requirement can come from the config, which the arguments do not
/// show, so exit 1 of these runs is the requirement.
fn is_semantic_dead_code_trace(args: &[String]) -> bool {
    args.first().is_some_and(|command| command == "dead-code")
        && args
            .iter()
            .any(|arg| arg == "--trace" || arg == "--symbol-impact")
}

fn type_aware_output_requires_complete(stdout: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout) else {
        return false;
    };
    contains_complete_requirement(&value)
}

fn contains_complete_requirement(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            map.get("required_completeness")
                .and_then(serde_json::Value::as_str)
                == Some("complete")
                || map.values().any(contains_complete_requirement)
        }
        serde_json::Value::Array(values) => values.iter().any(contains_complete_requirement),
        _ => false,
    }
}

fn type_aware_evidence_is_incomplete(stdout: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout) else {
        return true;
    };
    semantic_evidence_completeness(&value).is_none_or(|complete| !complete)
}

fn semantic_evidence_completeness(value: &serde_json::Value) -> Option<bool> {
    let mut signals = Vec::new();
    collect_semantic_completeness(value, &mut signals);
    (!signals.is_empty()).then(|| signals.into_iter().all(std::convert::identity))
}

fn collect_semantic_completeness(value: &serde_json::Value, signals: &mut Vec<bool>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(completeness) = map
                .get("identity")
                .and_then(serde_json::Value::as_object)
                .and_then(|identity| identity.get("completeness"))
                .and_then(serde_json::Value::as_str)
            {
                signals.push(completeness == "complete");
            }
            if map.contains_key("identity")
                && let Some(status) = map.get("status").and_then(serde_json::Value::as_str)
            {
                signals.push(status == "complete");
            }
            if map.contains_key("protocol_version")
                && let Some(queries) = map.get("queries").and_then(serde_json::Value::as_array)
            {
                signals.extend(queries.iter().filter_map(|query| {
                    query
                        .get("status")
                        .and_then(serde_json::Value::as_str)
                        .map(|status| status == "complete")
                }));
            }
            for section_name in ["semantic_trace", "api_surface", "symbol_impact"] {
                let Some(section) = map.get(section_name).and_then(serde_json::Value::as_object)
                else {
                    continue;
                };
                if let Some(status) = section.get("status").and_then(serde_json::Value::as_str) {
                    signals.push(status == "ok");
                }
            }
            for child in map.values() {
                collect_semantic_completeness(child, signals);
            }
        }
        serde_json::Value::Array(values) => {
            for child in values {
                collect_semantic_completeness(child, signals);
            }
        }
        _ => {}
    }
}

/// The result of a subprocess call the client cancelled. The server killed
/// the process tree; `cleanup_errors` names any part it could not stop.
///
/// No client receives this result: rmcp drops the response of a cancelled
/// request, as the MCP specification requires. It exists so the handler
/// returns, and so tests that call a tool directly can see the outcome.
fn cancelled_result(cleanup_errors: &[String]) -> CallToolResult {
    let mut error_json = serde_json::json!({
        "error": true,
        "message": "fallow subprocess was cancelled by the client",
        "exit_code": 2,
        "code": "FALLOW_MCP_CANCELLED",
        "context": "subprocess",
    });
    if !cleanup_errors.is_empty()
        && let Some(error) = error_json.as_object_mut()
    {
        error.insert(
            "cleanup_errors".to_string(),
            serde_json::json!(cleanup_errors),
        );
    }
    CallToolResult::error(vec![ContentBlock::text(error_json.to_string())])
}

fn timeout_result(timeout: Duration, cleanup_errors: &[String]) -> CallToolResult {
    let mut error_json = serde_json::json!({
        "error": true,
        "message": format!("fallow subprocess timed out after {}s", timeout.as_secs()),
        "exit_code": 2,
        "code": "FALLOW_MCP_SUBPROCESS_TIMEOUT",
        "help": "Set FALLOW_TIMEOUT_SECS to increase the limit.",
        "context": "subprocess",
    });
    if !cleanup_errors.is_empty()
        && let Some(error) = error_json.as_object_mut()
    {
        error.insert(
            "cleanup_errors".to_string(),
            serde_json::json!(cleanup_errors),
        );
    }
    CallToolResult::error(vec![ContentBlock::text(error_json.to_string())])
}

/// Leading bytes of an over-limit stream echoed back with the refusal, so the
/// caller can see what it would have received. Matches Code Mode's preview.
const OUTPUT_PREVIEW_BYTES: usize = 256;

/// Report an over-limit response as a REFUSAL that still carries the
/// measurement.
///
/// The caller received no analysis, so this stays `CallToolResult::error`:
/// protocol-level `isError`, the `error: true` field every other fallow
/// refusal carries, and `exit_code` are the three signals an agent already
/// gates on, and a truncated 256-byte preview must never read as a completed
/// run to any of them. What the earlier bounded-success shape was for is kept
/// alongside them: `truncated`, `result_bytes`, `result_preview` and `stream`
/// name how much came back and what it looked like, using the Code Mode
/// result-refusal field names so an agent parses one shape on both surfaces.
/// Code Mode refuses the same class of response with `isError: true` too, so
/// the two surfaces now answer that question the same way.
fn output_limit_result(
    output: &CapturedOutput,
    max_output_bytes: usize,
    tool: &str,
) -> CallToolResult {
    let (stream, pipe) = if output.stdout.exceeded {
        ("stdout", &output.stdout)
    } else {
        ("stderr", &output.stderr)
    };
    over_limit_result(
        &OverLimit {
            tool,
            stream,
            context: "subprocess",
            captured: &String::from_utf8_lossy(&pipe.bytes),
            total: pipe.total,
        },
        max_output_bytes,
    )
}

/// One response that went over the output cap.
struct OverLimit<'a> {
    /// The MCP tool that the caller called.
    tool: &'a str,
    /// What produced the bytes: `stdout` or `stderr` of the CLI, or `result`
    /// for a typed-route envelope.
    stream: &'a str,
    /// The route: `subprocess` or `typed`.
    context: &'a str,
    /// The retained bytes; only a short preview of them is returned.
    captured: &'a str,
    /// Every byte the response held, including the bytes past the cap.
    total: usize,
}

fn tool_accepts_max_output_bytes(public_tool: &str, kind: &str) -> bool {
    (public_tool, kind) == ("trace", "symbol-chain")
        || matches!(
            public_tool,
            "inspect"
                | "security"
                | "similar_code"
                | "fix_preview"
                | "fix_apply"
                | "guard"
                | "coverage"
                | "project"
                | "code_execute"
        )
}

/// The recovery hint for an over-limit refusal on either the CLI route or the
/// typed route.
fn over_limit_help(
    context: &str,
    public_tool: &str,
    kind: &str,
    max_output_bytes: usize,
    has_narrow: bool,
) -> String {
    let narrow = if has_narrow {
        "Call again with the parameters in `narrow` to request less output."
    } else {
        "Narrow the requested analysis (filters, a workspace scope, a smaller rule set)."
    };
    let server_cap = server_output_limit();
    let accepts_cap = context == "subprocess" || tool_accepts_max_output_bytes(public_tool, kind);
    let cap = if !accepts_cap {
        format!("{public_tool} does not accept max_output_bytes.")
    } else if max_output_bytes < server_cap {
        format!(
            "max_output_bytes only LOWERS the server cap ({server_cap} bytes); \
             omit it or pass up to {server_cap} bytes."
        )
    } else {
        "max_output_bytes only LOWERS the server cap, so raising it for this call cannot help."
            .to_string()
    };
    format!(
        "{narrow} {cap} The server operator sets the server cap with {MAX_OUTPUT_BYTES_ENV} \
         (default {DEFAULT_MAX_OUTPUT_BYTES} bytes, at most {MAX_OUTPUT_BYTES_CEILING} bytes)."
    )
}

/// The over-limit refusal body, shared by the CLI route and the typed route
/// so an agent parses one shape and one `code` on both.
fn over_limit_result(over: &OverLimit<'_>, max_output_bytes: usize) -> CallToolResult {
    let OverLimit {
        tool,
        stream,
        context,
        captured,
        total,
    } = *over;
    let (public, kind) = call_telemetry::ROUTE
        .try_with(|route| *route)
        .unwrap_or((tool, ""));
    let narrow = narrow::narrow_params(public, kind);
    let source = if context == "subprocess" {
        "fallow subprocess"
    } else {
        "fallow typed"
    };
    let mut body = serde_json::json!({
        "error": true,
        "ok": false,
        "exit_code": 2,
        "truncated": true,
        "result_bytes": total,
        "result_preview": code_mode::clamp_utf8(
            captured,
            OUTPUT_PREVIEW_BYTES.min(max_output_bytes),
        ),
        "limit_bytes": max_output_bytes,
        "stream": stream,
        "code": "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT",
        "context": context,
        "message": format!(
            "{source} {stream} produced {total} bytes, over the {max_output_bytes}-byte cap"
        ),
        "help": over_limit_help(context, public, kind, max_output_bytes, narrow.is_some()),
    });
    if let (Some(params), Some(fields)) = (narrow, body.as_object_mut()) {
        fields.insert("narrow".to_string(), serde_json::json!(params));
    }
    CallToolResult::error(vec![ContentBlock::text(body.to_string())])
}

#[cfg(test)]
pub use narrow::all_narrow_params;

#[cfg(test)]
mod output_limit_tests {
    use super::*;

    #[test]
    fn server_cap_defaults_to_one_megabyte() {
        assert_eq!(server_output_limit_from(None), 1_000_000);
    }

    #[test]
    fn server_cap_reads_a_positive_byte_count() {
        assert_eq!(server_output_limit_from(Some("4000000")), 4_000_000);
        assert_eq!(server_output_limit_from(Some(" 2048 ")), 2048);
    }

    #[test]
    fn server_cap_ignores_a_value_that_is_not_a_positive_byte_count() {
        for value in ["", "0", "-1", "1MB", "x"] {
            assert_eq!(
                server_output_limit_from(Some(value)),
                DEFAULT_MAX_OUTPUT_BYTES,
                "{value:?}"
            );
        }
    }

    #[test]
    fn server_cap_stays_at_or_below_the_ceiling() {
        assert_eq!(
            server_output_limit_from(Some("999999999999")),
            16 * 1024 * 1024
        );
    }

    #[test]
    fn call_cap_only_lowers_the_server_cap() {
        assert_eq!(output_limit_within(None, 4_000_000), 4_000_000);
        assert_eq!(output_limit_within(Some(0), 4_000_000), 4_000_000);
        assert_eq!(output_limit_within(Some(1024), 4_000_000), 1024);
        assert_eq!(output_limit_within(Some(8_000_000), 4_000_000), 4_000_000);
    }

    #[tokio::test]
    async fn combined_over_limit_suggests_only_valid_combined_narrow_params() {
        let result = call_telemetry::ROUTE
            .scope(("analyze", "combined"), async {
                over_limit_result(
                    &OverLimit {
                        tool: "analyze",
                        stream: "result",
                        context: "typed",
                        captured: "x",
                        total: 2_000_000,
                    },
                    1024,
                )
            })
            .await;
        let body: serde_json::Value =
            serde_json::from_str(&result.content[0].as_text().expect("text").text)
                .expect("json body");
        let narrow: Vec<&str> = body["narrow"]
            .as_array()
            .expect("narrow array")
            .iter()
            .map(|v| v.as_str().expect("param name"))
            .collect();
        assert!(narrow.contains(&"summary"), "{narrow:?}");
        assert!(narrow.contains(&"only_analyses"), "{narrow:?}");
        assert!(!narrow.contains(&"files"), "{narrow:?}");
        assert!(!narrow.contains(&"top"), "{narrow:?}");

        let group = crate::routes::group("analyze").expect("analyze group");
        for param in narrow {
            let mut args = serde_json::Map::new();
            args.insert("kind".into(), serde_json::json!("combined"));
            let sample = match param {
                "summary" => serde_json::json!(true),
                "only_analyses" => serde_json::json!(["dead-code"]),
                "kind" => serde_json::json!("dead-code"),
                "workspace" => serde_json::json!("web"),
                "changed_since" => serde_json::json!("HEAD"),
                other => panic!("unexpected narrow param for combined: {other}"),
            };
            args.insert(param.into(), sample);
            assert!(
                group.validate_detailed(&args).is_ok(),
                "combined rejected suggested narrow param '{param}'"
            );
        }
    }
}

#[cfg(test)]
mod completeness_tests {
    use super::*;

    #[test]
    fn configured_complete_requirement_turns_incomplete_exit_one_into_error() {
        let output = serde_json::json!({
            "_meta": {
                "type_aware": {
                    "required_completeness": "complete",
                    "identity": { "completeness": "partial" }
                }
            }
        })
        .to_string();

        let result = cli_exit_result(1, &output, "", false);

        assert_eq!(result.is_error, Some(true));
    }

    /// `typeAware.require: complete` in config reaches neither the arguments
    /// nor the trace output, so exit 1 of a `dead-code --trace` run alone
    /// marks the requirement.
    #[test]
    fn incomplete_trace_exit_one_is_an_error_when_the_config_requires_complete() {
        let args: Vec<String> = ["dead-code", "--format", "json", "--trace", "src/a.ts:a"]
            .map(String::from)
            .to_vec();
        let output = serde_json::json!({
            "semantic": { "identity": { "completeness": "partial" }, "status": "partial" }
        })
        .to_string();

        let result = cli_exit_result(1, &output, "", type_aware_complete_required(&args));

        assert_eq!(result.is_error, Some(true));
        assert!(!type_aware_complete_required(
            &["dead-code", "--trace-file", "src/a.ts"].map(String::from)
        ));
    }

    #[test]
    fn best_effort_incomplete_exit_one_remains_a_successful_finding_result() {
        let output = serde_json::json!({
            "_meta": {
                "type_aware": {
                    "required_completeness": "best-effort",
                    "identity": { "completeness": "partial" }
                }
            }
        })
        .to_string();

        let result = cli_exit_result(1, &output, "", false);

        assert_eq!(result.is_error, Some(false));
    }

    #[test]
    fn compact_inspect_exit_one_is_a_typed_completeness_error() {
        let args: Vec<String> = [
            "inspect", "--format", "compact", "--quiet", "--file", "a.ts",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        assert!(type_aware_complete_required(&args));

        let text = "fallow a.ts\nfinding unused-export a.ts:1 `a` is never imported";
        let result = cli_exit_result(1, text, "", type_aware_complete_required(&args));

        assert_eq!(result.is_error, Some(true));
        let Some(ContentBlock::Text(body)) = result.content.first() else {
            panic!("text content");
        };
        let body: serde_json::Value = serde_json::from_str(&body.text).unwrap();
        assert_eq!(body["code"], "FALLOW_TYPE_AWARE_INCOMPLETE");
        assert_eq!(body["exit_code"], 1);
        assert_eq!(body["output"], text);

        let ok = cli_exit_result(0, text, "", type_aware_complete_required(&args));
        assert_eq!(ok.is_error, Some(false));
    }

    #[test]
    fn json_inspect_exit_one_is_not_required_from_the_arguments() {
        let args: Vec<String> = ["inspect", "--format", "json", "--quiet", "--file", "a.ts"]
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(!type_aware_complete_required(&args));
    }

    #[test]
    fn a_task_call_gets_the_task_default() {
        let task_default = crate::tasks::TASK_DEFAULT_TIMEOUT_SECS;
        assert_eq!(
            call_default_secs(DEFAULT_TIMEOUT_SECS, false),
            DEFAULT_TIMEOUT_SECS
        );
        assert_eq!(call_default_secs(DEFAULT_TIMEOUT_SECS, true), task_default);
        assert_eq!(call_default_secs(15 * 60, true), task_default);
    }

    #[test]
    fn tool_timeout_defaults_remain_distinct_and_share_the_env_override_parser() {
        assert_eq!(
            timeout_duration_from(None, DEFAULT_TIMEOUT_SECS),
            Duration::from_mins(2)
        );
        assert_eq!(
            timeout_duration_from(None, 15 * 60),
            Duration::from_mins(15)
        );
        assert_eq!(
            timeout_duration_from(Some("42"), 15 * 60),
            Duration::from_secs(42)
        );
        assert_eq!(
            timeout_duration_from(Some("invalid"), 15 * 60),
            Duration::from_mins(15)
        );
    }

    #[test]
    fn strip_static_mcp_meta_drops_static_doc_keys_and_empty_meta() {
        let mut report = serde_json::json!({
            "kind": "dead-code",
            "findings": [],
            "_meta": {
                "docs": "https://docs.fallow.cloud/rules",
                "field_definitions": { "actions[]": "per finding" },
                "metrics": { "unused_files": "count" },
                "rules": { "unused-file": { "summary": "unused" } }
            }
        });

        strip_static_mcp_meta(&mut report);

        assert!(report.get("_meta").is_none(), "{report}");
        assert_eq!(report["kind"], "dead-code");
    }

    #[test]
    fn strip_static_mcp_meta_preserves_runtime_meta_at_root_and_nested_reports() {
        let mut report = serde_json::json!({
            "kind": "inspect",
            "_meta": {
                "docs": "static",
                "field_definitions": { "a": "b" },
                "metrics": { "m": "n" },
                "rules": { "r": "s" },
                "type_aware": {
                    "identity": { "completeness": "complete" },
                    "selected_tsconfigs": ["tsconfig.json"],
                    "warnings": [],
                    "phase_timings_ms": { "project_setup": 10 }
                },
                "telemetry": { "analysis_run_id": "run_1" }
            },
            "dead_code": {
                "_meta": {
                    "docs": "nested-static",
                    "rules": { "unused-export": {} }
                }
            },
            "evidence": {
                "dead_code": {
                    "data": {
                        "_meta": {
                            "docs": "evidence-static",
                            "field_definitions": { "x": "y" },
                            "type_aware": {
                                "identity": { "completeness": "complete" }
                            }
                        }
                    }
                }
            }
        });

        strip_static_mcp_meta(&mut report);

        let root_meta = report["_meta"].as_object().expect("root _meta kept");
        for key in STATIC_MCP_META_KEYS {
            assert!(!root_meta.contains_key(*key), "root _meta still has {key}");
        }
        assert_eq!(
            root_meta["type_aware"]["identity"]["completeness"],
            "complete"
        );
        assert_eq!(root_meta["telemetry"]["analysis_run_id"], "run_1");
        assert!(
            report["dead_code"].get("_meta").is_none(),
            "empty nested _meta is removed"
        );
        let evidence_meta = report["evidence"]["dead_code"]["data"]["_meta"]
            .as_object()
            .expect("evidence _meta kept for type_aware");
        assert!(!evidence_meta.contains_key("docs"));
        assert!(!evidence_meta.contains_key("field_definitions"));
        assert_eq!(
            evidence_meta["type_aware"]["identity"]["completeness"],
            "complete"
        );
    }

    #[test]
    fn cli_exit_result_strips_static_meta_and_keeps_type_aware() {
        let output = serde_json::json!({
            "kind": "dead-code",
            "_meta": {
                "docs": "static",
                "rules": { "unused-file": {} },
                "type_aware": {
                    "required_completeness": "best-effort",
                    "identity": { "completeness": "complete" }
                }
            }
        })
        .to_string();

        let result = cli_exit_result(0, &output, "", false);

        assert_eq!(result.is_error, Some(false));
        let structured = result
            .structured_content
            .as_ref()
            .expect("structured_content");
        assert!(structured["_meta"].get("docs").is_none());
        assert!(structured["_meta"].get("rules").is_none());
        assert_eq!(
            structured["_meta"]["type_aware"]["identity"]["completeness"],
            "complete"
        );
        let Some(ContentBlock::Text(body)) = result.content.first() else {
            panic!("expected text content");
        };
        let parsed: serde_json::Value = serde_json::from_str(&body.text).unwrap();
        assert_eq!(&parsed, structured);
    }
}
