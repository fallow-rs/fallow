//! Complexity finding collection and CRAP merge helpers.

use fallow_output::{
    ComplexityViolation, DEFAULT_COGNITIVE_CRITICAL, DEFAULT_COGNITIVE_HIGH,
    DEFAULT_CYCLOMATIC_CRITICAL, DEFAULT_CYCLOMATIC_HIGH, ExceededThreshold,
    compute_finding_severity,
};

#[cfg(test)]
use super::threshold_overrides::GlobalHealthThresholds;
use super::threshold_overrides::{
    AppliedHealthThresholds, ComplexityFunctionContext, CrapFunctionContext,
    MeasuredThresholdMetrics, ThresholdOverrideResolver, ThresholdOverrideStateTracker,
};
use super::{cyclomatic_policy, react_hooks, scoring};

/// Collect health findings from parsed modules, applying ignore, changed-since,
/// and workspace filters. The returned `files_analyzed` / `total_functions`
/// counters reflect only modules that pass every filter so the rendered
/// summary matches the produced findings.
#[expect(
    clippy::too_many_arguments,
    reason = "filter pipeline mirrors compute_filtered_file_scores"
)]
#[cfg(test)]
pub(super) fn collect_findings(
    modules: &[crate::source::ModuleInfo],
    file_paths: &rustc_hash::FxHashMap<crate::discover::FileId, &std::path::PathBuf>,
    config_root: &std::path::Path,
    ignore_set: &globset::GlobSet,
    changed_files: Option<&rustc_hash::FxHashSet<std::path::PathBuf>>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    max_cyclomatic: u16,
    max_cognitive: u16,
    complexity_breakdown: bool,
) -> (Vec<ComplexityViolation>, usize, usize) {
    let global = GlobalHealthThresholds {
        cyclomatic: max_cyclomatic,
        cognitive: max_cognitive,
        crap: 30.0,
        unit_size: 60,
    };
    let resolver = ThresholdOverrideResolver::new(&[], global);
    let mut tracker = ThresholdOverrideStateTracker::default();
    let mut input = CollectFindingsInput {
        modules,
        file_paths,
        config_root,
        ignore_set,
        changed_files,
        ws_roots,
        threshold_resolver: &resolver,
        threshold_state_tracker: &mut tracker,
        complexity_breakdown,
    };
    collect_findings_with_resolver(&mut input)
}

pub(super) struct CollectFindingsInput<'a> {
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) file_paths:
        &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    pub(super) config_root: &'a std::path::Path,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) threshold_resolver: &'a ThresholdOverrideResolver,
    pub(super) threshold_state_tracker: &'a mut ThresholdOverrideStateTracker,
    pub(super) complexity_breakdown: bool,
}

