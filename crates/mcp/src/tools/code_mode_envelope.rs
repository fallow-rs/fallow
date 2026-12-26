//! The limits of a Code Mode snippet run and the error envelope of a run
//! that fails.

use std::path::Path;

use fallow_output::wire::REPORT_PROTOCOL_VERSION;
use serde_json::json;

use crate::params::CodeExecuteParams;

use super::code_mode_rust::{is_rust_root, rust_root_envelope};
use super::{
    CodeModeCall, DEFAULT_MAX_OUTPUT_BYTES, DEFAULT_TIMEOUT_MS, MAX_CODE_BYTES, MAX_ERROR_BYTES,
    MAX_HOST_CALLS, MAX_OUTPUT_BYTES, MAX_RECORDED_CALLS, MAX_REJECTED_HOST_CALLS, MAX_TIMEOUT_MS,
    clamp_utf8,
};

/// The `kind` of the response.
const KIND: &str = "code-execute";

/// The version of the response fields. A breaking change increments it.
const SCHEMA_VERSION: u32 = 1;

/// The limits of one snippet run, from its params.
pub(super) struct SnippetLimits {
    pub(super) timeout_ms: u64,
    pub(super) max_output_bytes: usize,
    /// The `limits` block of the response envelope.
    pub(super) envelope: serde_json::Value,
    /// The byte cap of the `error` string of the response envelope.
    pub(super) error_bytes: usize,
}

/// Lowest output byte cap honored from [`super::super::MAX_OUTPUT_BYTES_ENV`].
const MIN_OUTPUT_BYTES: usize = 1_024;

/// Resolve a snippet's output byte cap from an optional per-call parameter and
/// `FALLOW_MCP_MAX_OUTPUT_BYTES`. When the environment variable sets a valid
/// limit, it becomes both the default and the upper bound (clamped to
/// `1024..=MAX_OUTPUT_BYTES`). When unset, the default is
/// `DEFAULT_MAX_OUTPUT_BYTES` and an explicit parameter may raise it up to
/// `MAX_OUTPUT_BYTES`.
fn resolve_max_output_bytes(requested: Option<usize>, env_value: Option<&str>) -> usize {
    let env_cap = env_value
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|bytes| *bytes > 0)
        .map(|bytes| bytes.clamp(MIN_OUTPUT_BYTES, MAX_OUTPUT_BYTES));
    match (requested, env_cap) {
        (Some(req), Some(cap)) => req.min(cap),
        (Some(req), None) => req.min(MAX_OUTPUT_BYTES),
        (None, Some(cap)) => cap,
        (None, None) => DEFAULT_MAX_OUTPUT_BYTES,
    }
}

impl SnippetLimits {
    pub(super) fn new(params: &CodeExecuteParams) -> Self {
        let timeout_ms = params
            .timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        let env_value = std::env::var(super::super::MAX_OUTPUT_BYTES_ENV).ok();
        let max_output_bytes =
            resolve_max_output_bytes(params.max_output_bytes, env_value.as_deref());
        Self {
            timeout_ms,
            max_output_bytes,
            envelope: code_mode_limits(timeout_ms, max_output_bytes),
            error_bytes: max_output_bytes.max(MAX_ERROR_BYTES),
        }
    }

    /// An error envelope with no host calls.
    pub(super) fn error(&self, error: &str) -> String {
        error_envelope(error, &[], 0, &self.envelope, self.error_bytes)
    }
}

/// Refuse a snippet that must not start: an empty or oversized snippet, or a
/// snippet on a Rust root.
pub(super) fn refuse_before_run(
    params: &CodeExecuteParams,
    limits: &SnippetLimits,
    cwd: &Path,
) -> Result<(), String> {
    if params.code.trim().is_empty() {
        return Err(limits.error("code mode snippet must not be empty"));
    }
    if params.code.len() > MAX_CODE_BYTES {
        return Err(limits.error(&format!(
            "code mode snippet exceeded {MAX_CODE_BYTES} bytes"
        )));
    }
    if is_rust_root(params.root.as_deref(), cwd) {
        return Err(rust_root_envelope(&limits.envelope, limits.error_bytes));
    }
    Ok(())
}

/// Render the dropped-entry count only when the trace actually overflowed, so
/// an ordinary response keeps the shape its consumers already parse.
fn omitted_field(calls_omitted: usize) -> Option<usize> {
    (calls_omitted > 0).then_some(calls_omitted)
}

