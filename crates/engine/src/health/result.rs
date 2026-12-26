//! Health result assembly helpers.

use crate::health::HealthExecutionFlags;
use std::time::Duration;

use fallow_config::{PartialRulesConfig, ResolvedConfig, Severity};
use fallow_output::{HealthGrouping, HealthReport, HealthTimings};
use fallow_types::discover::DiscoveredFile;
use fallow_types::workspace::WorkspaceDiagnostic;

use crate::results::HealthAnalysisResult;

use super::HealthExecutionOptions;
use super::css_analytics::{
    CssAnalyticsReportInput, HealthDeltaMode, HealthScanCtx, StylingAnalysisArtifacts,
    compute_css_analytics_report_with_delta,
};
use super::pipeline::HealthScope;

pub(super) struct HealthOutputParts {
    pub(super) report: HealthReport,
    pub(super) grouping: Option<HealthGrouping>,
    pub(super) timings: Option<HealthTimings>,
    pub(super) coverage_gaps_has_findings: bool,
    pub(super) coverage_gaps_has_error_findings: bool,
    pub(super) judged_threshold_overrides: Option<Vec<fallow_output::ThresholdOverrideState>>,
    pub(super) findings_gate: crate::results::HealthFindingsGate,
    pub(super) unmeasured_score_points: f64,
}

struct HealthReportSideEffectsInput<'a> {
    opts: &'a HealthExecutionOptions<'a>,
    report: &'a mut HealthReport,
    files: &'a [DiscoveredFile],
    /// The per-file extraction output (always present, graph-independent). Used by
    /// the `--css` path to derive the CSS-in-JS design-token blast-radius from
    /// imports + member accesses without a resolved graph (Phase 3d).
    modules: &'a [fallow_types::extract::ModuleInfo],
    config: &'a ResolvedConfig,
    workspaces: &'a [fallow_config::WorkspaceInfo],
    ignore_set: &'a globset::GlobSet,
    changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    dead_code_results: Option<&'a fallow_types::results::AnalysisResults>,
    styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    delta_mode: Option<HealthDeltaMode<'a>>,
}

pub(super) struct HealthFinalizeInput<'a, R> {
    pub(super) opts: &'a HealthExecutionOptions<'a>,
    pub(super) config: ResolvedConfig,
    pub(super) files: &'a [DiscoveredFile],
    pub(super) modules: &'a [fallow_types::extract::ModuleInfo],
    pub(super) scope: HealthScope<'a, R>,
    pub(super) output: HealthOutputParts,
    pub(super) elapsed: Duration,
    pub(super) should_fail_on_coverage_gaps: bool,
    pub(super) dead_code_results: Option<&'a fallow_types::results::AnalysisResults>,
    pub(super) styling_artifacts: Option<&'a StylingAnalysisArtifacts>,
    pub(super) workspaces: &'a [fallow_config::WorkspaceInfo],
    pub(super) workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    pub(super) delta_mode: Option<HealthDeltaMode<'a>>,
}

struct HealthResultInput<R> {
    config: ResolvedConfig,
    report: HealthReport,
    branching_by_file: super::BranchingByFile,
    split_facts_by_file: super::SplitFactsByFile,
    grouping: Option<HealthGrouping>,
    group_resolver: Option<R>,
    elapsed: Duration,
    timings: Option<HealthTimings>,
    coverage_gaps_has_findings: bool,
    coverage_gaps_has_error_findings: bool,
    should_fail_on_coverage_gaps: bool,
    workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    judged_threshold_overrides: Option<Vec<fallow_output::ThresholdOverrideState>>,
    findings_gate: crate::results::HealthFindingsGate,
    unmeasured_score_points: f64,
}

