//! The verdict rules of `fallow mutation verify-tests`. A test detects the
//! production change when it passes on the head code and fails with an
//! assertion on the base code.

use fallow_output::{
    MutationClaimRunOutcome, MutationClaimSide, MutationVerifyTestFile,
    MutationVerifyTestFileStatus, MutationVerifyTestVerdict, MutationVerifyTestsSummary,
};

use crate::ProgrammaticError;

/// The error of an invalid `--base` or of a project that git cannot read.
pub fn verify_tests_error(message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, 2)
        .with_code("FALLOW_MUTATION_VERIFY_TESTS_INVALID")
        .with_context("mutation.verify-tests")
}

fn count(side: &MutationClaimSide, outcome: MutationClaimRunOutcome) -> usize {
    side.runs.iter().filter(|run| **run == outcome).count()
}

/// The verdict of a side that is not all passes or all assertion
/// failures. A timeout comes before an error, and an error before a mix of
/// passes and assertion failures.
fn mixed_verdict(side: &MutationClaimSide) -> MutationVerifyTestVerdict {
    if count(side, MutationClaimRunOutcome::Timeout) > 0 {
        MutationVerifyTestVerdict::Timeout
    } else if side.error_failures > 0 {
        MutationVerifyTestVerdict::SetupOrImportError
    } else {
        MutationVerifyTestVerdict::Flaky
    }
}

/// The verdict that the head runs give, or `None` when each head run passes
/// and the base runs decide.
pub fn head_verdict(head: &MutationClaimSide) -> Option<MutationVerifyTestVerdict> {
    if head.passes == head.runs.len() {
        None
    } else if head.assertion_failures == head.runs.len() {
        Some(MutationVerifyTestVerdict::FailsOnHead)
    } else {
        Some(mixed_verdict(head))
    }
}

/// The verdict of a test that passes on each head run.
pub fn base_verdict(base: &MutationClaimSide) -> MutationVerifyTestVerdict {
    if base.assertion_failures == base.runs.len() {
        MutationVerifyTestVerdict::FailToPass
    } else if base.passes == base.runs.len() {
        MutationVerifyTestVerdict::PassesOnBase
    } else {
        mixed_verdict(base)
    }
}

/// The counts of `files` and the gate result.
pub fn summarize(
    files: &[MutationVerifyTestFile],
    production_changed: bool,
) -> MutationVerifyTestsSummary {
    let mut summary = MutationVerifyTestsSummary {
        test_files: files.len(),
        ..MutationVerifyTestsSummary::default()
    };
    let mut head_green = true;
    for file in files {
        if file.status == MutationVerifyTestFileStatus::NoTests {
            head_green = false;
        }
        for test in &file.tests {
            summary.tests += 1;
            if test.head.passes != test.head.runs.len() {
                head_green = false;
            }
            let slot = match test.verdict {
                MutationVerifyTestVerdict::FailToPass => &mut summary.fail_to_pass,
                MutationVerifyTestVerdict::PassesOnBase => &mut summary.passes_on_base,
                MutationVerifyTestVerdict::FailsOnHead => &mut summary.fails_on_head,
                MutationVerifyTestVerdict::SetupOrImportError => &mut summary.setup_or_import_error,
                MutationVerifyTestVerdict::Timeout => &mut summary.timeout,
                MutationVerifyTestVerdict::Flaky => &mut summary.flaky,
            };
            *slot += 1;
        }
    }
    summary.passed =
        files.is_empty() || (head_green && (summary.fail_to_pass > 0 || !production_changed));
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutation::claims::side;
    use MutationClaimRunOutcome::{Assertion, Error, Missing, Pass, Timeout};
    use MutationVerifyTestVerdict as V;
    use fallow_output::MutationVerifyTestResult;

    #[test]
    fn the_head_runs_decide_unless_each_one_passes() {
        assert_eq!(head_verdict(&side(vec![Pass; 3])), None);
        assert_eq!(
            head_verdict(&side(vec![Assertion; 3])),
            Some(V::FailsOnHead)
        );
        assert_eq!(
            head_verdict(&side(vec![Pass, Assertion, Pass])),
            Some(V::Flaky)
        );
        assert_eq!(
            head_verdict(&side(vec![Pass, Error, Timeout])),
            Some(V::Timeout)
        );
        assert_eq!(
            head_verdict(&side(vec![Missing, Pass, Pass])),
            Some(V::SetupOrImportError)
        );
        assert_eq!(
            head_verdict(&side(vec![Assertion, Error, Assertion])),
            Some(V::SetupOrImportError)
        );
    }

    #[test]
    fn only_assertion_failures_on_base_are_fail_to_pass() {
        assert_eq!(base_verdict(&side(vec![Assertion; 3])), V::FailToPass);
        assert_eq!(base_verdict(&side(vec![Pass; 3])), V::PassesOnBase);
        assert_eq!(base_verdict(&side(vec![Error; 3])), V::SetupOrImportError);
        assert_eq!(base_verdict(&side(vec![Missing; 3])), V::SetupOrImportError);
        assert_eq!(base_verdict(&side(vec![Timeout; 3])), V::Timeout);
        assert_eq!(
            base_verdict(&side(vec![Assertion, Pass, Assertion])),
            V::Flaky
        );
        assert_eq!(
            base_verdict(&side(vec![Assertion, Error, Assertion])),
            V::SetupOrImportError
        );
    }

    fn file(
        status: MutationVerifyTestFileStatus,
        tests: &[(V, &[MutationClaimRunOutcome])],
    ) -> MutationVerifyTestFile {
        MutationVerifyTestFile {
            file: "test/a.test.mjs".to_owned(),
            status,
            tests: tests
                .iter()
                .map(|(verdict, head)| MutationVerifyTestResult {
                    test_id: "a".to_owned(),
                    verdict: *verdict,
                    head: side(head.to_vec()),
                    base: None,
                })
                .collect(),
            head_runs: Vec::new(),
        }
    }

    #[test]
    fn the_gate_needs_a_green_head_and_one_fail_to_pass_test() {
        use MutationVerifyTestFileStatus::{NoTests, Ran};
        let green: &[MutationClaimRunOutcome] = &[Pass; 3];
        let red: &[MutationClaimRunOutcome] = &[Assertion; 3];
        let flip = file(Ran, &[(V::FailToPass, green), (V::PassesOnBase, green)]);
        let summary = summarize(std::slice::from_ref(&flip), true);
        assert!(summary.passed);
        assert_eq!(
            (summary.tests, summary.fail_to_pass, summary.passes_on_base),
            (2, 1, 1)
        );
        assert!(!summarize(&[file(Ran, &[(V::PassesOnBase, green)])], true).passed);
        assert!(
            !summarize(&[flip.clone(), file(Ran, &[(V::FailsOnHead, red)])], true).passed,
            "a test that fails on the head code fails the gate"
        );
        assert!(
            !summarize(&[flip.clone(), file(NoTests, &[])], true).passed,
            "a test file that reports no test fails the gate"
        );
        assert!(
            summarize(&[flip, file(Ran, &[(V::SetupOrImportError, green)])], true).passed,
            "a test that does not load on the base code does not fail the gate"
        );
        assert!(summarize(&[], true).passed);
        assert!(summarize(&[file(Ran, &[(V::PassesOnBase, green)])], false).passed);
        assert!(
            !summarize(&[file(Ran, &[(V::FailsOnHead, red)])], false).passed,
            "a test-only change still needs a green head"
        );
    }
}
