//! Read saved mutation evidence for report rendering and inspection.

#[cfg(feature = "mutation")]
use fallow_output::{AuthoredMutantResult, MutationStaleReason};
use fallow_output::{MutantChange, MutantStatus};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::Path;

/// The largest saved report that inspect reads.
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

/// The `errors[]` code of a run whose tests failed with no active mutant after
/// they passed in the dry run.
const UNRELIABLE_BASELINE_CODE: &str = "unreliable-baseline";

/// The fields of a saved `fallow mutation` or `fallow mutation --plan`
/// document that inspect and the CI render read. Unknown fields are ignored,
/// so a report of a later minor version still reads.
#[derive(Debug, Deserialize)]
pub struct SavedReport {
    /// ID epoch of the run. Older reports omit it.
    #[serde(default)]
    pub id_epoch: Option<u32>,
    /// Document kind.
    #[serde(default)]
    pub kind: Option<String>,
    /// The exit code of the run. The saved report of the last run omits it.
    #[serde(default)]
    pub exit_code: Option<i64>,
    /// The tests that failed with no active mutant.
    #[serde(default)]
    pub baseline_failures: Vec<serde::de::IgnoredAny>,
    /// The findings about the run itself.
    #[serde(default)]
    pub errors: Vec<SavedRunError>,
    /// Operator mutants in report order.
    pub mutants: Vec<SavedMutant>,
    /// Source digests and static test reach.
    #[serde(default)]
    pub files: Vec<SavedFile>,
    /// Completion state of the run.
    #[serde(default)]
    pub completion: Option<SavedCompletion>,
    /// The totals. A plan has no summary.
    #[serde(default)]
    pub summary: Option<SavedSummary>,
    /// Selection of files for the run.
    #[serde(default)]
    pub scope: Option<SavedScope>,
    /// Present when the run was a recheck of an earlier report.
    #[serde(default)]
    pub recheck: Option<SavedRecheck>,
    /// The gate verdicts, keyed by gate name. Absent when no minimum applies.
    #[serde(default)]
    pub gate_outcomes: Option<serde_json::Map<String, serde_json::Value>>,
    /// Elapsed time in milliseconds.
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    /// The result cache facts. Absent with `--no-cache`.
    #[serde(default)]
    pub cache: Option<SavedCache>,
    /// Present when the run confirmed its survivors with the narrow retry.
    #[serde(default)]
    pub retry_scope: Option<fallow_output::MutationRetryScopeOutput>,
    /// The authored mutants of a `--mutants` run.
    #[serde(default)]
    #[cfg(feature = "mutation")]
    pub authored: Option<SavedAuthored>,
}

/// A finding about a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedRunError {
    /// The stable kebab-case code. An unknown code stays a string.
    #[serde(default)]
    pub code: String,
}

/// Completion of a saved mutation run.
#[derive(Debug, Deserialize)]
pub struct SavedCompletion {
    /// Recorded status.
    pub status: fallow_output::MutationCompletionStatus,
    /// The wire names of the reasons of a partial run. A name that this
    /// build does not know stays a string, so a later report still reads.
    #[serde(default)]
    pub reasons: Vec<String>,
}

/// Summary of a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedSummary {
    /// Number of mutants with each status.
    pub counts: fallow_output::MutationStatusCounts,
    /// Timeouts measured by the wall clock.
    #[serde(default)]
    pub clock_timeouts: usize,
    /// The score as a fraction from 0 to 1. `null` when no mutant counted.
    #[serde(default)]
    pub score: Option<f64>,
    /// The mutant coverage as a fraction from 0 to 1. `null` when no mutant is
    /// covered or unreached.
    #[serde(default)]
    pub coverage: Option<f64>,
}

/// Scope of a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedScope {
    /// The wire name of the scope kind, for example `changed`.
    pub kind: String,
    /// The base ref of a `changed` scope.
    #[serde(default)]
    pub base_ref: Option<String>,
}

/// Recheck facts of a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedRecheck {
    /// The files of the earlier report whose results the merge left out.
    #[serde(default)]
    pub stale_files: Vec<String>,
}

/// Cache use of a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedCache {
    /// The mutants whose status came from the cache.
    pub hits: usize,
    /// The use of the dry-run facts of a test step. Absent when no test step
    /// wrote facts for the plan of the run.
    #[serde(default)]
    pub test_run: Option<fallow_output::MutationTestRunFactsOutput>,
    /// The selection of the dry-run test files by recorded function reach.
    #[serde(default)]
    pub reach_selection: Option<SavedReachSelection>,
}

