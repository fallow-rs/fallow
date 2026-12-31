//! Root JSON output envelopes shared by CLI and programmatic consumers.

use fallow_types::envelope::{ElapsedMs, Meta, SchemaVersion, TelemetryMeta, ToolVersion};
use fallow_types::output::NextStep;
use fallow_types::workspace::WorkspaceDiagnostic;
use serde::Serialize;

/// Current schema version for `fallow audit --format json`.
pub const AUDIT_SCHEMA_VERSION: u32 = 1;

/// Current schema version for bare combined JSON output.
pub const COMBINED_SCHEMA_VERSION: u32 = 1;

/// Schema projection for the audit envelope's exact version.
#[cfg(feature = "schema")]
#[expect(dead_code, reason = "schema-only type used by the field projection")]
#[derive(schemars::JsonSchema)]
#[schemars(extend("const" = AUDIT_SCHEMA_VERSION))]
struct AuditSchemaVersion(u32);

/// Schema projection for the combined envelope's exact version.
#[cfg(feature = "schema")]
#[expect(dead_code, reason = "schema-only type used by the field projection")]
#[derive(schemars::JsonSchema)]
#[schemars(extend("const" = COMBINED_SCHEMA_VERSION))]
struct CombinedSchemaVersion(u32);

/// Serialize an output envelope and apply an explicit root discriminator.
///
/// Use this for command surfaces whose runtime shape is already a typed
/// envelope struct and does not need to pass through the schema-only
/// [`FallowOutput`] enum just to get a top-level `kind`.
///
/// # Errors
///
/// Returns a serde error when the provided envelope cannot be converted to a
/// JSON value.
pub fn serialize_named_json_output<T: Serialize>(
    output: T,
    kind: &'static str,
) -> Result<serde_json::Value, serde_json::Error> {
    render_model(output, kind).map(crate::wire::into_report)
}

/// Build the internal input of the live formatters before the JSON projection.
pub fn render_model<T: Serialize>(
    output: T,
    kind: &'static str,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serde_json::to_value(output)?;
    apply_root_kind(&mut value, kind);
    Ok(value)
}

/// Serialize a typed `fallow audit --format json` envelope with the standard
/// root discriminator policy.
///
/// # Errors
///
/// Returns a serde error when the provided envelope cannot be converted to a
/// JSON value.
pub fn serialize_audit_json_output<
    Verdict,
    Summary,
    Attribution,
    DeadCode,
    Duplication,
    Complexity,
