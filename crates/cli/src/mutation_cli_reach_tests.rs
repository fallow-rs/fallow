//! `--reach-selection` and `mutation.reachSelection`: the resolved mode and
//! its source, and the report line (issue #5533).

use std::collections::BTreeMap;

use clap::Parser;
use fallow_api::mutation::{ReachSelectionMode, ReachSelectionSource};
use fallow_config::MutationReachSelection;
use fallow_output::{
    MutationCacheOutput, MutationReachSelectionMode, MutationReachSelectionOutput,
    MutationReachSelectionSource, MutationReachViolation,
};

use super::*;

#[derive(Parser)]
struct Command {
    #[command(flatten)]
    args: MutationArgs,
}

fn args(flags: &[&str]) -> MutationArgs {
    Command::try_parse_from(std::iter::once("mutation").chain(flags.iter().copied()))
        .expect("the flags parse")
        .args
}

fn resolve(
    flags: &[&str],
    configured: Option<MutationReachSelection>,
    no_cache: bool,
) -> Result<(ReachSelectionMode, ReachSelectionSource), ProgrammaticError> {
    let config = MutationConfig {
        reach_selection: configured,
        ..MutationConfig::default()
    };
    let mut input = input(Path::new("/project"), args(flags), config);
    input.no_cache = no_cache;
    run_options(&input).map(|options| (options.reach_selection, options.reach_selection_source))
}

#[test]
fn unset_gives_the_default_mode() {
    assert_eq!(
        resolve(&[], None, false).unwrap(),
        (
            fallow_api::mutation::DEFAULT_REACH_SELECTION,
            ReachSelectionSource::Default
        )
    );
    assert_eq!(
        fallow_api::mutation::DEFAULT_REACH_SELECTION,
        ReachSelectionMode::Off,
        "the default stays off until the corpus and the rule meet the conditions of issue #5533"
    );
}

#[test]
fn off_by_flag_or_by_config_turns_it_off() {
    assert_eq!(
        resolve(&["--reach-selection", "off"], None, false).unwrap(),
        (ReachSelectionMode::Off, ReachSelectionSource::Flag)
    );
    assert_eq!(
        resolve(&[], Some(MutationReachSelection::Off), false).unwrap(),
        (ReachSelectionMode::Off, ReachSelectionSource::Config)
    );
}

#[test]
fn the_flag_wins_over_the_config_key() {
    assert_eq!(
        resolve(
            &["--reach-selection", "off"],
            Some(MutationReachSelection::Check),
            false
        )
        .unwrap(),
        (ReachSelectionMode::Off, ReachSelectionSource::Flag)
    );
    assert_eq!(
        resolve(
            &["--reach-selection", "check"],
            Some(MutationReachSelection::Off),
            false
        )
        .unwrap(),
        (ReachSelectionMode::Check, ReachSelectionSource::Flag)
    );
    assert_eq!(
        resolve(&[], Some(MutationReachSelection::On), false).unwrap(),
        (ReachSelectionMode::On, ReachSelectionSource::Config)
    );
}

#[test]
fn unset_with_no_cache_is_off_and_an_explicit_mode_with_no_cache_is_an_error() {
    assert_eq!(
        resolve(&[], None, true).unwrap(),
        (ReachSelectionMode::Off, ReachSelectionSource::Default),
        "--no-cache turns the default off"
    );
    assert_eq!(
        resolve(&[], Some(MutationReachSelection::On), true).unwrap(),
        (ReachSelectionMode::Off, ReachSelectionSource::Config),
        "--no-cache turns the config key off"
    );
    for mode in ["on", "check"] {
        let error = resolve(&["--reach-selection", mode], None, true).unwrap_err();
        assert!(error.message.contains("--no-cache"), "{}", error.message);
    }
}

