//! End-to-end integration tests for top-level `bannedDependencies` governance.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{CommandOutput, commit_all, git, parse_analysis, run_fallow_in_root};
use serde_json::Value;
use tempfile::TempDir;

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, content).expect("write fixture file");
}

fn run_policy_json(root: &Path) -> (CommandOutput, Value) {
    let args = [
        "--only-rules=policy-violation",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ];
    let out = run_fallow_in_root("architecture", root, &args);
    let json = parse_analysis(&out);
    (out, json)
}

fn write_manifest_and_source_fixture(root: &Path) {
    write(
        root,
        ".fallowrc.json",
        r#"{
            "bannedDependencies": {
                "moment": {
                    "reason": "Too large for bundles.",
                    "replacement": "date-fns"
                },
                "lodash": "Use native array methods or es-toolkit.",
                "@aws-sdk/client-s3": {
                    "reason": "Use internal storage client."
                },
                "child_process": "Use the sandboxed runner."
            }
        }"#,
    );
    write(
        root,
        "package.json",
        r#"{
  "name": "app",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "moment": "^2.30.0",
    "my-date": "npm:moment@^2.30.0",
    "lodash-es": "^4.17.21"
  },
  "devDependencies": {
    "lodash": "^4.17.21"
  },
  "peerDependencies": {
    "@aws-sdk/client-s3": "^3.0.0"
  },
  "optionalDependencies": {
    "moment": "^2.30.0"
  }
}
"#,
    );
    write(
        root,
        "src/index.ts",
        r"import { format, parse } from 'moment';
import get from 'lodash/get';
import { uniq } from 'lodash-es';
export { S3Client } from '@aws-sdk/client-s3';
const req = require('moment/locale/nl');
const dyn = () => import('lodash/merge');
const resolved = require.resolve('moment');
import denoMoment from 'npm:moment@2.30.0';
import cp from 'node:child_process';
export const keep = [format, parse, get, uniq, req, dyn, resolved, denoMoment, cp];
",
    );
}

