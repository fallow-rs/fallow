//! Reads a saved duplication baseline file and applies it to a report.

use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_engine::saved_file::{json_error_position as position, read_saved_file};

use fallow_types::duplicates::DuplicationReport;

use crate::baseline::{DuplicationBaselineData, filter_new_clone_groups};
use crate::error::emit_input_error;

/// The loaded baseline, the command that saved it when the file names one other
/// than `dupes`, and whether another command saved the file.
///
/// Every field of this format has a serde default, so a foreign JSON object
/// loads as zero clone groups and is otherwise indistinguishable from a
/// baseline saved on a project with no duplication. The file's own `kind`
/// answers when it carries one, and the keys answer for a baseline saved before
/// that member existed.
pub(super) fn read_duplication_baseline(
    root: &std::path::Path,
    path: &std::path::Path,
    output: OutputFormat,
) -> Result<
    (
        DuplicationBaselineData,
        Option<fallow_engine::baseline::BaselineKind>,
        bool,
    ),
    ExitCode,
> {
    let json = read_saved_file(root, path).map_err(|e| {
        emit_input_error(&format!("failed to read duplication baseline: {e}"), output)
    })?;
    let data = serde_json::from_str::<DuplicationBaselineData>(&json).map_err(|e| {
        let message = format!("failed to parse duplication baseline: {}", position(&e));
        emit_input_error(&message, output)
    })?;
    let classified = fallow_engine::baseline::classify_baseline_file(
        &json,
        fallow_engine::baseline::BaselineKind::Dupes,
    );
    let saved_by = classified.saved_by();
    let unrecognised_format = !matches!(classified, fallow_engine::baseline::BaselineFileKind::Own);
    Ok((data, saved_by, unrecognised_format))
}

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

    let (baseline_data, saved_by, unrecognised_format) =
        read_duplication_baseline(opts.root, path, opts.output)?;
    let saved_mode = baseline_data.saved_mode();
    let baseline_entries = baseline_data.entry_count();
    let legacy_keys = baseline_data.has_unparsed_collision_keys();
    let before = report.clone_groups.len();
    *report = filter_new_clone_groups(std::mem::take(report), &baseline_data, &config.root);
    let matched = before.saturating_sub(report.clone_groups.len());
    let scope_reasons =
        crate::baseline_gate::duplication_comparison_scope_reasons(config, effective_changed_files);
    let staleness = fallow_engine::baseline::BaselineStaleness {
        entries: baseline_entries,
        matched,
        current_findings: before,
        change_scoped: !scope_reasons.is_empty(),
    };
    if !opts.quiet {
        let shown = fallow_output::display_path(path);
        eprintln!("Comparing against duplication baseline: {shown}");
        if legacy_keys && matches!(opts.output, OutputFormat::Human) {
            eprintln!(
                "Note: {shown} has clone keys that older versions shared between unrelated groups. Run --save-baseline to rewrite them."
            );
        }
        fallow_engine::baseline::BaselineKind::Dupes.warn_on_staleness(
            staleness,
            path,
            saved_mode,
            &config.root,
        );
    }
    crate::baseline_gate::note_unrecognised_baseline(
        Some(path),
        unrecognised_format,
        saved_by,
        fallow_engine::baseline::BaselineKind::Dupes,
        opts.baseline_flag,
    );

    crate::output_runtime::set_loaded_baseline(crate::output_runtime::LoadedBaselineRecheck {
        saved_mode: fallow_output::BaselineMode::default(),
        command: "dupes",
        path: path.display().to_string(),
        baseline_entries,
        scope_reasons,
    });
    Ok(Some(crate::baseline_gate::LoadedBaselineStaleness {
        saved_mode,
        uncovered_categories: Vec::new(),
        staleness,
        path: path.to_path_buf(),
        scope_reasons,
        unrecognised_format,
        saved_by,
        legacy_keys,
        install_state: None,
        source: crate::config_baselines::recorded_source(
            fallow_engine::baseline::BaselineKind::Dupes,
        ),
    }))
}
