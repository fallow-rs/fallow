//! The output types of `fallow mutation verify-tests`: whether each test of
//! the changed test files fails on the base code and passes on the head
//! code.

use fallow_types::envelope::ToolVersion;
use serde::Serialize;

use crate::mutation_claims::MutationClaimSide;
use crate::root_envelopes::serialize_named_json_output;

/// The version of the `mutation-verify-tests` document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum MutationVerifyTestsSchemaVersion {
    /// Version 1.
    #[serde(rename = "1")]
    V1,
}

/// The verdict of one test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationVerifyTestVerdict {
    /// Each head run passes and each base run fails with an assertion: the
    /// test detects the production change.
    FailToPass,
    /// Each head run and each base run passes: the test does not detect the
    /// production change.
    PassesOnBase,
    /// Each head run fails with an assertion.
    FailsOnHead,
    /// A run on one side fails outside an assertion: the test file does not
    /// load, a setup hook throws, or the test is missing or skipped.
    SetupOrImportError,
    /// A run on one side passes the runner timeout.
    Timeout,
    /// The runs on one side pass and fail with an assertion.
    Flaky,
}

/// Whether the test file ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationVerifyTestFileStatus {
    /// The head runs reported tests, and `tests` holds their verdicts.
    Ran,
    /// No head run reported a test: the file did not load, a run passed the
    /// timeout, or the file has no test. `head_runs` tells which.
    NoTests,
}

/// The result of one run of a test file that reported no test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MutationVerifyFileRun {
    /// The run ended and reported no test.
    NoTests,
    /// The run passed the runner timeout.
    Timeout,
    /// The companion gave no result.
    Error,
}

/// The verdict of one test and the runs that give it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerifyTestResult {
    /// The id of the test, `<file>::<full name>`.
    pub test_id: String,
    /// The verdict of the test.
    pub verdict: MutationVerifyTestVerdict,
    /// The runs of the test on the head code.
    pub head: MutationClaimSide,
    /// The runs of the test on the base code with the head test file. Absent
    /// when the head runs already give the verdict, or when no production
    /// file changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<MutationClaimSide>,
}

/// The results of one changed test file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerifyTestFile {
    /// The path of the test file, relative to the project root.
    pub file: String,
    /// Whether the file ran.
    pub status: MutationVerifyTestFileStatus,
    /// The verdict of each test of the file, in test id order.
    pub tests: Vec<MutationVerifyTestResult>,
    /// The head runs of a file with the status `no-tests`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub head_runs: Vec<MutationVerifyFileRun>,
}

/// The base code of the check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerifyTestsBase {
    /// The ref of `--base`, as given.
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// The merge base of the ref and `HEAD`: the commit of the base code.
    pub commit: String,
}

/// The counts of the check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerifyTestsSummary {
    /// The count of selected test files.
    pub test_files: usize,
    /// The count of tests with a verdict.
    pub tests: usize,
    /// The count of `fail-to-pass` tests.
    pub fail_to_pass: usize,
    /// The count of `passes-on-base` tests.
    pub passes_on_base: usize,
    /// The count of `fails-on-head` tests.
    pub fails_on_head: usize,
    /// The count of `setup-or-import-error` tests.
    pub setup_or_import_error: usize,
    /// The count of `timeout` tests.
    pub timeout: usize,
    /// The count of `flaky` tests.
    pub flaky: usize,
    /// True when no test file was selected, or when each test passes on the
    /// head code, each file reports tests, and at least one test is
    /// `fail-to-pass` or no production file changed. The command exits with
    /// code 1 when this is false.
    pub passed: bool,
}

/// `fallow mutation verify-tests --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationVerifyTestsOutput {
    /// The version of this document.
    pub schema_version: MutationVerifyTestsSchemaVersion,
    /// The Fallow version.
    pub version: ToolVersion,
    /// The base code of the check.
    pub base: MutationVerifyTestsBase,
    /// The count of runs on each side of a test.
    pub runs_per_side: usize,
    /// False when each file that differs from the base commit is a selected
    /// test file. Then the base code is the head code: the tests run only on
    /// the head code, and each test that passes there is `passes-on-base`.
    pub production_changed: bool,
    /// The project paths that the test runs changed. Empty when the runs
    /// changed nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_paths: Vec<String>,
    /// The counts and the gate result.
    pub summary: MutationVerifyTestsSummary,
    /// The changed test files, in path order.
    pub test_files: Vec<MutationVerifyTestFile>,
}

/// Serializes the output with the root kind `mutation-verify-tests`.
///
/// # Errors
///
/// Returns a serde error when the output cannot become a JSON value.
pub fn serialize_mutation_verify_tests_json_output(
    output: MutationVerifyTestsOutput,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_named_json_output(output, "mutation-verify-tests")
}
