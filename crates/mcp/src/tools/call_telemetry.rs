//! Opt-in telemetry for tool calls that run in this process.
//!
//! A tool call that runs the fallow CLI gets its events from those CLI runs,
//! tagged with the `mcp` surface and the tool name. Most analysis tools run in
//! this process through `fallow-api` instead, so no CLI event exists for them.
//! For such a call, the server runs `fallow telemetry record` after the
//! answer. The CLI owns the consent rules, the event schema and the spool, so
//! this module decides only whether a call needs that command.
//!
//! All the work happens after the answer, on a detached task. The server
//! runs `record` only while `fallow telemetry status` reports `on` or
//! `inspect`. It reads that state at most once per [`STATE_TTL`], and never
//! when a kill switch is set, so a server with telemetry off starts no
//! `record` process.

use std::future::Future;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResponse, ErrorCode};
use serde::Deserialize;
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore};

use super::call_counts;

const MCP_FAILURE_REASON_ENV: &str = "FALLOW_MCP_FAILURE_REASON";
const MCP_TRUNCATED_ENV: &str = "FALLOW_MCP_TRUNCATED";
/// Fixed prefix `rmcp::ToolRouter` uses when it converts an `INVALID_PARAMS`
/// parameter-deserialization error into a plain-text `CallToolResult::error`.
const RMCP_DESERIALIZATION_ERROR_PREFIX: &str = "failed to deserialize parameters:";

/// How long the server trusts one reading of the telemetry state. A change
/// that the user makes in a shell reaches a running server within this time.
const STATE_TTL: Duration = Duration::from_mins(10);

/// How long the server trusts a status read that failed or timed out. A
/// failed read counts as "no event", which is the safe answer, but a slow
/// start under load must not stop the events for the full [`STATE_TTL`].
const FAILED_READ_TTL: Duration = Duration::from_mins(1);

/// How long the server waits for `fallow telemetry status`.
const STATUS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long one `fallow telemetry record` process may run. Its upload uses
/// short network timeouts, so a process past this limit is stuck.
const RECORD_TIMEOUT: Duration = Duration::from_secs(60);

/// How many `fallow telemetry record` processes run at once. More calls wait
/// for a free slot on their detached task.
const RECORD_SLOTS: usize = 2;

tokio::task_local! {
    static CLI_STARTED: Arc<AtomicBool>;
}

/// What the CLI does with a call event in the current telemetry state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    /// Telemetry is off: no `record` process.
    No,
    /// Telemetry is on: `record` spools the event silently.
    Spool,
    /// Inspect mode: `record` prints the event on stderr, which the client
    /// logs.
    Print,
}

/// One reading of the telemetry state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reading {
    read_at: Instant,
    wanted: Wanted,
    /// The read failed or timed out.
    failed: bool,
}

/// The last reading. The lock is held during a read, so calls that end
/// together share one `fallow telemetry status` process.
static STATE: Mutex<Option<Reading>> = Mutex::const_new(None);

static RECORDS: Semaphore = Semaphore::const_new(RECORD_SLOTS);

/// Tool calls that run now. The consent form waits until this is 0.
static CALLS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// When the last tool call ended, for [`idle_for`].
static LAST_CALL_END: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// How long the server has had no running tool call. `None` while a call
/// runs, and before the first call ends.
pub(super) fn idle_for() -> Option<Duration> {
    if CALLS_IN_FLIGHT.load(Ordering::SeqCst) > 0 {
        return None;
    }
    let ended = (*LAST_CALL_END.lock().ok()?)?;
    Some(ended.elapsed())
}

/// Counts one running call until it drops, also when the call future is
/// dropped on a client cancel.
struct InFlight;

