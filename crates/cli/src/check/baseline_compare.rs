//! Loads a dead-code baseline and compares it with the current results.

use super::*;

/// Load a baseline file, filter out matched issues, and return this run's view
/// of the loaded baseline.
///
/// `fallow_engine::baseline::apply_dead_code_baseline` reads the file and
/// removes the findings; this function owns the file read, the messages and
/// the record for the `recheck-baseline` next step.
pub(super) fn load_and_compare_baseline(
    results: &mut fallow_types::results::AnalysisResults,
    baseline_path: &std::path::Path,
    io: &BaselineIo<'_>,
) -> Result<LoadedBaselineStaleness, ExitCode> {
    use fallow_engine::baseline::{
        DeadCodeBaselineError, DeadCodeBaselineOutcome, apply_dead_code_baseline,
    };

    let content = fallow_engine::saved_file::read_saved_file(&io.config.root, baseline_path)
        .map_err(|e| emit_input_error(&format!("failed to read baseline: {e}"), io.output))?;
    baseline_notes::warn_about_a_narrower_saved_baseline(&content, baseline_path, io);
    let comparison =
        baseline_notes::compare_with_saved_baseline(&content, io.scope_reasons, io.filters);
    let install_state =
        baseline_notes::warn_about_another_install_state(&content, baseline_path, io);
    let outcome = apply_dead_code_baseline(
        results,
        &content,
        &io.config.root,
        io.analysis_identity,
        !comparison.reasons.is_empty(),
    )
    .map_err(|err| match err {
        DeadCodeBaselineError::Parse(message) => {
            emit_input_error(&format!("failed to parse baseline: {message}"), io.output)
        }
        DeadCodeBaselineError::IncompatibleIdentity(fields) => emit_input_error(
            &format!(
                "baseline analysis identity is incompatible in: {}.{} Regenerate it with: {}",
                fields.join(", "),
                fallow_types::semantic::incompatible_identity_advice(&fields),
                regenerate_command(io, baseline_path),
            ),
            io.output,
        ),
    })?;
    let (staleness, unrecognised_format, saved_by, legacy_keys) = match outcome {
        DeadCodeBaselineOutcome::Applied {
            staleness,
            legacy_keys,
        } => (staleness, false, None, legacy_keys),
        DeadCodeBaselineOutcome::NotDeadCode {
            staleness,
            saved_by,
        } => (staleness, true, saved_by, false),
    };
    if !io.quiet {
        let shown = fallow_output::display_path(baseline_path);
        eprintln!("Comparing against baseline: {shown}");
        if legacy_keys && matches!(io.output, OutputFormat::Human) {
            eprintln!(
                "Note: {shown} uses the old baseline key format. Run --save-baseline to rewrite it without line numbers."
            );
        }
        if !unrecognised_format {
            fallow_engine::baseline::BaselineKind::DeadCode.warn_on_staleness(
                staleness,
                baseline_path,
                comparison.saved_mode,
                &io.config.root,
            );
        }
    }
    if unrecognised_format {
        baseline_notes::note_unrecognised_file(baseline_path, saved_by, io);
    }
    crate::output_runtime::set_loaded_baseline(crate::output_runtime::LoadedBaselineRecheck {
        command: io.command,
        path: baseline_path.display().to_string(),
        baseline_entries: staleness.entries,
        scope_reasons: comparison.reasons,
        saved_mode: comparison.saved_mode,
    });
    Ok(LoadedBaselineStaleness {
        staleness,
        path: baseline_path.to_path_buf(),
        scope_reasons: comparison.reasons,
        saved_mode: comparison.saved_mode,
        uncovered_categories: comparison.uncovered_categories,
        unrecognised_format,
        saved_by,
        legacy_keys,
        install_state,
        source: crate::config_baselines::recorded_source(
            fallow_engine::baseline::BaselineKind::DeadCode,
        ),
    })
}

