//! Impact report output contracts.

use crate::root_envelopes::{attach_telemetry_meta, serialize_named_json_output};
use fallow_types::envelope::Meta;
use serde::{Deserialize, Serialize};

/// Per-category finding counts captured at a recorded run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImpactCounts {
    /// Sum of the category counts.
    pub total_findings: usize,
    /// Dead-code findings.
    pub dead_code: usize,
    /// Complexity findings.
    pub complexity: usize,
    /// Duplication findings.
    pub duplication: usize,
}

impl ImpactCounts {
    /// Counts with `total_findings` derived as the sum of the categories.
    #[must_use]
    pub fn from_combined(dead_code: usize, complexity: usize, duplication: usize) -> Self {
        Self {
            total_findings: dead_code + complexity + duplication,
            dead_code,
            complexity,
            duplication,
        }
    }
}

/// Recorded gate runs grouped by the gate that produced them. Local
/// provenance only: the store never leaves the machine, so this answers "where
/// do my gate runs come from", never "how widely is fallow adopted".
///
/// Counted over the recorded runs the store still holds, which is the same
/// window `record_count` reports. The store keeps a bounded number of runs and
/// drops the oldest, so on a long-lived project these are the shape of recent
/// gate activity, not a lifetime total: read them as a floor. Absent when no
/// run in that window carries a gate source, which is not the same as "no gate
/// ever ran here".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct GateRunCounts {
    /// Runs recorded by the agent gate (`--gate-marker agent`).
    pub agent: usize,
    /// Runs recorded by the git pre-commit hook (`--gate-marker pre-commit`).
    pub pre_commit: usize,
    /// Runs recorded by a CI gate (`--gate-marker ci`).
    pub ci: usize,
    /// Gate runs whose marker this build does not recognise, plus every gate
    /// run recorded before the store kept its source (store schema 6 and older).
    pub unknown: usize,
}

impl GateRunCounts {
    /// Whether any gate run was recorded at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.agent == 0 && self.pre_commit == 0 && self.ci == 0 && self.unknown == 0
    }
}

/// A commit-gate containment event recorded by `fallow project impact`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContainmentEvent {
    /// Timestamp when the commit gate blocked the commit.
    pub blocked_at: String,
    /// Timestamp when a later run passed clean.
    pub cleared_at: String,
    /// Abbreviated SHA of the cleared commit, when in a git repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    /// Finding counts at the moment the gate blocked.
    pub blocked_counts: ImpactCounts,
}

/// A resolved or suppressed finding attribution event.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ResolutionEvent {
    /// Finding kind that was resolved or suppressed, e.g. `unused-export`.
    pub kind: String,
    /// Root-relative path of the resolved finding.
    pub path: String,
    /// Symbol name, for symbol-level findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Abbreviated SHA of the resolving commit, when in a git repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    /// Timestamp the resolution was recorded.
    pub timestamp: String,
}

/// Why Impact tracking is (or is not) active for a project. `Project` = an
/// explicit per-repo `enable`; `User` = the user-global default with no per-repo
/// decision; `Default` = off (no per-repo decision and no global default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum EnabledSource {
    /// Explicit per-repo enable/disable decision.
    Project,
    /// User-global default with no per-repo decision.
    User,
    /// Off: no per-repo decision and no global default.
    Default,
}

/// Direction of a count trend between two recorded runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ImpactTrendDirection {
    /// Finding count went down.
    Improving,
    /// Finding count went up.
    Declining,
    /// Within tolerance.
    Stable,
}

/// A computed trend between the two most recent records.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TrendSummary {
    /// Trend direction between the two runs.
    pub direction: ImpactTrendDirection,
    /// Signed delta in total findings, current minus previous.
    pub total_delta: i64,
    /// Total findings in the earlier run.
    pub previous_total: usize,
    /// Total findings in the later run.
    pub current_total: usize,
}

crate::wire::report_version!(ImpactReportSchemaVersion);