pub(super) fn collect_findings_with_resolver(
    input: &mut CollectFindingsInput<'_>,
) -> (Vec<ComplexityViolation>, usize, usize) {
    let mut files_analyzed = 0usize;
    let mut total_functions = 0usize;
    let mut findings: Vec<ComplexityViolation> = Vec::new();

    for module in input.modules {
        let Some((path, relative)) = collect_findings_module_path(input, module) else {
            continue;
        };

        files_analyzed += 1;
        input
            .threshold_state_tracker
            .record_inline_module(path, module, input.threshold_resolver);
        // Precompute the per-function React hook profile ONCE per module from the
        // cached `hook_uses` IR (the sole reader of `module.hook_uses`). Aligned
        // by index to `module.complexity`; all-`None` at zero cost for non-React
        // files (empty `hook_uses`).
        let hook_profiles = react_hooks::build_module_hook_profiles(module);
        for (fc_idx, fc) in module.complexity.iter().enumerate() {
            // The synthetic module-scope unit is aggregate-only: it feeds vital
            // signs, file scores, and branching conservation, and never becomes
            // a finding. "Extract a helper" is not advice that applies to
            // module scope, and emitting a finding would churn every saved
            // baseline for advice we cannot give. Skipped before
            // `total_functions` too, because a module is not a function.
            if fallow_types::extract::is_synthetic_module_unit(&fc.name) {
                continue;
            }
            total_functions += 1;
            if [
                crate::suppress::Rule::HighCyclomaticComplexity,
                crate::suppress::Rule::HighCognitiveComplexity,
            ]
            .into_iter()
            .all(|rule| crate::suppress::is_suppressed(&module.suppressions, fc.line, rule))
            {
                // Recorded before the skip, mirroring `record_crap`: the
                // tracker is what registers the entry as matched, so skipping
                // it here turned a glob that did match a suppressed unit into
                // a `no_match` row (issue #2163 follow-up). The `is_empty`
                // guard keeps the common no-override run at zero extra work.
                if !input.threshold_resolver.is_empty() {
                    let (applied, matched, comment) = input
                        .threshold_resolver
                        .resolve_unit(relative, &fc.name, fc.line);
                    let context = ComplexityFunctionContext {
                        path,
                        function: &fc.name,
                        line: fc.line,
                        col: fc.col,
                        cyclomatic: input.threshold_resolver.gate_cyclomatic(fc),
                        cognitive: fc.cognitive,
                        line_count: Some(fc.line_count),
                        suppressed: true,
                    };
                    input.threshold_state_tracker.record_complexity(
                        context,
                        &matched,
                        input.threshold_resolver.global,
                        applied.effective,
                    );
                    if let Some(comment) = comment {
                        input.threshold_state_tracker.record_inline_complexity(
                            context,
                            comment,
                            input.threshold_resolver.global,
                            applied.effective,
                        );
                    }
                }
                continue;
            }
            let react_hook_profile = hook_profiles.get(fc_idx).cloned().flatten();
            if let Some(finding) =
                collect_complexity_finding(input, path, relative, fc, react_hook_profile)
            {
                findings.push(finding);
            }
        }
    }

    (findings, files_analyzed, total_functions)
}

fn collect_findings_module_path<'a>(
    input: &CollectFindingsInput<'a>,
    module: &crate::source::ModuleInfo,
) -> Option<(&'a std::path::PathBuf, &'a std::path::Path)> {
    let &path = input.file_paths.get(&module.file_id)?;
    let relative = path.strip_prefix(input.config_root).unwrap_or(path);
    if input.ignore_set.is_match(relative) {
        return None;
    }
    if let Some(changed) = input.changed_files
        && !changed.contains(path)
    {
        return None;
    }
    if let Some(ws) = input.ws_roots
        && !ws.contains(path)
    {
        return None;
    }
    Some((path, relative))
}

