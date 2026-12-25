use crate::duplication::{self, DuplicationReport};
use fallow_output::{
    COGNITIVE_EXTRACTION_THRESHOLD, CloneSiblingEvidence, CoChangePartnerEvidence, Confidence,
    ContributingFactor, DirectCallerEvidence, EffortEstimate, EvidenceFunction, FileHealthScore,
    HotspotEntry, RecommendationCategory, RefactoringTarget, TargetEvidence, TargetThresholds,
};

const MAX_CLONE_SIBLING_EVIDENCE: usize = 5;
const MAX_CO_CHANGE_PARTNER_EVIDENCE: usize = 5;

/// The strongest hidden change-coupling partner of a file and its pair.
type StrongPair<'a> = (
    &'a std::path::Path,
    &'a crate::change_coupling::CoChangePair,
);

/// Auxiliary data used by `compute_refactoring_targets` to generate evidence and apply rules.
pub(super) struct TargetAuxData<'a> {
    pub circular_files: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
    pub top_complex_fns: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<(String, u32, u16)>>,
    pub crap_target_fns: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<(String, u32, u16)>>,
    pub entry_points: &'a rustc_hash::FxHashSet<std::path::PathBuf>,
    pub value_export_counts: &'a rustc_hash::FxHashMap<std::path::PathBuf, usize>,
    pub unused_export_names: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<String>>,
    /// Files that no entry point reaches.
    pub unused_files: rustc_hash::FxHashSet<&'a std::path::Path>,
    pub cycle_members: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<std::path::PathBuf>>,
    pub direct_callers: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<DirectCallerEvidence>>,
    pub clone_siblings: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>>,
    /// Hidden change coupling, when the run read git history.
    pub co_change: Option<&'a crate::change_coupling::ChangeHistoryAnalysis>,
}

impl<'a> TargetAuxData<'a> {
    pub(super) fn from_output(
        output: &'a super::scoring::FileScoreOutput,
        clone_siblings: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>>,
        co_change: Option<&'a crate::change_coupling::ChangeHistoryAnalysis>,
    ) -> Self {
        Self {
            circular_files: &output.circular_files,
            top_complex_fns: &output.top_complex_fns,
            crap_target_fns: &output.crap_target_fns,
            entry_points: &output.entry_points,
            value_export_counts: &output.value_export_counts,
            unused_export_names: &output.unused_export_names,
            unused_files: output
                .analysis_snapshot
                .unused_file_paths()
                .iter()
                .map(std::path::PathBuf::as_path)
                .collect(),
            cycle_members: &output.cycle_members,
            direct_callers: &output.direct_callers,
            clone_siblings,
            co_change,
        }
    }
}

/// Adaptive thresholds derived from the project's metric distribution.
///
/// Replaces hardcoded constants (fan_in=20, fan_out=30) with percentile-based
/// values that adapt to the codebase size. Floors prevent degenerate thresholds
/// in small projects.
#[expect(
    clippy::struct_field_names,
    reason = "fan_in/fan_out prefix clarifies the metric"
)]
struct DistributionThresholds {
    /// Fan-in saturation point for priority formula (p95, floor 5).
    fan_in_p95: f64,
    /// Fan-in "moderate" threshold for contributing factors and rule 3 (p75, floor 3).
    fan_in_p75: f64,
    /// Fan-in "low" ceiling for effort estimation (p25, floor 2).
    fan_in_p25: usize,
    /// Fan-out saturation point for priority formula (p95, floor 8).
    fan_out_p95: f64,
    /// Fan-out "high" threshold for contributing factors and rule 6 (p90, floor 5).
    fan_out_p90: usize,
}

