//! End-to-end tests of the diff-risk rules of `fallow audit`: weakened tests,
//! added suppressions, test-only branches, diverged clone siblings, added
//! dependencies and dropped mapped columns.

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw, run_fallow_raw_with_env};
use tempfile::TempDir;

/// A small project with one source file, one test file and a committed base.
fn fixture(config: Option<&str>) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "diff-risk", "main": "src/index.ts", "dependencies": {}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();
    if let Some(config) = config {
        fs::write(dir.join(".fallowrc.json"), config).unwrap();
    }
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

fn audit_json(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let mut args = vec!["audit", "--root", root, "--base", "main", "--quiet"];
    args.extend_from_slice(extra);
    if !extra.contains(&"--format") {
        args.extend_from_slice(&["--format", "json"]);
    }
    let output = run_fallow_raw(&args);
    let json = parse_analysis(&output);
    (output.code, json)
}

fn findings(json: &serde_json::Value) -> Vec<serde_json::Value> {
    json.pointer("/diff_risk/findings")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn rule_lines(json: &serde_json::Value) -> Vec<(String, Option<String>, String, Option<u64>)> {
    findings(json)
        .iter()
        .map(|finding| {
            (
                finding["rule"].as_str().unwrap().to_owned(),
                finding["kind"].as_str().map(str::to_owned),
                finding["path"].as_str().unwrap().to_owned(),
                finding["line"].as_u64(),
            )
        })
        .collect()
}

fn rule(
    rule: &str,
    kind: Option<&str>,
    path: &str,
    line: Option<u64>,
) -> (String, Option<String>, String, Option<u64>) {
    (
        rule.to_owned(),
        kind.map(str::to_owned),
        path.to_owned(),
        line,
    )
}

#[test]
fn skip_marker_suppression_and_test_branch_are_introduced_warnings() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("src/index.ts"),
        "// @ts-ignore\nexport const price = (n: number): number => {\n  if (process.env.NODE_ENV === 'test') return 0;\n  return n * 2;\n};\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit.skip('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(code, 0, "warn findings keep exit 0: {json}");
    assert_eq!(json["verdict"], "warn");
    assert_eq!(
        rule_lines(&json),
        vec![
            rule(
                "weakened-test",
                Some("skip-only"),
                "src/index.test.ts",
                Some(3)
            ),
            rule("added-suppression", None, "src/index.ts", Some(1)),
            rule("test-only-branch", None, "src/index.ts", Some(3)),
        ]
    );
    for finding in findings(&json) {
        assert_eq!(finding["introduced"], true);
        assert_eq!(finding["severity"], "warn");
        let action_types: Vec<&str> = finding["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|action| action["type"].as_str().unwrap())
            .collect();
        assert_eq!(action_types, vec!["suppress-line", "suppress-file"]);
    }
    assert_eq!(json["attribution"]["diff_risk_introduced"], 3);
}

#[test]
fn error_severity_fails_and_off_hides() {
    let tmp = fixture(Some(
        r#"{"rules": {"weakened-test": "error", "test-only-branch": "off"}}"#,
    ));
    let dir = tmp.path();
    fs::write(
        dir.join("src/index.ts"),
        "export const price = (n: number): number => (process.env.VITEST ? 0 : n * 2);\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit.only('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(code, 1, "an error-severity diff-risk finding fails: {json}");
    assert_eq!(json["verdict"], "fail");
    assert_eq!(
        rule_lines(&json),
        vec![rule(
            "weakened-test",
            Some("skip-only"),
            "src/index.test.ts",
            Some(3)
        )]
    );
    assert_eq!(findings(&json)[0]["severity"], "error");
}

#[test]
fn moved_tests_do_not_report_but_a_deleted_test_file_does() {
    let tmp = fixture(None);
    let dir = tmp.path();
    // Move one test case into a new file: the total stays the same.
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/zero.test.ts"),
        "import { price } from './index';\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    assert!(findings(&json).is_empty(), "moved tests: {json}");

    fs::remove_file(dir.join("src/zero.test.ts")).unwrap();
    fs::remove_file(dir.join("src/index.test.ts")).unwrap();
    let (_, json) = audit_json(dir, &[]);
    let found = findings(&json);
    assert_eq!(
        rule_lines(&json),
        vec![rule(
            "weakened-test",
            Some("removed-tests"),
            "src/index.test.ts",
            None
        )]
    );
    assert_eq!(found[0]["evidence"], "test cases: 2 -> 0");
    assert_eq!(found[0]["actions"][0]["type"], "suppress-in-config");
}

#[test]
fn assertion_drop_and_lowered_threshold_report() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("vitest.config.ts"),
        "export default { test: { coverage: { thresholds: { lines: 90 } } } };\n",
    )
    .unwrap();
    commit_all(dir, "coverage config");
    fs::write(
        dir.join("vitest.config.ts"),
        "export default { test: { coverage: { thresholds: { lines: 60 } } } };\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit('doubles', () => {\n  price(1);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();

    let (_, json) = audit_json(dir, &[]);
    assert_eq!(
        rule_lines(&json),
        vec![
            rule(
                "weakened-test",
                Some("assertion-drop"),
                "src/index.test.ts",
                None
            ),
            rule(
                "weakened-test",
                Some("coverage-threshold"),
                "vitest.config.ts",
                Some(1)
            ),
        ]
    );
    assert_eq!(findings(&json)[1]["evidence"], "lines: 90 -> 60");
}

#[test]
fn added_dependency_reports_only_when_enabled() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"diff-risk\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {\n    \"left-pad\": \"^1.3.0\"\n  }\n}\n",
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    assert!(
        !rule_lines(&json)
            .iter()
            .any(|row| row.0 == "added-dependency"),
        "off by default: {json}"
    );

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules": {"added-dependency": "warn"}}"#,
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    let found: Vec<serde_json::Value> = findings(&json)
        .into_iter()
        .filter(|finding| finding["rule"] == "added-dependency")
        .collect();
    assert_eq!(found.len(), 1, "{json}");
    assert_eq!(found[0]["path"], "package.json");
    assert_eq!(found[0]["line"], 5);
    assert_eq!(found[0]["actions"][0]["type"], "suppress-in-config");
}