#[test]
fn detects_manifest_sections_aliases_and_all_source_import_forms() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_manifest_and_source_fixture(root);

    let (out, json) = run_policy_json(root);
    assert_eq!(out.code, 1, "bannedDependencies default severity is error");

    // No rule-packs-not-configured diagnostic when bannedDependencies is active.
    let diags = json["workspace_diagnostics"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !diags
            .iter()
            .any(|d| d["kind"] == "rule-packs-not-configured"),
        "should not warn rule-packs-not-configured: {diags:?}"
    );

    let violations = json["policy_violations"].as_array().expect("violations");

    // Manifest findings: moment (dependencies), my-date -> npm:moment (dependencies),
    // lodash (devDependencies), @aws-sdk/client-s3 (peerDependencies), moment (optionalDependencies).
    // lodash-es must NOT match lodash.
    let manifest_matches: Vec<(&str, &str, u64)> = violations
        .iter()
        .filter(|v| v["path"] == "package.json")
        .map(|v| {
            (
                v["rule_id"].as_str().unwrap(),
                v["matched"].as_str().unwrap(),
                v["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        manifest_matches,
        vec![
            ("moment", "moment (dependencies)", 6),
            ("moment", "my-date -> npm:moment (dependencies)", 7),
            ("lodash", "lodash (devDependencies)", 11),
            (
                "@aws-sdk/client-s3",
                "@aws-sdk/client-s3 (peerDependencies)",
                14
            ),
            ("moment", "moment (optionalDependencies)", 17),
        ]
    );

    // Manifest finding has Fix action ONLY (no SuppressLine/SuppressFile) and structured suggested_target.
    let moment_manifest = violations
        .iter()
        .find(|v| v["path"] == "package.json" && v["matched"] == "moment (dependencies)")
        .unwrap();
    assert_eq!(moment_manifest["pack"], "banned-dependencies");
    assert_eq!(moment_manifest["kind"], "banned-dependency");
    assert_eq!(moment_manifest["severity"], "error");
    assert_eq!(
        moment_manifest["message"],
        "Too large for bundles. Use `date-fns` instead."
    );
    let actions = moment_manifest["actions"].as_array().unwrap();
    assert_eq!(
        actions.len(),
        1,
        "manifest finding omits inline suppressions"
    );
    assert_eq!(actions[0]["type"], "resolve-policy-violation");
    assert_eq!(actions[0]["suggested_target"], "date-fns");

    // Source findings: multi-specifier `import { format, parse } from 'moment'` deduplicates to 1.
    let source_matches: Vec<(&str, &str, u64)> = violations
        .iter()
        .filter(|v| v["path"] == "src/index.ts")
        .map(|v| {
            (
                v["rule_id"].as_str().unwrap(),
                v["matched"].as_str().unwrap(),
                v["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        source_matches,
        vec![
            ("moment", "moment", 1),
            ("lodash", "lodash/get", 2),
            ("@aws-sdk/client-s3", "@aws-sdk/client-s3", 4),
            ("moment", "moment/locale/nl", 5),
            ("lodash", "lodash/merge", 6),
            ("moment", "moment", 7),
            ("moment", "npm:moment@2.30.0", 8),
            ("child_process", "node:child_process", 9),
        ]
    );

    // Source finding carries Fix + SuppressLine + SuppressFile with suggested_target.
    let moment_source = violations
        .iter()
        .find(|v| v["path"] == "src/index.ts" && v["line"] == 1)
        .unwrap();
    let src_actions = moment_source["actions"].as_array().unwrap();
    assert_eq!(src_actions.len(), 3);
    assert_eq!(src_actions[0]["suggested_target"], "date-fns");
    assert_eq!(
        src_actions[1]["comment"],
        "// fallow-ignore-next-line policy-violation:banned-dependencies/moment"
    );
}

#[test]
fn monorepo_workspace_scoping_precedence_sections_and_catalog_alias() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write(
        root,
        "pnpm-workspace.yaml",
        r#"packages:
  - "packages/*"
catalog:
  aliased-moment: "npm:moment@^2.30.0"
"#,
    );
    write(
        root,
        "package.json",
        r#"{"name": "monorepo-root", "private": true}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{
            "bannedDependencies": {
                "@legacy/*": {
                    "reason": "Legacy scope is deprecated.",
                    "allowWorkspaces": ["@acme/legacy"]
                },
                "@legacy/ok": {
                    "severity": "off"
                },
                "moment": {
                    "reason": "Use date-fns",
                    "workspaces": ["@acme/web", "packages/empty-pkg"]
                },
                "lodash/fp": "Avoid lodash/fp; use lodash-es.",
                "chalk": {
                    "reason": "No colors in runtime bundle",
                    "sections": ["dependencies"],
                    "severity": "warn"
                }
            }
        }"#,
    );
    write(
        root,
        "packages/web/package.json",
        r#"{
  "name": "@acme/web",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "@legacy/bad": "1.0.0",
    "@legacy/ok": "1.0.0",
    "aliased-moment": "catalog:",
    "lodash": "^4.17.21"
  },
  "devDependencies": {
    "chalk": "^5.0.0"
  }
}
"#,
    );
    write(
        root,
        "packages/web/src/index.ts",
        r"import '@legacy/bad';
import '@legacy/ok';
import _ from 'lodash';
import fp from 'lodash/fp';
export const x = [_, fp];
",
    );
    write(
        root,
        "packages/legacy/package.json",
        r#"{
  "name": "@acme/legacy",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "@legacy/bad": "1.0.0",
    "moment": "^2.30.0"
  }
}
"#,
    );
    write(
        root,
        "packages/legacy/src/index.ts",
        "import '@legacy/bad';\nimport 'moment';\n",
    );
    // Workspace with 0 TypeScript files still reports manifest violations.
    write(
        root,
        "packages/empty-pkg/package.json",
        r#"{
  "name": "@acme/empty",
  "private": true,
  "dependencies": {
    "moment": "^2.30.0"
  }
}
"#,
    );

    let (out, json) = run_policy_json(root);
    assert_eq!(out.code, 1);

    let items: Vec<(&str, &str, &str)> = json["policy_violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["path"].as_str().unwrap(),
                v["rule_id"].as_str().unwrap(),
                v["matched"].as_str().unwrap(),
            )
        })
        .collect();

    assert_eq!(
        items,
        vec![
            // packages/empty-pkg has 0 .ts files, still caught!
            (
                "packages/empty-pkg/package.json",
                "moment",
                "moment (dependencies)"
            ),
            // packages/web: @legacy/bad caught, @legacy/ok carved out by severity:off,
            // aliased-moment caught via pnpm catalog, lodash NOT caught by lodash/fp,
            // chalk in devDependencies exempt by sections:["dependencies"].
            (
                "packages/web/package.json",
                "@legacy/*",
                "@legacy/bad (dependencies)"
            ),
            (
                "packages/web/package.json",
                "moment",
                "aliased-moment -> npm:moment (dependencies)"
            ),
            ("packages/web/src/index.ts", "@legacy/*", "@legacy/bad"),
            ("packages/web/src/index.ts", "lodash/fp", "lodash/fp"),
        ],
        "unexpected violations: {items:#?}"
    );
}