fn collect_complexity_finding(
    input: &mut CollectFindingsInput<'_>,
    path: &std::path::Path,
    relative: &std::path::Path,
    fc: &fallow_types::extract::FunctionComplexity,
    react_hook_profile: Option<fallow_output::ReactHookProfile>,
) -> Option<ComplexityViolation> {
    let (applied_thresholds, matched_overrides, comment) = input
        .threshold_resolver
        .resolve_unit(relative, &fc.name, fc.line);
    let policy = input.threshold_resolver.cyclomatic_policy();
    let cyclomatic = cyclomatic_policy::gate_cyclomatic(fc, policy);
    let context = ComplexityFunctionContext {
        path,
        function: &fc.name,
        line: fc.line,
        col: fc.col,
        cyclomatic,
        cognitive: fc.cognitive,
        line_count: Some(fc.line_count),
        suppressed: false,
    };
    input.threshold_state_tracker.record_complexity(
        context,
        &matched_overrides,
        input.threshold_resolver.global,
        applied_thresholds.effective,
    );
    if let Some(comment) = comment {
        input.threshold_state_tracker.record_inline_complexity(
            context,
            comment,
            input.threshold_resolver.global,
            applied_thresholds.effective,
        );
    }
    let (exceeds_cyclomatic, exceeds_cognitive) =
        complexity_exceeded(fc, policy, applied_thresholds.effective)?;

    Some(ComplexityViolation {
        path: path.to_path_buf(),
        name: fc.name.clone(),
        line: fc.line,
        col: fc.col,
        cyclomatic,
        standard_cyclomatic: cyclomatic_policy::standard_cyclomatic(fc, policy),
        cognitive: fc.cognitive,
        line_count: fc.line_count,
        param_count: fc.param_count,
        react_hook_count: fc.react_hook_count,
        react_jsx_max_depth: fc.react_jsx_max_depth,
        react_prop_count: fc.react_prop_count,
        react_hook_profile,
        exceeded: ExceededThreshold::from_bools(exceeds_cyclomatic, exceeds_cognitive, false),
        effective_severity: None,
        severity: compute_finding_severity(
            fc.cognitive,
            cyclomatic,
            None,
            DEFAULT_COGNITIVE_HIGH,
            DEFAULT_COGNITIVE_CRITICAL,
            DEFAULT_CYCLOMATIC_HIGH,
            DEFAULT_CYCLOMATIC_CRITICAL,
        ),
        crap: None,
        mutation: None,
        coverage_pct: None,
        coverage_tier: None,
        coverage_source: None,
        inherited_from: None,
        component_rollup: None,
        contributions: contributions_for(input.complexity_breakdown, fc, policy),
        effective_thresholds: applied_thresholds
            .is_overridden()
            .then_some(applied_thresholds.effective),
        threshold_source: applied_thresholds
            .is_overridden()
            .then_some(fallow_output::ThresholdSource::Override),
        override_comment_line: applied_thresholds.comment_line,
        max_file_lines: None,
    })
}

/// Which complexity thresholds a function exceeds, or `None` when it exceeds
/// neither. The health findings and the editor code lens both read this rule.
pub(super) fn complexity_exceeded(
    fc: &fallow_types::extract::FunctionComplexity,
    policy: fallow_config::CyclomaticPolicy,
    effective: fallow_output::HealthEffectiveThresholds,
) -> Option<(bool, bool)> {
    let exceeds_cyclomatic =
        cyclomatic_policy::gate_cyclomatic(fc, policy) > effective.max_cyclomatic;
    let exceeds_cognitive = fc.cognitive > effective.max_cognitive;
    if exceeds_cyclomatic || exceeds_cognitive {
        Some((exceeds_cyclomatic, exceeds_cognitive))
    } else {
        None
    }
}

/// Clone the per-decision-point breakdown onto a finding only when the caller
/// opted in via `health --complexity-breakdown`; otherwise leave it empty so it
/// is omitted from JSON.
fn contributions_for(
    complexity_breakdown: bool,
    fc: &fallow_types::extract::FunctionComplexity,
    policy: fallow_config::CyclomaticPolicy,
) -> Vec<fallow_types::extract::ComplexityContribution> {
    if complexity_breakdown {
        cyclomatic_policy::breakdown_contributions(fc, policy)
    } else {
        Vec::new()
    }
}

/// Merge per-function CRAP data into an existing complexity findings vector.
///
/// Functions that only exceed `--max-crap` (without exceeding cyclomatic or
/// cognitive) become new findings. Functions that already produced a finding
/// for cyclomatic/cognitive get their `crap` and `coverage_pct` fields
/// populated, and the `exceeded` discriminant plus `severity` are recomputed
/// to reflect CRAP's contribution.
pub(super) struct CrapFindingMergeInput<'a> {
    pub(super) modules: &'a [crate::source::ModuleInfo],
    pub(super) file_paths:
        &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
    pub(super) config_root: &'a std::path::Path,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
    pub(super) per_function_crap:
        &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<scoring::PerFunctionCrap>>,
    pub(super) template_inherit_provenance:
        &'a rustc_hash::FxHashMap<std::path::PathBuf, std::path::PathBuf>,
    pub(super) complexity_breakdown: bool,
    pub(super) threshold_resolver: &'a ThresholdOverrideResolver,
    pub(super) threshold_state_tracker: &'a mut ThresholdOverrideStateTracker,
    pub(super) unmatched: UnmatchedCrapCollector,
}