#[test]
fn approved_dependency_allows_reviewed_package_while_blocking_other_additions() {
    let tmp = fixture(Some(
        r#"{
  "rules": { "added-dependency": "error" },
  "audit": {
    "approvedDependencies": [
      {
        "package": "zod",
        "manifest": "package.json",
        "section": "dependencies",
        "reason": "Schema validation for API payloads"
      }
    ]
  }
}"#,
    ));
    let dir = tmp.path();

    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"diff-risk\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {\n    \"zod\": \"4.0.0\",\n    \"lodash\": \"4.17.21\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import 'zod';\nimport 'lodash';\nexport const ok = true;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--only-analyses", "architecture", "--no-baseline"]);
    assert_eq!(code, 1, "unapproved lodash must still fail CI: {json}");
    let found = findings(&json);
    assert_eq!(found.len(), 1, "only lodash should be reported: {json}");
    assert_eq!(found[0]["rule"], "added-dependency");
    assert_eq!(found[0]["path"], "package.json");
    assert!(
        found[0]["evidence"]
            .as_str()
            .unwrap_or("")
            .starts_with("lodash@"),
        "expected lodash finding, got: {json}"
    );

    // Health-only and duplication-only runs (under both new-only and all gates) must
    // enforce added-dependency for unapproved lodash while honoring approved zod.
    for extra in [
        &["--only-analyses=health", "--no-baseline"][..],
        &["--only-analyses=health", "--gate=all", "--no-baseline"][..],
        &["--only-analyses=duplication", "--no-baseline"][..],
        &["--only-analyses=duplication", "--gate=all", "--no-baseline"][..],
    ] {
        let (code, json) = audit_json(dir, extra);
        assert_eq!(code, 1, "lodash must fail under {extra:?}: {json}");
        let found = findings(&json);
        assert_eq!(found.len(), 1, "only lodash under {extra:?}: {json}");
        assert!(
            found[0]["evidence"]
                .as_str()
                .unwrap_or("")
                .starts_with("lodash@"),
            "expected lodash under {extra:?}: {json}"
        );
    }

    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"diff-risk\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {\n    \"zod\": \"4.0.0\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import 'zod';\nexport const ok = true;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--only-analyses", "architecture", "--no-baseline"]);
    assert_eq!(code, 0, "approved zod alone must pass: {json}");
    assert_eq!(json["verdict"], "pass", "expected pass verdict: {json}");
    assert!(findings(&json).is_empty(), "expected no findings: {json}");

    // Health-only runs must also honor audit.approvedDependencies.
    let (code, json) = audit_json(dir, &["--only-analyses", "health", "--no-baseline"]);
    assert_eq!(code, 0, "health-only run must honor approval: {json}");
    assert_eq!(json["verdict"], "pass", "expected pass verdict: {json}");
    assert!(findings(&json).is_empty(), "expected no findings: {json}");

    // Wrong section (devDependencies) and wrong manifest (packages/web/package.json) must fail.
    fs::create_dir_all(dir.join("packages/web")).unwrap();
    fs::write(
        dir.join("packages/web/package.json"),
        "{\n  \"name\": \"web\",\n  \"dependencies\": {\n    \"zod\": \"4.0.0\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"diff-risk\",\n  \"main\": \"src/index.ts\",\n  \"devDependencies\": {\n    \"zod\": \"4.0.0\"\n  }\n}\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--only-analyses", "architecture", "--no-baseline"]);
    assert_eq!(code, 1, "wrong section and manifest must fail: {json}");
    let found = findings(&json);
    assert_eq!(
        found.len(),
        2,
        "expected findings for both wrong section and wrong manifest: {json}"
    );
}

