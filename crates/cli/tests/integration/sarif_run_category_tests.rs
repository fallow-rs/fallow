#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! Each run of a multi-analysis SARIF document has its own category.
//!
//! GitHub code scanning takes the category of a run from
//! `automationDetails.id`: the category is the text before the last `/`, and
//! the text after it is a run id. GitHub rejects an upload with two runs that
//! have the same tool and the same category. The bare command, `fallow audit`
//! and `fallow report --from` all merge several analyses into one document, so
//! the ids of the runs must differ before the last `/`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::common::{CommandOutput, commit_all, git, parse_json, run_fallow_raw};
use serde_json::Value;
use tempfile::TempDir;

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    fs::write(path, content).expect("write fixture file");
}

/// A function body long enough to pass the default clone thresholds and the
/// default complexity thresholds.
fn complex_function(name: &str) -> String {
    let mut body = format!("export function {name}(items: number[]): number {{\n");
    body.push_str("  let total = 0;\n");
    for index in 0..24 {
        writeln!(
            body,
            "  if (items[{index}] > {index} && items[{index}] < {}) {{ total += items[{index}] * {index}; }}",
            index + 100
        )
        .unwrap();
    }
    body.push_str("  return total;\n}\n");
    body
}

/// A committed base, then a working-tree change with an unused export, a
/// complex function and a clone. The audit of the change reports dead code,
/// duplication and health.
fn project() -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"sarif-runs","main":"src/index.ts"}"#,
    );
    write(root, "src/index.ts", "export const kept = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    write(
        root,
        "src/index.ts",
        "import { first } from './first';\nimport { second } from './second';\nexport const kept = first([]) + second([]);\nexport const unusedValue = 2;\n",
    );
    write(root, "src/first.ts", &complex_function("first"));
    write(root, "src/second.ts", &complex_function("second"));
    write(
        root,
        "src/unused.ts",
        "export const orphan = (n: number): number => n;\n",
    );
    tmp
}

fn run_ok(args: &[&str]) -> CommandOutput {
    let output = run_fallow_raw(args);
    assert!(
        matches!(output.code, 0 | 1),
        "fallow {args:?} failed\nstdout:\n{}\nstderr:\n{}",
        output.stdout,
        output.stderr
    );
    output
}

/// The category that GitHub code scanning derives from an
/// `automationDetails.id`: all text before the last `/`.
fn github_category(id: &str) -> &str {
    id.rsplit_once('/').map_or("", |(category, _)| category)
}

/// The `automationDetails.id` of each run, in order.
fn run_ids(sarif: &Value) -> Vec<String> {
    sarif["runs"]
        .as_array()
        .expect("runs array")
        .iter()
        .map(|run| {
            assert_eq!(run["tool"]["driver"]["name"], "fallow", "{run}");
            run["automationDetails"]["id"]
                .as_str()
                .expect("each run has an automationDetails.id")
                .to_owned()
        })
        .collect()
}

/// Assert the id of each run, in order, and assert that GitHub derives a
/// different category for each run. All runs have the tool name `fallow`, so
/// a unique category gives a unique `(tool, category)` pair.
fn assert_distinct_categories(sarif: &Value, expected: &[&str]) {
    let ids = run_ids(sarif);
    assert_eq!(ids, expected);
    let mut categories: Vec<&str> = ids.iter().map(|id| github_category(id)).collect();
    categories.sort_unstable();
    let count = categories.len();
    categories.dedup();
    assert_eq!(
        categories.len(),
        count,
        "two runs share a GitHub category: {ids:?}"
    );
}

fn bare_args<'a>(root: &'a str, format: &'a str) -> Vec<&'a str> {
    vec!["--root", root, "--quiet", "--no-cache", "--format", format]
}

fn audit_args<'a>(root: &'a str, format: &'a str) -> Vec<&'a str> {
    vec![
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--quiet",
        "--no-cache",
        "--format",
        format,
    ]
}

