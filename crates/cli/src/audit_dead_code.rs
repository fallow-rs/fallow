//! The dead-code pass of each audit side and its changed-file scope.

use crate::audit::AuditAnalysisSelectionFlags;
use crate::audit::AuditFlags;
use crate::check::CheckFlags;
use crate::duplication::DuplicationFlags;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::PlannedAnalysis;
use fallow_engine::resolved_run::ResolvedRun;
use rustc_hash::FxHashSet;

use super::{AuditOptions, AuditTypeAwareOptions, BaseRunInputs, runs};
use crate::check::{
    CheckOptions, CheckResult, FindingFilters, RunHandover, TraceOptions, WalkedFilesSlot,
};
use crate::combined::CombinedDuplicationOnParse;
use crate::duplication::{
    DuplicationMode, DuplicationOptions, DuplicationOverrides, DuplicationResult,
};

/// One dead-code pass of an audit side.
#[derive(Clone, Copy)]
pub(super) struct CheckPass<'a> {
    /// The resolved run of the side.
    pub(super) run: &'a ResolvedRun,
    pub(super) changed_since: Option<&'a str>,
    /// `None` when the caller could not express a focus set for this
    /// analysis root.
    pub(super) changed_files: Option<&'a FxHashSet<PathBuf>>,
    pub(super) retain_modules_for_health: bool,
    /// Whether the type-aware pass collects the public signature
    /// fingerprints. Both sides of a brief audit set it.
    pub(super) public_api_signatures: bool,
    pub(super) snapshot: fallow_config::AnalysisSnapshot,
    pub(super) handover: RunHandover<'a>,
    pub(super) delta_duplication: Option<&'a fallow_engine::duplication::AuditDupeDeltaSlot>,
}

/// Validate type-aware CLI options once against the head run before audit
/// forks head and base passes.
///
/// Running validation only inside each forked pass prints two error payloads
/// when both sides reject the same invocation.
pub(super) fn validate_audit_type_aware_options(
    opts: &AuditOptions<'_>,
    type_aware: AuditTypeAwareOptions<'_>,
    head: &ResolvedRun,
) -> Result<(), ExitCode> {
    let Some(dead_code) = runs::sub_analysis(
        head,
        PlannedAnalysis::DeadCode,
        opts.analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DEAD_CODE),
    ) else {
        return head
            .validate_type_aware_selection(
                false,
                opts.analyses
                    .flags
                    .contains(AuditAnalysisSelectionFlags::HEALTH),
            )
            .map(|_| ())
            .map_err(|message| crate::error::emit_input_error(&message, opts.output));
    };
    crate::check::type_aware_values(
        Some(dead_code.run()),
        &crate::check::TypeAwareRequest {
            enabled: type_aware.enabled,
            config_override: type_aware.config_default,
            projects: type_aware.projects,
            require: type_aware.require,
            finding_filters_active: false,
        },
        &dead_code.config().type_aware,
        opts.root,
    )
    .map_err(|message| crate::error::emit_input_error(&message, opts.output))?;
    Ok(())
}

