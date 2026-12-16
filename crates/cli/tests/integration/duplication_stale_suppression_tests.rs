//! Stale `code-duplication` suppression markers in `fallow duplication`
//! (issue #5406).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{commit_all, git, parse_analysis, run_fallow_in_root};
use std::path::Path;
use tempfile::tempdir;

const JSON_ARGS: &[&str] = &["--format", "json", "--quiet", "--no-cache"];

fn function(name: &str, limit: u32) -> String {
    format!(
        "export function {name}(items: number[], factor: number): number {{\n  let total = 0;\n  for (const item of items) {{\n    if (item > {limit}) {{\n      total += item * factor;\n    }} else {{\n      total -= item;\n    }}\n  }}\n  const scaled = total / items.length;\n  console.log(\"result\", scaled, factor);\n  return Math.round(scaled * 100) / 100;\n}}\n"
    )
}

fn write_config(root: &Path, severity: &str) {
    std::fs::write(
        root.join(".fallowrc.json"),
        format!(r#"{{"rules": {{"stale-suppression": "{severity}"}}}}"#),
    )
    .unwrap();
}

/// The project of issue #5406: three markers and no duplicated code.
fn write_finding_repro(root: &Path) {
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"repro","main":"a.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("a.ts"),
        "// fallow-ignore-start code-duplication -- sample reason\nexport function first(values: number[]): number {\n  let total = 0;\n  for (const value of values) {\n    total += value * 2;\n  }\n  return total;\n}\n// fallow-ignore-end code-duplication\n\n// fallow-ignore-next-line code-duplication -- sample reason\nexport function second(values: string[]): string {\n  return values.join(\", \");\n}\nexport { third } from \"./b.js\";\n",
    )
    .unwrap();
    std::fs::write(
        root.join("b.ts"),
        "// fallow-ignore-file code-duplication -- sample reason\nexport const third = 3;\n",
    )
    .unwrap();
}

/// `(path, line, is_file_level, is_range)` of each stale marker.
fn stale_markers(json: &serde_json::Value) -> Vec<(String, u64, bool, bool)> {
    json["stale_suppressions"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let origin = &entry["origin"];
                    assert_eq!(origin["finding_kind"], "code-duplication");
                    (
                        entry["path"].as_str().unwrap().to_string(),
                        entry["line"].as_u64().unwrap(),
                        origin["is_file_level"].as_bool().unwrap(),
                        origin["is_range"].as_bool().unwrap_or(false),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn finding_repro_markers() -> Vec<(String, u64, bool, bool)> {
    vec![
        ("a.ts".to_string(), 1, false, true),
        ("a.ts".to_string(), 11, false, false),
        ("b.ts".to_string(), 1, true, false),
    ]
}

#[test]
fn finding_repro_reports_each_marker_as_stale_and_fails_at_error() {
    let dir = tempdir().unwrap();
    write_finding_repro(dir.path());
    write_config(dir.path(), "error");

    let output = run_fallow_in_root("duplication", dir.path(), JSON_ARGS);
    let json = parse_analysis(&output);

    assert_eq!(stale_markers(&json), finding_repro_markers());
    assert_eq!(
        json["stale_suppressions"][0]["effective_severity"], "error",
        "{json}"
    );
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);

    let human = run_fallow_in_root("duplication", dir.path(), &["--no-cache"]);
    let text = format!("{}{}", human.stdout, human.stderr);
    assert!(
        text.contains("a.ts:11"),
        "human output names the marker: {text}"
    );
    assert_eq!(human.code, 1);
}

#[test]
fn warn_severity_reports_and_fails_only_with_fail_on_findings() {
    let dir = tempdir().unwrap();
    write_finding_repro(dir.path());

    let output = run_fallow_in_root("duplication", dir.path(), JSON_ARGS);
    let json = parse_analysis(&output);
    assert_eq!(stale_markers(&json), finding_repro_markers());
    assert_eq!(json["stale_suppressions"][0]["effective_severity"], "warn");
    assert!(
        json["gate_outcomes"]
            .get("error-severity-findings")
            .is_none(),
        "a warn marker does not trigger the marker gate: {json}"
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);

    let mut args = JSON_ARGS.to_vec();
    args.push("--fail-on-findings");
    let gated = run_fallow_in_root("duplication", dir.path(), &args);
    assert_eq!(gated.code, 1, "stderr: {}", gated.stderr);
}

#[test]
fn off_severity_reports_nothing() {
    let dir = tempdir().unwrap();
    write_finding_repro(dir.path());
    write_config(dir.path(), "off");

    let mut args = JSON_ARGS.to_vec();
    args.push("--fail-on-findings");
    let output = run_fallow_in_root("duplication", dir.path(), &args);
    let json = parse_analysis(&output);

    assert!(
        json["stale_suppressions"]
            .as_array()
            .expect("markers")
            .is_empty(),
        "{json}"
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
}

/// Each marker kind hides a real clone, so no marker is stale.
#[test]
fn markers_that_hide_a_clone_are_not_stale() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"used"}"#).unwrap();
    write_config(root, "error");
    std::fs::write(root.join("a.ts"), function("one", 1)).unwrap();
    std::fs::write(
        root.join("b.ts"),
        format!(
            "// fallow-ignore-file code-duplication -- kept\n{}",
            function("one", 1)
        ),
    )
    .unwrap();
    std::fs::write(root.join("c.ts"), function("two", 2)).unwrap();
    std::fs::write(
        root.join("d.ts"),
        format!(
            "export const head = 1;\n// fallow-ignore-next-line code-duplication -- kept\n{}",
            function("two", 2)
        ),
    )
    .unwrap();
    std::fs::write(root.join("e.ts"), function("three", 3)).unwrap();
    std::fs::write(
        root.join("f.ts"),
        format!(
            "export const head = 1;\n// fallow-ignore-start code-duplication -- kept\n{}// fallow-ignore-end code-duplication\n",
            function("three", 3)
        ),
    )
    .unwrap();

    let output = run_fallow_in_root("duplication", root, JSON_ARGS);
    let json = parse_analysis(&output);

    assert!(stale_markers(&json).is_empty(), "{json}");
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
}

/// A clone that only reaches into a range is cut at the range border. The
/// range still hides a part of it, so the range is used.
#[test]
fn range_that_a_clone_reaches_into_is_not_stale() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"reach"}"#).unwrap();
    write_config(root, "error");
    std::fs::write(
        root.join("a.ts"),
        format!("{}{}", function("one", 1), function("two", 2)),
    )
    .unwrap();
    std::fs::write(
        root.join("b.ts"),
        format!(
            "{}// fallow-ignore-start code-duplication -- kept\n{}// fallow-ignore-end code-duplication\n",
            function("one", 1),
            function("two", 2)
        ),
    )
    .unwrap();

    let json = parse_analysis(&run_fallow_in_root("duplication", root, JSON_ARGS));

    assert!(stale_markers(&json).is_empty(), "{json}");
}

