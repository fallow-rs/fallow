//! `fallow audit` marks the clone instances that hold an added line, and its
//! SARIF output grades clone results by the `introduced-clone-group` rule
//! (issue #5016).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const CLONE: &str = "export function NAME(raw, opts) {\n  const headers = {};\n  for (let index = 0; index < raw.length; index += 2) {\n    const name = raw[index];\n    const value = raw[index + 1];\n    if (name === undefined || value === undefined) throw new TypeError('Odd header list');\n    if (opts.lower) headers[name.toLowerCase()] = value;\n    else headers[name] = value;\n  }\n  const keys = Object.keys(headers).sort();\n  return { headers, keys, count: keys.length, empty: keys.length === 0 };\n}\n";

const INDEX: &str =
    "import { a } from './a.js';\nimport { b } from './b.js';\nconsole.log(a, b);\n";

/// How the change relates to the clone group.
#[derive(Clone, Copy)]
enum Change {
    /// The base holds `src/a.js`; the change copies the function below an
    /// existing line of `src/b.js`.
    Copy,
    /// The base holds both copies; the change adds an unrelated line to
    /// `src/b.js`.
    TouchInheritedCopy,
}

fn fixture(config: &str, change: Change) -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"audit-clone-added","type":"module","main":"src/index.js"}"#,
    )
    .unwrap();
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    fs::write(root.join("src/index.js"), INDEX).unwrap();
    fs::write(root.join("src/a.js"), CLONE.replace("NAME", "a")).unwrap();
    let copy = format!("export const marker = 0;\n\n{}", CLONE.replace("NAME", "b"));
    match change {
        Change::Copy => fs::write(root.join("src/b.js"), "export const marker = 0;\n").unwrap(),
        Change::TouchInheritedCopy => fs::write(root.join("src/b.js"), &copy).unwrap(),
    }
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "core.autocrlf", "false"]);
    commit_all(root, "initial");
    match change {
        Change::Copy => fs::write(root.join("src/b.js"), &copy).unwrap(),
        Change::TouchInheritedCopy => fs::write(
            root.join("src/b.js"),
            format!("{copy}export const other = 1;\n"),
        )
        .unwrap(),
    }
    tmp
}

fn audit(root: &Path, gate: &str, format: &str) -> serde_json::Value {
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "HEAD",
        "--gate",
        gate,
        "--only",
        "dupes",
        "--no-cache",
        "--format",
        format,
        "--quiet",
    ]);
    assert!(
        output.code == 0 || output.code == 1,
        "audit must reach a verdict. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    parse_json(&output)
}

