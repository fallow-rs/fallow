//! Resolves the inputs of `fallow audit` from the command flags.

use crate::audit::AuditAnalysisSelectionFlags as Selection;
use crate::dispatch::AuditDispatchArgsFlags;
use fallow_config::{ConfigKey, RunPlan};
use fallow_engine::resolved_run::ResolvedRun;

use super::*;

pub(super) struct ResolvedAuditInputs {
    /// The resolved run of the head side.
    pub(super) run: ResolvedRun,
    pub(super) audit_cfg: fallow_config::AuditConfig,
    pub(super) analyses: audit::AuditAnalysisSelection,
    pub(super) cache_dir: PathBuf,
    pub(super) production: ProductionModes,
    pub(super) dead_code_baseline: Option<PathBuf>,
    pub(super) health_baseline: Option<PathBuf>,
    pub(super) duplication_baseline: Option<PathBuf>,
    /// Istanbul coverage inputs resolved with the health precedence (flag,
    /// env, then `health.coverage` / `health.coverageRoot`), so the head and
    /// base passes score from the same map the standalone health run uses.
    pub(super) coverage: Option<PathBuf>,
    pub(super) coverage_root: Option<PathBuf>,
    pub(super) file_lines_check: bool,
}

impl ResolvedAuditInputs {
    /// The type-aware options of an audit run: the command flags over the
    /// `audit.typeAware` config.
    pub(super) fn type_aware_options<'a>(&self, cli: &'a Cli) -> audit::AuditTypeAwareOptions<'a> {
        audit::AuditTypeAwareOptions {
            enabled: cli.type_aware_override(),
            config_default: self.audit_cfg.type_aware,
            projects: &cli.type_aware_project,
            require: cli.type_aware_require.map(Into::into),
        }
    }
}

pub(super) fn resolve_audit_inputs(
    dispatch: &DispatchContext<'_>,
    args: &AuditDispatchArgs,
) -> Result<ResolvedAuditInputs, ExitCode> {
    let output = dispatch.output;
    let run = dispatch.resolve_run()?;
    let config = run.config();
    let cache_dir = run.settings().cache_dir.value().clone();
    let plan = crate::cli_production::run_plan(&run);
    let duplication_off_in_config = !config.duplication.runs_by_default();
    let audit_cfg = config.audit.clone();
    let file_lines_check = config.health.file_lines_check_enabled();
    let production = run.production_modes();
    let analyses = audit_selection(plan, args, duplication_off_in_config);
    let baselines = audit_baselines(dispatch, &run, plan, args, analyses)?;
    let coverage_inputs = resolve_coverage_inputs(
        args.coverage.as_deref(),
        args.coverage_root.as_deref(),
        output,
        || Ok(config.health.clone()),
    )?;

    Ok(ResolvedAuditInputs {
        run,
        audit_cfg,
        analyses,
        cache_dir,
        production,
        dead_code_baseline: baselines.dead_code,
        health_baseline: baselines.health,
        duplication_baseline: baselines.duplication,
        coverage: coverage_inputs.coverage,
        coverage_root: coverage_inputs.coverage_root,
        file_lines_check,
    })
}

