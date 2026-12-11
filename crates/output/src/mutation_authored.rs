//! The authored mutants of `fallow mutation --mutants`, in `authored`.
//!
//! An authored mutant is an edit that a person or a tool outside Fallow
//! writes. The report keeps it out of `mutants`, `functions` and `summary`,
//! so the mutation score of the operator mutants stays the same. The report
//! holds a digest of each patch, never its text. An entry holds no time and
//! no cache fact, so a repeat run of the same inputs gives the same bytes.

use serde::{Deserialize, Serialize};

/// The status of one authored mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuthoredMutantStatus {
    /// The edit does not bind to the file, the patched file does not parse
    /// or type-check, or no switch can hold it. `reason` says which.
    DoesNotApply,
    /// A covering test failed.
    Killed,
    /// The run passed its timeout.
    Timeout,
    /// Each covering test passed.
    Survived,
    /// No test reaches the edit.
    NoCoverage,
    /// The runner failed for a reason outside the tests.
    RuntimeError,
    /// A second run changed whether the tests detect the edit.
    Flaky,
    /// A static rule removed the mutant, for example a side-effect sink in
    /// its function.
    Pruned,
    /// The mutant did not run before the time budget ended.
    Pending,
    /// A verdict marks the mutant as equivalent.
    Equivalent,
    /// Each covering `--kill-matrix-for` target test passed.
    NotKilledByTarget,
}

/// Why an authored edit does not apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AuthoredNotAppliedReason {
    /// The scope of the run does not select the file.
    OutOfScope,
    /// The run selected the file but did not instrument it: see
    /// `skipped_files`.
    FileSkipped,
    /// The file is a Vue, Svelte or Astro component file.
    UnsupportedFile,
    /// The SHA-256 digest of the file is not the `source_sha256` of the
    /// entry.
    SourceChanged,
    /// The file does not hold the `find` text.
    NoMatch,
    /// The file holds the `find` text more than once.
    MultipleMatches,
    /// The patched file does not parse.
    ParseError,
    /// The patched file does not type-check (`--typecheck`).
    TypeError,
    /// The edit changes only types or comments and has no runtime effect.
    NoRuntimeChange,
    /// No expression or statement list around the edit can hold a mutation
    /// switch without a change of the original code, for example an edit of
    /// a top-level declaration.
    NotSwitchable,
}

/// How an authored mutant ran. Absent for a switch run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AuthoredMutantMode {
    /// The edit ran as a whole-file overlay in its own runner process.
    Overlay,
}

/// The run facts of an applied authored mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuthoredMutantRun {
    /// The mutant id of the run.
    pub mutant_id: String,
    /// The 1-based line of the edit.
    pub line: u32,
    /// The 0-based byte column of the edit.
    pub column: u32,
    /// The byte span of the `find` text in the file, after a leading byte
    /// order mark. Absent in a report of version 3.56.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<(u32, u32)>,
    /// How the mutant ran. Absent for a switch run and in reports before
    /// whole-file overlay execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<AuthoredMutantMode>,
    /// The name of the enclosing function, when the syntax gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The first test that failed with the edit active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed_by: Option<String>,
    /// The tests that run the code of the edit, sorted.
    pub covering_tests: Vec<String>,
}

/// One authored mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuthoredMutantResult {
    /// The `id` of the entry.
    pub id: String,
    /// The `author` of the entry.
    pub author: String,
    /// The `intent` of the entry.
    pub intent: String,
    /// The `source` of the entry: the root-relative file path.
    pub file: String,
    /// The SHA-256 digest of the patch, as lowercase hex. The digest covers
    /// the file path, the `find` text and the `replace` text.
    pub patch_sha256: String,
    /// The SHA-256 digest of the file bytes that the run read, as lowercase
    /// hex. Absent when the run did not read the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// The status.
    pub status: AuthoredMutantStatus,
    /// Why the edit does not apply. Present only for `does_not_apply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AuthoredNotAppliedReason>,
    /// The run facts of the mutant. Absent for `does_not_apply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<AuthoredMutantRun>,
}

/// The authored entry of a task or an inspect packet: the facts that the
/// author wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationAuthoredRef {
    /// The `id` of the entry. `--verdicts`, `--recheck --mutant` and
    /// `inspect` take this id.
    pub id: String,
    /// The `author` of the entry.
    pub author: String,
    /// The `intent` of the entry: what the edit breaks.
    pub intent: String,
    /// How the mutant ran. Absent for a switch run and in reports before
    /// whole-file overlay execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<AuthoredMutantMode>,
}

/// The number of authored mutants for each status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuthoredMutantCounts {
    /// All authored entries.
    pub total: usize,
    /// Entries with `killed` or `timeout`.
    pub detected: usize,
    /// Entries with `survived`.
    pub survived: usize,
    /// Entries with `does_not_apply`.
    pub does_not_apply: usize,
    /// Entries with another status.
    pub other: usize,
}

/// The authored mutants of a run. They do not count in `summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationAuthoredOutput {
    /// The totals.
    pub counts: AuthoredMutantCounts,
    /// Each entry, sorted by `id`.
    pub mutants: Vec<AuthoredMutantResult>,
}

impl MutationAuthoredOutput {
    /// The section of `mutants`, with the counts.
    #[must_use]
    pub fn new(mutants: Vec<AuthoredMutantResult>) -> Self {
        let mut counts = AuthoredMutantCounts {
            total: mutants.len(),
            ..AuthoredMutantCounts::default()
        };
        for mutant in &mutants {
            match mutant.status {
                AuthoredMutantStatus::Killed | AuthoredMutantStatus::Timeout => {
                    counts.detected += 1;
                }
                AuthoredMutantStatus::Survived => counts.survived += 1,
                AuthoredMutantStatus::DoesNotApply => counts.does_not_apply += 1,
                AuthoredMutantStatus::NoCoverage
                | AuthoredMutantStatus::RuntimeError
                | AuthoredMutantStatus::Flaky
                | AuthoredMutantStatus::Pruned
                | AuthoredMutantStatus::Pending
                | AuthoredMutantStatus::Equivalent
                | AuthoredMutantStatus::NotKilledByTarget => counts.other += 1,
            }
        }
        Self { counts, mutants }
    }
}