/// Add the header fields that each Fallow report has to `fields`.
pub(super) fn response_envelope(mut fields: serde_json::Value) -> serde_json::Value {
    fields["kind"] = json!(KIND);
    fields["protocol_version"] = json!(REPORT_PROTOCOL_VERSION);
    fields["schema_version"] = json!(SCHEMA_VERSION);
    fields
}

/// Check the header fields of a response.
#[cfg(test)]
pub(super) fn assert_header(response: &serde_json::Value) {
    assert_eq!(response["kind"], "code-execute");
    assert_eq!(response["protocol_version"], 1);
    assert_eq!(response["schema_version"], 1);
}

/// Insert `calls_omitted` into a response envelope only when calls were
/// actually omitted, matching the documented response shape.
pub(super) fn with_calls_omitted(
    mut envelope: serde_json::Value,
    calls_omitted: usize,
) -> serde_json::Value {
    if let Some(count) = omitted_field(calls_omitted)
        && let Some(fields) = envelope.as_object_mut()
    {
        fields.insert("calls_omitted".to_string(), json!(count));
    }
    envelope
}

/// Build a truncated result envelope when the snippet return value exceeds
/// `max_output_bytes`.
pub(super) fn truncated_result_envelope(
    result_json: &str,
    max_output_bytes: usize,
    result_preview: &str,
    calls: &[CodeModeCall],
    calls_omitted: usize,
    limits: &serde_json::Value,
) -> String {
    with_calls_omitted(
        response_envelope(json!({
            "ok": false,
            "error": format!(
                "code mode result exceeded {max_output_bytes} bytes ({} returned); \
                 return a smaller projection",
                result_json.len()
            ),
            "truncated": true,
            "result_bytes": result_json.len(),
            "result_preview": result_preview,
            "calls": calls,
            "limits": limits
        })),
        calls_omitted,
    )
    .to_string()
}

/// Build a failed code-mode response, clamping `error` so a thrown message
/// cannot push megabytes into the calling agent's context the way an oversized
/// result would. The `truncated` and `error_bytes` fields appear only when the
/// clamp actually fired, so an ordinary failure keeps its existing shape.
pub(super) fn error_envelope(
    error: &str,
    calls: &[CodeModeCall],
    calls_omitted: usize,
    limits: &serde_json::Value,
    max_error_bytes: usize,
) -> String {
    let mut envelope = with_calls_omitted(
        response_envelope(json!({
            "ok": false,
            "error": clamp_utf8(error, max_error_bytes),
            "calls": calls,
            "limits": limits
        })),
        calls_omitted,
    );
    if error.len() > max_error_bytes
        && let Some(fields) = envelope.as_object_mut()
    {
        fields.insert("truncated".to_string(), json!(true));
        fields.insert("error_bytes".to_string(), json!(error.len()));
    }
    envelope.to_string()
}

/// Build the `limits` JSON block echoed on every code-mode response.
fn code_mode_limits(timeout_ms: u64, max_output_bytes: usize) -> serde_json::Value {
    json!({
        "timeout_ms": timeout_ms,
        "max_output_bytes": max_output_bytes,
        "max_host_calls": MAX_HOST_CALLS,
        "max_rejected_host_calls": MAX_REJECTED_HOST_CALLS,
        "max_recorded_calls": MAX_RECORDED_CALLS
    })
}

/// Whether a failed host call was refused before any analysis ran. Such a
/// call spends no time and produces no output, so a snippet that mistypes a
/// tool name or passes malformed params keeps its full analysis budget.
pub(super) fn rejected_before_dispatch(error_kind: &str) -> bool {
    matches!(error_kind, "unsupported_tool" | "invalid_params")
}

pub(super) fn classify_host_error(message: &str) -> &'static str {
    if message.contains("does not expose fix tools")
        || message.contains("unsupported code mode fallow tool")
        || message.contains("was removed in v4.")
        || message.contains("standalone MCP similar_code")
        || message.contains("mutation testing is not exposed through Code Mode")
        || message.contains("Code Mode has no Rust route")
        || message.contains(crate::scope::DISABLED_BY_CONFIGURATION)
    {
        return "unsupported_tool";
    }
    if message.contains("timed out") {
        return "timeout";
    }
    if message.contains("host output exceeded") || message.contains("output byte counter") {
        return "output_limit";
    }
    if message.contains("invalid params JSON")
        || message.contains("params must be an object")
        || message.contains("invalid tool params")
    {
        return "invalid_params";
    }
    if serde_json::from_str::<serde_json::Value>(message).is_ok_and(|error| {
        error.get("error").and_then(serde_json::Value::as_bool) == Some(true)
            && error.get("code").is_some_and(serde_json::Value::is_string)
    }) {
        return "programmatic";
    }
    "subprocess"
}