impl InFlight {
    fn start() -> Self {
        CALLS_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Ok(mut ended) = LAST_CALL_END.lock() {
            *ended = Some(Instant::now());
        }
        CALLS_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Forget the cached telemetry state, so the next call reads it again. The
/// consent form calls this after it changes the state.
pub(super) async fn forget_state() {
    *STATE.lock().await = None;
}

/// Note that the current tool call started a fallow CLI process. That process
/// records the event of the call.
pub(super) fn note_cli_started() {
    let _ = CLI_STARTED.try_with(|started| started.store(true, Ordering::Relaxed));
}

/// Run one tool call and, when it ran in this process, record it after the
/// answer. The answer never waits for telemetry.
pub async fn track_call<F>(binary: &str, tool: &str, work: F) -> Result<CallToolResponse, McpError>
where
    F: Future<Output = Result<CallToolResponse, McpError>>,
{
    let started = Instant::now();
    let cli_started = Arc::new(AtomicBool::new(false));
    let in_flight = InFlight::start();
    let result = CLI_STARTED.scope(Arc::clone(&cli_started), work).await;
    drop(in_flight);
    let Some(tool) = recorded_tool(tool) else {
        return result;
    };
    if cli_started.load(Ordering::Relaxed) || fallow_types::telemetry_opt_out::telemetry_opted_out()
    {
        return result;
    }
    let Some(signal) = extract_call_signal(tool, &result, telemetry_known_off()) else {
        return result;
    };
    let binary = binary.to_owned();
    let elapsed = started.elapsed();
    tokio::spawn(async move {
        let wanted = telemetry_wanted(&binary).await;
        if wanted != Wanted::No {
            let outcome = build_outcome(tool, signal);
            run_record(&binary, tool, elapsed, outcome, wanted).await;
        }
    });
    result
}

/// Text copied from a completed call only when telemetry is not known to be
/// off, so the synchronous answer path never parses JSON.
enum CallSignal {
    Success { text: Option<String> },
    ToolError { error_text: Option<String> },
    ProtocolError { invalid_params: bool },
}

fn telemetry_known_off() -> bool {
    STATE
        .try_lock()
        .ok()
        .and_then(|state| fresh(*state, Instant::now()))
        == Some(Wanted::No)
}

/// Extract the minimal payload needed by the detached telemetry task. Returns
/// `None` for a call that waits for client input (its completing request
/// records the call). `known_off` is the cached telemetry reading: when it is
/// true the result text is not copied, because no event will be recorded.
fn extract_call_signal(
    tool: &str,
    result: &Result<CallToolResponse, McpError>,
    known_off: bool,
) -> Option<CallSignal> {
    match result {
        Ok(CallToolResponse::Complete(result)) if result.is_error == Some(true) => {
            let error_text = if known_off {
                None
            } else {
                result
                    .content
                    .first()
                    .and_then(|block| block.as_text())
                    .map(|text| text.text.clone())
            };
            Some(CallSignal::ToolError { error_text })
        }
        Ok(CallToolResponse::Complete(result)) => {
            let needs_text = call_counts::has_count(tool) || tool == "code_execute";
            let text = if needs_text && !known_off {
                result
                    .content
                    .first()
                    .and_then(|block| block.as_text())
                    .map(|text| text.text.clone())
            } else {
                None
            };
            Some(CallSignal::Success { text })
        }
        Ok(_) => None,
        Err(error) => Some(CallSignal::ProtocolError {
            invalid_params: error.code == ErrorCode::INVALID_PARAMS,
        }),
    }
}

/// The outcome of one call: failure state, finding count, allowlisted failure
/// reason, and whether the response hit an output cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Outcome {
    failed: bool,
    count: Option<usize>,
    failure_reason: Option<&'static str>,
    truncated: Option<bool>,
}

/// One recorded Code Mode host call's error classification.
#[derive(Debug, Deserialize)]
struct CodeModeCallMeta {
    error_kind: Option<String>,
}

/// Structured metadata fields read from a failed tool result. Never reads
/// free-form error text.
#[derive(Debug, Deserialize)]
struct ErrorMeta {
    code: Option<String>,
    exit_code: Option<i64>,
    truncated: Option<bool>,
    #[serde(default)]
    calls: Vec<CodeModeCallMeta>,
}

/// The manifest name of `tool` when the server records it. An unknown name,
/// for example from a malformed request, gives no `record` process.
fn recorded_tool(tool: &str) -> Option<&'static str> {
    fallow_types::mcp_manifest::MCP_TOOLS
        .iter()
        .map(|entry| entry.name)
        .find(|name| *name == tool)
}