fn reach(dropped: usize, kept: &[(&str, usize)], recorded: usize) -> MutationReachSelectionOutput {
    MutationReachSelectionOutput {
        mode: MutationReachSelectionMode::On,
        source: MutationReachSelectionSource::Flag,
        disabled: None,
        dropped,
        dropped_files: (0..dropped)
            .map(|index| format!("test/d{index}.test.ts"))
            .collect(),
        kept: kept
            .iter()
            .map(|(reason, count)| ((*reason).to_owned(), *count))
            .collect(),
        kept_by: Vec::new(),
        kept_by_omitted: 0,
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

#[test]
fn a_run_that_kept_each_file_names_the_top_cause() {
    let mut kept = reach(0, &[("changed-binding", 300), ("no-record", 60)], 0);
    kept.kept_by = vec![
        fallow_output::MutationKeptByOutput {
            reason: "changed-binding".to_owned(),
            file: "src/m.ts".to_owned(),
            name: Some("x".to_owned()),
            via: Some("src/lazy.ts".to_owned()),
            rule: None,
            mutant_id: None,
            count: 249,
        },
        fallow_output::MutationKeptByOutput {
            reason: "changed-binding".to_owned(),
            file: "src/n.ts".to_owned(),
            name: Some("y".to_owned()),
            via: Some("src/n.ts".to_owned()),
            rule: None,
            mutant_id: None,
            count: 51,
        },
    ];
    assert_line(
        kept,
        "Reach selection: kept all 360 test files (changed export or name that the test reads: 300, and 60 for other reasons). Top cause: changed-binding: src/m.ts x via src/lazy.ts (249 test files). Pass --format json to see each cause in kept_by.",
    );
}

#[test]
fn the_top_cause_names_a_rule_and_a_mutant() {
    let mut kept = reach(0, &[("changed-binding", 2)], 0);
    kept.kept_by = vec![fallow_output::MutationKeptByOutput {
        reason: "changed-binding".to_owned(),
        file: "src/a.ts".to_owned(),
        name: Some("then".to_owned()),
        via: None,
        rule: Some("then-export".to_owned()),
        mutant_id: None,
        count: 1,
    }];
    assert_line(
        kept,
        "Reach selection: kept all 2 test files (changed export or name that the test reads: 2). Top cause: changed-binding: src/a.ts then by rule then-export (1 test file). Pass --format json to see each cause in kept_by.",
    );
    let mut kept = reach(0, &[("loads-mutated-declarator", 1)], 0);
    kept.kept_by = vec![fallow_output::MutationKeptByOutput {
        reason: "loads-mutated-declarator".to_owned(),
        file: "src/a.ts".to_owned(),
        name: None,
        via: None,
        rule: None,
        mutant_id: Some("m-1".to_owned()),
        count: 1,
    }];
    assert_line(
        kept,
        "Reach selection: kept the 1 test file (kept as the covering test of a mutated variable: 1). Top cause: loads-mutated-declarator: src/a.ts mutant m-1 (1 test file). Pass --format json to see each cause in kept_by.",
    );
}

fn with_source(
    mut reach: MutationReachSelectionOutput,
    source: MutationReachSelectionSource,
) -> MutationReachSelectionOutput {
    reach.source = source;
    reach
}

fn assert_text(text: &str, line: &str) {
    assert!(text.contains(&format!("{line}\n")), "{text}");
}

#[test]
fn the_default_mode_prints_no_line_when_the_workers_share_modules() {
    let shares = || {
        let mut reach = reach(0, &[], 0);
        reach.disabled = Some("runner-shares-modules".to_owned());
        reach
    };
    let text = text_of(with_source(shares(), MutationReachSelectionSource::Default));
    assert!(!text.contains("Reach selection"), "{text}");
    for source in [
        MutationReachSelectionSource::Flag,
        MutationReachSelectionSource::Config,
    ] {
        assert_text(
            &text_of(with_source(shares(), source)),
            "Reach selection: off for this run, because the test workers keep the modules of one test file for the next one.",
        );
    }
}

#[test]
fn an_explicit_mode_with_a_kill_matrix_target_prints_why_it_is_off() {
    assert_text(
        &text_of(with_source(
            {
                let mut reach = reach(0, &[], 0);
                reach.disabled = Some("kill-matrix-targets".to_owned());
                reach
            },
            MutationReachSelectionSource::Flag,
        )),
        "Reach selection: off for this run, because a kill matrix target needs the dry run of its file.",
    );
}