/// What the CRAP merge does with a function at or above the CRAP threshold
/// that a loaded coverage map does not match.
#[derive(Debug, Default)]
pub(super) struct UnmatchedCrapCollector {
    /// Skip the CRAP finding of such a function (`health.crapCoverage:
    /// measured`). Always `false` when no coverage map is loaded.
    pub(super) measured_only: bool,
    /// The functions for `crap_unmatched`, each with its line count for the
    /// diff filter. `None` when the run does not report them.
    pub(super) functions: Option<Vec<(fallow_output::CrapUnmatchedFunction, u32)>>,
}

impl UnmatchedCrapCollector {
    /// Record one unmatched function at or above the CRAP threshold.
    fn record(
        &mut self,
        path: &std::path::Path,
        pf: &scoring::PerFunctionCrap,
        fc: &fallow_types::extract::FunctionComplexity,
        cyclomatic: u16,
    ) {
        let (Some(functions), Some(reason)) = (self.functions.as_mut(), pf.unmatched) else {
            return;
        };
        functions.push((
            fallow_output::CrapUnmatchedFunction {
                path: path.to_path_buf(),
                name: fc.name.clone(),
                line: pf.line,
                col: pf.col,
                cyclomatic,
                estimated_crap: pf.crap,
                reason,
            },
            fc.line_count,
        ));
    }

    /// Whether the function gets no CRAP score at all: `measured` is active
    /// and the coverage map does not match the function.
    const fn skips(&self, pf: &scoring::PerFunctionCrap) -> bool {
        self.measured_only && pf.unmatched.is_some()
    }
}

type ComplexityByPosition<'a> = rustc_hash::FxHashMap<
    &'a std::path::Path,
    rustc_hash::FxHashMap<(u32, u32), &'a fallow_types::extract::FunctionComplexity>,
>;

/// The precomputed position-keyed lookup maps shared across the CRAP merge pass:
/// existing-finding index, per-function complexity, React hook profiles, and
/// per-path suppressions.
struct CrapMergeMaps<'a> {
    finding_index: rustc_hash::FxHashMap<(std::path::PathBuf, u32, u32), usize>,
    complexity_by_pos: ComplexityByPosition<'a>,
    hook_profiles_by_pos: rustc_hash::FxHashMap<
        &'a std::path::Path,
        rustc_hash::FxHashMap<(u32, u32), fallow_output::ReactHookProfile>,
    >,
    suppressions_by_path:
        rustc_hash::FxHashMap<&'a std::path::Path, &'a Vec<crate::suppress::Suppression>>,
}

struct CrapPathProcessingInput<'a, 'maps, 'b> {
    path: &'a std::path::Path,
    per_fn: &'a [scoring::PerFunctionCrap],
    maps: &'maps CrapMergeMaps<'a>,
    findings: &'b mut [ComplexityViolation],
    new_findings: &'b mut Vec<ComplexityViolation>,
    merge: &'b mut CrapFindingMergeInput<'a>,
}

struct NewCrapFindingInput<'a, 'b> {
    path: &'a std::path::Path,
    pf: &'a scoring::PerFunctionCrap,
    fc: &'a fallow_types::extract::FunctionComplexity,
    hook_profile: Option<fallow_output::ReactHookProfile>,
    merge: &'b CrapFindingMergeInput<'a>,
    applied_thresholds: AppliedHealthThresholds,
}

