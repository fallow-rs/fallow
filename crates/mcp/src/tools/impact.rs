use crate::params::ImpactClosureParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;
#[cfg(test)]
use super::{push_global, push_remote_extends, push_scope};

pub async fn run_impact_closure(params: ImpactClosureParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("impact", params, limit, run_impact_closure_report).await
}

pub(super) fn run_impact_closure_report(
    params: &ImpactClosureParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_impact_closure(params).map_err(invalid)?;
    let analysis = analysis_from_params(params, token, api::run::EnvSnapshot::capture());
    api::inspect::run_focused_trace(
        &analysis,
        &params.file,
        api::inspect::FocusedTrace::Closure,
        &fallow_type_aware::InspectCompanion(&analysis, None),
    )
}

pub(super) fn analysis_from_params(
    params: &ImpactClosureParams,
    token: super::embedded::Token,
    env: fallow_engine::programmatic::run::EnvSnapshot,
) -> fallow_engine::programmatic::AnalysisOptions {
    use super::run_inputs::{ToolProduction, TypedTool, typed_call};
    let mut analysis = typed_call(
        TypedTool::ImpactClosure,
        super::api_runtime::shared_params!(params),
        ToolProduction::global(params.production),
        env,
        token,
    )
    .analysis;
    analysis.workspace =
        super::api_runtime::workspace_patterns_from_param(params.workspace.as_deref());
    analysis
}

fn validate_impact_closure(params: &ImpactClosureParams) -> Result<(), String> {
    if params.file.trim().is_empty() {
        return Err(validation_error_body("file must not be empty"));
    }

    Ok(())
}

#[cfg(test)]
/// Build CLI arguments for the `impact_closure` tool.
pub fn build_impact_closure_args(params: &ImpactClosureParams) -> Result<Vec<String>, String> {
    validate_impact_closure(params)?;
    let mut args = vec![
        "dead-code".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    push_scope(&mut args, params.production, params.workspace.as_deref());
    args.extend(["--impact-closure".to_string(), params.file.clone()]);

    Ok(args)
}
