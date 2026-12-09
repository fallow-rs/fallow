//! Claim validation (`fallow mutation claims`).
//!
//! A claim document names, for each defect claim, a test, a control and a
//! quoted authority. The validation decides only facts that a run shows: the
//! test fails with an assertion on the current code, passes on the control,
//! gives the same failure on a separate checkout of the current code (the
//! placebo), and the quoted text starts on the cited line. It never judges
//! whether the authority is right.

use fallow_output::{
    MutationClaimControl, MutationClaimInput, MutationClaimRunOutcome, MutationClaimSide,
    MutationClaimVerdict, MutationClaimsInput,
};
use rustc_hash::FxHashSet;

use super::authored::normalize_source;
use super::protocol::{DryRunResult, TestStatus};
use crate::ProgrammaticError;

/// The largest claim document that a run reads.
pub const MAX_CLAIMS_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// The runs of the test on each side of a claim. Three runs show a result
/// that changes from one run to the next.
pub const RUNS_PER_SIDE: usize = 3;

/// The control of a checked claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimControl {
    /// The code of a git ref.
    Ref(String),
    /// The current code with the patch at this root-relative path.
    Patch(String),
}

/// A claim of a checked document, with root-relative paths in forward
/// slashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub id: String,
    pub test_file: String,
    pub test_id: String,
    pub authority_file: String,
    pub authority_line: u32,
    pub authority_text: String,
    pub control: ClaimControl,
}

pub fn claims_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_CLAIMS_INVALID")
        .with_context("mutation.claims")
}

fn path_field(id: &str, field: &str, value: &str) -> Result<String, ProgrammaticError> {
    normalize_source(value).ok_or_else(|| {
        claims_error(format!(
            "claim `{id}`: `{field}` must be a path inside the project root, got `{value}`"
        ))
    })
}

fn check_claim(claim: MutationClaimInput) -> Result<Claim, ProgrammaticError> {
    let id = claim.id;
    if id.trim().is_empty() {
        return Err(claims_error("a claim has an empty `id`"));
    }
    if claim.test.id.trim().is_empty() {
        return Err(claims_error(format!("claim `{id}`: `test.id` is empty")));
    }
    if claim.authority.line == 0 {
        return Err(claims_error(format!(
            "claim `{id}`: `authority.line` is 1-based and must be at least 1"
        )));
    }
    if claim.authority.text.trim().is_empty() {
        return Err(claims_error(format!(
            "claim `{id}`: `authority.text` is empty"
        )));
    }
    let control = match claim.control {
        MutationClaimControl::Ref(git_ref) => {
            if git_ref.trim().is_empty() || git_ref.starts_with('-') {
                return Err(claims_error(format!(
                    "claim `{id}`: `control.ref` must be a non-empty ref that does not start with `-`"
                )));
            }
            ClaimControl::Ref(git_ref)
        }
        MutationClaimControl::Patch(patch) => {
            ClaimControl::Patch(path_field(&id, "control.patch", &patch)?)
        }
    };
    Ok(Claim {
        test_file: path_field(&id, "test.file", &claim.test.file)?,
        test_id: claim.test.id,
        authority_file: path_field(&id, "authority.file", &claim.authority.file)?,
        authority_line: claim.authority.line,
        authority_text: claim.authority.text,
        control,
        id,
    })
}

/// Parses and checks a claim document. The claims come back sorted by id,
/// so the order of the document does not change the report.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_CLAIMS_INVALID` (exit 2) for a document that is
/// too large, is not valid JSON of the schema, has no claim, repeats an id,
/// or has a field that breaks a rule.
pub fn parse_claims(bytes: &[u8]) -> Result<Vec<Claim>, ProgrammaticError> {
    if bytes.len() > MAX_CLAIMS_INPUT_BYTES {
        return Err(claims_error(format!(
            "the claim document is larger than {MAX_CLAIMS_INPUT_BYTES} bytes"
        )));
    }
    let document: MutationClaimsInput = serde_json::from_slice(bytes)
        .map_err(|error| claims_error(format!("the claim document is invalid: {error}")))?;
    if document.claims.is_empty() {
        return Err(claims_error("the claim document has no claims"));
    }
    let mut seen = FxHashSet::default();
    let mut claims = Vec::with_capacity(document.claims.len());
    for claim in document.claims {
        if !seen.insert(claim.id.clone()) {
            return Err(claims_error(format!(
                "the claim id `{}` occurs more than one time",
                claim.id
            )));
        }
        claims.push(check_claim(claim)?);
    }
    claims.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(claims)
}

