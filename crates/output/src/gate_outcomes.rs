//! The machine-readable verdict of every gate a run evaluated.
//!
//! One shape for every command that can fail a build, so a consumer reads the
//! same members whether the envelope came from `dead-code`, `duplication`, `health`,
//! `audit` or `security`. Carried as `gate_outcomes` at the envelope root. The
//! CLI always emits it with the default exit rule of each active section.
//!
//! Every entry is a projection of the rule that decides the exit code, computed
//! once and then read by the exit path, so nothing here restates a rule that
//! lives elsewhere. `stale-baseline` projects the run's `BaselineStaleness`,
//! `regression` its `RegressionResult`, and `security` its `SecurityGate`
//! verdict. That is the point of the object: a CI integration reads one member
//! instead of reimplementing a condition in jq, and a gate added in a later
//! release reaches an unchanged consumer.
//!
//! # Why this is not the `gates` array on the pull-request decision surface
//!
//! [`crate::pr_decision::PrDecisionSurface`] already publishes a `gates` array
//! whose members carry `label`, `observed` and `threshold` as display text for
//! the GitHub check run. The two answer different questions and will not
//! converge: that one is a rendering contract for a human-facing summary, this
//! one is a machine verdict a build gates on. Hence the different key
//! (`gate_outcomes`, not `gates`) and the absence of any prose member here.
//!
//! The display array is DERIVED from this object for every entry in it, so
//! a tripped gate reaches the check run as a named gate rather than as a failed
//! step. That is a one-way projection into display text: a consumer that needs
//! the verdict reads this object, never the rendered row.
//!
//! # Wire compatibility
//!
//! The key set is OPEN. A name this build does not recognise means "some gate",
//! not an error, the same tolerate-unknown-values contract
//! `workspace_diagnostics[].kind` documents. The Rust key type is a closed enum
//! so the emitter cannot drift, and a gate added later is an additive optional
//! key that bumps no `schema_version`.

use crate::exit_code::status_of;
use serde::Serialize;

pub use fallow_report_protocol::{
    GateAdjustment, GateAdjustmentReason, GateFile, GateFileReason, GateOutcome, GateStatus,
};