/// Process one path's per-function CRAP entries: record threshold state, skip
/// below-threshold / suppressed frames, then merge into an existing finding or
/// append a new one to `new_findings`.
fn process_crap_findings_for_path(input: CrapPathProcessingInput<'_, '_, '_>) {
    let CrapPathProcessingInput {
        path,
        per_fn,
        maps,
        findings,
        new_findings,
        merge,
    } = input;
    for pf in per_fn {
        let Some(fc) = maps
            .complexity_by_pos
            .get(path)
            .and_then(|m| m.get(&(pf.line, pf.col)).copied())
        else {
            continue;
        };
        let relative = path.strip_prefix(merge.config_root).unwrap_or(path);
        let (applied_thresholds, matched_overrides, comment) = merge
            .threshold_resolver
            .resolve_unit(relative, &fc.name, pf.line);
        let suppressed = crap_is_suppressed(path, pf, &maps.suppressions_by_path);
        let unit = CrapFunctionContext {
            path,
            function: &fc.name,
            line: pf.line,
            col: pf.col,
            suppressed,
        };
        if merge.unmatched.skips(pf) {
            record_skipped_crap_unit(
                merge,
                unit,
                fc,
                &matched_overrides,
                (applied_thresholds, comment),
            );
            if pf.crap >= applied_thresholds.effective.max_crap && !suppressed {
                let cyclomatic = merge.threshold_resolver.gate_cyclomatic(fc);
                merge.unmatched.record(path, pf, fc, cyclomatic);
            }
            continue;
        }
        if let Some(comment) = comment {
            merge.threshold_state_tracker.record_inline_crap(
                unit,
                (
                    merge.threshold_resolver.gate_cyclomatic(fc),
                    fc.cognitive,
                    Some(pf.crap),
                ),
                comment,
                merge.threshold_resolver.global,
                applied_thresholds.effective,
            );
        }
        // Recorded before the guards, not behind them: `record_crap` is what
        // registers the entry as matched, so skipping it for a suppressed or
        // below-threshold unit turns a glob that did match into a `no_match`
        // row (issue #2163).
        merge.threshold_state_tracker.record_crap(
            unit,
            MeasuredThresholdMetrics {
                cyclomatic: merge.threshold_resolver.gate_cyclomatic(fc),
                cognitive: fc.cognitive,
                crap: pf.crap,
            },
            &matched_overrides,
            merge.threshold_resolver.global,
            applied_thresholds.effective,
        );
        if pf.crap < applied_thresholds.effective.max_crap || suppressed {
            continue;
        }
        let cyclomatic = merge.threshold_resolver.gate_cyclomatic(fc);
        merge.unmatched.record(path, pf, fc, cyclomatic);

        if let Some(&idx) = maps
            .finding_index
            .get(&(path.to_path_buf(), pf.line, pf.col))
        {
            merge_existing_crap_finding(&mut findings[idx], path, pf, merge, applied_thresholds);
        } else {
            let hook_profile = maps
                .hook_profiles_by_pos
                .get(path)
                .and_then(|m| m.get(&(pf.line, pf.col)).cloned());
            new_findings.push(new_crap_finding(NewCrapFindingInput {
                path,
                pf,
                fc,
                hook_profile,
                merge,
                applied_thresholds,
            }));
        }
    }
}

pub(super) fn merge_crap_findings(
    findings: &mut Vec<ComplexityViolation>,
    input: &mut CrapFindingMergeInput<'_>,
) {
    // Copy the `'a` references out so the lookup maps and the per-function map
    // borrow the underlying analysis data, not `input`, leaving `input` free to
    // be passed mutably into the per-path processor below.
    let modules = input.modules;
    let file_paths = input.file_paths;
    let per_function_crap = input.per_function_crap;
    let maps = CrapMergeMaps {
        finding_index: build_complexity_finding_index(findings),
        complexity_by_pos: build_complexity_by_position(modules, file_paths),
        hook_profiles_by_pos: build_hook_profiles_by_position(modules, file_paths),
        suppressions_by_path: build_complexity_suppressions_by_path(modules, file_paths),
    };

    let mut new_findings: Vec<ComplexityViolation> = Vec::new();
    for (path, per_fn) in per_function_crap {
        if !crap_path_in_scope(path, input) {
            continue;
        }
        process_crap_findings_for_path(CrapPathProcessingInput {
            path,
            per_fn,
            maps: &maps,
            findings,
            new_findings: &mut new_findings,
            merge: input,
        });
    }
    findings.extend(new_findings);
}