/// Compute percentile-based thresholds from the file score distribution.
#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "percentile values are bounded by fan-in/fan-out counts"
)]
fn compute_thresholds(file_scores: &[FileHealthScore]) -> DistributionThresholds {
    if file_scores.is_empty() {
        return DistributionThresholds {
            fan_in_p95: 5.0,
            fan_in_p75: 3.0,
            fan_in_p25: 2,
            fan_out_p95: 8.0,
            fan_out_p90: 5,
        };
    }

    let mut fan_ins: Vec<usize> = file_scores.iter().map(|s| s.fan_in).collect();
    let mut fan_outs: Vec<usize> = file_scores.iter().map(|s| s.fan_out).collect();
    fan_ins.sort_unstable();
    fan_outs.sort_unstable();

    DistributionThresholds {
        fan_in_p95: percentile_usize(&fan_ins, 0.95).max(5.0),
        fan_in_p75: percentile_usize(&fan_ins, 0.75).max(3.0),
        fan_in_p25: (percentile_usize(&fan_ins, 0.25) as usize).max(2),
        fan_out_p95: percentile_usize(&fan_outs, 0.95).max(8.0),
        fan_out_p90: (percentile_usize(&fan_outs, 0.90) as usize).max(5),
    }
}

/// Compute a percentile value from a sorted slice of usize values.
#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "index from percentile of slice length is bounded by slice length"
)]
fn percentile_usize(sorted: &[usize], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (sorted.len() as f64 * p).ceil() as usize;
    let idx = idx.min(sorted.len()) - 1;
    sorted[idx] as f64
}

/// Compute the refactoring priority score for a file.
///
/// Formula (avoids double-counting with MI):
/// ```text
/// priority = min(density, 1) * 30 + hotspot_boost * 25 + dead_code * 20 + fan_in_norm * 15 + fan_out_norm * 10
/// ```
/// Fan-in and fan-out normalization uses adaptive percentile-based thresholds.
/// All inputs are clamped to \[0, 1\] so each weight is a true percentage share.
fn compute_target_priority(
    score: &FileHealthScore,
    hotspot_score: Option<f64>,
    thresholds: &DistributionThresholds,
) -> f64 {
    let density_norm = score.complexity_density.min(1.0);
    let fan_in_norm = (score.fan_in as f64 / thresholds.fan_in_p95).min(1.0);
    let fan_out_norm = (score.fan_out as f64 / thresholds.fan_out_p95).min(1.0);
    let hotspot_boost = hotspot_score.map_or(0.0, |s| s / 100.0);

    #[expect(
        clippy::suboptimal_flops,
        reason = "formula matches documented specification"
    )]
    let priority = density_norm * 30.0
        + hotspot_boost * 25.0
        + score.dead_code_ratio * 20.0
        + fan_in_norm * 15.0
        + fan_out_norm * 10.0;

    (priority.clamp(0.0, 100.0) * 10.0).round() / 10.0
}

/// Compute refactoring targets by applying rules to file scores and auxiliary data.
///
/// Rules are evaluated in priority order; first match determines the category and
/// recommendation. All contributing factors are collected regardless of which rule wins.
/// Files matching no rule are skipped.
///
/// Targets are sorted by efficiency (priority / effort) descending to surface quick wins first.
pub(super) fn compute_refactoring_targets(
    file_scores: &[FileHealthScore],
    aux: &TargetAuxData,
    hotspots: &[HotspotEntry],
    max_crap: f64,
) -> (Vec<RefactoringTarget>, TargetThresholds) {
    let thresholds = compute_thresholds(file_scores);

    let hotspot_map: rustc_hash::FxHashMap<&std::path::Path, &HotspotEntry> =
        hotspots.iter().map(|h| (h.path.as_path(), h)).collect();

    let mut targets = Vec::new();

    for score in file_scores {
        let hotspot = hotspot_map.get(score.path.as_path()).copied();
        if let Some(target) = build_target_for_score(score, hotspot, aux, &thresholds, max_crap) {
            targets.push(target);
        }
    }

    sort_refactoring_targets(&mut targets);
    let exported_thresholds = export_target_thresholds(&thresholds);

    (targets, exported_thresholds)
}

