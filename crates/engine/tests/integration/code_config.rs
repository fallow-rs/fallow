//! Integration tests for code-config evaluation, memoization, and cache
//! transparency (cache-model steps 1 to 3: edit config, edit helper, edit
//! file read via `ctx.fs`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests unwrap fixture setup"
)]

use std::path::Path;
use std::process::Command;

use fallow_config::CodeConfigTrust;
use fallow_engine::programmatic::{
    AnalysisOptions, AuditOptions, ComplexityOptions, DeadCodeOptions, GraphQueryItem,
    GraphQueryOptions, run_audit, run_dead_code, run_graph_query, run_health,
    serialize_dead_code_programmatic_json,
};
use fallow_engine::project_config::eval_count;

fn git(root: &Path, args: &[&str]) {
    let empty_config = tempfile::NamedTempFile::new().expect("create empty git config");
    let status = Command::new("git")
        .args(args)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_GLOBAL", empty_config.path())
        .env("GIT_CONFIG_SYSTEM", empty_config.path())
        .status()
        .expect("git should run");
    assert!(status.success(), "git {args:?} failed");
}

fn dead_code_json(
    root: &Path,
    no_cache: bool,
    code_config: Option<CodeConfigTrust>,
) -> serde_json::Value {
    let opts = DeadCodeOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache,
            threads: Some(1),
            code_config,
            ..AnalysisOptions::default()
        },
        ..DeadCodeOptions::default()
    };
    let output = run_dead_code(&opts).expect("dead-code should succeed");
    let mut json = serialize_dead_code_programmatic_json(output).expect("serialize");
    if let Some(obj) = json.as_object_mut() {
        obj.remove("elapsed_ms");
    }
    json
}

#[test]
fn static_json_project_spawns_zero_code_workers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"json-zero-spawn","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join(".fallowrc.json"), r#"{"ignorePatterns":[]}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();

    let before = eval_count::worker_spawns(root);
    let _ = dead_code_json(root, true, Some(CodeConfigTrust::Allow));
    assert_eq!(
        eval_count::worker_spawns(root) - before,
        0,
        "a static JSON project must never spawn a code config worker"
    );
}

#[test]
fn audit_with_unchanged_code_config_evaluates_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"audit-memo","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        "export default () => ({ ignorePatterns: ['src/ignored.ts'] });\n",
    )
    .unwrap();
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["add", "."]);
    git(
        root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "init", "-q"],
    );

    // Touch a source file without touching fallow.config.ts.
    std::fs::write(root.join("src/new-dead.ts"), "export const dead = 1;\n").unwrap();

    let before = eval_count::worker_spawns(root);
    let opts = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            code_config: Some(CodeConfigTrust::Allow),
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        ..AuditOptions::default()
    };
    let _ = run_audit(&opts).expect("audit should succeed");
    assert_eq!(
        eval_count::worker_spawns(root) - before,
        1,
        "audit with an unchanged code config must evaluate it once via the process memo"
    );
}

#[test]
fn cache_model_code_config_warm_equals_cold_across_config_helper_and_fs_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"cache-code-config","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n").unwrap();
    std::fs::write(root.join("src/a.ts"), "export const a = 1;\n").unwrap();
    std::fs::write(root.join("src/b.ts"), "export const b = 1;\n").unwrap();
    std::fs::write(root.join("ignores.json"), r#"["src/a.ts"]"#).unwrap();
    std::fs::write(
        root.join("helper.ts"),
        "export const extra: string[] = [];\n",
    )
    .unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"import { extra } from "./helper.ts";
export default async (ctx: { fs: { readJson: (p: string) => Promise<string[]> } }) => ({
  ignorePatterns: [...(await ctx.fs.readJson("ignores.json")), ...extra],
});
"#,
    )
    .unwrap();

    let assert_warm_eq_cold = |label: &str| {
        let warm = dead_code_json(root, false, Some(CodeConfigTrust::Allow));
        let cold = dead_code_json(root, true, Some(CodeConfigTrust::Allow));
        assert_eq!(warm, cold, "warm must equal cold after: {label}");
    };

    assert_warm_eq_cold("initial");

    std::fs::write(
        root.join("fallow.config.ts"),
        r#"import { extra } from "./helper.ts";
export default async (ctx: { fs: { readJson: (p: string) => Promise<string[]> } }) => ({
  ignorePatterns: [...(await ctx.fs.readJson("ignores.json")), ...extra, "src/b.ts"],
});
"#,
    )
    .unwrap();
    assert_warm_eq_cold("direct config edit");

    std::fs::write(
        root.join("fallow.config.ts"),
        r#"import { extra } from "./helper.ts";
export default async (ctx: { fs: { readJson: (p: string) => Promise<string[]> } }) => ({
  ignorePatterns: [...(await ctx.fs.readJson("ignores.json")), ...extra],
});
"#,
    )
    .unwrap();
    assert_warm_eq_cold("restore before helper edit");

    std::fs::write(
        root.join("helper.ts"),
        "export const extra: string[] = ['src/b.ts'];\n",
    )
    .unwrap();
    assert_warm_eq_cold("imported helper edit");

    std::fs::write(root.join("ignores.json"), "[]").unwrap();
    assert_warm_eq_cold("ctx.fs.readJson file edit");
}

