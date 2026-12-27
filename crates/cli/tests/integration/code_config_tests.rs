//! CLI integration tests for opt-in JavaScript and TypeScript code configs
//! (`fallow.config.{ts,mts,js,mjs}`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests unwrap fixture setup"
)]

use std::path::Path;
use std::process::Command;

use crate::common::{CommandOutput, fallow_bin, git, parse_json, scrub_analysis_env};

fn run_fallow(root: &Path, args: &[&str], env: &[(&str, &str)]) -> CommandOutput {
    let mut cmd = Command::new(fallow_bin());
    scrub_analysis_env(&mut cmd);
    cmd.env_remove("FALLOW_CODE_CONFIG");
    cmd.args(args).arg("--root").arg(root);
    for (k, v) in env {
        cmd.env(k, v);
    }
    CommandOutput::from_process(cmd.output().expect("fallow should execute"))
}

fn strip_volatile(mut json: serde_json::Value) -> serde_json::Value {
    if let Some(obj) = json.as_object_mut() {
        obj.remove("elapsed_ms");
        obj.remove("next_steps");
        obj.remove("_meta");
    }
    json
}

#[test]
fn code_config_ts_matches_static_json_findings() {
    let json_dir = tempfile::tempdir().unwrap();
    let ts_dir = tempfile::tempdir().unwrap();

    for root in [json_dir.path(), ts_dir.path()] {
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"parity-app","main":"src/index.ts"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/index.ts"),
            "import { used } from './used';\nexport const entry = used;\nconsole.log(entry);\n",
        )
        .unwrap();
        std::fs::write(root.join("src/used.ts"), "export const used = 1;\n").unwrap();
        std::fs::write(root.join("src/unused.ts"), "export const orphan = 1;\n").unwrap();
        std::fs::write(
            root.join("src/ignored-by-config.ts"),
            "export const ignored = 1;\n",
        )
        .unwrap();
    }

    std::fs::write(
        json_dir.path().join(".fallowrc.json"),
        r#"{"ignorePatterns":["src/ignored-by-config.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        ts_dir.path().join("fallow.config.ts"),
        r#"export default async (ctx: { fs: { exists: (p: string) => Promise<boolean> } }) => ({
  ignorePatterns: (await ctx.fs.exists("src/ignored-by-config.ts")) ? ["src/ignored-by-config.ts"] : [],
});
"#,
    )
    .unwrap();

    let json_out = run_fallow(
        json_dir.path(),
        &["dead-code", "--format", "json", "--quiet", "--no-cache"],
        &[],
    );
    let ts_out = run_fallow(
        ts_dir.path(),
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );

    assert_eq!(json_out.code, ts_out.code, "stderr: {}", ts_out.stderr);
    let json_val = strip_volatile(parse_json(&json_out));
    let ts_val = strip_volatile(parse_json(&ts_out));
    assert_eq!(json_val, ts_val);
}

#[test]
fn code_config_three_state_trust_unset_deny_and_allow() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"trust-states","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(root.join("src/orphan.ts"), "export const dead = 1;\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        "export default { ignorePatterns: ['src/orphan.ts'] };\n",
    )
    .unwrap();

    // 1. Unset trust skips discovered code config and emits a notice.
    let unset = run_fallow(
        root,
        &["dead-code", "--format", "json", "--quiet", "--no-cache"],
        &[],
    );
    assert_eq!(
        unset.code, 0,
        "unused-file defaults to warn: {}",
        unset.stdout
    );
    let unset_json = parse_json(&unset);
    assert!(
        unset_json["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|f| f["rule"] == "unused-file" && f["location"]["path"] == "src/orphan.ts"),
        "orphan.ts should still be reported: {}",
        unset.stdout
    );
    let notices = unset_json["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics");
    assert!(
        notices.iter().any(|n| {
            n["kind"] == "config-file-name-unrecognized"
                && n["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("--code-config allow"))
        }),
        "expected opt-in notice in {notices:?}"
    );

    // 2. Explicit --config with unset trust fails closed with FALLOW_CODE_CONFIG_UNTRUSTED.
    let explicit_path = root.join("fallow.config.ts");
    let explicit_str = explicit_path.to_str().unwrap();
    let explicit_unset = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--config",
            explicit_str,
        ],
        &[],
    );
    assert_eq!(explicit_unset.code, 2, "stdout: {}", explicit_unset.stdout);
    let err_json = parse_json(&explicit_unset);
    assert_eq!(err_json["code"], "FALLOW_CODE_CONFIG_UNTRUSTED");

    // 3. Explicit --code-config deny fails closed with exit 2.
    let denied = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "deny",
        ],
        &[],
    );
    assert_eq!(denied.code, 2, "stdout: {}", denied.stdout);
    let deny_json = parse_json(&denied);
    assert_eq!(deny_json["code"], "FALLOW_CODE_CONFIG_UNTRUSTED");

    // 4. FALLOW_CODE_CONFIG=allow enables evaluation and ignores src/orphan.ts.
    let allowed = run_fallow(
        root,
        &["dead-code", "--format", "json", "--quiet", "--no-cache"],
        &[("FALLOW_CODE_CONFIG", "allow")],
    );
    assert_eq!(
        allowed.code, 0,
        "stdout: {}\nstderr: {}",
        allowed.stdout, allowed.stderr
    );
}