fn audit_baselines(
    dispatch: &DispatchContext<'_>,
    run: &ResolvedRun,
    plan: RunPlan,
    args: &AuditDispatchArgs,
    analyses: audit::AuditAnalysisSelection,
) -> Result<crate::config_baselines::BareRunBaselines, ExitCode> {
    let root = dispatch.root;
    let output = dispatch.output;
    let config = run.config();
    let ci = dispatch.ci_baselines(combined::bare_analyses(plan))?;
    // A skipped sub-analysis reads no baseline. An explicit flag for one is a
    // mistake; a configured one is dropped so the baseline gates do not see it.
    let keys = crate::config_baselines::BaselineConfigKeys {
        baselines: &config.baselines,
    };
    let baseline = |enabled: bool,
                    kind: fallow_engine::baseline::BaselineKind,
                    flag_name: &'static str,
                    flag: Option<&Path>| {
        if enabled {
            let request = crate::config_baselines::BaselineRequest {
                kind,
                flag_name,
                flag: flag.or(match kind {
                    fallow_engine::baseline::BaselineKind::DeadCode => ci.dead_code.as_deref(),
                    fallow_engine::baseline::BaselineKind::Health => ci.health.as_deref(),
                    fallow_engine::baseline::BaselineKind::Duplication => ci.duplication.as_deref(),
                }),
                skip_config: false,
            };
            return crate::config_baselines::effective_baseline(
                root,
                request,
                dispatch.cli.no_baseline,
                keys,
            )
            .map(|baseline| {
                baseline.and_then(|baseline| {
                    crate::config_baselines::record_source(kind, baseline.source);
                    resolve_audit_baseline_path(root, Some(&baseline.path), None)
                })
            })
            .map_err(|message| emit_input_error(&message, output));
        }
        if flag.is_some() {
            return Err(emit_input_error(
                &format!(
                    "{flag_name} has no effect: this audit skips that sub-analysis (--only-analyses, --skip-analyses or the audit config)"
                ),
                output,
            ));
        }
        Ok(None)
    };
    let resolved_dead_code_baseline = baseline(
        analyses.flags.contains(Selection::DEAD_CODE),
        fallow_engine::baseline::BaselineKind::DeadCode,
        "--dead-code-baseline",
        args.dead_code_baseline.as_deref(),
    )?;
    let resolved_health_baseline = baseline(
        analyses.flags.contains(Selection::HEALTH),
        fallow_engine::baseline::BaselineKind::Health,
        "--health-baseline",
        args.health_baseline.as_deref(),
    )?;
    // `duplication.enabled: false` alone turns the sub-analysis off here. A
    // `--duplication-baseline` flag is then no mistake of this command line: the
    // flag had an effect before the audit read that key, so it gets a note
    // and the run goes on.
    let duplication_off_by_duplication_enabled =
        plan.duplication.off_by(ConfigKey::DuplicationEnabled);
    if duplication_off_by_duplication_enabled && args.duplication_baseline.is_some() {
        crate::report::notices::record_inert_flag(
            run,
            "--duplication-baseline",
            fallow_config::PlannedAnalysis::Duplication,
            "duplication.enabled",
            output,
            dispatch.quiet,
        );
    }
    let resolved_duplication_baseline = baseline(
        analyses.flags.contains(Selection::DUPLICATION),
        fallow_engine::baseline::BaselineKind::Duplication,
        "--duplication-baseline",
        args.duplication_baseline
            .as_deref()
            .filter(|_| !duplication_off_by_duplication_enabled),
    )?;
    Ok(crate::config_baselines::BareRunBaselines {
        dead_code: resolved_dead_code_baseline,
        health: resolved_health_baseline,
        duplication: resolved_duplication_baseline,
    })
}

/// The sub-analyses of this audit from its run `plan`.
fn audit_selection(
    plan: RunPlan,
    args: &AuditDispatchArgs,
    duplication_off_in_config: bool,
) -> audit::AuditAnalysisSelection {
    let architecture = if audit_renders_brief(args) {
        crate::check::ArchitectureSelection::All
    } else {
        combined::analysis_selection(fallow_config::CommandKind::Audit, &args.only, &args.skip)
            .architecture
    };
    audit::AuditAnalysisSelection {
        flags: fallow_types::flag_set!(Selection {
            DEAD_CODE: plan.dead_code.runs(),
            HEALTH: plan.health.runs(),
            DUPLICATION: plan.duplication.runs(),
            DUPLICATION_OFF_IN_CONFIG: duplication_off_in_config,
        }),
        architecture,
    }
}

/// `--no-css` overrides `audit.css`.
pub(super) fn audit_css_enabled(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
) -> bool {
    !args.flags.contains(AuditDispatchArgsFlags::NO_CSS) && config.css.unwrap_or(true)
}

/// `--fail-on-findings` and `--no-fail-on-findings` override
/// `audit.failOnFindings`.
pub(super) fn audit_fail_on_findings(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
) -> audit::FailOnFindings {
    match args.fail_on_findings {
        super::FlagOverride::Enable => audit::FailOnFindings::Flag,
        super::FlagOverride::Inherit if config.fail_on_findings == Some(true) => {
            audit::FailOnFindings::Config
        }
        _ => audit::FailOnFindings::Off,
    }
}