/// Reach selection of a saved run.
#[derive(Debug, Deserialize)]
pub struct SavedReachSelection {
    /// The wrong drops that `--reach-selection check` found.
    #[serde(default)]
    pub violations: Vec<serde::de::IgnoredAny>,
}

/// One operator mutant in a saved report or plan.
#[derive(Debug, Deserialize)]
pub struct SavedMutant {
    /// Stable ID of the mutant.
    pub mutant_id: String,
    /// Project-relative path.
    pub file: String,
    /// One-based source line.
    pub line: u32,
    /// One-based source column.
    pub column: u32,
    /// Byte offsets of the mutated expression.
    pub span: (u32, u32),
    /// Name of the mutation operator.
    pub operator: String,
    /// Name of the containing function.
    #[serde(default)]
    pub function: Option<String>,
    /// First line of the containing function.
    #[serde(default)]
    pub function_line: Option<u32>,
    /// Byte offsets of the containing function.
    #[serde(default)]
    pub function_span: Option<(u32, u32)>,
    /// Selection rank.
    #[serde(default)]
    pub rank: Option<u32>,
    /// Description of the proposed change.
    #[serde(default)]
    pub change: Option<MutantChange>,
    /// Whether the mutation affects a logger call.
    #[serde(default)]
    pub in_logger_call: bool,
    /// Recorded status.
    #[serde(default)]
    pub status: Option<MutantStatus>,
    /// Kind of failure that detected the mutant.
    #[serde(default)]
    pub failure_kind: Option<String>,
    /// Tests that reach the mutant.
    #[serde(default)]
    pub covering_tests: Vec<String>,
    /// First test that detected the mutant.
    #[serde(default)]
    pub killed_by: Option<String>,
    /// Tests that detected the mutant.
    #[serde(default)]
    pub killing_tests: Vec<String>,
    /// Whether all covering tests ran.
    #[serde(default)]
    pub kill_matrix_complete: bool,
    /// Evidence that the change can preserve behavior.
    #[serde(default)]
    pub equivalence_hint: Option<fallow_output::MutantEquivalenceHint>,
    /// The witness reference of a `--record-args values` run. A witness
    /// with a verdict that this build does not know reads as absent, so the
    /// rest of a report of a later version still reads.
    #[serde(default, deserialize_with = "lenient")]
    pub witness: Option<SavedWitness>,
    /// The test reach of the mutant. A reach with a class that this build
    /// does not know reads as absent.
    #[serde(default, deserialize_with = "lenient")]
    pub test_reach: Option<fallow_output::MutantTestReach>,
    /// The survivor cause of a `--survivor-causes` run. A cause with a
    /// value that this build does not know reads as absent.
    #[serde(default, deserialize_with = "lenient")]
    pub cause: Option<fallow_output::MutantCause>,
    /// Reason to exclude the mutant before execution.
    #[serde(default)]
    pub prune_reason: Option<String>,
    /// Reason the mutant did not run.
    #[serde(default)]
    pub pending_reason: Option<String>,
    /// Number of tests executed.
    #[serde(default)]
    pub tests_run: Option<usize>,
    /// Whether the mutant runs at module load.
    #[serde(default)]
    pub static_mutant: bool,
    /// Time to run the mutant in milliseconds.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// TypeScript diagnostics for this change.
    #[serde(default)]
    pub type_error_codes: Vec<u32>,
}

fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| T::deserialize(&value).ok()))
}

