use crate::params::{FindSimilarCodeParams, InspectSimilarCodeParams};

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;
use std::time::Duration;

use super::{
    api_runtime::programmatic_error_body, timeout_duration_with_default, validation_error_body,
};
#[cfg(test)]
use super::{push_global, push_remote_extends, push_str_flag};

const SIMILAR_CODE_TIMEOUT_SECS: u64 = 15 * 60;
const MAX_CANDIDATE_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

/// Stable code for a `snapshot` object that is not a candidate snapshot.
/// The wire parameter is an open JSON object so the inspect input schema does
/// not inline the whole snapshot shape, so the shape check happens here and
/// must name itself rather than leaking a serde parser message.
const INVALID_SNAPSHOT_CODE: &str = "FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT";
const INVALID_SNAPSHOT_HELP: &str = "Pass the snapshot from similar_code with action = find unchanged. See fallow://schema/similar-code-snapshot.";

pub(super) fn similar_code_timeout() -> Duration {
    timeout_duration_with_default(SIMILAR_CODE_TIMEOUT_SECS)
}

pub async fn run_find_similar_code(
    params: FindSimilarCodeParams,
) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("similar_code", params, limit, run_find_similar_code_report).await
}

fn run_find_similar_code_report(
    params: &FindSimilarCodeParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_find_similar_code(params).map_err(invalid)?;
    let mut analysis = analysis(
        super::api_runtime::shared_params!(params),
        None,
        params.workspace.as_deref(),
        token,
    );
    analysis.changed_since.clone_from(&params.changed_since);
    analysis
        .changed_workspaces
        .clone_from(&params.changed_workspaces);
    let opts = api::SimilarCodeOptions {
        analysis,
        threshold: params.threshold,
        min_lines: params.min_lines,
        top: params.top,
        files: params.files.iter().flatten().map(Into::into).collect(),
        adapter_provider_path: None,
    };
    fallow_output::serialize_similar_code_json_output(fallow_similar::run_similar_code(&opts)?)
        .map_err(serialization)
}

pub async fn run_inspect_similar_code(
    params: InspectSimilarCodeParams,
) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call(
        "similar_code",
        params,
        limit,
        run_inspect_similar_code_report,
    )
    .await
}

fn run_inspect_similar_code_report(
    params: &InspectSimilarCodeParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    let candidate = parse_candidate_snapshot(&params.snapshot).map_err(invalid)?;
    validate_inspect_similar_code(params, &candidate).map_err(invalid)?;
    let snapshot = serde_json::to_vec(&candidate).map_err(serialization)?;
    if snapshot.len() > MAX_CANDIDATE_SNAPSHOT_BYTES {
        return Err(invalid(validation_error_body(
            "snapshot exceeds the 16 MiB limit",
        )));
    }
    let analysis = analysis(
        super::api_runtime::SharedParams {
            root: params.root.as_deref(),
            config: params.config.as_deref(),
            allow_remote_extends: params.allow_remote_extends,
            ..Default::default()
        },
        None,
        None,
        token,
    );
    let result = fallow_similar::inspect_similar_code_input(
        analysis,
        params.candidate_id.trim(),
        fallow_similar::SimilarCodeInspectInput::Snapshot(&snapshot),
    )?;
    fallow_output::serialize_similar_code_inspect_json_output(result).map_err(serialization)
}

/// Deserialize the open `snapshot` object into the typed candidate handoff.
///
/// # Errors
///
/// Returns a `FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT` error body when the
/// object is not a candidate snapshot, so the caller sees a named refusal
/// pointing at the published schema rather than a raw serde parser message.
pub fn parse_candidate_snapshot(
    snapshot: &serde_json::Value,
) -> Result<fallow_output::output_contracts::SimilarCodeCandidateSnapshot, String> {
    serde_json::from_value(snapshot.clone()).map_err(|error| {
        programmatic_error_body(
            &fallow_output::ProgrammaticError::new(
                format!("snapshot is not a similar-code candidate snapshot: {error}"),
                2,
            )
            .with_code(INVALID_SNAPSHOT_CODE)
            .with_help(INVALID_SNAPSHOT_HELP)
            .with_context("similar_code.snapshot"),
        )
    })
}

fn validate_inspect_similar_code(
    params: &InspectSimilarCodeParams,
    snapshot: &fallow_output::output_contracts::SimilarCodeCandidateSnapshot,
) -> Result<(), String> {
    if params.candidate_id.trim().is_empty() {
        return Err(validation_error_body("candidate_id must not be empty"));
    }
    if snapshot.candidate.candidate_id != params.candidate_id.trim() {
        return Err(validation_error_body(
            "snapshot candidate identity must match candidate_id",
        ));
    }
    Ok(())
}

#[cfg(test)]
/// Build CLI arguments for `similar_code` with `action = inspect`.
pub fn build_inspect_similar_code_args(
    params: &InspectSimilarCodeParams,
    snapshot: &fallow_output::output_contracts::SimilarCodeCandidateSnapshot,
) -> Result<Vec<String>, String> {
    validate_inspect_similar_code(params, snapshot)?;
    let mut args = vec![
        "similar-code".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
        "--quiet".to_owned(),
    ];
    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        None,
        None,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    args.extend([
        "inspect".to_owned(),
        params.candidate_id.trim().to_owned(),
        "--candidate-snapshot-stdin".to_owned(),
    ]);
    Ok(args)
}

fn validate_find_similar_code(params: &FindSimilarCodeParams) -> Result<(), String> {
    if has_value(params.workspace.as_deref()) && has_value(params.changed_workspaces.as_deref()) {
        return Err(validation_error_body(
            "workspace and changed_workspaces are mutually exclusive for similar-code tools",
        ));
    }
    if params
        .threshold
        .is_some_and(|threshold| !threshold.is_finite() || !(0.0..=1.0).contains(&threshold))
    {
        return Err(validation_error_body(
            "threshold must be a finite number from 0 through 1",
        ));
    }
    if params.min_lines == Some(0) {
        return Err(validation_error_body("min_lines must be greater than zero"));
    }
    if params.top == Some(0) {
        return Err(validation_error_body("top must be greater than zero"));
    }

    if params
        .files
        .iter()
        .flatten()
        .any(|path| path.trim().is_empty())
    {
        return Err(validation_error_body("Entries in files must not be empty"));
    }
    Ok(())
}

#[cfg(test)]
/// Build CLI arguments for `similar_code` with `action = find`.
pub fn build_find_similar_code_args(params: &FindSimilarCodeParams) -> Result<Vec<String>, String> {
    validate_find_similar_code(params)?;
    let mut args = vec![
        "similar-code".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
        "--quiet".to_owned(),
    ];
    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_str_flag(&mut args, "--workspace", params.workspace.as_deref());
    push_str_flag(
        &mut args,
        "--changed-since",
        params.changed_since.as_deref(),
    );
    push_str_flag(
        &mut args,
        "--changed-workspaces",
        params.changed_workspaces.as_deref(),
    );
    if let Some(files) = &params.files {
        for path in files {
            args.extend(["--file".to_owned(), path.clone()]);
        }
    }
    if let Some(threshold) = params.threshold {
        args.extend(["--threshold".to_owned(), threshold.to_string()]);
    }
    if let Some(min_lines) = params.min_lines {
        args.extend(["--min-lines".to_owned(), min_lines.to_string()]);
    }
    if let Some(top) = params.top {
        args.extend(["--top".to_owned(), top.to_string()]);
    }
    Ok(args)
}

fn has_value(value: Option<&str>) -> bool {
    value.is_some_and(|value| !value.trim().is_empty())
}