#[test]
fn ignores_type_only_and_handles_scoped_suppressions_and_dormant_rules() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write(
        root,
        ".fallowrc.json",
        r#"{
            "bannedDependencies": {
                "moment": { "ignoreTypeOnly": true },
                "@aws-sdk/client-s3": "Use internal client.",
                "@legacy/*": "Deprecated.",
                "disabled-pkg": { "severity": "off" }
            }
        }"#,
    );
    write(
        root,
        "package.json",
        r#"{"name": "app", "private": true, "main": "src/index.ts"}"#,
    );
    write(
        root,
        "src/index.ts",
        r"import type { Moment } from 'moment';
export type { Duration } from 'moment';
import { type Locale, utc } from 'moment';
// fallow-ignore-next-line policy-violation:banned-dependencies/@aws-sdk/client-s3
import { S3 } from '@aws-sdk/client-s3';
/* fallow-ignore-next-line policy-violation:banned-dependencies/@legacy/* */
import '@legacy/widget';
// fallow-ignore-next-line policy-violation:banned-dependencies/disabled-pkg
import 'disabled-pkg';
export type Keep = Moment | Locale;
export const keep = [utc, S3];
",
    );

    let (out, json) = run_policy_json(root);
    assert_eq!(out.code, 1);

    let violations = json["policy_violations"].as_array().unwrap();
    // Only line 3 (`utc` value import in mixed statement) should fire.
    assert_eq!(violations.len(), 1, "violations: {violations:#?}");
    assert_eq!(violations[0]["line"], 3);
    assert_eq!(violations[0]["matched"], "moment");

    // Neither the consumed suppressions nor the dormant `disabled-pkg` suppression is stale.
    let dead = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--only-rules",
            "stale-suppression",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    );
    assert_eq!(dead.code, 0, "{}", dead.stderr);
    let json = parse_analysis(&dead);
    let stale = json["stale_suppressions"].as_array().unwrap();
    assert!(
        stale.is_empty(),
        "unexpected stale suppressions: {stale:#?}"
    );
}

#[test]
fn extends_canonicalizes_cross_form_and_toml_supports_scoped_and_dotted_keys() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write(
        root,
        "base.json",
        r#"{
            "bannedDependencies": ["left-pad", "moment"]
        }"#,
    );
    write(
        root,
        "mid.json",
        r#"{
            "extends": "./base.json",
            "bannedDependencies": {
                "moment": "Use date-fns."
            }
        }"#,
    );
    write(
        root,
        "fallow.toml",
        r#"extends = "./mid.json"

[bannedDependencies.moment]
severity = "warn"

[bannedDependencies."@scope/old"]
reason = "Scoped key in TOML."

[bannedDependencies."lodash.debounce"]
reason = "Dotted key in TOML."
"#,
    );
    write(
        root,
        "package.json",
        r#"{
  "name": "app",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "left-pad": "1.0.0",
    "moment": "2.30.0",
    "@scope/old": "1.0.0",
    "lodash.debounce": "4.0.8"
  }
}
"#,
    );
    write(root, "src/index.ts", "export const ok = 1;\n");

    let (out, json) = run_policy_json(root);
    assert_eq!(out.code, 1);

    let violations = json["policy_violations"].as_array().unwrap();
    assert_eq!(
        violations.len(),
        4,
        "all 4 inherited/merged entries present"
    );

    let moment = violations
        .iter()
        .find(|v| v["rule_id"] == "moment")
        .expect("moment finding");
    assert_eq!(moment["severity"], "warn", "child severity override kept");
    assert_eq!(
        moment["message"], "Use date-fns.",
        "parent string shorthand reason preserved when child adds object fields"
    );

    assert!(violations.iter().any(|v| v["rule_id"] == "left-pad"));
    assert!(violations.iter().any(|v| v["rule_id"] == "@scope/old"));
    assert!(violations.iter().any(|v| v["rule_id"] == "lodash.debounce"));
}

