//! `fallow mutation --survivor-causes` and the failure kind of a kill. The
//! `node:test` runner needs only `node`.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use super::common::{commit_all, git, parse_json, run_fallow_in_root};

#[expect(
    clippy::print_stderr,
    reason = "a skipped test names the missing runtime"
)]
fn has_node() -> bool {
    let found = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !found {
        eprintln!("skipped: the survivor cause test needs `node` on PATH");
    }
    found
}

/// `clamp` never takes its `if` branch in a test, `sign` gives a value that
/// no assertion reads, and `first` throws in a mutant.
const SOURCE: &str = "export function clamp(n, max) {\n  if (n > max) return max;\n  return n;\n}\n\
export function sign(n) {\n  return n > 0 ? \"pos\" : \"neg\";\n}\n\
export const first = (xs) => xs?.[0];\n";

const TESTS: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\n\
import { clamp, first, sign } from \"../src/m.js\";\n\
test(\"clamp\", () => { assert.equal(clamp(1, 5), 1); });\n\
test(\"sign\", () => { sign(0); });\n\
test(\"first\", () => { assert.equal(first(null), undefined); });\n";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"cause-fixture","private":true,"type":"module","scripts":{"test":"node --test"}}"#,
    )
    .expect("package.json");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::create_dir_all(root.join("test")).expect("test");
    fs::write(root.join("src/m.js"), SOURCE).expect("m.js");
    fs::write(root.join("test/m.test.js"), TESTS).expect("m.test.js");
    fs::write(root.join(".gitignore"), ".fallow\n").expect(".gitignore");
    git(root, &["init", "-q"]);
    commit_all(root, "init");
    dir
}

fn run(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--all", "--no-cache"];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root("mutation", root, &args);
    assert_eq!(output.code, 0, "{}\n{}", output.stderr, output.stdout);
    parse_json(&output)
}

/// The mutant at `line` that changes `from` to `to`.
fn mutant<'r>(report: &'r Value, line: u64, from: &str, to: &str) -> &'r Value {
    report["mutants"]
        .as_array()
        .expect("mutants")
        .iter()
        .find(|mutant| {
            mutant["line"] == line
                && mutant["change"]["from"] == from
                && mutant["change"]["to"] == to
        })
        .unwrap_or_else(|| {
            panic!(
                "no mutant {from} -> {to} at line {line}:\n{}",
                summary(report)
            )
        })
}

/// One line for each mutant: line, change, status, kind and cause.
fn summary(report: &Value) -> String {
    report["mutants"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|mutant| {
            format!(
                "{} {} -> {} {} {} {}",
                mutant["line"],
                mutant["change"]["from"],
                mutant["change"]["to"],
                mutant["status"],
                mutant["failure_kind"],
                mutant["cause"]
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn survivor_causes_name_the_missing_test_and_an_error_kill_is_apart() {
    if !has_node() {
        return;
    }
    let project = project();
    let report = run(project.path(), &["--survivor-causes"]);

    let never_taken = mutant(&report, 2, "<expression>", "false");
    assert_eq!(never_taken["status"], "survived", "{never_taken}");
    assert_eq!(never_taken["cause"]["kind"], "branch-never-taken");
    assert_eq!(never_taken["cause"]["wanted"], "true-condition");

    let boundary = mutant(&report, 2, ">", ">=");
    assert_eq!(boundary["status"], "survived", "{boundary}");
    assert_eq!(boundary["cause"]["kind"], "not-infected");
    assert_eq!(boundary["cause"]["wanted"], "different-value");
    assert_eq!(
        boundary["cause"]["operands"],
        serde_json::json!([["1", "5"]])
    );

    // `sign(0)`: `0 > 0` is false, so the true branch never ran.
    let one_branch = mutant(&report, 6, "<expression>", "false");
    assert_eq!(
        one_branch["cause"]["kind"], "branch-never-taken",
        "{one_branch}"
    );
    assert_eq!(one_branch["cause"]["wanted"], "true-condition");

    let unread = mutant(&report, 6, ">", ">=");
    assert_eq!(unread["status"], "survived", "{unread}");
    assert_eq!(unread["cause"]["kind"], "not-observed");
    assert_eq!(unread["cause"]["wanted"], "assertion");
    let infected = unread["cause"]["infected_by"]
        .as_array()
        .expect("infected_by");
    assert!(
        infected.len() == 1
            && infected[0]
                .as_str()
                .is_some_and(|test| test.contains("sign")),
        "{unread}"
    );

    let throws = mutant(&report, 8, "?.", "");
    assert_eq!(throws["status"], "killed", "{throws}");
    assert_eq!(throws["failure_kind"], "error");
    let asserted = mutant(&report, 2, "<condition>", "true");
    assert_eq!(asserted["status"], "killed", "{asserted}");
    assert_eq!(asserted["failure_kind"], "assertion");
    assert!(
        report["summary"]["killed_by_error"].as_u64() >= Some(1),
        "{report}"
    );

    // `tasks` gives the cause of a survived task.
    let saved = project.path().join("mutation.json");
    std::fs::write(&saved, report.to_string()).expect("report");
    let tasks = run_fallow_in_root(
        "mutation",
        project.path(),
        &[
            "tasks",
            "--report",
            saved.to_str().expect("a UTF-8 path"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(tasks.code, 0, "{}\n{}", tasks.stderr, tasks.stdout);
    let tasks = parse_json(&tasks);
    let task = tasks["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .find(|task| task["mutant_id"] == never_taken["mutant_id"])
        .expect("the task of the survivor");
    assert_eq!(task["cause"], never_taken["cause"], "{task}");

    let pass = &report["survivor_causes"];
    assert!(pass.get("error").is_none(), "{pass}");
    assert!(pass["classified"].as_u64() >= Some(3), "{pass}");
}

#[test]
fn without_the_flag_no_survivor_has_a_cause_and_the_results_are_the_same() {
    if !has_node() {
        return;
    }
    let project = project();
    let plain = run(project.path(), &[]);
    let observed = run(project.path(), &["--survivor-causes"]);
    assert!(plain.get("survivor_causes").is_none());
    let statuses = |report: &Value| -> Vec<(String, String)> {
        report["mutants"]
            .as_array()
            .expect("mutants")
            .iter()
            .map(|mutant| {
                assert!(mutant.get("cause").is_none() || report.get("survivor_causes").is_some());
                (
                    mutant["mutant_id"].as_str().unwrap_or_default().to_owned(),
                    mutant["status"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(statuses(&plain), statuses(&observed));
    assert_eq!(plain["summary"]["score"], observed["summary"]["score"]);
    let causes = |report: &Value| -> Vec<Value> {
        report["mutants"]
            .as_array()
            .expect("mutants")
            .iter()
            .map(|mutant| mutant["cause"].clone())
            .collect()
    };
    assert!(causes(&plain).iter().all(Value::is_null));
    assert_eq!(
        causes(&observed),
        causes(&run(project.path(), &["--survivor-causes"])),
        "a repeat run gives the same causes"
    );
}