fn rule(severity: &str) -> String {
    format!(r#"{{"rules":{{"introduced-clone-group":"{severity}"}}}}"#)
}

/// The stdout of `fallow report --from` for a saved audit JSON document.
fn render_saved(root: &Path, saved: &serde_json::Value, format: &str) -> String {
    let saved_path = root.join("saved-audit.json");
    fs::write(&saved_path, serde_json::to_string(saved).unwrap()).unwrap();
    let output = run_fallow_raw(&[
        "report",
        "--from",
        saved_path.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--format",
        format,
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    output.stdout
}

/// `(file, added)` of each instance of the first clone group.
fn instance_marks(json: &serde_json::Value) -> Vec<(String, Option<bool>)> {
    json["duplication"]["clone_groups"][0]["instances"]
        .as_array()
        .expect("clone group instances")
        .iter()
        .map(|instance| {
            (
                instance["file"].as_str().unwrap().to_owned(),
                instance["added"].as_bool(),
            )
        })
        .collect()
}

/// `(uri, level)` of each result of the audit duplication run.
fn sarif_levels(sarif: &serde_json::Value) -> Vec<(String, String)> {
    let run = sarif["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["results"][0]["ruleId"] == "fallow/code-duplication")
        .expect("duplication run");
    let mut levels: Vec<(String, String)> = run["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|result| {
            (
                result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                result["level"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    levels.sort();
    levels
}

#[test]
fn json_marks_the_new_copy_of_an_introduced_clone_group() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let json = audit(tmp.path(), "new-only", "json");
    let group = &json["duplication"]["clone_groups"][0];
    assert_eq!(group["introduced"], true);
    assert_eq!(group["effective_severity"], "error");
    assert_eq!(
        instance_marks(&json),
        vec![
            ("src/a.js".to_owned(), Some(false)),
            ("src/b.js".to_owned(), Some(true)),
        ]
    );
    let spans = json["duplication"]["clone_regions"][0]["instances"]
        .as_array()
        .unwrap();
    let marks: Vec<(&str, Option<bool>)> = spans
        .iter()
        .map(|span| (span["file"].as_str().unwrap(), span["added"].as_bool()))
        .collect();
    assert_eq!(
        marks,
        vec![("src/a.js", Some(false)), ("src/b.js", Some(true))]
    );
}

#[test]
fn json_leaves_a_group_matched_by_key_unmarked() {
    let tmp = fixture(&rule("error"), Change::TouchInheritedCopy);
    let json = audit(tmp.path(), "new-only", "json");
    assert_eq!(json["duplication"]["clone_groups"][0]["introduced"], false);
    assert_eq!(
        instance_marks(&json),
        vec![("src/a.js".to_owned(), None), ("src/b.js".to_owned(), None)]
    );
}

#[test]
fn sarif_grades_the_new_copy_by_the_rule_severity() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let sarif = audit(tmp.path(), "new-only", "sarif");
    assert_eq!(
        sarif_levels(&sarif),
        vec![
            ("src/a.js".to_owned(), "note".to_owned()),
            ("src/b.js".to_owned(), "error".to_owned()),
        ]
    );
}

#[test]
fn sarif_links_the_other_copies_of_a_clone_group() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let sarif = audit(tmp.path(), "new-only", "sarif");
    let run = sarif["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["results"][0]["ruleId"] == "fallow/code-duplication")
        .unwrap();
    for result in run["results"].as_array().unwrap() {
        let own = &result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"];
        let related = result["relatedLocations"].as_array().expect("related");
        assert_eq!(related.len(), 1, "result: {result}");
        assert_ne!(
            &related[0]["physicalLocation"]["artifactLocation"]["uri"], own,
            "result: {result}"
        );
        assert_eq!(result["properties"]["introduced"], true);
    }
}

#[test]
fn sarif_keeps_warning_under_a_warn_rule() {
    let tmp = fixture(&rule("warn"), Change::Copy);
    let sarif = audit(tmp.path(), "new-only", "sarif");
    assert_eq!(
        sarif_levels(&sarif),
        vec![
            ("src/a.js".to_owned(), "note".to_owned()),
            ("src/b.js".to_owned(), "warning".to_owned()),
        ]
    );
}

#[test]
fn sarif_gives_an_inherited_group_note_under_new_only() {
    let tmp = fixture(&rule("error"), Change::TouchInheritedCopy);
    let sarif = audit(tmp.path(), "new-only", "sarif");
    assert_eq!(
        sarif_levels(&sarif),
        vec![
            ("src/a.js".to_owned(), "note".to_owned()),
            ("src/b.js".to_owned(), "note".to_owned()),
        ]
    );
}

#[test]
fn sarif_grades_an_inherited_group_by_the_rule_under_gate_all() {
    let tmp = fixture(&rule("error"), Change::TouchInheritedCopy);
    let sarif = audit(tmp.path(), "all", "sarif");
    assert_eq!(
        sarif_levels(&sarif),
        vec![
            ("src/a.js".to_owned(), "error".to_owned()),
            ("src/b.js".to_owned(), "error".to_owned()),
        ]
    );
}

#[test]
fn saved_audit_report_renders_the_same_sarif() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let root = tmp.path();
    let live = audit(root, "new-only", "sarif");
    let saved = audit(root, "new-only", "json");
    let rendered: serde_json::Value =
        serde_json::from_str(&render_saved(root, &saved, "sarif")).unwrap();
    assert_eq!(sarif_levels(&rendered), sarif_levels(&live));
}

const OTHER: &str = "export function NAME(rows, limit) {\n  const seen = new Set();\n  const kept = [];\n  for (const row of rows) {\n    if (seen.has(row.key)) continue;\n    seen.add(row.key);\n    if (row.weight > limit) kept.push({ key: row.key, weight: row.weight - limit });\n    else kept.push({ key: row.key, weight: 0 });\n  }\n  kept.sort((left, right) => right.weight - left.weight);\n  return { kept, total: kept.length, first: kept[0] ?? null, last: kept.at(-1) ?? null };\n}\n";

/// The base holds an introduced-to-be clone in `src/a.js` and an old clone in
/// `src/c.js` and `src/d.js`. The change copies the first function into
/// `src/b.js` and adds an unrelated line to `src/d.js`.
fn two_group_fixture() -> TempDir {
    let tmp = fixture(&rule("error"), Change::Copy);
    let root = tmp.path();
    git(root, &["reset", "--hard", "HEAD"]);
    fs::write(root.join("src/b.js"), "export const marker = 0;\n").unwrap();
    fs::write(root.join("src/c.js"), OTHER.replace("NAME", "c")).unwrap();
    fs::write(root.join("src/d.js"), OTHER.replace("NAME", "d")).unwrap();
    commit_all(root, "old clone");
    let copy = format!("export const marker = 0;\n\n{}", CLONE.replace("NAME", "b"));
    fs::write(root.join("src/b.js"), copy).unwrap();
    fs::write(
        root.join("src/d.js"),
        format!("{}export const other = 1;\n", OTHER.replace("NAME", "d")),
    )
    .unwrap();
    tmp
}

#[test]
fn each_clone_group_keeps_its_own_marks_and_levels() {
    let tmp = two_group_fixture();
    let json = audit(tmp.path(), "new-only", "json");
    let mut groups: Vec<(Vec<String>, Vec<Option<bool>>, bool)> =
        json["duplication"]["clone_groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|group| {
                let instances = group["instances"].as_array().unwrap();
                (
                    instances
                        .iter()
                        .map(|instance| instance["file"].as_str().unwrap().to_owned())
                        .collect(),
                    instances
                        .iter()
                        .map(|instance| instance["added"].as_bool())
                        .collect(),
                    group["introduced"].as_bool().unwrap(),
                )
            })
            .collect();
    groups.sort();
    assert_eq!(
        groups,
        vec![
            (
                vec!["src/a.js".to_owned(), "src/b.js".to_owned()],
                vec![Some(false), Some(true)],
                true,
            ),
            (
                vec!["src/c.js".to_owned(), "src/d.js".to_owned()],
                vec![None, None],
                false,
            ),
        ]
    );
    let sarif = audit(tmp.path(), "new-only", "sarif");
    assert_eq!(
        sarif_levels(&sarif),
        vec![
            ("src/a.js".to_owned(), "note".to_owned()),
            ("src/b.js".to_owned(), "error".to_owned()),
            ("src/c.js".to_owned(), "note".to_owned()),
            ("src/d.js".to_owned(), "note".to_owned()),
        ]
    );
}

/// The stdout of `fallow audit` in a text format.
fn audit_text(root: &Path, gate: &str, format: &str) -> String {
    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "HEAD",
        "--gate",
        gate,
        "--only",
        "dupes",
        "--no-cache",
        "--format",
        format,
        "--quiet",
    ]);
    assert!(
        output.code == 0 || output.code == 1,
        "audit must reach a verdict. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    output.stdout
}

/// `(path, severity)` of each CodeClimate duplication issue, sorted.
fn codeclimate_severities(issues: &serde_json::Value) -> Vec<(String, String)> {
    let mut severities: Vec<(String, String)> = issues
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["check_name"] == "fallow/code-duplication")
        .map(|issue| {
            (
                issue["location"]["path"].as_str().unwrap().to_owned(),
                issue["severity"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    severities.sort();
    severities
}

/// The sorted fingerprints of the CodeClimate duplication issues.
fn codeclimate_fingerprints(issues: &serde_json::Value) -> Vec<String> {
    let mut fingerprints: Vec<String> = issues
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["check_name"] == "fallow/code-duplication")
        .map(|issue| issue["fingerprint"].as_str().unwrap().to_owned())
        .collect();
    fingerprints.sort();
    fingerprints
}

/// `(path, command)` of each "Code duplication" workflow command, sorted.
fn annotation_levels(stdout: &str) -> Vec<(String, String)> {
    let mut levels: Vec<(String, String)> = stdout
        .lines()
        .filter(|line| line.contains(",title=Code duplication::"))
        .map(|line| {
            let (command, rest) = line
                .strip_prefix("::")
                .and_then(|line| line.split_once(" file="))
                .expect("workflow command with a file");
            let path = rest.split(',').next().unwrap();
            (path.to_owned(), command.to_owned())
        })
        .collect();
    levels.sort();
    levels
}

fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(path, level)| ((*path).to_owned(), (*level).to_owned()))
        .collect()
}

#[test]
fn codeclimate_grades_the_new_copy_by_the_rule_severity() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let issues = audit(tmp.path(), "new-only", "codeclimate");
    assert_eq!(
        codeclimate_severities(&issues),
        pairs(&[("src/a.js", "info"), ("src/b.js", "major")])
    );
}

#[test]
fn codeclimate_gives_minor_to_the_new_copy_under_a_warn_rule() {
    let tmp = fixture(&rule("warn"), Change::Copy);
    let issues = audit(tmp.path(), "new-only", "codeclimate");
    assert_eq!(
        codeclimate_severities(&issues),
        pairs(&[("src/a.js", "info"), ("src/b.js", "minor")])
    );
}

#[test]
fn codeclimate_gives_an_inherited_group_info_under_new_only() {
    let tmp = fixture(&rule("error"), Change::TouchInheritedCopy);
    let issues = audit(tmp.path(), "new-only", "codeclimate");
    assert_eq!(
        codeclimate_severities(&issues),
        pairs(&[("src/a.js", "info"), ("src/b.js", "info")])
    );
}

#[test]
fn codeclimate_grade_keeps_the_fingerprints() {
    let tmp = fixture(&rule("error"), Change::TouchInheritedCopy);
    let new_only = audit(tmp.path(), "new-only", "codeclimate");
    let all = audit(tmp.path(), "all", "codeclimate");
    assert_eq!(
        codeclimate_severities(&all),
        pairs(&[("src/a.js", "major"), ("src/b.js", "major")])
    );
    assert_eq!(
        codeclimate_fingerprints(&new_only),
        codeclimate_fingerprints(&all)
    );
}

#[test]
fn annotations_grade_the_new_copy_by_the_rule_severity() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let stdout = audit_text(tmp.path(), "new-only", "github-annotations");
    assert_eq!(
        annotation_levels(&stdout),
        pairs(&[("src/a.js", "notice"), ("src/b.js", "error")])
    );
}