pub(super) fn finalize_health_result<R>(
    input: HealthFinalizeInput<'_, R>,
) -> HealthAnalysisResult<R> {
    let HealthFinalizeInput {
        opts,
        config,
        files,
        modules,
        scope,
        output,
        elapsed,
        should_fail_on_coverage_gaps,
        dead_code_results,
        styling_artifacts,
        workspaces,
        workspace_diagnostics,
        delta_mode,
    } = input;
    let HealthOutputParts {
        mut report,
        grouping,
        timings,
        coverage_gaps_has_findings,
        coverage_gaps_has_error_findings,
        judged_threshold_overrides,
        mut findings_gate,
        unmeasured_score_points,
    } = output;

    // The caller captured `workspace_diagnostics` before the analysis started,
    // so the pipeline's own degraded inputs (scoring, churn, ownership, trend,
    // coverage provenance) are only in the registry at this point. One merge
    // here reaches every route, CLI and programmatic, rather than threading a
    // mutable list through five call chains (issue #2689).
    //
    // A registry read is safe for these and not for the walk-recorded kinds the
    // comments in this crate warn about: health-stage entries have a single
    // writer per run and are not produced under `rayon::join`, so the read
    // cannot answer "whichever pass wrote last".
    //
    // The capture happens before `clear_health_stage_diagnostics` runs, on every
    // route, so in a long-lived process (watch mode, the engine session, the MCP
    // server) it still holds the PREVIOUS run's health-stage entries. Dropping
    // them here makes the registry read the single source for these kinds, so a
    // coverage file that has since been deleted or a CODEOWNERS that has since
    // been fixed stops being reported for the life of the process. Nothing else
    // records them, and the pipeline records this run's after the capture, so
    // the filter can take nothing this run produced.
    let mut captured = workspace_diagnostics;
    captured.retain(|diagnostic| !diagnostic.kind.is_health_stage());
    let workspace_diagnostics = fallow_types::workspace::merge_workspace_diagnostics(
        captured,
        fallow_config::health_stage_workspace_diagnostics(&config),
    );

    finalize_health_report_side_effects(&mut HealthReportSideEffectsInput {
        opts,
        report: &mut report,
        files,
        modules,
        config: &config,
        workspaces,
        ignore_set: &scope.ignore_set,
        changed_files: scope.changed_files.as_ref(),
        ws_roots: scope.ws_roots.as_ref(),
        dead_code_results,
        styling_artifacts,
        delta_mode,
    });

    findings_gate.invalid_threshold_overrides = report
        .threshold_findings
        .iter()
        .filter(|row| row.blocks())
        .count();
    if !opts.flags.contains(HealthExecutionFlags::COMPLEXITY) {
        report.threshold_findings.clear();
    } else if let Some(top) = opts.top {
        report.threshold_findings.truncate(top);
    }

    let split_facts_by_file =
        super::split_facts_by_file(files, modules, scope.changed_files.as_ref(), &report);
    build_health_result(HealthResultInput {
        config,
        report,
        branching_by_file: super::branching_by_file(files, modules),
        split_facts_by_file,
        grouping,
        group_resolver: scope.group_resolver,
        elapsed,
        timings,
        coverage_gaps_has_findings,
        coverage_gaps_has_error_findings,
        should_fail_on_coverage_gaps,
        workspace_diagnostics,
        judged_threshold_overrides,
        findings_gate,
        unmeasured_score_points,
    })
}

fn finalize_health_report_side_effects(input: &mut HealthReportSideEffectsInput<'_>) {
    if input.opts.flags.contains(HealthExecutionFlags::CSS) {
        let css_deep = input.opts.flags.contains(HealthExecutionFlags::CSS_DEEP);
        let scan_changed_files = if css_deep { None } else { input.changed_files };
        let output_changed_files = css_deep.then_some(input.changed_files).flatten();
        let delta_mode = input.delta_mode.take();
        let source_overrides = delta_mode.as_ref().and_then(HealthDeltaMode::base_sources);
        let computation = compute_css_analytics_report_with_delta(CssAnalyticsReportInput {
            files: input.files,
            modules: input.modules,
            ctx: HealthScanCtx {
                config: input.config,
                ignore_set: input.ignore_set,
                changed_files: scan_changed_files,
                output_changed_files,
                ws_roots: input.ws_roots,
            },
            css_deep,
            workspaces: Some(input.workspaces),
            styling_artifacts: input.styling_artifacts,
            delta_mode,
        });
        input.report.styling_health = computation.as_ref().map(|computation| {
            super::styling_score::compute_styling_health_with_inputs(
                &computation.report,
                &computation.scoring_inputs,
            )
        });
        let (css_analytics, scoped_unused_definitions) = match computation {
            Some(computation) => (
                Some(computation.report),
                Some(computation.scoped_unused_definitions),
            ),
            None => (None, None),
        };
        input.report.css_analytics = css_analytics;
        // Graduation (chunk 2): map the descriptive css candidates into first-class
        // styling findings, honoring inline suppression at production time. Styling
        // stays in its own domain (HealthReport), not the dead-code AnalysisResults.
        input.report.styling_findings = build_styling_findings(&StylingFindingsInput {
            css: input.report.css_analytics.as_ref(),
            scoped_unused_definitions: scoped_unused_definitions.as_ref(),
            modules: input.modules,
            files: input.files,
            config: input.config,
            include_cross_file_reachability: css_deep,
            dead_code_results: input.dead_code_results,
            source_overrides,
        });
    }
}

struct StylingFindingsInput<'a> {
    css: Option<&'a fallow_output::CssAnalyticsReport>,
    scoped_unused_definitions:
        Option<&'a rustc_hash::FxHashMap<String, Vec<fallow_extract::sfc_css::ScopedUnusedClass>>>,
    modules: &'a [fallow_types::extract::ModuleInfo],
    files: &'a [DiscoveredFile],
    config: &'a ResolvedConfig,
    include_cross_file_reachability: bool,
    dead_code_results: Option<&'a fallow_types::results::AnalysisResults>,
    source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

/// Graduate the descriptive css candidates into first-class `StylingFinding`s.
/// Honors inline suppression (`// fallow-ignore-next-line css-token-drift` /
/// `-file`) at production time, matched by the candidate's relative path against
/// the module's parsed suppressions. First family: `css-token-drift` (Tailwind
/// arbitrary values = hardcoded-instead-of-token). Default severity `warn` is
/// applied downstream; the finding is verdict-neutral by default.
fn build_styling_findings(input: &StylingFindingsInput<'_>) -> Vec<fallow_output::StylingFinding> {
    let &StylingFindingsInput {
        css,
        scoped_unused_definitions,
        modules,
        files,
        config,
        include_cross_file_reachability,
        dead_code_results,
        source_overrides,
    } = input;
    let Some(css) = css else {
        return Vec::new();
    };

    let suppressions = StylingSuppressionIndex::new(modules, files, &config.root);
    let ctx = StylingFindingContext {
        css,
        scoped_unused_definitions,
        config,
        include_cross_file_reachability,
        suppressions: &suppressions,
        source_overrides,
    };
    let mut findings = Vec::new();

    append_css_token_drift_findings(&mut findings, &ctx);
    append_css_duplicate_block_findings(&mut findings, &ctx);
    append_css_selector_complexity_findings(&mut findings, &ctx);
    append_css_dead_surface_findings(&mut findings, &ctx, dead_code_results);
    append_css_broken_reference_findings(&mut findings, &ctx);
    apply_styling_rule_overrides(&mut findings, config);

    findings
}