/// Build a refactoring target for one file score, or `None` if no rule matches
/// (or the file has no contributing factors).
fn build_target_for_score(
    score: &FileHealthScore,
    hotspot: Option<&HotspotEntry>,
    aux: &TargetAuxData<'_>,
    thresholds: &DistributionThresholds,
    max_crap: f64,
) -> Option<RefactoringTarget> {
    let hotspot_score = hotspot.map(|h| h.score);
    let is_circular = aux.circular_files.contains(&score.path);
    let is_entry = aux.entry_points.contains(&score.path);
    let is_unused_file = aux.unused_files.contains(score.path.as_path());
    let top_fns = aux.top_complex_fns.get(&score.path);
    let value_exports = aux
        .value_export_counts
        .get(&score.path)
        .copied()
        .unwrap_or(0);

    let strong_pair = strongest_hidden_partner(aux.co_change, &score.path);
    let mut factors = Vec::new();

    push_structural_target_factors(&mut factors, score, value_exports, is_circular, thresholds);
    push_hidden_coupling_factor(&mut factors, strong_pair);
    push_runtime_target_factors(
        &mut factors,
        score,
        hotspot,
        top_fns.map(Vec::as_slice),
        max_crap,
    );

    if factors.is_empty() {
        return None;
    }

    let (category, recommendation) = try_match_rules(
        RuleMatchContext {
            score,
            hotspot,
            is_circular,
            is_entry,
            is_unused_file,
            top_fns,
            value_exports,
            strong_pair,
        },
        thresholds,
    )?;

    let priority = compute_target_priority(score, hotspot_score, thresholds);
    let effort = compute_effort_estimate(score, thresholds);
    let confidence = confidence_for_category(&category);
    let efficiency = (priority / effort.numeric() * 10.0).round() / 10.0;
    let evidence = build_evidence(
        &category,
        &score.path,
        if matches!(category, RecommendationCategory::AddTestCoverage) {
            aux.crap_target_fns.get(&score.path)
        } else {
            top_fns
        },
        EvidenceSources {
            unused_export_names: aux.unused_export_names,
            cycle_members: aux.cycle_members,
            direct_callers: aux.direct_callers,
            clone_siblings: aux.clone_siblings,
            co_change: aux.co_change,
        },
    );

    Some(RefactoringTarget {
        path: score.path.clone(),
        priority,
        efficiency,
        recommendation,
        category,
        effort,
        confidence,
        factors,
        evidence,
    })
}

#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "unused export estimate is capped by the value export count"
)]
fn push_structural_target_factors(
    factors: &mut Vec<ContributingFactor>,
    score: &FileHealthScore,
    value_exports: usize,
    is_circular: bool,
    thresholds: &DistributionThresholds,
) {
    if score.complexity_density > 0.3 {
        factors.push(ContributingFactor {
            metric: "complexity_density",
            value: score.complexity_density,
            threshold: 0.3,
            detail: format!("density {:.2} exceeds 0.3", score.complexity_density),
        });
    }
    if score.fan_in as f64 >= thresholds.fan_in_p75 {
        factors.push(ContributingFactor {
            metric: "fan_in",
            value: score.fan_in as f64,
            threshold: thresholds.fan_in_p75,
            detail: format!("{} files depend on this", score.fan_in),
        });
    }
    if score.dead_code_ratio >= 0.5 && value_exports >= 3 {
        let unused_count = (score.dead_code_ratio * value_exports as f64)
            .round()
            .min(value_exports as f64) as usize;
        factors.push(ContributingFactor {
            metric: "dead_code_ratio",
            value: score.dead_code_ratio,
            threshold: 0.5,
            detail: format!(
                "{} unused of {} value exports ({:.0}%)",
                unused_count,
                value_exports,
                score.dead_code_ratio * 100.0
            ),
        });
    }
    if score.fan_out >= thresholds.fan_out_p90 {
        factors.push(ContributingFactor {
            metric: "fan_out",
            value: score.fan_out as f64,
            threshold: thresholds.fan_out_p90 as f64,
            detail: format!("imports {} modules", score.fan_out),
        });
    }
    if is_circular {
        factors.push(ContributingFactor {
            metric: "circular_dependency",
            value: 1.0,
            threshold: 1.0,
            detail: "participates in an import cycle".into(),
        });
    }
}