/// True when `text` starts on the 1-based `line` of `content`. Line ends
/// compare as `\n`, and a byte order mark at the start of the file does not
/// count.
pub fn authority_matches(content: &str, line: u32, text: &str) -> bool {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let content = content.replace("\r\n", "\n");
    let text = text.replace("\r\n", "\n");
    let Some(index) = usize::try_from(line)
        .ok()
        .and_then(|line| line.checked_sub(1))
    else {
        return false;
    };
    let Some(start) = (if index == 0 {
        Some(0)
    } else {
        content
            .match_indices('\n')
            .nth(index - 1)
            .map(|(offset, _)| offset + 1)
    }) else {
        return false;
    };
    let line_end = content[start..]
        .find('\n')
        .map_or(content.len(), |end| start + end);
    (start..=line_end)
        .filter(|offset| content.is_char_boundary(*offset))
        .any(|offset| content[offset..].starts_with(&text))
}

/// The outcome of the test `test_id` in one dry run of its test file.
pub fn run_outcome(result: &DryRunResult, test_id: &str) -> MutationClaimRunOutcome {
    let Some(test) = result.tests.iter().find(|test| test.test_id == test_id) else {
        return MutationClaimRunOutcome::Missing;
    };
    if result.duplicate_test_ids.iter().any(|id| id == test_id) {
        return MutationClaimRunOutcome::Missing;
    }
    match test.status {
        TestStatus::Pass => MutationClaimRunOutcome::Pass,
        TestStatus::Skip | TestStatus::Todo => MutationClaimRunOutcome::Missing,
        TestStatus::Fail => match test.failure_kind.as_deref() {
            Some("assertion") => MutationClaimRunOutcome::Assertion,
            Some("timeout") => MutationClaimRunOutcome::Timeout,
            _ => MutationClaimRunOutcome::Error,
        },
    }
}

/// The runs of one side with their counts.
pub fn side(runs: Vec<MutationClaimRunOutcome>) -> MutationClaimSide {
    let passes = runs
        .iter()
        .filter(|run| **run == MutationClaimRunOutcome::Pass)
        .count();
    let assertion_failures = runs
        .iter()
        .filter(|run| **run == MutationClaimRunOutcome::Assertion)
        .count();
    MutationClaimSide {
        error_failures: runs.len() - passes - assertion_failures,
        passes,
        assertion_failures,
        runs,
    }
}

fn all_pass(side: &MutationClaimSide) -> bool {
    side.passes == side.runs.len()
}

fn all_assertion(side: &MutationClaimSide) -> bool {
    side.assertion_failures == side.runs.len()
}

/// The verdict that the runs of the current code decide alone, before any
/// other run: a failure that is not an assertion, a pass in each run, or a
/// mix of passes and assertion failures.
pub fn current_verdict(current: &MutationClaimSide) -> Option<MutationClaimVerdict> {
    if current.error_failures > 0 {
        Some(MutationClaimVerdict::ErrorNotAssertion)
    } else if all_pass(current) {
        Some(MutationClaimVerdict::PassesOnCurrent)
    } else if !all_assertion(current) {
        Some(MutationClaimVerdict::Unstable)
    } else {
        None
    }
}

