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

#[test]
fn sarif_percent_encodes_special_filename_uris_without_changing_codeclimate_paths() {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"sarif-uri-encoding","main":"src/index.ts"}"#,
    );
    write(root, "src/index.ts", "export const kept = 1;\n");
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    let cases: &[(&str, &str)] = &[
        ("src/#hash&equals=.ts", "src/%23hash&equals=.ts"),
        ("src/percent%25.ts", "src/percent%2525.ts"),
        ("src/100% done.ts", "src/100%25%20done.ts"),
        ("src/space name.ts", "src/space%20name.ts"),
        (
            "src/\u{65e5}\u{672c}\u{8a9e}-\u{e9}.ts",
            "src/%E6%97%A5%E6%9C%AC%E8%AA%9E-%C3%A9.ts",
        ),
        ("src/[brackets].ts", "src/%5Bbrackets%5D.ts"),
        // Windows NTFS rejects `?` in filenames; keep the `?` URI cases on Unix.
        #[cfg(not(windows))]
        (
            "src/#hash?query&equals=.ts",
            "src/%23hash%3Fquery&equals=.ts",
        ),
        #[cfg(not(windows))]
        ("src/what?query.ts", "src/what%3Fquery.ts"),
    ];

    for (path, _) in cases {
        write(root, path, "export const orphan = 1;\n");
    }

    let root_str = root.to_str().expect("UTF-8 root");
    let live_sarif_out = run_ok(&[
        "audit",
        "--root",
        root_str,
        "--base",
        "main",
        "--format",
        "sarif",
        "--quiet",
        "--no-cache",
    ]);
    let live_sarif = parse_json(&live_sarif_out);
    let mut uris: Vec<String> = live_sarif["runs"]
        .as_array()
        .expect("runs")
        .iter()
        .flat_map(|run| run["results"].as_array().into_iter().flatten())
        .filter_map(|result| {
            result
                .pointer("/locations/0/physicalLocation/artifactLocation/uri")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .collect();
    uris.sort();
    uris.dedup();

    let mut expected_uris: Vec<String> = cases.iter().map(|(_, uri)| (*uri).to_owned()).collect();
    expected_uris.sort();
    assert_eq!(
        uris, expected_uris,
        "SARIF URIs must percent-encode raw path segments once"
    );

    // CodeClimate paths keep raw filesystem characters except bracket escapes.
    let codeclimate_out = run_ok(&[
        "audit",
        "--root",
        root_str,
        "--base",
        "main",
        "--format",
        "codeclimate",
        "--quiet",
        "--no-cache",
    ]);
    let codeclimate = parse_json(&codeclimate_out);
    let mut cc_paths: Vec<String> = codeclimate
        .as_array()
        .expect("codeclimate array")
        .iter()
        .filter_map(|issue| {
            issue
                .pointer("/location/path")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .collect();
    cc_paths.sort();
    cc_paths.dedup();
    assert!(
        cc_paths.contains(&"src/space name.ts".to_owned()),
        "CodeClimate must keep spaces unencoded: {cc_paths:?}"
    );
    assert!(
        cc_paths.contains(&"src/percent%25.ts".to_owned()),
        "CodeClimate must keep literal percent signs unencoded: {cc_paths:?}"
    );
}

#[test]
fn grouped_sarif_codeowners_decodes_rfc3986_uris_once_for_coexisting_space_and_percent_files() {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"sarif-codeowners-uri","main":"src/index.ts"}"#,
    );
    write(
        root,
        "CODEOWNERS",
        "*.ts @default\n/src/a%20b.ts @literal\n",
    );
    write(root, "src/index.ts", "export const kept = 1;\n");
    write(root, "src/a b.ts", "export const spaceFile = 1;\n");
    write(root, "src/a%20b.ts", "export const literalFile = 1;\n");

    let root_str = root.to_str().expect("UTF-8 root");
    let out = run_ok(&[
        "dead-code",
        "--root",
        root_str,
        "--group-by",
        "owner",
        "--format",
        "sarif",
        "--quiet",
        "--no-cache",
    ]);
    let sarif = parse_json(&out);
    let mut owners: Vec<(String, String)> = sarif["runs"][0]["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|result| {
            let uri = result
                .pointer("/locations/0/physicalLocation/artifactLocation/uri")?
                .as_str()?
                .to_owned();
            let owner = result.pointer("/properties/owner")?.as_str()?.to_owned();
            Some((uri, owner))
        })
        .collect();
    owners.sort();
    assert_eq!(
        owners,
        vec![
            ("src/a%20b.ts".to_owned(), "@default".to_owned()),
            ("src/a%2520b.ts".to_owned(), "@literal".to_owned()),
        ],
        "CODEOWNERS must decode RFC 3986 SARIF URIs once so a b.ts and a%20b.ts keep distinct owners"
    );
}

