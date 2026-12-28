use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fallow_engine::programmatic::{AnalysisOptions, WriteGate};

use fallow_engine::programmatic::run::{EnvSnapshot, EnvVar};
use fallow_engine::programmatic::{CoverageInputs, load_health_config, resolve_coverage_inputs};
use fallow_output::ProgrammaticError;
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::cancellation::{
    ABANDONED_API_CALLS, AbandonedApiCalls, ApiCallState, QUEUE_FULL_CODE, QUEUE_FULL_MESSAGE,
    call_concurrency, request_cancellation, request_cancelled,
};

/// Run one typed call on the blocking pool under the response deadline and the
/// cancellation of the request.
///
/// `cancellation` must be the token in the call's `AnalysisOptions`. When the
/// deadline passes or the client cancels the request, this sets the token, so
/// the analysis stops at its next `fallow-engine` stage boundary, and returns a
/// structured error at once. That stop is cooperative: the call is counted in
/// [`ABANDONED_API_CALLS`] until the worker ends, the same total Code Mode
/// reads before it starts in-process work.
pub(super) async fn run_api_blocking<T, F>(
    tool: &'static str,
    cancellation: Arc<AtomicBool>,
    task: F,
) -> Result<Result<T, ProgrammaticError>, McpError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ProgrammaticError> + Send + 'static,
{
    run_gated_api_blocking(tool, cancellation, None, task).await
}

/// [`run_api_blocking`] for a call that writes project files behind
/// `write_gate`. The gate decides whether the stop comes before the first
/// write, and the error of the stop says which.
pub(super) async fn run_gated_api_blocking<T, F>(
    tool: &'static str,
    cancellation: Arc<AtomicBool>,
    write_gate: Option<Arc<WriteGate>>,
    task: F,
) -> Result<Result<T, ProgrammaticError>, McpError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ProgrammaticError> + Send + 'static,
{
    let call = ApiCall {
        tool,
        timeout: if tool == "similar_code" {
            super::similar_code::similar_code_timeout()
        } else {
            super::timeout_duration()
        },
        request: request_cancellation(),
        cancellation,
        write_gate,
        abandoned: &ABANDONED_API_CALLS,
        concurrency: call_concurrency(),
    };
    Box::pin(run_api_call(call, task)).await
}

/// A fresh cancellation token for one typed call.
pub(super) fn call_cancellation() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// The stop conditions of one typed call.
struct ApiCall {
    tool: &'static str,
    timeout: Duration,
    request: Option<CancellationToken>,
    cancellation: Arc<AtomicBool>,
    write_gate: Option<Arc<WriteGate>>,
    abandoned: &'static AbandonedApiCalls,
    concurrency: Arc<Semaphore>,
}

/// The stop side of a running call. A drop before [`Self::finish`] stops the
/// call too: the runtime drops the waiting future when the server shuts down,
/// and the worker must not write files after that.
struct RunningCall {
    cancellation: Arc<AtomicBool>,
    write_gate: Option<Arc<WriteGate>>,
    state: ApiCallState,
    finished: bool,
}

impl RunningCall {
    /// Stop the call. For a call that writes files, the result says whether
    /// the stop came before the first write.
    fn stop(&self) -> Option<bool> {
        let before_writes = self.write_gate.as_deref().map(WriteGate::stop);
        self.cancellation.store(true, Ordering::SeqCst);
        self.state.abandon();
        before_writes
    }

    fn finish(mut self) {
        self.finished = true;
    }
}

impl Drop for RunningCall {
    fn drop(&mut self) {
        if !self.finished {
            self.stop();
        }
    }
}

fn queue_full_error(tool: &'static str) -> ProgrammaticError {
    ProgrammaticError::new(QUEUE_FULL_MESSAGE, 2)
        .with_code(QUEUE_FULL_CODE)
        .with_help(
            "An earlier timed-out or cancelled analysis is still winding down. Wait a moment and \
             retry this call.",
        )
        .with_context(tool)
}

fn stop_error(
    tool: &'static str,
    timeout: Duration,
    timed_out: bool,
    before_writes: Option<bool>,
) -> ProgrammaticError {
    let message = |stop: String| match before_writes {
        Some(true) => format!("{stop}. No file was changed."),
        Some(false) => format!(
            "{stop}. The file writes started before the stop, and the stop does not interrupt them. Read the files before you call the tool again."
        ),
        None => stop,
    };
    let effect = if before_writes == Some(false) {
        "The server finishes the file writes and skips the check of the findings after them."
    } else {
        "The server told the in-process analysis to stop; it stops at its next stage boundary."
    };
    let error = if timed_out {
        ProgrammaticError::new(
            message(format!(
                "{tool} task timed out after {}s",
                timeout.as_secs()
            )),
            2,
        )
        .with_code("FALLOW_MCP_API_TIMEOUT")
        .with_help(format!(
            "Set FALLOW_TIMEOUT_SECS to increase the response deadline. {effect}"
        ))
    } else {
        ProgrammaticError::new(
            message(format!("{tool} task was cancelled by the client")),
            2,
        )
        .with_code("FALLOW_MCP_CANCELLED")
        .with_help(effect)
    };
    error.with_context(tool)
}

