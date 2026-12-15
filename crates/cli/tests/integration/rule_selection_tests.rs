//! `--only-rules` reports the same as the boolean issue-type flag that it
//! replaces. Version 4 removes the flags, so a script that moves to the rule
//! list must keep its report.

use fallow_types::issue_meta::{DEAD_CODE_FILTER_FLAGS, ISSUE_KIND_META};

use crate::common::{parse_json, run_fallow, strip_volatile_fields};

fn report(subcommand: &str, fixture: &str, args: &[&str]) -> (i32, serde_json::Value) {
    let mut args = args.to_vec();
    args.extend(["--format", "json", "--quiet"]);
    let output = run_fallow(subcommand, fixture, &args);
    let mut json = parse_json(&output);
    strip_volatile_fields(&mut json);
    (output.code, json)
}

/// The architecture filters belong to `fallow architecture --only-rules`.
fn is_architecture(flag: &str) -> bool {
    ISSUE_KIND_META
        .iter()
        .any(|meta| meta.filter_flag == Some(flag) && meta.architecture_flag().is_some())
}

#[test]
fn each_dead_code_flag_and_its_report_codes_give_the_same_report() {
    for flag in DEAD_CODE_FILTER_FLAGS.iter().copied() {
        if is_architecture(flag) {
            continue;
        }
        let codes: Vec<&str> = ISSUE_KIND_META
            .iter()
            .filter(|meta| meta.filter_flag == Some(flag))
            .map(|meta| meta.code)
            .collect();
        let list = codes.join(",");
        let old = report("dead-code", "basic-project", &[flag]);
        let new = report("dead-code", "basic-project", &["--only-rules", &list]);
        assert_eq!(old, new, "{flag} and --only-rules {list}");
    }
}

#[test]
fn dependency_groups_give_the_report_of_the_unused_deps_flag() {
    let old = report("dead-code", "basic-project", &["--unused-deps"]);
    let new = report(
        "dead-code",
        "basic-project",
        &["--only-rules", "unused-deps,misplaced-deps"],
    );
    assert_eq!(old, new);
    let (_, json) = new;
    assert!(
        json["unused_dependencies"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "the fixture must have a finding for the comparison to mean something"
    );
}

#[test]
fn each_architecture_flag_and_its_rule_name_give_the_same_report() {
    for (flag, name) in [
        ("--cycles", "cycles"),
        ("--boundaries", "boundaries"),
        ("--policy", "policy-violation"),
    ] {
        let old = report("architecture", "boundary-bulletproof", &[flag]);
        let new = report(
            "architecture",
            "boundary-bulletproof",
            &["--only-rules", name],
        );
        assert_eq!(old, new, "{flag} and --only-rules {name}");
    }
}

#[test]
fn skip_rules_drops_only_the_listed_codes() {
    let (_, all) = report(
        "dead-code",
        "basic-project",
        &["--only-rules", "unused-file,unused-export,unused-type"],
    );
    let (_, skipped) = report(
        "dead-code",
        "basic-project",
        &["--skip-rules", "unused-export"],
    );
    assert_eq!(skipped["unused_exports"], serde_json::json!([]));
    assert_eq!(skipped["unused_files"], all["unused_files"]);
    assert_eq!(skipped["unused_types"], all["unused_types"]);
}

#[test]
fn a_rule_list_with_a_boolean_flag_exits_2() {
    let output = run_fallow(
        "dead-code",
        "basic-project",
        &["--only-rules", "unused-export", "--unused-files", "--quiet"],
    );
    assert_eq!(output.code, 2);
    assert!(
        output
            .stderr
            .contains("--only-rules cannot be used with --unused-files"),
        "{}",
        output.stderr
    );
}