/// The `overrides[].rules` field of the rule that owns a styling finding
/// `code`.
fn styling_override_rule(code: &str) -> Option<fn(&PartialRulesConfig) -> Option<Severity>> {
    match code {
        "css-token-drift" => Some(|rules| rules.css_token_drift),
        "css-duplicate-block" => Some(|rules| rules.css_duplicate_block),
        "css-selector-complexity" => Some(|rules| rules.css_selector_complexity),
        "css-dead-surface" => Some(|rules| rules.css_dead_surface),
        "css-broken-reference" => Some(|rules| rules.css_broken_reference),
        _ => None,
    }
}

/// Resolve `overrides[].rules` for the path of each styling finding. `off`
/// removes the finding. `warn` and `error` set its `effective_severity`.
///
/// A duplicate block finding resolves for the path of the occurrence that it
/// names, as the suppression comment does.
///
/// When the top-level rule is `off`, the finding builder adds no finding of
/// the rule, so an override cannot raise one. Fallow reports such an
/// override as `override-rule-ineffective` with the `base-rule-off` reason.
fn apply_styling_rule_overrides(
    findings: &mut Vec<fallow_output::StylingFinding>,
    config: &ResolvedConfig,
) {
    if config.overrides.is_empty() {
        return;
    }
    findings.retain_mut(|finding| {
        let Some(rule) = styling_override_rule(&finding.code) else {
            return true;
        };
        match config.override_severity_for_path(std::path::Path::new(&finding.path), rule) {
            None => true,
            Some(Severity::Off) => false,
            Some(severity) => {
                finding.effective_severity = styling_finding_severity(severity);
                true
            }
        }
    });
}

struct StylingSuppressionIndex<'a> {
    by_rel_path: rustc_hash::FxHashMap<String, &'a [fallow_types::suppress::Suppression]>,
}

impl<'a> StylingSuppressionIndex<'a> {
    fn new(
        modules: &'a [fallow_types::extract::ModuleInfo],
        files: &[DiscoveredFile],
        root: &std::path::Path,
    ) -> Self {
        let path_by_id: rustc_hash::FxHashMap<_, _> =
            files.iter().map(|f| (f.id, f.path.as_path())).collect();
        let mut by_rel_path = rustc_hash::FxHashMap::default();
        for module in modules {
            if module.suppressions.is_empty() {
                continue;
            }
            if let Some(abs) = path_by_id.get(&module.file_id)
                && let Some(rel) = super::runtime_filter::relative_to_root(abs, root)
            {
                by_rel_path.insert(rel, module.suppressions.as_slice());
            }
        }
        Self { by_rel_path }
    }

    fn contains(&self, path: &str, line: u32, kind: fallow_types::suppress::Rule) -> bool {
        self.by_rel_path.get(path).is_some_and(|supps| {
            fallow_types::suppress::is_file_suppressed(supps, kind)
                || fallow_types::suppress::is_suppressed(supps, line, kind)
        })
    }
}

struct StylingFindingContext<'a, 's> {
    css: &'a fallow_output::CssAnalyticsReport,
    scoped_unused_definitions:
        Option<&'a rustc_hash::FxHashMap<String, Vec<fallow_extract::sfc_css::ScopedUnusedClass>>>,
    config: &'a ResolvedConfig,
    include_cross_file_reachability: bool,
    suppressions: &'s StylingSuppressionIndex<'a>,
    source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

impl StylingFindingContext<'_, '_> {
    fn is_suppressed(&self, path: &str, line: u32, kind: fallow_types::suppress::Rule) -> bool {
        self.suppressions.contains(path, line, kind)
    }
}

fn append_css_token_drift_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if ctx.config.rules.css_token_drift == fallow_config::Severity::Off {
        return;
    }

    append_tailwind_arbitrary_value_findings(findings, ctx);
    append_cva_variant_token_drift_findings(findings, ctx);
    append_raw_style_value_findings(findings, ctx);
    append_near_duplicate_theme_token_findings(findings, ctx);
    append_near_duplicate_css_in_js_token_findings(findings, ctx);
}