/// Run the dead-code and duplication passes for one audit side.
///
/// When both passes share production modes and dead-code retains parsed modules,
/// this walks files once. Dead-code then feeds Oxc parse tokens into duplication.
pub(super) fn run_audit_check_and_duplication<'a>(
    opts: &'a AuditOptions<'a>,
    type_aware: AuditTypeAwareOptions<'a>,
    pass: CheckPass<'a>,
    plan: fallow_engine::programmatic::CombinedPlan,
) -> Result<(Option<CheckResult>, Option<DuplicationResult>), ExitCode> {
    let shared = plan.shared_walk(pass.run).map(|(walked, runnable)| {
        let files = walked.files().to_vec();
        let symlinks = walked.symlinks().clone();
        let duplication_opts =
            build_audit_duplication_options(opts, pass.changed_since, pass.changed_files, runnable);
        let duplication = CombinedDuplicationOnParse::with_walk_and_delta_slot(
            duplication_opts,
            Some((files, symlinks)),
            pass.delta_duplication,
        );
        (WalkedFilesSlot::new(Some(walked)), duplication)
    });
    let shared_pass = shared.as_ref().map(|(walked, duplication)| {
        move || {
            let shared_pass = CheckPass {
                handover: RunHandover {
                    walked_files: Some(walked),
                    duplication_on_parse: Some(duplication),
                    delta_base: pass.handover.delta_base,
                },
                ..pass
            };
            let check = run_audit_check(opts, type_aware, shared_pass)?;
            Ok((check, Some(duplication.finish()?)))
        }
    });
    let worker = crate::run_facts::Worker::capture();
    let results =
        fallow_engine::programmatic::run_combined(fallow_engine::programmatic::CombinedPasses {
            plan,
            shared: shared_pass.as_ref().map(|pass| pass as &_),
            check: &|| worker.collect(|| run_audit_check(opts, type_aware, pass)),
            duplication: &|check| {
                worker.collect(|| {
                    let files =
                        check.and_then(|r| r.shared_parse.as_ref().map(|sp| sp.files.clone()));
                    run_audit_duplication(
                        opts,
                        pass.run,
                        pass.changed_since,
                        pass.changed_files,
                        files,
                    )
                })
            },
            finish: &|_: &mut fallow_engine::programmatic::CombinedResults<_, _, ()>| Ok(()),
        })?;
    Ok((results.check, results.duplication))
}

/// Run dead code analysis for the audit pipeline.
/// Without `changed_files`, results are left unfiltered rather than filtered
/// against an empty set, which would drop every finding. A base pass, and a
/// head pass under `--gate new-only`, keep unused files, exports, types and
/// members (see [`scope_audit_dead_code`]).
fn run_audit_check<'a>(
    opts: &'a AuditOptions<'a>,
    type_aware: AuditTypeAwareOptions<'a>,
    pass: CheckPass<'a>,
) -> Result<Option<CheckResult>, ExitCode> {
    let dead_code = opts
        .analyses
        .flags
        .contains(AuditAnalysisSelectionFlags::DEAD_CODE);
    let Some(runnable) = runs::sub_analysis(pass.run, PlannedAnalysis::DeadCode, dead_code) else {
        return Ok(None);
    };
    let keep_unused_code = match pass.snapshot {
        fallow_config::AnalysisSnapshot::Base => true,
        fallow_config::AnalysisSnapshot::Current => {
            matches!(opts.gate, fallow_config::AuditGate::NewOnly)
        }
    };
    let filters = FindingFilters {
        architecture_selection: opts.analyses.architecture,
        ..FindingFilters::default()
    };
    // The review brief needs the module graph for the impact closure, which
    // rides the retained-modules path. Force retention on the brief path even
    // when health does not share the dead-code parse (mismatched production
    // modes), so the graph is available before health consumes the shared parse.
    let retain_modules_for_health =
        pass.retain_modules_for_health || opts.flags.contains(AuditFlags::BRIEF);
    let trace_opts = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: opts.flags.contains(AuditFlags::PERFORMANCE),
    };
    match crate::check::execute_check(&CheckOptions {
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        json_style: opts.json_style,
        // Audit checks for stale baselines once, before the dead code pass.
        flags: fallow_types::flag_set!(CheckFlags {
            QUIET: opts.flags.contains(AuditFlags::QUIET),
            USE_SHARED_DIFF_INDEX: true,
            EXPLAIN: opts.flags.contains(AuditFlags::EXPLAIN),
            INCLUDE_ENTRY_EXPORTS: opts.flags.contains(AuditFlags::INCLUDE_ENTRY_EXPORTS),
            SHOW_CASCADE: opts.flags.contains(AuditFlags::SHOW_CASCADE),
            FAIL_ON_PARSE_ERROR: opts.flags.contains(AuditFlags::FAIL_ON_PARSE_ERROR),
            RETAIN_MODULES_FOR_HEALTH: retain_modules_for_health,
            PUBLIC_API_SIGNATURES: pass.public_api_signatures,
            EXPLAIN_SKIPPED: opts.flags.contains(AuditFlags::EXPLAIN_SKIPPED),
        }),
        filters: &filters,
        changed_since: pass.changed_since,
        changed_files: (opts.scope.is_none() && opts.walkthrough_file.is_none())
            .then_some(pass.changed_files)
            .flatten(),
        // Audit compares head and base against its own changed files. The
        // scope keeps the unused code that the change made unused outside the
        // changed files.
        change_scope_owner: if keep_unused_code {
            fallow_engine::change_scope::ChangeScopeOwner::CallerKeepingUnusedCode
        } else {
            fallow_engine::change_scope::ChangeScopeOwner::Caller
        },
        diff_index: None,
        baseline: opts.dead_code_baseline,
        save_baseline: None,
        sarif_file: None,
        run: runnable,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        group_by: opts.group_by,
        type_aware: type_aware.enabled,
        type_aware_config_override: type_aware.config_default,
        type_aware_projects: type_aware.projects,
        type_aware_require: type_aware.require,
        trace_opts: &trace_opts,
        top: None,
        file: &[],
        // Scope travels with the changed set (already intersected at the
        // audit prelude); the sub-passes stay unscoped.
        scope: None,
        finding_ids: None,
        regression_opts: crate::regression::RegressionOpts {
            fail_on_regression: false,
            tolerance: crate::regression::Tolerance::Absolute(0),
            args: crate::regression::RegressionArgs::default(),
            regression_baseline_file: None,
            save_target: crate::regression::SaveRegressionTarget::None,
            scoped: true,
            quiet: opts.flags.contains(AuditFlags::QUIET),
            output: opts.output,
        },
        handover: pass.handover,
        analysis_snapshot: pass.snapshot,
        surface: crate::check::CheckSurface::DeadCode,
    }) {
        Ok(mut result) => {
            if let Some(changed_files) = pass.changed_files {
                scope_audit_check_result(opts, pass, &mut result, changed_files, keep_unused_code);
            }
            Ok(Some(result))
        }
        Err(code) => Err(code),
    }
}

