//! Table-driven exit-code matrix for gate-capable CLI commands.
//!
//! Each command row is verified across four core outcomes:
//! 1. Error findings or tripped gate -> expected non-zero exit code (`1`, `8` for
//!    `security --gate`, or `2` for `security survivors --require-verdict-for-each-candidate`).
//! 2. Clean project or passing gate -> exit `0`.
//! 3. Incomplete comparison or missing required input -> exit `2` with the expected
//!    diagnostic reason (never silently `0`).
//! 4. Invalid CLI flag / flag value or invalid config / malformed JSON input -> exit `2`
//!    with the expected diagnostic reason (never silently `0`).
//!
//! Commands that support `--report-only` are also checked to confirm `--report-only`
//! downgrades a gate failure (`1` or `8`) to `0` while keeping exit `2` intact.
//!
//! Note: `inspect` and `watch` only return a gate failure under `--type-aware-require complete`,
//! which requires the external type-aware sidecar and is tested in the type-aware suite.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{
    CommandOutput, commit_all, git, parse_json, remove_audit_caches_owned_by, run_fallow_raw,
};

/// One row of the gate exit-code matrix.
struct MatrixRow {
    name: &'static str,
    fail_args: Vec<String>,
    /// Expected non-zero exit code when the gate fails (`1`, `8`, or `2` for `security survivors`).
    expected_fail_code: i32,
    fail_root: String,
    expected_gate_key: Option<&'static str>,
    expected_fail_needle: Option<&'static str>,
    pass_args: Vec<String>,
    pass_root: String,
    incomplete_args: Vec<String>,
    incomplete_root: String,
    expected_incomplete_needle: &'static str,
    /// Arguments with an unknown CLI flag or invalid flag value (without `--root`).
    bad_flag_args: Vec<String>,
    expected_bad_flag_needle: &'static str,
    /// Arguments for an invalid config file or malformed JSON input (without `--root`).
    bad_config_args: Vec<String>,
    bad_config_root: String,
    expected_bad_config_needle: &'static str,
    supports_report_only: bool,
}

struct MatrixFixtures {
    clean: TempDir,
    invalid_cfg: TempDir,
    dead_fail: TempDir,
    arch_fail: TempDir,
    dup_fail: TempDir,
    health_fail: TempDir,
    audit_pass: TempDir,
    audit_fail: TempDir,
    sec_fail: TempDir,
    sec_fail_diff: String,
    clean_diff: String,
    mutation_fx: TempDir,
    flags_fx: TempDir,
    _survivors_fx: TempDir,
    flags_pass_bl: String,
    flags_fail_bl: String,
    dc_fresh_bl: String,
    dc_stale_bl: String,
    ew_pass_bl: String,
    ew_fail_bl: String,
    cand_path: String,
    verd_pass: String,
    verd_empty: String,
    verd_bad: String,
    missing_file: String,
}

impl MatrixFixtures {
    fn create() -> Self {
        let clean = make_clean_project();
        let invalid_cfg = make_invalid_config_project();
        let dead_fail = make_dead_code_fail_project();
        let arch_fail = make_architecture_fail_project();
        let dup_fail = make_duplication_fail_project();
        let health_fail = make_health_fail_project();
        let audit_pass = make_audit_git_project(false);
        let audit_fail = make_audit_git_project(true);
        let (sec_fail, sec_fail_diff) = make_security_fail_project();
        let clean_diff_path = clean.path().join("clean.diff");
        std::fs::write(
            &clean_diff_path,
            "diff --git a/src/index.ts b/src/index.ts\n--- a/src/index.ts\n+++ b/src/index.ts\n@@ -1,1 +1,1 @@\n-export const add = (a: number, b: number): number => a - b;\n+export const add = (a: number, b: number): number => a + b;\n",
        )
        .unwrap();
        let clean_diff = path_str(&clean_diff_path);
        let mutation_fx = make_mutation_project();
        let flags_fx = make_flags_project();
        let survivors_fx = TempDir::new().unwrap();

        let (flags_pass_bl, flags_fail_bl) = prepare_flags_baselines(&flags_fx);
        let (dc_fresh_bl, dc_stale_bl) = prepare_dead_code_baselines(&clean);
        let (ew_pass_bl, ew_fail_bl) = prepare_entry_weight_baselines(&clean);
        let (cand_path, verd_pass, verd_empty, verd_bad) =
            prepare_security_survivors_files(&survivors_fx, &path_str(sec_fail.path()));
        let missing_file = path_str(&clean.path().join("does-not-exist.json"));

        Self {
            clean,
            invalid_cfg,
            dead_fail,
            arch_fail,
            dup_fail,
            health_fail,
            audit_pass,
            audit_fail,
            sec_fail,
            sec_fail_diff,
            clean_diff,
            mutation_fx,
            flags_fx,
            _survivors_fx: survivors_fx,
            flags_pass_bl,
            flags_fail_bl,
            dc_fresh_bl,
            dc_stale_bl,
            ew_pass_bl,
            ew_fail_bl,
            cand_path,
            verd_pass,
            verd_empty,
            verd_bad,
            missing_file,
        }
    }

