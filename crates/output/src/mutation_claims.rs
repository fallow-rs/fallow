//! The output types of `fallow mutation claims`: the verdict of each defect
//! claim of a claim document.

use fallow_types::envelope::ToolVersion;
use serde::{Deserialize, Serialize};

use crate::root_envelopes::serialize_named_json_output;

/// Version singleton for a claim document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationClaimsInputSchemaVersion {
    /// The first version.
    #[serde(rename = "1")]
    V1,
}

/// The test of a claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationClaimTest {
    /// The project-root-relative path of the test file.
    pub file: String,
    /// The test id, as the runner names the test: the names of the
    /// enclosing suites and the test, joined with ` > `.
    pub id: String,
}

/// The text that the claim cites as its authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationClaimAuthority {
    /// The project-root-relative path of the file that holds the text.
    pub file: String,
    /// The 1-based line where the text starts.
    pub line: u32,
    /// The quoted text. It can span more than one line.
    pub text: String,
}

/// The control of a claim: the code on which the test must pass. The
/// object has exactly one key, `ref` or `patch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationClaimControl {
    /// A git ref, for example the commit that fixes the defect.
    Ref(String),
    /// The project-root-relative path of a patch that `git apply` applies
    /// to the current code. The patch must not change the test file.
    Patch(String),
}

/// One defect claim: a test that fails on the current code, the control on
/// which it passes, and the authority that the claim cites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationClaimInput {
    /// A unique id of the claim.
    pub id: String,
    /// The test.
    pub test: MutationClaimTest,
    /// The cited authority.
    pub authority: MutationClaimAuthority,
    /// The control.
    pub control: MutationClaimControl,
}

/// A versioned claim document for `fallow mutation claims --claims <file>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MutationClaimsInput {
    /// Independent claim document schema version.
    pub schema_version: MutationClaimsInputSchemaVersion,
    /// The claims. Each `id` occurs one time.
    pub claims: Vec<MutationClaimInput>,
}

/// Version singleton for the verdicts of a claim document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationClaimsSchemaVersion {
    /// The first version.
    #[serde(rename = "1")]
    V1,
}

/// The verdict of one claim. The first rule that matches decides, in this
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationClaimVerdict {
    /// A run on the current code failed, and the failure was not an
    /// assertion: an error, a timeout, or a test that did not run.
    ErrorNotAssertion,
    /// Each run on the current code passed.
    PassesOnCurrent,
    /// The runs of the current code or of the control gave different
    /// results.
    Unstable,
    /// Each run on the control failed.
    FailsOnControl,
    /// The quoted text of the authority does not start on the cited line.
    StaleAuthority,
    /// A run on the placebo did not fail with an assertion. The placebo is
    /// the current code in a separate checkout, so the result of the test
    /// depends on the checkout, not on the code. Only the kind of the
    /// failure counts, not its message.
    PlaceboFlip,
    /// Each check passed.
    Confirmed,
}

/// The result of one run of the test of a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationClaimRunOutcome {
    /// The test passed.
    Pass,
    /// The test failed with an assertion.
    Assertion,
    /// The test failed with an error that is not an assertion.
    Error,
    /// The test or its run did not end in time.
    Timeout,
    /// The run gave no result for the test id: the test file did not load,
    /// the test does not exist, or the runner skipped the test.
    Missing,
}

/// The runs of one side of a claim, in run order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationClaimSide {
    /// The result of each run.
    pub runs: Vec<MutationClaimRunOutcome>,
    /// The runs that passed.
    pub passes: usize,
    /// The runs that failed with an assertion.
    pub assertion_failures: usize,
    /// The runs that gave another result: an error, a timeout or a missing
    /// test.
    pub error_failures: usize,
}

/// The kind of control of a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationClaimControlKind {
    /// The control is the code of a git ref.
    Ref,
    /// The control is the current code with a patch applied.
    Patch,
}

/// The verdict of one claim with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationClaimResult {
    /// The id of the claim in the document.
    pub id: String,
    /// The verdict.
    pub verdict: MutationClaimVerdict,
    /// The project-root-relative path of the test file.
    pub test_file: String,
    /// The test id, as the runner names the test.
    pub test_id: String,
    /// The kind of control.
    pub control_kind: MutationClaimControlKind,
    /// True when the quoted text of the authority starts on the cited line.
    pub authority_found: bool,
    /// The runs on the current code.
    pub current: MutationClaimSide,
    /// The runs on the control. Absent when the runs on the current code
    /// already decide the verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<MutationClaimSide>,
    /// The runs on the placebo. Absent when an earlier check decides the
    /// verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placebo: Option<MutationClaimSide>,
}

/// The number of claims for each verdict.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationClaimsSummary {
    /// The number of claims.
    pub claims: usize,
    /// The claims with the verdict `confirmed`.
    pub confirmed: usize,
    /// The claims with another verdict.
    pub not_confirmed: usize,
}

/// The envelope of `fallow mutation claims`: the verdict of each claim of
/// one claim document. It runs the test of each claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationClaimsOutput {
    /// Independent schema version.
    pub schema_version: MutationClaimsSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// The runs of the test on each side of a claim.
    pub runs_per_side: usize,
    /// The paths of the project, relative to the git toplevel and sorted,
    /// that the test runs on the current code changed. Fallow writes no
    /// project file, so a path here is a write of a test. Absent when no
    /// path changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_paths: Vec<String>,
    /// The counts of the verdicts.
    pub summary: MutationClaimsSummary,
    /// The claims, sorted by id.
    pub claims: Vec<MutationClaimResult>,
}

/// Serialize the verdicts of a claim document with their root
/// discriminator.
///
/// # Errors
///
/// Returns a serde error when the envelope cannot be converted to JSON.
pub fn serialize_mutation_claims_json_output(
    output: MutationClaimsOutput,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation-claims")
}
