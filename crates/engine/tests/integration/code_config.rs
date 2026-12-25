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
    AnalysisOptions, AuditOptions, DeadCodeOptions, run_audit, run_dead_code,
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