    fn clean_root(&self) -> String {
        path_str(self.clean.path())
    }

    fn invalid_cfg_root(&self) -> String {
        path_str(self.invalid_cfg.path())
    }
}

fn s(slice: &[&str]) -> Vec<String> {
    slice.iter().map(|part| (*part).to_owned()).collect()
}

fn path_str(path: &Path) -> String {
    path.to_str().expect("temp path is UTF-8").to_owned()
}

fn run_with_root(root: &str, args: &[String]) -> CommandOutput {
    let mut full: Vec<&str> = Vec::with_capacity(args.len() + 2);
    full.extend(["--root", root]);
    full.extend(args.iter().map(String::as_str));
    run_fallow_raw(&full)
}

fn assert_output_contains(out: &CommandOutput, needle: &str, label: &str) {
    assert!(
        out.stdout.contains(needle) || out.stderr.contains(needle),
        "{label}: expected output to contain `{needle}`.\nstdout: {}\nstderr: {}",
        out.stdout,
        out.stderr
    );
}

fn write_base_package(root: &Path, name: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        format!(r#"{{"name":"{name}","version":"1.0.0","private":true,"main":"src/index.ts"}}"#),
    )
    .unwrap();
}

fn make_clean_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-clean");
    std::fs::write(
        root.join("src/index.ts"),
        "export const add = (a: number, b: number): number => a + b;\n",
    )
    .unwrap();
    dir
}

fn make_invalid_config_project() -> TempDir {
    let dir = make_clean_project();
    std::fs::write(dir.path().join(".fallowrc.json"), "{ invalid json").unwrap();
    dir
}

fn make_dead_code_fail_project() -> TempDir {
    let dir = make_clean_project();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"error"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/orphan.ts"),
        "export const unused = 42;\n",
    )
    .unwrap();
    dir
}

fn make_architecture_fail_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-arch-fail");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"circular-dependency":"error"}}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export { a } from './a';\n").unwrap();
    std::fs::write(
        root.join("src/a.ts"),
        "import { b } from './b';\nexport const a = (): number => b + 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/b.ts"),
        "import { a } from './a';\nexport const b = 1;\nexport const callA = (): number => a();\n",
    )
    .unwrap();
    dir
}

fn make_duplication_fail_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-dup-fail");
    let body = "export const NAME = (rows: number[]): number => {\n  let total = 0;\n  for (const row of rows) {\n    if (row > 0) {\n      total += row * 2;\n    } else {\n      total -= row;\n    }\n  }\n  if (total > 100) {\n    total = total / 2;\n  }\n  return Math.round(total);\n};\n";
    std::fs::write(root.join("src/a.ts"), body.replace("NAME", "totalsA")).unwrap();
    std::fs::write(root.join("src/b.ts"), body.replace("NAME", "totalsB")).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "export { totalsA } from './a';\nexport { totalsB } from './b';\n",
    )
    .unwrap();
    dir
}