/// Which gate an outcome describes.
///
/// Taken from the exit-code sites rather than from any integration's input
/// list, because a gate a consumer cannot name is exactly the one whose verdict
/// goes missing. Serialized as kebab-case and published as an open set: a name
/// that a consumer does not recognize means "some gate", not an error.
///
/// Each analysis includes its default verdict. The duplication section
/// reports `duplication-findings`, even when the rule is off or excluded.
/// The bare run includes the verdict of each section it ran.
///
/// A change-scoped baseline check or a security advisory that a configured
/// `--gate` shadows can report `skipped`. A shallow clone with no base
/// reports a skipped audit verdict and exits 2. `type-aware-fallback`
/// is always `skipped`, and `type-aware-unresolved-types` is always `warn`.
/// `--report-only` keeps each computed verdict
/// and sets `enforced` to false.
/// Only `audit-verdict` and `type-aware-unresolved-types` report `warn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum GateName {
    /// The CLI's own severity rule: any finding whose effective severity is
    /// `error` fails the run. This is NOT a count threshold, and
    /// `--fail-on-findings` only promotes warn-tier rules into it, so a project
    /// with a rule set to `warn` can report findings and still exit 0.
    /// `observed` is the number of findings at `error` severity and
    /// `threshold_label` is `error`.
    ErrorSeverityFindings,
    /// `--fail-on-regression`: finding counts grew past `--tolerance` compared
    /// with the regression baseline. `threshold` is the allowance in findings.
    /// `threshold_label` is the tolerance as the user wrote it (`"50%"` or
    /// `"5"`), because the grouped envelope carries no `regression` object.
    Regression,
    /// `--fail-on-stale-baseline`: the loaded baseline has entries that matched
    /// nothing this run.
    StaleBaseline,
    /// `--fail-on-baseline-growth`: a loaded baseline has a key that the same
    /// file at the base ref does not have. `observed` is the number of new
    /// keys and `threshold` is zero.
    BaselineGrowth,
    /// `--threshold`: duplication exceeded the configured percentage.
    /// `observed` is the duplication percentage.
    DuplicationThreshold,
    /// The number of clone groups at error severity after baseline and
    /// suppression filters. The threshold is zero. When the rule is off
    /// or excluded, this gate and the percentage gate are skipped.
    DuplicationFindings,
    /// `--min-score`: the health score fell below the configured minimum.
    /// `observed` is the health score.
    HealthMinScore,
    /// `--min-severity`: at least one complexity finding reached the configured
    /// severity. One branch of the findings gate; see [`Self::HealthFindings`].
    /// `observed` is the number of findings at or above the floor, and
    /// `threshold_label` is the floor (`moderate`, `high` or `critical`).
    HealthMinSeverity,
    /// The health findings gate with no severity floor: a complexity or
    /// styling finding whose rule resolves to `error` fails the run.
    /// `observed` is the number of blocking findings and `threshold_label` is
    /// `error`.
    HealthFindings,
    /// The coverage-gap gate, configured through `rules.coverage-gaps`.
    HealthCoverageGaps,
    /// A runtime-coverage finding whose verdict is `safe_to_delete`,
    /// `review_required` or `low_traffic`.
    HealthRuntimeCoverage,
    /// `health --fail-on-unmatched-coverage` or
    /// `health.failOnUnmatchedCoverage`: the coverage map does not match a
    /// function whose estimated CRAP score reaches the threshold, or no
    /// coverage map is loaded. `observed` is the number of such functions
    /// and `threshold` is zero. Both are absent when no map is loaded.
    /// `crap_unmatched` on the health report lists each function. Angular
    /// template units do not count.
    HealthUnmatchedCoverage,
    /// `security --gate`: the change introduced a new security-sink candidate.
    /// The only gate that exits 8 rather than 1.
    Security,
    /// The security advisory exit, which fails on the candidate backlog rather
    /// than on what the change introduced. A configured `--gate` returns before
    /// it, so this reports `skipped` on any run that set one.
    SecurityAdvisory,
    /// `fallow audit`'s rule-severity verdict, the only three-valued gate.
    /// `skipped` when the audit runs in a shallow clone and its
    /// auto-detected base is HEAD, so it compared no file.
    AuditVerdict,
    /// `--type-aware-require complete`: semantic analysis was partial or
    /// unavailable.
    TypeAwareRequire,
    /// A note, not a gate that can fail: the type-aware pass was requested
    /// under `typeAware.require: best-effort`, and no sidecar was found. The
    /// run reports the findings that the pass can disprove (`unused-export`,
    /// `unused-type`, `unused-class-member`, `private-type-leak`) at `warn`,
    /// also under `--fail-on-findings`, so they do not fail
    /// `error-severity-findings`. Always `status: skipped`
    /// and `enforced: false`. Absent when the sidecar ran, also when it
    /// failed or timed out: those runs keep the configured severities.
    TypeAwareFallback,
    /// A note, not a gate that can fail: the run asked for
    /// `--type-aware-require complete`, and an unresolved import can hide a use
    /// or a type from at least one `complete` query. `observed` is the number
    /// of these queries and `threshold` is zero. `input_gaps` of each query in
    /// `_meta.type_aware.queries[]` holds the details. Always `status: warn`
    /// and `enforced: false`. Absent when no `complete` query has a gap. With
    /// `typeAware.unresolvedTypes: incomplete`, such a query is `partial` and
    /// `type-aware-require` fails.
    TypeAwareUnresolvedTypes,
    /// `--fail-on-parse-error` or the `failOnParseError` config key: at least
    /// one source file did not parse cleanly (a `source-parse-degraded` or
    /// `source-nesting-too-deep` entry in `workspace_diagnostics[]`). The
    /// entry lists each such file in `files`, with the same facts as the
    /// diagnostic of that file, so a consumer can act without a join. A file
    /// with a `source-nesting-too-deep` entry has `reason: nesting-too-deep`.
    /// The gate is never armed by default, because
    /// the parser also rejects valid syntax that is newer than the parser.
    ParseError,
    /// A CI analysis found no source files in its input.
    EmptyAnalysis,
    /// `fallow mutation --min-score` or `mutation.minScore`. `observed` is the
    /// score in percent, and `threshold` is the minimum. `skipped` when no
    /// mutant was counted. Absent on a recheck, because the score of a
    /// recheck covers only the rechecked mutants.
    MutationMinScore,
    /// `fallow mutation --min-coverage` or `mutation.minCoverage`. `observed`
    /// is the mutant coverage (`summary.coverage * 100`) in percent, and
    /// `threshold` is the minimum. `skipped` when no mutant is covered or
    /// unreached. Absent on a recheck.
    MutationMinCoverage,
    /// `fallow mutation --compare <report> --fail-on-regression`: this run no
    /// longer detects a mutant that the saved report detects. `observed` is
    /// the number of these mutants, and `threshold` is zero. `skipped` when
    /// the two runs do not support a verdict; the run then exits 2, and
    /// `compare.gate.reasons` says why.
    MutationRegression,
    /// `fallow audit --fail-on-weakening` or `audit.failOnWeakening`: the
    /// change weakened a guardrail of an armed kind (a test, a threshold, a
    /// suppression or a CI security check). `observed` is the number of
    /// weakening signals of the armed kinds, `threshold` is zero, and
    /// `threshold_label` is `all` or the armed kinds, comma-separated.
    /// Absent unless the flag or the config key armed it, and absent on the
    /// review brief, which never fails a run. `skipped` in a shallow clone
    /// whose auto-detected base is HEAD.
    GuardrailWeakening,
    /// `health --fail-on-stale-threshold-override` or the
    /// `health.failOnStaleThresholdOverride` config key: a
    /// `thresholdOverrides` entry is out of date. At level `no-match`, an
    /// entry fails when it matches no analyzed file or function. At level
    /// `stale`, an entry also fails when its ceilings for one threshold
    /// dimension change no result on every unit that it matches. `observed`
    /// is the number of failing entries, `threshold` is zero, and
    /// `threshold_label` is the level. `threshold_overrides[]` holds the rows
    /// of each entry. `skipped` when the run analyzed part of the project
    /// (`--changed-since`, `--workspace`, a diff, or production mode).
    StaleThresholdOverride,
}