/// The strongest hidden partner of `path`, when it reaches the strong degree.
/// Hidden pairs arrive sorted by degree, so the first strong pair wins.
fn strongest_hidden_partner<'a>(
    co_change: Option<&'a crate::change_coupling::ChangeHistoryAnalysis>,
    path: &'a std::path::Path,
) -> Option<StrongPair<'a>> {
    co_change?
        .partners_of(path)
        .find(|(_, pair)| pair.is_strong())
}

fn push_hidden_coupling_factor(
    factors: &mut Vec<ContributingFactor>,
    strong_pair: Option<StrongPair<'_>>,
) {
    let Some((partner, pair)) = strong_pair else {
        return;
    };
    factors.push(ContributingFactor {
        metric: "hidden_coupling",
        value: pair.degree,
        threshold: crate::change_coupling::STRONG_COUPLING_DEGREE,
        detail: format!(
            "changes with {} in {} commits, no import connects them",
            display_name(partner),
            pair.shared_revisions
        ),
    });
}

/// File name for a human detail line. The full path is in the evidence.
fn display_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn push_runtime_target_factors(
    factors: &mut Vec<ContributingFactor>,
    score: &FileHealthScore,
    hotspot: Option<&HotspotEntry>,
    top_fns: Option<&[(String, u32, u16)]>,
    max_crap: f64,
) {
    if let Some(h) = hotspot
        && h.score >= 30.0
    {
        factors.push(ContributingFactor {
            metric: "hotspot_score",
            value: h.score,
            threshold: 30.0,
            detail: format!(
                "hotspot score {:.0} ({} commits, {} trend)",
                h.score,
                h.commits,
                match h.trend {
                    crate::churn::ChurnTrend::Accelerating => "accelerating",
                    crate::churn::ChurnTrend::Cooling => "cooling",
                    crate::churn::ChurnTrend::Stable => "stable",
                }
            ),
        });
    }
    if let Some(fns) = top_fns
        && let Some((name, _, cog)) = fns.first()
        && *cog >= COGNITIVE_EXTRACTION_THRESHOLD
    {
        factors.push(ContributingFactor {
            metric: "cognitive_complexity",
            value: f64::from(*cog),
            threshold: f64::from(COGNITIVE_EXTRACTION_THRESHOLD),
            detail: format!("{name} has cognitive complexity {cog}"),
        });
    }
    // Gated on the effective-aware count alone: `crap_above_threshold >= 2`
    // already implies at least one function meets its ceiling, and a raw
    // `crap_max >= 30` conjunct is wrong on mixed-ceiling files. The emitted
    // maximum and ceiling use the same unsuppressed population when available,
    // so a suppressed raw maximum cannot supply the factor's value.
    if score.crap_above_threshold >= 2 {
        let signal = super::scoring::file_score_crap_signal(score, max_crap);
        factors.push(ContributingFactor {
            metric: signal.metric(),
            value: signal.maximum,
            threshold: signal.threshold,
            detail: format!(
                "{} functions with untested complexity risk",
                score.crap_above_threshold,
            ),
        });
    }
}

fn sort_refactoring_targets(targets: &mut [RefactoringTarget]) {
    targets.sort_by(|a, b| {
        b.efficiency
            .partial_cmp(&a.efficiency)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.priority
                    .partial_cmp(&a.priority)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.path.cmp(&b.path))
    });
}

fn export_target_thresholds(thresholds: &DistributionThresholds) -> TargetThresholds {
    TargetThresholds {
        fan_in_p95: thresholds.fan_in_p95,
        fan_in_p75: thresholds.fan_in_p75,
        fan_out_p95: thresholds.fan_out_p95,
        fan_out_p90: thresholds.fan_out_p90,
    }
}

/// Try to match a file against refactoring rules in priority order.
///
/// Returns the first matching `(category, recommendation)`, or `None` if no rule matches.
/// Per-file inputs to the refactoring-target rule matcher, bundled so
/// `try_match_rules` takes the file context plus shared thresholds instead of
/// seven positional parameters.
#[derive(Clone, Copy)]
struct RuleMatchContext<'a> {
    score: &'a FileHealthScore,
    hotspot: Option<&'a HotspotEntry>,
    is_circular: bool,
    is_entry: bool,
    is_unused_file: bool,
    top_fns: Option<&'a Vec<(String, u32, u16)>>,
    value_exports: usize,
    strong_pair: Option<StrongPair<'a>>,
}