/// `--fail-on-weakening` and `--no-fail-on-weakening` override
/// `audit.failOnWeakening`. A bare `--fail-on-weakening` arms every kind, also
/// next to a list. The
/// review brief and the walkthrough views never fail a run, so the gate is
/// off there.
pub(super) fn audit_fail_on_weakening(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
) -> audit::WeakeningGate {
    if args
        .flags
        .contains(AuditDispatchArgsFlags::NO_FAIL_ON_WEAKENING)
        || audit_renders_brief(args)
    {
        audit::WeakeningGate::default()
    } else if let Some(values) = &args.fail_on_weakening {
        audit::WeakeningGate::new(
            values
                .iter()
                .flat_map(|value| value.kinds().iter().copied()),
        )
    } else {
        audit::WeakeningGate::from_config(config.fail_on_weakening.as_ref())
    }
}

/// Who asks for the baseline growth gate of an audit.
/// `--fail-on-baseline-growth` and `--no-fail-on-baseline-growth` override
/// `audit.failOnBaselineGrowth`. An agent gate reads the growth also when the
/// gate is off.
pub(super) fn audit_growth_switch(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
    flag: bool,
) -> crate::baseline_growth::GrowthSwitch {
    use crate::baseline_growth::GrowthSwitch;
    let turned_off = args
        .flags
        .contains(AuditDispatchArgsFlags::NO_FAIL_ON_BASELINE_GROWTH);
    if flag {
        GrowthSwitch::Flag
    } else if audit_renders_brief(args) {
        GrowthSwitch::Off
    } else if config.fail_on_baseline_growth == Some(true) && !turned_off {
        GrowthSwitch::Config
    } else if is_agent_gate(args) {
        GrowthSwitch::Report
    } else {
        GrowthSwitch::Off
    }
}

/// The gate of a coding agent runs the audit.
pub(super) fn is_agent_gate(args: &AuditDispatchArgs) -> bool {
    args.gate_marker.as_deref() == Some("agent") && !audit_renders_brief(args)
}

/// `--gate-test-files` and `--no-gate-test-files` override
/// `audit.gateTestFiles`.
pub(super) fn audit_gate_test_files(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
) -> bool {
    args.gate_test_files
        .or(config.gate_test_files)
        .unwrap_or(false)
}

/// The audit renders the review brief: `--brief` or a walkthrough flag.
pub(super) const fn audit_renders_brief(args: &AuditDispatchArgs) -> bool {
    args.flags.contains(AuditDispatchArgsFlags::BRIEF)
        || args
            .flags
            .contains(AuditDispatchArgsFlags::WALKTHROUGH_GUIDE)
        || args.flags.contains(AuditDispatchArgsFlags::WALKTHROUGH)
        || args.walkthrough_file.is_some()
}

/// Deep CSS analysis runs only when styling analytics run.
pub(super) fn audit_css_deep_enabled(
    config: &fallow_config::AuditConfig,
    args: &AuditDispatchArgs,
) -> bool {
    audit_css_enabled(config, args)
        && match args.css_deep {
            super::FlagOverride::Enable => true,
            super::FlagOverride::Disable => false,
            super::FlagOverride::Inherit => config.css_deep.unwrap_or(true),
        }
}

/// Name the health-only flags that a skipped health sub-analysis leaves without
/// effect, so a CI job that skips health does not lose a gate in silence.
pub(super) fn note_inert_health_flags(
    args: &AuditDispatchArgs,
    analyses: audit::AuditAnalysisSelection,
) {
    if analyses.flags.contains(Selection::HEALTH) {
        return;
    }
    let inert: Vec<&str> = [
        (args.max_crap.is_some(), "--max-crap"),
        (args.coverage.is_some(), "--coverage"),
        (args.coverage_root.is_some(), "--coverage-root"),
        (args.runtime_coverage.is_some(), "--runtime-coverage"),
    ]
    .into_iter()
    .filter_map(|(set, flag)| set.then_some(flag))
    .collect();
    if !inert.is_empty() {
        errln!(
            "Note: {} did not run: this audit skips the health sub-analysis.",
            inert.join(", ")
        );
    }
}