#[test]
fn flags_and_security_sarif_percent_encode_special_filename_uris() {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"flags-security-sarif-uri","main":"src/a#b.ts"}"#,
    );
    write(
        root,
        "src/a#b.ts",
        "export function handler(req: { query: { cmd: string } }) {\n  if (process.env.FEATURE_ALPHA) {\n    return eval(req.query.cmd);\n  }\n  return null;\n}\n",
    );

    let root_str = root.to_str().expect("UTF-8 root");
    let flags_out = run_ok(&[
        "flags",
        "--root",
        root_str,
        "--format",
        "sarif",
        "--quiet",
        "--no-cache",
    ]);
    let flags_sarif = parse_json(&flags_out);
    let flag_uris: Vec<&str> = flags_sarif["runs"][0]["results"]
        .as_array()
        .expect("flag results")
        .iter()
        .filter_map(|r| {
            r.pointer("/locations/0/physicalLocation/artifactLocation/uri")
                .and_then(Value::as_str)
        })
        .collect();
    assert_eq!(flag_uris, vec!["src/a%23b.ts"]);

    let sec_out = run_ok(&[
        "security",
        "--root",
        root_str,
        "--format",
        "sarif",
        "--quiet",
        "--no-cache",
    ]);
    let sec_sarif = parse_json(&sec_out);
    let sec_uris: Vec<&str> = sec_sarif["runs"][0]["results"]
        .as_array()
        .expect("security results")
        .iter()
        .filter_map(|r| {
            r.pointer("/locations/0/physicalLocation/artifactLocation/uri")
                .and_then(Value::as_str)
        })
        .collect();
    assert!(
        !sec_uris.is_empty() && sec_uris.iter().all(|uri| *uri == "src/a%23b.ts"),
        "security SARIF must percent-encode # in URIs: {sec_uris:?}"
    );
}

#[test]
fn bare_sarif_file_matches_direct_and_replayed_combined_sarif() {
    let tmp = project();
    let canonical = tmp.path().canonicalize().expect("canonical root");
    let root = canonical.to_str().expect("UTF-8 root");
    let out_dir = TempDir::new().expect("output dir");
    let sarif_path = canonical.join("out").join("combined.sarif");
    let sarif_arg = sarif_path.to_str().expect("UTF-8 sarif path");

    let json_out = run_ok(&[
        "--root",
        root,
        "--quiet",
        "--no-cache",
        "--format",
        "json",
        "--sarif-file",
        sarif_arg,
    ]);
    let envelope = parse_json(&json_out);
    let sarif_request = &envelope["request_outcomes"]["sarif-file"];
    assert_eq!(
        sarif_request["status"], "applied",
        "sarif-file request outcome: {sarif_request}"
    );
    assert_eq!(sarif_request["requested"], sarif_arg);

    let file_sarif: Value =
        serde_json::from_str(&fs::read_to_string(&sarif_path).expect("read combined sarif file"))
            .expect("parse combined sarif file");
    let direct_sarif = parse_json(&run_ok(&bare_args(root, "sarif")));
    let saved_json = out_dir.path().join("bare.json");
    fs::write(&saved_json, &json_out.stdout).expect("write saved json");
    let replayed_sarif = report_from(&saved_json, root);

    assert_distinct_categories(&file_sarif, &BARE_CATEGORIES);
    for run in file_sarif["runs"].as_array().expect("runs array") {
        assert!(
            !run["results"].as_array().expect("results array").is_empty(),
            "each analysis run must carry its findings: {run}"
        );
    }
    assert_eq!(
        file_sarif, direct_sarif,
        "--sarif-file must match direct combined --format sarif"
    );
    assert_eq!(
        file_sarif, replayed_sarif,
        "--sarif-file must match report --from --format sarif"
    );
}

