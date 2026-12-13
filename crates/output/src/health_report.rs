//! Top-level health report contract.

use crate::{
    ChangeCouplingReport, CoverageGaps, CoverageIntelligenceReport, CssAnalyticsReport,
    FileHealthScore, FrameworkHealthDiagnostics, HealthActionsMeta, HealthFinding, HealthScore,
    HealthSummary, HealthTrend, HotspotFinding, HotspotSummary, LargeFunctionEntry,
    RefactoringTargetFinding, RuntimeCoverageReport, ShallowDirectoriesReport, StylingFinding,
    StylingHealth, TargetThresholds, ThresholdOverrideState, VitalSigns,
};
use fallow_types::output_dead_code::PropDrillingChainFinding;

/// One health section that a run produced.
///
/// A section is in [`HealthReport::sections`] when the run computed it and
/// the report carries its result, also when that result is empty. The value
/// set is open: a later release can add a section, so a consumer must accept
/// a token that it does not know.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum HealthSection {
    /// The run lists the complexity findings in `findings`. An empty list then
    /// means that no function above a threshold is left after the baseline.
    /// Without this token, `findings` is empty because the run did not list
    /// them, and `summary.functions_above_threshold` is the only count.
    Complexity,
    /// `vital_signs`.
    VitalSigns,
    /// `health_score`.
    Score,
    /// `file_scores`.
    FileScores,
    /// `coverage_gaps`.
    CoverageGaps,
    /// `hotspots`. The list can be empty when the run could not read the git
    /// history; `workspace_diagnostics` then tells why.
    Hotspots,
    /// `change_coupling`. The pair list can be empty when the history cannot
    /// show coupling; `workspace_diagnostics` then tells why.
    ChangeCoupling,
    /// `targets`.
    Targets,
    /// `health_trend`.
    Trend,
    /// `runtime_coverage`.
    RuntimeCoverage,
    /// `mutation`: the join of a saved mutation report with the findings
    /// (`--mutation-report`).
    Mutation,
    /// `css_analytics`, `styling_health` and `styling_findings`.
    Css,
    /// `shallow_directories`. Only a run with `--shallow-directories`
    /// produces it.
    ShallowDirectories,
}

/// Why the coverage map gave no measured coverage for a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CrapUnmatchedReason {
    /// The coverage map has no entry for the file. The test configuration
    /// usually did not load or include the file.
    FileNotInMap,
    /// The coverage map has the file, but no entry for the function. The
    /// source can differ from the code that the coverage run measured.
    FunctionNotInMap,
    /// A function in an Angular template file, which takes its estimate from
    /// the owning component. A coverage map has no entry for a template file,
    /// so the unmatched-coverage gate does not count it.
    TemplateInherited,
}

/// A function with an estimated CRAP score at or above the threshold that
/// has no measured coverage.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CrapUnmatchedFunction {
    /// File that holds the function.
    pub path: std::path::PathBuf,
    /// Function name.
    pub name: String,
    /// 1-based line of the function.
    pub line: u32,
    /// 0-based column of the function.
    pub col: u32,
    /// Cyclomatic complexity that the CRAP formula used.
    pub cyclomatic: u16,
    /// CRAP score from the static coverage estimate.
    pub estimated_crap: f64,
    /// Why the coverage map gave no measured coverage.
    pub reason: CrapUnmatchedReason,
}