fn report_from(saved: &Path, root: &str) -> Value {
    let saved = saved.to_str().unwrap();
    let output = run_fallow_raw(&[
        "report", "--from", saved, "--root", root, "--format", "sarif",
    ]);
    assert_eq!(
        output.code, 0,
        "report --from failed\nstdout:\n{}\nstderr:\n{}",
        output.stdout, output.stderr
    );
    parse_json(&output)
}

const BARE_CATEGORIES: [&str; 3] = ["fallow/dead-code/", "fallow/duplication/", "fallow/health/"];
const AUDIT_CATEGORIES: [&str; 3] = [
    "fallow/audit/dead-code/",
    "fallow/audit/duplication/",
    "fallow/audit/health/",
];

#[test]
fn bare_sarif_gives_each_run_a_distinct_category() {
    let tmp = project();
    let root = tmp.path().to_str().unwrap();
    let sarif = parse_json(&run_ok(&bare_args(root, "sarif")));
    assert_distinct_categories(&sarif, &BARE_CATEGORIES);
}

#[test]
fn audit_sarif_gives_each_run_a_distinct_category() {
    let tmp = project();
    let root = tmp.path().to_str().unwrap();
    let sarif = parse_json(&run_ok(&audit_args(root, "sarif")));
    assert_distinct_categories(&sarif, &AUDIT_CATEGORIES);
}

#[test]
fn report_from_sarif_keeps_the_categories_of_direct_output() {
    let tmp = project();
    let root = tmp.path().to_str().unwrap();
    let saved_dir = TempDir::new().expect("saved dir");

    let bare = saved_dir.path().join("bare.json");
    fs::write(&bare, run_ok(&bare_args(root, "json")).stdout).unwrap();
    assert_distinct_categories(&report_from(&bare, root), &BARE_CATEGORIES);

    let audit = saved_dir.path().join("audit.json");
    fs::write(&audit, run_ok(&audit_args(root, "json")).stdout).unwrap();
    assert_distinct_categories(&report_from(&audit, root), &AUDIT_CATEGORIES);
}

/// A clean repository with two commits and no uncommitted changes.
fn clean_git_project() -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"empty-audit-sarif","main":"src/index.ts"}"#,
    );
    write(root, "src/index.ts", "export const value = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    write(root, "src/index.ts", "export const value = 2;\n");
    commit_all(root, "clean change");
    tmp
}

fn assert_all_runs_zero_results(sarif: &Value) {
    assert_eq!(sarif["version"], "2.1.0");
    let runs = sarif["runs"].as_array().expect("runs array");
    assert!(!runs.is_empty(), "audit SARIF must emit at least one run");
    for run in runs {
        assert_eq!(run["tool"]["driver"]["name"], "fallow", "{run}");
        assert_eq!(run["results"], serde_json::json!([]), "{run}");
    }
}

#[test]
fn empty_audit_sarif_emits_zero_result_runs_and_matches_report_from() {
    let tmp = clean_git_project();
    let root = tmp.path().to_str().unwrap();
    let saved_dir = TempDir::new().expect("saved dir");

    let cases: [(&str, &[&str], &[&str]); 4] = [
        (
            "all",
            &[
                "--only-analyses",
                "dead-code,architecture,health,duplication",
            ],
            &AUDIT_CATEGORIES,
        ),
        (
            "health",
            &["--only-analyses", "health"],
            &["fallow/audit/health/"],
        ),
        (
            "duplication",
            &["--only-analyses", "duplication"],
            &["fallow/audit/duplication/"],
        ),
        (
            "architecture",
            &["--only-analyses", "architecture"],
            &["fallow/audit/dead-code/"],
        ),
    ];

    for (label, extra, expected) in cases {
        let mut sarif_args = vec![
            "audit",
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "--report-only",
            "--quiet",
            "--no-cache",
            "--format",
            "sarif",
        ];
        sarif_args.extend_from_slice(extra);
        let direct_out = run_fallow_raw(&sarif_args);
        assert_eq!(
            direct_out.code, 0,
            "{label} direct audit failed: {}",
            direct_out.stderr
        );
        let direct = parse_json(&direct_out);
        assert_distinct_categories(&direct, expected);
        assert_all_runs_zero_results(&direct);

        let mut json_args = vec![
            "audit",
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "--report-only",
            "--quiet",
            "--no-cache",
            "--format",
            "json",
        ];
        json_args.extend_from_slice(extra);
        let json_out = run_fallow_raw(&json_args);
        assert_eq!(
            json_out.code, 0,
            "{label} json audit failed: {}",
            json_out.stderr
        );
        let saved = saved_dir.path().join(format!("audit-{label}.json"));
        fs::write(&saved, &json_out.stdout).unwrap();
        let replayed = report_from(&saved, root);
        assert_eq!(
            replayed, direct,
            "{label}: report --from must match direct empty audit SARIF"
        );
    }
}