impl GateName {
    /// Exit status of an enforced failure.
    #[must_use]
    pub const fn failure_code(self) -> u8 {
        match self {
            Self::Security => crate::exit_code::SECURITY_GATE_EXIT_CODE,
            _ => crate::exit_code::EXIT_GATE_FAILED,
        }
    }

    /// Every gate name this build can emit, in declaration order.
    ///
    /// Exists so a surface that has to cover the set exhaustively, such as the
    /// pull-request decision surface's display labels, can be tested against
    /// the emitter rather than against a hand-kept list. A new variant belongs
    /// here as well as in [`Self::as_str`], whose match will not compile until
    /// it is named.
    pub const ALL: [Self; 25] = [
        Self::ErrorSeverityFindings,
        Self::Regression,
        Self::StaleBaseline,
        Self::BaselineGrowth,
        Self::DuplicationThreshold,
        Self::DuplicationFindings,
        Self::HealthMinScore,
        Self::HealthMinSeverity,
        Self::HealthFindings,
        Self::HealthCoverageGaps,
        Self::HealthRuntimeCoverage,
        Self::HealthUnmatchedCoverage,
        Self::Security,
        Self::SecurityAdvisory,
        Self::AuditVerdict,
        Self::TypeAwareRequire,
        Self::TypeAwareFallback,
        Self::TypeAwareUnresolvedTypes,
        Self::ParseError,
        Self::EmptyAnalysis,
        Self::MutationMinScore,
        Self::MutationMinCoverage,
        Self::MutationRegression,
        Self::GuardrailWeakening,
        Self::StaleThresholdOverride,
    ];

