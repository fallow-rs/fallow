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
    serialize_dead_code_programmatic_json, serialize_graph_query_programmatic_json,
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
        serde_json::json!({
            "workspaces": ["@q/app", "@q/shared"],
            "unresolved": []
        })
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

    // Empty batch, unknown op, misspelled filter, and unsupported top-level
    // scope options fail with FALLOW_INVALID_QUERY.
    let empty_err = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        queries: Vec::new(),
    })
    .expect_err("empty batch must fail");
    assert_eq!(empty_err.code.as_deref(), Some("FALLOW_INVALID_QUERY"));

    let unknown_op_err = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        queries: vec![GraphQueryItem {
            op: "graph.nope".to_owned(),
            params: serde_json::json!({}),
        }],
    })
    .expect_err("unknown op must fail");
    assert_eq!(unknown_op_err.code.as_deref(), Some("FALLOW_INVALID_QUERY"));

    let typo_filter_err = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: vec![GraphQueryItem {
            op: "graph.modules".to_owned(),
            params: serde_json::json!({ "minFanin": 1 }),
        }],
    })
    .expect_err("misspelled filter key must fail");
    assert_eq!(
        typo_filter_err.code.as_deref(),
        Some("FALLOW_INVALID_QUERY")
    );

    let ws_err = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            workspace: Some(vec!["@q/shared".to_owned()]),
            ..AnalysisOptions::default()
        },
        queries: vec![GraphQueryItem {
            op: "graph.modules".to_owned(),
            params: serde_json::json!({}),
        }],
    })
    .expect_err("top-level workspace option must fail");
    assert_eq!(ws_err.code.as_deref(), Some("FALLOW_INVALID_QUERY"));

    // Warm cache parity: warm query output must equal cold query output.
    let warm_queries = vec![
        GraphQueryItem {
            op: "graph.modules".to_owned(),
            params: serde_json::json!({}),
        },
        GraphQueryItem {
            op: "facts.complexity".to_owned(),
            params: serde_json::json!({ "minCyclomatic": 1 }),
        },
    ];
    let warm1 = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: false,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: warm_queries.clone(),
    })
    .expect("first warm query should succeed");
    let warm2 = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: false,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: warm_queries.clone(),
    })
    .expect("second warm query should succeed");
    let cold = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: warm_queries,
    })
    .expect("cold query should succeed");
    assert_eq!(
        serde_json::to_value(&warm1).unwrap(),
        serde_json::to_value(&cold).unwrap(),
        "first warm query must match cold"
    );
    assert_eq!(
        serde_json::to_value(&warm2).unwrap(),
        serde_json::to_value(&cold).unwrap(),
        "second warm query must match cold"
    );
}