#[test]
fn non_policy_commands_skip_broken_custom_rules() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"skip-custom-rules","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"export default {
  customRules: [{
    namespace: "team",
    id: "always-throws",
    check() {
      throw new Error("boom from broken custom rule");
    },
  }],
};
"#,
    )
    .unwrap();

    let health_opts = ComplexityOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            code_config: Some(CodeConfigTrust::Allow),
            ..AnalysisOptions::default()
        },
        ..ComplexityOptions::default()
    };
    run_health(&health_opts).expect("health must not execute custom policy rules");

    let dc_opts = DeadCodeOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            code_config: Some(CodeConfigTrust::Allow),
            ..AnalysisOptions::default()
        },
        ..DeadCodeOptions::default()
    };
    let err = run_dead_code(&dc_opts).expect_err("dead-code must execute custom rules");
    assert_eq!(err.code.as_deref(), Some("FALLOW_CODE_RULE_FAILED"));
}

#[test]
fn run_graph_query_executes_batched_graph_and_fact_ops() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("packages/shared/src")).unwrap();
    std::fs::create_dir_all(root.join("packages/app/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"query-monorepo","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/shared/package.json"),
        r#"{"name":"@q/shared","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/shared/src/core.ts"),
        "export function compute(x: number) {\n  if (x > 0) { if (x > 10) { return x * 2; } return x + 1; }\n  return 0;\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("packages/shared/src/index.ts"),
        "export { compute } from './core';\n",
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"@q/app","main":"src/main.ts","dependencies":{"@q/shared":"workspace:*","zod":"^3.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("packages/app/src/main.ts"),
        "import { compute } from '@q/shared';\nimport { z } from 'zod';\nexport const run = () => compute(z.number().parse(5));\n",
    )
    .unwrap();

    let output = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: vec![
            GraphQueryItem {
                op: "graph.modules".to_owned(),
                params: serde_json::json!({ "minFanIn": 1 }),
            },
            GraphQueryItem {
                op: "graph.shortestPath".to_owned(),
                params: serde_json::json!({
                    "from": "packages/app/src/main.ts",
                    "to": "packages/shared/src/core.ts"
                }),
            },
            GraphQueryItem {
                op: "graph.impactClosure".to_owned(),
                params: serde_json::json!({ "files": ["packages/shared/src/core.ts"] }),
            },
            GraphQueryItem {
                op: "graph.affectedWorkspaces".to_owned(),
                params: serde_json::json!({ "files": ["packages/shared/src/core.ts"] }),
            },
            GraphQueryItem {
                op: "facts.exports".to_owned(),
                params: serde_json::json!({
                    "files": ["packages/shared/src/index.ts"],
                    "includeReExports": true
                }),
            },
            GraphQueryItem {
                op: "facts.callees".to_owned(),
                params: serde_json::json!({ "name": ["compute"] }),
            },
            GraphQueryItem {
                op: "facts.dependencies".to_owned(),
                params: serde_json::json!({ "package": ["zod"] }),
            },
            GraphQueryItem {
                op: "facts.complexity".to_owned(),
                params: serde_json::json!({ "minCyclomatic": 2 }),
            },
        ],
    })
    .expect("batched graph query should succeed");

    assert_eq!(output.results.len(), 8);

    // 0: graph.modules with minFanIn: 1
    let mods = output.results[0].data.as_array().unwrap();
    assert!(
        mods.iter()
            .any(|m| m["path"] == "packages/shared/src/core.ts" && m["fanIn"].as_u64() >= Some(1)),
        "expected core.ts with fanIn >= 1: {mods:?}"
    );

    // 1: graph.shortestPath
    assert_eq!(output.results[1].data["reachable"], true);
    assert_eq!(output.results[1].data["hops"], 2);
    assert_eq!(
        output.results[1].data["path"],
        serde_json::json!([
            "packages/app/src/main.ts",
            "packages/shared/src/index.ts",
            "packages/shared/src/core.ts"
        ])
    );

    // 2: graph.impactClosure
    let affected = output.results[2].data["affected"].as_array().unwrap();
    assert!(
        affected.iter().any(|p| p == "packages/app/src/main.ts"),
        "expected app/src/main.ts in impactClosure: {affected:?}"
    );

    // 3: graph.affectedWorkspaces
    assert_eq!(
        output.results[3].data,
        serde_json::json!(["@q/app", "@q/shared"])
    );

    // 4: facts.exports with includeReExports: true
    let exps = output.results[4].data.as_array().unwrap();
    assert_eq!(exps.len(), 1);
    assert_eq!(exps[0]["name"], "compute");
    assert_eq!(exps[0]["isReExport"], true);
    assert_eq!(exps[0]["reExportSource"], "./core");

    // 5: facts.callees
    let callees = output.results[5].data.as_array().unwrap();
    assert!(
        callees
            .iter()
            .any(|c| c["path"] == "packages/app/src/main.ts" && c["name"] == "compute"),
        "expected compute callee in app/src/main.ts: {callees:?}"
    );

    // 6: facts.dependencies
    let deps = output.results[6].data.as_array().unwrap();
    assert_eq!(deps.len(), 1);
    assert_eq!(deps[0]["packageName"], "zod");
    assert_eq!(deps[0]["workspace"], "@q/app");

    // 7: facts.complexity
    let cx = output.results[7].data.as_array().unwrap();
    assert!(
        cx.iter()
            .any(|f| f["path"] == "packages/shared/src/core.ts" && f["name"] == "compute"),
        "expected compute complexity entry: {cx:?}"
    );

    // Empty batch and unknown op fail with FALLOW_INVALID_QUERY.
    let empty_err = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        queries: Vec::new(),
    })
    .expect_err("empty batch must fail");
    assert_eq!(empty_err.code.as_deref(), Some("FALLOW_INVALID_QUERY"));
}
