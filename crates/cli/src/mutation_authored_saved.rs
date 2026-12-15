//! The authored mutants of a saved report (`--mutants`), for `tasks`,
//! `inspect` and `--recheck`.
//!
//! A report holds a digest of each authored patch, never its text. The code
//! of an authored mutant comes from the authored mutants document of the
//! run: the entry must have the `patch_sha256` of the report, and the
//! current file must have the `source_sha256` of the report. Otherwise the
//! code is stale, so a changed document or file never gives a wrong answer.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

use fallow_mutation_runner::{AuthoredMutantSpec, authored_patch_sha256, authored_region};
use fallow_output::ProgrammaticError;
use fallow_output::{
    AuthoredMutantResult, AuthoredMutantStatus, MutantStatus, MutationAuthoredRef,
    MutationInspectCode, MutationStaleReason,
};
use serde::Deserialize;

use crate::mutation_inspect::{mutated_lines, without_byte_order_mark};

/// The `authored` section of a saved report. Each entry parses on its own,
/// so an entry of a later version does not hide the others.
#[derive(Debug, Default, Deserialize)]
pub struct SavedAuthored {
    #[serde(default)]
    mutants: Vec<serde_json::Value>,
}

impl SavedAuthored {
    pub fn mutant_ids(&self) -> impl Iterator<Item = &str> {
        self.mutants
            .iter()
            .filter_map(|row| row.get("result")?.get("mutant_id")?.as_str())
    }

    /// The entries that this build can read.
    pub fn entries(&self) -> Vec<AuthoredMutantResult> {
        self.mutants
            .iter()
            .filter_map(|value| serde_json::from_value(value.clone()).ok())
            .collect()
    }
}

/// The entries of an authored mutants document, by `id`.
pub type AuthoredDocument = BTreeMap<String, AuthoredMutantSpec>;

/// Reads and checks an authored mutants document, so an invalid document
/// stops the command before it reads a report entry.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_AUTHORED_INVALID` for a file that cannot be read
/// and for a document that breaks the rules of `--mutants`.
pub fn read_authored_document(path: &Path) -> Result<Vec<AuthoredMutantSpec>, ProgrammaticError> {
    let error = |message: String| {
        ProgrammaticError::new(message, 2)
            .with_code("FALLOW_MUTATION_AUTHORED_INVALID")
            .with_context("mutation.mutants")
    };
    let file = std::fs::File::open(path)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(fallow_mutation_runner::MAX_AUTHORED_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error(format!("failed to read {}: {e}", path.display())))?;
    fallow_mutation_runner::parse_authored_mutants(&bytes)
}

/// The document of `path` by `id`, or an empty map without a path.
///
/// # Errors
///
/// Returns the errors of [`read_authored_document`].
pub fn authored_document(path: Option<&Path>) -> Result<AuthoredDocument, ProgrammaticError> {
    Ok(path
        .map(read_authored_document)
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .map(|spec| (spec.id.clone(), spec))
        .collect())
}

/// `text` without control characters, so a document cannot send terminal
/// escape sequences or start a new output line.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .collect()
}

/// The entry facts that a task and an inspect packet show.
pub fn authored_ref(entry: &AuthoredMutantResult) -> MutationAuthoredRef {
    MutationAuthoredRef {
        id: entry.id.clone(),
        author: entry.author.clone(),
        intent: entry.intent.clone(),
        mode: entry.result.as_ref().and_then(|result| result.mode),
    }
}

/// The status of an authored mutant with a run result, as a mutant status.
/// `None` for `does_not_apply`, which has no run result.
pub const fn mutant_status(status: AuthoredMutantStatus) -> Option<MutantStatus> {
    Some(match status {
        AuthoredMutantStatus::DoesNotApply => return None,
        AuthoredMutantStatus::Killed => MutantStatus::Killed,
        AuthoredMutantStatus::Timeout => MutantStatus::Timeout,
        AuthoredMutantStatus::Survived => MutantStatus::Survived,
        AuthoredMutantStatus::NoCoverage => MutantStatus::NoCoverage,
        AuthoredMutantStatus::RuntimeError => MutantStatus::RuntimeError,
        AuthoredMutantStatus::Flaky => MutantStatus::Flaky,
        AuthoredMutantStatus::Pruned => MutantStatus::Pruned,
        AuthoredMutantStatus::Pending => MutantStatus::Pending,
        AuthoredMutantStatus::Equivalent => MutantStatus::Equivalent,
        AuthoredMutantStatus::NotKilledByTarget => MutantStatus::NotKilledByTarget,
    })
}

/// A `survived` or `no_coverage` authored mutant with a run result: an open
/// task.
pub fn is_open(entry: &AuthoredMutantResult) -> bool {
    entry.result.is_some()
        && matches!(
            entry.status,
            AuthoredMutantStatus::Survived | AuthoredMutantStatus::NoCoverage
        )
}

