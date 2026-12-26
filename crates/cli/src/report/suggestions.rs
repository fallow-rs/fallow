//! Runtime fact adapters for `next_steps[]` builders.
//!
//! The stable command strings, ordering, caps, and read-only contract live in
//! `fallow-output`. This module keeps the CLI-specific probes: environment
//! toggles, project setup state, git refs, and changed-branch applicability.

use fallow_engine::duplication::EngineCloneMetadata;
use fallow_output::CombinedNextStepsInputFlags;
use fallow_output::DeadCodeNextStepsInputFlags;
use std::path::Path;

use fallow_output::duplication_output::DuplicationReportPayload;
use fallow_output::{
    CombinedNextStepsInput, DeadCodeNextStepsInput, DuplicationNextStepsInput,
    HealthNextStepsInput, ImpactDigestCounts,
    build_combined_next_steps as build_combined_next_steps_contract,
    build_dead_code_next_steps as build_dead_code_next_steps_contract,
    build_duplication_next_steps as build_duplication_next_steps_contract, impact_digest_summary,
    trace_unused_export_input,
};
use fallow_types::output::NextStep;
use fallow_types::results::AnalysisResults;

use fallow_output::HealthReport;

/// `FALLOW_SUGGESTIONS=off` (or `0`/`false`/`no`/`disabled`) disables next-steps
/// entirely. Default on. This is the documented escape hatch for CI consumers
/// that snapshot-diff raw `--format json` output; it reaches the spawned-CLI and
/// MCP surfaces without a CLI flag.
#[must_use]
pub fn suggestions_enabled() -> bool {
    suggestions_enabled_from(std::env::var("FALLOW_SUGGESTIONS").ok().as_deref())
}

/// Pure parse of the `FALLOW_SUGGESTIONS` value (kept separate so it is testable
/// without mutating process env, which is `unsafe` under edition 2024).
#[must_use]
fn suggestions_enabled_from(value: Option<&str>) -> bool {
    match value {
        Some(raw) => !matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no" | "disabled"
        ),
        None => true,
    }
}

/// Shared first-contact gate for the `setup` next-step and the human setup hint
/// on bare `fallow`: the project has no fallow config (searched up to the repo
/// root, same as config loading), the run is not in CI, and onboarding has not
/// been declined for this project (`fallow init --decline`).
#[must_use]
pub fn setup_pointer_applicable(root: &Path) -> bool {
    root.exists()
        && !crate::combined::report_probes::has_config_file(root)
        && !fallow_engine::ci_env::is_ci()
        && !crate::combined::report_probes::onboarding_declined(root)
}

/// One-line human setup hint for bare `fallow` output: the prose counterpart of
/// the `setup` next-step (agents get the JSON form, humans get this line).
/// Worded as an offer, not a deficiency: zero-config is a supported happy path.
/// It names `fallow setup agent install`, the one-pass agent setup, so that the
/// skills and the MCP server are part of the offer, not only the guide and
/// the gate. The commands use [`fallow_command`].
#[must_use]
pub fn setup_hint() -> String {
    setup_hint_for(std::env::var("npm_command").ok().as_deref())
}

fn setup_hint_for(npm_command: Option<&str>) -> String {
    let fallow = fallow_command_for(npm_command);
    format!(
        "Setup: `{fallow} init` writes a config; `{fallow} setup agent install --dry-run` previews the agent guide, skills, MCP server, and commit gate (hide this hint: `{fallow} init --decline`)."
    )
}

/// The command name for a human hint: `npx fallow` when `npx` or `npm exec`
/// started fallow, because a bare `fallow` is then usually not on `PATH`.
/// Otherwise `fallow`. JSON next steps keep the bare form as a stable contract.
#[must_use]
pub fn fallow_command() -> &'static str {
    fallow_command_for(std::env::var("npm_command").ok().as_deref())
}

/// `npm_command` is the variable that npm 7 and later set for each command;
/// `npx` and `npm exec` both set it to `exec`.
fn fallow_command_for(npm_command: Option<&str>) -> &'static str {
    if npm_command == Some("exec") {
        "npx fallow"
    } else {
        "fallow"
    }
}

