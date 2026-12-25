//! Baseline resolution and comparison for `fallow watch`.

use std::path::Path;
use std::process::ExitCode;

use fallow_config::{BaselinesConfig, OutputFormat, ResolvedConfig};
use fallow_engine::baseline::{
    BaselineConfigKeys, BaselineFile, BaselineKind, BaselineRequest, DeadCodeBaselineError,
    EffectiveBaseline, apply_dead_code_baseline, compare_with_saved_baseline, effective_baseline,
};
use fallow_types::envelope::TypeAwareMeta;
use fallow_types::results::AnalysisResults;
use fallow_types::semantic::SemanticAnalysisIdentity;

use crate::baseline_gate::LoadedBaselineStaleness;
use crate::error::emit_input_error;

/// Resolve the dead-code baseline for a watch run from `--baseline`,
/// `--no-baseline`, and `baselines.deadCode` in config.
pub(super) fn resolve_watch_baseline(
    root: &Path,
    baselines: &BaselinesConfig,
    flag: Option<&Path>,
    no_baseline: bool,
    output: OutputFormat,
) -> Result<Option<EffectiveBaseline>, ExitCode> {
    let request = BaselineRequest {
        kind: BaselineKind::DeadCode,
        flag_name: "--baseline",
        flag,
        skip_config: false,
    };
    let keys = BaselineConfigKeys { baselines };
    effective_baseline(root, request, no_baseline, keys)
        .map_err(|message| emit_input_error(&message, output))
}

/// Context for applying a dead-code baseline during a watch cycle.
pub(super) struct WatchBaselineContext<'a> {
    pub(super) config: &'a ResolvedConfig,
    pub(super) config_path: Option<&'a Path>,
    pub(super) type_aware: Option<&'a TypeAwareMeta>,
    pub(super) quiet: bool,
}

/// Load and apply the configured dead-code baseline to `results`, if active.
pub(super) fn apply_optional_watch_baseline(
    results: &mut AnalysisResults,
    baseline: Option<&EffectiveBaseline>,
    ctx: &WatchBaselineContext<'_>,
) -> Result<Option<LoadedBaselineStaleness>, ExitCode> {
    let Some(baseline) = baseline else {
        return Ok(None);
    };
    apply_watch_baseline(results, baseline, ctx).map(Some)
}

/// Load and apply the configured dead-code baseline to `results`.
///
/// A scope reason stops the comparison only when the mode of the run differs
/// from the mode that the file records, as in `fallow dead-code`.
fn apply_watch_baseline(
    results: &mut AnalysisResults,
    baseline: &EffectiveBaseline,
    ctx: &WatchBaselineContext<'_>,
) -> Result<LoadedBaselineStaleness, ExitCode> {
    let config = ctx.config;
    let output = config.output;
    let content = fallow_engine::saved_file::read_saved_file(&config.root, &baseline.path)
        .map_err(|e| emit_input_error(&format!("failed to read baseline: {e}"), output))?;
    let analysis_identity = ctx
        .type_aware
        .and_then(|meta| meta.identity.clone())
        .unwrap_or_else(SemanticAnalysisIdentity::syntactic);
    let scope_reasons = fallow_output::BaselineScopeReasons::empty()
        .insert_if(config.production(), fallow_output::ScopeReason::Production)
        .insert_if(
            config.include_entry_exports(),
            fallow_output::ScopeReason::IncludeEntryExports,
        );
    // Watch has no rule filter, so it reports every category of the file.
    let comparison = compare_with_saved_baseline(&content, scope_reasons, |_| true);
    let staleness = apply_dead_code_baseline(
        results,
        &content,
        &config.root,
        &analysis_identity,
        fallow_output::BaselineMode::from_reasons(scope_reasons),
        !comparison.reasons.is_empty(),
    )
    .map_err(|err| match err {
        DeadCodeBaselineError::Parse(message) => emit_input_error(
            &format!(
                "failed to parse baseline {}: {}",
                fallow_output::display_path(&baseline.path),
                BaselineFile::with_migration_path(
                    &message,
                    &baseline.path,
                    &config.root,
                    ctx.config_path,
                )
            ),
            output,
        ),
        DeadCodeBaselineError::IncompatibleIdentity(fields) => emit_input_error(
            &format!(
                "baseline analysis identity is incompatible in: {}.{} Save the baseline again with `fallow dead-code --save-baseline {}`.",
                fields.join(", "),
                fallow_types::semantic::incompatible_identity_advice(&fields),
                fallow_output::display_path(&baseline.path),
            ),
            output,
        ),
    })?;
    if !ctx.quiet {
        let shown = fallow_output::display_path(&baseline.path);
        errln!("Comparing against baseline: {shown}");
    }
    Ok(LoadedBaselineStaleness {
        staleness,
        path: baseline.path.clone(),
        scope_reasons: comparison.reasons,
        saved_mode: comparison.saved_mode,
        uncovered_categories: comparison.uncovered_categories,
        install_state: None,
        source: Some(baseline.source),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{BaselinesConfig, FallowConfig};
    use fallow_engine::baseline::{BaselineData, BaselineFile};
    use fallow_types::output_dead_code::UnusedFileFinding;
    use fallow_types::results::{AnalysisResults, UnusedFile};

    #[test]
    fn watch_resolves_and_applies_configured_dead_code_baseline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let unused_path = root.join("src/unused.ts");
        std::fs::create_dir_all(unused_path.parent().unwrap()).unwrap();
        std::fs::write(&unused_path, "export const dead = 1;\n").unwrap();

        let mut initial = AnalysisResults::default();
        initial
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: unused_path,
            }));
        let identity = SemanticAnalysisIdentity::syntactic();
        let mut baseline_file = BaselineFile::default();
        baseline_file.dead_code = Some(BaselineData::from_results_with_identity(
            &initial, root, identity,
        ));
        let baseline_path = root.join("dc.json");
        let json = serde_json::to_string_pretty(&baseline_file).expect("serialize baseline");
        std::fs::write(&baseline_path, json).expect("write baseline");

        let baselines = BaselinesConfig {
            dead_code: Some("dc.json".to_owned()),
            ..Default::default()
        };
        let resolved = resolve_watch_baseline(root, &baselines, None, false, OutputFormat::Json)
            .expect("resolve baseline")
            .expect("configured baseline should be selected");
        assert_eq!(resolved.path, baseline_path);

        let disabled = resolve_watch_baseline(root, &baselines, None, true, OutputFormat::Json)
            .expect("--no-baseline succeeds");
        assert!(
            disabled.is_none(),
            "--no-baseline must skip configured baseline"
        );

        let config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            false,
            true,
            None,
        );
        let mut results = initial;
        let ctx = WatchBaselineContext {
            config: &config,
            config_path: None,
            type_aware: None,
            quiet: true,
        };
        let loaded =
            apply_watch_baseline(&mut results, &resolved, &ctx).expect("apply watch baseline");
        assert_eq!(
            results.total_findings(),
            0,
            "baselined unused file must be filtered"
        );
        assert_eq!(loaded.staleness.entries, 1);
        assert_eq!(loaded.staleness.matched, 1);
    }
}