fn append_tailwind_arbitrary_value_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.tailwind_arbitrary_values {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssTokenDrift,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal {
                use_paths: candidate.use_paths.clone(),
                ..fallow_output::StylingFindingInternal::default()
            },
            code: "css-token-drift".to_string(),
            sub_kind: "tailwind-arbitrary-value".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: candidate.value.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_token_drift),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::High),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::FixConfidently),
            nearest_token: None,
            fix_hint: Some(
                "Replace the one-off Tailwind arbitrary value with an existing scale token, or confirm it is intentional."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_cva_variant_token_drift_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.cva_variant_token_drifts {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssTokenDrift,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-token-drift".to_string(),
            sub_kind: "cva-variant-token-drift".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: format!(
                "{} in CVA variant: {}",
                candidate.class_token, candidate.variant_classes
            ),
            effective_severity: styling_finding_severity(ctx.config.rules.css_token_drift),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: Some(candidate.nearest_token.clone()),
            fix_hint: Some(format!(
                "Verify this CVA variant is not an intentional one-off, then reuse {} instead.",
                candidate.nearest_token.name
            )),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_raw_style_value_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.raw_style_values {
        let Some(nearest_token) = candidate.nearest_token.as_ref() else {
            continue;
        };
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssTokenDrift,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-token-drift".to_string(),
            sub_kind: "raw-style-value".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: format!(
                "{} {}: {}",
                candidate.axis, candidate.property, candidate.value
            ),
            effective_severity: styling_finding_severity(ctx.config.rules.css_token_drift),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: Some(nearest_token.clone()),
            fix_hint: Some(format!(
                "Verify the raw style value is not an intentional exception, then reuse {} instead.",
                nearest_token.name
            )),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_near_duplicate_theme_token_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if !ctx.include_cross_file_reachability {
        return;
    }
    for candidate in &ctx.css.near_duplicate_theme_tokens {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssTokenDrift,
        ) {
            continue;
        }
        let semantic_color_alias = near_duplicate_is_semantic_color_alias(candidate);
        let (confidence, agent_disposition) = if semantic_color_alias {
            (
                fallow_output::StylingFindingConfidence::Low,
                fallow_output::StylingAgentDisposition::VerifyFirst,
            )
        } else {
            (
                fallow_output::StylingFindingConfidence::High,
                fallow_output::StylingAgentDisposition::FixConfidently,
            )
        };
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-token-drift".to_string(),
            sub_kind: "near-duplicate-theme-token".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: format!("{}: {}", candidate.token, candidate.value),
            effective_severity: styling_finding_severity(ctx.config.rules.css_token_drift),
            blast_radius: None,
            confidence: Some(confidence),
            agent_disposition: Some(agent_disposition),
            nearest_token: Some(candidate.nearest_token.clone()),
            fix_hint: Some(format!(
                "Reuse {} instead of adding {} after verifying the semantic intent.",
                candidate.nearest_token.name, candidate.token
            )),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_near_duplicate_css_in_js_token_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if !ctx.include_cross_file_reachability {
        return;
    }
    for candidate in &ctx.css.near_duplicate_css_in_js_tokens {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssTokenDrift,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-token-drift".to_string(),
            sub_kind: "near-duplicate-css-in-js-token".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: format!("{}: {}", candidate.token, candidate.value),
            effective_severity: styling_finding_severity(ctx.config.rules.css_token_drift),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: Some(candidate.nearest_token.clone()),
            fix_hint: Some(format!(
                "Verify this CSS-in-JS token is not an intentional semantic alias, then reuse {} instead of adding {}.",
                candidate.nearest_token.name, candidate.token
            )),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_css_duplicate_block_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if ctx.config.rules.css_duplicate_block == fallow_config::Severity::Off {
        return;
    }

    append_duplicate_declaration_block_findings(findings, ctx);
    append_cva_duplicate_variant_block_findings(findings, ctx);
}

/// Audit data of a duplicate block finding. The finding names one occurrence.
/// For a declaration block group, the changed-file scope picks which one. The
/// sorted distinct paths of all occurrences give each group an identity that
/// the scope and the line numbers do not change.
fn duplicate_block_internal(
    occurrences: &[fallow_output::CssBlockOccurrence],
) -> fallow_output::StylingFindingInternal {
    let mut group_paths: Vec<String> = occurrences.iter().map(|occ| occ.path.clone()).collect();
    group_paths.sort_unstable();
    group_paths.dedup();
    fallow_output::StylingFindingInternal {
        group_paths,
        ..fallow_output::StylingFindingInternal::default()
    }
}

fn append_duplicate_declaration_block_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for block in &ctx.css.duplicate_declaration_blocks {
        let Some(first) = block.occurrences.first() else {
            continue;
        };
        if ctx.is_suppressed(
            &first.path,
            first.line,
            fallow_types::suppress::Rule::CssDuplicateBlock,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: duplicate_block_internal(&block.occurrences),
            code: "css-duplicate-block".to_string(),
            sub_kind: "duplicate-declaration-block".to_string(),
            path: first.path.clone(),
            line: first.line,
            value: format!(
                "{}-declaration block repeated {} times",
                block.declaration_count, block.occurrence_count
            ),
            effective_severity: styling_finding_severity(ctx.config.rules.css_duplicate_block),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::High),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::FixConfidently),
            nearest_token: None,
            fix_hint: Some(
                "Consolidate the repeated declaration block after checking cascade order."
                    .to_string(),
            ),
            actions: block.actions.clone(),
        });
    }
}

fn append_cva_duplicate_variant_block_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for block in &ctx.css.cva_duplicate_variant_blocks {
        let Some(first) = block.occurrences.first() else {
            continue;
        };
        if ctx.is_suppressed(
            &first.path,
            first.line,
            fallow_types::suppress::Rule::CssDuplicateBlock,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: duplicate_block_internal(&block.occurrences),
            code: "css-duplicate-block".to_string(),
            sub_kind: "cva-duplicate-variant-block".to_string(),
            path: first.path.clone(),
            line: first.line,
            value: format!(
                "CVA variant class block repeated {} times: {}",
                block.occurrence_count, block.value
            ),
            effective_severity: styling_finding_severity(ctx.config.rules.css_duplicate_block),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::High),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::FixConfidently),
            nearest_token: None,
            fix_hint: Some(
                "Extract the repeated CVA variant classes into a shared base or compound variant after checking variant semantics."
                    .to_string(),
            ),
            actions: block.actions.clone(),
        });
    }
}