/// The verdict of the control runs, after the current runs failed with an
/// assertion each time.
pub fn control_verdict(control: &MutationClaimSide) -> Option<MutationClaimVerdict> {
    if all_pass(control) {
        None
    } else if control.passes == 0 {
        Some(MutationClaimVerdict::FailsOnControl)
    } else {
        Some(MutationClaimVerdict::Unstable)
    }
}

/// The verdict after the current and the control runs gave no verdict.
pub fn final_verdict(authority_found: bool, placebo: &MutationClaimSide) -> MutationClaimVerdict {
    if !authority_found {
        MutationClaimVerdict::StaleAuthority
    } else if !all_assertion(placebo) {
        MutationClaimVerdict::PlaceboFlip
    } else {
        MutationClaimVerdict::Confirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::protocol::DryTest;
    use MutationClaimRunOutcome::{Assertion, Error, Missing, Pass, Timeout};

    fn doc(claims: &str) -> Vec<u8> {
        format!(r#"{{"schema_version":"1","claims":[{claims}]}}"#).into_bytes()
    }

    fn claim(id: &str, control: &str) -> String {
        format!(
            r#"{{"id":"{id}","test":{{"file":"test/a.test.mjs","id":"a > b"}},"authority":{{"file":"docs/spec.md","line":2,"text":"must be symmetric"}},"control":{control}}}"#
        )
    }

    fn code(error: &ProgrammaticError) -> Option<&str> {
        error.code.as_deref()
    }

    #[test]
    fn a_document_sorts_its_claims_by_id() {
        let bytes = doc(&format!(
            "{},{}",
            claim("b", r#"{"ref":"main"}"#),
            claim("a", r#"{"patch":"./fix.patch"}"#)
        ));
        let claims = parse_claims(&bytes).expect("valid");
        assert_eq!(claims[0].id, "a");
        assert_eq!(
            claims[0].control,
            ClaimControl::Patch("fix.patch".to_owned())
        );
        assert_eq!(claims[1].control, ClaimControl::Ref("main".to_owned()));
        assert_eq!(claims[1].test_file, "test/a.test.mjs");
    }

    #[test]
    fn invalid_documents_exit_2_with_the_claims_code() {
        let cases = [
            doc(&claim("a", r#"{"ref":"main","patch":"p"}"#)),
            doc(&claim("a", "{}")),
            doc(&claim("a", r#"{"ref":"--output=x"}"#)),
            doc(&claim("a", r#"{"patch":"../outside.patch"}"#)),
            doc(&format!(
                "{},{}",
                claim("a", r#"{"ref":"m"}"#),
                claim("a", r#"{"ref":"m"}"#)
            )),
            doc(""),
            doc(&claim("a", r#"{"ref":"m"}"#).replace(r#""line":2"#, r#""line":0"#)),
            doc(&claim("a", r#"{"ref":"m"}"#).replace("\"id\":\"a\"", "\"id\":\"a\",\"x\":1")),
            br#"{"schema_version":"2","claims":[]}"#.to_vec(),
        ];
        for bytes in cases {
            let error = parse_claims(&bytes).expect_err("invalid");
            assert_eq!(code(&error), Some("FALLOW_MUTATION_CLAIMS_INVALID"));
            assert_eq!(error.exit_code, 2);
        }
    }

    #[test]
    fn the_authority_text_must_start_on_the_cited_line() {
        let content = "\u{feff}# Spec\r\nThe ratio must be symmetric\r\nfor two colors.\n";
        assert!(authority_matches(content, 2, "must be symmetric"));
        assert!(authority_matches(
            content,
            2,
            "must be symmetric\nfor two colors."
        ));
        assert!(authority_matches(
            content,
            2,
            "must be symmetric\r\nfor two"
        ));
        assert!(!authority_matches(content, 1, "must be symmetric"));
        assert!(!authority_matches(content, 3, "must be symmetric"));
        assert!(!authority_matches(content, 9, "for"));
        assert!(!authority_matches(content, 0, "Spec"));
        assert!(authority_matches(content, 1, "# Spec"));
        assert!(
            authority_matches("aaa\nb", 1, "aa\nb"),
            "an overlapping start counts"
        );
        assert!(authority_matches("é ratio\n", 1, "ratio"));
    }

    fn dry(tests: &[(&str, TestStatus, Option<&str>)], duplicates: &[&str]) -> DryRunResult {
        DryRunResult {
            tests: tests
                .iter()
                .map(|(id, status, kind)| DryTest {
                    test_id: (*id).to_owned(),
                    file: "t.mjs".to_owned(),
                    duration_ms: None,
                    status: *status,
                    failure_kind: kind.map(str::to_owned),
                    message: None,
                    index: None,
                })
                .collect(),
            hits: std::collections::BTreeMap::default(),
            static_hits: Vec::new(),
            file_hits: None,
            unhandled_errors: Vec::new(),
            unloaded_paths: Vec::new(),
            file_setup_ms: std::collections::BTreeMap::default(),
            duplicate_test_ids: duplicates.iter().map(|id| (*id).to_owned()).collect(),
            incomplete_files: Vec::new(),
        }
    }

    #[test]
    fn a_dry_run_gives_the_outcome_of_the_named_test() {
        let result = dry(
            &[
                ("pass", TestStatus::Pass, None),
                ("assert", TestStatus::Fail, Some("assertion")),
                ("throw", TestStatus::Fail, Some("error")),
                ("slow", TestStatus::Fail, Some("timeout")),
                ("old", TestStatus::Fail, None),
                ("skip", TestStatus::Skip, None),
                ("twin", TestStatus::Fail, Some("assertion")),
            ],
            &["twin"],
        );
        let outcomes: Vec<_> = [
            "pass", "assert", "throw", "slow", "old", "skip", "twin", "gone",
        ]
        .iter()
        .map(|id| run_outcome(&result, id))
        .collect();
        assert_eq!(
            outcomes,
            [
                Pass, Assertion, Error, Timeout, Error, Missing, Missing, Missing
            ]
        );
    }

    #[test]
    fn the_verdict_rules_apply_in_order() {
        let fail = side(vec![Assertion; 3]);
        let pass = side(vec![Pass; 3]);
        assert_eq!(
            current_verdict(&side(vec![Assertion, Error, Assertion])),
            Some(MutationClaimVerdict::ErrorNotAssertion)
        );
        assert_eq!(
            current_verdict(&side(vec![Missing, Pass, Pass])),
            Some(MutationClaimVerdict::ErrorNotAssertion)
        );
        assert_eq!(
            current_verdict(&pass),
            Some(MutationClaimVerdict::PassesOnCurrent)
        );
        assert_eq!(
            current_verdict(&side(vec![Assertion, Pass, Assertion])),
            Some(MutationClaimVerdict::Unstable)
        );
        assert_eq!(current_verdict(&fail), None);
        assert_eq!(control_verdict(&pass), None);
        assert_eq!(
            control_verdict(&side(vec![Pass, Assertion, Pass])),
            Some(MutationClaimVerdict::Unstable)
        );
        assert_eq!(
            control_verdict(&fail),
            Some(MutationClaimVerdict::FailsOnControl)
        );
        assert_eq!(
            control_verdict(&side(vec![Error; 3])),
            Some(MutationClaimVerdict::FailsOnControl)
        );
        assert_eq!(
            final_verdict(false, &fail),
            MutationClaimVerdict::StaleAuthority
        );
        assert_eq!(
            final_verdict(true, &side(vec![Assertion, Pass, Assertion])),
            MutationClaimVerdict::PlaceboFlip
        );
        assert_eq!(final_verdict(true, &fail), MutationClaimVerdict::Confirmed);
    }

    #[test]
    fn a_side_counts_its_runs() {
        let counted = side(vec![Pass, Assertion, Timeout]);
        assert_eq!(
            (
                counted.passes,
                counted.assertion_failures,
                counted.error_failures
            ),
            (1, 1, 1)
        );
    }
}
