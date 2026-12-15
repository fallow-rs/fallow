//! `fallow mutation inspect`: one mutant of a saved report, against the
//! current file. It reads files and instruments one source text in memory. It
//! never executes code.
//!
//! A mutation report holds no source text. The code of a mutant comes from the current file: the file must
//! have the SHA-256 digest of the report, and the instrumentation of the
//! current text must give the same mutant id. Otherwise the packet is stale
//! and has no code, so a changed file never gives a wrong answer.

use std::fmt::Write as _;
use std::path::Path;

#[cfg(feature = "mutation")]
use fallow_mutation::MutationOptions;
use fallow_output::{MutantChange, MutantStatus};
#[cfg(feature = "mutation")]
use fallow_output::{
    MutantLocation, MutationInspectCode, MutationInspectOutput, MutationInspectSchemaVersion,
    MutationInspectStatus, MutationStaleReason,
};
#[cfg(feature = "mutation")]
use fallow_types::envelope::ToolVersion;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The largest saved report that inspect reads.
const MAX_REPORT_BYTES: u64 = 64 * 1024 * 1024;

/// The fields of a saved `fallow mutation` or `fallow mutation --plan`
/// document that inspect and the CI render read. Unknown fields are ignored,
/// so a report of a later minor version still reads.
#[derive(Debug, Deserialize)]
#[cfg_attr(
    not(feature = "mutation"),
    expect(
        dead_code,
        reason = "CI validates the full saved report but reads only its evidence fields"
    )
)]
pub struct SavedReport {
    #[serde(default)]
    pub id_epoch: Option<u32>,
    #[serde(default)]
    pub kind: Option<String>,
    pub mutants: Vec<SavedMutant>,
    #[serde(default)]
    pub files: Vec<SavedFile>,
    #[serde(default)]
    pub completion: Option<SavedCompletion>,
    /// The totals. A plan has no summary.
    #[serde(default)]
    pub summary: Option<SavedSummary>,
    #[serde(default)]
    pub scope: Option<SavedScope>,
    /// The gate verdicts, keyed by gate name. Absent when no minimum applies.
    #[serde(default)]
    pub gate_outcomes: Option<serde_json::Map<String, serde_json::Value>>,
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
    pub authored: Option<crate::mutation_authored_saved::SavedAuthored>,
}

#[derive(Debug, Deserialize)]
pub struct SavedCompletion {
    pub status: fallow_output::MutationCompletionStatus,
    /// The wire names of the reasons of a partial run. A name that this
    /// build does not know stays a string, so a later report still reads.
    #[serde(default)]
    pub reasons: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SavedSummary {
    pub counts: fallow_output::MutationStatusCounts,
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

#[derive(Debug, Deserialize)]
#[cfg_attr(
    not(feature = "mutation"),
    expect(
        dead_code,
        reason = "CI validates the full saved report but reads only its evidence fields"
    )
)]
pub struct SavedScope {
    /// The wire name of the scope kind, for example `changed`.
    pub kind: String,
    /// The base ref of a `changed` scope.
    #[serde(default)]
    pub base_ref: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SavedCache {
    /// The mutants whose status came from the cache.
    pub hits: usize,
    /// The use of the dry-run facts of a test step. Absent when no test step
    /// wrote facts for the plan of the run.
    #[serde(default)]
    pub test_run: Option<fallow_output::MutationTestRunFactsOutput>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(
    not(feature = "mutation"),
    expect(
        dead_code,
        reason = "CI validates the full saved report but reads only its evidence fields"
    )
)]
pub struct SavedMutant {
    pub mutant_id: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub span: (u32, u32),
    pub operator: String,
    #[serde(default)]
    pub function: Option<String>,
    #[serde(default)]
    function_line: Option<u32>,
    #[serde(default)]
    function_span: Option<(u32, u32)>,
    #[serde(default)]
    pub rank: Option<u32>,
    #[serde(default)]
    pub change: Option<MutantChange>,
    #[serde(default)]
    pub in_logger_call: bool,
    #[serde(default)]
    pub status: Option<MutantStatus>,
    #[serde(default)]
    pub failure_kind: Option<String>,
    #[serde(default)]
    pub covering_tests: Vec<String>,
    #[serde(default)]
    pub killed_by: Option<String>,
    #[serde(default)]
    pub killing_tests: Vec<String>,
    #[serde(default)]
    kill_matrix_complete: bool,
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
    #[serde(default)]
    pub prune_reason: Option<String>,
    #[serde(default)]
    pub pending_reason: Option<String>,
    #[serde(default)]
    pub tests_run: Option<usize>,
    #[serde(default)]
    pub static_mutant: bool,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub type_error_codes: Vec<u32>,
}

fn lenient<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// The witness reference of a saved mutant. It holds no value.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    not(feature = "mutation"),
    expect(
        dead_code,
        reason = "CI validates the full saved report but reads only its evidence fields"
    )
)]
pub struct SavedWitness {
    pub verdict: fallow_output::MutationReplayVerdict,
    #[serde(default)]
    pub input_id: Option<String>,
    #[serde(default)]
    pub inputs_checked: u32,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(
    not(feature = "mutation"),
    expect(
        dead_code,
        reason = "CI validates the full saved report but reads only its evidence fields"
    )
)]
pub struct SavedFile {
    pub path: String,
    pub source_sha256: String,
    #[serde(default)]
    pub static_test_files: Vec<String>,
}