fn make_health_fail_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-health-fail");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"high-cyclomatic-complexity":"error","high-cognitive-complexity":"error"}}"#,
    )
    .unwrap();
    let mut body =
        String::from("export const classify = (a: number, b: number, c: string): string => {\n");
    for index in 0..12 {
        let _ = writeln!(
            body,
            "  if (a > {index} && b < {}) {{ if (c === 'k{index}') {{ return 'a{index}'; }} }}",
            index * 2
        );
    }
    body.push_str("  return 'none';\n};\n");
    std::fs::write(root.join("src/complex.ts"), body).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "export { classify } from './complex';\n",
    )
    .unwrap();
    dir
}

fn make_audit_git_project(dirty_orphan: bool) -> TempDir {
    let dir = make_clean_project();
    let root = dir.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"error"}}"#,
    )
    .unwrap();
    git(root, &["init"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    commit_all(root, "initial clean commit");
    if dirty_orphan {
        std::fs::write(root.join("src/introduced.ts"), "export const extra = 1;\n").unwrap();
    }
    dir
}

fn make_security_fail_project() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-sec-fail");
    std::fs::write(
        root.join("src/index.ts"),
        "'use client';\nexport const token = process.env.API_SECRET_TOKEN;\n",
    )
    .unwrap();
    let diff_path = root.join("pr.diff");
    std::fs::write(
        &diff_path,
        "diff --git a/src/index.ts b/src/index.ts\n--- a/src/index.ts\n+++ b/src/index.ts\n@@ -1,1 +1,2 @@\n 'use client';\n+export const token = process.env.API_SECRET_TOKEN;\n",
    )
    .unwrap();
    let diff_str = path_str(&diff_path);
    (dir, diff_str)
}

fn make_mutation_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-mutation");
    std::fs::write(
        root.join("src/index.ts"),
        "export const clamp = (x: number): number => (x > 0 ? x : 0);\n",
    )
    .unwrap();
    dir
}

fn make_flags_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_base_package(root, "matrix-flags");
    std::fs::write(
        root.join("src/index.ts"),
        "export const enabled = process.env.FEATURE_NEW_CHECKOUT === '1';\n",
    )
    .unwrap();
    dir
}

fn prepare_flags_baselines(project: &TempDir) -> (String, String) {
    let root = project.path();
    let pass_path = root.join("flags-pass-baseline.json");
    let fail_path = root.join("flags-fail-baseline.json");
    let pass_str = path_str(&pass_path);
    let save = run_with_root(
        &path_str(root),
        &s(&[
            "flags",
            "--retirement",
            "--flag-age",
            "off",
            "--save-regression-baseline",
            &pass_str,
            "--format",
            "json",
            "--quiet",
        ]),
    );
    assert_eq!(save.code, 0, "save flags baseline failed: {}", save.stderr);

    let mut shrunk: Value =
        serde_json::from_str(&std::fs::read_to_string(&pass_path).unwrap()).unwrap();
    shrunk["flags"]["distinct_flags"] = serde_json::json!(0);
    shrunk["flags"]["candidates"] = serde_json::json!(0);
    if let Some(by_reason) = shrunk["flags"]["by_reason"].as_object_mut() {
        for count in by_reason.values_mut() {
            *count = serde_json::json!(0);
        }
    }
    std::fs::write(&fail_path, serde_json::to_string(&shrunk).unwrap()).unwrap();
    (pass_str, path_str(&fail_path))
}

fn prepare_dead_code_baselines(clean_project: &TempDir) -> (String, String) {
    let root = clean_project.path();
    let fresh_path = root.join(".fallow-fresh-baseline.json");
    let stale_path = root.join(".fallow-stale-baseline.json");
    let fresh_str = path_str(&fresh_path);
    let save = run_with_root(
        &path_str(root),
        &s(&[
            "dead-code",
            "--no-cache",
            "--save-baseline",
            &fresh_str,
            "--format",
            "json",
            "--quiet",
        ]),
    );
    assert_eq!(
        save.code, 0,
        "save dead-code baseline failed: {}",
        save.stderr
    );

    let mut stale: Value =
        serde_json::from_str(&std::fs::read_to_string(&fresh_path).unwrap()).unwrap();
    stale["dead_code"]["unused_files"] = serde_json::json!(["src/removed.ts"]);
    std::fs::write(&stale_path, serde_json::to_string(&stale).unwrap()).unwrap();
    (fresh_str, path_str(&stale_path))
}