fn scope_audit_check_result(
    opts: &AuditOptions<'_>,
    pass: CheckPass<'_>,
    result: &mut CheckResult,
    changed_files: &FxHashSet<PathBuf>,
    keep_unused_code: bool,
) {
    if matches!(pass.snapshot, fallow_config::AnalysisSnapshot::Base) {
        let mut keys = fallow_engine::audit::audit_run::UnscopedKeys::from_results(
            &result.results,
            &result.config.root,
        );
        if let Some(evidence) = result.unscoped_base_keys.take() {
            keys.other_workspace_moves = evidence.other_workspace_moves;
        }
        result.unscoped_base_keys = Some(keys);
    }
    scope_audit_dead_code(opts, &mut result.results, changed_files, keep_unused_code);
}

/// Scope the dead-code findings of one audit side to `changed_files`.
///
/// With `keep_unused_code`, unused files, exports, types and members stay
/// outside `changed_files`. The attribution then keeps such a finding only
/// when the base does not report it, because the change made that code unused.
/// A `--scope` path still bounds these findings, and the `--walkthrough-file`
/// response never counts as one.
pub(super) fn scope_audit_dead_code(
    opts: &AuditOptions<'_>,
    results: &mut fallow_types::results::AnalysisResults,
    changed_files: &FxHashSet<PathBuf>,
    keep_unused_code: bool,
) {
    if !keep_unused_code {
        fallow_engine::changed_files::filter_results_by_changed_files(results, changed_files);
        return;
    }
    fallow_engine::changed_files::filter_results_by_changed_files_keeping_unused_code(
        results,
        changed_files,
    );
    // The `--walkthrough-file` response is command input, not project code,
    // so its file is never orphaned code.
    let walkthrough_file = opts
        .walkthrough_file
        .and_then(|path| dunce::canonicalize(path).ok());
    let in_report = |path: &Path| {
        walkthrough_file.as_deref() != Some(path)
            && opts
                .scope
                .as_deref()
                .is_none_or(|scope| crate::scope_path::scope_covers(scope, path))
    };
    results
        .unused_files
        .retain(|finding| in_report(&finding.file.path));
    results
        .unused_exports
        .retain(|finding| in_report(&finding.export.path));
    results.unused_types.retain(|f| in_report(&f.export.path));
    results
        .unused_enum_members
        .retain(|f| in_report(&f.member.path));
    results
        .unused_class_members
        .retain(|f| in_report(&f.member.path));
    results
        .unused_protected_class_members
        .retain(|f| in_report(&f.member.path));
    results
        .unused_namespace_members
        .retain(|f| in_report(&f.member.path));
    results
        .unused_store_members
        .retain(|f| in_report(&f.member.path));
}

