//! The types of `fallow mutation laws`: a document of laws that a project
//! adopts, and the verdict of each law case after a calibration check.

use fallow_types::envelope::ToolVersion;
use serde::{Deserialize, Serialize};

use crate::root_envelopes::serialize_named_json_output;

/// The schema of a field that holds any JSON value: a primitive, an array
/// or an object.
#[cfg(feature = "schema")]
fn any_json_value(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["null", "boolean", "number", "string", "array", "object"]
    })
}

#[cfg(feature = "schema")]
fn any_json_values(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": "array" })
}

/// Version singleton for a law document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationLawsInputSchemaVersion {
    /// The first version.
    #[serde(rename = "1")]
    V1,
}

/// The exported function that a law checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawTarget {
    /// The project-root-relative path of the module. It can be a source
    /// file or a small project file that calls the code under the law.
    pub file: String,
    /// The name of the export to call.
    pub export: String,
}

/// The predicate of a law. Each predicate compares two values: a left value
/// and a right value. The right value is the last observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MutationLawPredicate {
    /// `f(...args)` equals `expected`. Left: `expected`. Right: the result.
    Equals {
        /// The expected value, in the replay encoding.
        #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
        expected: serde_json::Value,
    },
    /// `f(...args)` equals `f` with the arguments at the two `swap`
    /// positions exchanged. Left: the first result. Right: the second.
    Symmetry {
        /// The two 0-based argument positions to exchange.
        swap: [u32; 2],
    },
    /// `inverse(f(...args))` equals the first argument. Left: the first
    /// argument. Right: the result of `inverse`.
    RoundTrip {
        /// The name of the inverse export, in the module of the target.
        inverse: String,
    },
    /// `f(f(...args))` equals `f(...args)`, with the first argument replaced
    /// by the first result. Left: the first result. Right: the second.
    Idempotent,
}

/// How a law compares its two values.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MutationLawEquality {
    /// Equal JSON values in the replay encoding. Numbers compare as
    /// JavaScript numbers, so `1` equals `1.0`. Object keys, set items and
    /// map entries compare in sorted order.
    #[default]
    Exact,
    /// Two finite numbers are equal when they differ by at most
    /// `tolerance`. Each other pair of values compares as `exact`.
    Absolute {
        /// The largest difference, a finite number of at least 0.
        tolerance: f64,
    },
}

/// One input of a law: the arguments of the first call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawCase {
    /// A unique id of the case in its law.
    pub id: String,
    /// The arguments, in the replay encoding.
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_values"))]
    pub args: Vec<serde_json::Value>,
}

/// The calibration of a law: a case on which the law must hold, and a wrong
/// value that the law must reject in place of the right value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawCalibration {
    /// The calibration case. Its result must be known to satisfy the law,
    /// for example a black and white pair for a contrast law.
    pub case: MutationLawCase,
    /// The fixed wrong value, in the replay encoding.
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
    pub wrong: serde_json::Value,
}

/// An authored mutant of a law: a change that the law must catch. The
/// fields are those of an entry of a `fallow mutation --mutants` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawChallenge {
    /// A unique id of the mutant in the document.
    pub id: String,
    /// The project-root-relative path of the file to change.
    pub source: String,
    /// The text to replace. It must occur exactly once in the file.
    pub find: String,
    /// The replacement text.
    pub replace: String,
    /// What the change breaks, in the words of the author.
    pub intent: String,
    /// The person or the tool that wrote the change.
    pub author: String,
}

/// One law that a project adopts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawInput {
    /// A unique id of the law.
    pub id: String,
    /// The function to call.
    pub target: MutationLawTarget,
    /// The predicate.
    pub predicate: MutationLawPredicate,
    /// How the predicate compares values. The default is `exact`.
    #[serde(default)]
    pub equality: MutationLawEquality,
    /// The cases. Each `id` occurs one time.
    pub cases: Vec<MutationLawCase>,
    /// The calibration.
    pub calibration: MutationLawCalibration,
    /// The authored mutants that the law must catch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub challenge: Vec<MutationLawChallenge>,
}

/// A versioned law document for `fallow mutation laws --laws <file>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationLawsInput {
    /// Independent law document schema version.
    pub schema_version: MutationLawsInputSchemaVersion,
    /// The laws. Each `id` occurs one time.
    pub laws: Vec<MutationLawInput>,
}

/// Version singleton for the verdicts of a law document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationLawsSchemaVersion {
    /// The first version.
    #[serde(rename = "1")]
    V1,
}

/// The kind of predicate of a law.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationLawPredicateKind {
    /// See [`MutationLawPredicate::Equals`].
    Equals,
    /// See [`MutationLawPredicate::Symmetry`].
    Symmetry,
    /// See [`MutationLawPredicate::RoundTrip`].
    RoundTrip,
    /// See [`MutationLawPredicate::Idempotent`].
    Idempotent,
}