#[test]
fn code_config_coexist_prefers_static_and_emits_shadowed_notice() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"coexist","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(root.join(".fallowrc.json"), "{}\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        "throw new Error('must not run when .fallowrc.json exists');\n",
    )
    .unwrap();

    let out = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        out.code, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let json = parse_json(&out);
    let notices = json["workspace_diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert!(
        notices.iter().any(|n| n["kind"] == "config-file-shadowed"),
        "expected shadowed notice: {notices:?}"
    );
}

#[test]
fn code_config_show_resolved_and_fix_dry_run_refuses_config_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fix-code","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import './mod';\nexport const ok = 1;\nconsole.log(ok);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/mod.ts"), "export const dead = 1;\n").unwrap();
    let config_body = "export default { ignorePatterns: ['generated/**'] };\n";
    std::fs::write(root.join("fallow.config.ts"), config_body).unwrap();

    let show = run_fallow(
        root,
        &[
            "config",
            "show",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(show.code, 0, "stderr: {}", show.stderr);
    assert!(
        show.stdout.contains("generated/**"),
        "config show must print evaluated IR: {}",
        show.stdout
    );

    let resolved = run_fallow(
        root,
        &[
            "config",
            "show",
            "--resolved",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(resolved.code, 0, "stderr: {}", resolved.stderr);
    let resolved_json = parse_json(&resolved);
    assert_eq!(resolved_json["config_file"]["value"], "fallow.config.ts");

    // Dead-code fixability for an unused export stays file-based; ensure
    // fallow.config.ts is never modified by fix --dry-run.
    let fix = run_fallow(
        root,
        &[
            "fix",
            "--dry-run",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        fix.code, 0,
        "stdout: {}\nstderr: {}",
        fix.stdout, fix.stderr
    );
    assert_eq!(
        std::fs::read_to_string(root.join("fallow.config.ts")).unwrap(),
        config_body
    );
}

#[test]
fn code_config_audit_detects_weakening_through_helper_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"audit-weaken","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import './util';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/util.ts"), "export const live = 1;\n").unwrap();
    std::fs::write(
        root.join("rules-helper.ts"),
        "export const rules = { 'unused-export': 'error' };\n",
    )
    .unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        "import { rules } from './rules-helper.ts';\nexport default { rules };\n",
    )
    .unwrap();

    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["add", "."]);
    git(
        root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "base", "-q"],
    );

    // Weaken unused-export from error to warn in the helper module.
    std::fs::write(
        root.join("rules-helper.ts"),
        "export const rules = { 'unused-export': 'warn' };\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(
        root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "weaken", "-q"],
    );

    let out = run_fallow(
        root,
        &[
            "audit",
            "--base",
            "HEAD~1",
            "--fail-on-weakening",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        out.code, 1,
        "weakening must fail audit: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let json = parse_json(&out);
    let dead_findings = json["dead_code"]["findings"]
        .as_array()
        .expect("dead_code findings");
    assert!(
        !dead_findings
            .iter()
            .any(|row| row["location"]["path"] == "rules-helper.ts"),
        "imported code-config helper must not be reported as unused: {dead_findings:?}"
    );
    let diff_risk = &json["diff_risk"]["findings"];
    assert!(
        diff_risk
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| {
                row["kind"] == "rule-severity" && row["evidence"] == "unused-export: error -> warn"
            })),
        "expected rule-severity weakening finding: {json:#}"
    );
}