#[test]
fn graph_queries_normalize_paths_report_unresolved_and_filter_non_packages() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"query-edge","main":"src/index.ts","dependencies":{"zod":"^3.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/types.ts"), "export type Foo = string;\n").unwrap();
    std::fs::write(root.join("src/unused.ts"), "export const dead = 1;\n").unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        concat!(
            "import fs from 'node:fs';\n",
            "import path from 'path';\n",
            "import gen from 'virtual:generated';\n",
            "import missing from '@/missing';\n",
            "import type { Foo } from './types';\n",
            "import { z, ZodError, ZodType } from 'zod';\n",
            "const z2 = require('zod');\n",
            "export const run = (v: Foo) => [fs, path, gen, missing, z, ZodError, ZodType, z2, v];\n",
        ),
    )
    .unwrap();

    let abs_types = root.join("src/types.ts").to_string_lossy().into_owned();
    let output = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: vec![
            GraphQueryItem {
                op: "facts.dependencies".to_owned(),
                params: serde_json::json!({}),
            },
            GraphQueryItem {
                op: "graph.modules".to_owned(),
                params: serde_json::json!({ "files": ["src/types.ts", "src/unused.ts"] }),
            },
            GraphQueryItem {
                op: "graph.impactClosure".to_owned(),
                params: serde_json::json!({
                    "files": [abs_types, "src/../src/index.ts", "package.json"]
                }),
            },
            GraphQueryItem {
                op: "graph.shortestPath".to_owned(),
                params: serde_json::json!({
                    "from": "src/index.ts",
                    "to": "src/does-not-exist.ts"
                }),
            },
            GraphQueryItem {
                op: "facts.imports".to_owned(),
                params: serde_json::json!({ "source": ["zod"] }),
            },
        ],
    })
    .expect("query should succeed");

    // 0: facts.dependencies excludes node:fs, path, virtual:*, @/missing and
    // counts 2 statements for zod (one ESM import + one require), not 4 bindings.
    let deps = output.results[0].data.as_array().unwrap();
    assert_eq!(deps.len(), 1, "only real packages must appear: {deps:?}");
    assert_eq!(deps[0]["packageName"], "zod");
    assert_eq!(deps[0]["importCount"], 2);

    // 1: reachable module from runtime entry has isRuntimeReachable == true;
    // unreachable module has isRuntimeReachable == false.
    let queried_mods = output.results[1].data.as_array().unwrap();
    assert_eq!(queried_mods.len(), 2);
    let types_mod = queried_mods
        .iter()
        .find(|m| m["path"] == "src/types.ts")
        .unwrap();
    let unused_mod = queried_mods
        .iter()
        .find(|m| m["path"] == "src/unused.ts")
        .unwrap();
    assert_eq!(types_mod["isRuntimeReachable"], true);
    assert_eq!(unused_mod["isRuntimeReachable"], false);

    // 2: absolute and `..` paths resolve; non-module file appears in unresolved.
    assert_eq!(
        output.results[2].data["inDiff"],
        serde_json::json!(["src/index.ts", "src/types.ts"])
    );
    assert_eq!(
        output.results[2].data["unresolved"],
        serde_json::json!(["package.json"])
    );

    // 3: unknown shortestPath endpoint appears in unresolved.
    assert_eq!(output.results[3].data["reachable"], false);
    assert_eq!(
        output.results[3].data["unresolved"],
        serde_json::json!(["src/does-not-exist.ts"])
    );

    // 4: facts.imports groups multi-binding ESM statements into one row with all names.
    assert_zod_grouped_imports(&output.results[4].data);

    // Serialized report includes standard Fallow report header.
    let report = serialize_graph_query_programmatic_json(output).expect("serialize report");
    assert_eq!(report["kind"], "graph-query");
    assert_eq!(report["protocol_version"], 1);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["exit_code"], 0);

    assert_invalid_graph_queries(root);
    assert_prebuild_query_validation_skips_graph_build();
    assert_jsdoc_imports_stay_distinct();
}

fn assert_jsdoc_imports_stay_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"jsdoc-query-test","main":"src/index.js","dependencies":{"zod":"^3.0.0","vue":"^3.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.js"),
        "/** @type {import('zod').ZodType} */\nexport const a = null;\n/** @type {import('vue').Ref} */\nexport const b = null;\n",
    )
    .unwrap();
    let out = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: vec![
            GraphQueryItem {
                op: "facts.dependencies".to_owned(),
                params: serde_json::json!({}),
            },
            GraphQueryItem {
                op: "facts.imports".to_owned(),
                params: serde_json::json!({}),
            },
        ],
    })
    .expect("jsdoc query should succeed");
    let deps = out.results[0].data.as_array().unwrap();
    assert_eq!(
        deps.len(),
        2,
        "both JSDoc packages must be counted: {deps:?}"
    );
    for dep in deps {
        assert_eq!(
            dep["importCount"], 1,
            "each package must have count 1: {dep:?}"
        );
        assert_eq!(dep["files"], serde_json::json!(["src/index.js"]));
    }
    let imps = out.results[1].data.as_array().unwrap();
    assert_eq!(
        imps.len(),
        2,
        "distinct JSDoc tags must stay separate: {imps:?}"
    );
}

fn assert_zod_grouped_imports(data: &serde_json::Value) {
    let zod_imports = data.as_array().unwrap();
    assert_eq!(
        zod_imports.len(),
        2,
        "expected one static statement + one require statement for zod: {zod_imports:?}"
    );
    let static_zod = zod_imports
        .iter()
        .find(|row| row["kind"] == "static")
        .expect("static zod import");
    assert_eq!(
        static_zod["names"],
        serde_json::json!(["z", "ZodError", "ZodType"])
    );
    assert_eq!(static_zod["isTypeOnly"], false);
}

