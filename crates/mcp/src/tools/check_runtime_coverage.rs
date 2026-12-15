use crate::params::CheckRuntimeCoverageParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

#[cfg(test)]
use super::{push_global, push_remote_extends, push_scope};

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
    let params = HealthParams {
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
    };
    let options = super::health::health_report_from_params(
        &params,
        token,
        fallow_engine::programmatic::run::EnvSnapshot::capture(),
    )
    .map_err(super::embedded::invalid)?;
    super::health::health_typed_value(options, None)
}

/// Build CLI arguments for the `check_runtime_coverage` tool.
#[cfg(test)]
pub fn build_check_runtime_coverage_args(params: &CheckRuntimeCoverageParams) -> Vec<String> {
    let mut args = vec![
        "health".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
        "--explain".to_string(),
        "--runtime-coverage".to_string(),
        params.coverage.clone(),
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

    if let Some(min_invocations_hot) = params.min_invocations_hot {
        args.extend([
            "--min-invocations-hot".to_string(),
            min_invocations_hot.to_string(),
        ]);
    }
    if let Some(min_observation_volume) = params.min_observation_volume {
        args.extend([
            "--min-observation-volume".to_string(),
            min_observation_volume.to_string(),
        ]);
    }
    if let Some(low_traffic_threshold) = params.low_traffic_threshold {
        args.extend([
            "--low-traffic-threshold".to_string(),
            format!("{low_traffic_threshold}"),
        ]);
    }
    if let Some(max_crap) = params.max_crap {
        args.extend(["--max-crap".to_string(), format!("{max_crap}")]);
    }
    if let Some(top) = params.top {
        args.extend(["--top".to_string(), top.to_string()]);
    }
    if let Some(ref gb) = params.group_by {
        args.extend(["--group-by".to_string(), gb.clone()]);
    }

    args
}

/// Build CLI arguments for `get_hot_paths`.
#[cfg(test)]
pub fn build_get_hot_paths_args(params: &CheckRuntimeCoverageParams) -> Vec<String> {
    build_check_runtime_coverage_args(params)
}

/// Build CLI arguments for `get_blast_radius`.
#[cfg(test)]
pub fn build_get_blast_radius_args(params: &CheckRuntimeCoverageParams) -> Vec<String> {
    build_check_runtime_coverage_args(params)
}

/// Build CLI arguments for `get_importance`.
#[cfg(test)]
pub fn build_get_importance_args(params: &CheckRuntimeCoverageParams) -> Vec<String> {
    build_check_runtime_coverage_args(params)
}

/// Build CLI arguments for `get_cleanup_candidates`.
#[cfg(test)]
pub fn build_get_cleanup_candidates_args(params: &CheckRuntimeCoverageParams) -> Vec<String> {
    build_check_runtime_coverage_args(params)
}