/// The witness reference of a saved mutant. It holds no value.
#[derive(Debug, Clone, Deserialize)]
pub struct SavedWitness {
    /// Result of replay.
    pub verdict: fallow_output::MutationReplayVerdict,
    /// Reference to the recorded input.
    #[serde(default)]
    pub input_id: Option<String>,
    /// Number of inputs replayed.
    #[serde(default)]
    pub inputs_checked: u32,
    /// Reason replay stopped.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Source evidence from the original run.
#[derive(Debug, Deserialize)]
pub struct SavedFile {
    /// Project-relative source path.
    pub path: String,
    /// Digest of the original file bytes.
    pub source_sha256: String,
    /// Test files that reach the source in the module graph.
    #[serde(default)]
    pub static_test_files: Vec<String>,
}

/// An invalid-report error: exit code 2, `FALLOW_MUTATION_REPORT_INVALID`.
pub fn report_input_error(message: impl Into<String>) -> fallow_output::ProgrammaticError {
    fallow_output::ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_REPORT_INVALID")
        .with_context("mutation.report")
}

/// Reads and parses a saved report, bounded to 64 MiB.
///
/// # Errors
///
/// Returns an error when the file cannot be read, is too large, is not a
/// mutation report or plan, or does not parse.
#[cfg(feature = "mutation")]
pub fn read_saved_report(
    root: &Path,
    path: &Path,
) -> Result<SavedReport, fallow_output::ProgrammaticError> {
    parse_saved_report(&read_report_bytes_in(Some(root), path)?)
}

/// Reads the bytes of a saved report, bounded to 64 MiB. A path below the
/// working directory must resolve inside it.
///
/// # Errors
///
/// Returns an error when the file cannot be read, is too large, or is a link
/// below the working directory that resolves outside it.
pub fn read_report_bytes(path: &Path) -> Result<Vec<u8>, fallow_output::ProgrammaticError> {
    read_report_bytes_in(None, path)
}

fn read_report_bytes_in(
    root: Option<&Path>,
    path: &Path,
) -> Result<Vec<u8>, fallow_output::ProgrammaticError> {
    match crate::saved_file::read_saved_text(root, path, MAX_REPORT_BYTES) {
        Ok(text) => Ok(text.into_bytes()),
        Err(fallow_io::read_guard::ReadRefusal::TooLarge { .. }) => Err(report_input_error(
            "the mutation report is larger than 64 MiB",
        )),
        Err(fallow_io::read_guard::ReadRefusal::Io { source, .. }) => Err(report_input_error(
            format!("failed to read {}: {source}", path.display()),
        )),
        Err(refusal) => Err(report_input_error(refusal.to_string())),
    }
}

/// Parses the bytes of a saved report.
///
/// # Errors
///
/// Returns an error when the bytes are not a mutation report or plan.
#[cfg(feature = "mutation")]
pub fn parse_saved_report(bytes: &[u8]) -> Result<SavedReport, fallow_output::ProgrammaticError> {
    let report: SavedReport = serde_json::from_slice(bytes).map_err(|error| {
        report_input_error(format!(
            "the file is not a `fallow mutation --format json` report: {}",
            crate::saved_file::json_error_position(&error)
        ))
    })?;
    if let Some(kind) = report.kind.as_deref()
        && kind != "mutation"
        && kind != "mutation-plan"
    {
        return Err(report_input_error(format!(
            "the file is a `{kind}` document, not a mutation report or plan"
        )));
    }
    report.validate_ids()?;
    Ok(report)
}

/// The SHA-256 digest of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Check that each ID occurs once.
///
/// # Errors
///
/// Reject a duplicate ID.
pub fn require_unique_ids<'a>(
    mutants: impl Iterator<Item = &'a str>,
) -> Result<(), fallow_output::ProgrammaticError> {
    let mut ids = rustc_hash::FxHashSet::default();
    for id in mutants {
        if !ids.insert(id) {
            return Err(report_input_error(
                "the mutation report has a duplicate mutant ID",
            ));
        }
    }
    Ok(())
}

impl SavedReport {
    /// Why the list of survivors is not reliable although the run wrote a
    /// report, `None` for a usable run.
    ///
    /// The `exit_code` of a report covers only its gates, so a report of a
    /// failed run can have `exit_code: 0`. The content of the report decides
    /// in that case. A run with an `unreliable-baseline` error and no minimum
    /// exits 0, but a survivor can have the status `runtime_error` in it.
    #[must_use]
    pub fn failed_run_reason(&self) -> Option<String> {
        if let Some(code) = self.exit_code.filter(|code| !matches!(code, 0 | 1)) {
            return Some(format!("the mutation run failed with exit code {code}"));
        }
        let violations = self
            .cache
            .as_ref()
            .and_then(|cache| cache.reach_selection.as_ref())
            .map_or(0, |reach| reach.violations.len());
        if violations > 0 {
            return Some(
                "`--reach-selection check` found a dropped test file that covers a mutant"
                    .to_owned(),
            );
        }
        if self
            .errors
            .iter()
            .any(|error| error.code == UNRELIABLE_BASELINE_CODE)
        {
            return Some(
                "tests that passed in the dry run failed later with no active mutant, so the report can miss survivors"
                    .to_owned(),
            );
        }
        self.is_baseline_blocked().then(|| {
            "no mutant has a test result, because the test suite fails with no active mutant"
                .to_owned()
        })
    }