fn try_match_rules(
    ctx: RuleMatchContext<'_>,
    thresholds: &DistributionThresholds,
) -> Option<(RecommendationCategory, String)> {
    let RuleMatchContext {
        score,
        hotspot,
        is_circular,
        is_entry,
        is_unused_file,
        top_fns,
        value_exports,
        strong_pair,
    } = ctx;
    match_unused_file(is_unused_file)
        .or_else(|| match_churn_complexity(score, hotspot))
        .or_else(|| match_circular_impact(score, is_circular))
        .or_else(|| match_high_impact_split(score, thresholds))
        .or_else(|| match_dead_code(score, value_exports))
        .or_else(|| match_complex_function_extraction(score, top_fns))
        .or_else(|| match_dependency_extraction(score, thresholds, is_entry))
        .or_else(|| match_coverage_gap(score))
        .or_else(|| match_circular_fallback(is_circular))
        // Last on purpose: hidden coupling only claims files that no earlier
        // rule claims, so existing target categories and baseline keys stay.
        .or_else(|| match_hidden_coupling(strong_pair))
}

/// The importers and dependents of an unused file are unreachable too. A
/// delete of the file is the fix, so this rule comes before rules that
/// recommend a refactor, a split or a removal of exports.
fn match_unused_file(is_unused_file: bool) -> Option<(RecommendationCategory, String)> {
    is_unused_file.then(|| {
        (
            RecommendationCategory::RemoveDeadCode,
            "Delete this unused file, no entry point reaches it".into(),
        )
    })
}

fn match_churn_complexity(
    score: &FileHealthScore,
    hotspot: Option<&HotspotEntry>,
) -> Option<(RecommendationCategory, String)> {
    let h = hotspot?;
    if h.score < 50.0
        || !matches!(h.trend, crate::churn::ChurnTrend::Accelerating)
        || score.complexity_density <= 0.5
    {
        return None;
    }

    Some((
        RecommendationCategory::UrgentChurnComplexity,
        "Actively-changing file with growing complexity, stabilize before adding features".into(),
    ))
}

fn match_circular_impact(
    score: &FileHealthScore,
    is_circular: bool,
) -> Option<(RecommendationCategory, String)> {
    if !is_circular || score.fan_in < 5 {
        return None;
    }

    Some((
        RecommendationCategory::BreakCircularDependency,
        format!(
            "Break import cycle, {} files depend on this, changes cascade through the cycle",
            score.fan_in
        ),
    ))
}

#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
fn match_high_impact_split(
    score: &FileHealthScore,
    thresholds: &DistributionThresholds,
) -> Option<(RecommendationCategory, String)> {
    let fan_in_high = thresholds.fan_in_p95 as usize;
    let fan_in_moderate = thresholds.fan_in_p75 as usize;
    if score.complexity_density <= 0.3
        || (score.fan_in < fan_in_high
            && (score.fan_in < fan_in_moderate || score.function_count < 5))
    {
        return None;
    }

    Some((
        RecommendationCategory::SplitHighImpact,
        format!(
            "Split high-impact file ({} LOC), {} dependents amplify every change",
            score.lines, score.fan_in
        ),
    ))
}

#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
fn match_dead_code(
    score: &FileHealthScore,
    value_exports: usize,
) -> Option<(RecommendationCategory, String)> {
    if score.dead_code_ratio < 0.5 || value_exports < 3 {
        return None;
    }

    let unused_count = (score.dead_code_ratio * value_exports as f64).round() as usize;
    Some((
        RecommendationCategory::RemoveDeadCode,
        format!(
            "Remove {} unused exports to reduce surface area ({:.0}% dead)",
            unused_count,
            score.dead_code_ratio * 100.0
        ),
    ))
}