#[test]
fn code_config_fix_plan_succeeds_with_dormant_code_config_and_config_show_emits_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fix-dormant","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import './mod';\nexport const ok = 1;\nconsole.log(ok);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/mod.ts"), "export const dead = 1;\n").unwrap();
    std::fs::write(root.join("fallow.config.ts"), "export default {};\n").unwrap();

    // `config show --format json` with explicit deny includes structured error code.
    let denied_show = run_fallow(
        root,
        &[
            "config",
            "show",
            "--format",
            "json",
            "--quiet",
            "--code-config",
            "deny",
        ],
        &[],
    );
    assert_eq!(denied_show.code, 2);
    let denied_json = parse_json(&denied_show);
    assert_eq!(denied_json["code"], "FALLOW_CODE_CONFIG_UNTRUSTED");

    // With trust unset, dormant fallow.config.ts must not break `fix --dry-run` -> `fix --plan`.
    let preview = run_fallow(
        root,
        &["fix", "--dry-run", "--format", "json", "--quiet"],
        &[],
    );
    assert_eq!(preview.code, 0, "stderr: {}", preview.stderr);
    let plan_path = root.join("plan.json");
    std::fs::write(&plan_path, &preview.stdout).unwrap();
    let applied = run_fallow(
        root,
        &[
            "fix",
            "--plan",
            &plan_path.display().to_string(),
            "--format",
            "json",
            "--quiet",
        ],
        &[],
    );
    assert_eq!(
        applied.code, 0,
        "fix --plan must succeed when dormant code config is skipped: {}\nstderr: {}",
        applied.stdout, applied.stderr
    );
}

