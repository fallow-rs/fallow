use crate::params::SecurityCandidatesParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::{api_runtime::filled, validation_error_body};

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
    let opts = security_options_from_params(params, token, api::run::EnvSnapshot::capture())
        .map_err(invalid)?;
    let run = api::security::run_security(&opts)?;
    if params.summary == Some(true) {
        return fallow_output::serialize_security_summary_json_output(&run.output, None)
            .map(fallow_output::wire::into_report)
            .map_err(serialization);
    }
    api::serialize_security_programmatic_json(run, None)
}

pub(super) fn security_options_from_params(
    params: &SecurityCandidatesParams,
    token: super::embedded::Token,
    env: fallow_engine::programmatic::run::EnvSnapshot,
) -> Result<fallow_engine::programmatic::SecurityOptions<'static>, String> {
    use fallow_engine::programmatic::{SecurityFlags, SecurityOptions, security::SecurityGateMode};
    validate_security_candidates(params)?;
    Ok(SecurityOptions {
        selection: super::analyze::selection(
            params.only_rules.as_deref(),
            params.skip_rules.as_deref(),
            fallow_types::rules::RuleSurface::Security,
        )?,
        analysis: analysis_from_params(params, token, env),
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
    })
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
