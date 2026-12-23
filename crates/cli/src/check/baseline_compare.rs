//! Loads a dead-code baseline and compares it with the current results.

use super::*;

/// Load a baseline file, filter out matched findings, and return this run's view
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
    use fallow_engine::baseline::{BaselineFile, DeadCodeBaselineError, apply_dead_code_baseline};

    let content = fallow_engine::saved_file::read_saved_file(&io.config.root, baseline_path)
        .map_err(|e| emit_input_error(&format!("failed to read baseline: {e}"), io.output))?;
    baseline_notes::warn_about_a_narrower_saved_baseline(&content, baseline_path, io);
    let comparison =
        baseline_notes::compare_with_saved_baseline(&content, io.scope_reasons, io.filters);
    let install_state =
        baseline_notes::warn_about_another_install_state(&content, baseline_path, io);
    let staleness = apply_dead_code_baseline(
        results,
        &content,
        &io.config.root,
        io.analysis_identity,
        fallow_output::BaselineMode::from_reasons(io.scope_reasons),
        !comparison.reasons.is_empty(),
    )
    .map_err(|err| match err {
        DeadCodeBaselineError::Parse(message) => emit_input_error(
            &format!(
                "failed to parse baseline {}: {}",
                fallow_output::display_path(baseline_path),
                BaselineFile::with_migration_path(
                    &message,
                    baseline_path,
                    &io.config.root,
                    io.config_path
                )
            ),
            io.output,
        ),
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
    if !io.quiet {
        let shown = fallow_output::display_path(baseline_path);
        eprintln!("Comparing against baseline: {shown}");
        fallow_engine::baseline::BaselineKind::DeadCode.warn_on_staleness(
            staleness,
            baseline_path,
            comparison.saved_mode,
            &io.config.root,
        );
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
        unrecognised_format: false,
        saved_by: None,
        legacy_keys: false,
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
        filters: &FindingFilters,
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
            config_path: None,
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
                &FindingFilters::default()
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
                &FindingFilters::from_names(&["unused-file", "unused-export"])
            ),
            "fallow dead-code --production --type-aware --only-rules unused-file --only-rules unused-export --save-baseline base.json"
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
                &FindingFilters::from_names(&["unused-export"])
            ),
            "fallow dead-code --no-production --only-rules unused-export --save-baseline base.json"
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
                &FindingFilters::from_names(&["unused-export", "unused-file"])
            ),
            "fallow dead-code --production --only-rules unused-file --only-rules unused-export --save-baseline base.json"
        );
    }

    /// `fallow architecture` sets every architecture filter. The hint names
    /// the selectors that the user passed, not those filters.
    #[test]
    fn the_architecture_hint_names_the_selectors() {
        let request = fallow_types::finding_filter_set::Selection::from_architecture_flags(
            true, false, false,
        );
        let mut filters = FindingFilters {
            selection: request,
            ..FindingFilters::default()
        };
        filters.enable(fallow_types::rules::Selector::SharedState);
        assert_eq!(
            hint(
                &from_config(false),
                false,
                CheckSurface::Architecture(request),
                &filters
            ),
            "fallow architecture --only-rules cycles --shared-state --save-baseline base.json"
        );
    }
}