#[test]
fn guard_explain_architecture_human_and_audit_integration() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write(
        root,
        ".fallowrc.json",
        r#"{
            "workspaces": { "patterns": ["packages/*"] },
            "bannedDependencies": {
                "moment": {
                    "reason": "Too big",
                    "replacement": "date-fns",
                    "allowWorkspaces": ["@acme/legacy"]
                },
                "lodash/fp": "No lodash/fp"
            }
        }"#,
    );
    write(
        root,
        "package.json",
        r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
    );
    write(
        root,
        "packages/web/package.json",
        r#"{"name": "@acme/web", "private": true, "main": "src/index.ts", "dependencies": {"moment": "^2.30.0"}}"#,
    );
    write(root, "packages/web/src/index.ts", "export const ok = 1;\n");
    write(
        root,
        "packages/legacy/package.json",
        r#"{"name": "@acme/legacy", "private": true, "main": "src/index.ts"}"#,
    );
    write(
        root,
        "packages/legacy/src/index.ts",
        "export const ok = 1;\n",
    );

    // 1. `fallow guard` on packages/web/package.json vs packages/legacy/package.json
    let guard_out = run_fallow_in_root(
        "guard",
        root,
        &[
            "packages/web/package.json",
            "packages/legacy/package.json",
            "--format",
            "json",
        ],
    );
    assert_eq!(guard_out.code, 0, "stderr: {}", guard_out.stderr);
    let guard_json = parse_analysis(&guard_out);
    let web_rules = guard_json["files"][0]["policy_rules"].as_array().unwrap();
    assert_eq!(
        web_rules.len(),
        1,
        "subpath lodash/fp must be skipped for package.json: {web_rules:#?}"
    );
    assert_eq!(web_rules[0]["rule_id"], "moment");
    assert_eq!(web_rules[0]["severity"], "error");
    let legacy_rules = guard_json["files"][1]["policy_rules"].as_array().unwrap();
    assert!(
        legacy_rules.is_empty(),
        "allowWorkspaces must exempt legacy in guard: {legacy_rules:#?}"
    );

    // 2. Human output for manifest-only findings must NOT print `// fallow-ignore-next-line`
    let human = run_fallow_in_root(
        "architecture",
        root,
        &["--only-rules=policy-violation", "--no-cache"],
    );
    assert_eq!(human.code, 1);
    assert!(
        !human.stdout.contains("// fallow-ignore-next-line"),
        "manifest-only output must not suggest JS comments in package.json:\n{}",
        human.stdout
    );
    assert!(
        human.stdout.contains("allowWorkspaces"),
        "manifest-only output should mention config scoping:\n{}",
        human.stdout
    );

    let explain = run_fallow_in_root("explain", root, &["policy-violation", "--format", "json"]);
    assert_eq!(explain.code, 0, "stderr: {}", explain.stderr);
    let explain_json = parse_analysis(&explain);
    assert_eq!(explain_json["id"], "fallow/policy-violation");

    // 4. `fallow audit` attributes newly added banned dependency in package.json as introduced
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    // Commit clean state first
    write(
        root,
        "packages/web/package.json",
        r#"{"name": "@acme/web", "private": true, "main": "src/index.ts", "dependencies": {}}"#,
    );
    commit_all(root, "initial clean state");

    // Now add banned dep in working tree
    write(
        root,
        "packages/web/package.json",
        r#"{"name": "@acme/web", "private": true, "main": "src/index.ts", "dependencies": {"moment": "^2.30.0"}}"#,
    );
    let audit = run_fallow_in_root(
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
    assert_eq!(audit.code, 1, "audit must fail on newly added banned dep");
    let audit_json = parse_analysis(&audit);
    assert_eq!(audit_json["verdict"], "fail");
    let audit_pv = audit_json["dead_code"]["policy_violations"]
        .as_array()
        .unwrap();
    assert_eq!(audit_pv.len(), 1);
    assert_eq!(audit_pv[0]["introduced"], true);
}