/// Run `task` on a blocking thread until it ends, the deadline passes, or the
/// client cancels the request. Refuses immediately with `FALLOW_MCP_QUEUE_FULL`
/// when an abandoned analysis already fills the queue, and bounds active runs
/// through `call.concurrency` (shared with `code_execute`). A timeout returns
/// `FALLOW_MCP_API_TIMEOUT` to the client. A cancel returns
/// `FALLOW_MCP_CANCELLED`, but rmcp drops the response of a cancelled request,
/// so no client receives that code.
async fn run_api_call<T, F>(
    call: ApiCall,
    task: F,
) -> Result<Result<T, ProgrammaticError>, McpError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ProgrammaticError> + Send + 'static,
{
    if call.abandoned.saturated() {
        return Ok(Err(queue_full_error(call.tool)));
    }
    if call
        .request
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        let before_writes = call.write_gate.as_deref().map(WriteGate::stop);
        return Ok(Err(stop_error(
            call.tool,
            call.timeout,
            false,
            before_writes,
        )));
    }
    let deadline = tokio::time::Instant::now() + call.timeout;
    let permit = tokio::select! {
        biased;
        permit = Arc::clone(&call.concurrency).acquire_owned() => match permit {
            Ok(permit) => permit,
            Err(_) => {
                return Err(McpError::internal_error(
                    format!("{} concurrency limiter closed", call.tool),
                    None,
                ));
            }
        },
        () = tokio::time::sleep_until(deadline) => {
            let before_writes = call.write_gate.as_deref().map(WriteGate::stop);
            return Ok(Err(stop_error(call.tool, call.timeout, true, before_writes)));
        }
        () = request_cancelled(call.request.as_ref()) => {
            let before_writes = call.write_gate.as_deref().map(WriteGate::stop);
            return Ok(Err(stop_error(call.tool, call.timeout, false, before_writes)));
        }
    };
    if call.abandoned.saturated() {
        drop(permit);
        return Ok(Err(queue_full_error(call.tool)));
    }
    let (state, completion) = call.abandoned.start();
    let mut task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _completion = completion;
        task()
    });
    let running = RunningCall {
        cancellation: call.cancellation,
        write_gate: call.write_gate,
        state,
        finished: false,
    };
    let timed_out = tokio::select! {
        biased;
        joined = &mut task => {
            running.finish();
            return joined.map_err(|err| {
                McpError::internal_error(format!("{} task failed: {err}", call.tool), None)
            });
        }
        () = tokio::time::sleep_until(deadline) => true,
        () = request_cancelled(call.request.as_ref()) => false,
    };
    let before_writes = running.stop();
    Ok(Err(stop_error(
        call.tool,
        call.timeout,
        timed_out,
        before_writes,
    )))
}