fn build_complexity_finding_index(
    findings: &[ComplexityViolation],
) -> rustc_hash::FxHashMap<(std::path::PathBuf, u32, u32), usize> {
    findings
        .iter()
        .enumerate()
        .map(|(idx, f)| ((f.path.clone(), f.line, f.col), idx))
        .collect()
}

fn build_complexity_by_position<'a>(
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
) -> ComplexityByPosition<'a> {
    let mut complexity_by_pos: ComplexityByPosition<'a> = rustc_hash::FxHashMap::default();
    for module in modules {
        let Some(&path) = file_paths.get(&module.file_id) else {
            continue;
        };
        let entry = complexity_by_pos.entry(path.as_path()).or_default();
        for fc in &module.complexity {
            // The module unit produces no finding, so an entry here could only
            // ever shadow a real unit that happens to start at the same
            // position (a module-scope construct anchoring on the same line and
            // column as a function).
            if fallow_types::extract::is_synthetic_module_unit(&fc.name) {
                continue;
            }
            entry.insert((fc.line, fc.col), fc);
        }
    }
    complexity_by_pos
}

/// Build a `path -> (line, col) -> ReactHookProfile` map by precomputing each
/// module's per-function hook profile ONCE (the CRAP path keys findings by
/// `(line, col)`, so the profile must be addressable the same way). Frames with
/// no attributed component-scope hook are omitted; non-React modules contribute
/// nothing.
fn build_hook_profiles_by_position<'a>(
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
) -> rustc_hash::FxHashMap<
    &'a std::path::Path,
    rustc_hash::FxHashMap<(u32, u32), fallow_output::ReactHookProfile>,
> {
    let mut by_pos: rustc_hash::FxHashMap<
        &'a std::path::Path,
        rustc_hash::FxHashMap<(u32, u32), fallow_output::ReactHookProfile>,
    > = rustc_hash::FxHashMap::default();
    for module in modules {
        let Some(&path) = file_paths.get(&module.file_id) else {
            continue;
        };
        let profiles = react_hooks::build_module_hook_profiles(module);
        let mut frame_profiles = rustc_hash::FxHashMap::default();
        for (fc, profile) in module.complexity.iter().zip(profiles) {
            if let Some(profile) = profile {
                frame_profiles.insert((fc.line, fc.col), profile);
            }
        }
        if !frame_profiles.is_empty() {
            by_pos.insert(path.as_path(), frame_profiles);
        }
    }
    by_pos
}

fn build_complexity_suppressions_by_path<'a>(
    modules: &'a [crate::source::ModuleInfo],
    file_paths: &'a rustc_hash::FxHashMap<crate::discover::FileId, &'a std::path::PathBuf>,
) -> rustc_hash::FxHashMap<&'a std::path::Path, &'a Vec<crate::suppress::Suppression>> {
    modules
        .iter()
        .filter_map(|module| {
            file_paths
                .get(&module.file_id)
                .map(|path| (path.as_path(), &module.suppressions))
        })
        .collect()
}

/// Emit matched CRAP-dimension override rows for synthetic template-family
/// units. Those units are excluded from the CRAP dimension at the scoring
/// choke point, so the per-function CRAP loop never reaches them and
/// `record_crap` never marks their overrides as matched; without this walk a
/// `maxCrap`-only entry scoped to a template unit (the exact shape v3.15.0's
/// remediation copy recommended) would surface as a first-sorted `no_match`
/// typo warning. Runs over the same scope-filtered module set that feeds
/// `collect_findings`, so the row exists whether or not any finding survives.
pub(super) fn record_template_crap_override_rows(input: &mut CrapFindingMergeInput<'_>) {
    if input.threshold_resolver.is_empty() {
        return;
    }
    for module in input.modules {
        let Some(&path) = input.file_paths.get(&module.file_id) else {
            continue;
        };
        if !crap_path_in_scope(path, input) {
            continue;
        }
        let relative = path.strip_prefix(input.config_root).unwrap_or(path);
        for fc in &module.complexity {
            if !fallow_types::extract::is_synthetic_template_unit(&fc.name) {
                continue;
            }
            let (applied_thresholds, matched_overrides, comment) = input
                .threshold_resolver
                .resolve_unit(relative, &fc.name, fc.line);
            if let Some(comment) = comment {
                input.threshold_state_tracker.record_inline_crap(
                    CrapFunctionContext {
                        path,
                        function: &fc.name,
                        line: fc.line,
                        col: fc.col,
                        suppressed: false,
                    },
                    (
                        input.threshold_resolver.gate_cyclomatic(fc),
                        fc.cognitive,
                        None,
                    ),
                    comment,
                    input.threshold_resolver.global,
                    applied_thresholds.effective,
                );
            }
            input.threshold_state_tracker.record_crap_not_applicable(
                CrapFunctionContext {
                    path,
                    function: &fc.name,
                    line: fc.line,
                    col: fc.col,
                    suppressed: false,
                },
                (input.threshold_resolver.gate_cyclomatic(fc), fc.cognitive),
                &matched_overrides,
                applied_thresholds.effective,
            );
        }
    }
}