#[test]
fn code_config_audit_detects_weakening_through_read_json_and_handles_comment_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"audit-read-json","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import './mod';\nexport const ok = 1;\nconsole.log(ok);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/mod.ts"), "export const used = 1;\n").unwrap();
    std::fs::write(root.join("rules.json"), r#"{"unused-export":"error"}"#).unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        "export default async (ctx) => {\n  const rules = await ctx.fs.readJson('rules.json');\n  return { rules };\n};\n",
    )
    .unwrap();

    let git = |args: &[&str]| {
        let empty_config = tempfile::NamedTempFile::new().expect("create empty git config");
        let status = Command::new("git")
            .current_dir(root)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_GLOBAL", empty_config.path())
            .env("GIT_CONFIG_SYSTEM", empty_config.path())
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base", "--no-gpg-sign"]);

    // Comment-only edit on config that dereferences readJson must succeed (not exit 2).
    std::fs::write(
        root.join("fallow.config.ts"),
        "// harmless comment\nexport default async (ctx) => {\n  const rules = await ctx.fs.readJson('rules.json');\n  return { rules };\n};\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "comment only", "--no-gpg-sign"]);

    let comment_out = run_fallow(
        root,
        &[
            "audit",
            "--base",
            "HEAD~1",
            "--fail-on-weakening",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        comment_out.code, 0,
        "comment-only edit must not fail base resolution: {}\nstderr: {}",
        comment_out.stdout, comment_out.stderr
    );

    // Weakening rules.json from error to off must fail with exit 1.
    std::fs::write(root.join("rules.json"), r#"{"unused-export":"off"}"#).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "weaken json", "--no-gpg-sign"]);

    let weaken_out = run_fallow(
        root,
        &[
            "audit",
            "--base",
            "HEAD~1",
            "--fail-on-weakening",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        weaken_out.code, 1,
        "weakening through ctx.fs.readJson must fail audit: {}\nstderr: {}",
        weaken_out.stdout, weaken_out.stderr
    );
}

#[test]
fn code_config_inline_rule_pack_matches_file_pack_and_supports_deny_names_and_resolve_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("packages/app/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"mono","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"@mono/app","private":true,"main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/src/index.ts"),
        "import { runSync, Effect } from 'effect';\nimport { Schema } from 'effect/Schema';\nexport const run = () => [runSync, Effect, Schema];\n",
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/src/bg.worker.ts"),
        "export const workerMain = () => 1;\n",
    )
    .unwrap();

    let pack_json = r#"{
  "version": 1,
  "name": "mono-imports",
  "rules": [
    {
      "id": "no-effect-run-sync",
      "kind": "banned-import",
      "specifiers": ["effect"],
      "denyNames": ["runSync"],
      "matchSubpaths": false,
      "message": "Use Effect.runPromise instead of runSync."
    }
  ]
}"#;
    std::fs::write(root.join("pack.json"), pack_json).unwrap();
    std::fs::write(
        root.join("file-pack.config.ts"),
        r#"export default async (ctx: { fs: { glob(p: string): Promise<string[]> } }) => {
  const workers = await ctx.fs.glob("packages/*/src/*.worker.ts");
  return {
    framework: [{ name: "workers", resolve: async () => ({ entryPoints: workers }) }],
    rulePacks: ["pack.json"],
  };
};
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("inline-pack.config.ts"),
        format!(
            r#"export default async (ctx: {{ fs: {{ glob(p: string): Promise<string[]> }} }}) => {{
  const workers = await ctx.fs.glob("packages/*/src/*.worker.ts");
  return {{
    framework: [{{ name: "workers", resolve: async () => ({{ entryPoints: workers }}) }}],
    rulePacks: [{pack_json}],
  }};
}};
"#
        ),
    )
    .unwrap();

    let file_cfg = root.join("file-pack.config.ts").display().to_string();
    let inline_cfg = root.join("inline-pack.config.ts").display().to_string();
    let dead_code_out = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
            "--config",
            &inline_cfg,
        ],
        &[],
    );
    let dead_code_json = parse_json(&dead_code_out);
    let dead_findings = dead_code_json["findings"].as_array().expect("findings");
    assert!(
        !dead_findings.iter().any(|row| row["rule"] == "unused-file"
            && row["location"]["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("bg.worker.ts"))),
        "definePlugin resolve(ctx) must keep discovered worker entry used: {dead_findings:?}"
    );

    let file_out = run_fallow(
        root,
        &[
            "architecture",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
            "--config",
            &file_cfg,
        ],
        &[],
    );
    let inline_out = run_fallow(
        root,
        &[
            "architecture",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
            "--config",
            &inline_cfg,
        ],
        &[],
    );
    assert_eq!(
        file_out.code, inline_out.code,
        "stderr: {}",
        inline_out.stderr
    );
    let file_json = parse_json(&file_out);
    let inline_json = parse_json(&inline_out);
    assert_eq!(
        file_json["findings"], inline_json["findings"],
        "inline rule pack and external file rule pack must report identical findings"
    );
    let findings = inline_json["findings"].as_array().expect("findings");
    let policy_rows: Vec<_> = findings
        .iter()
        .filter(|row| row["rule"] == "policy-violation")
        .collect();
    assert_eq!(
        policy_rows.len(),
        1,
        "expected exactly one denyNames match on exact root specifier: {policy_rows:?}"
    );
    assert_eq!(policy_rows[0]["details"]["matched"], "effect: runSync");
}

#[test]
fn code_config_custom_rules_query_graph_and_facts_honor_suppressions_and_gate_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"custom-rules-app","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { a } from './violator';\nimport { b } from './bridge';\nconsole.log(a, b);\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/violator.ts"),
        "import { secret } from '@acme/internal/db';\nexport const a = secret;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/bridge.ts"),
        "// fallow-ignore-next-line policy-violation:team/no-internal -- approved adapter\nexport { secret as b } from '@acme/internal/db';\n",
    )
    .unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  rules: {
    "policy-violation": "warn",
    "stale-suppression": "warn",
    "unresolved-import": "off",
    "unlisted-dependency": "off",
  },
  customRules: [
    {
      namespace: "team",
      id: "no-internal",
      severity: "error",
      async check(ctx) {
        const [mods, imps] = await Promise.all([
          ctx.graph.modules({ reachable: true }),
          ctx.facts.imports({ source: ["@acme/internal/*"] }),
        ]);
        const reachable = new Set(mods.map((m) => m.path));
        for (const imp of imps) {
          if (reachable.has(imp.path)) {
            ctx.report({
              path: imp.path,
              line: imp.line,
              col: imp.col,
              matched: `${imp.kind}:${imp.source}`,
              message: "Import through @acme/public instead.",
            });
          }
        }
      },
    },
  ],
};
"#,
    )
    .unwrap();

    let out = run_fallow(
        root,
        &[
            "architecture",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        out.code, 1,
        "custom rule at error severity must fail with exit 1:\nstdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let json = parse_json(&out);
    let findings = json["findings"].as_array().expect("findings");
    let custom_rows: Vec<_> = findings
        .iter()
        .filter(|row| row["rule"] == "policy-violation")
        .collect();
    assert_eq!(
        custom_rows.len(),
        1,
        "bridge.ts must be suppressed, leaving only violator.ts: {custom_rows:?}"
    );
    assert_eq!(custom_rows[0]["location"]["path"], "src/violator.ts");
    assert_eq!(custom_rows[0]["details"]["kind"], "custom");
    assert_eq!(custom_rows[0]["details"]["pack"], "team");
    assert_eq!(custom_rows[0]["details"]["rule_id"], "no-internal");
    assert_eq!(
        custom_rows[0]["details"]["matched"],
        "static:@acme/internal/db"
    );
    let finding_id = custom_rows[0]["finding_id"]
        .as_str()
        .expect("custom finding_id");
    assert!(
        finding_id.starts_with("dc1:policy-violation:"),
        "unexpected finding_id: {finding_id}"
    );

    // Confirm dead-code reports zero stale-suppression warnings for bridge.ts.
    let dead_out = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--report-only",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(dead_out.code, 0, "stderr: {}", dead_out.stderr);
    let dead_json = parse_json(&dead_out);
    let stale: Vec<_> = dead_json["findings"]
        .as_array()
        .expect("dead-code findings")
        .iter()
        .filter(|row| row["rule"] == "stale-suppression")
        .collect();
    assert!(
        stale.is_empty(),
        "valid custom-rule suppression must not be reported as stale: {stale:?}"
    );
}

#[test]
fn code_config_custom_rule_throw_exits_2_with_code_and_namespace_collision_fails() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"custom-rule-err","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const x = 1;\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  customRules: [
    {
      namespace: "team",
      id: "explodes",
      check() {
        throw new Error("boom from custom rule");
      },
    },
  ],
};
"#,
    )
    .unwrap();

    let out = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        out.code, 2,
        "throwing custom rule must exit 2:\nstdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let json = parse_json(&out);
    assert_eq!(json["code"], "FALLOW_CODE_RULE_FAILED");

    // Namespace collision with an inline rule pack must fail config load with exit 2.
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  rulePacks: [
    {
      version: 1,
      name: "team",
      rules: [{ id: "no-foo", kind: "banned-import", specifiers: ["foo"] }],
    },
  ],
  customRules: [
    {
      namespace: "team",
      id: "other",
      check() {},
    },
  ],
};
"#,
    )
    .unwrap();
    let collision = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        collision.code, 2,
        "colliding custom rule namespace must exit 2:\nstdout: {}\nstderr: {}",
        collision.stdout, collision.stderr
    );
}

