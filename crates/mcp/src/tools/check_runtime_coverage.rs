use crate::params::CheckRuntimeCoverageParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use crate::params::HealthParams;

/// Runtime views share a health report and differ only in which sections the caller reads.
pub async fn run_check_runtime_coverage(
    params: CheckRuntimeCoverageParams,
) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("coverage", params, limit, coverage_report).await
}

pub(super) fn coverage_report(
    params: &CheckRuntimeCoverageParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    let options = super::health::health_report_from_params(
        &health_params(params),
        token,
        fallow_engine::programmatic::run::EnvSnapshot::capture(),
    )
    .map_err(super::embedded::invalid)?;
    super::health::health_typed_value(options, None)
}

/// The health call that gives the runtime coverage report.
pub(super) fn health_params(params: &CheckRuntimeCoverageParams) -> HealthParams {
    HealthParams {
        runtime_coverage: Some(params.coverage.clone()),
        root: params.root.clone(),
        config: params.config.clone(),
        workspace: params.workspace.clone(),
        production: params.production,
        allow_remote_extends: params.allow_remote_extends,
        no_cache: params.no_cache,
        threads: params.threads,
        top: params.top,
        max_crap: params.max_crap,
        group_by: params.group_by.clone(),
        min_invocations_hot: params.min_invocations_hot,
        min_observation_volume: params.min_observation_volume,
        low_traffic_threshold: params.low_traffic_threshold,
        ..Default::default()
    }
}