/// Record the threshold state of a unit that gets no CRAP score, because
/// `measured` is active and the coverage map does not match it. The estimate
/// must not mark a `maxCrap` override as insufficient, so the unit records the
/// CRAP dimension as not applicable, the same as a template unit.
fn record_skipped_crap_unit(
    merge: &mut CrapFindingMergeInput<'_>,
    unit: CrapFunctionContext<'_>,
    fc: &fallow_types::extract::FunctionComplexity,
    matched_overrides: &[super::threshold_overrides::ThresholdOverrideMatch<'_>],
    (applied_thresholds, comment): (
        AppliedHealthThresholds,
        Option<&super::threshold_overrides::CompiledInlineOverride>,
    ),
) {
    let cyclomatic = merge.threshold_resolver.gate_cyclomatic(fc);
    if let Some(comment) = comment {
        merge.threshold_state_tracker.record_inline_crap(
            unit,
            (cyclomatic, fc.cognitive, None),
            comment,
            merge.threshold_resolver.global,
            applied_thresholds.effective,
        );
    }
    merge.threshold_state_tracker.record_crap_not_applicable(
        unit,
        (cyclomatic, fc.cognitive),
        matched_overrides,
        applied_thresholds.effective,
    );
}

fn crap_path_in_scope(path: &std::path::Path, input: &CrapFindingMergeInput<'_>) -> bool {
    let relative = path.strip_prefix(input.config_root).unwrap_or(path);
    if input.ignore_set.is_match(relative) {
        return false;
    }
    if let Some(changed) = input.changed_files
        && !changed.contains(path)
    {
        return false;
    }
    if let Some(ws) = input.ws_roots
        && !ws.contains(path)
    {
        return false;
    }
    true
}

fn crap_is_suppressed(
    path: &std::path::Path,
    pf: &scoring::PerFunctionCrap,
    suppressions_by_path: &rustc_hash::FxHashMap<
        &std::path::Path,
        &Vec<crate::suppress::Suppression>,
    >,
) -> bool {
    suppressions_by_path.get(path).is_some_and(|sups| {
        crate::suppress::is_suppressed(sups, pf.line, crate::suppress::Rule::HighCrapScore)
    })
}

fn merge_existing_crap_finding(
    finding: &mut ComplexityViolation,
    path: &std::path::Path,
    pf: &scoring::PerFunctionCrap,
    input: &CrapFindingMergeInput<'_>,
    applied_thresholds: AppliedHealthThresholds,
) {
    finding.crap = Some(pf.crap);
    finding.coverage_pct = pf.coverage_pct;
    finding.coverage_tier = Some(pf.coverage_tier);
    finding.coverage_source = Some(pf.coverage_source);
    finding.inherited_from =
        inherited_from_for(pf.coverage_source, path, input.template_inherit_provenance);
    let exceeds_cyclomatic = finding.exceeded.includes_cyclomatic();
    let exceeds_cognitive = finding.exceeded.includes_cognitive();
    finding.exceeded = ExceededThreshold::from_bools(exceeds_cyclomatic, exceeds_cognitive, true);
    if applied_thresholds.is_overridden() {
        finding.effective_thresholds = Some(applied_thresholds.effective);
        finding.threshold_source = Some(fallow_output::ThresholdSource::Override);
        finding.override_comment_line = applied_thresholds.comment_line;
    }
    finding.severity = compute_finding_severity(
        finding.cognitive,
        finding.cyclomatic,
        Some(pf.crap),
        DEFAULT_COGNITIVE_HIGH,
        DEFAULT_COGNITIVE_CRITICAL,
        DEFAULT_CYCLOMATIC_HIGH,
        DEFAULT_CYCLOMATIC_CRITICAL,
    );
}

fn new_crap_finding(args: NewCrapFindingInput<'_, '_>) -> ComplexityViolation {
    let policy = args.merge.threshold_resolver.cyclomatic_policy();
    let cyclomatic = cyclomatic_policy::gate_cyclomatic(args.fc, policy);
    let exceeds_cyclomatic = cyclomatic > args.applied_thresholds.effective.max_cyclomatic;
    let exceeds_cognitive = args.fc.cognitive > args.applied_thresholds.effective.max_cognitive;
    ComplexityViolation {
        path: args.path.to_path_buf(),
        name: args.fc.name.clone(),
        line: args.fc.line,
        col: args.fc.col,
        cyclomatic,
        standard_cyclomatic: cyclomatic_policy::standard_cyclomatic(args.fc, policy),
        cognitive: args.fc.cognitive,
        line_count: args.fc.line_count,
        param_count: args.fc.param_count,
        react_hook_count: args.fc.react_hook_count,
        react_jsx_max_depth: args.fc.react_jsx_max_depth,
        react_prop_count: args.fc.react_prop_count,
        react_hook_profile: args.hook_profile,
        exceeded: ExceededThreshold::from_bools(exceeds_cyclomatic, exceeds_cognitive, true),
        effective_severity: None,
        severity: compute_finding_severity(
            args.fc.cognitive,
            cyclomatic,
            Some(args.pf.crap),
            DEFAULT_COGNITIVE_HIGH,
            DEFAULT_COGNITIVE_CRITICAL,
            DEFAULT_CYCLOMATIC_HIGH,
            DEFAULT_CYCLOMATIC_CRITICAL,
        ),
        crap: Some(args.pf.crap),
        mutation: None,
        coverage_pct: args.pf.coverage_pct,
        coverage_tier: Some(args.pf.coverage_tier),
        coverage_source: Some(args.pf.coverage_source),
        inherited_from: inherited_from_for(
            args.pf.coverage_source,
            args.path,
            args.merge.template_inherit_provenance,
        ),
        component_rollup: None,
        contributions: contributions_for(args.merge.complexity_breakdown, args.fc, policy),
        effective_thresholds: args
            .applied_thresholds
            .is_overridden()
            .then_some(args.applied_thresholds.effective),
        threshold_source: args
            .applied_thresholds
            .is_overridden()
            .then_some(fallow_output::ThresholdSource::Override),
        override_comment_line: args.applied_thresholds.comment_line,
        max_file_lines: None,
    }
}

/// Resolve the `inherited_from` provenance path for a CRAP finding.
///
/// Returns `Some(owner_path)` only for the
/// `CoverageSource::EstimatedComponentInherited` variant, so the field stays
/// absent on every Istanbul / regular-estimated row. Pairs with the
/// `coverage_source` discriminator: any finding carrying
/// `estimated_component_inherited` also carries `inherited_from`, and vice
/// versa.
fn inherited_from_for(
    source: fallow_output::CoverageSource,
    template_path: &std::path::Path,
    template_inherit_provenance: &rustc_hash::FxHashMap<std::path::PathBuf, std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    if matches!(
        source,
        fallow_output::CoverageSource::EstimatedComponentInherited
    ) {
        template_inherit_provenance.get(template_path).cloned()
    } else {
        None
    }
}