>(
    output: AuditOutput<Verdict, Summary, Attribution, DeadCode, Duplication, Complexity>,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error>
where
    Verdict: Serialize,
    Summary: Serialize,
    Attribution: Serialize,
    DeadCode: Serialize,
    Duplication: Serialize,
    Complexity: Serialize,
{
    let mut value = serde_json::to_value(output)?;
    apply_root_kind(&mut value, "audit");
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

/// Serialize a typed bare `fallow --format json` combined envelope with the
/// standard root discriminator policy.
///
/// # Errors
///
/// Returns a serde error when the provided envelope cannot be converted to a
/// JSON value.
pub fn serialize_combined_json_output<Check, Duplication, Health>(
    output: CombinedOutput<Check, Duplication, Health>,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error>
where
    Check: Serialize,
    Duplication: Serialize,
    Health: Serialize,
{
    let mut value = serde_json::to_value(output)?;
    apply_root_kind(&mut value, "combined");
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

/// Put the `schema_version` of an embedded section first in its object.
///
/// The audit and combined envelopes embed the bodies of standalone envelopes
/// without their root header. The section version lets a consumer pin the
/// section contract apart from the root contract. A value that is not an
/// object is left as it is.
pub fn insert_section_schema_version(section: &mut serde_json::Value, version: u32) {
    if let serde_json::Value::Object(map) = section {
        map.shift_insert(
            0,
            "schema_version".to_string(),
            serde_json::Value::from(version),
        );
    }
}

/// Apply a document-root discriminator.
pub fn apply_root_kind(value: &mut serde_json::Value, kind: &'static str) {
    if let serde_json::Value::Object(map) = value {
        let previous = map.shift_insert(
            0,
            "kind".to_string(),
            serde_json::Value::String(kind.to_string()),
        );
        if let Some(previous) = previous
            && let Some(current) = map.get_mut("kind")
        {
            *current = previous;
        }
    }
}

/// Attach telemetry metadata to a JSON root object when a run id is available.
pub fn attach_telemetry_meta(value: &mut serde_json::Value, analysis_run_id: Option<&str>) {
    let Some(analysis_run_id) = analysis_run_id else {
        return;
    };
    let serde_json::Value::Object(map) = value else {
        return;
    };
    let meta = map
        .entry("_meta".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !meta.is_object() {
        *meta = serde_json::Value::Object(serde_json::Map::new());
    }
    if let serde_json::Value::Object(meta_map) = meta {
        meta_map.insert(
            "telemetry".to_string(),
            serde_json::json!({ "analysis_run_id": analysis_run_id }),
        );
    }
}

/// `fallow audit --format json` envelope.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(title = "fallow audit --format json"))]
pub struct AuditOutput<Verdict, Summary, Attribution, DeadCode, Duplication, Complexity> {
    /// Audit output schema version.
    #[cfg_attr(feature = "schema", schemars(with = "AuditSchemaVersion"))]
    pub schema_version: SchemaVersion,
    /// Fallow CLI version that produced this output.
    pub version: ToolVersion,
    /// Command discriminator singleton: always `audit`.
    pub command: AuditCommand,
    /// Gate verdict for the audited change.
    pub verdict: Verdict,
    /// Number of changed files in the audit scope. When it is 0, the audit
    /// runs no analysis, the verdict is `pass`, and the output omits `dead_code`,
    /// `architecture`, `duplication` and `health`. An absent section with a
    /// count above 0 means that `skipped` names the analysis.
    pub changed_files_count: u32,
    /// Git ref the change was diffed against.
    pub base_ref: String,
    /// Human-readable provenance of `base_ref`, e.g. `merge-base with
    /// origin/main`, `local main`, or `FALLOW_AUDIT_BASE=upstream/main`.
    /// Present when the base was auto-detected or set via `FALLOW_AUDIT_BASE`;
    /// absent for an explicit `--base` (the ref the user typed is already
    /// self-describing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_description: Option<String>,
    /// Commit SHA of the audited head tree, when resolvable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Wall-clock analysis duration in milliseconds.
    pub elapsed_ms: ElapsedMs,
    /// True when base-snapshot analysis was skipped, so new-vs-inherited
    /// attribution could not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_snapshot_skipped: Option<bool>,
    /// Aggregate finding counts for the audited change.
    pub summary: Summary,
    /// New-vs-inherited attribution of findings against the base.
    pub attribution: Attribution,
    /// The verdict of every gate this run evaluated, keyed by name. The CLI
    /// always emits it, with the command's default exit rule in it also when
    /// no flag armed a gate, so a CI integration reads the verdict instead of
    /// guessing from a process status it usually cannot see. A gate fails the
    /// build when `status` is `fail` and `enforced` is true. The typed
    /// programmatic API runs no CLI gate and leaves it absent. See
    /// [`crate::GateOutcomes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_outcomes: Option<crate::GateOutcomes>,
    /// The guardrails that the change weakens and the baseline entries that it
    /// adds. Present when the weakening gate or the baseline growth gate is
    /// on. An agent gate also gets it for a gate that is off, with `enforced:
    /// false`. The verdict of a gate stays in `gate_outcomes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrails: Option<crate::GuardrailsReport>,
    /// `_meta` block. A `--format json` run of the CLI always sets
    /// `telemetry.analysis_run_id`. With `--explain`, it also holds the metric
    /// and rule definitions.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
    /// Dead-code findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    /// Also absent when `skipped` names `dead-code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_code: Option<DeadCode>,
    /// Duplication findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    /// Also absent when `skipped` names `duplication`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<Duplication>,
    /// Complexity findings scoped to the audit changeset. Absent when
    /// `changed_files_count` is 0, because the audit then runs no analysis.
    /// Also absent when `skipped` names `health`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complexity: Option<Complexity>,
    /// Diff-risk findings: facts about the change itself, such as weakened
    /// tests or added suppressions. Every finding is introduced. Absent when
    /// the change has no diff-risk finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_risk: Option<crate::DiffRiskReport>,
    /// Changes of the gate settings (`audit.failOnWeakening`, `audit.gate`,
    /// `audit.failOnFindings`, `audit.failOnBaselineGrowth`, and the paths of
    /// the `baselines` section) and of the `sealed` flag of each config source
    /// between the base and the head config chain. A `relaxed` record gives a
    /// `policy-relaxed` weakening signal. Absent when the change touches no
    /// config file, or changes none of these values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_changes: Option<Vec<crate::PolicyChange>>,
    /// Facts about each complexity finding that the change cleared: the
    /// cognitive total of the function with its single-use helpers read
    /// inline, on base and on head, and the data coupling of each new helper.
    /// Facts only: no entry is a finding, and none changes the verdict or the
    /// exit code. Absent when no base comparison ran or the change cleared no
    /// complexity finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_complexity: Option<crate::ClearedComplexityReport>,
    /// New workspace packages and new internal workspace dependencies of the
    /// change, read from the changed `package.json` files. Advisory: no entry
    /// changes the verdict or the exit code. Absent when the change added
    /// neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_changes: Option<crate::WorkspaceChangesReport>,
    /// The complete list of the workspace diagnostics of the audit, one time
    /// each. The run notices come first, such as a flag without effect. The
    /// diagnostics of the dead-code, duplication and health analyses follow,
    /// sorted by path, kind and message. Absent when the run has none.
    ///
    /// One kind is an exception: `no-source-files-analyzed` is present only
    /// when every analysis that ran had no source file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Read-only follow-up commands computed from this run's findings. See
    /// `CheckOutput::next_steps` for the contract.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_steps: Vec<NextStep>,
    /// Each analysis that the audit leaves out, with the reason, in the order
    /// dead code, architecture, duplication, health. The report has no section
    /// for an analysis in this list. Omitted when the audit leaves out no
    /// analysis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedAnalysis>,
}

/// Audit command singleton carried by [`AuditOutput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AuditCommand {
    /// The only value: `audit`.
    Audit,
}

/// Bare `fallow --format json` envelope.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow --format json (bare, combined)")
)]
pub struct CombinedOutput<Check, Duplication, Health> {
    /// Combined output schema version.
    #[cfg_attr(feature = "schema", schemars(with = "CombinedSchemaVersion"))]
    pub schema_version: SchemaVersion,
    /// Fallow CLI version that produced this output.
    pub version: ToolVersion,
    /// Wall-clock analysis duration in milliseconds.
    pub elapsed_ms: ElapsedMs,
    /// The verdict of every gate this run evaluated, keyed by name. The CLI
    /// always emits it, with the default exit rule of each section that ran
    /// (`error-severity-findings`, `duplication-findings`, `health-findings`). A coverage rule
    /// at `error` adds `health-coverage-gaps`. Every format exits 1 if any
    /// enforced gate fails. `--fail-on-findings` and `--ci` promote warnings
    /// to errors. `--report-only`
    /// keeps the verdicts and sets `enforced` to false for every gate.
    /// The typed programmatic API leaves this field absent. See [`crate::GateOutcomes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_outcomes: Option<crate::GateOutcomes>,
    /// Every narrowing or shaping request this run received, keyed by name,
    /// absent when it was asked for nothing. An entry whose `status` is not
    /// `applied` means the run could not do what it was asked and reported
    /// something wider instead, so what follows is a valid report of a scope
    /// nobody requested. Honoured requests are published too, with
    /// `status: "applied"`, so an absent object means "nothing was asked for",
    /// never "nothing failed". See [`crate::RequestOutcomes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_outcomes: Option<crate::RequestOutcomes>,
    /// Applied package Git refs of the `dead_code` and `duplication` sections. The map
    /// does not narrow the `health` section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub package_baselines: Vec<crate::PackageBaselineStatus>,
    /// Grouping axis requested via `--group-by`, absent when ungrouped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grouped_by: Option<crate::GroupByMode>,
    /// `_meta` block. A `--format json` run of the CLI always sets
    /// `telemetry.analysis_run_id`. With `--explain`, it also holds one block
    /// for each section.
    #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<CombinedMeta>,
    /// Dead-code section of the combined run. Absent when `skipped` names
    /// `dead-code`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// Duplication section of the combined run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<Duplication>,
    /// Health section of the combined run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// Workspace-discovery, source-discovery, and analysis-stage diagnostics
    /// for the run (issue #2366). See `CheckOutput::workspace_diagnostics` for
    /// the full contract: root-relative paths, omitted when empty. The
    /// combined envelope carries them here rather than inside a section, so a
    /// run that skips a section (`--skip-analyses dead-code`, `--only-analyses health`,
    /// `--only-analyses duplication`) still reports every diagnostic its analyses recorded.
    /// One kind is an exception: `no-source-files-analyzed` is present only
    /// when every analysis that ran had no source file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Read-only follow-up commands aggregated across the combined run's
    /// findings. See `CheckOutput::next_steps` for the contract.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_steps: Vec<NextStep>,
    /// Each analysis that the run skips, with the reason, in the order dead
    /// code, architecture, duplication, health. The report has no section for
    /// an analysis in this list. A section that is present ran, also when its
    /// counts are zero. Omitted when the run skips no analysis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedAnalysis>,
}

/// One analysis that a combined run skips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SkippedAnalysis {
    /// The analysis that the run skips.
    pub analysis: SkippedAnalysisName,
    /// Why the run skips the analysis.
    pub reason: SkipReasonName,
    /// The config key that turns the analysis off, for example
    /// `duplication.enabled`. Present only for `off-by-config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_key: Option<String>,
}

/// The analysis of a [`SkippedAnalysis`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SkippedAnalysisName {
    /// The dead-code analysis: the `dead_code` section.
    DeadCode,
    /// The architecture analysis: the `architecture` section.
    Architecture,
    /// The duplication analysis: the `duplication` section.
    Duplication,
    /// The health analysis: the `health` section.
    Health,
}