    /// The kebab-case key this gate serializes as, for prose and lookups
    /// outside the JSON envelope.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ErrorSeverityFindings => "error-severity-findings",
            Self::Regression => "regression",
            Self::StaleBaseline => "stale-baseline",
            Self::BaselineGrowth => "baseline-growth",
            Self::DuplicationThreshold => "duplication-threshold",
            Self::DuplicationFindings => "duplication-findings",
            Self::HealthMinScore => "health-min-score",
            Self::HealthMinSeverity => "health-min-severity",
            Self::HealthFindings => "health-findings",
            Self::HealthCoverageGaps => "health-coverage-gaps",
            Self::HealthRuntimeCoverage => "health-runtime-coverage",
            Self::HealthUnmatchedCoverage => "health-unmatched-coverage",
            Self::Security => "security",
            Self::SecurityAdvisory => "security-advisory",
            Self::AuditVerdict => "audit-verdict",
            Self::TypeAwareRequire => "type-aware-require",
            Self::TypeAwareFallback => "type-aware-fallback",
            Self::TypeAwareUnresolvedTypes => "type-aware-unresolved-types",
            Self::ParseError => "parse-error",
            Self::EmptyAnalysis => "empty-analysis",
            Self::MutationMinScore => "mutation-min-score",
            Self::MutationMinCoverage => "mutation-min-coverage",
            Self::MutationRegression => "mutation-regression",
            Self::GuardrailWeakening => "guardrail-weakening",
            Self::StaleThresholdOverride => "stale-threshold-override",
        }
    }
}

/// The number of stale `code-duplication` markers at `error` severity.
#[must_use]
pub fn error_severity_count(stale_markers: &[fallow_types::results::StaleSuppression]) -> usize {
    stale_markers
        .iter()
        .filter(|finding| {
            finding.effective_severity
                == Some(fallow_types::output_dead_code::EffectiveSeverity::Error)
        })
        .count()
}

/// All formats use the count of errors after any warning promotion.
#[must_use]
pub fn error_severity_outcome(error_findings: usize, enforced: bool) -> GateOutcome {
    error_count_outcome(error_findings, enforced)
}

/// A gate that fails on any finding at `error` severity, with the number of
/// these findings as `observed`.
fn error_count_outcome(error_findings: usize, enforced: bool) -> GateOutcome {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a finding count never approaches the f64 integer limit"
    )]
    let observed = error_findings as f64;
    GateOutcome::counted(status_of(error_findings > 0), enforced, observed, "error")
}

/// The default exit rule of `health`: a complexity finding whose
/// `complexity-*` rule is `error` fails the run.
/// Also the verdict of the health section of the combined run.
///
/// `observed` is the number of findings at `error` severity, so a reader of
/// the envelope sees how many findings fail the run.
#[must_use]
pub fn health_findings_outcome(blocking: usize, enforced: bool) -> GateOutcome {
    error_count_outcome(blocking, enforced)
}

/// The duplication threshold gate, `None` when no threshold was configured.
#[must_use]
pub fn duplication_threshold_outcome(
    threshold: Option<f64>,
    duplication_percentage: f64,
    enforced: bool,
) -> Option<GateOutcome> {
    let threshold = threshold?;
    Some(GateOutcome::measured(
        status_of(duplication_percentage > threshold),
        // Arming, not the verdict: `enforced` answers "would a failure here
        // fail the run", so a passing threshold gate on a command that exits
        // on it still reports true, exactly as the stale-baseline gate does.
        enforced,
        duplication_percentage,
        threshold,
    ))
}

/// The verdict of every gate a run evaluated, keyed by [`GateName`].
///
/// The map shape is in `fallow-report-protocol`, so a tool with other gate
/// names writes the same JSON. [`GateName`] documents the default entries of
/// each command. An empty object is never emitted.
pub type GateOutcomes = fallow_report_protocol::GateOutcomes<GateName>;

