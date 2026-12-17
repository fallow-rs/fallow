use crate::params::SecurityCandidatesParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::{api_runtime::filled, validation_error_body};
#[cfg(test)]
use super::{push_global, push_remote_extends, push_str_flag};

const VALID_SECURITY_GATES: &[&str] = &["new", "newly-reachable"];

pub async fn run_security_candidates(
    params: SecurityCandidatesParams,
) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("security", params, limit, run_security_candidates_report).await
}

pub(super) fn run_security_candidates_report(
    params: &SecurityCandidatesParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_security_candidates(params).map_err(invalid)?;
    use api::SecurityFlags;
    use api::security::SecurityGateMode;
    let analysis = analysis_from_params(params, token, api::run::EnvSnapshot::capture());
    let opts = api::SecurityOptions {
        selection: super::analyze::selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            fallow_types::rules::RuleSurface::Security,
        )
        .map_err(invalid)?,
        analysis,
        flags: fallow_types::flag_set!(SecurityFlags {
            FAIL_ON_FINDINGS: params.findings.fail_on_findings.unwrap_or(false),
            REPORT_ONLY: params.gate.is_none() && params.findings.findings_gate == Some(false),
            CANDIDATES: params.candidates.unwrap_or(false),
            SURFACE: params.surface.unwrap_or(false),
        }),
        gate: params.gate.as_deref().map(|name| {
            if name == "new" {
                SecurityGateMode::New
            } else {
                SecurityGateMode::NewlyReachable
            }
        }),
        file: params.files.iter().flatten().map(Into::into).collect(),
        ..Default::default()
    };
    let run = api::security::run_security(&opts)?;
    if params.summary == Some(true) {
        return fallow_output::serialize_security_summary_json_output(&run.output, None)
            .map(fallow_output::wire::into_report)
            .map_err(serialization);
    }
    api::serialize_security_programmatic_json(run, None)
}

pub(super) fn analysis_from_params(
    params: &SecurityCandidatesParams,
    token: super::embedded::Token,
    env: fallow_engine::programmatic::run::EnvSnapshot,
) -> fallow_engine::programmatic::AnalysisOptions {
    use super::run_inputs::{ToolProduction, TypedTool, typed_call};
    let mut analysis = typed_call(
        TypedTool::Security,
        super::api_runtime::shared_params!(params),
        ToolProduction::default(),
        env,
        token,
    )
    .analysis;
    analysis.workspace =
        super::api_runtime::workspace_patterns_from_param(params.workspace.as_deref());
    analysis.changed_since.clone_from(&params.changed_since);
    analysis
        .changed_workspaces
        .clone_from(&params.changed_workspaces);
    analysis
}

fn validate_security_candidates(params: &SecurityCandidatesParams) -> Result<(), String> {
    if filled(params.workspace.as_deref()) && filled(params.changed_workspaces.as_deref()) {
        return Err(validation_error_body(
            "workspace and changed_workspaces are mutually exclusive for security_candidates",
        ));
    }
    if let Some(ref gate) = params.gate
        && !VALID_SECURITY_GATES.contains(&gate.as_str())
    {
        return Err(validation_error_body(format!(
            "Invalid gate '{gate}'. Valid values: new, newly-reachable"
        )));
    }
    if params.gate.as_deref() == Some("newly-reachable") && !filled(params.changed_since.as_deref())
    {
        return Err(validation_error_body(
            "gate=newly-reachable requires changed_since for security_candidates",
        ));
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
/// Build CLI arguments for the `security_candidates` tool.
pub fn build_security_candidates_args(
    params: &SecurityCandidatesParams,
) -> Result<Vec<String>, String> {
    validate_security_candidates(params)?;
    let mut args = vec![
        "security".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    super::analyze::push_rules(
        &mut args,
        params.only_rules.as_deref(),
        params.skip_rules.as_deref(),
        fallow_types::rules::RuleSurface::Security,
    )?;
    if params.summary == Some(true) {
        args.push("--summary".into());
    }
    if params.candidates == Some(true) {
        args.insert(1, "--candidates".into());
    }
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
    if let Some(files) = params.files.as_ref() {
        for path in files {
            args.extend(["--file".to_string(), path.clone()]);
        }
    }
    push_str_flag(
        &mut args,
        "--changed-workspaces",
        params.changed_workspaces.as_deref(),
    );
    if params.surface == Some(true) {
        args.push("--surface".to_string());
    }
    push_str_flag(&mut args, "--gate", params.gate.as_deref());

    Ok(args)
}