#[test]
fn clean_changed_audit_sarif_handles_selected_and_skipped_duplication() {
    let tmp = clean_git_project();
    let root = tmp.path().to_str().unwrap();
    let saved_dir = TempDir::new().expect("saved dir");

    let cases: [(&str, &[&str], &[&str]); 2] = [
        (
            "duplication-only",
            &["--only-analyses", "duplication"],
            &["fallow/audit/duplication/"],
        ),
        (
            "skip-duplication",
            &["--skip-analyses", "duplication"],
            &["fallow/audit/dead-code/", "fallow/audit/health/"],
        ),
    ];

    for (label, extra, expected) in cases {
        let mut sarif_args = vec![
            "audit",
            "--root",
            root,
            "--changed-since",
            "HEAD~1",
            "--report-only",
            "--quiet",
            "--no-cache",
            "--format",
            "sarif",
        ];
        sarif_args.extend_from_slice(extra);
        let direct_out = run_fallow_raw(&sarif_args);
        assert_eq!(
            direct_out.code, 0,
            "{label} direct audit failed: {}",
            direct_out.stderr
        );
        let direct = parse_json(&direct_out);
        assert_distinct_categories(&direct, expected);
        assert_all_runs_zero_results(&direct);

        let mut json_args = vec![
            "audit",
            "--root",
            root,
            "--changed-since",
            "HEAD~1",
            "--report-only",
            "--quiet",
            "--no-cache",
            "--format",
            "json",
        ];
        json_args.extend_from_slice(extra);
        let json_out = run_fallow_raw(&json_args);
        assert_eq!(
            json_out.code, 0,
            "{label} json audit failed: {}",
            json_out.stderr
        );
        let saved = saved_dir.path().join(format!("audit-changed-{label}.json"));
        fs::write(&saved, &json_out.stdout).unwrap();
        let replayed = report_from(&saved, root);
        assert_eq!(
            replayed, direct,
            "{label}: report --from must match direct clean changed audit SARIF"
        );
    }
}