/// Result of complexity analysis for reporting.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HealthReport {
    /// Functions and synthetic template entries exceeding complexity
    /// thresholds, sorted by the --sort criteria. Each entry wraps its
    /// inner `ComplexityViolation` payload (flattened on the wire) with
    /// the typed `actions` list and an optional audit-mode `introduced`
    /// flag.
    pub findings: Vec<HealthFinding>,
    /// Summary statistics.
    pub summary: HealthSummary,
    /// The sections that this run produced, in a fixed order. A renderer
    /// reads it to tell an empty section from a section that the run did not
    /// produce: `findings` is the complexity list only when `complexity` is
    /// in this array. The value set is open (see [`HealthSection`]). Absent
    /// in an envelope from a fallow version before this member, and on a
    /// report that no health run built.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_open_sections"
    )]
    pub sections: Option<Vec<HealthSection>>,
    /// Configured threshold override states. Entries are emitted for active
    /// exceptions, stale exceptions, and full-run no-match cleanup hints.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threshold_overrides: Vec<ThresholdOverrideState>,
    /// `fallow-override-threshold-next-line` comment states, one row per
    /// comment and threshold dimension. The status values are the values of
    /// `threshold_overrides`. Absent when the project has no such comment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_threshold_overrides: Vec<crate::InlineThresholdOverrideState>,
    /// `fallow-override-threshold-next-line` comments with a problem. Such a
    /// comment has no effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline_threshold_override_problems: Vec<crate::InlineThresholdOverrideProblem>,
    /// Functions whose estimated CRAP score reaches the threshold, but that
    /// the coverage map does not match. Present only when a coverage map is
    /// loaded and `health.crapCoverage` is `measured` or the
    /// unmatched-coverage gate is armed. An empty array then means that the
    /// map matched every such function. Limited to the scope of the findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crap_unmatched: Option<Vec<CrapUnmatchedFunction>>,
    /// Project-wide vital signs (always computed from available data).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vital_signs: Option<VitalSigns>,
    /// Project-wide health score. A plain `fallow health` run prints it. A run
    /// that selects sections prints it only with `--score`, `--min-score` or
    /// `--trend`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_score: Option<HealthScore>,
    /// Per-file health scores. A plain `fallow health` run prints them. A run
    /// that selects sections prints them only with `--file-scores`. Sorted
    /// by risk-aware triage concern, combining low maintainability and high
    /// CRAP risk. Zero-function files (barrels) are excluded by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_scores: Vec<FileHealthScore>,
    /// Static coverage gaps.
    ///
    /// Populated when coverage gaps are explicitly requested, or when the
    /// top-level `health` command allows config severity to surface them in the
    /// default report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_gaps: Option<CoverageGaps>,
    /// Located prop-drilling chains (React/Preact props forwarded unchanged
    /// through 2 or more components). Only present when the opt-in
    /// `prop-drilling` rule is enabled (it defaults to off). Each entry carries
    /// the source, every pass-through hop, and the consumer with file + line +
    /// component, so CI / an agent can act. Surfaced alongside hotspots as a
    /// graph-derived health signal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prop_drilling_chains: Vec<PropDrillingChainFinding>,
    /// Hotspot entries combining git churn with complexity. Only present when
    /// --hotspots is used. Sorted by score descending (highest risk first).
    /// Each entry wraps its inner `HotspotEntry` payload (flattened on the
    /// wire) with a typed `actions` list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hotspots: Vec<HotspotFinding>,
    /// Hotspot analysis summary.
    ///
    /// Set whenever the run measured churn, which needs readable git history;
    /// `--hotspots` adds the per-file [`hotspots`](Self::hotspots) listing
    /// beside it rather than gating this summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotspot_summary: Option<HotspotSummary>,
    /// Hidden change coupling: file pairs that change together in the git
    /// history without an import or re-export chain between them. Present
    /// when the hotspots section ran and the run read the git history.
    /// Advisory: no health score weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_coupling: Option<ChangeCouplingReport>,
    /// Directories whose interface is as large as what they hide. Present
    /// when the run has `--shallow-directories`. Advisory: no health score
    /// weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shallow_directories: Option<ShallowDirectoriesReport>,
    /// Runtime coverage findings from the runtime coverage add-on (only
    /// populated with `--runtime-coverage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_coverage: Option<RuntimeCoverageReport>,
    /// The join of a saved mutation report with the complexity findings
    /// (only populated with `--mutation-report`). It never changes the CRAP
    /// scores or the health score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutation: Option<crate::HealthMutationSummary>,
    /// Combined coverage, runtime, complexity, and change-scope verdicts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage_intelligence: Option<CoverageIntelligenceReport>,
    /// Functions exceeding 60 LOC (very high risk). Only present when unit size
    /// very-high-risk bin >= 3%. Sorted by line count descending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub large_functions: Vec<LargeFunctionEntry>,
    /// Number of large functions that `--top` cut from `large_functions`.
    /// Omitted when no row was cut. The full count is
    /// `large_functions.length + large_functions_omitted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub large_functions_omitted: Option<usize>,
    /// Ranked refactoring recommendations. Only present when --targets is used.
    /// Sorted by efficiency (priority/effort) descending. Each entry wraps
    /// its inner `RefactoringTarget` payload (flattened on the wire) with
    /// a typed `actions` list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<RefactoringTargetFinding>,
    /// Adaptive thresholds used for target scoring (only set with `--targets`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_thresholds: Option<TargetThresholds>,
    /// Health trend comparison against a previous snapshot (only set with `--trend`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_trend: Option<HealthTrend>,
    /// Audit breadcrumb explaining systemic action-array adjustments. Present
    /// only when at least one adjustment was made (e.g., health finding
    /// suppression hints omitted because a baseline is active). When --group-by
    /// is active, each entry of `groups` may carry its own `actions_meta`
    /// describing the same omission so per-group consumers do not need to walk
    /// back to the report root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions_meta: Option<HealthActionsMeta>,
    /// Optional framework-specific detector coverage. Present only when the
    /// health run already needed the dead-code analysis output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framework_health: Option<FrameworkHealthDiagnostics>,
    /// Structural CSS analytics (specificity hotspots, `!important` density,
    /// over-complex selectors, deep nesting). Present only with `--css`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css_analytics: Option<CssAnalyticsReport>,
    /// Styling-health score and letter grade: a second health axis derived from
    /// the CSS analytics (the design-system axis), orthogonal to the JS/TS code
    /// `health_score`. Present only with `--css` (the same condition as
    /// `css_analytics`), so a plain `fallow health` run is byte-unchanged. The
    /// code score is never affected by this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub styling_health: Option<StylingHealth>,
    /// Advisory styling findings: the graduation of the descriptive css
    /// candidates into first-class, severity-aware, suppressible findings
    /// surfaced in `fallow audit`. Verdict-neutral by default (the rule defaults
    /// to `warn`); the styling domain's OWN findings collection, not the dead-code
    /// `AnalysisResults`. Present only with `--css`; empty is skipped so a plain
    /// run is byte-unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub styling_findings: Vec<StylingFinding>,
    /// Per-file top render fan-in for the descriptive human drill-down only.
    #[serde(skip)]
    pub render_fan_in_top: rustc_hash::FxHashMap<std::path::PathBuf, (String, u32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_report_skips_empty_collections() {
        let report = HealthReport::default();
        let json = serde_json::to_string(&report).expect("health report should serialize");
        assert!(!json.contains("file_scores"));
        assert!(!json.contains("hotspots"));
        assert!(!json.contains("hotspot_summary"));
        assert!(!json.contains("runtime_coverage"));
        assert!(!json.contains("coverage_intelligence"));
        assert!(!json.contains("large_functions"));
        assert!(!json.contains("targets"));
        assert!(!json.contains("threshold_overrides"));
        assert!(!json.contains("vital_signs"));
        assert!(!json.contains("health_score"));
        assert!(!json.contains("framework_health"));
        assert!(!json.contains("css_analytics"));
        assert!(!json.contains("styling_health"));
        assert!(!json.contains("styling_findings"));
    }
}

/// Read `sections` from a saved envelope. The value set is open, so a token
/// from a later fallow version is skipped instead of failing the whole read.
fn deserialize_open_sections<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<HealthSection>>, D::Error> {
    let tokens: Option<Vec<serde_json::Value>> = serde::Deserialize::deserialize(deserializer)?;
    Ok(tokens.map(|tokens| {
        tokens
            .into_iter()
            .filter_map(|token| serde_json::from_value(token).ok())
            .collect()
    }))
}

#[cfg(test)]
mod open_sections_tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Envelope {
        #[serde(default, deserialize_with = "deserialize_open_sections")]
        sections: Option<Vec<HealthSection>>,
    }

    #[test]
    fn an_unknown_section_token_is_skipped() {
        let envelope: Envelope =
            serde_json::from_str(r#"{"sections":["complexity","later-section","hotspots"]}"#)
                .expect("an unknown token must not fail the read");
        assert_eq!(
            envelope.sections,
            Some(vec![HealthSection::Complexity, HealthSection::Hotspots])
        );
    }

    #[test]
    fn an_absent_member_stays_absent() {
        let envelope: Envelope = serde_json::from_str("{}").expect("valid envelope");
        assert_eq!(envelope.sections, None);
    }
}
