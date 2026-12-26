//! Compare and save duplication baselines.

use std::process::ExitCode;

use fallow_config::ResolvedConfig;
use fallow_engine::baseline::{
    BaselineFile, BaselineKind, BaselineSettings,
    apply_duplication_baseline as apply_saved_baseline,
};
use fallow_engine::saved_file::read_saved_file;

use fallow_types::duplication::DuplicationReport;

use super::{DuplicationFlags, DuplicationOptions};
use crate::baseline::DuplicationBaselineData;
use crate::error::emit_input_error;

/// Save all clone groups, including the groups that the previous baseline hides.
pub(super) fn apply_duplication_baseline(
    report: &mut DuplicationReport,
    config: &ResolvedConfig,
    opts: &DuplicationOptions<'_>,
    effective_changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
) -> Result<Option<crate::baseline_gate::LoadedBaselineStaleness>, ExitCode> {
    let data = opts
        .save_baseline_path
        .map(|_| DuplicationBaselineData::from_report(report, &config.root));
    let staleness = compare_duplication_baseline(report, config, opts, effective_changed_files)?;
    if let (Some(path), Some(data)) = (opts.save_baseline_path, data) {
        save_duplication_baseline(path, data, config, opts)?;
    }
    Ok(staleness)
}

/// Hide the clone groups of the `--baseline` file and report how much of the
/// file still matches.
fn compare_duplication_baseline(
    report: &mut DuplicationReport,
    config: &ResolvedConfig,
    opts: &DuplicationOptions<'_>,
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
        errln!("Comparing against duplication baseline: {shown}");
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
        install_state: None,
        source: crate::config_baselines::recorded_source(BaselineKind::Duplication),
    }))
}

fn save_duplication_baseline(
    path: &std::path::Path,
    mut data: DuplicationBaselineData,
    config: &ResolvedConfig,
    opts: &DuplicationOptions<'_>,
) -> Result<(), ExitCode> {
    let mut file = BaselineFile::for_update(&config.root, path, BaselineKind::Duplication)
        .map_err(|message| emit_input_error(&message, opts.output))?;
    data.settings = BaselineSettings::duplication(&config.duplication, config.production());
    file.duplication = Some(data);
    let json = serde_json::to_string_pretty(&file).map_err(|error| {
        emit_input_error(
            &format!("failed to serialize duplication baseline: {error}"),
            opts.output,
        )
    })?;
    match fallow_engine::write_guard::replace_file(
        path,
        json.as_bytes(),
        fallow_engine::write_guard::WriteTarget::Path,
    ) {
        Ok(()) => {}
        Err(e) if e.is_directory() => {
            return Err(emit_input_error(
                &format!("failed to create duplication baseline directory: {e}"),
                opts.output,
            ));
        }
        Err(e) => {
            return Err(emit_input_error(
                &format!("failed to write duplication baseline: {e}"),
                opts.output,
            ));
        }
    }
    if !opts.flags.contains(DuplicationFlags::QUIET) {
        errln!("Saved duplication baseline to {}", path.display());
    }
    fallow_engine::baseline_location::warn_if_in_cache_dir(path, &config.cache_dir, &config.root);
    Ok(())
}