/// Real-counter summary fragment shared by the next-step reason and the human
/// one-liner. The output crate owns the `impact-report` command contract.
pub fn impact_counts(digest: crate::impact::ImpactDigest) -> ImpactDigestCounts {
    ImpactDigestCounts {
        containment_count: digest.containment_count,
        resolved_total: digest.resolved_total,
    }
}

fn digest_summary(digest: crate::impact::ImpactDigest) -> String {
    impact_digest_summary(impact_counts(digest))
}

/// One-line human counterpart of the `impact-report` next-step, printed with
/// the run summary on bare `fallow`.
#[must_use]
pub fn impact_digest_line(digest: crate::impact::ImpactDigest) -> String {
    format!(
        "Impact: {} (details: `fallow project impact`).",
        digest_summary(digest)
    )
}

/// Read-and-stamp the due periodic impact digest for the envelope being built.
/// Returns `None` in CI or when suggestions are disabled, WITHOUT consuming the
/// cadence stamp, so the digest is never burned by a surface that will not
/// show it.
#[must_use]
pub fn due_impact_digest(root: &Path) -> Option<crate::impact::ImpactDigest> {
    if !suggestions_enabled() || fallow_engine::ci_env::is_ci() {
        return None;
    }
    if !crate::combined::report_probes::may_have_due_digest(root) {
        return None;
    }
    crate::impact::take_due_digest(root)
}

/// The `scope-workspaces` ref. `None` without a git probe when suggestions
/// are disabled.
fn default_workspace_ref_for_next_step(root: &Path) -> Option<String> {
    if !suggestions_enabled() {
        return None;
    }
    crate::combined::report_probes::workspace_ref(root)
}

/// `audit-changed`: gate only the files the current branch changed. `fallow
/// audit` auto-detects its base, so no ref needs embedding. `false` without a
/// git probe when suggestions are disabled, so a run with
/// `FALLOW_SUGGESTIONS=off` starts no process for its next steps.
pub fn audit_changed_applicable(root: &Path) -> bool {
    suggestions_enabled() && crate::combined::report_probes::is_git_repo(root)
}

// ---------------------------------------------------------------------------
// Public per-command builders. Each no-ops when suggestions are disabled or the
// run is clean (no findings), so a clean run never emits `next_steps`, with one
// documented exception: a due `impact-report` digest may ride a clean run.
// ---------------------------------------------------------------------------

/// Next-steps for standalone `fallow dead-code` and `fallow architecture`.
/// `command` is the subcommand that ran; the `scope-workspaces` step names it.
/// `offer_setup` is the caller's [`setup_pointer_applicable`] result (threaded
/// as a parameter so the builders stay free of env/filesystem probes and
/// deterministic under test).
#[must_use]
pub fn build_check_next_steps(
    results: &AnalysisResults,
    root: &Path,
    offer_setup: bool,
    digest: Option<crate::impact::ImpactDigest>,
    command: &str,
) -> Vec<NextStep> {
    let workspace_ref = default_workspace_ref_for_next_step(root);
    // `fallow architecture` records its own command when it loads a baseline,
    // so the `recheck-baseline` step reruns the command that ran.
    let loaded_baseline = crate::output_runtime::loaded_baseline_for(command);
    build_dead_code_next_steps_contract(DeadCodeNextStepsInput {
        flags: fallow_types::flag_set!(DeadCodeNextStepsInputFlags {
            SUGGESTIONS_ENABLED: suggestions_enabled(),
            OFFER_SETUP: offer_setup,
            AUDIT_CHANGED: audit_changed_applicable(root),
            HAS_EXTERNAL_PLUGINS: has_external_plugins(root),
        }),
        results,
        root,
        impact_digest: digest.map(impact_counts),
        workspace_ref: workspace_ref.as_deref(),
        baseline_recheck: loaded_baseline.as_ref().and_then(baseline_recheck_input),
        command,
    })
}

/// The `recheck-baseline` input for a baseline this process recorded at load
/// time, in the borrowed shape the contract builders take.
///
/// `None` when the step's command would inherit the diff from the environment:
/// the command carries `--baseline` and nothing else, so with
/// `FALLOW_DIFF_FILE` exported it narrows again and offers itself again.
fn baseline_recheck_input(
    loaded: &crate::output_runtime::LoadedBaselineRecheck,
) -> Option<fallow_output::BaselineRecheckInput<'_>> {
    let diff_file_exported = std::env::var_os("FALLOW_DIFF_FILE").is_some_and(|v| !v.is_empty());
    recheck_input_unless_diff_survives(loaded, diff_file_exported)
}

