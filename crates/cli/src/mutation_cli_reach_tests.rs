//! The human report line of a run with `--reach-selection` (issue #5533).

use std::collections::BTreeMap;

use fallow_output::{
    MutationCacheOutput, MutationReachSelectionMode, MutationReachSelectionOutput,
    MutationReachViolation,
};

use super::*;

fn reach(dropped: usize, kept: &[(&str, usize)], recorded: usize) -> MutationReachSelectionOutput {
    MutationReachSelectionOutput {
        mode: MutationReachSelectionMode::On,
        disabled: None,
        dropped,
        dropped_files: (0..dropped)
            .map(|index| format!("test/d{index}.test.ts"))
            .collect(),
        kept: kept
            .iter()
            .map(|(reason, count)| ((*reason).to_owned(), *count))
            .collect(),
        recorded,
        violations: Vec::new(),
    }
}

fn text_of(reach: MutationReachSelectionOutput) -> String {
    let mut report = report(
        vec![mutant("m1", "src/a.ts", 1, MutantStatus::Killed)],
        Vec::new(),
    );
    report.cache = Some(MutationCacheOutput {
        hits: 0,
        stored: 1,
        dry_run_hits: 0,
        dry_run_misses: 1,
        dry_run_miss_reasons: BTreeMap::new(),
        dry_run_stored: 1,
        not_keyed: Vec::new(),
        reach_selection: Some(reach),
        test_run: None,
    });
    run_text(&report, &OPTIONS)
}

fn assert_line(reach: MutationReachSelectionOutput, line: &str) {
    let text = text_of(reach);
    assert!(text.contains(&format!("{line}\n")), "{text}");
}

#[test]
fn a_run_that_left_out_files_names_the_check_mode() {
    assert_line(
        reach(12, &[("no-record", 28)], 28),
        "Reach selection: left out the dry run of 12 of 40 test files. Pass --reach-selection check to verify, or off to dry-run each test file.",
    );
}

#[test]
fn a_first_run_says_that_it_wrote_the_record() {
    assert_line(
        reach(0, &[("no-record", 40)], 40),
        "Reach selection: no record yet. This run wrote the record of 40 test files for the next run.",
    );
    assert_line(
        reach(0, &[("no-record", 1)], 1),
        "Reach selection: no record yet. This run wrote the record of 1 test file for the next run.",
    );
    assert_line(
        reach(0, &[("no-record", 40)], 0),
        "Reach selection: no record yet for 40 test files.",
    );
}

#[test]
fn a_run_that_kept_each_file_names_the_largest_reason() {
    assert_line(
        reach(
            0,
            &[
                ("changed-skeleton", 3),
                ("no-record", 2),
                ("environment", 1),
            ],
            3,
        ),
        "Reach selection: kept all 6 test files (changed top-level code or imports: 3, and 3 for other reasons).",
    );
    assert_line(
        reach(0, &[("changed-binding", 40)], 40),
        "Reach selection: kept all 40 test files (changed export or name that the test reads: 40).",
    );
    assert_line(
        reach(0, &[("mutant-in-loaded-code", 1)], 1),
        "Reach selection: kept the 1 test file (mutant in top-level module code: 1).",
    );
}

#[test]
fn a_tie_names_the_reason_that_comes_first_in_the_list() {
    assert_line(
        reach(
            0,
            &[("mutant-in-entered-function", 2), ("changed-skeleton", 2)],
            4,
        ),
        "Reach selection: kept all 4 test files (changed top-level code or imports: 2, and 2 for other reasons).",
    );
    assert_line(
        reach(
            0,
            &[
                ("loads-mutated-declarator", 1),
                ("mutant-in-loaded-code", 1),
            ],
            2,
        ),
        "Reach selection: kept all 2 test files (mutant in top-level module code: 1, and 1 for other reasons).",
    );
}

#[test]
fn each_reason_has_plain_words_and_an_unknown_reason_prints_its_code() {
    let phrases = [
        ("environment", "changed environment"),
        ("runner-config-changed", "changed runner config"),
        ("new-reach-file", "test now loads a new file"),
        ("unknown-loaded-file", "loaded file not in the record"),
        (
            "changed-file-without-probes",
            "changed JSON, component or unparsed file",
        ),
        (
            "changed-entered-function",
            "changed function that the file ran",
        ),
        (
            "loads-mutated-declarator",
            "kept as the covering test of a mutated variable",
        ),
        (
            "mutant-in-entered-function",
            "mutant in a function that the file ran",
        ),
        (
            "mutant-in-file-without-probes",
            "mutant in a JSON, component or unparsed file",
        ),
        ("some-new-reason", "some-new-reason"),
    ];
    for (code, phrase) in phrases {
        assert_line(
            reach(0, &[(code, 5)], 5),
            &format!("Reach selection: kept all 5 test files ({phrase}: 5)."),
        );
    }
}

#[test]
fn a_dry_run_with_no_test_file_to_select_from_prints_no_line() {
    let text = text_of(reach(0, &[], 0));
    assert!(!text.contains("Reach selection"), "{text}");
}

#[test]
fn the_disabled_and_check_lines_keep_their_text() {
    let mut disabled = reach(0, &[], 0);
    disabled.disabled = Some("runner-shares-modules".to_owned());
    assert_line(
        disabled,
        "Reach selection: off for this run, because the test workers keep the modules of one test file for the next one.",
    );
    let mut check = reach(3, &[("no-record", 7)], 7);
    check.mode = MutationReachSelectionMode::Check;
    assert_line(
        check.clone(),
        "Reach selection check: no dropped test file covers a mutant (3 of 10 test files dropped).",
    );
    check.violations = vec![MutationReachViolation {
        mutant_id: "m1".to_owned(),
        test_file: "test/d0.test.ts".to_owned(),
    }];
    assert_line(
        check,
        "Reach selection check: 1 wrong drop, for example test/d0.test.ts covers mutant m1.",
    );
}

#[test]
fn a_check_run_that_dropped_no_file_keeps_the_check_line() {
    let mut check = reach(0, &[("no-record", 7)], 7);
    check.mode = MutationReachSelectionMode::Check;
    assert_line(
        check,
        "Reach selection check: no dropped test file covers a mutant (0 of 7 test files dropped).",
    );
}

#[test]
fn a_missing_record_that_is_not_the_largest_reason_is_one_of_the_other_reasons() {
    assert_line(
        reach(0, &[("no-record", 2), ("changed-skeleton", 5)], 2),
        "Reach selection: kept all 7 test files (changed top-level code or imports: 5, and 2 for other reasons).",
    );
}