fn match_hidden_coupling(
    strong_pair: Option<StrongPair<'_>>,
) -> Option<(RecommendationCategory, String)> {
    let (partner, pair) = strong_pair?;
    Some((
        RecommendationCategory::ResolveHiddenCoupling,
        format!(
            "Changes with {} in {} commits ({:.0}% coupling) without an import, \
             make the dependency explicit or move the shared logic into one module",
            display_name(partner),
            pair.shared_revisions,
            pair.degree * 100.0
        ),
    ))
}

fn match_complex_function_extraction(
    score: &FileHealthScore,
    top_fns: Option<&Vec<(String, u32, u16)>>,
) -> Option<(RecommendationCategory, String)> {
    let fns = top_fns?;
    let high: Vec<&(String, u32, u16)> = fns
        .iter()
        .filter(|(_, _, cog)| *cog >= COGNITIVE_EXTRACTION_THRESHOLD)
        .collect();
    if high.is_empty() {
        return None;
    }

    let desc = match high.len() {
        1 => format!(
            "Refactor {} (cognitive: {}) in {}-LOC file to make it easier to read",
            high[0].0, high[0].2, score.lines
        ),
        _ => format!(
            "Refactor {} (cognitive: {}) and {} (cognitive: {}) in {}-LOC file to make them easier to read",
            high[0].0, high[0].2, high[1].0, high[1].2, score.lines
        ),
    };
    Some((RecommendationCategory::ExtractComplexFunctions, desc))
}

fn match_dependency_extraction(
    score: &FileHealthScore,
    thresholds: &DistributionThresholds,
    is_entry: bool,
) -> Option<(RecommendationCategory, String)> {
    if is_entry || score.fan_out < thresholds.fan_out_p90 || score.maintainability_index >= 60.0 {
        return None;
    }

    Some((
        RecommendationCategory::ExtractDependencies,
        format!(
            "Reduce coupling, {}-LOC file imports {} modules, limiting testability",
            score.lines, score.fan_out
        ),
    ))
}

fn match_coverage_gap(score: &FileHealthScore) -> Option<(RecommendationCategory, String)> {
    if score.crap_above_threshold < 2 || score.complexity_density <= 0.3 {
        return None;
    }

    Some((
        RecommendationCategory::AddTestCoverage,
        format!(
            "{} complex functions lack test coverage path, add tests before modifying",
            score.crap_above_threshold
        ),
    ))
}

fn match_circular_fallback(is_circular: bool) -> Option<(RecommendationCategory, String)> {
    if !is_circular {
        return None;
    }

    Some((
        RecommendationCategory::BreakCircularDependency,
        "Break import cycle to reduce change cascade risk".into(),
    ))
}

/// Map recommendation category to confidence level based on data source reliability.
const fn confidence_for_category(category: &RecommendationCategory) -> Confidence {
    match category {
        RecommendationCategory::RemoveDeadCode
        | RecommendationCategory::BreakCircularDependency
        | RecommendationCategory::ExtractComplexFunctions
        | RecommendationCategory::AddTestCoverage => Confidence::High,
        RecommendationCategory::SplitHighImpact
        | RecommendationCategory::ExtractDependencies
        | RecommendationCategory::ResolveHiddenCoupling => Confidence::Medium,
        RecommendationCategory::UrgentChurnComplexity => Confidence::Low,
    }
}

/// Compute effort estimate based on file size, function count, and fan-in.
///
/// Uses adaptive thresholds for fan-in.
#[expect(
    clippy::cast_sign_loss,
    reason = "percentiles and ratios of non-negative counts; float-to-int casts saturate at zero"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "percentile threshold values are bounded by project size"
)]
fn compute_effort_estimate(
    score: &FileHealthScore,
    thresholds: &DistributionThresholds,
) -> EffortEstimate {
    let fan_in_high = thresholds.fan_in_p95 as usize;
    if score.lines >= 500
        || score.fan_in >= fan_in_high
        || (score.function_count >= 15 && score.complexity_density > 0.5)
    {
        EffortEstimate::High
    } else if score.lines < 100 && score.function_count <= 3 && score.fan_in < thresholds.fan_in_p25
    {
        EffortEstimate::Low
    } else {
        EffortEstimate::Medium
    }
}