#[test]
fn code_config_custom_rule_af1_tracks_rule_edits_and_env_without_shifting_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"custom-rule-af1","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const x = 1;\n").unwrap();

    let json_cfg = root.join("static.fallowrc.json");
    std::fs::write(&json_cfg, r#"{"rules":{"unused-export":"warn"}}"#).unwrap();
    let plain_code_cfg = root.join("plain.config.ts");
    std::fs::write(
        &plain_code_cfg,
        r#"export default { rules: { "unused-export": "warn" } };"#,
    )
    .unwrap();
    let rule_code_cfg = root.join("rules.config.ts");
    let rule_source = |sentinel: &str| {
        format!(
            r#"export default (ctx: {{ env: {{ get(k: string): string | undefined }} }}) => {{
  if (ctx.env.get("FALLOW_TEST_RULE_MODE") !== undefined || process.env.FALLOW_TEST_RULE_MODE !== undefined) {{
    throw new Error("unexpected parent variable");
  }}
  const tempDir = ctx.env.get("TMPDIR");
  return {{
    rules: {{ "unused-export": "warn" }},
    customRules: [{{ namespace: "team", id: "env-rule", check() {{ if (tempDir === "{sentinel}") return []; }} }}],
  }};
}};"#
        )
    };
    std::fs::write(&rule_code_cfg, rule_source("never")).unwrap();

    let run_fp = |cfg: &std::path::Path, env: &[(&str, &str)]| -> String {
        let cfg_str = cfg.to_string_lossy().into_owned();
        let out = run_fallow(
            root,
            &[
                "dead-code",
                "--format",
                "json",
                "--quiet",
                "--no-cache",
                "--report-only",
                "--finding-id",
                "dc1:unused-export:0000000000000000",
                "--code-config",
                "allow",
                "--config",
                &cfg_str,
            ],
            env,
        );
        assert_eq!(out.code, 0, "stderr: {}", out.stderr);
        parse_json(&out)["finding_id_query"]["analysis_fingerprint"]
            .as_str()
            .expect("af1 fingerprint")
            .to_owned()
    };

    let fp_static = run_fp(&json_cfg, &[]);
    let fp_plain_code = run_fp(&plain_code_cfg, &[]);
    assert_eq!(
        fp_static, fp_plain_code,
        "code config without customRules must keep the exact same af1: as static JSON"
    );

    let rule_fp = |temp: &Path, mode: &str| {
        run_fp(
            &rule_code_cfg,
            &[
                ("TMPDIR", temp.to_str().unwrap()),
                ("FALLOW_TEST_RULE_MODE", mode),
            ],
        )
    };
    let fp_rule_a = rule_fp(root, "a");
    let fp_rule_b = rule_fp(&root.join("src"), "a");
    assert_eq!(
        fp_rule_a,
        rule_fp(root, "b"),
        "a filtered variable must not affect the fingerprint"
    );
    assert_ne!(
        fp_static, fp_rule_a,
        "adding customRules must change af1: fingerprint"
    );
    assert_ne!(
        fp_rule_a, fp_rule_b,
        "changing ctx.env.get value with customRules must change af1: fingerprint"
    );

    // Editing the rule source must also change af1:.
    std::fs::write(&rule_code_cfg, rule_source("edited")).unwrap();
    let fp_rule_edited = rule_fp(root, "a");
    assert_ne!(
        fp_rule_a, fp_rule_edited,
        "editing a customRule implementation must change af1: fingerprint"
    );
}

