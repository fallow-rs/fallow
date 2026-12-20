//! The health pass of each audit side.

use crate::audit::AuditFlags;
use fallow_engine::health::HealthExecutionFlags;
use fallow_engine::health::HealthGateFlags;
use std::path::PathBuf;
use std::process::ExitCode;

use fallow_config::PlannedAnalysis;
use fallow_engine::health::HealthDeltaMode;
use fallow_engine::resolved_run::ResolvedRun;
use rustc_hash::FxHashSet;

use super::{AuditOptions, runs};
use crate::health::{HealthOptions, HealthResult};

/// Inputs for [`run_audit_health_with_delta`].
pub(super) struct AuditHealthPass<'a> {
    pub(super) opts: &'a AuditOptions<'a>,
    pub(super) run: &'a ResolvedRun,
    pub(super) changed_since: Option<&'a str>,
    pub(super) changed_files: Option<&'a FxHashSet<PathBuf>>,
    pub(super) shared_parse: Option<fallow_engine::health::HealthSharedParseData>,
    pub(super) coverage_relocated: bool,
    pub(super) delta_mode: Option<HealthDeltaMode<'a>>,
}

/// Run complexity analysis for the audit pipeline (findings only, no scores/hotspots/targets).
///
/// `coverage_relocated` marks the base-worktree pass, whose Istanbul map was
/// recorded against the HEAD checkout; see `base_worktree_coverage_root`.
pub(super) fn run_audit_health<'a>(
    opts: &'a AuditOptions<'a>,
    run: &'a ResolvedRun,
    changed_since: Option<&'a str>,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    shared_parse: Option<fallow_engine::health::HealthSharedParseData>,
    coverage_relocated: bool,
) -> Result<Option<HealthResult>, ExitCode> {
    run_audit_health_with_delta(AuditHealthPass {
        opts,
        run,
        changed_since,
        changed_files,
        shared_parse,
        coverage_relocated,
        delta_mode: None,
    })
}

/// Run complexity analysis for the audit pipeline with an optional in-memory
/// delta capture or replay mode.
pub(super) fn run_audit_health_with_delta(
    pass: AuditHealthPass<'_>,
) -> Result<Option<HealthResult>, ExitCode> {
    let AuditHealthPass {
        opts,
        run,
        changed_since,
        changed_files,
        shared_parse,
        coverage_relocated,
        delta_mode,
    } = pass;
    let Some(runnable) = runs::sub_analysis(
        run,
        PlannedAnalysis::Health,
        opts.analyses
            .flags
            .contains(crate::audit::AuditAnalysisSelectionFlags::HEALTH),
    ) else {
        return Ok(None);
    };
    let runtime_coverage =
        opts.runtime_coverage
            .map(|path| fallow_engine::health::RuntimeCoverageOptions {
                path: path.to_owned(),
                min_invocations_hot: opts.min_invocations_hot,
                min_observation_volume: None,
                low_traffic_threshold: None,
            });

    let mut health_opts = build_audit_health_options(
        opts,
        changed_since,
        changed_files,
        runtime_coverage,
        coverage_relocated,
    );
    health_opts.flags = health_opts.flags.with_value(
        fallow_engine::health::HealthExecutionFlags::PRODUCTION,
        *runnable.production().value(),
    );
    health_opts.production_override = Some(
        health_opts
            .flags
            .contains(fallow_engine::health::HealthExecutionFlags::PRODUCTION),
    );
    let health_run = if let Some(shared) = shared_parse {
        crate::health::execute_health_with_shared_parse_and_delta_in(
            &health_opts,
            shared,
            None,
            runnable,
            delta_mode,
        )
    } else {
        crate::health::execute_health_in(&health_opts, runnable)
    };
    match health_run {
        Ok(mut r) => {
            // The standalone command says this at its own print site, which
            // audit never reaches, so an audit pointed at another command's
            // health baseline was the one of its three that stayed silent about
            // it. The dead-code and duplication notes come from the load sites
            // audit shares.
            crate::health::annotate_loaded_health_baseline(
                &mut r,
                opts.health_baseline,
                "--health-baseline",
            );
            Ok(Some(r))
        }
        Err(code) => Err(code),
    }
}

/// Build the findings-only `HealthOptions` for an audit run (no scores, hotspots,
/// ownership, or targets; `--churn-file` is health-only).
fn build_audit_health_options<'a>(
    opts: &'a AuditOptions<'a>,
    changed_since: Option<&'a str>,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    runtime_coverage: Option<fallow_engine::health::RuntimeCoverageOptions>,
    coverage_relocated: bool,
) -> HealthOptions<'a> {
    HealthOptions {
        selection: fallow_types::finding_filter_set::Selection::default(),
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        flags: fallow_types::flag_set!(HealthExecutionFlags {
            AUDIT_NEW_ONLY: opts.gate == fallow_config::AuditGate::NewOnly,
            NO_CACHE: opts.flags.contains(AuditFlags::NO_CACHE),
            QUIET: opts.flags.contains(AuditFlags::QUIET),
            ALLOW_REMOTE_EXTENDS: opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
            USE_SHARED_DIFF_INDEX: true,
            COMPLEXITY: true,
            // Styling analytics are in `fallow audit` next to dead code and complexity.
            // They read the changed files only, need the styling dependencies, and
            // never change the verdict.
            CSS: opts.flags.contains(AuditFlags::CSS),
            CSS_DEEP: opts.flags.contains(AuditFlags::CSS_DEEP),
            EXPLAIN: opts.flags.contains(AuditFlags::EXPLAIN),
            PERFORMANCE: opts.flags.contains(AuditFlags::PERFORMANCE),
        }),
        threads: opts.threads,
        thresholds: fallow_engine::health::HealthThresholdOverrides {
            max_cyclomatic: None,
            max_cognitive: None,
            max_crap: opts.max_crap,
            max_file_lines: None,
        },
        top: None,
        sort: fallow_engine::health::HealthSort::Cyclomatic,
        production_override: None,
        changed_since,
        changed_files,
        diff_index: None,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        baseline: opts.health_baseline,
        save_baseline: None,
        baseline_mode: opts.health_baseline_mode,
        ownership_emails: None,
        effort: None,
        // The flag reaches the health config here; the audit applies the
        // parse-error gate itself, so the health print never does.
        gates: fallow_engine::health::HealthGateOptions {
            flags: HealthGateFlags::empty().with_value(
                HealthGateFlags::FAIL_ON_PARSE_ERROR,
                opts.flags.contains(AuditFlags::FAIL_ON_PARSE_ERROR),
            ),
            ..fallow_engine::health::HealthGateOptions::default()
        },
        since: None,
        min_commits: None,
        save_snapshot: None,
        coverage_inputs: fallow_engine::health::HealthCoverageInputs {
            coverage: opts.coverage,
            coverage_root: opts.coverage_root,
            coverage_relocated,
            // The base pass loads a relocated map that matches fewer
            // functions, so `measured` would drop base findings and report
            // head findings as introduced.
            crap_coverage: Some(fallow_config::CrapCoverage::Estimate),
        },
        runtime_coverage,
        churn_file: None,
        analysis_identity: fallow_types::semantic::SemanticAnalysisIdentity::default(),
        group_by: opts.group_by.map(Into::into),
        group_filter: None,
        trend_from: None,
        // Scope travels with the changed set (already intersected at the
        // audit prelude); the sub-passes stay unscoped.
        scope: None,
    }
}