fn append_css_selector_complexity_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if ctx.config.rules.css_selector_complexity == fallow_config::Severity::Off {
        return;
    }

    for file in &ctx.css.files {
        for rule in &file.analytics.notable_rules {
            append_selector_complexity_finding(findings, ctx, file, rule);
        }
    }
}

fn append_selector_complexity_finding(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
    file: &fallow_output::CssFileAnalytics,
    rule: &fallow_types::extract::CssRuleMetric,
) {
    if ctx.is_suppressed(
        &file.path,
        rule.line,
        fallow_types::suppress::Rule::CssSelectorComplexity,
    ) {
        return;
    }
    let (sub_kind, value, reason) = selector_complexity_finding(rule);
    let confidence_kind =
        selector_complexity_confidence_kind(ctx.config, &file.path, rule, ctx.source_overrides);
    let (confidence, agent_disposition, fix_hint) = if let Some(kind) = confidence_kind {
        (
            fallow_output::StylingFindingConfidence::Low,
            fallow_output::StylingAgentDisposition::VerifyFirst,
            kind.fix_hint(),
        )
    } else {
        (
            fallow_output::StylingFindingConfidence::High,
            fallow_output::StylingAgentDisposition::FixConfidently,
            "Simplify the selector or rule after checking cascade impact.",
        )
    };
    findings.push(fallow_output::StylingFinding {
        internal: fallow_output::StylingFindingInternal {
            rule_selector: Some(rule.selector.clone()).filter(|selector| !selector.is_empty()),
            ..fallow_output::StylingFindingInternal::default()
        },
        code: "css-selector-complexity".to_string(),
        sub_kind: sub_kind.to_string(),
        path: file.path.clone(),
        line: rule.line,
        value,
        effective_severity: styling_finding_severity(ctx.config.rules.css_selector_complexity),
        blast_radius: None,
        confidence: Some(confidence),
        agent_disposition: Some(agent_disposition),
        nearest_token: None,
        fix_hint: Some(fix_hint.to_string()),
        actions: vec![fallow_output::CssCandidateAction::simplify_selector(reason)],
    });
}

fn append_css_dead_surface_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
    dead_code_results: Option<&fallow_types::results::AnalysisResults>,
) {
    if ctx.config.rules.css_dead_surface == fallow_config::Severity::Off {
        return;
    }

    append_dead_style_export_findings(findings, dead_code_results, ctx);
    append_scoped_unused_findings(findings, ctx);
    append_cross_file_dead_surface_findings(findings, ctx);
}

fn append_scoped_unused_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.scoped_unused {
        let (line, classes): (u32, Vec<&str>) = if let Some(definitions) = ctx
            .scoped_unused_definitions
            .and_then(|map| map.get(&candidate.path))
        {
            let surviving: Vec<&fallow_extract::sfc_css::ScopedUnusedClass> = definitions
                .iter()
                .filter(|def| {
                    !ctx.is_suppressed(
                        &candidate.path,
                        def.line.max(1),
                        fallow_types::suppress::Rule::CssDeadSurface,
                    )
                })
                .collect();
            if surviving.is_empty() {
                continue;
            }
            let first_line = surviving
                .iter()
                .map(|def| def.line.max(1))
                .min()
                .unwrap_or(1);
            let mut names: Vec<&str> = surviving.iter().map(|def| def.name.as_str()).collect();
            names.dedup();
            (first_line, names)
        } else {
            let line = candidate.line.max(1);
            if ctx.is_suppressed(
                &candidate.path,
                line,
                fallow_types::suppress::Rule::CssDeadSurface,
            ) {
                continue;
            }
            (line, candidate.classes.iter().map(String::as_str).collect())
        };
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: "scoped-unused-class".to_string(),
            path: candidate.path.clone(),
            line,
            value: format!(
                "{} scoped {} unused: {}",
                classes.len(),
                if classes.len() == 1 {
                    "class"
                } else {
                    "classes"
                },
                classes.join(", ")
            ),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no dynamic component-local use exists before removing the scoped class."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_cross_file_dead_surface_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if !ctx.include_cross_file_reachability {
        return;
    }

    append_unused_theme_token_findings(findings, ctx);
    append_unreferenced_css_class_findings(findings, ctx);
    append_unreferenced_keyframe_findings(findings, ctx);
    append_unused_font_face_findings(findings, ctx);
    append_unused_at_rule_findings(findings, ctx);
}

