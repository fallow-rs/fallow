//! The authored edits of a plan: each edit binds to one file, one match of
//! its `find` text and, when given, one source digest.
//!
//! The plan applies an edit only in memory, as a mutant of the instrumented
//! copy (see [`fallow_mutation::AuthoredEdit`]). An edit that does not bind,
//! or whose patched file does not parse, gets an [`AuthoredRejection`]
//! before a test runs.

use fallow_mutation::{AuthoredEdit, Instrumented, MutantId, MutationOptions, authored_mutant_id};
use serde::Serialize;

use super::layout::Layout;

/// One authored edit of a [`super::MutationPlanRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredRequest {
    /// The id that the author gives the edit, unique in the request.
    pub key: String,
    /// The root-relative path of the file, with forward slashes.
    pub file: String,
    /// The text to replace. It must occur exactly once in the file.
    pub find: String,
    /// The replacement text.
    pub replace: String,
    /// The SHA-256 digest of the file bytes, as lowercase hex. `None`
    /// binds the edit to the file that the plan reads.
    pub source_sha256: Option<String>,
}

/// Why an authored edit gives no mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthoredRejection {
    /// The scope of the run does not select the file.
    OutOfScope,
    /// The plan selected the file but did not instrument it (see
    /// [`super::SkipReason`]).
    FileSkipped,
    /// The file is a component file. An authored edit applies only to a
    /// JavaScript or TypeScript file.
    UnsupportedFile,
    /// The digest of the file is not the digest of the request.
    SourceChanged,
    /// The file does not hold the `find` text.
    NoMatch,
    /// The file holds the `find` text more than once.
    MultipleMatches,
    /// The patched file does not parse.
    ParseError,
    /// No expression or statement list around the edit can hold a mutation
    /// switch without a change of the original code.
    NotSwitchable,
}

/// The plan outcome of one authored edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredOutcome {
    /// The key of the request.
    pub key: String,
    /// The root-relative path of the file.
    pub file: String,
    /// The SHA-256 digest of the file bytes that the plan read. `None` when
    /// the plan did not read the file.
    pub source_sha256: Option<String>,
    /// The mutant id, or why the edit gives no mutant.
    pub result: Result<MutantId, AuthoredRejection>,
}

/// The edits of one file, before and after the instrumentation.
pub(super) struct FileEdits<'r> {
    pub(super) edits: Vec<(&'r AuthoredRequest, AuthoredEdit, MutantId)>,
    pub(super) outcomes: Vec<AuthoredOutcome>,
    digest: String,
    /// The language of a whole-file layout. A component file binds no edit.
    kind: fallow_mutation::SourceKind,
}