/// `FALLOW_DIFF_FILE` for the typed route. It goes into
/// `AnalysisOptions::ambient_diff_file`, never `diff_file`: the variable comes
/// from the environment the server inherited, so a bad file stands down with a
/// `not-applied` outcome, as it does on the CLI route, instead of failing the
/// call (issue #2799). An empty value counts as unset.
pub(super) fn env_diff_file(env: &EnvSnapshot) -> Option<PathBuf> {
    env.get(EnvVar::DiffFile)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// `FALLOW_COVERAGE` / `FALLOW_COVERAGE_ROOT` as the typed route's
/// environment layer, read at the adapter boundary. Empty values count as
/// unset, as they do for the CLI.
fn env_coverage_inputs() -> CoverageInputs {
    coverage_inputs_from(|name: &str| std::env::var_os(name))
}

/// [`env_coverage_inputs`] over an injectable lookup, so the reader itself is
/// testable without mutating the process environment for the rest of the
/// suite.
fn coverage_inputs_from(lookup: impl Fn(&str) -> Option<OsString>) -> CoverageInputs {
    let path = |name: &str| {
        lookup(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    CoverageInputs {
        coverage: path("FALLOW_COVERAGE"),
        coverage_root: path("FALLOW_COVERAGE_ROOT"),
    }
}

/// Resolve the typed route's Istanbul coverage inputs with the precedence the
/// CLI uses (#2368): the explicit tool parameters, then the environment layer,
/// then `health.coverage` / `health.coverageRoot` from the project config,
/// which is loaded only when a higher layer leaves an input unset. Engine
/// auto-detection still applies when every layer is empty.
/// `explicit_root_context` names the tool's own parameter when the explicit
/// root is rejected as relative.
///
/// `env` is [`None`] on every production call, which is the single place the
/// typed route reads `FALLOW_COVERAGE` / `FALLOW_COVERAGE_ROOT` from the
/// process environment; the typed-route tests pass [`Some`] so they stay
/// deterministic under a shared environment.
/// `crates/mcp/tests/integration/typed_route_env_coverage.rs` covers the
/// [`None`] path against the real server process.
pub(super) fn resolve_typed_coverage_inputs(
    analysis: &AnalysisOptions,
    explicit: CoverageInputs,
    env: Option<CoverageInputs>,
    explicit_root_context: &str,
) -> Result<CoverageInputs, ProgrammaticError> {
    let env = env.unwrap_or_else(env_coverage_inputs);
    let config_health = if CoverageInputs::needs_config_layer(&explicit, &env) {
        load_health_config(analysis)?
    } else {
        None
    };
    resolve_coverage_inputs(explicit, env, config_health.as_ref())
        .map_err(|err| err.into_programmatic_error(explicit_root_context))
}

/// `FALLOW_CHANGED_SINCE` for the typed route, read from the environment
/// snapshot of the call. An empty or non-UTF-8 value counts as unset. It goes into
/// `AnalysisOptions::ambient_changed_since`, never `changed_since`: the
/// variable comes from the environment the server inherited, so a ref that
/// does not resolve stands down with a `not-applied` outcome, as a bad
/// `--changed-since` does on the CLI, instead of failing the call. A tool's own
/// `changed_since` or `since` argument goes into `changed_since` and keeps the
/// hard error, and it takes precedence over this value.
fn env_changed_since(env: &EnvSnapshot) -> Option<String> {
    env.get(EnvVar::ChangedSince)
        .and_then(OsStr::to_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// The settings every typed route reads from its tool params. The CLI route
/// writes the same fields with `push_global` and `push_remote_extends`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SharedParams<'a> {
    pub root: Option<&'a str>,
    pub config: Option<&'a str>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<usize>,
}

/// Read the [`SharedParams`] of a tool params struct that has the usual
/// `root`, `config`, `allow_remote_extends`, `no_cache` and `threads` fields.
macro_rules! shared_params {
    ($params:expr) => {
        $crate::tools::api_runtime::SharedParams {
            root: $params.root.as_deref(),
            config: $params.config.as_deref(),
            allow_remote_extends: $params.allow_remote_extends,
            no_cache: $params.no_cache,
            threads: $params.threads,
        }
    };
}
pub(super) use shared_params;

/// Where a typed route puts the inherited `FALLOW_CHANGED_SINCE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnvScope {
    /// `ambient_changed_since`: a ref that does not resolve stands down and
    /// the envelope states it in `request_outcomes`.
    Ambient,
    /// `changed_since`: the ref is the base ref of the tool, or the envelope
    /// has no `request_outcomes` to state a stand-down, so a bad ref keeps the
    /// hard error of an explicit ref.
    HardRef,
    /// `FALLOW_DIFF_FILE` only: `FALLOW_CHANGED_SINCE` is not a scope of
    /// the tool. The audit base reads it from the environment snapshot of
    /// the call, after the `base` parameter, `FALLOW_AUDIT_BASE` and the
    /// detected base. `security` takes a ref only from its parameter.
    DiffOnly,
    /// Neither variable: the tool sets its own scope from its params.
    Own,
}

/// The [`AnalysisOptions`] every typed route shares: the [`SharedParams`],
/// `FALLOW_CHANGED_SINCE` and `FALLOW_DIFF_FILE` from `env` as `scope`
/// decides, and the cancellation token of the call. A route sets its own
/// fields on top with struct update syntax.
pub(super) fn shared_analysis_options(
    shared: SharedParams<'_>,
    scope: EnvScope,
    env: &EnvSnapshot,
    cancellation: Option<Arc<AtomicBool>>,
) -> AnalysisOptions {
    let (changed_since, ambient_changed_since, ambient_diff_file) = match scope {
        EnvScope::Ambient => (None, env_changed_since(env), env_diff_file(env)),
        EnvScope::HardRef => (env_changed_since(env), None, env_diff_file(env)),
        EnvScope::DiffOnly => (None, None, env_diff_file(env)),
        EnvScope::Own => (None, None, None),
    };
    AnalysisOptions {
        gates: fallow_engine::programmatic::GateOptions {
            type_aware_policy: fallow_engine::programmatic::TypeAwarePolicy::Configured,
            ..Default::default()
        },
        semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
        runtime_coverage_provider: super::fallback_policy::bundled_runtime_coverage_provider(),
        root: non_empty_path(shared.root),
        config_path: non_empty_path(shared.config),
        allow_remote_extends: shared.allow_remote_extends == Some(true),
        no_cache: shared.no_cache == Some(true),
        threads: shared.threads,
        changed_since,
        ambient_changed_since,
        ambient_diff_file,
        cancellation,
        ..AnalysisOptions::default()
    }
}

pub(super) fn non_empty_path(value: Option<&str>) -> Option<PathBuf> {
    value.and_then(|value| (!value.is_empty()).then(|| PathBuf::from(value)))
}

pub(super) fn non_empty_string(value: Option<&str>) -> Option<String> {
    value.and_then(|value| (!value.is_empty()).then(|| value.to_string()))
}

/// Split a workspace parameter into individual patterns. The schemas document
/// comma-list syntax with CLI parity, and clap splits `--workspace` on commas,
/// so the API-backed paths must split the same way.
pub(super) fn workspace_patterns_from_param(value: Option<&str>) -> Option<Vec<String>> {
    let patterns: Vec<String> = value?
        .split(',')
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(str::to_string)
        .collect();
    (!patterns.is_empty()).then_some(patterns)
}

/// Apply the same output limit to typed reports and CLI reports.
pub(super) fn json_success(tool: &str, value: &serde_json::Value) -> CallToolResult {
    json_success_with_limit(tool, value, super::server_output_limit())
}

pub(super) fn json_success_with_limit(
    tool: &str,
    value: &serde_json::Value,
    max_output_bytes: usize,
) -> CallToolResult {
    let mut value = value.clone();
    super::strip_static_mcp_meta(&mut value);
    let text = value.to_string();
    if text.len() > max_output_bytes {
        return super::over_limit_result(
            &super::OverLimit {
                tool,
                stream: "result",
                context: "typed",
                captured: &text,
                total: text.len(),
            },
            max_output_bytes,
        );
    }
    let exit_code = value["exit_code"].as_u64();
    let mut result = CallToolResult::structured(value);
    if matches!(exit_code, Some(2 | 8)) {
        result.is_error = Some(true);
    }
    result
}

pub(super) fn typed_type_aware(
    enabled: Option<bool>,
    projects: Option<&[String]>,
    require: Option<crate::params::TypeAwareRequireParam>,
) -> fallow_engine::programmatic::TypeAwareOptions {
    use crate::params::TypeAwareRequireParam;
    fallow_engine::programmatic::TypeAwareOptions {
        enabled,
        projects: projects
            .unwrap_or_default()
            .iter()
            .map(PathBuf::from)
            .collect(),
        require: match require {
            Some(TypeAwareRequireParam::Complete) => fallow_config::TypeAwareRequire::Complete,
            _ => fallow_config::TypeAwareRequire::BestEffort,
        },
    }
}

pub(super) fn typed_tool_result(
    tool: &str,
    result: Result<serde_json::Value, ProgrammaticError>,
) -> CallToolResult {
    match result {
        Ok(mut value) => {
            let _ = super::PRESENTATION.try_with(|options| options.apply(&mut value));
            json_success(tool, &value)
        }
        Err(err) => CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
    }
}

pub(super) fn typed_api_value(
    result: Result<serde_json::Value, ProgrammaticError>,
) -> Result<Option<serde_json::Value>, String> {
    match result {
        Ok(mut value) => {
            super::strip_static_mcp_meta(&mut value);
            Ok(Some(value))
        }
        Err(err) => Err(programmatic_error_body(&err)),
    }
}

pub(super) fn programmatic_error_body(error: &ProgrammaticError) -> String {
    let help = match (error.code.as_deref(), error.context.as_deref()) {
        (Some("FALLOW_MUTATION_NO_REPORT"), _) => Some(crate::tool_guides::MUTATION_HINT),
        (_, Some("inspect.trace_export" | "inspect.symbol_impact")) => error
            .help
            .as_deref()
            .or(Some(crate::tool_guides::TRACE_HINT)),
        _ => error.help.as_deref(),
    };
    serde_json::json!({
        "error": true,
        "message": error.message,
        "exit_code": error.exit_code,
        "code": error.code,
        "help": help,
        "context": error.context,
    })
    .to_string()
}

#[cfg(test)]
#[track_caller]
pub(super) fn assert_report(result: Result<CallToolResult, McpError>, kind: &str) {
    let result = result.expect("in-process tool call");
    assert_eq!(
        result.structured_content.as_ref().expect("report")["kind"],
        kind
    );
}

/// A project whose config holds the `baselines` section `baselines`. The
/// project has an empty dead-code baseline `d.json` and an empty duplication
/// baseline `x.json`.
#[cfg(test)]
pub(super) fn baselines_config_project(baselines: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"fixture","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::create_dir(project.path().join("src")).expect("create src");
    std::fs::write(project.path().join("src/index.ts"), "export const a = 1;\n")
        .expect("write source");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        format!(r#"{{"baselines":{baselines}}}"#),
    )
    .expect("write config");
    let dead = fallow_engine::baseline::BaselineData::from_results_with_identity(
        &fallow_types::results::AnalysisResults::default(),
        project.path(),
        fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
    );
    std::fs::write(
        project.path().join("d.json"),
        serde_json::json!({"version": 4, "dead_code": dead}).to_string(),
    )
    .expect("write dead-code baseline");
    let settings = fallow_engine::baseline::BaselineSettings::duplication(
        &fallow_config::DuplicationConfig::default(),
        false,
    );
    let duplication = serde_json::json!({
        "version": 4,
        "duplication": {"settings": settings, "normalized_clone_fingerprints": []}
    });
    std::fs::write(project.path().join("x.json"), duplication.to_string())
        .expect("write duplication baseline");
    project
}

/// The JSON of a successful tool result. The binary of the call does not
/// exist, so a result proves that the typed route answered.
#[cfg(test)]
#[track_caller]
pub(super) fn typed_result_json(result: Result<CallToolResult, McpError>) -> serde_json::Value {
    let result = result.expect("the typed route answers without the CLI");
    assert_eq!(result.is_error, Some(false), "{result:?}");
    let text = match &result.content[0] {
        ContentBlock::Text(text) => &text.text,
        _ => panic!("expected text content"),
    };
    serde_json::from_str(text).expect("json")
}

#[cfg(test)]
pub(super) fn write_type_aware_config(root: &std::path::Path, config: &str) {
    std::fs::write(root.join(".fallowrc.json"), config).expect("write type-aware config");
}

pub(super) fn filled(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result_text(result: &CallToolResult) -> &str {
        match result.content.first() {
            Some(ContentBlock::Text(text)) => &text.text,
            other => panic!("expected a text block, got {other:?}"),
        }
    }

    #[test]
    fn typed_result_over_the_cap_is_refused_with_the_cli_route_body() {
        let value = serde_json::json!({ "files": ["x".repeat(64)] });
        let total = value.to_string().len();

        let result = json_success_with_limit("guard", &value, 32);

        assert_eq!(result.is_error, Some(true));
        let body: serde_json::Value =
            serde_json::from_str(result_text(&result)).expect("over-limit body is JSON");
        assert_eq!(body["error"], true);
        assert_eq!(body["ok"], false);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["truncated"], true);
        assert_eq!(body["result_bytes"], total);
        assert_eq!(body["limit_bytes"], 32);
        assert_eq!(body["code"], "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT");
        assert_eq!(body["context"], "typed");
        assert_eq!(body["stream"], "result");
        assert_eq!(
            body["result_preview"].as_str().map(str::len),
            Some(32),
            "the preview never exceeds the cap"
        );
    }

    #[tokio::test]
    async fn typed_refusal_names_the_parameters_that_narrow_the_tool() {
        let value = serde_json::json!({ "clone_groups": ["x".repeat(64)] });

        let default_result = json_success_with_limit("analyze", &value, 32);
        let default_body: serde_json::Value =
            serde_json::from_str(result_text(&default_result)).expect("over-limit body is JSON");
        assert_eq!(default_body["context"], "typed");
        let default_narrow = default_body["narrow"].as_array().expect("narrow array");
        assert!(
            default_narrow.iter().any(|param| param == "summary")
                && default_narrow.iter().any(|param| param == "only_analyses")
                && !default_narrow.iter().any(|param| param == "top"),
            "{default_narrow:?}"
        );

        let dup_result = super::super::call_telemetry::ROUTE
            .scope(("analyze", "duplication"), async {
                json_success_with_limit("analyze", &value, 32)
            })
            .await;
        let dup_body: serde_json::Value =
            serde_json::from_str(result_text(&dup_result)).expect("over-limit body is JSON");
        let dup_narrow = dup_body["narrow"].as_array().expect("narrow array");
        assert!(
            dup_narrow.iter().any(|param| param == "top"),
            "{dup_narrow:?}"
        );
    }

    #[test]
    fn typed_refusal_omits_narrow_for_a_tool_without_narrowing_parameters() {
        let value = serde_json::json!({ "files": ["x".repeat(64)] });

        let result = json_success_with_limit("guard", &value, 32);

        let body: serde_json::Value =
            serde_json::from_str(result_text(&result)).expect("over-limit body is JSON");
        assert!(body.get("narrow").is_none(), "{body}");
        let help = body["help"].as_str().expect("help string");
        assert!(!help.contains("`narrow`"), "{help}");
    }

    #[test]
    fn typed_result_within_the_cap_is_returned_unchanged() {
        let value = serde_json::json!({ "ok": true });

        let result = json_success_with_limit("analyze", &value, 1024);

        assert_eq!(result.is_error, Some(false));
        assert_eq!(result_text(&result), value.to_string());
    }

    /// Wait until the waiter sets `flag`, then report what the worker saw.
    /// The worker gives up after a bound, so a waiter that never sets the
    /// flag fails the test instead of hanging it.
    fn observe_flag(flag: &AtomicBool) -> bool {
        let give_up_at = std::time::Instant::now() + Duration::from_secs(10);
        while !flag.load(Ordering::SeqCst) && std::time::Instant::now() < give_up_at {
            std::thread::sleep(Duration::from_millis(5));
        }
        flag.load(Ordering::SeqCst)
    }

    async fn wait_until_drained(abandoned: &AbandonedApiCalls) {
        let give_up_at = tokio::time::Instant::now() + Duration::from_secs(10);
        while abandoned.saturated() && tokio::time::Instant::now() < give_up_at {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            !abandoned.saturated(),
            "the stopped worker releases its slot"
        );
    }

    /// Run `call` with a worker that waits for its own token and reports
    /// whether the token was set.
    async fn run_observed_call(call: ApiCall) -> (Result<bool, ProgrammaticError>, bool) {
        let worker_flag = Arc::clone(&call.cancellation);
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        let result = run_api_call(call, move || {
            let seen = observe_flag(&worker_flag);
            let _ = seen_tx.send(seen);
            Ok(seen)
        })
        .await
        .expect("the stop stays a tool result");
        let seen = tokio::task::spawn_blocking(move || seen_rx.recv().expect("the worker reports"))
            .await
            .expect("the receiver ends");
        (result, seen)
    }

    #[tokio::test]
    async fn api_timeout_returns_structured_tool_error_and_stops_the_work() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let call = ApiCall {
            tool: "analyze",
            timeout: Duration::ZERO,
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };

        let (result, seen) = run_observed_call(call).await;

        let err = result.expect_err("timeout should be structured error");
        assert_eq!(err.exit_code, 2);
        assert_eq!(err.code.as_deref(), Some("FALLOW_MCP_API_TIMEOUT"));
        assert_eq!(err.context.as_deref(), Some("analyze"));
        assert!(seen, "the deadline must set the call's cancellation token");
        wait_until_drained(&ABANDONED).await;
    }

    #[tokio::test]
    async fn a_timeout_says_whether_the_file_writes_started() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        for (writes_started, expected) in [
            (false, "No file was changed."),
            (true, "The file writes started before the stop"),
        ] {
            let gate = Arc::new(WriteGate::default());
            if writes_started {
                assert!(gate.begin_writes());
            }
            let call = ApiCall {
                tool: "fix_apply",
                timeout: Duration::ZERO,
                request: None,
                cancellation: call_cancellation(),
                write_gate: Some(Arc::clone(&gate)),
                abandoned: &ABANDONED,
                concurrency: Arc::new(Semaphore::new(4)),
            };

            let (result, _) = run_observed_call(call).await;

            let err = result.expect_err("timeout should be structured error");
            assert!(err.message.contains(expected), "{}", err.message);
            assert!(!gate.begin_writes(), "no write starts after the answer");
            // The worker can report the stop before it drops `ApiCallCompletion`.
            wait_until_drained(&ABANDONED).await;
        }
    }

    #[tokio::test]
    async fn a_dropped_call_starts_no_file_write() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let gate = Arc::new(WriteGate::default());
        let cancellation = call_cancellation();
        let worker_flag = Arc::clone(&cancellation);
        let call = ApiCall {
            tool: "fix_apply",
            timeout: Duration::from_secs(600),
            request: None,
            cancellation: Arc::clone(&cancellation),
            write_gate: Some(Arc::clone(&gate)),
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };
        let running = run_api_call(call, move || Ok(observe_flag(&worker_flag)));

        assert!(
            tokio::time::timeout(Duration::from_millis(20), running)
                .await
                .is_err(),
            "the outer timeout drops the call"
        );

        assert!(cancellation.load(Ordering::SeqCst));
        assert!(!gate.begin_writes());
        wait_until_drained(&ABANDONED).await;
    }

    #[tokio::test]
    async fn a_cancelled_request_stops_the_typed_call() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let request = CancellationToken::new();
        let call = ApiCall {
            tool: "check_health",
            timeout: Duration::from_secs(600),
            request: Some(request.clone()),
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };
        let canceller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            request.cancel();
        });

        let (result, seen) = run_observed_call(call).await;
        canceller.await.expect("the canceller ends");

        let err = result.expect_err("cancellation should be a structured error");
        assert_eq!(err.exit_code, 2);
        assert_eq!(err.code.as_deref(), Some("FALLOW_MCP_CANCELLED"));
        assert_eq!(err.context.as_deref(), Some("check_health"));
        assert!(
            seen,
            "the request cancellation must reach the analysis token"
        );
        wait_until_drained(&ABANDONED).await;
    }

    #[tokio::test]
    async fn a_typed_call_that_finishes_in_time_is_not_cancelled() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let cancellation = call_cancellation();
        let call = ApiCall {
            tool: "project_info",
            timeout: Duration::from_secs(600),
            request: Some(CancellationToken::new()),
            cancellation: Arc::clone(&cancellation),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };

        let result = run_api_call(call, || Ok::<_, ProgrammaticError>(7))
            .await
            .expect("the call ends");

        assert_eq!(result.expect("the call succeeds"), 7);
        assert!(!cancellation.load(Ordering::SeqCst));
        assert!(!ABANDONED.saturated());
    }

    #[tokio::test]
    async fn a_direct_call_is_refused_when_the_queue_is_full() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let (state, completion) = ABANDONED.start();
        state.abandon();
        assert!(ABANDONED.saturated());

        let ran = Arc::new(AtomicBool::new(false));
        let worker_ran = Arc::clone(&ran);
        let call = ApiCall {
            tool: "analyze",
            timeout: Duration::from_secs(60),
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };

        let result = run_api_call(call, move || {
            worker_ran.store(true, Ordering::SeqCst);
            Ok::<_, ProgrammaticError>(1)
        })
        .await
        .expect("queue saturation returns a structured tool error");

        let err = result.expect_err("saturated queue must refuse the direct call");
        assert_eq!(err.exit_code, 2);
        assert_eq!(err.code.as_deref(), Some(QUEUE_FULL_CODE));
        assert_eq!(err.message, QUEUE_FULL_MESSAGE);
        assert_eq!(err.context.as_deref(), Some("analyze"));
        assert!(
            !ran.load(Ordering::SeqCst),
            "a refused direct call must not start its worker"
        );

        drop(completion);
        assert!(!ABANDONED.saturated());

        let retry_call = ApiCall {
            tool: "analyze",
            timeout: Duration::from_secs(60),
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::new(Semaphore::new(4)),
        };
        let retry = run_api_call(retry_call, || Ok::<_, ProgrammaticError>(42))
            .await
            .expect("retry completes");
        assert_eq!(retry.expect("retry succeeds once drained"), 42);
    }

    #[tokio::test]
    async fn direct_calls_respect_the_shared_concurrency_limit() {
        static ABANDONED: AbandonedApiCalls = AbandonedApiCalls::new();
        let concurrency = Arc::new(Semaphore::new(1));
        let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let peak = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let active_first = Arc::clone(&active);
        let peak_first = Arc::clone(&peak);
        let first_call = ApiCall {
            tool: "analyze",
            timeout: Duration::from_secs(60),
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::clone(&concurrency),
        };
        let first = tokio::spawn(async move {
            run_api_call(first_call, move || {
                let current = active_first.fetch_add(1, Ordering::SeqCst) + 1;
                peak_first.fetch_max(current, Ordering::SeqCst);
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                active_first.fetch_sub(1, Ordering::SeqCst);
                Ok::<_, ProgrammaticError>(1)
            })
            .await
        });

        tokio::task::spawn_blocking(move || entered_rx.recv().expect("first worker entered"))
            .await
            .expect("join entered");

        // While the sole permit is held, a call with a short timeout fails
        // before spawning its worker.
        let timed_out_ran = Arc::new(AtomicBool::new(false));
        let timed_out_flag = Arc::clone(&timed_out_ran);
        let impatient = ApiCall {
            tool: "health",
            timeout: Duration::from_millis(50),
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::clone(&concurrency),
        };
        let err = run_api_call(impatient, move || {
            timed_out_flag.store(true, Ordering::SeqCst);
            Ok::<_, ProgrammaticError>(0)
        })
        .await
        .expect("timeout returns structured error")
        .expect_err("must time out while permit is held");
        assert_eq!(err.code.as_deref(), Some("FALLOW_MCP_API_TIMEOUT"));
        assert!(!timed_out_ran.load(Ordering::SeqCst));

        // A patient second call waits for the permit and runs after the first finishes.
        let active_second = Arc::clone(&active);
        let peak_second = Arc::clone(&peak);
        let second_call = ApiCall {
            tool: "analyze",
            timeout: Duration::from_secs(60),
            request: None,
            cancellation: call_cancellation(),
            write_gate: None,
            abandoned: &ABANDONED,
            concurrency: Arc::clone(&concurrency),
        };
        let second = tokio::spawn(async move {
            run_api_call(second_call, move || {
                let current = active_second.fetch_add(1, Ordering::SeqCst) + 1;
                peak_second.fetch_max(current, Ordering::SeqCst);
                active_second.fetch_sub(1, Ordering::SeqCst);
                Ok::<_, ProgrammaticError>(2)
            })
            .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        let _ = release_tx.send(());

        assert_eq!(first.await.unwrap().unwrap().unwrap(), 1);
        assert_eq!(second.await.unwrap().unwrap().unwrap(), 2);
        assert_eq!(peak.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn workspace_patterns_split_on_commas_like_the_cli() {
        assert_eq!(
            workspace_patterns_from_param(Some("web,admin")),
            Some(vec!["web".to_string(), "admin".to_string()])
        );
        assert_eq!(
            workspace_patterns_from_param(Some("apps/*, !apps/legacy")),
            Some(vec!["apps/*".to_string(), "!apps/legacy".to_string()])
        );
        assert_eq!(
            workspace_patterns_from_param(Some("web")),
            Some(vec!["web".to_string()])
        );
        assert_eq!(workspace_patterns_from_param(Some("")), None);
        assert_eq!(workspace_patterns_from_param(Some(",, ,")), None);
        assert_eq!(workspace_patterns_from_param(None), None);
    }

    /// #2368: the adapter maps both coverage variables and ignores empty
    /// values, as the CLI does. The lookup is injected, so no typed-route
    /// test in this binary can observe a mutated process environment; that
    /// the production reader passes the real environment through this mapping
    /// is covered end to end by
    /// `crates/mcp/tests/integration/typed_route_env_coverage.rs`.
    #[test]
    fn env_coverage_inputs_read_both_variables_and_ignore_empty_values() {
        let inputs = coverage_inputs_from(|name| match name {
            "FALLOW_COVERAGE" => Some(OsString::from("")),
            "FALLOW_COVERAGE_ROOT" => Some(OsString::from("/ci/workspace")),
            _ => None,
        });
        assert_eq!(
            inputs,
            CoverageInputs {
                coverage: None,
                coverage_root: Some(PathBuf::from("/ci/workspace")),
            }
        );

        let inputs = coverage_inputs_from(|name| {
            (name == "FALLOW_COVERAGE").then(|| OsString::from("artifacts/coverage-final.json"))
        });
        assert_eq!(
            inputs,
            CoverageInputs {
                coverage: Some(PathBuf::from("artifacts/coverage-final.json")),
                coverage_root: None,
            }
        );
    }

    #[test]
    fn env_changed_since_reads_a_non_empty_value_only() {
        let env = |pairs: &[(&str, &str)]| EnvSnapshot::from_pairs(pairs, None);
        assert_eq!(
            env_changed_since(&env(&[("FALLOW_CHANGED_SINCE", "origin/release")])),
            Some("origin/release".to_string())
        );
        assert_eq!(
            env_changed_since(&env(&[("FALLOW_CHANGED_SINCE", "")])),
            None
        );
        assert_eq!(env_changed_since(&env(&[])), None);
    }

    #[test]
    fn env_diff_file_reads_a_non_empty_value_only() {
        let env = |pairs: &[(&str, &str)]| EnvSnapshot::from_pairs(pairs, None);
        assert_eq!(
            env_diff_file(&env(&[("FALLOW_DIFF_FILE", "pr.diff")])),
            Some(PathBuf::from("pr.diff"))
        );
        assert_eq!(env_diff_file(&env(&[("FALLOW_DIFF_FILE", "")])), None);
        assert_eq!(env_diff_file(&env(&[])), None);
    }
}