/// A marker that names another kind next to `code-duplication` is reported
/// for the `code-duplication` token only.
#[test]
fn stale_marker_names_the_code_duplication_token() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"multi","main":"a.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("a.ts"),
        "// fallow-ignore-next-line unused-export, code-duplication\nexport const one = 1;\n",
    )
    .unwrap();

    let json = parse_analysis(&run_fallow_in_root("duplication", root, JSON_ARGS));

    assert_eq!(
        stale_markers(&json),
        vec![("a.ts".to_string(), 1, false, false)]
    );
}

#[test]
fn audit_reports_the_stale_markers_of_changed_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"audit","main":"a.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("a.ts"), "export const one = 1;\n").unwrap();
    std::fs::write(
        root.join("b.ts"),
        "// fallow-ignore-file code-duplication -- old\nexport const two = 2;\n",
    )
    .unwrap();
    git(root, &["init", "-q"]);
    commit_all(root, "base");
    std::fs::write(
        root.join("a.ts"),
        "// fallow-ignore-next-line code-duplication -- new\nexport const one = 1;\n",
    )
    .unwrap();

    let output = run_fallow_in_root(
        "audit",
        root,
        &[
            "--base",
            "HEAD",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    let json = parse_analysis(&output);

    assert_eq!(
        stale_markers(&json["duplication"]),
        vec![("a.ts".to_string(), 1, false, false)],
        "only the changed file is in scope: {json}"
    );
}

/// Every report format of `fallow duplication` names a stale marker.
#[test]
fn each_report_format_names_the_stale_marker() {
    let dir = tempdir().unwrap();
    write_finding_repro(dir.path());
    write_config(dir.path(), "error");

    for (format, expected) in [
        ("sarif", "fallow/stale-suppression"),
        ("codeclimate", "fallow/stale-suppression"),
        ("compact", "stale-suppression:a.ts:11:"),
        (
            "github-annotations",
            "line=11,col=1,title=Stale suppression",
        ),
        ("markdown", "Stale suppressions (3)"),
    ] {
        let output = run_fallow_in_root(
            "duplication",
            dir.path(),
            &["--format", format, "--quiet", "--no-cache"],
        );
        assert!(
            output.stdout.contains(expected),
            "{format} output names the marker: {}",
            output.stdout
        );
        assert_eq!(output.code, 1, "{format}: {}", output.stderr);
    }
}
