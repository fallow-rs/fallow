use crate::params::ImpactClosureParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;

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
    typed_call(
        TypedTool::ImpactClosure,
        super::api_runtime::shared_params!(params),
        ToolProduction::global(params.production),
        env,
        token,
    )
    .analysis
}

pub(super) fn validate_impact_closure(params: &ImpactClosureParams) -> Result<(), String> {
    if params.file.trim().is_empty() {
        return Err(validation_error_body("file must not be empty"));
    }

    Ok(())
}
