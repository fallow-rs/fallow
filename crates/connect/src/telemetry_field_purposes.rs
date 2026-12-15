//! The purpose of each telemetry event field and transport header, as
//! `fallow telemetry inspect` prints them.

use super::{INSTALL_HEADER, PARENT_RUN_HEADER};

pub(super) fn field_purposes() -> Vec<(&'static str, &'static str)> {
    let mut fields = telemetry_context_field_purposes();
    fields.extend(telemetry_analysis_field_purposes());
    fields.extend(telemetry_result_field_purposes());
    fields.extend(telemetry_run_field_purposes());
    fields
}

fn telemetry_context_field_purposes() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "workflow",
            "Prioritizes audit, dead-code, architecture, health, duplication, and integration workflows.",
        ),
        (
            "integration_surface",
            "Shows whether agents use CLI JSON, MCP, CI, editor, or programmatic surfaces.",
        ),
        (
            "invocation_context",
            "Separates human, CI, editor, and agent-driven use without storing detection evidence.",
        ),
        (
            "agent_source",
            "Identifies which agent integrations need compatibility work using a fixed allowlist.",
        ),
        (
            "duration_bucket_ms",
            "Finds slow workflow classes without recording exact timings.",
        ),
        (
            "exit_code_bucket",
            "Measures success, findings, and failure classes without raw errors.",
        ),
        (
            "failure_reason",
            "Groups failed workflows into a fixed privacy-safe allowlist; unknown stays unknown instead of parsing raw error text.",
        ),
        (
            "run_scope",
            "Classifies the run as full-project, changed-only, workspace-scoped, or file-scoped without storing names or refs.",
        ),
        (
            "config_shape",
            "Classifies config as default, custom config, custom rules, or plugins enabled without storing paths, rules, plugin names, or values.",
        ),
        (
            "output_destination",
            "Classifies the report sink as stdout, file, or CI comment without storing paths or URLs.",
        ),
    ]
}

fn telemetry_analysis_field_purposes() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "analysis_mode",
            "Classifies static, runtime-coverage, production-coverage, security, and fix workflows without storing raw command lines.",
        ),
        (
            "audit_mode",
            "Tells the audit entry points apart: gate, brief, walkthrough_guide, walkthrough, walkthrough_validate, or decision_surface. Never stores paths, flag values, or command lines.",
        ),
        (
            "file_count_bucket",
            "Coarse analyzed-file scale from counts already computed by the workflow; exact counts are never uploaded. On combined and audit workflows it keeps the largest bucket reported by sub-analyses.",
        ),
        (
            "function_count_bucket",
            "Coarse analyzed-function scale from counts already computed by the workflow; exact counts are never uploaded. Absent when a workflow has no cheap function count.",
        ),
        (
            "avg_fan_out_bucket",
            "Coarse average fan-out from an already-retained module graph, derived from existing module and edge counts only. Absent when the workflow has no retained graph.",
        ),
    ]
}

fn telemetry_result_field_purposes() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "findings_present",
            "Whether the analysis surfaced any findings, decoupled from the exit-code gate. On combined and audit workflows it is an OR across sub-analyses; per-analysis find-rate is answerable on the standalone dead_code, architecture, duplication, health, and security workflows.",
        ),
        (
            "result_count_bucket",
            "Coarse analysis result volume: 0, 1-9, 10-99, 100+, or unknown. Exact counts, paths, finding names, rule ids, and snippets are never sent.",
        ),
        (
            "report_truncated",
            "Whether a report/comment output path was truncated before delivery.",
        ),
        (
            "truncation_reason",
            "Why report/comment output was truncated: comment_limit, max_items, size_limit, or unknown.",
        ),
        (
            "cache_state",
            "Segments combined code-quality review durations into cold, warm, partial, or unknown cache states without uploading cache paths or raw counts.",
        ),
        (
            "mcp_operation",
            "The registered kind, action or view of the MCP tool.",
        ),
        (
            "mcp_tool",
            "Which MCP tool an agent called, from a fixed allowlist, so MCP usage is attributable per tool.",
        ),
    ]
}

fn telemetry_run_field_purposes() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "has_parent_run",
            "Shows whether a run has a sanitized parent-run correlation token without exposing the token.",
        ),
        (
            "run_role",
            "Separates root runs from follow-up runs using an allowlisted enum.",
        ),
        (
            "followup_kind",
            "Classifies follow-up runs by workflow using an allowlisted enum.",
        ),
    ]
}

/// Private transport headers sent alongside the payload, never serialized into
/// the event object itself. Documented here so `telemetry inspect --example`
/// can surface them honestly without putting any identifier in the payload.
pub(super) fn transport_headers() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            PARENT_RUN_HEADER,
            "Sanitized per-run correlation token for follow-up grouping. Only when --parent-run is passed; never an event property.",
        ),
        (
            INSTALL_HEADER,
            "Anonymous, random, install-scoped grouping token. Minted on opt-in, cleared on disable, never derived from machine/user/repository/path data; never an event property.",
        ),
    ]
}
