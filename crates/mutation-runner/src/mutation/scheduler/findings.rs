//! The findings and messages that the scheduler builds for a mutant or a run.

use super::{ScheduleFinding, ScheduledMutant};

/// The finding of a mutant that the dry run hit, while the static map reaches
/// no test of its file.
pub(super) fn static_map_miss_finding(mutant: &ScheduledMutant) -> ScheduleFinding {
    ScheduleFinding {
        code: "static-map-miss",
        message: format!(
            "the dry run hit this mutant in `{}`, but the static map reaches no test of that file; the module graph misses a test that loads it",
            mutant.file
        ),
        mutant_id: Some(mutant.id.clone()),
        stderr_tail: None,
    }
}

/// The longest test name that [`lost_kill_message`] shows.
const MAX_TEST_NAME_CHARS: usize = 60;
const ELLIPSIS: &str = "...";

/// The message for a mutant whose killing test does not pass any more, and
/// that has no other covering test. It gives the count and the first
/// test only: `baseline_failures` holds the full list. The message leaves out
/// the mutant id because the finding carries it.
pub(super) fn lost_kill_message(dropped: &[String]) -> String {
    let first = dropped.first().map_or_else(String::new, |name| {
        if name.chars().count() <= MAX_TEST_NAME_CHARS {
            return name.clone();
        }
        let kept: String = name
            .chars()
            .take(MAX_TEST_NAME_CHARS - ELLIPSIS.len())
            .collect();
        format!("{kept}{ELLIPSIS}")
    });
    let tests = if dropped.len() == 1 {
        format!("1 test: {first}")
    } else {
        format!("{} tests, first: {first}", dropped.len())
    };
    format!(
        "a test killed the mutant, and no covering test passes with no active mutant any more ({tests})"
    )
}

/// The finding for static test files that the runner does not list. Their
/// tests never run, so a mutant that only they reach stays `no_coverage`.
pub(super) fn undiscovered_finding(files: &[String]) -> Option<ScheduleFinding> {
    (!files.is_empty()).then(|| ScheduleFinding {
        code: "test-files-not-discovered",
        message: {
            let (noun, pronoun) = if files.len() == 1 {
                ("file", "it")
            } else {
                ("files", "they")
            };
            format!(
                "the runner does not list {} static test {noun}, so {pronoun} did not run: {}",
                files.len(),
                files.join(", ")
            )
        },
        mutant_id: None,
        stderr_tail: None,
    })
}
