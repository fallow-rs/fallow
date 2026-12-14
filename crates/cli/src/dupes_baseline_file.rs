//! Reads a saved duplication baseline file and applies it to a report.

use std::process::ExitCode;

use fallow_config::ResolvedConfig;
use fallow_engine::baseline::{BaselineKind, apply_duplication_baseline as apply_saved_baseline};
use fallow_engine::saved_file::read_saved_file;

use fallow_types::duplicates::DuplicationReport;

use crate::error::emit_input_error;

/// Hide the clone groups of the `--baseline` file and report how much of the
/// file still matches.
pub(super) fn apply_duplication_baseline(
    report: &mut DuplicationReport,
    config: &ResolvedConfig,
    opts: &super::DupesOptions<'_>,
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
    let applied =
        apply_saved_baseline(report, &json, &config.root, scope_reasons).map_err(|position| {
            let message = format!("failed to parse duplication baseline: {position}");
            emit_input_error(&message, opts.output)
        })?;
    if !opts.quiet {
        let shown = fallow_output::display_path(path);
        eprintln!("Comparing against duplication baseline: {shown}");
        if applied.used_legacy_fallback {
            eprintln!(
                "warning: This duplication baseline uses deprecated keys. Save a new baseline from the full project with fallow dupes --save-baseline."
            );
        }
        if applied.legacy_keys && matches!(opts.output, fallow_config::OutputFormat::Human) {
            eprintln!(
                "Note: {shown} has clone keys that older versions shared between unrelated groups. Run --save-baseline to rewrite them."
            );
        }
        BaselineKind::Dupes.warn_on_staleness(
            applied.staleness,
            path,
            applied.saved_mode,
            &config.root,
        );
    }
    crate::baseline_gate::note_unrecognised_baseline(
        Some(path),
        applied.unrecognised_format,
        applied.saved_by,
        BaselineKind::Dupes,
        opts.baseline_flag,
    );

    crate::output_runtime::set_loaded_baseline(crate::output_runtime::LoadedBaselineRecheck {
        saved_mode: fallow_output::BaselineMode::default(),
        command: "dupes",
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
        unrecognised_format: applied.unrecognised_format,
        saved_by: applied.saved_by,
        legacy_keys: applied.legacy_keys,
        install_state: None,
        source: crate::config_baselines::recorded_source(BaselineKind::Dupes),
    }))
}