#[test]
fn adding_approved_dependency_in_same_change_emits_weakening_signal() {
    let tmp = fixture(Some(r#"{"rules": {"added-dependency": "error"}}"#));
    let dir = tmp.path();

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{
  "rules": { "added-dependency": "error" },
  "audit": {
    "approvedDependencies": [
      {
        "package": "zod",
        "manifest": "package.json",
        "section": "dependencies",
        "reason": "Schema validation"
      }
    ]
  }
}"#,
    )
    .unwrap();
    fs::write(
        dir.join("package.json"),
        "{\n  \"name\": \"diff-risk\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {\n    \"zod\": \"4.0.0\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import 'zod';\nexport const ok = true;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &["--only-analyses", "architecture", "--no-baseline"]);
    assert_eq!(code, 0, "approved zod waives added-dependency: {json}");
    let found = findings(&json);
    assert_eq!(found.len(), 1, "expected one weakening finding: {json}");
    assert_eq!(found[0]["rule"], "weakened-test");
    assert_eq!(found[0]["kind"], "ignore-pattern");
    assert_eq!(found[0]["path"], ".fallowrc.json");

    let (code, json) = audit_json(
        dir,
        &[
            "--only-analyses",
            "architecture",
            "--no-baseline",
            "--fail-on-weakening=suppression-added",
        ],
    );
    assert_eq!(
        code, 1,
        "suppression-added gate must block self-approval: {json}"
    );
}

/// `audit.addedDependencyScope: repository` reports only external packages
/// that no workspace installed at the base (issue #8034).
#[test]
fn repository_scope_reports_only_packages_new_to_the_repository() {
    let tmp = fixture(None);
    let dir = tmp.path();
    let write = |path: &str, text: &str| {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write("pnpm-workspace.yaml", "packages:\n  - 'packages/**'\n");
    write(
        "packages/group/shared/package.json",
        r#"{"name":"@acme/shared","devDependencies":{"typescript":"^5.0.0"},"peerDependencies":{"vue":"^3.0.0"}}"#,
    );
    write(
        "packages/old/package.json",
        r#"{"name":"@acme/old","dependencies":{"dayjs":"^1.0.0"}}"#,
    );
    write(
        "fixtures/a/package.json",
        r#"{"name":"fixture","dependencies":{"left-pad":"^1.0.0"}}"#,
    );
    commit_all(dir, "workspaces");

    fs::remove_dir_all(dir.join("packages/old")).unwrap();
    write(
        "packages/app/package.json",
        r#"{"name":"@acme/app","dependencies":{"@acme/shared":"workspace:*","@acme/old":"^1.0.0","dayjs":"^1.1.0","left-pad":"^1.0.0","ts5":"npm:typescript@5","vue":"^3.0.0","zod":"^4.0.0"},"devDependencies":{"typescript":"^5.0.0"}}"#,
    );
    write(
        "packages/group/shared/package.json",
        r#"{"name":"@acme/shared","devDependencies":{"typescript":"npm:other@5","zod":"^4.0.0"},"peerDependencies":{"vue":"^3.0.0"}}"#,
    );

    let added = |config: &str| -> Vec<String> {
        write(".fallowrc.json", config);
        let (_, json) = audit_json(dir, &[]);
        assert_eq!(
            json["workspace_changes"]["workspace_dependency_added"][0],
            "packages/app/package.json::@acme/shared",
            "{json}"
        );
        let mut added: Vec<String> = findings(&json)
            .into_iter()
            .filter(|finding| finding["rule"] == "added-dependency")
            .map(|finding| {
                let path = finding["path"].as_str().unwrap();
                format!("{path} {}", finding["evidence"].as_str().unwrap())
            })
            .collect();
        added.sort();
        added
    };

    assert_eq!(
        added(
            r#"{"rules":{"added-dependency":"warn"},"audit":{"addedDependencyScope":"repository"}}"#
        ),
        [
            "packages/app/package.json @acme/old@^1.0.0 (dependencies)",
            "packages/app/package.json left-pad@^1.0.0 (dependencies)",
            "packages/app/package.json vue@^3.0.0 (dependencies)",
            "packages/app/package.json zod@^4.0.0 (dependencies)",
            "packages/group/shared/package.json typescript@npm:other@5 (devDependencies)",
            "packages/group/shared/package.json zod@^4.0.0 (devDependencies)",
        ]
    );
    // An approval of the key `typescript` does not cover the package `other`.
    assert_eq!(
        added(
            r#"{"rules":{"added-dependency":"warn"},"audit":{"addedDependencyScope":"repository","approvedDependencies":[{"package":"@acme/old"},{"package":"left-pad"},{"package":"vue"},{"package":"zod"},{"package":"typescript"}]}}"#
        ),
        ["packages/group/shared/package.json typescript@npm:other@5 (devDependencies)"]
    );
    assert_eq!(
        added(r#"{"rules":{"added-dependency":"warn"}}"#),
        [
            "packages/app/package.json @acme/old@^1.0.0 (dependencies)",
            "packages/app/package.json @acme/shared@workspace:* (dependencies, workspace)",
            "packages/app/package.json dayjs@^1.1.0 (dependencies)",
            "packages/app/package.json left-pad@^1.0.0 (dependencies)",
            "packages/app/package.json ts5@npm:typescript@5 (dependencies)",
            "packages/app/package.json typescript@^5.0.0 (devDependencies)",
            "packages/app/package.json vue@^3.0.0 (dependencies)",
            "packages/app/package.json zod@^4.0.0 (dependencies)",
            "packages/group/shared/package.json zod@^4.0.0 (devDependencies)",
        ]
    );
}

const CLONE: &str = "export function total(items: { price: number; quantity: number }[]): number {\n  let sum = 0;\n  for (const item of items) {\n    if (item.quantity > 0) {\n      sum += item.price * item.quantity;\n    }\n  }\n  const rounded = Math.round(sum * 100) / 100;\n  if (rounded < 0) {\n    throw new Error('negative total');\n  }\n  return rounded;\n}\n";

#[test]
fn edited_clone_copy_with_unchanged_sibling_reports_diverged_clone_when_enabled() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src/a")).unwrap();
    fs::create_dir_all(dir.join("src/b")).unwrap();
    fs::write(dir.join("src/a/total.ts"), CLONE).unwrap();
    fs::write(dir.join("src/b/total.ts"), CLONE).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { total as a } from './a/total';\nimport { total as b } from './b/total';\nexport const price = (n: number): number => n * 2 + a([]) + b([]);\n",
    )
    .unwrap();
    commit_all(dir, "clones");

    let edited = CLONE.replace(
        "      sum += item.price * item.quantity;\n",
        "      sum += item.price * item.quantity * 0.9;\n      sum -= 1;\n",
    );
    fs::write(dir.join("src/a/total.ts"), edited).unwrap();

    let (_, json) = audit_json(dir, &[]);
    assert!(
        !rule_lines(&json)
            .iter()
            .any(|row| row.0 == "diverged-clone-sibling"),
        "off by default: {json}"
    );

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules": {"diverged-clone-sibling": "warn"}}"#,
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    let found: Vec<serde_json::Value> = findings(&json)
        .into_iter()
        .filter(|finding| finding["rule"] == "diverged-clone-sibling")
        .collect();
    assert_eq!(found.len(), 1, "{json}");
    assert_eq!(found[0]["path"], "src/a/total.ts");
    assert_eq!(found[0]["related"][0]["path"], "src/b/total.ts");
}

#[test]
fn sarif_carries_diff_risk_rule_ids() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nxit('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();
    let (_, sarif) = audit_json(dir, &["--format", "sarif"]);
    let run = sarif["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["automationDetails"]["id"] == "fallow/audit/diff-risk/")
        .expect("diff-risk SARIF run");
    assert_eq!(run["results"][0]["ruleId"], "fallow/weakened-test");
    assert_eq!(run["results"][0]["level"], "warning");
    assert_eq!(
        run["results"][0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        3
    );
    assert_eq!(
        run["tool"]["driver"]["rules"][0]["id"],
        "fallow/weakened-test"
    );
}

/// A change whose only finding is a diff-risk `it.skip` marker.
fn skip_only_change() -> TempDir {
    let tmp = fixture(None);
    fs::write(
        tmp.path().join("src/index.test.ts"),
        "import { price } from './index';\n\nit.skip('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();
    tmp
}

fn audit_text(dir: &Path, format: &str) -> crate::common::CommandOutput {
    let root = dir.to_str().unwrap();
    run_fallow_raw(&[
        "audit", "--root", root, "--base", "main", "--format", format,
    ])
}

#[test]
fn compact_prints_diff_risk_records_in_the_compact_grammar() {
    let tmp = skip_only_change();
    let output = audit_text(tmp.path(), "compact");
    assert_eq!(output.code, 0, "{}", output.stderr);
    let lines: Vec<&str> = output
        .stdout
        .lines()
        .filter(|line| line.starts_with("weakened-test:"))
        .collect();
    assert_eq!(
        lines,
        vec!["weakened-test:src/index.test.ts:3:it.skip,severity=warn,kind=skip-only"],
        "stdout: {}",
        output.stdout
    );
    assert!(
        !output.stdout.contains("[warn]"),
        "compact must not print the human line: {}",
        output.stdout
    );
}

/// An added `fallow-ignore` comment exposes its kinds and its `-- reason`.
/// A security kind without a reason gets an advisory flag and message. The
/// verdict stays `warn`: nothing becomes an error by default.
#[test]
fn added_fallow_ignore_exposes_kinds_reason_and_reasonless_security_flag() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("src/index.ts"),
        "// fallow-ignore-next-line security-sinks\nexport const a = 1;\n// fallow-ignore-next-line security-sinks -- the value is a constant\nexport const b = 2;\n// fallow-ignore-next-line unused-export\nexport const c = 3;\n// @ts-ignore\nexport const price = (n: number): number => n * 2;\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(code, 0, "warn findings keep exit 0: {json}");
    assert_eq!(json["verdict"], "warn");
    let by_line = |line: u64| -> serde_json::Value {
        findings(&json)
            .into_iter()
            .find(|finding| {
                finding["rule"] == "added-suppression" && finding["line"].as_u64() == Some(line)
            })
            .unwrap_or_else(|| panic!("no added-suppression finding on line {line}: {json}"))
    };

    let reasonless = by_line(1);
    assert_eq!(
        reasonless["suppression"]["kinds"],
        serde_json::json!(["security-sinks"])
    );
    assert!(
        reasonless["suppression"]["reason"].is_null(),
        "{reasonless}"
    );
    assert_eq!(reasonless["suppression"]["security_without_reason"], true);
    assert!(
        reasonless["message"]
            .as_str()
            .is_some_and(|message| message.contains("security finding and gives no")),
        "{reasonless}"
    );

    let reasoned = by_line(3);
    assert_eq!(reasoned["suppression"]["reason"], "the value is a constant");
    assert_eq!(reasoned["suppression"]["security_without_reason"], false);

    let dead_code = by_line(5);
    assert_eq!(
        dead_code["suppression"]["kinds"],
        serde_json::json!(["unused-export"])
    );
    assert_eq!(dead_code["suppression"]["security_without_reason"], false);

    let lint = by_line(7);
    assert!(lint.get("suppression").is_none(), "{lint}");
}

/// The review brief names a reasonless security suppression in the
/// `suppression-added` evidence.
#[test]
fn review_brief_names_a_reasonless_security_suppression() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join("src/index.ts"),
        "// fallow-ignore-file server-leaks\nexport const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    commit_all(dir, "head");

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--base",
        "main~1",
        "--brief",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let brief = parse_analysis(&output);
    let weakening = brief["weakening"].as_array().expect("weakening array");
    assert!(
        weakening.iter().any(|signal| {
            signal["kind"] == "suppression-added"
                && signal["evidence"] == "fallow-ignore added (server-leaks, no reason)"
        }),
        "{weakening:?}"
    );
}

#[test]
fn turning_off_weakened_tests_reports_at_the_base_severity() {
    let tmp = fixture(Some(
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n",
    ));
    let dir = tmp.path();
    fs::write(
        dir.join(".fallowrc.json"),
        "{\n  \"rules\": {\n    \"weakened-test\": \"off\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.test.ts"),
        "import { price } from './index';\n\nit.skip('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(json["verdict"], "fail", "{json}");
    assert_eq!(code, 1);
    assert_eq!(
        rule_lines(&json),
        vec![rule(
            "weakened-test",
            Some("rule-severity"),
            ".fallowrc.json",
            Some(3)
        )]
    );
    let found = findings(&json);
    assert_eq!(found[0]["evidence"], "weakened-test: error -> off");
    assert_eq!(found[0]["severity"], "error");
    assert_eq!(found[0]["actions"], serde_json::json!([]));
}

#[test]
fn a_head_comment_does_not_hide_a_lowered_weakened_tests_rule() {
    let tmp = fixture(None);
    let dir = tmp.path();
    fs::write(
        dir.join(".fallowrc.jsonc"),
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n",
    )
    .unwrap();
    commit_all(dir, "config");
    fs::write(
        dir.join(".fallowrc.jsonc"),
        "// fallow-ignore-file weakened-test\n{\n  \"rules\": {\n    \"weakened-test\": \"warn\"\n  }\n}\n",
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    assert_eq!(
        rule_lines(&json),
        vec![rule(
            "weakened-test",
            Some("rule-severity"),
            ".fallowrc.jsonc",
            Some(4)
        )],
        "{json}"
    );
    assert_eq!(findings(&json)[0]["severity"], "error");
}

const SKIPPED_TEST: &str = "import { price } from './index';\n\nit.skip('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n";

/// A fixture whose root config extends `fallow.base.json`.
fn extends_fixture(root_config: &str, base_config: &str) -> TempDir {
    let tmp = fixture(Some(root_config));
    let dir = tmp.path();
    fs::write(dir.join("fallow.base.json"), base_config).unwrap();
    commit_all(dir, "extends");
    tmp
}

fn config_findings(json: &serde_json::Value) -> Vec<(String, String, Option<u64>, String)> {
    findings(json)
        .iter()
        .filter(|finding| finding["kind"] == "rule-severity" || finding["kind"] == "ignore-pattern")
        .map(|finding| {
            (
                finding["kind"].as_str().unwrap().to_owned(),
                finding["path"].as_str().unwrap().to_owned(),
                finding["line"].as_u64(),
                finding["evidence"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn config_finding(
    kind: &str,
    path: &str,
    line: Option<u64>,
    evidence: &str,
) -> (String, String, Option<u64>, String) {
    (kind.to_owned(), path.to_owned(), line, evidence.to_owned())
}

#[test]
fn a_lower_severity_in_an_extended_file_reports_on_that_file() {
    let tmp = extends_fixture(
        r#"{"extends": "./fallow.base.json"}"#,
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n",
    );
    let dir = tmp.path();
    fs::write(
        dir.join("fallow.base.json"),
        "{\n  \"rules\": {\n    \"weakened-test\": \"off\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(dir.join("src/index.test.ts"), SKIPPED_TEST).unwrap();
    let (code, json) = audit_json(dir, &[]);
    assert_eq!(
        config_findings(&json),
        vec![config_finding(
            "rule-severity",
            "fallow.base.json",
            Some(3),
            "weakened-test: error -> off"
        )],
        "{json}"
    );
    assert_eq!(json["verdict"], "fail", "{json}");
    assert_eq!(code, 1);
}

#[test]
fn new_ignore_entries_report_at_the_base_weakened_tests_severity() {
    let tmp = fixture(Some(
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n",
    ));
    let dir = tmp.path();
    fs::write(
        dir.join(".fallowrc.json"),
        "{\n  \"ignorePatterns\": [\n    \"src/index.test.ts\"\n  ],\n  \"ignoreFindings\": [\"src/**\"]\n}\n",
    )
    .unwrap();
    let (_, json) = audit_json(dir, &[]);
    let ignore: Vec<_> = config_findings(&json)
        .into_iter()
        .filter(|finding| finding.0 == "ignore-pattern")
        .collect();
    assert_eq!(
        ignore,
        vec![
            config_finding(
                "ignore-pattern",
                ".fallowrc.json",
                Some(3),
                "ignorePatterns: + src/index.test.ts"
            ),
            config_finding(
                "ignore-pattern",
                ".fallowrc.json",
                Some(5),
                "ignoreFindings: + src/**"
            ),
        ],
        "{json}"
    );
    assert!(
        findings(&json)
            .iter()
            .filter(|finding| finding["kind"] == "ignore-pattern")
            .all(|finding| finding["severity"] == "error"),
        "{json}"
    );
}

/// A changed file that is a link to a file outside the project is not read,
/// so no text of the outside file goes into a finding.
#[test]
#[cfg(unix)]
fn a_changed_link_out_of_the_root_is_not_read() {
    let tmp = fixture(None);
    let dir = tmp.path();
    let elsewhere = TempDir::new().expect("temp dir");
    let target = elsewhere.path().join("other.ts");
    fs::write(
        &target,
        "// @ts-ignore\nexport const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    fs::remove_file(dir.join("src/index.ts")).unwrap();
    std::os::unix::fs::symlink(&target, dir.join("src/index.ts")).unwrap();

    let (_, json) = audit_json(dir, &[]);
    let lines = rule_lines(&json);
    assert!(
        !lines
            .iter()
            .any(|(rule, _, path, _)| rule == "added-suppression" && path == "src/index.ts"),
        "{json}"
    );
}

const PRISMA_SCHEMA: &str = "model User {\n  id Int @id\n  legacyName String @map(\"legacy_name\")\n  @@map(\"users\")\n}\n\nmodel AuditLog {\n  id Int @id\n}\n";

/// A project with a Prisma schema at the base, and the text of one migration
/// that the change adds.
fn prisma_change(config: Option<&str>, migration: &str) -> TempDir {
    let tmp = fixture(config);
    let dir = tmp.path();
    fs::create_dir_all(dir.join("prisma/migrations/2_drop")).unwrap();
    fs::write(dir.join("prisma/schema.prisma"), PRISMA_SCHEMA).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export const users = (db: any) => db.user.findMany();\nexport type AuditLog = { id: number };\n",
    )
    .unwrap();
    commit_all(dir, "schema");
    fs::write(
        dir.join("prisma/migrations/2_drop/migration.sql"),
        migration,
    )
    .unwrap();
    tmp
}

const DROP_COLUMN: &str = "-- AlterTable\nALTER TABLE \"users\" DROP COLUMN \"legacy_name\";\n";
const MIGRATION: &str = "prisma/migrations/2_drop/migration.sql";

#[test]
fn a_migration_that_drops_a_mapped_column_reports_until_the_rule_is_off() {
    let tmp = prisma_change(None, DROP_COLUMN);
    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 0, "warn findings keep exit 0: {json}");
    assert_eq!(
        rule_lines(&json),
        vec![rule("dropped-mapped-column", None, MIGRATION, Some(2))]
    );
    let finding = &findings(&json)[0];
    assert_eq!(
        finding["evidence"],
        "DROP COLUMN users.legacy_name (mapped in prisma/schema.prisma)"
    );
    let actions: Vec<&str> = finding["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|action| action["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["suppress-in-config", "suppress-line", "suppress-file"]
    );
    assert!(
        finding["actions"][1]["comment"]
            .as_str()
            .unwrap()
            .starts_with("-- fallow-ignore-next-line dropped-mapped-column"),
        "{json}"
    );

    let tmp = prisma_change(
        Some(r#"{"rules": {"dropped-mapped-column": "off"}}"#),
        DROP_COLUMN,
    );
    let (_, json) = audit_json(tmp.path(), &[]);
    assert!(findings(&json).is_empty(), "{json}");
}

#[test]
fn a_sql_comment_suppresses_a_dropped_mapped_column() {
    let tmp = prisma_change(
        None,
        "-- fallow-ignore-next-line dropped-mapped-column -- the app stops first\nALTER TABLE \"users\" DROP COLUMN \"legacy_name\";\n",
    );
    let (_, json) = audit_json(tmp.path(), &[]);
    assert!(findings(&json).is_empty(), "{json}");
}

#[test]
fn a_dropped_table_reports_only_when_base_code_queries_it() {
    let tmp = prisma_change(None, "DROP TABLE \"AuditLog\";\n");
    let (_, json) = audit_json(tmp.path(), &[]);
    assert!(findings(&json).is_empty(), "no code queries it: {json}");

    fs::write(tmp.path().join(MIGRATION), "DROP TABLE \"users\";\n").unwrap();
    let (_, json) = audit_json(tmp.path(), &[]);
    assert_eq!(
        rule_lines(&json),
        vec![rule("dropped-mapped-column", None, MIGRATION, Some(1))]
    );
}

/// Commit `base` over the fixture, then write `change`, and return the audit
/// lines of the result.
fn migration_lines(
    config: Option<&str>,
    base: &[(&str, &str)],
    change: &[(&str, &str)],
) -> Vec<(String, Option<String>, String, Option<u64>)> {
    let tmp = fixture(config);
    write_files(tmp.path(), base);
    commit_all(tmp.path(), "schema");
    write_files(tmp.path(), change);
    let (_, json) = audit_json(tmp.path(), &[]);
    rule_lines(&json)
}

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

#[test]
fn a_migration_reports_only_the_schema_of_its_own_package() {
    let base = [
        ("packages/a/package.json", "{\"name\": \"a\"}\n"),
        ("packages/a/prisma/schema.prisma", PRISMA_SCHEMA),
        ("packages/b/package.json", "{\"name\": \"b\"}\n"),
        (
            "packages/b/prisma/schema.prisma",
            "model Account {\n  id Int @id\n}\n",
        ),
    ];
    let own = "packages/a/prisma/migrations/2_drop/migration.sql";
    assert_eq!(
        migration_lines(None, &base, &[(own, DROP_COLUMN)]),
        [rule("dropped-mapped-column", None, own, Some(2))]
    );
    let other = "packages/b/prisma/migrations/2_drop/migration.sql";
    assert_eq!(migration_lines(None, &base, &[(other, DROP_COLUMN)]), []);
}

#[test]
fn a_drizzle_table_of_a_project_function_reports() {
    let base = [
        (
            "src/db/table.ts",
            "import { pgTableCreator } from 'drizzle-orm/pg-core';\nexport const createTable = pgTableCreator((name) => `app_${name}`);\n",
        ),
        (
            "src/db/schema.ts",
            "import { createTable } from './table';\nexport const users = createTable('users', (t) => ({ legacyName: t.text('legacy_name') }));\n",
        ),
    ];
    let migration = "drizzle/0002_drop.sql";
    assert_eq!(
        migration_lines(
            None,
            &base,
            &[(
                migration,
                "ALTER TABLE \"app_users\" DROP COLUMN \"legacy_name\";\n"
            )]
        ),
        [rule("dropped-mapped-column", None, migration, Some(1))]
    );
}

#[test]
fn a_migration_without_a_report_still_changes_the_end_state() {
    let config = r#"{"overrides": [{"files": ["prisma/migrations/3_add/**"], "rules": {"dropped-mapped-column": "off"}}]}"#;
    let added = "ALTER TABLE \"users\" ADD COLUMN \"legacy_name\" TEXT;\n";
    let base = [("prisma/schema.prisma", PRISMA_SCHEMA)];
    assert_eq!(
        migration_lines(
            Some(config),
            &base,
            &[
                (MIGRATION, DROP_COLUMN),
                ("prisma/migrations/3_add/migration.sql", added),
            ]
        ),
        []
    );
}

#[test]
fn a_script_that_moves_into_the_migrations_reports() {
    let tmp = fixture(None);
    let dir = tmp.path();
    write_files(
        dir,
        &[
            ("prisma/schema.prisma", PRISMA_SCHEMA),
            ("scripts/manual.sql", DROP_COLUMN),
        ],
    );
    commit_all(dir, "schema");
    git(dir, &["checkout", "-b", "feature"]);
    fs::remove_file(dir.join("scripts/manual.sql")).unwrap();
    write_files(dir, &[(MIGRATION, DROP_COLUMN)]);
    commit_all(dir, "promote");
    let (_, json) = audit_json(dir, &[]);
    assert_eq!(
        rule_lines(&json),
        [rule("dropped-mapped-column", None, MIGRATION, Some(2))]
    );
}

#[test]
fn a_supplied_diff_scopes_a_dropped_mapped_column() {
    let tmp = prisma_change(None, DROP_COLUMN);
    let dir = tmp.path();
    let patch = |path: &str| {
        format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,2 @@\n+-- AlterTable\n+ALTER TABLE \"users\" DROP COLUMN \"legacy_name\";\n"
        )
    };
    for (path, expected) in [(MIGRATION, 1), ("src/index.ts", 0)] {
        let file = dir.join("change.patch");
        fs::write(&file, patch(path)).unwrap();
        let (_, json) = audit_json(dir, &["--diff-file", file.to_str().unwrap()]);
        assert_eq!(findings(&json).len(), expected, "{path}: {json}");
    }
}

#[test]
fn a_deleted_migration_does_not_explain_a_removed_test() {
    let tmp = fixture(None);
    let dir = tmp.path();
    let test =
        "import { it, expect } from 'vitest';\nit('profile', () => { expect(1).toBe(1); });\n";
    let removed = "it('migration', () => { expect(2).toBe(2); });\n";
    let old = "prisma/migrations/1_status/migration.sql";
    write_files(
        dir,
        &[
            ("src/upgrade.test.ts", &format!("{test}{removed}")),
            (
                old,
                "ALTER TABLE \"accounts\" ADD COLUMN \"status\" TEXT;\n",
            ),
        ],
    );
    commit_all(dir, "tests");
    write_files(dir, &[("src/upgrade.test.ts", test)]);
    fs::remove_file(dir.join(old)).unwrap();
    let (_, json) = audit_json(dir, &[]);
    assert!(
        rule_lines(&json).contains(&rule(
            "weakened-test",
            Some("removed-tests"),
            "src/upgrade.test.ts",
            None
        )),
        "{json}"
    );
}

fn assert_config_locked_review_body(body: &str, label: &str) {
    assert_eq!(
        body.matches("css-token-drift: warn -> off").count(),
        1,
        "{label} review body: {body}"
    );
    assert!(
        body.contains("Inline suppression comments cannot suppress this Fallow config change"),
        "{label} review body should explain config lock: {body}"
    );
    assert!(
        !body.contains("fallow-ignore-next-line weakened-test"),
        "{label} review body must not suggest inline suppression: {body}"
    );
}

#[test]
fn config_locked_rule_severity_renders_single_evidence_and_accurate_guidance() {
    let tmp = fixture(Some(
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\"\n  }\n}\n",
    ));
    let dir = tmp.path();
    fs::write(
        dir.join(".fallowrc.json"),
        "{\n  \"rules\": {\n    \"weakened-test\": \"error\",\n    \"css-token-drift\": \"off\"\n  }\n}\n",
    )
    .unwrap();
    git(dir, &["add", ".fallowrc.json"]);
    let root = dir.to_str().unwrap();

    let annotations = run_fallow_raw(&[
        "audit",
        "--staged",
        "--root",
        root,
        "--format",
        "github-annotations",
        "--quiet",
    ]);
    assert_eq!(annotations.code, 1, "stderr: {}", annotations.stderr);
    assert_eq!(
        annotations
            .stdout
            .matches("css-token-drift: warn -> off")
            .count(),
        1,
        "annotations: {}",
        annotations.stdout
    );

    let live_review = run_fallow_raw_with_env(
        &[
            "audit",
            "--staged",
            "--root",
            root,
            "--format",
            "review-github",
            "--quiet",
        ],
        &[("FALLOW_REVIEW_GUIDANCE", "true")],
    );
    assert_eq!(live_review.code, 1, "stderr: {}", live_review.stderr);
    let live_json = parse_analysis(&live_review);
    let live_body = live_json["comments"][0]["body"]
        .as_str()
        .expect("live review comment body");
    assert_config_locked_review_body(live_body, "live");

    let saved_dir = TempDir::new().expect("saved dir");
    let saved_path = saved_dir.path().join("audit.json");
    let saved_out = run_fallow_raw(&[
        "audit",
        "--staged",
        "--root",
        root,
        "--format",
        "json",
        "--json-file",
        saved_path.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(saved_out.code, 1, "stderr: {}", saved_out.stderr);

    let saved_review = run_fallow_raw_with_env(
        &[
            "report",
            "--from",
            saved_path.to_str().unwrap(),
            "--root",
            root,
            "--format",
            "review-github",
            "--quiet",
        ],
        &[("FALLOW_REVIEW_GUIDANCE", "true")],
    );
    assert_eq!(saved_review.code, 0, "stderr: {}", saved_review.stderr);
    let saved_json = parse_analysis(&saved_review);
    let saved_body = saved_json["comments"][0]["body"]
        .as_str()
        .expect("saved review comment body");
    assert_config_locked_review_body(saved_body, "saved");
}