/// The result of the calibration of a law.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationLawCalibrationStatus {
    /// The law held on the calibration case and rejected the wrong value.
    Passed,
    /// The calibration did not pass. No case of the law gets a verdict.
    Failed,
}

/// The calibration of a law with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawCalibrationResult {
    /// The result.
    pub status: MutationLawCalibrationStatus,
    /// True when the law held on the calibration case.
    pub accepts_unchanged: bool,
    /// True when the law rejected the wrong value in place of the right
    /// value of the calibration case.
    pub rejects_wrong: bool,
    /// Why the calibration failed. Absent when it passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The verdict of one case. The first rule that matches decides, in this
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationLawCaseVerdict {
    /// The calibration of the law failed, so the case was not run.
    NotChecked,
    /// A call threw, timed out, did not load its module, or the export is
    /// not a function.
    Error,
    /// The calls of one observation gave different results, or a violation
    /// did not repeat with another fixed clock and seed.
    Unstable,
    /// The predicate rejected the two values.
    Violated,
    /// The predicate accepted the two values.
    Holds,
}

/// The verdict of one case with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawCaseResult {
    /// The id of the case in the document.
    pub id: String,
    /// The verdict.
    pub verdict: MutationLawCaseVerdict,
    /// The left value, in the replay encoding. Present for `violated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
    pub left: Option<serde_json::Value>,
    /// The right value, in the replay encoding. Present for `violated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "any_json_value"))]
    pub right: Option<serde_json::Value>,
    /// Why the case has the verdict `error` or `unstable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The result of one authored mutant of a law.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationLawChallengeStatus {
    /// On at least one case, the law holds on the unchanged code, and the
    /// mutant gives stable values that the predicate rejects.
    Caught,
    /// No case caught the mutant, and on at least one case the mutant
    /// threw, timed out or gave unstable values. Such a failure is not a
    /// catch.
    ErrorNotPredicate,
    /// No case caught the mutant.
    Missed,
}

/// One authored mutant of a law with its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawChallengeResult {
    /// The id of the mutant in the document.
    pub id: String,
    /// The result.
    pub status: MutationLawChallengeStatus,
    /// The id of the first case that caught the mutant. Present for
    /// `caught`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
}

/// The result of one law.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawResult {
    /// The id of the law in the document.
    pub id: String,
    /// The project-root-relative path of the module of the target.
    pub target_file: String,
    /// The name of the export.
    pub export: String,
    /// The kind of predicate.
    pub predicate: MutationLawPredicateKind,
    /// The calibration.
    pub calibration: MutationLawCalibrationResult,
    /// The cases, sorted by id.
    pub cases: Vec<MutationLawCaseResult>,
    /// The authored mutants, sorted by id. Absent when the law has none or
    /// its calibration failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub challenge: Vec<MutationLawChallengeResult>,
}

/// The counts of a law document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawsSummary {
    /// The number of laws.
    pub laws: usize,
    /// The laws whose calibration failed.
    pub calibration_failed: usize,
    /// The number of cases.
    pub cases: usize,
    /// The cases with the verdict `holds`.
    pub holds: usize,
    /// The cases with the verdict `violated`.
    pub violated: usize,
    /// The cases with another verdict.
    pub not_decided: usize,
}

/// The fixed values of the calls of a law check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawsParameters {
    /// The calls of each side of one replay request. An observation of the
    /// unchanged code reads both sides, and an observation of a mutant reads
    /// the mutant side. Each read call must give the same result.
    pub calls_per_side: u32,
    /// The time limit of one call, in milliseconds.
    pub call_timeout_ms: u64,
    /// The fixed `Date.now()` of the first observation, in milliseconds.
    pub clock_ms: i64,
    /// The seed of `Math.random` of the first observation.
    pub seed: i64,
    /// The fixed clock of the repeat of a violation.
    pub confirmation_clock_ms: i64,
    /// The seed of the repeat of a violation.
    pub confirmation_seed: i64,
}

/// The envelope of `fallow mutation laws`: the calibration and the verdict
/// of each case of each law of one law document. It runs project code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationLawsOutput {
    /// Independent schema version.
    pub schema_version: MutationLawsSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// The fixed values of the calls.
    pub parameters: MutationLawsParameters,
    /// The paths of the project, relative to the git toplevel and sorted,
    /// that the calls changed. Fallow writes no project file, so a path here
    /// is a write of the called code. Absent when no path changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_paths: Vec<String>,
    /// The counts.
    pub summary: MutationLawsSummary,
    /// The laws, sorted by id.
    pub laws: Vec<MutationLawResult>,
}

/// Serialize the verdicts of a law document with their root discriminator.
///
/// # Errors
///
/// Returns a serde error when the envelope cannot be converted to JSON.
pub fn serialize_mutation_laws_json_output(
    output: MutationLawsOutput,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation-laws")
}