/// The rendered impact report, derived purely from the store.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project impact --format json")
)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct ImpactReport {
    /// Output-shape version for this report, so JSON consumers have a
    /// forward-compat signal independent of the on-disk store version. Always
    /// present; bumped only on a breaking change to this report's wire shape.
    pub schema_version: ImpactReportSchemaVersion,
    /// Whether impact tracking is active for this project.
    pub enabled: bool,
    /// WHY tracking is on or off: `project` (an explicit per-repo enable/disable
    /// decision), `user` (the user-global default with no per-repo decision), or
    /// `default` (off, no per-repo decision and no global default). Combine with
    /// `explicit_decision` to tell a never-asked off-state (`enabled:false`,
    /// `explicit_decision:false`, offer to enable) from a declined-here one
    /// (`enabled:false`, `explicit_decision:true`, do not nag).
    pub enabled_source: EnabledSource,
    /// Number of recorded runs in the store.
    pub record_count: usize,
    /// `_meta` block. A `--format json` run of the CLI always sets
    /// `telemetry.analysis_run_id`. With `--explain`, it also holds the docs
    /// URL and the field definitions.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
    /// Timestamp of the earliest recorded run; absent with no records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_recorded: Option<String>,
    /// Git SHA of the most recent recorded run, so a consumer can tell which
    /// commit the `surfacing` counts belong to. This is an abbreviated SHA
    /// (`git rev-parse --short`), so it is for display/correlation only and will
    /// not match a full 40-character SHA from `$GITHUB_SHA` or the git API
    /// without expansion. None when the latest run had no SHA (not a git repo)
    /// or there are no records yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_git_sha: Option<String>,
    /// Counts from the most recent recorded run. These are changed-file scoped
    /// (each record comes from a `fallow audit` run, whose default `new-only`
    /// gate counts only findings in the changed files of that run), NOT a
    /// whole-project total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surfacing: Option<ImpactCounts>,
    /// Trend between the two most recent records. None until two records exist.
    /// Trend between the two most recent changed-file records. None until two
    /// records exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<TrendSummary>,
    /// Counts from the most recent whole-project `fallow` run. Whole-project
    /// scope (not changed-file), so this is the current finding total across the
    /// whole repo, context next to the actionable changed-file `surfacing`
    /// count. None until a full `fallow` run has been recorded. v1.6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_surfacing: Option<ImpactCounts>,
    /// Trend between the two most recent whole-project records. Comparable over
    /// time (same whole-project denominator every run), unlike the changed-file
    /// `trend`. None until two full `fallow` runs exist. v1.6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_trend: Option<TrendSummary>,
    /// Recorded gate runs grouped by source, over the same bounded window of
    /// recorded runs `record_count` reports. A floor, not a lifetime total, and
    /// absent when no run in that window carries a gate source. Local
    /// provenance, never an adoption metric.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_runs: Option<GateRunCounts>,
    /// Lifetime count of commit-gate containment events.
    pub containment_count: usize,
    /// Most recent containment events (newest last), capped for display.
    pub recent_containment: Vec<ContainmentEvent>,
    /// Lifetime count of findings fallow credits as genuinely resolved (code
    /// removed or refactored, never a `fallow-ignore`). v1.5.
    pub resolved_total: usize,
    /// Lifetime count of findings silenced by a newly-added `fallow-ignore`.
    /// Reported as honest context, never as a win. v1.5.
    pub suppressed_total: usize,
    /// Most recent resolution events (newest last), capped for display. v1.5.
    pub recent_resolved: Vec<ResolutionEvent>,
    /// Whether per-finding attribution has a baseline yet. False on a freshly
    /// upgraded v1 store (no frontier captured), which the renderer uses to show
    /// "resolution tracking starts from your next run" instead of a bare zero.
    pub attribution_active: bool,
    /// Whether the local agent onboarding prompt has been explicitly declined.
    /// Stored in the user config dir (per project) so agents avoid cross-session
    /// nags without writing into the repo.
    pub onboarding_declined: bool,
    /// Whether the user ever made an explicit enable/disable decision for
    /// Impact tracking. `enabled: false` with `explicit_decision: false` means
    /// "never asked"; with `true` it means "asked and declined". Agents use
    /// this to offer the impact opt-in exactly once per project.
    pub explicit_decision: bool,
}

crate::wire::report_version!(CrossRepoImpactSchemaVersion);

/// Grand totals across every tracked project (including repos whose directory no
/// longer exists on disk: their past wins still count toward lifetime impact).
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CrossRepoTotals {
    /// Lifetime genuinely-resolved findings across projects.
    pub resolved_total: usize,
    /// Lifetime `fallow-ignore` suppressions across projects.
    pub suppressed_total: usize,
    /// Lifetime commit-gate containment events across projects.
    pub containment_count: usize,
    /// Sum of whole-project finding totals across projects that have a full-run
    /// baseline, as of each project's last full `fallow` run (not a simultaneous
    /// snapshot).
    pub project_wide_findings: usize,
    /// Projects that have recorded at least one full `fallow` run.
    pub projects_with_baseline: usize,
}

/// One project's row in the cross-repo roll-up.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CrossRepoProjectEntry {
    /// Stable, non-reversible project key (the store filename stem); the
    /// cross-tool/cross-run join key. Never a path.
    pub project_key: String,
    /// Repo basename for display (never a full path). Absent on pre-v5 stores
    /// (the row falls back to the short key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Timestamp of the project's most recent recorded run (changed-file or
    /// whole-project), for the LAST RUN column and the default `recent` sort.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_recorded: Option<String>,
    /// The full per-project report (identical shape to `fallow project impact --format
    /// json`), reused verbatim so the per-project wire contract is the sub-shape.
    pub report: ImpactReport,
}

/// The cross-repo aggregate report, `fallow project impact --all --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project impact --all --format json")
)]
pub struct CrossRepoImpactReport {
    /// Cross-repo output schema version; currently serialized as the string `"2"`.
    pub schema_version: CrossRepoImpactSchemaVersion,
    /// Per-project stores successfully parsed (add `unreadable_count` for the
    /// total number of store files found in the user config dir).
    pub project_count: usize,
    /// Stores with recorded history (the rows in `projects`); excludes
    /// enabled-but-empty stores, which are still counted in `project_count`.
    pub tracked_count: usize,
    /// Stores that failed to parse and were skipped (corrupt or newer-schema).
    pub unreadable_count: usize,
    /// Grand totals across every tracked project.
    pub totals: CrossRepoTotals,
    /// Per-project rows, one for each store with recorded history.
    pub projects: Vec<CrossRepoProjectEntry>,
}