/// The reason of a [`SkippedAnalysis`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SkipReasonName {
    /// The options of the call leave the analysis out.
    NotRequested,
    /// A config key turns the analysis off.
    OffByConfig,
}

/// Optional `_meta` block for [`CombinedOutput`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CombinedMeta {
    /// `_meta` block for the dead-code section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Meta>,
    /// `_meta` block for the duplication section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication: Option<Meta>,
    /// `_meta` block for the health section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<Meta>,
    /// Telemetry identifiers for the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<TelemetryMeta>,
}

/// Typed root of every fallow JSON envelope shape that serializes as a JSON
/// object and participates in the documented `FallowOutput` contract. The
/// schema derived from this enum drives the document-root `oneOf` in
/// `docs/output-schema.json`.
///
/// The wire shape carries a top-level `kind` discriminator so agents and
/// schema-validating clients can select the variant in O(1) instead of probing
/// for unique field presence.
///
/// One envelope is intentionally NOT in this enum:
/// - `CodeClimateOutput` serializes as a bare JSON array
///   (`#[serde(transparent)]`) per the Code Climate / GitLab Code Quality
///   spec; `#[serde(tag = ...)]` cannot internally tag a non-object
///   variant and wrapping the array would break the spec. The root schema
///   carries it as a sibling `oneOf` branch alongside `FallowOutput`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow --format json (typed root)")
)]
#[serde(tag = "kind")]
pub enum FallowOutput<
    Fix,
    Audit,
    Explain,
    Inspect,
    Trace,
    TraceError,
    ReviewEnvelope,
    ReviewReconcile,
    CoverageSetup,
    CoverageAnalyze,
    ProjectInfo,
    ListBoundaries,
    Workspaces,
    Health,
    Duplication,
    CheckGrouped,
    ArchitectureGrouped,
    Impact,
    ImpactCrossRepo,
    SecuritySummary,
    Security,
    SecuritySurvivors,
    SecurityBlindSpots,
    Check,
    Architecture,
    Combined,
    FeatureFlags,
    AuditBrief,
    DecisionSurface,
    WalkthroughGuide,
    WalkthroughValidation,
    SuppressionInventory,
    Doctor,
    TypeAwareStatus,
    SimilarCode,
    SimilarCodeInspect,
    SimilarCodeReview,
    SimilarCodeStatus,
    SimilarCodeCacheClear,
    Mutation,
    MutationPlan,
    MutationInspect,
    MutationTasks,
    MutationClaims,
    MutationLaws,
    MutationVerifyTests,