pub(super) struct BaseOwnConfigInput<'a> {
    pub(super) opts: &'a AuditOptions<'a>,
    /// The head run, for the base copy of its config file.
    pub(super) head: &'a ResolvedRun,
    /// The config file of the head run.
    pub(super) current_config_path: Option<&'a Path>,
    pub(super) base_root: &'a Path,
    pub(super) base_cache_dir: &'a Path,
    pub(super) base_run: &'a BaseRunInputs,
    pub(super) focus: Option<&'a FxHashSet<PathBuf>>,
    /// The dead-code pass of the base under the head config.
    pub(super) base_check: Option<&'a CheckResult>,
}

/// The keys of unused files and declarations of the base under the
/// config of the base commit (see
/// `fallow_engine::audit::audit_run::AuditKeySnapshot::own_config_unused_code`).
///
/// This second dead-code pass runs only when the change touched the config
/// file of the head run, with the dead-code production mode of the head run.
/// It returns `None` when the change did not touch it, when the base config
/// does not resolve or when the pass fails. Then the base pass with the head
/// config is the only evidence. A finding of that pass in code that the base
/// config ignores also counts as unused under the base config (see
/// `fallow_engine::audit::audit_run::own_config_unused_code_keys`).
pub(super) fn base_own_config_unused_code(
    input: &BaseOwnConfigInput<'_>,
) -> Option<FxHashSet<String>> {
    let BaseOwnConfigInput {
        opts,
        head,
        current_config_path,
        base_root,
        base_cache_dir,
        base_run,
        focus,
        base_check,
    } = *input;
    let (focus, base_check) = (focus?, base_check?);
    let config_touched = current_config_path
        .and_then(|path| fallow_engine::audit::audit_run::config_path_under_root(path, opts.root))
        .is_some_and(|relative| focus.contains(&base_root.join(relative)));
    let helper_touched = head.config().code.as_ref().is_some_and(|code| {
        code.inputs
            .modules
            .iter()
            .chain(code.inputs.files.iter())
            .any(|module| {
                fallow_engine::audit::audit_run::config_path_under_root(&module.path, opts.root)
                    .is_some_and(|relative| focus.contains(&base_root.join(relative)))
            })
    });
    if !config_touched && !helper_touched {
        return None;
    }
    // With `--config`, the base config is the base version of that file. A
    // file that the change added has no base version, so discovery decides.
    let own = runs::own_config_run(head, base_root, opts.flags.contains(AuditFlags::NO_CACHE))?;
    let base_config_path = own.run.config_file().value().clone();
    let own_opts = base_run.options(opts, base_root, &base_config_path, base_cache_dir);
    // A syntactic pass reports at least the unused code of a type-aware pass,
    // so it can only make fewer head findings look introduced.
    let syntactic = AuditTypeAwareOptions {
        enabled: Some(false),
        ..AuditTypeAwareOptions::default()
    };
    let pass = CheckPass {
        run: &own.run,
        changed_since: None,
        changed_files: Some(focus),
        retain_modules_for_health: false,
        public_api_signatures: false,
        snapshot: fallow_config::AnalysisSnapshot::Base,
        handover: RunHandover::default(),
        delta_duplication: None,
    };
    let check = run_audit_check(&own_opts, syntactic, pass).ok()??;
    Some(
        fallow_engine::audit::audit_run::own_config_unused_code_keys(
            &check.results,
            &check.config,
            &base_check.results,
            &own.base_used_class_members,
            &base_check.config.used_class_members,
            &check.config.root,
        ),
    )
}

