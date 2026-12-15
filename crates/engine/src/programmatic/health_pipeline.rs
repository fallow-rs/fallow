//! Health runs that need a host grouping resolver or coverage provider.

use crate::health::{
    HealthAnalysisResult, HealthDeltaMode, HealthError, HealthExecutionOptions,
    HealthGroupResolver, HealthPipelineInputs, HealthScopeInputs, HealthSeams,
};
use crate::resolved_run::Runnable;
use crate::resolved_run::SessionAdjustmentsFlags;
use fallow_config::ResolvedConfigFlags;
use std::time::Instant;

/// Discover and parse a standalone health run before the host resolves its scope.
///
/// # Errors
/// Returns an error when the requested dead-code inputs cannot be computed.
pub fn prepare_health_pipeline(
    opts: &HealthExecutionOptions<'_>,
    config: fallow_config::ResolvedConfig,
    run: Runnable<'_>,
    config_ms: f64,
) -> crate::EngineResult<HealthPipelineInputs> {
    let t = Instant::now();
    let adjustments = crate::resolved_run::SessionAdjustments {
        flags: SessionAdjustmentsFlags::empty()
            .with_value(
                SessionAdjustmentsFlags::FAIL_ON_PARSE_ERROR,
                config.fail_on_parse_error(),
            )
            .with_value(
                SessionAdjustmentsFlags::CALL_FACTS_REQUESTED,
                config
                    .runtime
                    .contains(ResolvedConfigFlags::CALL_FACTS_REQUESTED),
            ),
        ..Default::default()
    };
    drop(config);
    let session = run.open_session_adjusted(adjustments);
    let discover_ms = t.elapsed().as_secs_f64() * 1000.0;
    let (parts, pre_computed_analysis) = crate::health::prepare_uncached_health(opts, &session)?;
    let config = parts.config;
    let files = parts.files;
    let modules = parts.modules;
    let workspaces = parts.workspaces;
    let mut workspace_diagnostics = parts.workspace_diagnostics;
    workspace_diagnostics.extend(crate::ignore_list_notes::health_ignore_diagnostics(
        &config, &files,
    ));
    let parse_ms = parts.parse_ms;
    let parse_cpu_ms = parts.parse_cpu_ms;

    Ok(HealthPipelineInputs {
        config,
        files,
        modules: modules.into(),
        config_ms,
        discover_ms,
        parse_ms,
        parse_cpu_ms,
        shared_parse: false,
        dead_code_results: None,
        styling_artifacts: None,
        pre_computed_analysis,
        pre_computed_duplication: None,
        workspaces,
        workspace_diagnostics,
    })
}

/// Run health with fresh or retained modules and an optional audit snapshot.
///
/// # Errors
/// Returns the health error for a failed analysis or invalid inputs.
pub fn execute_health_pipeline<'a, R: HealthGroupResolver>(
    opts: &HealthExecutionOptions<'a>,
    input: HealthPipelineInputs,
    scope: HealthScopeInputs<'a, R>,
    seams: &HealthSeams<'_>,
    delta: Option<HealthDeltaMode<'a>>,
) -> Result<(HealthAnalysisResult<R>, fallow_output::BaselineMode), HealthError> {
    crate::health::execute_health_inner_with_delta(opts, input, scope, seams, delta)
}