/// Build structured evidence for a refactoring target based on its category.
/// The per-file evidence lookup maps, bundled so `build_evidence` takes the
/// category and path plus one sources struct instead of seven parameters.
#[derive(Clone, Copy)]
struct EvidenceSources<'a> {
    unused_export_names: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<String>>,
    cycle_members: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<std::path::PathBuf>>,
    direct_callers: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<DirectCallerEvidence>>,
    clone_siblings: &'a rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>>,
    co_change: Option<&'a crate::change_coupling::ChangeHistoryAnalysis>,
}

fn build_evidence(
    category: &RecommendationCategory,
    path: &std::path::Path,
    top_fns: Option<&Vec<(String, u32, u16)>>,
    sources: EvidenceSources<'_>,
) -> Option<TargetEvidence> {
    let EvidenceSources {
        unused_export_names,
        cycle_members,
        direct_callers,
        clone_siblings,
        co_change,
    } = sources;
    let mut evidence = TargetEvidence {
        direct_callers: direct_callers.get(path).cloned().unwrap_or_default(),
        clone_siblings: clone_siblings.get(path).cloned().unwrap_or_default(),
        ..Default::default()
    };

    match category {
        RecommendationCategory::RemoveDeadCode => {
            evidence.unused_exports = unused_export_names.get(path).cloned().unwrap_or_default();
        }
        RecommendationCategory::ExtractComplexFunctions => {
            evidence.complex_functions = evidence_functions(top_fns, true);
        }
        RecommendationCategory::BreakCircularDependency => {
            evidence.cycle_path = cycle_path_evidence(cycle_members, path);
        }
        RecommendationCategory::AddTestCoverage => {
            evidence.complex_functions = evidence_functions(top_fns, false);
        }
        RecommendationCategory::ResolveHiddenCoupling => {
            evidence.co_change_partners = co_change_partner_evidence(co_change, path);
        }
        _ => {}
    }

    if target_evidence_is_empty(&evidence) {
        None
    } else {
        Some(evidence)
    }
}