fn prepare_entry_weight_baselines(clean_project: &TempDir) -> (String, String) {
    let root = clean_project.path();
    let pass_path = root.join("entry-weight-pass.json");
    let fail_path = root.join("entry-weight-fail.json");
    let pass_str = path_str(&pass_path);
    let save = run_with_root(
        &path_str(root),
        &s(&[
            "project",
            "info",
            "--entry-weight",
            "--no-cache",
            "--save-regression-baseline",
            &pass_str,
            "--format",
            "json",
            "--quiet",
        ]),
    );
    assert_eq!(
        save.code, 0,
        "save entry-weight baseline failed: {}",
        save.stderr
    );

    let mut shrunk: Value =
        serde_json::from_str(&std::fs::read_to_string(&pass_path).unwrap()).unwrap();
    shrunk["entry_weight"]["entries"][0]["eager_bytes"] = serde_json::json!(1);
    std::fs::write(&fail_path, serde_json::to_string(&shrunk).unwrap()).unwrap();
    (pass_str, path_str(&fail_path))
}

fn prepare_security_survivors_files(
    dir: &TempDir,
    sec_fail_root: &str,
) -> (String, String, String, String) {
    let root = dir.path();
    let candidates = root.join("candidates.json");
    let verdicts_pass = root.join("verdicts-pass.json");
    let verdicts_empty = root.join("verdicts-empty.json");
    let verdicts_bad = root.join("verdicts-bad.json");

    let scan = run_with_root(
        sec_fail_root,
        &s(&["security", "--no-cache", "--format", "json", "--quiet"]),
    );
    assert_eq!(scan.code, 0, "security scan failed: {}", scan.stderr);
    std::fs::write(&candidates, &scan.stdout).unwrap();
    let scan_json = parse_json(&scan);
    let finding_id = scan_json["findings"][0]["finding_id"]
        .as_str()
        .or_else(|| scan_json["security_findings"][0]["finding_id"].as_str())
        .unwrap_or_else(|| {
            panic!("security scan should emit at least one finding_id: {scan_json}")
        });

    std::fs::write(
        &verdicts_pass,
        serde_json::json!([
            {
                "schema_version": "fallow-security-verdict/v1",
                "finding_id": finding_id,
                "verdict": "dismissed"
            }
        ])
        .to_string(),
    )
    .unwrap();
    std::fs::write(&verdicts_empty, "[]").unwrap();
    std::fs::write(&verdicts_bad, "{ not valid json").unwrap();

    (
        path_str(&candidates),
        path_str(&verdicts_pass),
        path_str(&verdicts_empty),
        path_str(&verdicts_bad),
    )
}