/// Add the gate names of this build to the `GateOutcomes` description of a
/// set of schema definitions, and return the definitions.
///
/// The map type is generic in `fallow-report-protocol`, so its doc comment
/// cannot name the gates of fallow. The generated TypeScript emits no
/// `GateName` type, so this description is where a TypeScript consumer finds
/// the names. The list comes from [`GateName::ALL`] and cannot drift.
#[must_use]
pub fn with_gate_outcome_names(
    mut definitions: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let names: Vec<String> = GateName::ALL
        .iter()
        .map(|name| format!("`{}`", name.as_str()))
        .collect();
    let object = definitions
        .get_mut("GateOutcomes")
        .and_then(serde_json::Value::as_object_mut);
    if let (Some(object), Some((last, rest))) = (object, names.split_last()) {
        let generic = object
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let description = format!(
            "{generic}\n\nThe names that this build can emit are {} and {last}. \
             `GateName` describes each name and the default entries of each command.",
            rest.join(", ")
        );
        object.insert("description".to_owned(), description.into());
    }
    definitions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_map_description_lists_every_gate_name() {
        let mut definitions = serde_json::Map::new();
        definitions.insert(
            "GateOutcomes".to_owned(),
            serde_json::json!({ "description": "Generic." }),
        );
        let definitions = with_gate_outcome_names(definitions);
        let description = definitions["GateOutcomes"]["description"]
            .as_str()
            .expect("description is a string");
        assert!(description.starts_with("Generic.\n\n"), "{description}");
        for name in GateName::ALL {
            assert!(
                description.contains(&format!("`{}`", name.as_str())),
                "{description}"
            );
        }
        assert!(description.contains("`guardrail-weakening` and `stale-threshold-override`."));
    }

    #[test]
    fn empty_set_collapses_to_absent() {
        assert!(GateOutcomes::new().into_option().is_none());
    }

    #[test]
    fn populated_set_survives_collapse() {
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::Regression,
            GateOutcome::new(GateStatus::Fail, true),
        );
        assert!(gates.into_option().is_some());
    }

    /// `ALL` is the list a consumer covering the set exhaustively is tested
    /// against, so a variant missing from it would let a new gate reach the
    /// wire with no surface knowing about it.
    #[test]
    fn every_name_in_all_is_distinct_and_spelled_as_serde_spells_it() {
        let mut names = GateName::ALL.map(GateName::as_str).to_vec();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "a duplicated entry hides one variant");

        for name in GateName::ALL {
            assert_eq!(
                serde_json::to_value(name).expect("name serializes"),
                serde_json::json!(name.as_str())
            );
        }
    }

    #[test]
    fn names_serialize_as_kebab_case() {
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::ErrorSeverityFindings,
            GateOutcome::new(GateStatus::Pass, true),
        );
        gates.insert(
            GateName::HealthMinScore,
            GateOutcome::measured(GateStatus::Fail, true, 85.0, 90.0),
        );
        let value = serde_json::to_value(&gates).expect("gate outcomes serialize");
        assert_eq!(
            value,
            serde_json::json!({
                "error-severity-findings": { "status": "pass", "enforced": true },
                "health-min-score": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 85.0,
                    "threshold": 90.0
                }
            })
        );
    }

    #[test]
    fn a_file_judging_gate_lists_its_files_and_counts_them() {
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::ParseError,
            GateOutcome::with_files(
                GateStatus::Fail,
                true,
                vec![GateFile {
                    path: "src/Broken.tsx".to_owned(),
                    error_count: 1,
                    panicked: true,
                    reason: None,
                }],
            ),
        );
        gates.insert(
            GateName::Regression,
            GateOutcome::new(GateStatus::Pass, true),
        );
        let value = serde_json::to_value(&gates).expect("gate outcomes serialize");
        assert_eq!(
            value,
            serde_json::json!({
                "regression": { "status": "pass", "enforced": true },
                "parse-error": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 1.0,
                    "files": [
                        { "path": "src/Broken.tsx", "error_count": 1, "panicked": true }
                    ]
                }
            })
        );
    }
}