fn append_unused_theme_token_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unused_theme_tokens {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: "unused-theme-token".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: candidate.token.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: Some(0),
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no external or plugin consumer exists before removing the unused theme token."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_unreferenced_css_class_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unreferenced_css_classes {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: "unreferenced-css-class".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: candidate.class.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no dynamic or external markup consumer exists before removing the class."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_unreferenced_keyframe_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unreferenced_keyframes {
        if ctx.is_suppressed(
            &candidate.path,
            1,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: "unreferenced-keyframes".to_string(),
            path: candidate.path.clone(),
            line: 1,
            value: candidate.name.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no JavaScript animation reference exists before removing the keyframes."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_unused_font_face_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unused_font_faces {
        if ctx.is_suppressed(
            &candidate.path,
            1,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: "unused-font-face".to_string(),
            path: candidate.path.clone(),
            line: 1,
            value: candidate.family.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no inline style or JavaScript font-family use exists before removing the font face."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_unused_at_rule_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unused_at_rules {
        if ctx.is_suppressed(
            &candidate.path,
            1,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: match candidate.kind {
                fallow_output::UnusedAtRuleKind::PropertyRegistration => {
                    "unused-property-registration"
                }
                fallow_output::UnusedAtRuleKind::Layer => "unused-layer",
            }
            .to_string(),
            path: candidate.path.clone(),
            line: 1,
            value: candidate.name.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify no dynamic stylesheet consumer exists before removing the at-rule."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_css_broken_reference_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    if !ctx.include_cross_file_reachability
        || ctx.config.rules.css_broken_reference == fallow_config::Severity::Off
    {
        return;
    }

    append_unresolved_class_reference_findings(findings, ctx);
    append_undefined_keyframe_findings(findings, ctx);
}

fn append_unresolved_class_reference_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.unresolved_class_references {
        if ctx.is_suppressed(
            &candidate.path,
            candidate.line,
            fallow_types::suppress::Rule::CssBrokenReference,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-broken-reference".to_string(),
            sub_kind: "unresolved-class-reference".to_string(),
            path: candidate.path.clone(),
            line: candidate.line,
            value: format!("{} -> {}", candidate.class, candidate.suggestion),
            effective_severity: styling_finding_severity(ctx.config.rules.css_broken_reference),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(format!(
                "Verify the class is not defined externally, then replace {} with {}.",
                candidate.class, candidate.suggestion
            )),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_undefined_keyframe_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    for candidate in &ctx.css.undefined_keyframes {
        let line = candidate.line.max(1);
        if ctx.is_suppressed(
            &candidate.path,
            line,
            fallow_types::suppress::Rule::CssBrokenReference,
        ) {
            continue;
        }
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-broken-reference".to_string(),
            sub_kind: "undefined-keyframes".to_string(),
            path: candidate.path.clone(),
            line,
            value: candidate.name.clone(),
            effective_severity: styling_finding_severity(ctx.config.rules.css_broken_reference),
            blast_radius: None,
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(
                "Verify the keyframes are not defined externally before fixing the animation reference."
                    .to_string(),
            ),
            actions: candidate.actions.clone(),
        });
    }
}

fn append_dead_style_export_findings(
    findings: &mut Vec<fallow_output::StylingFinding>,
    dead_code_results: Option<&fallow_types::results::AnalysisResults>,
    ctx: &StylingFindingContext<'_, '_>,
) {
    let Some(results) = dead_code_results else {
        return;
    };
    for finding in &results.unused_exports {
        let export = &finding.export;
        if export.is_type_only || export.is_re_export {
            continue;
        }
        let Some(path) = super::runtime_filter::relative_to_root(&export.path, &ctx.config.root)
        else {
            continue;
        };
        if ctx.is_suppressed(
            &path,
            export.line,
            fallow_types::suppress::Rule::CssDeadSurface,
        ) {
            continue;
        }
        let Some(surface) = classify_dead_style_export(export, ctx.source_overrides) else {
            continue;
        };
        findings.push(fallow_output::StylingFinding {
            internal: fallow_output::StylingFindingInternal::default(),
            code: "css-dead-surface".to_string(),
            sub_kind: surface.sub_kind.to_string(),
            path,
            line: export.line,
            value: format!("{} ({})", export.export_name, surface.family),
            effective_severity: styling_finding_severity(ctx.config.rules.css_dead_surface),
            blast_radius: Some(0),
            confidence: Some(fallow_output::StylingFindingConfidence::Low),
            agent_disposition: Some(fallow_output::StylingAgentDisposition::VerifyFirst),
            nearest_token: None,
            fix_hint: Some(format!(
                "Verify no dynamic styling consumer imports {} before removing the unused {} binding.",
                export.export_name, surface.family
            )),
            actions: vec![fallow_output::CssCandidateAction {
                kind: fallow_output::CssCandidateActionType::VerifyUnused,
                auto_fixable: false,
                description: format!(
                    "Confirm no dynamic import, story, test fixture, or external consumer uses the {} styling binding before removing it.",
                    export.export_name
                ),
                command: None,
            }],
        });
    }
}

struct DeadStyleExportSurface {
    sub_kind: &'static str,
    family: &'static str,
}

fn read_source_with_overrides<'a>(
    path: &std::path::Path,
    source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<std::borrow::Cow<'a, str>> {
    if let Some(text) = source_overrides.and_then(|map| map.get(path)) {
        return Some(std::borrow::Cow::Borrowed(text.as_str()));
    }
    std::fs::read_to_string(path)
        .ok()
        .map(std::borrow::Cow::Owned)
}

fn classify_dead_style_export(
    export: &fallow_types::results::UnusedExport,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<DeadStyleExportSurface> {
    let source = read_source_with_overrides(&export.path, source_overrides)?;
    let window = source_window(&source, export.line, 5);
    if window.contains("styled.") || window.contains("styled(") {
        let family = if source.contains("@emotion/styled") {
            "Emotion"
        } else {
            "styled-components"
        };
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-styled-binding",
            family,
        });
    }
    if window.contains("stylex.create(") || window.contains("stylex.create({") {
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-stylex-binding",
            family: "StyleX",
        });
    }
    if source.contains("@vanilla-extract/css")
        && (window.contains("style(") || window.contains("styleVariants("))
    {
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-vanilla-extract-binding",
            family: "vanilla-extract",
        });
    }
    if source.contains("@emotion/")
        && (window.contains("css`") || window.contains("css(") || window.contains("styled."))
    {
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-emotion-binding",
            family: "Emotion",
        });
    }
    if (source.contains("styled-system") || source.contains("@pandacss"))
        && (window.contains("css(") || window.contains("cva(") || window.contains("recipe("))
    {
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-panda-binding",
            family: "Panda CSS",
        });
    }
    if source.contains("class-variance-authority") && window.contains("cva(") {
        return Some(DeadStyleExportSurface {
            sub_kind: "unused-cva-binding",
            family: "CVA",
        });
    }
    None
}