/// An invalid-report error: exit code 2, `FALLOW_MUTATION_REPORT_INVALID`.
pub fn report_input_error(message: impl Into<String>) -> fallow_api::ProgrammaticError {
    fallow_api::ProgrammaticError::new(message, 2)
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
) -> Result<SavedReport, fallow_api::ProgrammaticError> {
    parse_saved_report(&read_report_bytes_in(Some(root), path)?)
}

/// Reads the bytes of a saved report, bounded to 64 MiB. A path below the
/// working directory must resolve inside it.
///
/// # Errors
///
/// Returns an error when the file cannot be read, is too large, or is a link
/// below the working directory that resolves outside it.
pub fn read_report_bytes(path: &Path) -> Result<Vec<u8>, fallow_api::ProgrammaticError> {
    read_report_bytes_in(None, path)
}

fn read_report_bytes_in(
    root: Option<&Path>,
    path: &Path,
) -> Result<Vec<u8>, fallow_api::ProgrammaticError> {
    match fallow_engine::saved_file::read_saved_text(root, path, MAX_REPORT_BYTES) {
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
pub fn parse_saved_report(bytes: &[u8]) -> Result<SavedReport, fallow_api::ProgrammaticError> {
    let report: SavedReport = serde_json::from_slice(bytes).map_err(|error| {
        report_input_error(format!(
            "the file is not a `fallow mutation --format json` report: {}",
            fallow_engine::saved_file::json_error_position(&error)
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

/// The code of one mutant, reproduced from a source text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(feature = "mutation")]
pub struct Reproduced {
    pub original: String,
    pub replacement: String,
    /// True when the mutant is a string literal inside a structured logger
    /// call or a pure structured logger call removal.
    pub in_logger_call: bool,
}

/// Instruments `source` and finds the mutant `mutant_id` of `operator` at
/// `span`.
///
/// The instrumentation selects only `operator`, so an opt-in operator that
/// the default set leaves out is reproduced too. A mutant id hashes its
/// operator, so the other operators of the run cannot change it, and with one
/// operator no other candidate can take its place as a text duplicate. An
/// unknown name selects every operator. The mutant id can depend on the
/// other mutants of the file when two mutants have the same inputs, so a
/// second pass keeps only the mutants that overlap `span`.
#[cfg(feature = "mutation")]
pub fn reproduce(
    source: &str,
    file: &str,
    mutant_id: &str,
    span: (u32, u32),
    operator: &str,
) -> Option<Reproduced> {
    let operators = fallow_mutation::Operator::from_name(operator).map_or_else(
        || fallow_mutation::Operator::ALL.to_vec(),
        |operator| vec![operator],
    );
    let passes = [
        MutationOptions {
            operators: operators.clone(),
            ranges: None,
            record_exports: false,
            observe: false,
            ..MutationOptions::default()
        },
        MutationOptions {
            operators,
            ranges: Some(vec![span]),
            record_exports: false,
            observe: false,
            ..MutationOptions::default()
        },
    ];
    passes.iter().find_map(|options| {
        let instrumented =
            fallow_engine::mutation::instrument_source(source, file, options)?.ok()?;
        instrumented
            .mutants
            .into_iter()
            .find(|mutant| mutant.id.as_str() == mutant_id && mutant.span == span)
            .map(|mutant| Reproduced {
                original: mutant.original,
                replacement: mutant.replacement,
                in_logger_call: mutant.in_logger_call,
            })
    })
}

/// The text of the source lines around `span`: the part before the span on
/// its first line, and the part after the span on its last line.
#[cfg(feature = "mutation")]
pub fn line_context(source: &str, span: (u32, u32)) -> (&str, &str) {
    let (start, end) = (span.0 as usize, span.1 as usize);
    let line_start = source[..start].rfind('\n').map_or(0, |index| index + 1);
    let line_end = source[end..]
        .find('\n')
        .map_or(source.len(), |index| end + index);
    (
        &source[line_start..start],
        source[end..line_end].trim_end_matches('\r'),
    )
}

/// The whole source lines that contain `span`, before and after the
/// replacement.
#[cfg(feature = "mutation")]
pub fn mutated_lines(source: &str, span: (u32, u32), replacement: &str) -> (String, String) {
    let (before, after) = line_context(source, span);
    let original = &source[span.0 as usize..span.1 as usize];
    (
        format!("{before}{original}{after}"),
        format!("{before}{replacement}{after}"),
    )
}

pub fn require_unique_ids<'a>(
    mutants: impl Iterator<Item = &'a str>,
) -> Result<(), fallow_api::ProgrammaticError> {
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
    pub fn validate_ids(&self) -> Result<(), fallow_api::ProgrammaticError> {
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
    pub fn epoch(&self) -> u32 {
        self.id_epoch.unwrap_or(fallow_mutation::IdEpoch::LEGACY.0)
    }

    #[cfg(feature = "mutation")]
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
pub fn report_relative_path(file: &str) -> Result<&Path, fallow_api::ProgrammaticError> {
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

/// Reads the source file `relative` of a report below `root`. `None` for a
/// file that is missing, that resolves outside the root, that is not a
/// regular file, or that is too large.
#[must_use]
#[cfg(feature = "mutation")]
pub fn read_report_source(root: &Path, relative: &Path) -> Option<Vec<u8>> {
    fallow_io::read_guard::read_bytes_inside(
        root,
        relative,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()
}

/// The source without its leading UTF-8 byte order mark. The run strips the
/// mark before it instruments a file, so the report spans count from the end
/// of the mark.
#[cfg(feature = "mutation")]
pub fn without_byte_order_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

/// The code of `mutant` from the current file bytes, and whether the mutant
/// is logger noise. The file must have the digest of the report, and its
/// instrumentation must give the mutant.
#[cfg(feature = "mutation")]
pub fn mutant_code_and_logger(
    current: Option<&[u8]>,
    current_sha256: Option<&str>,
    report_sha256: Option<&str>,
    mutant: &SavedMutant,
) -> Result<(MutationInspectCode, bool), MutationStaleReason> {
    let bytes = current.ok_or(MutationStaleReason::FileMissing)?;
    let expected = report_sha256.ok_or(MutationStaleReason::NoDigest)?;
    if current_sha256 != Some(expected) {
        return Err(MutationStaleReason::SourceChanged);
    }
    let source =
        std::str::from_utf8(bytes).map_err(|_| MutationStaleReason::MutantNotReproduced)?;
    let source = without_byte_order_mark(source);
    let reproduced = reproduce(
        source,
        &mutant.file,
        &mutant.mutant_id,
        mutant.span,
        &mutant.operator,
    )
    .ok_or(MutationStaleReason::MutantNotReproduced)?;
    let (original_lines, mutated_lines) =
        mutated_lines(source, mutant.span, &reproduced.replacement);
    Ok((
        MutationInspectCode {
            original: reproduced.original,
            replacement: reproduced.replacement,
            original_lines,
            mutated_lines,
        },
        reproduced.in_logger_call,
    ))
}

/// The code of `mutant` from the current file bytes. The file must have the
/// digest of the report, and its instrumentation must give the mutant.
#[cfg(feature = "mutation")]
pub fn mutant_code(
    current: Option<&[u8]>,
    current_sha256: Option<&str>,
    report_sha256: Option<&str>,
    mutant: &SavedMutant,
) -> Result<MutationInspectCode, MutationStaleReason> {
    mutant_code_and_logger(current, current_sha256, report_sha256, mutant).map(|(code, _)| code)
}

#[cfg(feature = "mutation")]
fn location(mutant: &SavedMutant) -> MutantLocation {
    MutantLocation {
        mutant_id: mutant.mutant_id.clone(),
        file: mutant.file.clone(),
        line: mutant.line,
        column: mutant.column,
        span: mutant.span,
        operator: mutant.operator.clone(),
        function: mutant.function.clone(),
        function_line: mutant.function_line,
        function_span: mutant.function_span,
        rank: mutant.rank,
        change: mutant.change.clone(),
        in_logger_call: mutant.in_logger_call,
    }
}

/// Builds the inspect packet of `mutant_id` against the files below `root`.
/// An authored mutant matches its entry `id` or its `mutant_id`, and its
/// code comes from its entry in `document`.
///
/// # Errors
///
/// Returns an error when the report has no mutant with this id, or when its
/// file path leaves the project root.
#[cfg(feature = "mutation")]
pub fn inspect(
    report: &SavedReport,
    mutant_id: &str,
    root: &Path,
    document: &crate::mutation_authored_saved::AuthoredDocument,
) -> Result<MutationInspectOutput, fallow_api::ProgrammaticError> {
    let operator_mutant = report
        .mutants
        .iter()
        .find(|mutant| mutant.mutant_id == mutant_id);
    if operator_mutant.is_none()
        && let Some(entry) = report.authored.as_ref().and_then(|authored| {
            authored.entries().into_iter().find(|entry| {
                entry.id == mutant_id
                    || entry
                        .result
                        .as_ref()
                        .is_some_and(|result| result.mutant_id == mutant_id)
            })
        })
    {
        return inspect_authored(report, &entry, root, document);
    }
    let mutant = operator_mutant.ok_or_else(|| {
            fallow_api::ProgrammaticError::new(format!("the report has no mutant `{mutant_id}`"), 2)
                .with_code("FALLOW_MUTATION_UNKNOWN_MUTANT")
                .with_context("mutation.mutantId")
                .with_help(
                    "without --report, inspect reads the report of the last run for this project, and each run replaces it; pass --report <file> to read another saved report",
                )
        })?;
    let relative = report_relative_path(&mutant.file)?;
    let saved_file = report.saved_file(&mutant.file);
    let report_sha256 = saved_file.map(|file| file.source_sha256.clone());
    let current = read_report_source(root, relative);
    let current_sha256 = current.as_deref().map(sha256_hex);
    let code = || {
        report.check_epoch()?;
        mutant_code(
            current.as_deref(),
            current_sha256.as_deref(),
            report_sha256.as_deref(),
            mutant,
        )
    };
    let (status, stale_reason, code) = match code() {
        Ok(code) => (MutationInspectStatus::Fresh, None, Some(code)),
        Err(reason) => (MutationInspectStatus::Stale, Some(reason), None),
    };
    let mut covering_tests = mutant.covering_tests.clone();
    covering_tests.sort();
    let mut killing_tests = mutant.killing_tests.clone();
    killing_tests.sort();
    Ok(MutationInspectOutput {
        id_epoch: report.epoch(),
        schema_version: MutationInspectSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        status,
        stale_reason,
        location: location(mutant),
        report_status: mutant.status,
        report_sha256,
        current_sha256,
        code,
        covering_tests,
        static_test_files: saved_file
            .map(|file| file.static_test_files.clone())
            .unwrap_or_default(),
        killed_by: mutant.killed_by.clone(),
        killing_tests,
        kill_matrix_complete: mutant.kill_matrix_complete,
        test_reach: mutant.test_reach.clone(),
        replay: None,
        authored: None,
    })
}

/// The inspect packet of an authored mutant. The span comes from the report,
/// or from the document entry for a report of version 3.56.
#[cfg(feature = "mutation")]
fn inspect_authored(
    report: &SavedReport,
    entry: &fallow_output::AuthoredMutantResult,
    root: &Path,
    document: &crate::mutation_authored_saved::AuthoredDocument,
) -> Result<MutationInspectOutput, fallow_api::ProgrammaticError> {
    let Some(result) = entry.result.as_ref() else {
        return Err(fallow_api::ProgrammaticError::new(
            format!(
                "the authored mutant `{}` did not run: its status is `does_not_apply`",
                entry.id
            ),
            2,
        )
        .with_code("FALLOW_MUTATION_UNKNOWN_MUTANT")
        .with_context("mutation.mutantId")
        .with_help("the `reason` of the report entry says why the edit does not apply"));
    };
    let relative = report_relative_path(&entry.file)?;
    let current = read_report_source(root, relative);
    let current_sha256 = current.as_deref().map(sha256_hex);
    let code = report.check_epoch().and_then(|()| {
        crate::mutation_authored_saved::authored_code(
            current.as_deref(),
            current_sha256.as_deref(),
            entry,
            document.get(&entry.id),
        )
    });
    let (status, stale_reason, span, code) = match code {
        Ok((span, code)) => (MutationInspectStatus::Fresh, None, Some(span), Some(code)),
        Err(reason) => (
            MutationInspectStatus::Stale,
            Some(reason),
            result.span,
            None,
        ),
    };
    let Some(span) = span else {
        return Err(fallow_api::ProgrammaticError::new(
            format!(
                "the report of version 3.56 has no span for the authored mutant `{}`",
                entry.id
            ),
            2,
        )
        .with_code("FALLOW_MUTATION_REPORT_INVALID")
        .with_context("mutation.mutants")
        .with_help("pass the authored mutants document of the run with --mutants <file>"));
    };
    let saved_file = report.saved_file(&entry.file);
    let mut covering_tests = result.covering_tests.clone();
    covering_tests.sort();
    Ok(MutationInspectOutput {
        id_epoch: report.epoch(),
        schema_version: MutationInspectSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        status,
        stale_reason,
        location: MutantLocation {
            mutant_id: result.mutant_id.clone(),
            file: entry.file.clone(),
            line: result.line,
            column: result.column,
            span,
            operator: "authored".to_owned(),
            function: result.function.clone(),
            function_line: None,
            function_span: None,
            rank: None,
            change: None,
            in_logger_call: false,
        },
        report_status: crate::mutation_authored_saved::mutant_status(entry.status),
        report_sha256: entry.source_sha256.clone(),
        current_sha256,
        code,
        covering_tests,
        static_test_files: saved_file
            .map(|file| file.static_test_files.clone())
            .unwrap_or_default(),
        killed_by: result.killed_by.clone(),
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        test_reach: None,
        replay: None,
        authored: Some(crate::mutation_authored_saved::authored_ref(entry)),
    })
}

#[cfg(all(test, feature = "mutation"))]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;
    use crate::mutation_authored_saved::AuthoredDocument;
    use fallow_mutation::{SourceKind, instrument};

    const SOURCE: &str = "export function add(a: number, b: number) {\n  return a + b;\n}\n";

    #[test]
    #[cfg(unix)]
    fn a_saved_report_link_out_of_the_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("report.json");
        std::fs::write(&target, r#"{"kind": "mutation"}"#).unwrap();
        let link = dir.path().join("report.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let error = read_saved_report(dir.path(), &link).err().unwrap();

        assert!(error.message.contains("outside"), "{}", error.message);
    }

    #[test]
    #[cfg(unix)]
    fn a_source_link_out_of_the_root_has_no_current_digest() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("math.ts");
        std::fs::write(&target, SOURCE).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("src/math.ts")).unwrap();
        let report = parse_saved_report(&report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();

        let packet = inspect(
            &report,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();

        assert_eq!(packet.current_sha256, None);
        assert_eq!(packet.status, MutationInspectStatus::Stale);
        assert!(packet.code.is_none());
    }

    fn arithmetic_mutant(source: &str) -> fallow_mutation::Mutant {
        let instrumented = instrument(
            source,
            "src/math.ts",
            SourceKind::Ts,
            &MutationOptions::default(),
        )
        .unwrap();
        instrumented
            .mutants
            .into_iter()
            .find(|mutant| mutant.original == "+" && mutant.replacement == "-")
            .unwrap()
    }

    fn report_json(id: &str, span: (u32, u32), sha: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "kind": "mutation",
            "schema_version": "1",
            "mutants": [{
                "mutant_id": id, "file": "src/math.ts", "line": 2, "column": 10,
                "span": [span.0, span.1], "operator": "arithmetic-operator",
                "function": "add", "function_line": 1, "rank": 1, "status": "survived",
                "covering_tests": ["test/math.test.ts::b", "test/math.test.ts::a"],
                "static_mutant": true,
                "test_reach": { "reach": "direct", "export_name": "add",
                                "tests": ["test/math.test.ts"] }
            }],
            "files": [{ "path": "src/math.ts", "source_sha256": sha,
                        "static_test_files": ["test/math.test.ts"] }]
        }))
        .unwrap()
    }

    fn project(source: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/math.ts"), source).unwrap();
        dir
    }

    #[test]
    fn a_fresh_file_gives_the_original_and_the_mutated_line() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let report = parse_saved_report(&report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();

        let packet = inspect(
            &report,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();

        assert_eq!(packet.status, MutationInspectStatus::Fresh);
        assert_eq!(packet.stale_reason, None);
        let code = packet.code.unwrap();
        assert_eq!(code.original, "+");
        assert_eq!(code.replacement, "-");
        assert_eq!(code.original_lines, "  return a + b;");
        assert_eq!(code.mutated_lines, "  return a - b;");
        assert_eq!(packet.report_status, Some(MutantStatus::Survived));
        assert_eq!(
            packet.test_reach.as_ref().map(|reach| reach.tests.clone()),
            Some(vec!["test/math.test.ts".to_owned()]),
            "inspect keeps the test reach of the report"
        );
        assert_eq!(
            packet.covering_tests,
            vec![
                "test/math.test.ts::a".to_owned(),
                "test/math.test.ts::b".to_owned()
            ]
        );
        assert_eq!(
            packet.static_test_files,
            vec!["test/math.test.ts".to_owned()]
        );
    }

    #[test]
    fn saved_inspect_preserves_all_killers_and_defaults_legacy_evidence() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let bytes = report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        );
        let legacy = parse_saved_report(&bytes).unwrap();
        let old = inspect(
            &legacy,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(old.status, MutationInspectStatus::Fresh);
        assert_eq!(old.killing_tests, Vec::<String>::new());
        assert!(!old.kill_matrix_complete);

        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["schema_version"] = serde_json::json!("2");
        value["mutants"][0]["status"] = serde_json::json!("killed");
        value["mutants"][0]["killed_by"] = serde_json::json!("test/math.test.ts::b");
        value["mutants"][0]["killing_tests"] =
            serde_json::json!(["test/math.test.ts::b", "test/math.test.ts::a"]);
        value["mutants"][0]["kill_matrix_complete"] = serde_json::json!(true);
        let report = parse_saved_report(&serde_json::to_vec(&value).unwrap()).unwrap();
        let mut packet = inspect(
            &report,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(
            packet.killing_tests,
            ["test/math.test.ts::a", "test/math.test.ts::b"]
        );
        assert!(packet.kill_matrix_complete);
        assert_eq!(packet.killed_by.as_deref(), Some("test/math.test.ts::b"));
        let text = crate::mutation_human::render_inspect(&packet);
        assert!(text.contains("Killing tests (complete matrix)"), "{text}");
        assert!(
            text.contains("  test/math.test.ts::a\n  test/math.test.ts::b"),
            "{text}"
        );
        packet.kill_matrix_complete = false;
        let partial = crate::mutation_human::render_inspect(&packet);
        assert!(
            partial.contains("Observed killing tests (incomplete matrix)"),
            "{partial}"
        );
        packet.kill_matrix_complete = true;
        packet.killing_tests.clear();
        packet.killed_by = None;
        packet.report_status = Some(MutantStatus::Survived);
        let survived = crate::mutation_human::render_inspect(&packet);
        assert!(
            survived.contains("No test killed this mutant."),
            "{survived}"
        );
    }

    #[test]
    fn a_changed_or_missing_file_is_stale_and_shows_no_code() {
        let mutant = arithmetic_mutant(SOURCE);
        let report = parse_saved_report(&report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();

        let changed = project("export function add(a: number, b: number) {\n  return a * b;\n}\n");
        let packet = inspect(
            &report,
            mutant.id.as_str(),
            changed.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(packet.status, MutationInspectStatus::Stale);
        assert_eq!(
            packet.stale_reason,
            Some(MutationStaleReason::SourceChanged)
        );
        assert!(packet.code.is_none());
        assert_ne!(packet.current_sha256, packet.report_sha256);

        let empty = tempfile::tempdir().unwrap();
        let packet = inspect(
            &report,
            mutant.id.as_str(),
            empty.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(packet.stale_reason, Some(MutationStaleReason::FileMissing));
        assert_eq!(packet.current_sha256, None);
    }

    #[test]
    fn an_unknown_mutant_id_with_the_same_digest_is_not_reproduced() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let report = parse_saved_report(&report_json(
            "0000000000000000",
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();
        let packet = inspect(
            &report,
            "0000000000000000",
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(
            packet.stale_reason,
            Some(MutationStaleReason::MutantNotReproduced)
        );
    }

    #[test]
    fn a_mutant_in_a_vue_script_block_is_reproduced() {
        let source = "<template><p>{{ total }}</p></template>\n<script setup lang=\"ts\">\nconst total = 1 + 2\n</script>\n";
        let mutant = fallow_engine::mutation::instrument_source(
            source,
            "src/Total.vue",
            &MutationOptions::default(),
        )
        .unwrap()
        .unwrap()
        .mutants
        .into_iter()
        .find(|mutant| mutant.original == "+")
        .unwrap();
        let reproduced = reproduce(
            source,
            "src/Total.vue",
            mutant.id.as_str(),
            mutant.span,
            "arithmetic-operator",
        )
        .unwrap();
        assert_eq!(reproduced.replacement, "-");
        assert_eq!(mutant.line, 3);
    }

    #[test]
    fn an_opt_in_mutant_is_reproduced() {
        let source = "export function save(x: number) {\n  write(x);\n}\n";
        let options = MutationOptions {
            operators: vec![fallow_mutation::Operator::BlockStatement],
            ..MutationOptions::default()
        };
        let mutant = fallow_engine::mutation::instrument_source(source, "src/save.ts", &options)
            .unwrap()
            .unwrap()
            .mutants
            .into_iter()
            .next()
            .unwrap();
        let reproduced = reproduce(
            source,
            "src/save.ts",
            mutant.id.as_str(),
            mutant.span,
            "block-statement",
        )
        .unwrap();
        assert_eq!(reproduced.replacement, "");
        assert_eq!(reproduced.original, "\n  write(x);\n");
    }

    #[test]
    fn inspect_rejects_other_documents_unknown_ids_and_escaping_paths() {
        let error = parse_saved_report(br#"{"kind":"health","mutants":[]}"#).unwrap_err();
        assert!(
            error.message.contains("`health` document"),
            "{}",
            error.message
        );

        let report = parse_saved_report(&report_json("m1", (0, 1), "ab")).unwrap();
        let error = inspect(&report, "m2", Path::new("/"), &AuthoredDocument::new()).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNKNOWN_MUTANT")
        );

        let escaping = parse_saved_report(
            br#"{"mutants":[{"mutant_id":"m1","file":"../etc/passwd","line":1,"column":1,"span":[0,1],"operator":"x"}]}"#,
        )
        .unwrap();
        let error =
            inspect(&escaping, "m1", Path::new("/tmp"), &AuthoredDocument::new()).unwrap_err();
        assert!(
            error.message.contains("not inside the project root"),
            "{}",
            error.message
        );
    }

    #[test]
    fn an_authored_mutant_inspects_by_entry_id_or_mutant_id() {
        let spec = fallow_api::AuthoredMutantSpec {
            id: "sub".to_owned(),
            source: "src/math.ts".to_owned(),
            find: "a + b".to_owned(),
            replace: "a - b".to_owned(),
            intent: "add subtracts".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        };
        let start = u32::try_from(SOURCE.find("a + b").unwrap()).unwrap();
        let report = parse_saved_report(
            &serde_json::to_vec(&serde_json::json!({
                "kind": "mutation",
                "mutants": [],
                "authored": { "mutants": [{
                    "id": "sub", "author": "reviewer", "intent": "add subtracts",
                    "file": "src/math.ts",
                    "patch_sha256": fallow_api::authored_patch_sha256(&spec),
                    "source_sha256": sha256_hex(SOURCE.as_bytes()),
                    "status": "survived",
                    "result": {
                        "mutant_id": "00000000000000ab", "line": 2, "column": 9,
                        "span": [start, start + 5], "function": "add",
                        "covering_tests": ["test/math.test.ts::adds"],
                    },
                }] },
            }))
            .unwrap(),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/math.ts"), SOURCE).unwrap();
        let document: AuthoredDocument = std::iter::once(("sub".to_owned(), spec)).collect();

        let packet = inspect(&report, "sub", dir.path(), &document).unwrap();
        assert_eq!(packet.status, MutationInspectStatus::Fresh);
        assert_eq!(packet.location.mutant_id, "00000000000000ab");
        assert_eq!(packet.location.operator, "authored");
        assert_eq!(packet.report_status, Some(MutantStatus::Survived));
        assert_eq!(
            packet.code.as_ref().unwrap().mutated_lines,
            "  return a - b;"
        );
        assert_eq!(packet.authored.as_ref().unwrap().intent, "add subtracts");

        let stale = inspect(
            &report,
            "00000000000000ab",
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(stale.stale_reason, Some(MutationStaleReason::PatchMissing));
        assert_eq!(stale.location.span, (start, start + 5));
        assert!(stale.code.is_none());
        assert_eq!(packet.authored.as_ref().unwrap().mode, None);
    }

    #[test]
    fn an_overlay_authored_mutant_inspects_with_mode_overlay() {
        let source = "export const LIMIT = 3;\n";
        let spec = fallow_api::AuthoredMutantSpec {
            id: "limit-raised".to_owned(),
            source: "src/retry.ts".to_owned(),
            find: "export const LIMIT = 3;".to_owned(),
            replace: "export const LIMIT = 4;".to_owned(),
            intent: "the retry admits a fourth attempt".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        };
        let report = parse_saved_report(
            &serde_json::to_vec(&serde_json::json!({
                "kind": "mutation",
                "mutants": [],
                "authored": { "mutants": [{
                    "id": "limit-raised",
                    "author": "reviewer",
                    "intent": "the retry admits a fourth attempt",
                    "file": "src/retry.ts",
                    "patch_sha256": fallow_api::authored_patch_sha256(&spec),
                    "source_sha256": sha256_hex(source.as_bytes()),
                    "status": "survived",
                    "result": {
                        "mutant_id": "9c1f0a2b7d3e4f56",
                        "line": 1,
                        "column": 0,
                        "span": [0, 23],
                        "mode": "overlay",
                        "covering_tests": ["test/retry.test.ts::retries"],
                    },
                }] },
            }))
            .unwrap(),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/retry.ts"), source).unwrap();
        let document: AuthoredDocument =
            std::iter::once(("limit-raised".to_owned(), spec)).collect();

        for query in ["limit-raised", "9c1f0a2b7d3e4f56"] {
            let packet = inspect(&report, query, dir.path(), &document).unwrap();
            assert_eq!(packet.status, MutationInspectStatus::Fresh);
            assert_eq!(
                packet.authored.as_ref().unwrap().mode,
                Some(fallow_output::AuthoredMutantMode::Overlay)
            );
            assert_eq!(
                packet.code.as_ref().unwrap().mutated_lines,
                "export const LIMIT = 4;"
            );
            let human = crate::mutation_human::render_inspect(&packet);
            assert!(
                human.contains(
                    "Authored `limit-raised` by reviewer (whole file): the retry admits a fourth attempt"
                ),
                "{human}"
            );
        }
    }
}