/// Map top complex functions to evidence entries. When `extraction_only`, keep
/// only functions at or above the cognitive extraction threshold.
fn evidence_functions(
    top_fns: Option<&Vec<(String, u32, u16)>>,
    extraction_only: bool,
) -> Vec<EvidenceFunction> {
    top_fns
        .map(|fns| {
            fns.iter()
                .filter(|(_, _, cog)| !extraction_only || *cog >= COGNITIVE_EXTRACTION_THRESHOLD)
                .map(|(name, line, cog)| EvidenceFunction {
                    name: name.clone(),
                    line: *line,
                    cognitive: *cog,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Render a file's circular-dependency cycle members as display strings.
fn cycle_path_evidence(
    cycle_members: &rustc_hash::FxHashMap<std::path::PathBuf, Vec<std::path::PathBuf>>,
    path: &std::path::Path,
) -> Vec<String> {
    cycle_members
        .get(path)
        .map(|files| {
            files
                .iter()
                .map(|f| f.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Hidden change-coupling partners of `path`, strongest first, capped.
fn co_change_partner_evidence(
    co_change: Option<&crate::change_coupling::ChangeHistoryAnalysis>,
    path: &std::path::Path,
) -> Vec<CoChangePartnerEvidence> {
    co_change.map_or_else(Vec::new, |analysis| {
        analysis
            .partners_of(path)
            .take(MAX_CO_CHANGE_PARTNER_EVIDENCE)
            .map(|(partner, pair)| CoChangePartnerEvidence {
                path: partner.to_path_buf(),
                shared_revisions: pair.shared_revisions,
                degree: pair.degree,
            })
            .collect()
    })
}

fn target_evidence_is_empty(evidence: &TargetEvidence) -> bool {
    evidence.unused_exports.is_empty()
        && evidence.complex_functions.is_empty()
        && evidence.cycle_path.is_empty()
        && evidence.direct_callers.is_empty()
        && evidence.clone_siblings.is_empty()
        && evidence.co_change_partners.is_empty()
}

fn insert_bounded_clone_sibling(
    siblings: &mut Vec<CloneSiblingEvidence>,
    path: &std::path::Path,
    start_line: usize,
    end_line: usize,
    fingerprint: &str,
) {
    let pos = siblings.binary_search_by(|existing| {
        existing
            .path
            .as_path()
            .cmp(path)
            .then_with(|| existing.start_line.cmp(&start_line))
            .then_with(|| existing.end_line.cmp(&end_line))
            .then_with(|| existing.fingerprint.as_str().cmp(fingerprint))
    });
    let Err(idx) = pos else {
        return;
    };
    if idx >= MAX_CLONE_SIBLING_EVIDENCE {
        return;
    }
    siblings.insert(
        idx,
        CloneSiblingEvidence {
            path: path.to_path_buf(),
            start_line,
            end_line,
            fingerprint: fingerprint.to_owned(),
        },
    );
    if siblings.len() > MAX_CLONE_SIBLING_EVIDENCE {
        siblings.pop();
    }
}

fn collect_top_clone_siblings(
    instances: &[fallow_types::duplication::CloneInstance],
    order: &mut Vec<usize>,
    top_siblings: &mut Vec<(usize, usize)>,
) {
    order.clear();
    order.extend(0..instances.len());
    order.sort_unstable_by(|&a, &b| {
        let ia = &instances[a];
        let ib = &instances[b];
        ia.file
            .cmp(&ib.file)
            .then_with(|| ia.start_line.cmp(&ib.start_line))
            .then_with(|| ia.end_line.cmp(&ib.end_line))
            .then_with(|| a.cmp(&b))
    });
    top_siblings.clear();
    for &inst_idx in order.iter() {
        let inst = &instances[inst_idx];
        let same_as_last = top_siblings.last().is_some_and(|&(prev_idx, _)| {
            let prev = &instances[prev_idx];
            prev.file == inst.file
                && prev.start_line == inst.start_line
                && prev.end_line == inst.end_line
        });
        if same_as_last {
            if let Some(last) = top_siblings.last_mut() {
                last.1 += 1;
            }
            continue;
        }
        if top_siblings.len() == MAX_CLONE_SIBLING_EVIDENCE + 1 {
            break;
        }
        top_siblings.push((inst_idx, 1));
    }
}

pub(super) fn build_clone_sibling_evidence(
    report: &DuplicationReport,
) -> rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>> {
    let mut by_path: rustc_hash::FxHashMap<std::path::PathBuf, Vec<CloneSiblingEvidence>> =
        rustc_hash::FxHashMap::default();

    let (_, fingerprints) =
        duplication::CloneFingerprintSet::from_groups_with_ordered(&report.clone_groups);
    let mut order: Vec<usize> = Vec::new();
    let mut top_siblings: Vec<(usize, usize)> = Vec::with_capacity(MAX_CLONE_SIBLING_EVIDENCE + 1);

    for (group, fingerprint) in report.clone_groups.iter().zip(fingerprints) {
        if group.instances.len() < 2 {
            continue;
        }
        // Only the smallest MAX_CLONE_SIBLING_EVIDENCE + 1 distinct locations
        // in a group can ever survive the per-file truncation, since at most
        // one of them can be the instance itself.
        collect_top_clone_siblings(&group.instances, &mut order, &mut top_siblings);

        for (idx, instance) in group.instances.iter().enumerate() {
            let siblings = by_path.entry(instance.file.clone()).or_default();
            for &(sib_idx, count) in &top_siblings {
                if count == 1 && sib_idx == idx {
                    continue;
                }
                let sibling = &group.instances[sib_idx];
                insert_bounded_clone_sibling(
                    siblings,
                    &sibling.file,
                    sibling.start_line,
                    sibling.end_line,
                    &fingerprint,
                );
            }
        }
    }

    by_path
}

#[cfg(test)]
#[path = "targets_tests.rs"]
mod tests;