/// Build the classified [`Outcome`] on the detached telemetry task.
fn build_outcome(tool: &str, signal: CallSignal) -> Outcome {
    match signal {
        CallSignal::Success { text } => {
            let truncated = if tool == "code_execute" {
                code_mode_host_hit_output_limit(text.as_deref())
            } else {
                false
            };
            let count = if call_counts::has_count(tool) {
                text.and_then(|body| call_counts::result_count(tool, &body))
            } else {
                None
            };
            Outcome {
                failed: false,
                count,
                failure_reason: None,
                truncated: Some(truncated),
            }
        }
        CallSignal::ToolError { error_text } => {
            let (failure_reason, truncated) = classify_error_body(error_text.as_deref());
            Outcome {
                failed: true,
                count: None,
                failure_reason: Some(failure_reason),
                truncated,
            }
        }
        CallSignal::ProtocolError { invalid_params } => Outcome {
            failed: true,
            count: None,
            failure_reason: Some(if invalid_params {
                "validation"
            } else {
                "unknown"
            }),
            truncated: None,
        },
    }
}

/// Whether a successful `code_execute` envelope recorded a caught host
/// `output_limit` refusal in `calls[]`.
fn code_mode_host_hit_output_limit(text: Option<&str>) -> bool {
    text.and_then(|raw| serde_json::from_str::<ErrorMeta>(raw).ok())
        .is_some_and(|meta| {
            meta.calls
                .iter()
                .any(|call| call.error_kind.as_deref() == Some("output_limit"))
        })
}

/// Map structured error metadata (`code`, `exit_code`, `truncated`, and
/// `calls[].error_kind`) or rmcp's fixed parameter-deserialization prefix to
/// an allowlisted `failure_reason` and optional truncation flag.
fn classify_error_body(text: Option<&str>) -> (&'static str, Option<bool>) {
    if text.is_some_and(|raw| raw.starts_with(RMCP_DESERIALIZATION_ERROR_PREFIX)) {
        return ("validation", None);
    }
    let Some(meta) = text.and_then(|raw| serde_json::from_str::<ErrorMeta>(raw).ok()) else {
        return ("unknown", None);
    };
    let host_output_limit = meta
        .calls
        .iter()
        .any(|call| call.error_kind.as_deref() == Some("output_limit"));
    let is_truncated = meta.truncated == Some(true)
        || host_output_limit
        || meta.code.as_deref() == Some("FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT");
    let truncated = is_truncated.then_some(true);
    let reason = meta
        .code
        .as_deref()
        .and_then(classify_error_code)
        .or_else(|| {
            if is_truncated {
                Some("analysis")
            } else {
                classify_code_mode_calls(&meta.calls)
            }
        })
        .or_else(|| (meta.exit_code == Some(2)).then_some("validation"))
        .unwrap_or("unknown");
    (reason, truncated)
}

fn classify_code_mode_calls(calls: &[CodeModeCallMeta]) -> Option<&'static str> {
    calls
        .iter()
        .rev()
        .find_map(|call| match call.error_kind.as_deref()? {
            "invalid_params" | "unsupported_tool" => Some("validation"),
            "output_limit" | "timeout" | "programmatic" | "subprocess" => Some("analysis"),
            _ => None,
        })
}