/// Checks that `spec` is the patch of `entry`.
///
/// # Errors
///
/// Returns `patch-missing` without a document entry, and `patch-changed`
/// for an entry with another `patch_sha256`.
pub fn check_patch(
    entry: &AuthoredMutantResult,
    spec: Option<&AuthoredMutantSpec>,
) -> Result<(), MutationStaleReason> {
    let spec = spec.ok_or(MutationStaleReason::PatchMissing)?;
    if authored_patch_sha256(spec) == entry.patch_sha256 {
        Ok(())
    } else {
        Err(MutationStaleReason::PatchChanged)
    }
}

/// The code of an authored mutant: the patch of `spec`, applied to the
/// current file. The patch must be the patch of `entry`, the file must have
/// the digest of `entry`, and the `find` text must occur once, at the span
/// of the report when the report has one.
pub fn authored_code(
    current: Option<&[u8]>,
    current_sha256: Option<&str>,
    entry: &AuthoredMutantResult,
    spec: Option<&AuthoredMutantSpec>,
) -> Result<((u32, u32), MutationInspectCode), MutationStaleReason> {
    check_patch(entry, spec)?;
    let spec = spec.ok_or(MutationStaleReason::PatchMissing)?;
    let bytes = current.ok_or(MutationStaleReason::FileMissing)?;
    let expected = entry
        .source_sha256
        .as_deref()
        .ok_or(MutationStaleReason::NoDigest)?;
    if current_sha256 != Some(expected) {
        return Err(MutationStaleReason::SourceChanged);
    }
    let source =
        std::str::from_utf8(bytes).map_err(|_| MutationStaleReason::MutantNotReproduced)?;
    let source = without_byte_order_mark(source);
    let span = authored_region(spec, source).ok_or(MutationStaleReason::MutantNotReproduced)?;
    let reported = entry.result.as_ref().and_then(|result| result.span);
    if reported.is_some_and(|reported| reported != span) {
        return Err(MutationStaleReason::MutantNotReproduced);
    }
    let (original_lines, mutated_lines) = mutated_lines(source, span, &spec.replace);
    Ok((
        span,
        MutationInspectCode {
            original: spec.find.clone(),
            replacement: spec.replace.clone(),
            original_lines,
            mutated_lines,
        },
    ))
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;
    use crate::mutation_inspect::sha256_hex;
    use fallow_output::AuthoredMutantRun;

    const SOURCE: &str = "export const limit = (n: number) => n > 3;\n";

    fn spec(replace: &str) -> AuthoredMutantSpec {
        AuthoredMutantSpec {
            id: "edge".to_owned(),
            source: "src/a.ts".to_owned(),
            find: "n > 3".to_owned(),
            replace: replace.to_owned(),
            intent: "the limit admits 3".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        }
    }

    fn entry(span: Option<(u32, u32)>) -> AuthoredMutantResult {
        AuthoredMutantResult {
            id: "edge".to_owned(),
            author: "reviewer".to_owned(),
            intent: "the limit admits 3".to_owned(),
            file: "src/a.ts".to_owned(),
            patch_sha256: authored_patch_sha256(&spec("n >= 3")),
            source_sha256: Some(sha256_hex(SOURCE.as_bytes())),
            status: AuthoredMutantStatus::Survived,
            reason: None,
            result: Some(AuthoredMutantRun {
                mutant_id: "0123456789abcdef".to_owned(),
                line: 1,
                column: 36,
                span,
                function: None,
                mode: None,
                killed_by: None,
                covering_tests: Vec::new(),
            }),
        }
    }

    fn code(
        source: &str,
        entry: &AuthoredMutantResult,
        spec: Option<&AuthoredMutantSpec>,
    ) -> Result<((u32, u32), MutationInspectCode), MutationStaleReason> {
        let digest = sha256_hex(source.as_bytes());
        authored_code(Some(source.as_bytes()), Some(&digest), entry, spec)
    }

    #[test]
    fn the_document_patch_gives_the_code_of_the_report_span() {
        let (span, code) = code(SOURCE, &entry(Some((36, 41))), Some(&spec("n >= 3"))).unwrap();
        assert_eq!(span, (36, 41));
        assert_eq!(code.original, "n > 3");
        assert_eq!(
            code.mutated_lines,
            "export const limit = (n: number) => n >= 3;"
        );
    }

    #[test]
    fn a_report_without_a_span_binds_the_find_text() {
        let (span, _) = code(SOURCE, &entry(None), Some(&spec("n >= 3"))).unwrap();
        assert_eq!(span, (36, 41));
    }

    #[test]
    fn a_missing_changed_or_moved_patch_is_stale() {
        let entry = entry(Some((36, 41)));
        assert_eq!(
            code(SOURCE, &entry, None).unwrap_err(),
            MutationStaleReason::PatchMissing
        );
        assert_eq!(
            code(SOURCE, &entry, Some(&spec("n >= 4"))).unwrap_err(),
            MutationStaleReason::PatchChanged
        );
        let changed = SOURCE.replace("limit", "bound");
        assert_eq!(
            code(&changed, &entry, Some(&spec("n >= 3"))).unwrap_err(),
            MutationStaleReason::SourceChanged
        );
        let mut moved = entry;
        moved.result.as_mut().unwrap().span = Some((0, 5));
        assert_eq!(
            code(SOURCE, &moved, Some(&spec("n >= 3"))).unwrap_err(),
            MutationStaleReason::MutantNotReproduced
        );
    }
}
