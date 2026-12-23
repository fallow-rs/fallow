//! Reads a saved duplication baseline file and applies it to a report.

use std::process::ExitCode;

use fallow_config::ResolvedConfig;
use fallow_engine::baseline::{
    BaselineFile, BaselineKind, apply_duplication_baseline as apply_saved_baseline,
};
use fallow_engine::saved_file::read_saved_file;

use fallow_types::duplication::DuplicationReport;

use crate::error::emit_input_error;

/// Hide the clone groups of the `--baseline` file and report how much of the
/// file still matches.
pub(super) fn apply_duplication_baseline(
    report: &mut DuplicationReport,
    config: &ResolvedConfig,
    opts: &super::DuplicationOptions<'_>,
    effective_changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> Result<Option<crate::baseline_gate::LoadedBaselineStaleness>, ExitCode> {
    let Some(path) = opts.baseline_path else {
        return Ok(None);
    };

    let json = read_saved_file(opts.root, path).map_err(|e| {
        emit_input_error(
            &format!("failed to read duplication baseline: {e}"),
            opts.output,
        )
    })?;
    let scope_reasons = fallow_engine::baseline::duplication_comparison_scope_reasons(
        config,
        effective_changed_files.is_some(),
    );
    let applied = apply_saved_baseline(
        report,
        &json,
        &config.root,
        scope_reasons,
        &fallow_engine::baseline::BaselineSettings::duplication(
            &config.duplication,
            config.production(),
        ),
    )
    .map_err(|position| {
        let shown = fallow_output::display_path(path);
        let advice = BaselineFile::with_migration_path(
            &position,
            path,
            &config.root,
            opts.run.run().config_file().value().as_deref(),
        );
        let message = format!("failed to apply duplication baseline {shown}: {advice}");
        emit_input_error(&message, opts.output)
    })?;
    if !opts
        .flags
        .contains(crate::duplication::DuplicationFlags::QUIET)
    {
        let shown = fallow_output::display_path(path);
        eprintln!("Comparing against duplication baseline: {shown}");
        BaselineKind::Duplication.warn_on_staleness(
            applied.staleness,
            path,
            applied.saved_mode,
            &config.root,
        );
    }
    let scope_reasons = applied.scope_reasons;
    crate::output_runtime::set_loaded_baseline(crate::output_runtime::LoadedBaselineRecheck {
        saved_mode: applied.saved_mode,
        command: "duplication",
        path: path.display().to_string(),
        baseline_entries: applied.staleness.entries,
        scope_reasons,
    });
    Ok(Some(crate::baseline_gate::LoadedBaselineStaleness {
        saved_mode: applied.saved_mode,
        uncovered_categories: Vec::new(),
        staleness: applied.staleness,
        path: path.to_path_buf(),
        scope_reasons,
        unrecognised_format: false,
        saved_by: None,
        legacy_keys: false,
        install_state: None,
        source: crate::config_baselines::recorded_source(BaselineKind::Duplication),
    }))
}