/// Serialize the `fallow project impact --format json` envelope.
///
/// # Errors
///
/// Returns a serde error when the report cannot be converted to JSON.
pub fn serialize_impact_json_output(
    report: ImpactReport,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(report, "impact")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

/// Serialize the `fallow project impact --all --format json` envelope.
///
/// # Errors
///
/// Returns a serde error when the report cannot be converted to JSON.
pub fn serialize_cross_repo_impact_json_output(
    report: CrossRepoImpactReport,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(report, "impact-cross-repo")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

crate::wire::report_version!(ImpactMutationSchemaVersion);

/// Mutation subcommand executed under `fallow project impact`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ImpactMutationAction {
    /// Enabled Impact tracking for the current project.
    Enable,
    /// Disabled Impact tracking for the current project.
    Disable,
    /// Updated the user-global default for new projects.
    Default,
    /// Deleted stored Impact history.
    Reset,
}

/// User-global Impact default setting (`on` or `off`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ImpactDefaultState {
    /// Record Impact in new projects by default.
    On,
    /// Require per-project opt-in for new projects.
    Off,
}

/// Scope of a `fallow project impact reset` mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ImpactResetScope {
    /// Reset only the current project's Impact history.
    Project,
    /// Reset Impact history for every project.
    All,
}

/// Result of `fallow project impact enable|disable|default|reset --format json`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow project impact enable|disable|default|reset --format json")
)]
pub struct ImpactMutationOutput {
    /// Output-shape version for this mutation result; currently `1`.
    pub schema_version: ImpactMutationSchemaVersion,
    /// Mutation subcommand that ran.
    pub action: ImpactMutationAction,
    /// Effective enabled state after `enable`, `disable`, or `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Whether the effective setting changed (`enable`, `disable`, `default`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<bool>,
    /// User-global default setting after `default` (`"on"` or `"off"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<ImpactDefaultState>,
    /// Scope of `reset` (`"project"` or `"all"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<ImpactResetScope>,
    /// Whether `reset` removed any stored Impact history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
}

/// Serialize the `fallow project impact enable|disable|default|reset --format json` envelope.
///
/// # Errors
///
/// Returns a serde error when the mutation result cannot be converted to JSON.
pub fn serialize_impact_mutation_json_output(
    output: ImpactMutationOutput,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(output, "impact")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn impact_report() -> ImpactReport {
        ImpactReport {
            schema_version: ImpactReportSchemaVersion::V1,
            enabled: true,
            enabled_source: EnabledSource::Project,
            record_count: 0,
            meta: None,
            first_recorded: None,
            latest_git_sha: None,
            surfacing: None,
            trend: None,
            project_surfacing: None,
            project_trend: None,
            gate_runs: None,
            containment_count: 0,
            recent_containment: Vec::new(),
            resolved_total: 0,
            suppressed_total: 0,
            recent_resolved: Vec::new(),
            attribution_active: false,
            onboarding_declined: false,
            explicit_decision: true,
        }
    }

    #[test]
    fn impact_json_output_uses_named_root_contract() {
        let value = serialize_impact_json_output(impact_report(), Some("run-1"))
            .expect("impact report should serialize");

        assert_eq!(value["kind"], "impact");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-1");
    }

    #[test]
    fn cross_repo_impact_json_output_uses_named_root_contract() {
        let report = CrossRepoImpactReport {
            schema_version: CrossRepoImpactSchemaVersion::V1,
            project_count: 1,
            tracked_count: 1,
            unreadable_count: 0,
            totals: CrossRepoTotals::default(),
            projects: vec![CrossRepoProjectEntry {
                project_key: "demo".to_string(),
                label: None,
                last_recorded: None,
                report: impact_report(),
            }],
        };

        let value = serialize_cross_repo_impact_json_output(report, Some("run-2"))
            .expect("cross-repo impact report should serialize");

        assert_eq!(value["kind"], "impact-cross-repo");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["project_count"], 1);
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-2");
    }

    #[test]
    fn impact_mutation_envelope_sets_kind_protocol_and_schema_version() {
        let value = serialize_impact_mutation_json_output(
            ImpactMutationOutput {
                schema_version: ImpactMutationSchemaVersion::V1,
                action: ImpactMutationAction::Enable,
                enabled: Some(true),
                changed: Some(true),
                default: None,
                scope: None,
                removed: None,
            },
            None,
        )
        .expect("impact mutation output should serialize");
        assert_eq!(value["kind"], "impact");
        assert!(value["protocol_version"].is_u64());
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["action"], "enable");
        assert_eq!(value["enabled"], true);
        assert_eq!(value["changed"], true);
        assert!(value.get("default").is_none());
        assert!(value.get("scope").is_none());
        assert!(value.get("removed").is_none());
    }
}