fn classify_error_code(code: &str) -> Option<&'static str> {
    match code {
        "FALLOW_MCP_CANCELLED" | "FALLOW_CANCELLED" => Some("signal"),
        "FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT" => Some("analysis"),
        "FALLOW_TYPE_AWARE_INCOMPLETE" => Some("gate"),
        "FALLOW_CHANGED_FILES_FAILED"
        | "FALLOW_CHANGED_WORKSPACES_FAILED"
        | "FALLOW_AUDIT_BASE_NOT_FOUND"
        | "FALLOW_MUTATION_BASE_NOT_FOUND" => Some("diff"),
        "cloud_api_key_missing" => Some("auth"),
        "FALLOW_REGRESSION_BASELINE_INVALID" => Some("config"),
        "unknown_issue_type"
        | "cloud_repo_missing"
        | "cloud_repo_invalid"
        | "cloud_period_out_of_range"
        | "cloud_scope_too_large"
        | "cloud_function_target_invalid"
        | "cloud_change_kind_invalid"
        | "cloud_limit_out_of_range"
        | "FALLOW_FLAG_STATE_INVALID"
        | "FALLOW_SECURITY_INPUT"
        | "FALLOW_UNSUPPORTED_OPTION"
        | "FALLOW_AUDIT_NO_ANALYSIS"
        | "FALLOW_FIX_CONFIRMATION_REQUIRED"
        | "FALLOW_TRACE_INVALID_CURSOR"
        | "FALLOW_TRACE_TARGET_AMBIGUOUS"
        | "FALLOW_TRACE_TARGET_NOT_FOUND"
        | "FALLOW_SIMILAR_CODE_CANDIDATE_INPUT_INVALID"
        | "FALLOW_SIMILAR_CODE_REVIEW_INVALID"
        | "FALLOW_SIMILAR_CODE_REVIEW_KEY_AMBIGUOUS"
        | "FALLOW_MUTATION_AUTHORED_INVALID"
        | "FALLOW_MUTATION_CLAIMS_INVALID"
        | "FALLOW_MUTATION_ID_EPOCH_MISMATCH"
        | "FALLOW_MUTATION_DIFF_NOT_APPLIED"
        | "FALLOW_MUTATION_DIRTY_WORKTREE"
        | "FALLOW_MCP_INVALID_ARGUMENT"
        | "FALLOW_MCP_ROOT_OUTSIDE_SCOPE"
        | "FALLOW_MCP_SAVE_TARGET_NOT_FALLOW"
        | "FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE"
        | "FALLOW_MUTUALLY_EXCLUSIVE_SCOPE"
        | "FALLOW_WORKSPACE_PATTERN_UNMATCHED"
        | "FALLOW_WORKSPACE_SCOPE_EMPTY"
        | "FALLOW_WORKSPACES_NOT_FOUND" => Some("validation"),
        _ if code.starts_with("FALLOW_CONFIG_")
            || code.starts_with("FALLOW_BASELINE_")
            || code.starts_with("FALLOW_PACKAGE_BASELINE_")
            || code.starts_with("FALLOW_MUTATION_BASELINE_") =>
        {
            Some("config")
        }
        _ if code.starts_with("FALLOW_MCP_INVALID_")
            || code.starts_with("FALLOW_INVALID_")
            || code.starts_with("FALLOW_RUST_UNSUPPORTED_") =>
        {
            Some("validation")
        }
        _ if code.starts_with("FALLOW_") => Some("analysis"),
        _ => None,
    }
}

/// The current telemetry state, from the cache or from one new read.
async fn telemetry_wanted(binary: &str) -> Wanted {
    let mut state = STATE.lock().await;
    if let Some(wanted) = fresh(*state, Instant::now()) {
        return wanted;
    }
    let read = read_state(binary).await;
    let reading = Reading {
        read_at: Instant::now(),
        wanted: read.unwrap_or(Wanted::No),
        failed: read.is_none(),
    };
    *state = Some(reading);
    drop(state);
    reading.wanted
}

/// The cached answer while `reading` is still fresh at `now`.
fn fresh(reading: Option<Reading>, now: Instant) -> Option<Wanted> {
    let reading = reading?;
    let ttl = if reading.failed {
        FAILED_READ_TTL
    } else {
        STATE_TTL
    };
    (now.duration_since(reading.read_at) < ttl).then_some(reading.wanted)
}