#[test]
fn code_config_custom_rule_rejects_path_escape_and_sealed_env() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"custom-edges","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const v = 1;\n").unwrap();

    // 1. Path traversal in reported findings must fail with FALLOW_CODE_RULE_FAILED (exit 2).
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  customRules: [{ namespace: "team", id: "escape", check(ctx) { ctx.report({ path: "../../etc/passwd" }); } }],
};"#,
    )
    .unwrap();
    let escaped = run_fallow(
        root,
        &[
            "architecture",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(escaped.code, 2, "stderr: {}", escaped.stderr);
    assert_eq!(parse_json(&escaped)["code"], "FALLOW_CODE_RULE_FAILED");

    // 2. Calling ctx.env.get() inside check() fails loudly with FALLOW_CODE_RULE_FAILED on
    // policy commands (dead-code), while non-policy commands (fix --dry-run) skip custom rules.
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default (cfg) => ({
  customRules: [{ namespace: "team", id: "late-env", check() { cfg.env.get("X"); } }],
});"#,
    )
    .unwrap();
    let late_env = run_fallow(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(late_env.code, 2, "stderr: {}", late_env.stderr);
    assert_eq!(parse_json(&late_env)["code"], "FALLOW_CODE_RULE_FAILED");

    let fix_dry_run = run_fallow(
        root,
        &[
            "fix",
            "--dry-run",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(fix_dry_run.code, 0, "stderr: {}", fix_dry_run.stderr);
}

#[test]
fn code_config_custom_rule_resolves_require_and_normalizes_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"custom-norm","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "// fallow-ignore-next-line policy-violation:team/norm-check -- ok\nconst dep = require('./req');\nconsole.log(dep);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/req.ts"), "export const v = 1;\n").unwrap();

    // require('./req') resolves to src/req.ts, and src/./index.ts normalizes to match inline suppression.
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  rules: { "policy-violation": "warn" },
  customRules: [
    {
      namespace: "team",
      id: "norm-check",
      severity: "error",
      async check(ctx) {
        const imps = await ctx.facts.imports({ kind: ["require"] });
        for (const imp of imps) {
          if (imp.resolvedPath === "src/req.ts") {
            ctx.report({ path: "src/./index.ts", line: imp.line, matched: imp.resolvedPath });
            ctx.report({ path: "src/req.ts", line: 1, matched: "resolved-ok" });
          }
        }
      },
    },
  ],
};"#,
    )
    .unwrap();
    let resolved = run_fallow(
        root,
        &[
            "architecture",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
            "--code-config",
            "allow",
        ],
        &[],
    );
    assert_eq!(
        resolved.code, 1,
        "stdout: {}\nstderr: {}",
        resolved.stdout, resolved.stderr
    );
    let rows: Vec<_> = parse_json(&resolved)["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|r| r["rule"] == "policy-violation")
        .cloned()
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "src/./index.ts must be normalized and suppressed, leaving only src/req.ts: {rows:?}"
    );
    assert_eq!(rows[0]["location"]["path"], "src/req.ts");
    assert_eq!(rows[0]["details"]["matched"], "resolved-ok");
}