fn recheck_input_unless_diff_survives(
    loaded: &crate::output_runtime::LoadedBaselineRecheck,
    diff_file_exported: bool,
) -> Option<fallow_output::BaselineRecheckInput<'_>> {
    if diff_file_exported
        && loaded
            .scope_reasons
            .contains(fallow_output::ScopeReason::Diff)
    {
        return None;
    }
    Some(fallow_output::BaselineRecheckInput {
        command: loaded.command,
        path: &loaded.path,
        baseline_entries: loaded.baseline_entries,
        scope_reasons: loaded.scope_reasons,
        saved_mode: loaded.saved_mode,
    })
}

/// Whether the project declares any auto-discovered external plugin
/// (`fallow-plugin-*` files or `.fallow/plugins/`). A cheap readdir probe used
/// to route the agent to `fallow config plugins` when files are also unused.
fn has_external_plugins(root: &Path) -> bool {
    crate::combined::report_probes::has_external_plugins(root)
}

/// Next-steps for standalone `fallow health`. See [`build_check_next_steps`]
/// for the `offer_setup` parameter contract.
#[must_use]
pub fn health_next_steps_input<'a>(
    report: &HealthReport,
    root: &Path,
    offer_setup: bool,
    digest: Option<crate::impact::ImpactDigest>,
    loaded_baseline: Option<&'a crate::output_runtime::LoadedBaselineRecheck>,
) -> HealthNextStepsInput<'a> {
    fallow_output::build_health_next_steps_input(
        report,
        suggestions_enabled(),
        offer_setup,
        digest.map(impact_counts),
        audit_changed_applicable(root),
        loaded_baseline.and_then(baseline_recheck_input),
    )
}

/// The baseline `fallow health` recorded at load time, held by the caller so
/// the borrowed input outlives the builder call.
#[must_use]
pub fn loaded_health_baseline() -> Option<crate::output_runtime::LoadedBaselineRecheck> {
    crate::output_runtime::loaded_baseline_for("health")
}

/// Next-steps for standalone `fallow duplication`. See [`build_check_next_steps`]
/// for the `offer_setup` parameter contract.
#[must_use]
pub fn build_duplication_next_steps(
    payload: &DuplicationReportPayload<EngineCloneMetadata>,
    root: &Path,
    offer_setup: bool,
    digest: Option<crate::impact::ImpactDigest>,
) -> Vec<NextStep> {
    let clone_fingerprints = payload
        .clone_groups
        .iter()
        .map(|group| group.fingerprint.as_str())
        .collect::<Vec<_>>();
    let loaded_baseline = crate::output_runtime::loaded_baseline_for("duplication");
    build_duplication_next_steps_contract(DuplicationNextStepsInput {
        suggestions_enabled: suggestions_enabled(),
        clone_fingerprints: &clone_fingerprints,
        offer_setup,
        impact_digest: digest.map(impact_counts),
        audit_changed: audit_changed_applicable(root),
        baseline_recheck: loaded_baseline.as_ref().and_then(baseline_recheck_input),
    })
}