    /// Why the report can miss a survivor of its scope, `None` for a report
    /// that lists each one. A failed run comes first, see
    /// [`Self::failed_run_reason`]. A consumer that closes the entries that a
    /// report does not list, such as code scanning, needs a full list.
    #[must_use]
    pub fn missing_survivors_reason(&self) -> Option<String> {
        if let Some(reason) = self.failed_run_reason() {
            return Some(reason);
        }
        let Some(completion) = &self.completion else {
            return Some("the report does not say that the run is complete".to_owned());
        };
        if completion.status != fallow_output::MutationCompletionStatus::Complete {
            let reasons = if completion.reasons.is_empty() {
                "no reason".to_owned()
            } else {
                completion.reasons.join(", ")
            };
            return Some(format!(
                "the mutation run is partial ({reasons}), so the report can miss survivors"
            ));
        }
        if self.scope.is_none() {
            return Some("the report does not name the scope of the run".to_owned());
        }
        let counts = self.summary.as_ref().map(|summary| summary.counts);
        if counts.is_some_and(|counts| counts.not_killed_by_target > 0) {
            return Some(
                "the `--kill-matrix-for` run did not run each covering test, so the report can miss survivors"
                    .to_owned(),
            );
        }
        let stale = self
            .recheck
            .as_ref()
            .map_or(0, |recheck| recheck.stale_files.len());
        (stale > 0).then(|| {
            format!(
                "the recheck left out the mutants of {stale} changed files (recheck.stale_files)"
            )
        })
    }

    /// True when baseline failures left each mutant without a test result. A
    /// verdict can replace the status of a tested mutant with `equivalent`.
    /// Such a mutant keeps its covering tests.
    fn is_baseline_blocked(&self) -> bool {
        let results = self.mutants.iter().filter_map(|mutant| {
            let status = match mutant.status? {
                MutantStatus::Equivalent if !mutant.covering_tests.is_empty() => {
                    MutantStatus::Survived
                }
                status => status,
            };
            Some((status, mutant.prune_reason.as_deref()))
        });
        !self.baseline_failures.is_empty() && fallow_output::mutation_run_has_no_result(results)
    }

    /// Check IDs across operator and authored mutants.
    ///
    /// # Errors
    ///
    /// Reject a duplicate ID.
    pub fn validate_ids(&self) -> Result<(), fallow_output::ProgrammaticError> {
        let mutants = self.mutants.iter().map(|row| row.mutant_id.as_str());
        #[cfg(feature = "mutation")]
        let mutants = mutants.chain(
            self.authored
                .iter()
                .flat_map(|section| section.mutant_ids()),
        );
        require_unique_ids(mutants)
    }

    #[cfg(feature = "mutation")]
    /// ID epoch, with the legacy default for an older report.
    pub fn epoch(&self) -> u32 {
        self.id_epoch.unwrap_or(fallow_mutation::IdEpoch::LEGACY.0)
    }

    #[cfg(feature = "mutation")]
    /// Check that the current instrumenter can reproduce the IDs.
    ///
    /// # Errors
    ///
    /// Return the stale reason if the epoch differs.
    pub fn check_epoch(&self) -> Result<(), MutationStaleReason> {
        if self.epoch() == fallow_mutation::IdEpoch::CURRENT.0 {
            Ok(())
        } else {
            Err(MutationStaleReason::IdEpochMismatch)
        }
    }

    /// The file entry of `path`, with its digest and static test files.
    pub fn saved_file(&self, path: &str) -> Option<&SavedFile> {
        self.files.iter().find(|file| file.path == path)
    }
}

/// The report path of a mutant as a relative path below the project root.
///
/// # Errors
///
/// Returns an invalid-report error for an absolute path or a path with `..`.
pub fn report_relative_path(file: &str) -> Result<&Path, fallow_output::ProgrammaticError> {
    let relative = Path::new(file);
    if relative.is_absolute()
        || relative.components().any(|component| {
            // `C:foo` and `\\foo` are not absolute on Windows, but they leave
            // the root through a drive prefix or the drive root.
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::Prefix(_)
                    | std::path::Component::RootDir
            )
        })
    {
        return Err(report_input_error(format!(
            "the report path `{file}` is not inside the project root"
        )));
    }
    Ok(relative)
}

#[cfg(feature = "mutation")]
/// The `authored` section of a saved report. Each entry parses on its own,
/// so an entry of a later version does not hide the others.
#[derive(Debug, Default, Deserialize)]
pub struct SavedAuthored {
    #[serde(default)]
    mutants: Vec<serde_json::Value>,
}

#[cfg(feature = "mutation")]
impl SavedAuthored {
    /// IDs of authored mutants with a result.
    pub fn mutant_ids(&self) -> impl Iterator<Item = &str> {
        self.mutants
            .iter()
            .filter_map(|row| row.get("result")?.get("mutant_id")?.as_str())
    }

    /// The entries that this build can read.
    pub fn entries(&self) -> Vec<AuthoredMutantResult> {
        self.mutants
            .iter()
            .filter_map(|value| Deserialize::deserialize(value).ok())
            .collect()
    }
}