fn source_window(source: &str, line: u32, lines: usize) -> String {
    let start = line.saturating_sub(1) as usize;
    source
        .lines()
        .skip(start)
        .take(lines)
        .collect::<Vec<_>>()
        .join("\n")
}

fn near_duplicate_is_semantic_color_alias(
    candidate: &fallow_output::NearDuplicateThemeToken,
) -> bool {
    let Some(token_name) = candidate.token.strip_prefix("--color-") else {
        return false;
    };
    let Some(nearest_name) = candidate.nearest_token.name.strip_prefix("--color-") else {
        return false;
    };
    color_token_name_is_semantic_alias(token_name)
        || color_token_name_is_semantic_alias(nearest_name)
}

fn color_token_name_is_semantic_alias(name: &str) -> bool {
    const UI_ROLES: &[&str] = &[
        "accent",
        "accent-foreground",
        "background",
        "border",
        "card",
        "card-foreground",
        "destructive",
        "destructive-foreground",
        "foreground",
        "input",
        "muted",
        "muted-foreground",
        "popover",
        "popover-foreground",
        "primary",
        "primary-foreground",
        "ring",
        "secondary",
        "secondary-foreground",
    ];
    UI_ROLES.contains(&name)
        || name.ends_with("-bg")
        || name.ends_with("-background")
        || name.ends_with("-fg")
        || name.ends_with("-foreground")
        || name.ends_with("-text")
        || name.ends_with("-border")
        || name.ends_with("-surface")
}

fn styling_finding_severity(
    severity: fallow_config::Severity,
) -> fallow_output::StylingFindingSeverity {
    match severity {
        fallow_config::Severity::Error => fallow_output::StylingFindingSeverity::Error,
        fallow_config::Severity::Warn | fallow_config::Severity::Off => {
            fallow_output::StylingFindingSeverity::Warn
        }
    }
}

fn selector_complexity_finding(
    rule: &fallow_types::extract::CssRuleMetric,
) -> (&'static str, String, &'static str) {
    if rule.specificity_a > 0 {
        return (
            "high-specificity",
            format!(
                "specificity {}-{}-{}",
                rule.specificity_a, rule.specificity_b, rule.specificity_c
            ),
            "it uses an id selector",
        );
    }
    if rule.nesting_depth >= 3 {
        return (
            "deep-nesting",
            format!("nesting depth {}", rule.nesting_depth),
            "it is deeply nested",
        );
    }
    if rule.important_count > 0 {
        return (
            "important-density",
            format!(
                "{} !important {} across {} {}",
                rule.important_count,
                if rule.important_count == 1 {
                    "declaration"
                } else {
                    "declarations"
                },
                rule.declaration_count,
                if rule.declaration_count == 1 {
                    "declaration"
                } else {
                    "declarations"
                }
            ),
            "it relies on !important",
        );
    }
    (
        "complex-selector",
        format!("selector complexity {}", rule.complexity),
        "the selector is structurally complex",
    )
}

#[derive(Clone, Copy)]
enum SelectorComplexityConfidenceKind {
    ResetOrAccessibility,
    ThirdPartyGeneratedSurface,
}

impl SelectorComplexityConfidenceKind {
    fn fix_hint(self) -> &'static str {
        match self {
            Self::ResetOrAccessibility => {
                "Verify this reset or accessibility rule is intentional before changing it."
            }
            Self::ThirdPartyGeneratedSurface => {
                "This targets a third-party generated DOM surface, so cleanup is not proven. Verify the override against the library component before changing it."
            }
        }
    }
}