/// Aggregated next-steps for bare `fallow` (combined). Candidates are pushed in
/// priority order, then capped. `trace-unused-export` leads because it is the
/// highest-value verification path; `scope-workspaces` is boosted above the
/// trace-clone / complexity tier so big-repo runs that trigger everything still
/// surface the rare monorepo-scoping capability instead of always dropping it
/// under the cap. `audit-changed` is last (broadly applicable, least specific).
#[must_use]
pub fn build_combined_next_steps(
    results: Option<&AnalysisResults>,
    duplication: Option<&DuplicationReportPayload<EngineCloneMetadata>>,
    health: Option<&HealthReport>,
    root: &Path,
    offer_setup: bool,
    digest: Option<crate::impact::ImpactDigest>,
) -> Vec<NextStep> {
    let clone_fingerprints = duplication
        .map(|payload| {
            payload
                .clone_groups
                .iter()
                .map(|group| group.fingerprint.as_str())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    build_combined_next_steps_with_fingerprints(
        results,
        &clone_fingerprints,
        health,
        root,
        offer_setup,
        digest,
    )
}

#[must_use]
pub fn build_combined_next_steps_with_fingerprints(
    results: Option<&AnalysisResults>,
    clone_fingerprints: &[&str],
    health: Option<&HealthReport>,
    root: &Path,
    offer_setup: bool,
    digest: Option<crate::impact::ImpactDigest>,
) -> Vec<NextStep> {
    let workspace_ref = default_workspace_ref_for_next_step(root);
    // A combined run baselines its dead-code sub-pass only, which records itself
    // under that command's name, so this is the lookup and the step names
    // `fallow dead-code`. Without it a combined run with a narrowed scope was the
    // one shape that loaded a baseline and offered no way to judge it.
    let loaded_baseline = crate::output_runtime::loaded_baseline_for("dead-code");
    build_combined_next_steps_contract(&CombinedNextStepsInput {
        flags: fallow_types::flag_set!(CombinedNextStepsInputFlags {
            SUGGESTIONS_ENABLED: suggestions_enabled(),
            HAS_DEAD_CODE_FINDINGS: results.is_some_and(|r| r.total_findings() > 0),
            HAS_COMPLEXITY_FINDINGS: health.is_some_and(|h| !h.findings.is_empty()),
            OFFER_SETUP: offer_setup,
            AUDIT_CHANGED: audit_changed_applicable(root),
            HAS_EXTERNAL_PLUGINS: has_external_plugins(root),
            HAS_UNUSED_FILES: results.is_some_and(|r| !r.unused_files.is_empty()),
        }),
        trace_unused_export: results.and_then(|r| trace_unused_export_input(r, root)),
        workspace_ref: workspace_ref.as_deref(),
        clone_fingerprints,
        impact_digest: digest.map(impact_counts),
        baseline_recheck: loaded_baseline.as_ref().and_then(baseline_recheck_input),
    })
}

/// Next-steps for `fallow audit`. No `audit-changed` (audit IS the changed
/// scope) and no `scope-workspaces` (audit already gates the change). The
/// `check` tuple carries the changed-file analysis results plus the project root
/// so the trace anchor is made root-relative the same way every other surface
/// does it (in-memory finding paths are absolute; the wire form is relative).
#[must_use]
#[cfg(test)]
fn build_audit_next_steps(
    check: Option<(&AnalysisResults, &Path)>,
    complexity: Option<&HealthReport>,
) -> Vec<NextStep> {
    fallow_output::build_audit_next_steps(&fallow_output::build_audit_next_steps_input(
        check,
        complexity,
        suggestions_enabled(),
    ))
}

/// The single highest-priority next-step for the human `Next:` line, computed
/// from the same candidates and ordering as the combined JSON array so a human
/// and an agent on the same run never see a contradictory top step. The `setup`
/// pointer is deliberately excluded here (`offer_setup: false`): humans get the
/// dedicated prose [`setup_hint`] line instead, so the `Next:` slot always
/// shows an analysis follow-up.
#[must_use]
pub fn top_combined_next_step(
    results: Option<&AnalysisResults>,
    duplication: Option<&DuplicationReportPayload<EngineCloneMetadata>>,
    health: Option<&HealthReport>,
    root: &Path,
) -> Option<NextStep> {
    build_combined_next_steps(results, duplication, health, root, false, None)
        .into_iter()
        .next()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_output::build_health_next_steps as build_health_next_steps_contract;
    use fallow_output::{
        ComplexityViolation, ExceededThreshold, FindingSeverity, HealthFinding, HealthReport,
    };
    use fallow_types::duplication::{
        CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
    };
    use fallow_types::output_dead_code::UnusedExportFinding;
    use fallow_types::results::{AnalysisResults, UnusedExport};

    use super::*;

    #[test]
    fn setup_hint_uses_npx_when_npm_exec_started_fallow() {
        let hint = setup_hint_for(Some("exec"));
        assert!(hint.contains("`npx fallow init`"), "{hint}");
        assert!(
            hint.contains("`npx fallow setup agent install --dry-run`"),
            "{hint}"
        );
        assert!(hint.contains("`npx fallow init --decline`"), "{hint}");
    }

    #[test]
    fn setup_hint_uses_bare_fallow_outside_npm_exec() {
        for command in [None, Some("run-script"), Some("")] {
            let hint = setup_hint_for(command);
            assert!(!hint.contains("npx"), "{command:?}: {hint}");
            assert!(hint.contains("`fallow init`"), "{command:?}: {hint}");
        }
    }

    fn build_dead_code_next_steps(
        results: &AnalysisResults,
        root: &Path,
        offer_setup: bool,
        digest: Option<crate::impact::ImpactDigest>,
    ) -> Vec<NextStep> {
        build_check_next_steps(results, root, offer_setup, digest, "dead-code")
    }

    fn loaded_baseline(
        reason: fallow_output::ScopeReason,
    ) -> crate::output_runtime::LoadedBaselineRecheck {
        crate::output_runtime::LoadedBaselineRecheck {
            command: "dead-code",
            path: "baseline.json".to_string(),
            baseline_entries: 3,
            scope_reasons: fallow_output::BaselineScopeReasons::empty().with(reason),
            saved_mode: fallow_output::BaselineMode::default(),
        }
    }

    #[test]
    fn recheck_is_withheld_when_the_environment_would_narrow_the_rerun_again() {
        let diff = loaded_baseline(fallow_output::ScopeReason::Diff);
        assert!(recheck_input_unless_diff_survives(&diff, true).is_none());
        assert!(recheck_input_unless_diff_survives(&diff, false).is_some());
    }

    #[test]
    fn an_exported_diff_file_does_not_withhold_a_recheck_for_another_channel() {
        let file = loaded_baseline(fallow_output::ScopeReason::File);
        assert!(recheck_input_unless_diff_survives(&file, true).is_some());
    }

    fn unused_export(path: &str, name: &str) -> UnusedExportFinding {
        UnusedExportFinding::with_actions(UnusedExport {
            path: PathBuf::from(path),
            export_name: name.to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        })
    }

    fn results_with_exports(exports: Vec<UnusedExportFinding>) -> AnalysisResults {
        AnalysisResults {
            unused_exports: exports,
            ..AnalysisResults::default()
        }
    }

    fn clone_instance(path: &str, fragment: &str) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(path),
            start_line: 1,
            end_line: 8,
            start_col: 0,
            end_col: 0,
            fragment: fragment.to_string(),
            added: None,
            token_end: None,
        }
    }

    fn duplication_payload() -> DuplicationReportPayload<EngineCloneMetadata> {
        let group = CloneGroup {
            instances: vec![
                clone_instance("/project/src/a.ts", "export const shared = 1;"),
                clone_instance("/project/src/b.ts", "export const shared = 1;"),
            ],
            token_count: 20,
            line_count: 8,
            similarity: None,
            ..Default::default()
        };
        DuplicationReportPayload::<EngineCloneMetadata>::from_report(&DuplicationReport {
            clone_groups: vec![group],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        })
    }

    fn health_report_with_finding() -> HealthReport {
        HealthReport {
            findings: vec![HealthFinding::from(ComplexityViolation {
                path: PathBuf::from("/project/src/hot.ts"),
                name: "hot".to_string(),
                line: 1,
                col: 0,
                cyclomatic: 21,
                standard_cyclomatic: None,
                cognitive: 16,
                line_count: 42,
                param_count: 0,
                react_hook_count: 0,
                react_jsx_max_depth: 0,
                react_prop_count: 0,
                react_hook_profile: None,
                exceeded: ExceededThreshold::Both,
                effective_severity: None,
                severity: FindingSeverity::High,
                crap: None,
                mutation: None,
                coverage_pct: None,
                coverage_tier: None,
                coverage_source: None,
                inherited_from: None,
                component_rollup: None,
                contributions: Vec::new(),
                effective_thresholds: None,
                threshold_source: None,
                override_comment_line: None,
                max_file_lines: None,
            })],
            ..HealthReport::default()
        }
    }

    fn assert_valid(step: &NextStep) {
        const MUTATING_VERBS: [&str; 5] = ["fix", "init", "hooks", "migrate", "cache"];

        assert!(
            !step.command.contains('<') && !step.command.contains('>'),
            "command must be placeholder-free: {}",
            step.command
        );
        assert!(
            !step
                .command
                .split_whitespace()
                .any(|token| MUTATING_VERBS.contains(&token)),
            "command must be read-only: {}",
            step.command
        );
    }

    #[test]
    fn audit_next_steps_emit_runnable_relative_trace_command() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![unused_export("/project/src/util.ts", "foo")]);
        let steps = build_audit_next_steps(Some((&results, &root)), None);

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id, "trace-unused-export");
        assert_eq!(steps[0].command, "fallow dead-code --trace=src/util.ts:foo");
        assert_valid(&steps[0]);
    }

    #[test]
    fn audit_next_steps_select_deterministic_trace_target() {
        let root = PathBuf::from("/project");
        let forward = results_with_exports(vec![
            unused_export("/project/src/b.ts", "beta"),
            unused_export("/project/src/a.ts", "alpha"),
        ]);
        let reverse = results_with_exports(vec![
            unused_export("/project/src/a.ts", "alpha"),
            unused_export("/project/src/b.ts", "beta"),
        ]);
        let a = build_audit_next_steps(Some((&forward, &root)), None);
        let b = build_audit_next_steps(Some((&reverse, &root)), None);
        assert_eq!(a[0].command, b[0].command);
        assert_eq!(a[0].command, "fallow dead-code --trace=src/a.ts:alpha");
    }

    #[test]
    fn clean_run_emits_no_next_steps() {
        let root = PathBuf::from("/project");
        let results = AnalysisResults::default();
        assert!(build_dead_code_next_steps(&results, &root, true, None).is_empty());
    }

    #[test]
    fn setup_pointer_gate_ignores_nonexistent_roots() {
        assert!(!setup_pointer_applicable(Path::new(
            "/fallow-test-project-does-not-exist"
        )));
    }

    #[test]
    fn setup_pointer_leads_when_offered() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![unused_export("/project/src/a.ts", "alpha")]);
        let steps = build_dead_code_next_steps(&results, &root, true, None);
        assert_eq!(steps.first().map(|s| s.id.as_str()), Some("setup"));
        let steps = build_dead_code_next_steps(&results, &root, false, None);
        assert!(steps.iter().all(|s| s.id != "setup"));
    }

    #[test]
    fn human_top_step_never_surfaces_setup() {
        let results = results_with_exports(vec![unused_export("/project/src/a.ts", "alpha")]);
        let top = top_combined_next_step(Some(&results), None, None, Path::new("/project"));
        if let Some(step) = top {
            assert_ne!(step.id, "setup");
        }
    }

    fn digest(containment: usize, resolved: usize) -> crate::impact::ImpactDigest {
        crate::impact::ImpactDigest {
            containment_count: containment,
            resolved_total: resolved,
        }
    }

    #[test]
    fn due_digest_rides_a_clean_run() {
        let root = PathBuf::from("/project");
        let results = AnalysisResults::default();
        let steps = build_dead_code_next_steps(&results, &root, true, Some(digest(2, 0)));
        assert_eq!(steps.len(), 1, "clean run carries ONLY the digest");
        assert_eq!(steps[0].id, "impact-report");
    }

    #[test]
    fn digest_follows_setup_on_dirty_runs() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![unused_export("/project/src/a.ts", "alpha")]);
        let steps = build_dead_code_next_steps(&results, &root, true, Some(digest(2, 3)));
        let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids[0], "setup");
        assert_eq!(ids[1], "impact-report");
    }

    #[test]
    fn health_steps_keep_complexity_breakdown_from_output_contract() {
        let report = health_report_with_finding();
        let steps = build_health_next_steps_contract(health_next_steps_input(
            &report,
            Path::new("/project"),
            false,
            None,
            None,
        ));
        let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();

        assert_eq!(ids, ["complexity-breakdown"]);
        assert_valid(&steps[0]);
    }

    #[test]
    fn health_next_steps_input_feeds_output_contract_builder() {
        let report = health_report_with_finding();
        let input = health_next_steps_input(
            &report,
            Path::new("/project"),
            true,
            Some(digest(2, 1)),
            None,
        );

        assert!(
            input
                .flags
                .contains(fallow_output::HealthNextStepsInputFlags::SUGGESTIONS_ENABLED)
        );
        assert!(
            input
                .flags
                .contains(fallow_output::HealthNextStepsInputFlags::HAS_FINDINGS)
        );
        assert!(
            input
                .flags
                .contains(fallow_output::HealthNextStepsInputFlags::OFFER_SETUP)
        );
        assert_eq!(
            input.impact_digest,
            Some(ImpactDigestCounts {
                containment_count: 2,
                resolved_total: 1,
            })
        );

        let steps = build_health_next_steps_contract(input);
        let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["setup", "impact-report", "complexity-breakdown"]);
    }

    #[test]
    fn duplication_next_steps_route_payload_fingerprints_to_output_contract() {
        let payload = duplication_payload();

        let steps = build_duplication_next_steps(&payload, Path::new("/project"), false, None);

        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id, "trace-clone");
        assert!(
            steps[0]
                .command
                .starts_with("fallow duplication --trace dup:")
        );
        assert_valid(&steps[0]);
    }

    #[test]
    fn combined_next_steps_route_payload_facts_to_output_contract() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![
            unused_export("/project/src/b.ts", "beta"),
            unused_export("/project/src/a.ts", "alpha"),
        ]);
        let payload = duplication_payload();
        let report = health_report_with_finding();

        let steps = build_combined_next_steps(
            Some(&results),
            Some(&payload),
            Some(&report),
            &root,
            true,
            Some(digest(2, 1)),
        );
        let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();

        assert_eq!(ids, ["setup", "impact-report", "trace-unused-export"]);
        assert_eq!(steps[2].command, "fallow dead-code --trace=src/a.ts:alpha");
        for step in &steps {
            assert_valid(step);
        }
    }

    #[test]
    fn audit_next_steps_route_payload_facts_to_output_contract() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![
            unused_export("/project/src/b.ts", "beta"),
            unused_export("/project/src/a.ts", "alpha"),
        ]);
        let report = health_report_with_finding();

        let steps = build_audit_next_steps(Some((&results, &root)), Some(&report));
        let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();

        assert_eq!(ids, ["trace-unused-export", "complexity-breakdown"]);
        assert_eq!(steps[0].command, "fallow dead-code --trace=src/a.ts:alpha");
        for step in &steps {
            assert_valid(step);
        }
    }

    #[test]
    fn impact_digest_line_renders_counters() {
        let line = impact_digest_line(digest(2, 1));
        assert_eq!(
            line,
            "Impact: 2 commits contained at the gate, 1 finding resolved (details: `fallow project impact`)."
        );
    }

    #[test]
    fn suggestions_enabled_parses_off_values() {
        for off in ["off", "0", "false", "no", "disabled", "OFF", " Off "] {
            assert!(!suggestions_enabled_from(Some(off)), "{off} should disable");
        }
        for on in ["on", "1", "true", "", "yes"] {
            assert!(suggestions_enabled_from(Some(on)), "{on} should enable");
        }
        assert!(suggestions_enabled_from(None), "default is enabled");
    }

    #[test]
    fn every_emitted_command_is_runnable_and_read_only() {
        // Exercise CLI adapters and assert the output-owned command contracts.
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![unused_export("/project/src/a.ts", "alpha")]);
        let payload = duplication_payload();
        let report = health_report_with_finding();
        let mut all = Vec::new();
        all.extend(build_audit_next_steps(Some((&results, &root)), None));
        all.extend(build_dead_code_next_steps(
            &results,
            &root,
            true,
            Some(digest(2, 1)),
        ));
        all.extend(build_duplication_next_steps(&payload, &root, false, None));
        all.extend(build_health_next_steps_contract(health_next_steps_input(
            &report, &root, false, None, None,
        )));
        all.extend(build_combined_next_steps(
            Some(&results),
            Some(&payload),
            Some(&report),
            &root,
            true,
            Some(digest(2, 1)),
        ));
        assert!(!all.is_empty());
        for step in &all {
            assert_valid(step);
        }
    }

    #[test]
    fn dead_code_steps_capped_at_three() {
        let root = PathBuf::from("/project");
        let results = results_with_exports(vec![unused_export("/project/src/a.ts", "alpha")]);
        // Even if git/workspaces/setup add candidates, the cap holds.
        let steps = build_dead_code_next_steps(&results, &root, true, None);
        assert!(steps.len() <= 3);
    }
}