fn assert_prebuild_query_validation_skips_graph_build() {
    // Non-existent root proves filter validation runs before config loading and graph building.
    let missing_root = std::path::PathBuf::from("/nonexistent/fallow-query-prebuild-check");
    for bad in [
        GraphQueryItem {
            op: "graph.modules".to_owned(),
            params: serde_json::json!({ "minFanin": 1 }),
        },
        GraphQueryItem {
            op: "facts.imports".to_owned(),
            params: serde_json::json!({ "kind": ["Dynamic"] }),
        },
        GraphQueryItem {
            op: "facts.imports".to_owned(),
            params: serde_json::json!({ "source": ["[unclosed"] }),
        },
    ] {
        let err = run_graph_query(&GraphQueryOptions {
            analysis: AnalysisOptions {
                root: Some(missing_root.clone()),
                no_cache: true,
                threads: Some(1),
                ..AnalysisOptions::default()
            },
            queries: vec![bad.clone()],
        })
        .expect_err("invalid filter must fail before root/graph loading");
        assert_eq!(
            err.code.as_deref(),
            Some("FALLOW_INVALID_QUERY"),
            "expected FALLOW_INVALID_QUERY before root check for {bad:?}, got {err:?}"
        );
    }
}

fn assert_invalid_graph_queries(root: &Path) {
    for bad in [
        GraphQueryItem {
            op: "graph.importers".to_owned(),
            params: serde_json::json!({ "path": "src/typo.ts" }),
        },
        GraphQueryItem {
            op: "graph.imports".to_owned(),
            params: serde_json::json!({ "path": "src/typo.ts" }),
        },
        GraphQueryItem {
            op: "facts.imports".to_owned(),
            params: serde_json::json!({ "kind": ["Dynamic"] }),
        },
        GraphQueryItem {
            op: "graph.impactClosure".to_owned(),
            params: serde_json::json!([["src/index.ts"]]),
        },
    ] {
        let err = run_graph_query(&GraphQueryOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                no_cache: true,
                threads: Some(1),
                ..AnalysisOptions::default()
            },
            queries: vec![bad.clone()],
        })
        .expect_err("invalid query must fail");
        assert_eq!(
            err.code.as_deref(),
            Some("FALLOW_INVALID_QUERY"),
            "expected FALLOW_INVALID_QUERY for {bad:?}, got {err:?}"
        );
    }
}

#[test]
fn code_config_self_mutating_env_still_hits_memo_and_cancellation_stops_worker() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"env-memo-cancel","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(
        root.join("fallow.config.ts"),
        r#"process.env.FALLOW_SELF_MUTATED_TEST_VAR = "set-in-config";
export default (ctx: { env: { get: (k: string) => string | undefined } }) => {
  void ctx.env.get("FALLOW_SELF_MUTATED_TEST_VAR");
  return { ignorePatterns: [] };
};
"#,
    )
    .unwrap();

    let before = eval_count::worker_spawns(root);
    let _ = dead_code_json(root, true, Some(CodeConfigTrust::Allow));
    let _ = dead_code_json(root, true, Some(CodeConfigTrust::Allow));
    assert_eq!(
        eval_count::worker_spawns(root) - before,
        1,
        "a config that mutates process.env before reading ctx.env.get must still hit the process memo"
    );

    // Cancellation stops a slow custom rule promptly instead of waiting for timeout.
    let dir2 = tempfile::tempdir().unwrap();
    let root2 = dir2.path();
    std::fs::create_dir_all(root2.join(".git")).unwrap();
    std::fs::create_dir_all(root2.join("src")).unwrap();
    std::fs::write(
        root2.join("package.json"),
        r#"{"name":"cancel-eval","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(root2.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    std::fs::write(
        root2.join("fallow.config.ts"),
        r#"export default {
  customRules: [{
    namespace: "team",
    id: "slow-loop",
    async check() {
      await new Promise((r) => setTimeout(r, 15000));
    },
  }],
};
"#,
    )
    .unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel);
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        cancel_trigger.store(true, Ordering::Relaxed);
    });

    let start = Instant::now();
    let err = run_dead_code(&DeadCodeOptions {
        analysis: AnalysisOptions {
            root: Some(root2.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            code_config: Some(CodeConfigTrust::Allow),
            cancellation: Some(cancel),
            ..AnalysisOptions::default()
        },
        ..DeadCodeOptions::default()
    })
    .expect_err("cancelled custom rule must fail");
    handle.join().unwrap();
    assert_eq!(err.code.as_deref(), Some("FALLOW_CANCELLED"));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "cancellation must abort well before the 15 s sleep, took {:?}",
        start.elapsed()
    );
}

