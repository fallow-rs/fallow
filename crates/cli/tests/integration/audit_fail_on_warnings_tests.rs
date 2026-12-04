//! End-to-end tests of `fallow audit --fail-on-warnings` and the
//! `audit.failOnWarnings` config key (issue #5763).

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

const WARN_RULES: &str = r#"{"rules": {"unused-exports": "warn"}}"#;

/// A project whose base commit has no finding. `config` is the
/// `.fallowrc.json` of the base commit.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "fail-on-warnings", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { price } from './lib';\n\nexport const total = price(2);\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

/// Add an unused export to `src/lib.ts`: one introduced `warn` finding.
fn introduce_unused_export(dir: &Path) {
    fs::write(
        dir.join("src/lib.ts"),
        "export const price = (n: number): number => n * 2;\nexport const unusedRate = 3;\n",
    )
    .unwrap();
}

fn audit_json(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let mut args = vec![
        "audit", "--root", root, "--base", "main", "--quiet", "--format", "json",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output.code, json)
}

fn audit_human(dir: &Path, extra: &[&str]) -> (i32, String) {
    let root = dir.to_str().unwrap();
    let mut args = vec!["audit", "--root", root, "--base", "main"];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    (output.code, format!("{}{}", output.stdout, output.stderr))
}

#[test]
fn introduced_warn_finding_passes_without_the_flag() {
    let tmp = fixture(WARN_RULES);
    introduce_unused_export(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");
    assert_eq!(json["attribution"]["dead_code_introduced"], 1);
    assert_eq!(json["gate_outcomes"]["audit-verdict"]["status"], "warn");
}

#[test]
fn flag_fails_an_introduced_warn_finding() {
    let tmp = fixture(WARN_RULES);
    introduce_unused_export(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--fail-on-warnings"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["verdict"], "fail");
    let gate = &json["gate_outcomes"]["audit-verdict"];
    assert_eq!(gate["status"], "fail");
    assert_eq!(gate["enforced"], true);
    // The finding keeps its configured severity. Only the verdict changes.
    let export = &json["dead_code"]["unused_exports"][0];
    assert_eq!(export["effective_severity"], "warn", "{json}");
}

#[test]
fn flag_works_with_only_dead_code() {
    let tmp = fixture(WARN_RULES);
    introduce_unused_export(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--only", "dead-code", "--fail-on-warnings"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["verdict"], "fail");
}

#[test]
fn config_key_fails_and_no_flag_overrides_it() {
    let tmp =
        fixture(r#"{"rules": {"unused-exports": "warn"}, "audit": {"failOnWarnings": true}}"#);
    introduce_unused_export(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["verdict"], "fail");

    let (code, json) = audit_json(tmp.path(), &["--no-fail-on-warnings"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");
}

#[test]
fn flag_keeps_inherited_warn_findings_advisory_under_new_only() {
    let tmp = fixture(WARN_RULES);
    let dir = tmp.path();
    introduce_unused_export(dir);
    commit_all(dir, "unused export on the base");
    // Edit the file of the inherited finding, so the audit reads it.
    fs::write(
        dir.join("src/lib.ts"),
        "export const price = (n: number): number => n * 3;\nexport const unusedRate = 3;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--fail-on-warnings"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "pass");
    assert_eq!(json["attribution"]["dead_code_inherited"], 1, "{json}");
}

/// Diff-risk rules run also under `--only dead-code`, and several of them
/// are `warn` by default. The flag does not escalate them: a team can set a
/// diff-risk rule to `error` to gate on it.
#[test]
fn flag_does_not_escalate_diff_risk_warnings() {
    let tmp = fixture("{}");
    let dir = tmp.path();
    fs::write(
        dir.join("src/lib.ts"),
        "// @ts-ignore\nexport const price = (n: number): number => n * 2;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--fail-on-warnings"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");
    assert_eq!(json["attribution"]["diff_risk_introduced"], 1);
}

#[test]
fn human_verdict_line_names_the_flag() {
    let tmp = fixture(WARN_RULES);
    introduce_unused_export(tmp.path());

    let (code, text) = audit_human(tmp.path(), &["--fail-on-warnings"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("--fail-on-warnings"), "{text}");
}

/// A diff-risk `error` fails the audit also without the flag. The status
/// line then does not name `--fail-on-warnings` as the reason.
#[test]
fn human_verdict_line_omits_the_flag_when_a_diff_risk_error_fails_the_run() {
    let tmp = fixture(r#"{"rules": {"unused-exports": "warn", "added-suppression": "error"}}"#);
    fs::write(
        tmp.path().join("src/lib.ts"),
        "// @ts-ignore\nexport const price = (n: number): number => n * 2;\nexport const unusedRate = 3;\n",
    )
    .unwrap();

    let (code, text) = audit_human(tmp.path(), &["--fail-on-warnings"]);
    assert_eq!(code, 1, "{text}");
    assert!(!text.contains("fails under"), "{text}");
}

const CLONE: &str = "export function NAME(items, opts) {\n  const out = [];\n  for (const item of items) {\n    if (item.kind === 'alpha' && opts.includeAlpha) {\n      out.push({ id: item.id, label: item.name.toUpperCase(), score: item.score * 2 });\n    } else if (item.kind === 'beta' && opts.includeBeta) {\n      out.push({ id: item.id, label: item.name.toLowerCase(), score: item.score + 10 });\n    } else if (item.kind === 'gamma') {\n      out.push({ id: item.id, label: item.name.trim(), score: Math.max(0, item.score - 5) });\n    } else {\n      out.push({ id: item.id, label: String(item.name), score: 0 });\n    }\n  }\n  const total = out.reduce((sum, row) => sum + row.score, 0);\n  const sorted = out.sort((x, y) => y.score - x.score);\n  return { total, rows: sorted, count: sorted.length, empty: sorted.length === 0 };\n}\n";

/// The `introduced-clone-group` rule is `warn` by default, so a copied
/// function gives a `warn` verdict. The flag fails it.
#[test]
fn flag_fails_an_introduced_warn_clone_group() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "fail-on-warnings-clone", "type": "module", "main": "src/index.js"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.js"),
        "import { a } from './a.js';\nimport { b } from './b.js';\nconsole.log(a, b);\n",
    )
    .unwrap();
    fs::write(dir.join("src/a.js"), CLONE.replace("NAME", "a")).unwrap();
    fs::write(dir.join("src/b.js"), "export const b = () => 0;\n").unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "base");
    fs::write(dir.join("src/b.js"), CLONE.replace("NAME", "b")).unwrap();

    let (code, json) = audit_json(dir, &["--only", "dupes"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");

    let (code, json) = audit_json(dir, &["--only", "dupes", "--fail-on-warnings"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["verdict"], "fail");
}