#[test]
fn bare_sarif_file_includes_health_findings_when_dead_code_is_clean() {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path();
    write(
        root,
        "package.json",
        r#"{"name":"health-only-sarif-file","main":"src/index.ts"}"#,
    );
    write(
        root,
        "src/index.ts",
        "import { compute } from './compute';\nexport const result = compute([]);\n",
    );
    write(root, "src/compute.ts", &complex_function("compute"));

    let canonical = root.canonicalize().expect("canonical root");
    let root_str = canonical.to_str().expect("UTF-8 root");
    let sarif_path = canonical.join("health-only.sarif");
    let sarif_arg = sarif_path.to_str().expect("UTF-8 sarif path");

    let json_out = run_ok(&[
        "--root",
        root_str,
        "--quiet",
        "--no-cache",
        "--format",
        "json",
        "--sarif-file",
        sarif_arg,
    ]);
    let envelope = parse_json(&json_out);
    assert!(
        envelope["health"]["findings"]
            .as_array()
            .is_some_and(|findings| !findings.is_empty())
            || envelope["summary"]["total_findings"]
                .as_u64()
                .is_some_and(|n| n > 0),
        "health-only fixture must report health findings in JSON: {envelope}"
    );

    let file_sarif: Value =
        serde_json::from_str(&fs::read_to_string(&sarif_path).expect("read health-only sarif"))
            .expect("parse health-only sarif");
    let direct_sarif = parse_json(&run_ok(&bare_args(root_str, "sarif")));
    assert_eq!(
        file_sarif, direct_sarif,
        "health-only --sarif-file must match direct combined --format sarif"
    );
    // The project has no clones. The empty duplication run closes old alerts.
    assert_distinct_categories(&file_sarif, &BARE_CATEGORIES);
    let duplication_run = file_sarif["runs"]
        .as_array()
        .expect("runs array")
        .iter()
        .find(|run| run["automationDetails"]["id"] == "fallow/duplication/")
        .expect("duplication SARIF run");
    assert_eq!(duplication_run["results"], serde_json::json!([]));
    let saved_dir = TempDir::new().expect("saved dir");
    let saved = saved_dir.path().join("health-only.json");
    fs::write(&saved, &json_out.stdout).expect("write saved json");
    assert_eq!(
        report_from(&saved, root_str),
        direct_sarif,
        "report --from must emit the same runs as direct combined SARIF"
    );
    let health_run = file_sarif["runs"]
        .as_array()
        .expect("runs array")
        .iter()
        .find(|run| run["automationDetails"]["id"] == "fallow/health/")
        .expect("health SARIF run");
    assert!(
        !health_run["results"]
            .as_array()
            .expect("health results")
            .is_empty(),
        "health run in --sarif-file must contain the health findings: {health_run}"
    );
}

/// Code scanning closes the alerts of a category when an upload has a run for
/// it. A clean analysis gives an empty run, so its fixed alerts close. An
/// analysis that did not run gives no run, so its real alerts stay open.
#[test]
fn clean_combined_sarif_has_a_run_for_each_analysis_that_ran_and_no_other() {
    let tmp = clean_git_project();
    let root = tmp.path().to_str().expect("UTF-8 root");
    let saved_dir = TempDir::new().expect("saved dir");
    let [dead_code, duplication, health] = BARE_CATEGORIES;

    let cases: [(&[&str], &[&str]); 7] = [
        (&[], &BARE_CATEGORIES),
        (&["--only-analyses", "dead-code"], &[dead_code]),
        (&["--only-analyses", "duplication"], &[duplication]),
        (&["--only-analyses", "health"], &[health]),
        // Dead code and architecture share one run.
        (
            &["--skip-analyses", "dead-code,architecture"],
            &[duplication, health],
        ),
        (&["--skip-analyses", "duplication"], &[dead_code, health]),
        (&["--skip-analyses", "health"], &[dead_code, duplication]),
    ];
    for (index, (selection, expected)) in cases.into_iter().enumerate() {
        let run = |format| {
            let mut args = bare_args(root, format);
            args.extend_from_slice(selection);
            run_ok(&args)
        };
        let direct = parse_json(&run("sarif"));
        assert_distinct_categories(&direct, expected);
        assert_all_runs_zero_results(&direct);
        if expected == [duplication] {
            assert_eq!(
                direct["runs"][0]["tool"]["driver"]["rules"][0]["id"],
                "fallow/code-duplication"
            );
        }

        let saved = saved_dir.path().join(format!("{index}.json"));
        fs::write(&saved, &run("json").stdout).expect("write saved json");
        assert_eq!(
            report_from(&saved, root),
            direct,
            "{selection:?}: report --from must match direct combined SARIF"
        );
    }
}