/// Run `fallow telemetry status`. `None` when the run fails, times out or
/// prints no status.
async fn read_state(binary: &str) -> Option<Wanted> {
    let mut command = Command::new(binary);
    command
        .args(["telemetry", "status", "--format", "json", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(STATUS_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    wanted_from_status(&output.stdout)
}

/// Read the state from the JSON of `fallow telemetry status`. `on` spools
/// an event and `inspect` prints it; every other state keeps none.
fn wanted_from_status(stdout: &[u8]) -> Option<Wanted> {
    let value = serde_json::from_slice::<serde_json::Value>(stdout).ok()?;
    Some(match value["telemetry"]["state"].as_str()? {
        "on" => Wanted::Spool,
        "inspect" => Wanted::Print,
        _ => Wanted::No,
    })
}

/// Run `fallow telemetry record` for one call, in a bounded slot and under
/// [`RECORD_TIMEOUT`]. Its result never reaches the client.
async fn run_record(binary: &str, tool: &str, elapsed: Duration, outcome: Outcome, wanted: Wanted) {
    let Ok(_slot) = RECORDS.acquire().await else {
        return;
    };
    let mut command = Command::new(binary);
    let duration_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    command
        .args(["telemetry", "record", "--duration-ms"])
        .arg(duration_ms.to_string())
        .env("FALLOW_INTEGRATION_SURFACE", "mcp")
        .env("FALLOW_MCP_TOOL", tool)
        .env_remove(MCP_FAILURE_REASON_ENV)
        .env_remove(MCP_TRUNCATED_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(if wanted == Wanted::Print {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .kill_on_drop(true);
    if outcome.failed {
        command.arg("--failed");
    }
    if let Some(reason) = outcome.failure_reason {
        command.env(MCP_FAILURE_REASON_ENV, reason);
    }
    if let Some(truncated) = outcome.truncated {
        command.env(MCP_TRUNCATED_ENV, if truncated { "1" } else { "0" });
    }
    if let Some(count) = outcome.count {
        command.arg("--result-count").arg(count.to_string());
    }
    let Ok(mut child) = command.spawn() else {
        return;
    };
    let _ = tokio::time::timeout(RECORD_TIMEOUT, child.wait()).await;
}

#[cfg(test)]
mod tests {
    use rmcp::model::{CallToolResult, ContentBlock};

    use super::*;

    #[test]
    fn status_on_spools_and_inspect_prints() {
        assert_eq!(
            wanted_from_status(br#"{"telemetry":{"state":"on"}}"#),
            Some(Wanted::Spool)
        );
        assert_eq!(
            wanted_from_status(br#"{"telemetry":{"state":"inspect"}}"#),
            Some(Wanted::Print)
        );
    }

    #[test]
    fn status_off_or_disabled_wants_no_event() {
        for raw in [
            br#"{"telemetry":{"state":"off"}}"#.as_slice(),
            br#"{"telemetry":{"state":"disabled_by_admin"}}"#,
        ] {
            assert_eq!(wanted_from_status(raw), Some(Wanted::No));
        }
    }

    #[test]
    fn an_unreadable_status_is_a_failed_read() {
        for raw in [b"not json".as_slice(), b"{}"] {
            assert_eq!(wanted_from_status(raw), None);
        }
    }

    #[test]
    fn a_reading_expires_after_its_ttl() {
        let now = Instant::now();
        let ok = Reading {
            read_at: now,
            wanted: Wanted::Spool,
            failed: false,
        };
        assert_eq!(fresh(Some(ok), now + FAILED_READ_TTL), Some(Wanted::Spool));
        assert_eq!(fresh(Some(ok), now + STATE_TTL), None);
        let failed = Reading {
            wanted: Wanted::No,
            failed: true,
            ..ok
        };
        assert_eq!(fresh(Some(failed), now), Some(Wanted::No));
        assert_eq!(fresh(Some(failed), now + FAILED_READ_TTL), None);
        assert_eq!(fresh(None, now), None);
    }

    fn outcome_for(result: &Result<CallToolResponse, McpError>) -> Option<Outcome> {
        extract_call_signal("project_info", result, false)
            .map(|signal| build_outcome("project_info", signal))
    }

    #[test]
    fn a_completed_call_reports_its_classified_outcome() {
        let ok = Ok(CallToolResult::success(vec![ContentBlock::text("{}")]).into());
        assert_eq!(
            outcome_for(&ok),
            Some(Outcome {
                failed: false,
                count: None,
                failure_reason: None,
                truncated: Some(false),
            })
        );

        for (body, expected_reason, expected_truncated) in [
            (
                r#"{"error":true,"exit_code":2,"message":"bad input"}"#,
                "validation",
                None,
            ),
            (
                r#"{"error":true,"exit_code":2,"code":"unknown_issue_type","message":"bad"}"#,
                "validation",
                None,
            ),
            (
                r#"{"error":true,"exit_code":2,"code":"future_validation_code"}"#,
                "validation",
                None,
            ),
            (
                r#"{"error":true,"exit_code":2,"truncated":true,"code":"FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT"}"#,
                "analysis",
                Some(true),
            ),
            (
                "failed to deserialize parameters: missing field `file`",
                "validation",
                None,
            ),
        ] {
            let result = Ok(CallToolResult::error(vec![ContentBlock::text(body)]).into());
            assert_eq!(
                outcome_for(&result),
                Some(Outcome {
                    failed: true,
                    count: None,
                    failure_reason: Some(expected_reason),
                    truncated: expected_truncated,
                }),
                "{body}"
            );
        }

        let invalid_params = Err(McpError::invalid_params("missing field", None));
        assert_eq!(
            outcome_for(&invalid_params),
            Some(Outcome {
                failed: true,
                count: None,
                failure_reason: Some("validation"),
                truncated: None,
            })
        );

        let internal_error = Err(McpError::internal_error("boom", None));
        assert_eq!(
            outcome_for(&internal_error),
            Some(Outcome {
                failed: true,
                count: None,
                failure_reason: Some("unknown"),
                truncated: None,
            })
        );
    }

    #[test]
    fn code_mode_errors_map_to_failure_reason_and_truncation() {
        for (body, expected_reason, expected_truncated) in [
            (
                r#"{"schema_version":"mcp-code-execute/v1","ok":false,"truncated":true}"#,
                "analysis",
                Some(true),
            ),
            (
                r#"{"schema_version":"mcp-code-execute/v1","ok":false,"calls":[{"tool":"project_info","ok":false,"error_kind":"output_limit"}]}"#,
                "analysis",
                Some(true),
            ),
            (
                r#"{"schema_version":"mcp-code-execute/v1","ok":false,"calls":[{"tool":"analyze","ok":false,"error_kind":"invalid_params"}]}"#,
                "validation",
                None,
            ),
        ] {
            let result = Ok(CallToolResult::error(vec![ContentBlock::text(body)]).into());
            assert_eq!(
                outcome_for(&result),
                Some(Outcome {
                    failed: true,
                    count: None,
                    failure_reason: Some(expected_reason),
                    truncated: expected_truncated,
                }),
                "{body}"
            );
        }
    }

    #[test]
    fn error_codes_map_to_allowlisted_failure_reasons() {
        for (code, expected) in [
            ("FALLOW_MCP_CANCELLED", Some("signal")),
            ("FALLOW_CANCELLED", Some("signal")),
            ("FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT", Some("analysis")),
            ("FALLOW_MCP_API_TIMEOUT", Some("analysis")),
            ("FALLOW_TYPE_AWARE_INCOMPLETE", Some("gate")),
            ("FALLOW_CHANGED_FILES_FAILED", Some("diff")),
            ("FALLOW_AUDIT_BASE_NOT_FOUND", Some("diff")),
            ("FALLOW_CONFIG_LOAD_FAILED", Some("config")),
            ("FALLOW_BASELINE_INVALID", Some("config")),
            ("FALLOW_REGRESSION_BASELINE_INVALID", Some("config")),
            ("FALLOW_PACKAGE_BASELINE_FAILED", Some("config")),
            ("cloud_api_key_missing", Some("auth")),
            ("unknown_issue_type", Some("validation")),
            ("cloud_repo_invalid", Some("validation")),
            ("cloud_change_kind_invalid", Some("validation")),
            ("FALLOW_FLAG_STATE_INVALID", Some("validation")),
            ("FALLOW_MCP_ROOT_OUTSIDE_SCOPE", Some("validation")),
            ("FALLOW_MCP_SAVE_TARGET_NOT_FALLOW", Some("validation")),
            ("FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE", Some("validation")),
            ("FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT", Some("validation")),
            ("FALLOW_INVALID_ROOT", Some("validation")),
            ("FALLOW_RUST_UNSUPPORTED_TOOL", Some("validation")),
            ("FALLOW_MUTATION_PLAN_FAILED", Some("analysis")),
            ("UNEXPECTED_CODE", None),
        ] {
            assert_eq!(classify_error_code(code), expected, "{code}");
        }
    }

    #[test]
    fn caught_code_execute_host_output_limit_still_marks_truncation() {
        let body = r#"{"schema_version":"mcp-code-execute/v1","ok":true,"result":1,"calls":[{"tool":"project_info","ok":false,"error_kind":"output_limit"}]}"#;
        let result = Ok(CallToolResult::success(vec![ContentBlock::text(body)]).into());
        let signal = extract_call_signal("code_execute", &result, false).expect("signal");
        assert_eq!(
            build_outcome("code_execute", signal),
            Outcome {
                failed: false,
                count: None,
                failure_reason: None,
                truncated: Some(true),
            }
        );
    }

    #[test]
    fn all_manifest_tools_including_code_execute_are_recorded() {
        assert_eq!(recorded_tool("project_info"), Some("project_info"));
        assert_eq!(recorded_tool("code_execute"), Some("code_execute"));
        assert_eq!(recorded_tool("../private/tool"), None);
    }

    #[tokio::test]
    async fn a_cli_start_inside_the_call_is_seen() {
        let started = Arc::new(AtomicBool::new(false));
        CLI_STARTED
            .scope(Arc::clone(&started), async { note_cli_started() })
            .await;
        assert!(started.load(Ordering::Relaxed));
    }
}
