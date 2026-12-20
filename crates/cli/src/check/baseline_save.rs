//! Write a dead-code baseline file.

use super::*;

/// Serialize the current results to a baseline file, creating parent dirs.
pub(super) fn save_baseline_file(
    results: &fallow_types::results::AnalysisResults,
    baseline_path: &std::path::Path,
    io: &BaselineIo<'_>,
) -> Result<(), ExitCode> {
    let mut file = fallow_engine::baseline::BaselineFile::for_update(
        &io.config.root,
        baseline_path,
        fallow_engine::baseline::BaselineKind::DeadCode,
    )
    .map_err(|message| emit_input_error(&message, io.output))?;
    let mut baseline_data = BaselineData::from_results_with_identity(
        results,
        &io.config.root,
        io.analysis_identity.clone(),
    )
    .with_scope_reasons(io.scope_reasons)
    .with_node_modules(fallow_config::node_modules_state(&io.config.root));
    if io.command == "architecture"
        && let Some(previous) = file.dead_code.take()
    {
        baseline_data
            .preserve_other_categories(previous, |name| io.filters.reports_baseline_category(name))
            .map_err(|message| emit_input_error(&message, io.output))?;
    }
    file.dead_code = Some(baseline_data);
    let mut json = serde_json::to_string_pretty(&file)
        .map_err(|e| emit_input_error(&format!("failed to serialize baseline: {e}"), io.output))?;
    json.push('\n');
    match fallow_engine::write_guard::replace_file(
        baseline_path,
        json.as_bytes(),
        fallow_engine::write_guard::WriteTarget::Path,
    ) {
        Ok(()) => {}
        Err(e) if e.is_directory() => {
            return Err(emit_input_error(
                &format!("failed to create baseline directory: {e}"),
                io.output,
            ));
        }
        Err(e) => {
            return Err(emit_input_error(
                &format!("failed to save baseline: {e}"),
                io.output,
            ));
        }
    }
    if !io.quiet {
        eprintln!("Baseline saved to {}", baseline_path.display());
    }
    fallow_engine::baseline_location::warn_if_in_cache_dir(
        baseline_path,
        &io.config.cache_dir,
        &io.config.root,
    );
    // The package map comes from the config and applies to every run, so a
    // saved baseline is partial unless the run turned the map off. A later run
    // that edits an unchanged package then reports its old findings as new.
    if io
        .scope_reasons
        .contains(fallow_output::ScopeReason::PackageBaselines)
    {
        eprintln!(
            "Warning: workspaces.changedSince narrowed this run, so the baseline {} holds only the \
             findings in changed files of the mapped packages. Save it with \
             --no-package-baselines to cover the whole project.",
            baseline_path.display()
        );
    }
    Ok(())
}

/// Refuse each baseline save of a run whose type-aware pass fell back to
/// syntactic findings. A degraded pass has no analysis identity.
pub(super) fn refuse_degraded_baseline_saves(
    opts: &CheckOptions<'_>,
    type_aware: Option<&fallow_type_aware::TypeAwareOutcome>,
) -> Result<(), ExitCode> {
    let Some(outcome) = type_aware.filter(|outcome| outcome.meta.identity.is_none()) else {
        return Ok(());
    };
    let save_flag = if opts.save_baseline.is_some() {
        "--save-baseline"
    } else if !matches!(
        opts.regression_opts.save_target,
        regression::SaveRegressionTarget::None
    ) {
        "--save-regression-baseline"
    } else {
        return Ok(());
    };
    Err(crate::type_aware_degrade::refuse_degraded_baseline_save(
        &outcome.meta,
        save_flag,
        opts.output,
    ))
}