/// Parameters that make a host call write a baseline, regression baseline or
/// snapshot file, and whether an empty string still writes one. An empty
/// baseline path passes no flag to the CLI. An empty snapshot path writes a
/// snapshot at the default location.
const FILE_WRITE_PARAMS: [(&str, bool); 3] = [
    ("save_baseline", false),
    ("save_regression_baseline", false),
    ("save_snapshot", true),
];

/// Refuse a host call that asks for a file write.
///
/// `code_execute` declares a read-only hint, so a host can run it with no
/// approval prompt. A call inside it must therefore not write a file. The
/// standalone tools declare the write, and the error names the tool to call.
pub(super) fn reject_file_write_params(
    tool: super::code_mode_tools::CodeModeTool,
    params: &serde_json::Value,
) -> Result<(), String> {
    let Some((param, _)) = FILE_WRITE_PARAMS.iter().find(|(param, empty_writes)| {
        params.get(*param).is_some_and(|value| match value {
            serde_json::Value::Null => false,
            serde_json::Value::String(path) => *empty_writes || !path.is_empty(),
            _ => true,
        })
    }) else {
        return Ok(());
    };
    Err(format!(
        "invalid tool params: code mode does not write files, and `{param}` writes one. \
         Call the standalone MCP {name} tool to write it.",
        name = tool.name()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_max_output_bytes_honors_env_and_explicit_params() {
        assert_eq!(
            resolve_max_output_bytes(None, None),
            DEFAULT_MAX_OUTPUT_BYTES
        );
        assert_eq!(resolve_max_output_bytes(Some(50_000), None), 50_000);
        assert_eq!(
            resolve_max_output_bytes(Some(MAX_OUTPUT_BYTES + 1), None),
            MAX_OUTPUT_BYTES
        );
        assert_eq!(
            resolve_max_output_bytes(None, Some("8000000")),
            MAX_OUTPUT_BYTES
        );
        assert_eq!(resolve_max_output_bytes(None, Some("2500000")), 2_500_000);
        assert_eq!(
            resolve_max_output_bytes(Some(1_500_000), Some("2500000")),
            1_500_000
        );
        assert_eq!(
            resolve_max_output_bytes(Some(2_000_000), Some("500000")),
            500_000
        );
        assert_eq!(
            resolve_max_output_bytes(None, Some("500")),
            MIN_OUTPUT_BYTES
        );
        assert_eq!(
            resolve_max_output_bytes(None, Some("invalid")),
            DEFAULT_MAX_OUTPUT_BYTES
        );
    }

    #[test]
    fn calls_omitted_key_is_omitted_when_zero_and_present_when_positive() {
        let zero = with_calls_omitted(response_envelope(json!({ "ok": true, "result": 42 })), 0);
        assert!(
            zero.as_object()
                .is_some_and(|obj| !obj.contains_key("calls_omitted")),
            "calls_omitted must be omitted rather than null: {zero}"
        );

        let err_zero: serde_json::Value =
            serde_json::from_str(&error_envelope("boom", &[], 0, &json!({}), 1024))
                .expect("valid error envelope");
        assert!(
            err_zero
                .as_object()
                .is_some_and(|obj| !obj.contains_key("calls_omitted")),
            "calls_omitted must be omitted on error envelopes too: {err_zero}"
        );

        let nonzero = with_calls_omitted(response_envelope(json!({ "ok": true, "result": 42 })), 3);
        assert_eq!(nonzero["calls_omitted"], 3);
    }

    #[test]
    fn nested_inspect_call_honors_its_own_max_output_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"demo","private":true,"main":"src/index.ts"}"#,
        )
        .expect("write package.json");
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("write index.ts");
        for idx in 0..12 {
            std::fs::write(
                root.join(format!("src/mod_{idx}.ts")),
                "import { a } from './index'; console.log(a);\n",
            )
            .expect("write mod");
        }

        let err = super::super::code_mode_tools::run_api_tool(
            super::super::code_mode_tools::CodeModeTool::GraphQuery,
            json!({
                "root": root.to_string_lossy(),
                "queries": [{ "op": "graph.modules" }],
                "max_output_bytes": 128
            }),
            None,
        )
        .expect_err("nested max_output_bytes must reject oversized response");
        assert_eq!(classify_host_error(&err), "output_limit", "{err}");
    }
}