fn selector_complexity_confidence_kind(
    config: &ResolvedConfig,
    path: &str,
    rule: &fallow_types::extract::CssRuleMetric,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<SelectorComplexityConfidenceKind> {
    if rule.important_count == 0 {
        return None;
    }
    let full_path = config.root.join(path);
    let source = read_source_with_overrides(&full_path, source_overrides)?;
    let target_line = usize::try_from(rule.line).unwrap_or(usize::MAX);
    let start_line = target_line.saturating_sub(8).max(1);
    let end_line = target_line.saturating_add(4);
    let mut window = String::new();
    for (idx, line) in source.lines().enumerate() {
        let line_no = idx + 1;
        if line_no >= start_line && line_no <= end_line {
            window.push_str(line);
            window.push('\n');
        }
    }
    let window = window.to_ascii_lowercase();
    if third_party_override_window(&window) {
        return Some(SelectorComplexityConfidenceKind::ThirdPartyGeneratedSurface);
    }
    if window.contains("prefers-reduced-motion")
        || window.contains("reduced motion")
        || window.contains("pointer: coarse")
        || window.contains("pointer: fine")
        || window.contains(".touch-only")
        || window.contains("accessibility")
    {
        return Some(SelectorComplexityConfidenceKind::ResetOrAccessibility);
    }
    None
}

fn third_party_override_window(window: &str) -> bool {
    [
        "ant-",
        ".ant-",
        "data-sonner",
        "sonner",
        "toastify",
        "data-radix",
        "data-vaul",
        "cmdk-",
        "headlessui",
        "headlessui-",
        "react-select",
        "react-datepicker",
        "maplibre",
        "mapboxgl",
        "mapbox-",
        "recharts",
        "swiper",
        "tippy-",
        "floating-ui",
    ]
    .iter()
    .any(|needle| window.contains(needle))
}

fn build_health_result<R>(input: HealthResultInput<R>) -> HealthAnalysisResult<R> {
    let HealthResultInput {
        config,
        report,
        branching_by_file,
        split_facts_by_file,
        grouping,
        group_resolver,
        elapsed,
        timings,
        coverage_gaps_has_findings,
        coverage_gaps_has_error_findings,
        should_fail_on_coverage_gaps,
        workspace_diagnostics,
        judged_threshold_overrides,
        findings_gate,
        unmeasured_score_points,
    } = input;

    HealthAnalysisResult {
        report,
        type_aware_meta: None,
        branching_by_file,
        split_facts_by_file,
        grouping,
        group_resolver,
        config,
        workspace_diagnostics,
        elapsed,
        timings,
        coverage_gaps_has_findings,
        coverage_gaps_has_error_findings,
        should_fail_on_coverage_gaps,
        changed_files_analyzed: None,
        judged_threshold_overrides,
        findings_gate,
        unmeasured_score_points,
    }
}

#[cfg(test)]
mod tests {
    use fallow_config::{ConfigOverride, FallowConfig, PartialRulesConfig};
    use fallow_output::{StylingFinding, StylingFindingInternal, StylingFindingSeverity};

    use super::apply_styling_rule_overrides;

    const CODES: [&str; 5] = [
        "css-token-drift",
        "css-duplicate-block",
        "css-selector-complexity",
        "css-dead-surface",
        "css-broken-reference",
    ];

    fn finding(code: &str, path: &str) -> StylingFinding {
        StylingFinding {
            internal: StylingFindingInternal::default(),
            code: code.to_owned(),
            sub_kind: String::new(),
            path: path.to_owned(),
            line: 1,
            value: String::new(),
            effective_severity: StylingFindingSeverity::Warn,
            blast_radius: None,
            confidence: None,
            agent_disposition: None,
            nearest_token: None,
            fix_hint: None,
            actions: Vec::new(),
        }
    }

    fn config(code: &str, severity: &str) -> fallow_config::ResolvedConfig {
        let rules: PartialRulesConfig =
            serde_json::from_value(serde_json::json!({ code: severity })).expect("rule key");
        FallowConfig {
            overrides: vec![ConfigOverride {
                files: vec!["src/**".to_owned()],
                rules,
            }],
            ..FallowConfig::default()
        }
        .resolve(
            "/project".into(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    }

    /// Each `css-*` rule resolves its own override for the path of the
    /// finding, and leaves the other rules and paths as they are.
    #[test]
    fn each_css_rule_resolves_its_own_override() {
        for code in CODES {
            let other = CODES.iter().find(|other| **other != code).expect("other");
            let findings = || {
                vec![
                    finding(code, "src/a.css"),
                    finding(code, "lib/a.css"),
                    finding(other, "src/a.css"),
                ]
            };
            let severities = |findings: &[StylingFinding]| {
                findings
                    .iter()
                    .map(|f| (f.code.clone(), f.path.clone(), f.effective_severity))
                    .collect::<Vec<_>>()
            };

            let mut off = findings();
            apply_styling_rule_overrides(&mut off, &config(code, "off"));
            assert_eq!(
                severities(&off),
                severities(&findings()[1..]),
                "{code}: off removes the matched finding only"
            );

            let mut raised = findings();
            apply_styling_rule_overrides(&mut raised, &config(code, "error"));
            let mut expected = findings();
            expected[0].effective_severity = StylingFindingSeverity::Error;
            assert_eq!(severities(&raised), severities(&expected), "{code}: error");

            let mut lowered: Vec<StylingFinding> = findings()
                .into_iter()
                .map(|mut f| {
                    f.effective_severity = StylingFindingSeverity::Error;
                    f
                })
                .collect();
            apply_styling_rule_overrides(&mut lowered, &config(code, "warn"));
            assert_eq!(
                lowered
                    .iter()
                    .map(|f| f.effective_severity)
                    .collect::<Vec<_>>(),
                [
                    StylingFindingSeverity::Warn,
                    StylingFindingSeverity::Error,
                    StylingFindingSeverity::Error,
                ],
                "{code}: warn"
            );
        }
    }
}