fn write_dynamic_loader_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"dynamic-loader-facts","main":"src/loader.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/analytics-signals.ts"),
        "export const normalizeLedger = () => 1;\nexport const normalizeSignals = () => 2;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/mixed-a.ts"),
        "export const alpha = () => 1;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/mixed-b.ts"),
        "export const beta = () => 2;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/same.ts"),
        "export const one = () => 1;\nexport const two = () => 2;\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/loader.ts"),
        r"async function loadAnalytics() {
  return import('./analytics-signals');
}

export async function a() {
  const { normalizeLedger } = await loadAnalytics();
  return normalizeLedger();
}

export async function b() {
  const { normalizeSignals, normalizeLedger } = await loadAnalytics();
  return normalizeSignals() + normalizeLedger();
}

async function loadMixedDestructuredFirst() {
  return import('./mixed-a');
}

export async function c1() {
  const { alpha } = await loadMixedDestructuredFirst();
  return alpha();
}

export async function c2() {
  const mod = await loadMixedDestructuredFirst();
  return mod;
}

async function loadMixedWholeFirst() {
  return import('./mixed-b');
}

export async function d1() {
  const mod = await loadMixedWholeFirst();
  return mod;
}

export async function d2() {
  const { beta } = await loadMixedWholeFirst();
  return beta();
}

export async function e1() {
  const { one } = await import('./same');
  return one();
}

export async function e2() {
  const { two } = await import('./same');
  return two();
}
",
    )
    .unwrap();
}

#[test]
fn facts_imports_deduplicates_local_dynamic_loader_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_dynamic_loader_fixture(root);

    let out = run_graph_query(&GraphQueryOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        },
        queries: vec![GraphQueryItem {
            op: "facts.imports".to_owned(),
            params: serde_json::json!({
                "files": ["src/loader.ts"],
                "kind": ["dynamic"],
            }),
        }],
    })
    .expect("facts.imports query should succeed");

    let rows = out.results[0].data.as_array().unwrap();
    assert_eq!(
        rows.len(),
        5,
        "expected 1 row per import() expression (3 loaders + 2 direct imports): {rows:?}"
    );

    let analytics: Vec<_> = rows
        .iter()
        .filter(|row| row["source"] == "./analytics-signals")
        .collect();
    assert_eq!(
        analytics.len(),
        1,
        "analytics loader must collapse to 1 row: {analytics:?}"
    );
    assert_eq!(analytics[0]["line"], 2);
    assert_eq!(
        analytics[0]["names"],
        serde_json::json!(["normalizeLedger", "normalizeSignals"])
    );

    let mixed_a: Vec<_> = rows
        .iter()
        .filter(|row| row["source"] == "./mixed-a")
        .collect();
    assert_eq!(
        mixed_a.len(),
        1,
        "mixed-a loader must collapse to 1 row: {mixed_a:?}"
    );
    assert_eq!(mixed_a[0]["names"], serde_json::json!(["*"]));

    let mixed_b: Vec<_> = rows
        .iter()
        .filter(|row| row["source"] == "./mixed-b")
        .collect();
    assert_eq!(
        mixed_b.len(),
        1,
        "mixed-b loader must collapse to 1 row: {mixed_b:?}"
    );
    assert_eq!(mixed_b[0]["names"], serde_json::json!(["*"]));

    let same: Vec<_> = rows
        .iter()
        .filter(|row| row["source"] == "./same")
        .collect();
    assert_eq!(
        same.len(),
        2,
        "distinct import() spans must stay separate: {same:?}"
    );
    assert_ne!(same[0]["line"], same[1]["line"]);
    assert_eq!(same[0]["names"], serde_json::json!(["one"]));
    assert_eq!(same[1]["names"], serde_json::json!(["two"]));
}