#[test]
fn annotations_give_an_inherited_group_notice_under_new_only() {
    let tmp = two_group_fixture();
    let stdout = audit_text(tmp.path(), "new-only", "github-annotations");
    assert_eq!(
        annotation_levels(&stdout),
        pairs(&[
            ("src/a.js", "notice"),
            ("src/b.js", "error"),
            ("src/c.js", "notice"),
            ("src/d.js", "notice"),
        ])
    );
}

#[test]
fn saved_audit_report_renders_the_same_codeclimate_and_annotations() {
    let tmp = two_group_fixture();
    let root = tmp.path();
    let saved = audit(root, "new-only", "json");
    let render = |format: &str| render_saved(root, &saved, format);
    let live_issues = audit(root, "new-only", "codeclimate");
    let saved_issues: serde_json::Value = serde_json::from_str(&render("codeclimate")).unwrap();
    let graded = pairs(&[
        ("src/a.js", "info"),
        ("src/b.js", "major"),
        ("src/c.js", "info"),
        ("src/d.js", "info"),
    ]);
    assert_eq!(codeclimate_severities(&live_issues), graded);
    assert_eq!(codeclimate_severities(&saved_issues), graded);
    assert_eq!(
        codeclimate_fingerprints(&saved_issues),
        codeclimate_fingerprints(&live_issues)
    );
    let live_annotations = audit_text(root, "new-only", "github-annotations");
    let graded = pairs(&[
        ("src/a.js", "notice"),
        ("src/b.js", "error"),
        ("src/c.js", "notice"),
        ("src/d.js", "notice"),
    ]);
    assert_eq!(annotation_levels(&live_annotations), graded);
    assert_eq!(annotation_levels(&render("github-annotations")), graded);
}

#[test]
fn annotations_give_warning_to_the_new_copy_under_a_warn_rule() {
    let tmp = fixture(&rule("warn"), Change::Copy);
    let stdout = audit_text(tmp.path(), "new-only", "github-annotations");
    assert_eq!(
        annotation_levels(&stdout),
        pairs(&[("src/a.js", "notice"), ("src/b.js", "warning")])
    );
}

#[test]
fn saved_audit_without_effective_severity_keeps_the_old_levels() {
    let tmp = fixture(&rule("error"), Change::Copy);
    let root = tmp.path();
    let mut saved = audit(root, "new-only", "json");
    for group in saved["duplication"]["clone_groups"].as_array_mut().unwrap() {
        group.as_object_mut().unwrap().remove("effective_severity");
    }
    let render = |format: &str| render_saved(root, &saved, format);
    let issues: serde_json::Value = serde_json::from_str(&render("codeclimate")).unwrap();
    assert_eq!(
        codeclimate_severities(&issues),
        pairs(&[("src/a.js", "minor"), ("src/b.js", "minor")])
    );
    assert_eq!(
        annotation_levels(&render("github-annotations")),
        pairs(&[("src/a.js", "warning"), ("src/b.js", "warning")])
    );
}
