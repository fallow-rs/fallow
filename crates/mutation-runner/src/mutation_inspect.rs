//! `fallow mutation inspect`: one mutant of a saved report, against the
//! current file. It reads files and instruments one source text in memory. It
//! never executes code.
//!
//! A mutation report holds no source text. The code of a mutant comes from the current file: the file must
//! have the SHA-256 digest of the report, and the instrumentation of the
//! current text must give the same mutant id. Otherwise the packet is stale
//! and has no code, so a changed file never gives a wrong answer.

use fallow_engine::mutation::{MutantId, MutationOptions, Operator};
pub use fallow_engine::programmatic::mutation_report::*;
use fallow_output::{
    MutantLocation, MutationInspectCode, MutationInspectOutput, MutationInspectSchemaVersion,
    MutationInspectStatus, MutationStaleReason,
};
use fallow_types::envelope::ToolVersion;
use std::path::Path;

/// The code of one mutant, reproduced from a source text.
#[derive(Debug, Clone, PartialEq, Eq)]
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
/// Select the requested operator to include opt-in mutations and avoid
/// deduplication against another operator. Selection preserves IDs. The
/// request for `mutant_id` also gives a mutant that a plan leaves out as
/// equivalent.
pub fn reproduce(
    source: &str,
    file: &str,
    mutant_id: &str,
    span: (u32, u32),
    operator: &str,
) -> Option<Reproduced> {
    let operators = Operator::from_name(operator)
        .map_or_else(|| Operator::ALL.to_vec(), |operator| vec![operator]);
    let options = MutationOptions {
        operators,
        ranges: Some(vec![span]),
        requested: std::iter::once(MutantId(mutant_id.to_owned())).collect(),
        ..MutationOptions::default()
    };
    fallow_engine::mutation::instrument_source(source, file, &options)?
        .ok()?
        .mutants
        .into_iter()
        .find(|mutant| mutant.id.as_str() == mutant_id && mutant.span == span)
        .map(|mutant| Reproduced {
            original: mutant.original,
            replacement: mutant.replacement,
            in_logger_call: mutant.in_logger_call,
        })
}

/// The text of the source lines around `span`: the part before the span on
/// its first line, and the part after the span on its last line.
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
pub fn mutated_lines(source: &str, span: (u32, u32), replacement: &str) -> (String, String) {
    let (before, after) = line_context(source, span);
    let original = &source[span.0 as usize..span.1 as usize];
    (
        format!("{before}{original}{after}"),
        format!("{before}{replacement}{after}"),
    )
}

/// Reads the source file `relative` of a report below `root`. `None` for a
/// file that is missing, that resolves outside the root, that is not a
/// regular file, or that is too large.
#[must_use]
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
pub fn without_byte_order_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

/// The code of `mutant` from the current file bytes, and whether the mutant
/// is logger noise. The file must have the digest of the report, and its
/// instrumentation must give the mutant.
pub(crate) fn mutant_code_and_logger(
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
pub fn mutant_code(
    current: Option<&[u8]>,
    current_sha256: Option<&str>,
    report_sha256: Option<&str>,
    mutant: &SavedMutant,
) -> Result<MutationInspectCode, MutationStaleReason> {
    mutant_code_and_logger(current, current_sha256, report_sha256, mutant).map(|(code, _)| code)
}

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
pub fn inspect(
    report: &SavedReport,
    mutant_id: &str,
    root: &Path,
    document: &crate::mutation_authored_saved::AuthoredDocument,
) -> Result<MutationInspectOutput, fallow_output::ProgrammaticError> {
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
            fallow_output::ProgrammaticError::new(format!("the report has no mutant `{mutant_id}`"), 2)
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
fn inspect_authored(
    report: &SavedReport,
    entry: &fallow_output::AuthoredMutantResult,
    root: &Path,
    document: &crate::mutation_authored_saved::AuthoredDocument,
) -> Result<MutationInspectOutput, fallow_output::ProgrammaticError> {
    let Some(result) = entry.result.as_ref() else {
        return Err(fallow_output::ProgrammaticError::new(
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
        return Err(fallow_output::ProgrammaticError::new(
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