> {
    /// `fallow fix --format json`.
    #[serde(rename = "fix")]
    Fix(Fix),
    /// `fallow audit --format json`.
    #[serde(rename = "audit")]
    Audit(Audit),
    /// `fallow explain <rule> --format json`.
    #[serde(rename = "explain")]
    Explain(Explain),
    /// `fallow inspect --format json`.
    #[serde(rename = "inspect-target")]
    Inspect(Inspect),
    /// `fallow trace <symbol> --format json`.
    #[serde(rename = "trace")]
    Trace(Trace),
    /// `fallow trace error [FILE|-] --format json`.
    #[serde(rename = "trace-error")]
    TraceError(TraceError),
    /// `fallow --format review-github` / `--format review-gitlab`.
    #[serde(rename = "review-envelope")]
    ReviewEnvelope(ReviewEnvelope),
    /// `fallow ci reconcile-review --format json`.
    #[serde(rename = "review-reconcile")]
    ReviewReconcile(ReviewReconcile),
    /// `fallow coverage setup --json`.
    #[serde(rename = "coverage-setup")]
    CoverageSetup(CoverageSetup),
    /// `fallow coverage analyze --format json`.
    #[serde(rename = "coverage-analyze")]
    CoverageAnalyze(CoverageAnalyze),
    /// `fallow project info --format json`.
    #[serde(rename = "project-info")]
    ProjectInfo(ProjectInfo),
    /// `fallow project boundaries --format json`.
    #[serde(rename = "list-boundaries")]
    ListBoundaries(ListBoundaries),
    /// `fallow project workspaces --format json`.
    #[serde(rename = "list-workspaces")]
    Workspaces(Workspaces),
    /// `fallow health --format json`.
    #[serde(rename = "health")]
    Health(Health),
    /// `fallow duplication --format json`.
    #[serde(rename = "duplication")]
    Duplication(Duplication),
    /// `fallow dead-code --format json --group-by <mode>`.
    #[serde(rename = "dead-code-grouped")]
    CheckGrouped(CheckGrouped),
    /// `fallow architecture --format json --group-by <mode>`.
    #[serde(rename = "architecture-grouped")]
    ArchitectureGrouped(ArchitectureGrouped),
    /// `fallow project impact --format json`.
    #[serde(rename = "impact")]
    Impact(Impact),
    /// `fallow project impact --all --format json`.
    #[serde(rename = "impact-cross-repo")]
    ImpactCrossRepo(ImpactCrossRepo),
    /// `fallow security --summary --format json`.
    #[serde(rename = "security")]
    SecuritySummary(SecuritySummary),
    /// `fallow security --format json`.
    #[serde(rename = "security")]
    Security(Security),
    /// `fallow security survivors --format json`.
    #[serde(rename = "security-survivors")]
    SecuritySurvivors(SecuritySurvivors),
    /// `fallow security blind-spots --format json`.
    #[serde(rename = "security-blind-spots")]
    SecurityBlindSpots(SecurityBlindSpots),
    /// `fallow dead-code --format json`.
    #[serde(rename = "dead-code")]
    Check(Check),
    /// `fallow architecture --format json`.
    #[serde(rename = "architecture")]
    Architecture(Architecture),
    /// Bare `fallow --format json`.
    #[serde(rename = "combined")]
    Combined(Combined),
    /// `fallow flags --format json`.
    #[serde(rename = "feature-flags")]
    FeatureFlags(FeatureFlags),
    /// `fallow audit --brief --format json`.
    #[serde(rename = "audit-brief")]
    AuditBrief(AuditBrief),
    /// `fallow audit --decisions --format json`.
    #[serde(rename = "decision-surface")]
    DecisionSurface(DecisionSurface),
    /// `fallow audit --walkthrough-guide --format json`.
    #[serde(rename = "review-walkthrough-guide")]
    WalkthroughGuide(WalkthroughGuide),
    /// `fallow audit --walkthrough-file --format json`.
    #[serde(rename = "review-walkthrough-validation")]
    WalkthroughValidation(WalkthroughValidation),
    /// `fallow project suppressions --format json`.
    #[serde(rename = "suppression-inventory")]
    SuppressionInventory(SuppressionInventory),
    /// `fallow doctor --format json`.
    #[serde(rename = "doctor")]
    Doctor(Doctor),
    /// `fallow setup type-aware status --format json`.
    #[serde(rename = "type-aware-status")]
    TypeAwareStatus(TypeAwareStatus),
    /// `fallow similar-code --format json`.
    #[serde(rename = "similar-code")]
    SimilarCode(SimilarCode),
    /// `fallow similar-code inspect --format json`.
    #[serde(rename = "similar-code-inspect")]
    SimilarCodeInspect(SimilarCodeInspect),
    /// `fallow similar-code review --format json`.
    #[serde(rename = "similar-code-review")]
    SimilarCodeReview(SimilarCodeReview),
    /// `fallow similar-code status --format json` and successful setup output.
    #[serde(rename = "similar-code-status")]
    SimilarCodeStatus(SimilarCodeStatus),
    /// `fallow similar-code cache clear --format json`.
    #[serde(rename = "similar-code-cache-clear")]
    SimilarCodeCacheClear(SimilarCodeCacheClear),
    /// `fallow mutation --format json`.
    #[serde(rename = "mutation")]
    Mutation(Mutation),
    /// `fallow mutation --plan --format json`.
    #[serde(rename = "mutation-plan")]
    MutationPlan(MutationPlan),
    /// `fallow mutation inspect --format json`.
    #[serde(rename = "mutation-inspect")]
    MutationInspect(MutationInspect),
    /// `fallow mutation tasks --format json`.
    #[serde(rename = "mutation-tasks")]
    MutationTasks(MutationTasks),
    /// `fallow mutation claims --format json`.
    #[serde(rename = "mutation-claims")]
    MutationClaims(MutationClaims),
    /// `fallow mutation laws --format json`.
    #[serde(rename = "mutation-laws")]
    MutationLaws(MutationLaws),
    /// `fallow mutation verify-tests --format json`.
    #[serde(rename = "mutation-verify-tests")]
    MutationVerifyTests(MutationVerifyTests),
    /// `fallow setup agent install --format json`.
    #[serde(rename = "agent-install")]
    AgentInstall(crate::AgentSetupOutput),
    /// `fallow setup agent uninstall --format json`.
    #[serde(rename = "agent-uninstall")]
    AgentUninstall(crate::AgentSetupOutput),
    /// `fallow setup agent status --format json`.
    #[serde(rename = "agent-status")]
    AgentStatus(crate::AgentStatusOutput),
    /// `fallow setup hooks status --format json`.
    #[serde(rename = "hooks-status")]
    HooksStatus(crate::HooksStatusOutput),
    /// `fallow setup hooks install --format json`.
    #[serde(rename = "hooks-install")]
    HooksInstall(crate::HooksActionOutput),
    /// `fallow setup hooks uninstall --format json`.
    #[serde(rename = "hooks-uninstall")]
    HooksUninstall(crate::HooksActionOutput),
    /// `fallow setup recommend --format json`.
    #[serde(rename = "recommendation")]
    Recommendation(crate::RecommendationOutput),
    /// `fallow config cache status --format json`.
    #[serde(rename = "cache-status")]
    CacheStatus(crate::CacheStatusOutput),
    /// `fallow config cache clear --format json`.
    #[serde(rename = "audit-cache-remove")]
    AuditCacheRemove(crate::AuditCacheRemoveOutput),
    /// `fallow config cache prune --format json`.
    #[serde(rename = "audit-cache-prune")]
    AuditCachePrune(crate::AuditCachePruneOutput),
    /// `fallow config baselines prune --format json`.
    #[serde(rename = "baselines-prune")]
    BaselinesPrune(crate::BaselinesPruneOutput),
    /// `fallow config plugins --format json`.
    #[serde(rename = "plugin-check")]
    PluginCheck(crate::PluginCheckOutput),
    /// `fallow config rule-pack init --format json`.
    #[serde(rename = "rule-pack-init")]
    RulePackInit(crate::RulePackInitOutput),
    /// `fallow config rule-pack list --format json`.
    #[serde(rename = "rule-pack-list")]
    RulePackList(crate::RulePackListOutput),
    /// `fallow config rule-pack test --format json`.
    #[serde(rename = "rule-pack-test")]
    RulePackTest(crate::RulePackTestOutput<'static>),
    /// `fallow config show --resolved --format json`.
    #[serde(rename = "resolved-run")]
    ResolvedRun(Box<crate::ResolvedRunView>),
    /// `fallow guard <files> --format json`.
    #[serde(rename = "guard")]
    Guard(fallow_types::guard::GuardReport),
    /// `fallow migrate v4 --format json`.
    #[serde(rename = "migrate-v4")]
    MigrateV4(crate::MigrateV4Output),
    /// `fallow license status --format json`.
    #[serde(rename = "license-status")]
    LicenseStatus(crate::LicenseStatusOutput),
    /// `fallow license activate --format json`.
    #[serde(rename = "license-activate")]
    LicenseActivate(crate::LicenseStatusOutput),
    /// `fallow license refresh --format json`.
    #[serde(rename = "license-refresh")]
    LicenseRefresh(crate::LicenseStatusOutput),
    /// `fallow license deactivate --format json`.
    #[serde(rename = "license-deactivate")]
    LicenseDeactivate(crate::LicenseStatusOutput),
    /// `fallow cloud login --format json`.
    #[serde(rename = "cloud-login")]
    CloudLogin(crate::CloudLoginOutput),
    /// `fallow cloud logout --format json`.
    #[serde(rename = "cloud-logout")]
    CloudLogout(crate::CloudLogoutOutput),
    /// `fallow telemetry status --format json`.
    #[serde(rename = "telemetry-status")]
    TelemetryStatus(crate::TelemetryStatusOutput),
    /// `fallow telemetry enable --format json`.
    #[serde(rename = "telemetry-enable")]
    TelemetryEnable(crate::TelemetrySettingOutput),
    /// `fallow telemetry disable --format json`.
    #[serde(rename = "telemetry-disable")]
    TelemetryDisable(crate::TelemetrySettingOutput),
    /// `fallow telemetry inspect --format json`.
    #[serde(rename = "telemetry-inspect")]
    TelemetryInspect(crate::TelemetryInspectOutput),
    /// `fallow telemetry inspect --example --format json`.
    #[serde(rename = "telemetry-inspect-example")]
    TelemetryInspectExample(
        crate::TelemetryInspectExampleOutput<serde_json::Map<String, serde_json::Value>>,
    ),
    /// `fallow feedback --format json`.
    #[serde(rename = "feedback")]
    Feedback(crate::FeedbackOutput),
}

#[cfg(test)]
mod tests {
    use fallow_types::envelope::{ElapsedMs, SchemaVersion, ToolVersion};
    use serde_json::json;

    use super::*;

    #[test]
    fn apply_root_kind_prepends_without_reordering_existing_fields() {
        let mut value = json!({ "schema_version": 1, "summary": { "total": 0 } });

        apply_root_kind(&mut value, "example");

        assert_eq!(
            serde_json::to_string(&value).expect("root output should serialize"),
            r#"{"kind":"example","schema_version":1,"summary":{"total":0}}"#
        );
    }

    #[test]
    fn apply_root_kind_preserves_existing_value_and_moves_it_first() {
        let mut value = json!({ "before": 1, "kind": "custom", "after": 2 });

        apply_root_kind(&mut value, "replacement");

        assert_eq!(
            serde_json::to_string(&value).expect("root output should serialize"),
            r#"{"kind":"custom","before":1,"after":2}"#
        );
    }

    #[test]
    fn apply_root_kind_preserves_non_object_roots() {
        let mut value = json!(["not", "an", "object"]);

        apply_root_kind(&mut value, "example");

        assert_eq!(value, json!(["not", "an", "object"]));
    }

    #[test]
    fn attach_telemetry_meta_sets_analysis_run_id() {
        let mut value = json!({});

        attach_telemetry_meta(&mut value, Some("run-123"));

        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"],
            json!("run-123")
        );
    }

    #[test]
    fn attach_telemetry_meta_preserves_non_object_roots() {
        let mut value = json!(["not", "an", "object"]);

        attach_telemetry_meta(&mut value, Some("run-123"));

        assert_eq!(value, json!(["not", "an", "object"]));
    }

    #[test]
    fn serialize_named_json_output_applies_explicit_kind() {
        let value = serialize_named_json_output(
            json!({
                "schema_version": 1,
                "summary": { "total": 0 }
            }),
            "example",
        )
        .expect("named output should serialize");

        assert_eq!(value["kind"], "example");
        assert_eq!(value["summary"]["total"], 0);
    }

    #[test]
    fn serialize_audit_json_output_applies_audit_kind() {
        let value = serialize_audit_json_output(
            AuditOutput {
                gate_outcomes: None,
                schema_version: SchemaVersion(7),
                version: ToolVersion("1.2.3".to_string()),
                command: AuditCommand::Audit,
                verdict: "pass",
                changed_files_count: 2,
                base_ref: "origin/main".to_string(),
                base_description: Some("merge-base with origin/main".to_string()),
                head_sha: Some("abc123".to_string()),
                elapsed_ms: ElapsedMs(42),
                base_snapshot_skipped: Some(false),
                summary: json!({ "dead_code_findings": 0 }),
                attribution: json!({ "gate": "new_only" }),
                meta: None,
                dead_code: Some(json!({ "summary": { "total_findings": 0 } })),
                duplication: None::<serde_json::Value>,
                complexity: None::<serde_json::Value>,
                diff_risk: None,
                policy_changes: None,
                guardrails: None,
                cleared_complexity: None,
                workspace_changes: None,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                skipped: Vec::new(),
            },
            Some("run-audit"),
        )
        .expect("audit output should serialize");

        assert_eq!(value["kind"], "audit");
        assert_eq!(value["command"], "audit");
        assert_eq!(value["dead_code"]["summary"]["total_findings"], 0);
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-audit");
        assert!(
            value.get("workspace_diagnostics").is_none(),
            "an audit without a diagnostic has no root member: {value}"
        );
    }

    #[test]
    fn serialize_combined_json_output_applies_combined_kind() {
        let value = serialize_combined_json_output(
            CombinedOutput {
                package_baselines: Vec::new(),
                grouped_by: None,
                gate_outcomes: None,
                request_outcomes: None,
                schema_version: SchemaVersion(7),
                version: ToolVersion("1.2.3".to_string()),
                elapsed_ms: ElapsedMs(42),
                meta: None,
                check: Some(json!({ "summary": { "total_findings": 0 } })),
                duplication: None::<serde_json::Value>,
                health: None::<serde_json::Value>,
                workspace_diagnostics: Vec::new(),
                next_steps: Vec::new(),
                skipped: Vec::new(),
            },
            Some("run-combined"),
        )
        .expect("combined output should serialize");

        assert_eq!(value["kind"], "combined");
        assert_eq!(value["check"]["summary"]["total_findings"], 0);
        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"],
            "run-combined"
        );
    }
}