#[test]
fn rejects_invalid_banned_dependencies_configs() {
    let cases = [
        (
            r#"{"bannedDependencies": ["npm:moment"]}"#,
            "protocol prefix",
        ),
        (
            r#"{"bannedDependencies": ["moment@2.0.0"]}"#,
            "version range",
        ),
        (r#"{"bannedDependencies": ["@scope"]}"#, "@scope/package"),
        (r#"{"bannedDependencies": ["moment*"]}"#, "@scope/*"),
        (
            r#"{"bannedDependencies": {"moment": {"unknownOpt": true}}}"#,
            "unknownOpt",
        ),
        (
            r#"{"bannedDependencies": {"moment": {"zones": ["nonexistent"]}}}"#,
            "requires configured boundary zones",
        ),
    ];

    for (config_json, expected_substr) in cases {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write(root, ".fallowrc.json", config_json);
        write(root, "package.json", r#"{"name": "app", "private": true}"#);
        let out = run_fallow_in_root("architecture", root, &["--format", "json", "--no-cache"]);
        assert_eq!(
            out.code, 2,
            "expected exit 2 for {config_json}, got code {} stdout={} stderr={}",
            out.code, out.stdout, out.stderr
        );
        let combined = format!("{}\n{}", out.stdout, out.stderr);
        assert!(
            combined.contains(expected_substr),
            "expected '{expected_substr}' in output for {config_json}, got:\n{combined}"
        );
    }
}

fn write_resolve_and_alias_fixture(root: &Path) {
    write(
        root,
        ".fallowrc.json",
        r#"{
            "bannedDependencies": {
                "bridge-pkg": "Avoid bridge-pkg.",
                "open-pkg": "Avoid open-pkg.",
                "lodash/fp": "Avoid lodash/fp.",
                "old-date": { "severity": "warn", "reason": "Deprecated alias." },
                "moment": { "severity": "error", "reason": "Use date-fns." }
            }
        }"#,
    );
    write(
        root,
        "package.json",
        r#"{
  "name": "app",
  "private": true,
  "workspaces": ["packages/*"],
  "main": "src/index.ts",
  "dependencies": {
    "old-date": "npm:moment@^2.30.0"
  }
}"#,
    );
    write(
        root,
        "templates/demo/package.json",
        r#"{"name": "demo", "dependencies": {"moment": "^2.30.0"}}"#,
    );
    write(
        root,
        "src/index.ts",
        r"const a = require.resolve('bridge-pkg/lib/tsc');
const b = require.resolve('moment', { paths: ['/custom'] });
const c = import.meta.resolve('open-pkg');
const d = import.meta.resolve('lodash/fp');
export const keep = [a, b, c, d];
",
    );
}

#[test]
fn detects_resolve_subpaths_options_alias_severity_and_guard_non_workspace_manifest() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_resolve_and_alias_fixture(root);

    let (out, json) = run_policy_json(root);
    assert_eq!(out.code, 1);
    let violations = json["policy_violations"].as_array().unwrap();

    // Alias warning on `old-date` must not mask error on `moment`.
    let manifest_pairs: Vec<(&str, &str, &str)> = violations
        .iter()
        .filter(|v| v["path"] == "package.json")
        .map(|v| {
            (
                v["rule_id"].as_str().unwrap(),
                v["severity"].as_str().unwrap(),
                v["matched"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        manifest_pairs,
        vec![
            ("moment", "error", "old-date -> npm:moment (dependencies)"),
            ("old-date", "warn", "old-date (dependencies)"),
        ]
    );

    // Every resolve call form (subpath, 2-arg options, import.meta.resolve) is caught.
    let source_pairs: Vec<(&str, &str)> = violations
        .iter()
        .filter(|v| v["path"] == "src/index.ts")
        .map(|v| {
            (
                v["rule_id"].as_str().unwrap(),
                v["matched"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        source_pairs,
        vec![
            ("bridge-pkg", "bridge-pkg/lib/tsc"),
            ("moment", "moment"),
            ("open-pkg", "open-pkg"),
            ("lodash/fp", "lodash/fp"),
        ]
    );

    // `fallow guard` skips non-workspace template package.json, reports root package.json.
    let guard_out = run_fallow_in_root(
        "guard",
        root,
        &[
            "package.json",
            "templates/demo/package.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(guard_out.code, 0);
    let guard_json = parse_analysis(&guard_out);
    let files = guard_json["files"].as_array().unwrap();
    assert!(
        !files[0]["policy_rules"].as_array().unwrap().is_empty(),
        "root package.json must report manifest bannedDependencies rules"
    );
    assert!(
        files[1]["policy_rules"].as_array().unwrap().is_empty(),
        "non-workspace template package.json must not report manifest bannedDependencies rules"
    );
}