impl<'r> FileEdits<'r> {
    /// Binds each request of a file. `source` is the text without a byte
    /// order mark, and `bytes` the file bytes. A file without requests
    /// computes no digest.
    pub(super) fn bind(
        requests: &[&'r AuthoredRequest],
        layout: Layout,
        source: &str,
        bytes: &[u8],
    ) -> Self {
        let digest = if requests.is_empty() {
            String::new()
        } else {
            sha256_hex(bytes)
        };
        let mut file = Self {
            edits: Vec::new(),
            outcomes: Vec::new(),
            digest: digest.clone(),
            kind: match layout {
                Layout::Script(kind) => kind,
                _ => fallow_mutation::SourceKind::Js,
            },
        };
        let digest = digest.as_str();
        for &request in requests {
            match bind_one(request, layout, source, digest) {
                Ok(edit) => {
                    let original = &source[edit.region.0 as usize..edit.region.1 as usize];
                    let id = authored_mutant_id(&request.file, &request.key, original, &edit);
                    file.edits.push((request, edit, id));
                }
                Err(rejection) => file.reject(request, rejection),
            }
        }
        file
    }

    fn reject(&mut self, request: &AuthoredRequest, rejection: AuthoredRejection) {
        self.outcomes.push(AuthoredOutcome {
            key: request.key.clone(),
            file: request.file.clone(),
            source_sha256: Some(self.digest.clone()),
            result: Err(rejection),
        });
    }

    /// The edits as instrumentation options.
    pub(super) fn options(&self) -> Vec<AuthoredEdit> {
        self.edits.iter().map(|(_, edit, _)| edit.clone()).collect()
    }

    /// Instruments `source` with the bound edits, and rejects each edit
    /// whose switch gives no mutant or no valid program.
    ///
    /// The instrumented code holds each switch, so the plan parses it one
    /// more time. When the code does not parse, the plan instruments each
    /// edit alone to find the edits that break it.
    pub(super) fn instrument(
        &mut self,
        instrument: &dyn Fn(
            &MutationOptions,
        ) -> Result<Instrumented, fallow_mutation::MutationError>,
        options: &mut MutationOptions,
    ) -> Result<Instrumented, fallow_mutation::MutationError> {
        let kind = self.kind;
        options.authored = self.options();
        let mut instrumented = instrument(options)?;
        if self.edits.is_empty() {
            return Ok(instrumented);
        }
        if !parses_bounded(&instrumented.code, kind) {
            let mut kept = Vec::new();
            for entry in std::mem::take(&mut self.edits) {
                let single = MutationOptions {
                    authored: vec![entry.1.clone()],
                    ..options.clone()
                };
                let valid =
                    instrument(&single).is_ok_and(|result| parses_bounded(&result.code, kind));
                if valid {
                    kept.push(entry);
                } else {
                    self.reject(entry.0, AuthoredRejection::NotSwitchable);
                }
            }
            self.edits = kept;
            options.authored = self.options();
            instrumented = instrument(options)?;
        }
        for (request, _, id) in std::mem::take(&mut self.edits) {
            let result = if instrumented.mutants.iter().any(|mutant| mutant.id == id) {
                Ok(id)
            } else {
                Err(AuthoredRejection::NotSwitchable)
            };
            self.outcomes.push(AuthoredOutcome {
                key: request.key.clone(),
                file: request.file.clone(),
                source_sha256: Some(self.digest.clone()),
                result,
            });
        }
        Ok(instrumented)
    }
}

/// Instruments `source` with only the authored edits of `requests`, all of
/// them for the file `path`. `bytes` are the file bytes, and `source` is
/// their text without a byte order mark. Gives `None` for a path that is no
/// script, module or component file. The outcomes are sorted by key: the
/// mutant id of each edit, or why the edit gives no mutant.
///
/// # Errors
///
/// Returns the error of the instrumentation, for example a source that
/// does not parse.
pub fn instrument_authored(
    source: &str,
    bytes: &[u8],
    path: &str,
    requests: &[AuthoredRequest],
) -> Option<Result<(Instrumented, Vec<AuthoredOutcome>), fallow_mutation::MutationError>> {
    let layout = Layout::from_path(path)?;
    let requests: Vec<&AuthoredRequest> = requests.iter().collect();
    let mut edits = FileEdits::bind(&requests, layout, source, bytes);
    let mut options = MutationOptions {
        operators: Vec::new(),
        ..MutationOptions::default()
    };
    Some(
        edits
            .instrument(
                &|options| layout.instrument(source, path, options),
                &mut options,
            )
            .map(|instrumented| {
                let mut outcomes = std::mem::take(&mut edits.outcomes);
                outcomes.sort_by(|left, right| left.key.cmp(&right.key));
                (instrumented, outcomes)
            }),
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// True when `code` parses, with the stack depth of the parse bounded.
fn parses_bounded(code: &str, kind: fallow_mutation::SourceKind) -> bool {
    fallow_extract::parse_bounded(code, || fallow_mutation::parses(code, kind)) == Some(true)
}

fn bind_one(
    request: &AuthoredRequest,
    layout: Layout,
    source: &str,
    digest: &str,
) -> Result<AuthoredEdit, AuthoredRejection> {
    let Layout::Script(kind) = layout else {
        return Err(AuthoredRejection::UnsupportedFile);
    };
    if request
        .source_sha256
        .as_deref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(digest))
    {
        return Err(AuthoredRejection::SourceChanged);
    }
    let start = unique_match(source, &request.find)?;
    let end = start + request.find.len();
    let patched = format!("{}{}{}", &source[..start], request.replace, &source[end..]);
    let parses = fallow_extract::parse_bounded(&patched, || {
        fallow_mutation::outline(&patched, kind).is_ok()
    });
    if parses != Some(true) {
        return Err(AuthoredRejection::ParseError);
    }
    let region = (
        u32::try_from(start).map_err(|_| AuthoredRejection::ParseError)?,
        u32::try_from(end).map_err(|_| AuthoredRejection::ParseError)?,
    );
    Ok(AuthoredEdit {
        key: request.key.clone(),
        region,
        replacement: request.replace.clone(),
    })
}

/// The offset of the only match of `find` in `source`. Matches can overlap:
/// `aa` occurs twice in `aaa`, so the second search starts one character
/// after the start of the first match.
/// The byte offset of the only match of `find` in `source`. Two matches
/// count also when they overlap (`aa` occurs twice in `aaa`).
///
/// # Errors
///
/// Returns `NoMatch` without a match, and `MultipleMatches` for an empty
/// `find` or a second match.
pub fn unique_match(source: &str, find: &str) -> Result<usize, AuthoredRejection> {
    if find.is_empty() {
        return Err(AuthoredRejection::MultipleMatches);
    }
    let start = source.find(find).ok_or(AuthoredRejection::NoMatch)?;
    let next = start + source[start..].chars().next().map_or(1, char::len_utf8);
    if source[next..].contains(find) {
        return Err(AuthoredRejection::MultipleMatches);
    }
    Ok(start)
}

/// The outcomes of the files and an outcome for each other request, sorted
/// by key.
pub(super) fn complete(
    requests: &[AuthoredRequest],
    mut outcomes: Vec<AuthoredOutcome>,
    skipped: &[super::SkippedFile],
) -> Vec<AuthoredOutcome> {
    outcomes.extend(unbound(requests, &outcomes, skipped));
    outcomes.sort_by(|left, right| left.key.cmp(&right.key));
    outcomes
}

/// The outcome of each request that no file outcome holds: its file was
/// skipped, or the scope did not select it.
fn unbound(
    requests: &[AuthoredRequest],
    outcomes: &[AuthoredOutcome],
    skipped: &[super::SkippedFile],
) -> Vec<AuthoredOutcome> {
    requests
        .iter()
        .filter(|request| !outcomes.iter().any(|outcome| outcome.key == request.key))
        .map(|request| {
            let skipped = skipped.iter().any(|file| file.path == request.file);
            AuthoredOutcome {
                key: request.key.clone(),
                file: request.file.clone(),
                source_sha256: None,
                result: Err(if skipped {
                    AuthoredRejection::FileSkipped
                } else {
                    AuthoredRejection::OutOfScope
                }),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{AuthoredRejection, unique_match};

    #[test]
    fn an_overlapping_second_match_is_not_unique() {
        assert_eq!(
            unique_match("const s = \"aaa\";", "aa"),
            Err(AuthoredRejection::MultipleMatches)
        );
        assert_eq!(
            unique_match("ab ab", "ab"),
            Err(AuthoredRejection::MultipleMatches)
        );
        assert_eq!(unique_match("é aa é", "aa"), Ok(3));
        assert_eq!(unique_match("abc", "x"), Err(AuthoredRejection::NoMatch));
        assert_eq!(
            unique_match("abc", ""),
            Err(AuthoredRejection::MultipleMatches)
        );
    }
}