fn shallow_clone_project() -> (TempDir, TempDir) {
    let origin = clean_git_project();
    let clone_dir = TempDir::new().expect("shallow clone dir");
    let shallow = clone_dir.path();
    git(shallow, &["init", "-b", "main"]);
    let origin_url = format!("file://{}", origin.path().display());
    git(shallow, &["remote", "add", "origin", &origin_url]);
    git(
        shallow,
        &[
            "fetch",
            "--depth=1",
            "origin",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    git(
        shallow,
        &[
            "checkout",
            "--force",
            "-B",
            "main",
            "refs/remotes/origin/main",
        ],
    );
    (origin, clone_dir)
}

#[test]
fn shallow_clone_without_base_omits_clean_sarif_runs_while_explicit_head_emits_them() {
    let (_origin, clone_dir) = shallow_clone_project();
    let root = clone_dir.path().to_str().unwrap();
    let saved_dir = TempDir::new().expect("saved dir");

    // Skipped shallow-clone comparison exits 2 and must not synthesize clean runs.
    let skipped_direct = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--quiet",
        "--no-cache",
        "--format",
        "sarif",
    ]);
    assert_eq!(skipped_direct.code, 2, "stderr: {}", skipped_direct.stderr);
    let skipped_sarif = parse_json(&skipped_direct);
    assert!(
        skipped_sarif["runs"].as_array().expect("runs").is_empty(),
        "skipped shallow clone must not emit clean SARIF runs: {skipped_sarif}"
    );

    let skipped_json_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--quiet",
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(
        skipped_json_out.code, 2,
        "stderr: {}",
        skipped_json_out.stderr
    );
    let skipped_saved = saved_dir.path().join("shallow-skipped.json");
    fs::write(&skipped_saved, &skipped_json_out.stdout).unwrap();
    assert_eq!(
        report_from(&skipped_saved, root),
        skipped_sarif,
        "report --from must match direct skipped shallow-clone SARIF"
    );

    // Explicit --changed-since HEAD in the same shallow clone is a real empty comparison.
    let explicit_direct = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "--quiet",
        "--no-cache",
        "--format",
        "sarif",
    ]);
    assert_eq!(
        explicit_direct.code, 0,
        "stderr: {}",
        explicit_direct.stderr
    );
    let explicit_sarif = parse_json(&explicit_direct);
    assert_distinct_categories(&explicit_sarif, &AUDIT_CATEGORIES);
    assert_all_runs_zero_results(&explicit_sarif);

    let explicit_json_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "--quiet",
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(
        explicit_json_out.code, 0,
        "stderr: {}",
        explicit_json_out.stderr
    );
    let explicit_saved = saved_dir.path().join("shallow-explicit.json");
    fs::write(&explicit_saved, &explicit_json_out.stdout).unwrap();
    assert_eq!(
        report_from(&explicit_saved, root),
        explicit_sarif,
        "report --from must match direct explicit HEAD SARIF in shallow clone"
    );
}

#[test]
fn report_from_rejects_inconsistent_and_malformed_empty_audit_envelopes() {
    let tmp = clean_git_project();
    let root = tmp.path().to_str().unwrap();
    let saved_dir = TempDir::new().expect("saved dir");

    let json_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "--quiet",
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(json_out.code, 0, "stderr: {}", json_out.stderr);

    let mut inconsistent: Value = serde_json::from_str(&json_out.stdout).expect("valid audit json");
    inconsistent["verdict"] = serde_json::json!("fail");
    inconsistent["changed_files_count"] = serde_json::json!(1);
    inconsistent["summary"]["dead_code_findings"] = serde_json::json!(1);
    inconsistent["summary"]["dead_code_has_errors"] = serde_json::json!(true);
    let inconsistent_saved = saved_dir.path().join("inconsistent.json");
    fs::write(&inconsistent_saved, inconsistent.to_string()).unwrap();
    let inconsistent_sarif = report_from(&inconsistent_saved, root);
    assert!(
        inconsistent_sarif["runs"]
            .as_array()
            .expect("runs")
            .is_empty(),
        "inconsistent saved audit must not synthesize clean SARIF runs: {inconsistent_sarif}"
    );

    let mut malformed_skip: Value =
        serde_json::from_str(&json_out.stdout).expect("valid audit json");
    malformed_skip["summary"]["dead_code_skipped"] = serde_json::json!("true");
    malformed_skip["summary"]["duplication_skipped"] = serde_json::json!(true);
    let malformed_skip_saved = saved_dir.path().join("malformed-skip.json");
    fs::write(&malformed_skip_saved, malformed_skip.to_string()).unwrap();
    let malformed_skip_sarif = report_from(&malformed_skip_saved, root);
    assert!(
        malformed_skip_sarif["runs"]
            .as_array()
            .expect("runs")
            .is_empty(),
        "malformed skip flag must not synthesize clean SARIF runs: {malformed_skip_sarif}"
    );
}