/// Build a matrix row for a standard analysis command that accepts `--baseline`,
/// `--no-cache`, `--format json --quiet`, `.fallowrc.json`, and `--report-only`.
fn standard_analysis_row(
    fx: &MatrixFixtures,
    name: &'static str,
    prefix: &[&str],
    fail_extra: &[&str],
    fail_root: &Path,
    gate_key: &'static str,
) -> MatrixRow {
    let with_common = |extra: &[&str]| -> Vec<String> {
        let mut out = s(prefix);
        out.extend(s(extra));
        out.extend(s(&["--no-cache", "--format", "json", "--quiet"]));
        out
    };
    let mut bad_flag = s(prefix);
    bad_flag.extend(s(&[
        "--nonexistent-matrix-flag",
        "--format",
        "json",
        "--quiet",
    ]));
    MatrixRow {
        name,
        fail_args: with_common(fail_extra),
        expected_fail_code: 1,
        fail_root: path_str(fail_root),
        expected_gate_key: Some(gate_key),
        expected_fail_needle: None,
        pass_args: with_common(fail_extra),
        pass_root: fx.clean_root(),
        incomplete_args: with_common(&["--baseline", &fx.missing_file]),
        incomplete_root: fx.clean_root(),
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: bad_flag,
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: with_common(&[]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn core_analysis_rows(fx: &MatrixFixtures) -> Vec<MatrixRow> {
    vec![
        standard_analysis_row(
            fx,
            "combined (bare fallow)",
            &[],
            &[],
            fx.dead_fail.path(),
            "error-severity-findings",
        ),
        standard_analysis_row(
            fx,
            "dead-code",
            &["dead-code"],
            &[],
            fx.dead_fail.path(),
            "error-severity-findings",
        ),
        standard_analysis_row(
            fx,
            "architecture",
            &["architecture"],
            &[],
            fx.arch_fail.path(),
            "error-severity-findings",
        ),
        standard_analysis_row(
            fx,
            "duplication",
            &["duplication"],
            &["--fail-on-findings"],
            fx.dup_fail.path(),
            "duplication-findings",
        ),
        standard_analysis_row(
            fx,
            "health",
            &["health", "--complexity"],
            &[],
            fx.health_fail.path(),
            "health-findings",
        ),
    ]
}

fn audit_row(fx: &MatrixFixtures) -> MatrixRow {
    let audit_pass_root = path_str(fx.audit_pass.path());
    MatrixRow {
        name: "audit",
        fail_args: s(&[
            "audit",
            "--base",
            "HEAD",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: path_str(fx.audit_fail.path()),
        expected_gate_key: Some("audit-verdict"),
        expected_fail_needle: None,
        pass_args: s(&[
            "audit",
            "--base",
            "HEAD",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: audit_pass_root.clone(),
        incomplete_args: s(&[
            "audit",
            "--base",
            "nonexistent-git-ref-matrix",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: audit_pass_root,
        expected_incomplete_needle: "nonexistent-git-ref-matrix",
        bad_flag_args: s(&[
            "audit",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&["audit", "--no-cache", "--format", "json", "--quiet"]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn security_advisory_row(fx: &MatrixFixtures) -> MatrixRow {
    MatrixRow {
        name: "security (advisory)",
        fail_args: s(&[
            "security",
            "--no-cache",
            "--fail-on-findings",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: path_str(fx.sec_fail.path()),
        expected_gate_key: Some("security-advisory"),
        expected_fail_needle: None,
        pass_args: s(&[
            "security",
            "--no-cache",
            "--fail-on-findings",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: fx.clean_root(),
        incomplete_args: s(&[
            "security",
            "--no-cache",
            "--changed-since",
            "nonexistent-git-ref-matrix",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: path_str(fx.audit_pass.path()),
        expected_incomplete_needle: "git-failed",
        bad_flag_args: s(&[
            "security",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&["security", "--no-cache", "--format", "json", "--quiet"]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn security_gate_row(fx: &MatrixFixtures) -> MatrixRow {
    MatrixRow {
        name: "security --gate",
        fail_args: s(&[
            "security",
            "--gate",
            "new",
            "--diff-file",
            &fx.sec_fail_diff,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 8,
        fail_root: path_str(fx.sec_fail.path()),
        expected_gate_key: Some("security"),
        expected_fail_needle: None,
        pass_args: s(&[
            "security",
            "--gate",
            "new",
            "--diff-file",
            &fx.clean_diff,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: fx.clean_root(),
        incomplete_args: s(&[
            "security",
            "--gate",
            "new",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: fx.clean_root(),
        expected_incomplete_needle: "diff",
        bad_flag_args: s(&[
            "security",
            "--gate",
            "invalid-gate-mode",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "invalid value",
        bad_config_args: s(&[
            "security",
            "--gate",
            "new",
            "--diff-file",
            &fx.clean_diff,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn security_survivors_row(fx: &MatrixFixtures) -> MatrixRow {
    let clean_root = fx.clean_root();
    MatrixRow {
        name: "security survivors",
        fail_args: s(&[
            "security",
            "survivors",
            "--candidates",
            &fx.cand_path,
            "--verdicts",
            &fx.verd_empty,
            "--require-verdict-for-each-candidate",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 2,
        fail_root: clean_root.clone(),
        expected_gate_key: None,
        expected_fail_needle: Some("missing verdicts"),
        pass_args: s(&[
            "security",
            "survivors",
            "--candidates",
            &fx.cand_path,
            "--verdicts",
            &fx.verd_pass,
            "--require-verdict-for-each-candidate",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: clean_root.clone(),
        incomplete_args: s(&[
            "security",
            "survivors",
            "--candidates",
            &fx.missing_file,
            "--verdicts",
            &fx.verd_pass,
            "--require-verdict-for-each-candidate",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: clean_root.clone(),
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: s(&[
            "security",
            "survivors",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&[
            "security",
            "survivors",
            "--candidates",
            &fx.cand_path,
            "--verdicts",
            &fx.verd_bad,
            "--format",
            "json",
            "--quiet",
        ]),
        bad_config_root: clean_root,
        expected_bad_config_needle: "verdict",
        supports_report_only: false,
    }
}

fn mutation_row(fx: &MatrixFixtures) -> MatrixRow {
    let mutation_root = path_str(fx.mutation_fx.path());
    MatrixRow {
        name: "mutation",
        fail_args: s(&[
            "mutation",
            "--all",
            "--allow-dirty",
            "--min-coverage",
            "50",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: mutation_root.clone(),
        expected_gate_key: Some("mutation-min-coverage"),
        expected_fail_needle: None,
        pass_args: s(&[
            "mutation",
            "--all",
            "--allow-dirty",
            "--min-coverage",
            "0",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: mutation_root.clone(),
        incomplete_args: s(&[
            "mutation",
            "--all",
            "--allow-dirty",
            "--compare",
            &fx.missing_file,
            "--fail-on-regression",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: mutation_root,
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: s(&[
            "mutation",
            "--all",
            "--allow-dirty",
            "--min-score",
            "120",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "min-score",
        bad_config_args: s(&[
            "mutation",
            "--all",
            "--allow-dirty",
            "--min-coverage",
            "50",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn flags_row(fx: &MatrixFixtures) -> MatrixRow {
    let flags_root = path_str(fx.flags_fx.path());
    MatrixRow {
        name: "flags",
        fail_args: s(&[
            "flags",
            "--retirement",
            "--flag-age",
            "off",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.flags_fail_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: flags_root.clone(),
        expected_gate_key: None,
        expected_fail_needle: None,
        pass_args: s(&[
            "flags",
            "--retirement",
            "--flag-age",
            "off",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.flags_pass_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: flags_root.clone(),
        incomplete_args: s(&[
            "flags",
            "--retirement",
            "--flag-age",
            "off",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.missing_file,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: flags_root,
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: s(&[
            "flags",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&["flags", "--no-cache", "--format", "json", "--quiet"]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn baselines_prune_row(fx: &MatrixFixtures) -> MatrixRow {
    let clean_root = fx.clean_root();
    MatrixRow {
        name: "config baselines prune --check",
        fail_args: s(&[
            "config",
            "baselines",
            "prune",
            "--check",
            "--dead-code-baseline",
            &fx.dc_stale_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: clean_root.clone(),
        expected_gate_key: None,
        expected_fail_needle: None,
        pass_args: s(&[
            "config",
            "baselines",
            "prune",
            "--check",
            "--dead-code-baseline",
            &fx.dc_fresh_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: clean_root.clone(),
        incomplete_args: s(&[
            "config",
            "baselines",
            "prune",
            "--check",
            "--dead-code-baseline",
            &fx.missing_file,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: clean_root,
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: s(&[
            "config",
            "baselines",
            "prune",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&[
            "config",
            "baselines",
            "prune",
            "--check",
            "--dead-code-baseline",
            &fx.dc_fresh_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn entry_weight_row(fx: &MatrixFixtures) -> MatrixRow {
    let clean_root = fx.clean_root();
    MatrixRow {
        name: "project info --entry-weight",
        fail_args: s(&[
            "project",
            "info",
            "--entry-weight",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.ew_fail_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_fail_code: 1,
        fail_root: clean_root.clone(),
        expected_gate_key: None,
        expected_fail_needle: None,
        pass_args: s(&[
            "project",
            "info",
            "--entry-weight",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.ew_pass_bl,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        pass_root: clean_root.clone(),
        incomplete_args: s(&[
            "project",
            "info",
            "--entry-weight",
            "--fail-on-regression",
            "--regression-baseline",
            &fx.missing_file,
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        incomplete_root: clean_root,
        expected_incomplete_needle: "does-not-exist.json",
        bad_flag_args: s(&[
            "project",
            "info",
            "--nonexistent-matrix-flag",
            "--format",
            "json",
            "--quiet",
        ]),
        expected_bad_flag_needle: "unexpected argument",
        bad_config_args: s(&[
            "project",
            "info",
            "--entry-weight",
            "--no-cache",
            "--format",
            "json",
            "--quiet",
        ]),
        bad_config_root: fx.invalid_cfg_root(),
        expected_bad_config_needle: ".fallowrc.json",
        supports_report_only: true,
    }
}

fn assert_matrix_row(row: &MatrixRow, clean_root: &str) {
    // 1. Error findings / tripped gate -> expected non-zero exit code (never 0).
    let fail_out = run_with_root(&row.fail_root, &row.fail_args);
    assert_eq!(
        fail_out.code, row.expected_fail_code,
        "[{}] fail case must exit {}, got {}.\nstdout: {}\nstderr: {}",
        row.name, row.expected_fail_code, fail_out.code, fail_out.stdout, fail_out.stderr
    );
    if let Some(needle) = row.expected_fail_needle {
        assert_output_contains(&fail_out, needle, &format!("[{}] fail case", row.name));
    }
    let fail_json = parse_json(&fail_out);
    if let Some(envelope_exit) = fail_json.get("exit_code").and_then(Value::as_i64) {
        assert_eq!(
            envelope_exit,
            i64::from(row.expected_fail_code),
            "[{}] JSON exit_code must match process exit code: {fail_json}",
            row.name
        );
    }
    if let Some(gate_key) = row.expected_gate_key {
        let gate = &fail_json["gate_outcomes"][gate_key];
        assert_eq!(
            gate["status"], "fail",
            "[{}] gate_outcomes[{gate_key}] must report fail: {}",
            row.name, fail_json["gate_outcomes"]
        );
        assert_eq!(
            gate["enforced"], true,
            "[{}] gate_outcomes[{gate_key}] must be enforced: {}",
            row.name, fail_json["gate_outcomes"]
        );
    }

    // 2. Clean project / passing gate -> exit 0.
    let pass_out = run_with_root(&row.pass_root, &row.pass_args);
    assert_eq!(
        pass_out.code, 0,
        "[{}] pass case must exit 0, got {}.\nstdout: {}\nstderr: {}",
        row.name, pass_out.code, pass_out.stdout, pass_out.stderr
    );
    let pass_json = parse_json(&pass_out);
    if let Some(envelope_exit) = pass_json.get("exit_code").and_then(Value::as_i64) {
        assert_eq!(
            envelope_exit, 0,
            "[{}] JSON exit_code must be 0 on pass: {pass_json}",
            row.name
        );
    }
    if let Some(gate_key) = row.expected_gate_key {
        let gate = &pass_json["gate_outcomes"][gate_key];
        assert_eq!(
            gate["status"], "pass",
            "[{}] gate_outcomes[{gate_key}] must report pass on clean run: {}",
            row.name, pass_json["gate_outcomes"]
        );
    }

    // 3. Incomplete comparison / missing required input -> exit 2 with expected reason.
    let inc_out = run_with_root(&row.incomplete_root, &row.incomplete_args);
    assert_eq!(
        inc_out.code, 2,
        "[{}] incomplete/missing-input case must exit 2, got {}.\nstdout: {}\nstderr: {}",
        row.name, inc_out.code, inc_out.stdout, inc_out.stderr
    );
    assert_output_contains(
        &inc_out,
        row.expected_incomplete_needle,
        &format!("[{}] incomplete case", row.name),
    );

    // 4a. Invalid CLI flag or invalid flag value -> exit 2 with expected reason.
    let bad_flag_out = run_with_root(clean_root, &row.bad_flag_args);
    assert_eq!(
        bad_flag_out.code, 2,
        "[{}] invalid CLI flag must exit 2, got {}.\nstdout: {}\nstderr: {}",
        row.name, bad_flag_out.code, bad_flag_out.stdout, bad_flag_out.stderr
    );
    assert_output_contains(
        &bad_flag_out,
        row.expected_bad_flag_needle,
        &format!("[{}] bad flag case", row.name),
    );

    // 4b. Invalid config or malformed JSON input -> exit 2 with expected reason.
    let bad_cfg_out = run_with_root(&row.bad_config_root, &row.bad_config_args);
    assert_eq!(
        bad_cfg_out.code, 2,
        "[{}] invalid config must exit 2, got {}.\nstdout: {}\nstderr: {}",
        row.name, bad_cfg_out.code, bad_cfg_out.stdout, bad_cfg_out.stderr
    );
    assert_output_contains(
        &bad_cfg_out,
        row.expected_bad_config_needle,
        &format!("[{}] bad config case", row.name),
    );

    if row.supports_report_only {
        assert_report_only_invariant(row);
    }
}

fn assert_report_only_invariant(row: &MatrixRow) {
    let mut ro_fail_args = row.fail_args.clone();
    ro_fail_args.push("--report-only".to_owned());
    let ro_fail = run_with_root(&row.fail_root, &ro_fail_args);
    assert_eq!(
        ro_fail.code, 0,
        "[{}] --report-only must turn gate failure into exit 0, got {}.\nstdout: {}\nstderr: {}",
        row.name, ro_fail.code, ro_fail.stdout, ro_fail.stderr
    );
    if let Some(gate_key) = row.expected_gate_key {
        let ro_json = parse_json(&ro_fail);
        let gate = &ro_json["gate_outcomes"][gate_key];
        assert_eq!(
            gate["status"], "fail",
            "[{}] --report-only must keep gate status fail: {}",
            row.name, ro_json["gate_outcomes"]
        );
        assert_eq!(
            gate["enforced"], false,
            "[{}] --report-only must mark gate enforced=false: {}",
            row.name, ro_json["gate_outcomes"]
        );
    }

    let mut ro_inc_args = row.incomplete_args.clone();
    ro_inc_args.push("--report-only".to_owned());
    let ro_inc = run_with_root(&row.incomplete_root, &ro_inc_args);
    assert_eq!(
        ro_inc.code, 2,
        "[{}] --report-only must never turn incomplete/missing-input exit 2 into 0, got {}.\nstdout: {}\nstderr: {}",
        row.name, ro_inc.code, ro_inc.stdout, ro_inc.stderr
    );
}

#[test]
fn gate_exit_code_matrix_covers_core_gate_capable_cli_commands() {
    let fx = MatrixFixtures::create();
    let clean_root = fx.clean_root();

    let mut rows = core_analysis_rows(&fx);
    rows.extend([
        audit_row(&fx),
        security_advisory_row(&fx),
        security_gate_row(&fx),
        security_survivors_row(&fx),
        mutation_row(&fx),
        flags_row(&fx),
        baselines_prune_row(&fx),
        entry_weight_row(&fx),
    ]);

    for row in &rows {
        assert_matrix_row(row, &clean_root);
    }

    let _ = remove_audit_caches_owned_by(fx.audit_pass.path());
    let _ = remove_audit_caches_owned_by(fx.audit_fail.path());
}