/// The command that saves the baseline again with the analysis options of this
/// run: the production mode, the type-aware mode and the selector flags.
///
/// A production mode that is off stays implicit when the config or a default
/// turned it off. When a flag or an environment variable turned it off, the
/// command gives `--no-production`, because the config can turn it on.
fn regenerate_command(io: &BaselineIo<'_>, baseline_path: &std::path::Path) -> String {
    use fallow_types::sourced::Layer;

    let mut command = format!("fallow {}", io.command);
    if *io.production.value() {
        command.push_str(" --production");
    } else if matches!(
        io.production.source().layer(),
        Layer::Given | Layer::Environment
    ) {
        command.push_str(" --no-production");
    }
    if matches!(
        io.analysis_identity.mode,
        fallow_types::semantic::SemanticAnalysisMode::TypeAware
    ) {
        command.push_str(" --type-aware");
    }
    for flag in io.selectors {
        command.push(' ');
        command.push_str(flag);
    }
    command.push_str(" --save-baseline ");
    command.push_str(&fallow_output::display_path(baseline_path));
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::sourced::{Origin, Scope, Source, Sourced};

    fn filters(flags: &[&str]) -> IssueFilters {
        let mut filters = IssueFilters::default();
        for flag in flags {
            assert!(filters.enable_cli_filter_flag(flag), "{flag}");
        }
        filters
    }

    fn from_config(production: bool) -> Sourced<bool> {
        Sourced::new(
            production,
            Source::ConfigFile {
                file: std::path::PathBuf::from("/repo/.fallowrc.json"),
                key: "production",
            },
            Scope::Global,
        )
    }

    fn from_flag(production: bool) -> Sourced<bool> {
        let flag = if production {
            "--production"
        } else {
            "--no-production"
        };
        Sourced::new(
            production,
            Source::Given {
                origin: Origin::Flag(flag),
            },
            Scope::Global,
        )
    }

    fn hint(
        production: &Sourced<bool>,
        type_aware: bool,
        surface: CheckSurface,
        filters: &IssueFilters,
    ) -> String {
        let identity = fallow_types::semantic::SemanticAnalysisIdentity {
            mode: if type_aware {
                fallow_types::semantic::SemanticAnalysisMode::TypeAware
            } else {
                fallow_types::semantic::SemanticAnalysisMode::Syntactic
            },
            ..Default::default()
        };
        let config: fallow_config::FallowConfig =
            serde_json::from_value(serde_json::json!({})).expect("config");
        let config = config.resolve(
            std::path::PathBuf::from("/repo"),
            OutputFormat::Human,
            1,
            false,
            true,
            None,
        );
        let selectors = surface.replay_selectors(filters);
        let io = BaselineIo {
            save_path: None,
            load_path: None,
            load_flag: "--baseline",
            bare_run: false,
            command: surface.command(),
            config: &config,
            quiet: true,
            output: OutputFormat::Human,
            analysis_identity: &identity,
            scope_reasons: fallow_output::BaselineScopeReasons::empty(),
            filters,
            selectors: &selectors,
            production,
        };
        regenerate_command(&io, std::path::Path::new("base.json"))
    }

    #[test]
    fn the_hint_of_a_plain_run_has_no_options() {
        assert_eq!(
            hint(
                &from_config(false),
                false,
                CheckSurface::DeadCode,
                &filters(&[])
            ),
            "fallow dead-code --save-baseline base.json"
        );
    }

    #[test]
    fn the_hint_keeps_production_type_aware_and_the_filter_flags() {
        assert_eq!(
            hint(
                &from_config(true),
                true,
                CheckSurface::DeadCode,
                &filters(&["--unused-files", "--unused-exports"])
            ),
            "fallow dead-code --production --type-aware --unused-files --unused-exports --save-baseline base.json"
        );
    }

    /// A config with `production: true` would turn the mode on again, so the
    /// hint keeps the flag that turned it off.
    #[test]
    fn the_hint_keeps_a_no_production_flag() {
        assert_eq!(
            hint(
                &from_flag(false),
                false,
                CheckSurface::DeadCode,
                &filters(&["--unused-exports"])
            ),
            "fallow dead-code --no-production --unused-exports --save-baseline base.json"
        );
    }

    /// The flags follow the registry order, not the order of the arguments.
    #[test]
    fn the_hint_lists_the_filter_flags_in_registry_order() {
        assert_eq!(
            hint(
                &from_flag(true),
                false,
                CheckSurface::DeadCode,
                &filters(&["--unused-exports", "--unused-files"])
            ),
            "fallow dead-code --production --unused-files --unused-exports --save-baseline base.json"
        );
    }

    /// `fallow architecture` sets every architecture filter. The hint names
    /// the selectors that the user passed, not those filters.
    #[test]
    fn the_architecture_hint_names_the_selectors() {
        let mut filters = crate::dispatch::architecture_issue_filters(true, false, false);
        filters.shared_state = true;
        assert_eq!(
            hint(
                &from_config(false),
                false,
                CheckSurface::architecture(true, false, false),
                &filters
            ),
            "fallow architecture --cycles --shared-state --save-baseline base.json"
        );
    }
}
