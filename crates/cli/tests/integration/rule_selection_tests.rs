//! `--only-rules` reports the same as the boolean issue-type flag that it
//! replaces. Version 4 removes the flags, so a script that moves to the rule
//! list must keep its report.

use fallow_types::issue_meta::{DEAD_CODE_FILTER_FLAGS, ISSUE_KIND_META};

use crate::common::{
    copy_fixture, parse_json, run_fallow, run_fallow_in_root, run_fallow_raw, strip_volatile_fields,
};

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

#[test]
fn an_issue_type_flag_drops_the_react_findings_that_it_does_not_select() {
    let dir = copy_fixture("prop-drilling");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"rules":{"prop-drilling":"error"}}"#,
    )
    .unwrap();
    let all = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert!(
        parse_json(&all)["prop_drilling_chains"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "the fixture must have a prop-drilling finding"
    );
    let narrowed = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--unused-files", "--format", "json", "--quiet"],
    );
    assert!(
        parse_json(&narrowed)["prop_drilling_chains"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{}",
        narrowed.stdout
    );
    assert_eq!(narrowed.code, 0, "{}", narrowed.stderr);
}

/// `fallow migrate v4 --write` rewrites a script so that v3 reports the same
/// as before the rewrite.
#[test]
fn a_migrated_script_gives_the_report_of_the_original() {
    let dir = copy_fixture("basic-project");
    let root = dir.path();
    let scripts = [
        "fallow dead-code --unused-exports --unused-deps",
        "fallow check --unused-files --unused-types",
        "fallow dead-code --stale-suppressions",
        "fallow architecture --cycles --boundaries",
    ];
    let mut manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();
    manifest["scripts"] = scripts
        .iter()
        .enumerate()
        .map(|(index, script)| (format!("s{index}"), serde_json::json!(script)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    std::fs::write(
        root.join("package.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(root.join(".fallowrc.json"), "{}\n").unwrap();

    let migrate = run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
    assert_eq!(migrate.code, 0, "{}", migrate.stderr);
    // The config rewrite has its own tests. Restore the config so that the
    // report compares only the rewritten scripts.
    std::fs::write(root.join(".fallowrc.json"), "{}\n").unwrap();
    let migrated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();

    let run = |script: &str| {
        let words: Vec<&str> = script.split_whitespace().skip(1).collect();
        let mut args = words[1..].to_vec();
        args.extend(["--format", "json", "--quiet"]);
        let output = run_fallow_in_root(words[0], root, &args);
        let mut json = parse_json(&output);
        strip_volatile_fields(&mut json);
        (output.code, json)
    };
    for (index, old) in scripts.iter().enumerate() {
        let new = migrated["scripts"][format!("s{index}")].as_str().unwrap();
        assert!(new.contains("--only-rules"), "{new}");
        assert_eq!(run(old), run(new), "{old} => {new}");
    }
}