/// Run duplication analysis for the audit pipeline.
///
/// Reads the duplication settings of the duplication analysis of `run`, so
/// that user options like `ignoreImports`, `crossLanguage`, and `skipLocal`
/// are respected (same as combined mode).
fn run_audit_duplication<'a>(
    opts: &'a AuditOptions<'a>,
    run: &'a ResolvedRun,
    changed_since: Option<&'a str>,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    pre_discovered: Option<Vec<fallow_types::discover::DiscoveredFile>>,
) -> Result<Option<DuplicationResult>, ExitCode> {
    let Some(runnable) = runs::sub_analysis(
        run,
        PlannedAnalysis::Duplication,
        opts.analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DUPLICATION),
    ) else {
        return Ok(None);
    };
    let duplication_opts =
        build_audit_duplication_options(opts, changed_since, changed_files, runnable);
    let duplication_run = if let Some(files) = pre_discovered {
        crate::duplication::execute_duplication_with_files(
            &duplication_opts,
            files,
            fallow_types::discover::DiscoveredSymlinks::Unknown,
        )
    } else {
        crate::duplication::execute_duplication(&duplication_opts)
    };
    match duplication_run {
        Ok(r) => Ok(Some(r)),
        Err(code) => Err(code),
    }
}

/// Build the `DuplicationOptions` for an audit run from project config + audit options.
fn build_audit_duplication_options<'a>(
    opts: &'a AuditOptions<'a>,
    changed_since: Option<&'a str>,
    changed_files: Option<&'a FxHashSet<PathBuf>>,
    runnable: fallow_engine::resolved_run::Runnable<'a>,
) -> DuplicationOptions<'a> {
    let duplication_cfg = &runnable.config().duplication;
    DuplicationOptions {
        root: opts.root,
        output: opts.output,
        json_style: opts.json_style,
        // Audit checks for stale baselines once and applies its own gate to clone groups.
        flags: fallow_types::flag_set!(DuplicationFlags {
            NO_CACHE: opts.flags.contains(AuditFlags::NO_CACHE),
            QUIET: opts.flags.contains(AuditFlags::QUIET),
            FAIL_ON_PARSE_ERROR: opts.flags.contains(AuditFlags::FAIL_ON_PARSE_ERROR),
            USE_SHARED_DIFF_INDEX: true,
            EXPLAIN: opts.flags.contains(AuditFlags::EXPLAIN),
            EXPLAIN_SKIPPED: opts.flags.contains(AuditFlags::EXPLAIN_SKIPPED),
            INCLUDE_FRAGMENTS: true,
        }),
        overrides: DuplicationOverrides {
            rules: fallow_types::finding_filter_set::Selection::default(),
            mode: Some(DuplicationMode::from(duplication_cfg.mode)),
            near: duplication_cfg.near,
            min_tokens: Some(duplication_cfg.min_tokens),
            min_lines: Some(duplication_cfg.min_lines),
            min_occurrences: Some(duplication_cfg.min_occurrences),
            threshold: duplication_cfg.threshold,
            skip_local: duplication_cfg.skip_local,
            ignore_symlinks: Some(duplication_cfg.ignore_symlinks),
            cross_language: duplication_cfg.cross_language,
            ignore_imports: Some(duplication_cfg.ignore_imports),
            test_profile: Some(crate::duplication::CliTestDuplicationProfile::from(
                duplication_cfg.tests.profile,
            )),
        },
        top: None,
        baseline_path: opts.duplication_baseline,
        save_baseline_path: None,
        run: runnable,
        trace: None,
        changed_since,
        diff_index: None,
        changed_files,
        // Audit compares head and base against its own changed files.
        change_scope_owner: fallow_engine::change_scope::ChangeScopeOwner::Caller,
        workspace: opts.workspace,
        changed_workspaces: opts.changed_workspaces,
        group_by: opts.group_by,
        // Scope travels with the changed set (already intersected at the
        // audit prelude); the sub-passes stay unscoped.
        scope: None,
    }
}
