//! Regression tests for #7982:
//! 1. Code config glob and workspace inputs trigger the own-config base pass.
//! 2. Type-aware findings exposed by a config edit (such as `constant-parameter`)
//!    are reported as introduced when `--type-aware` is active.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{
    CommandOutput, commit_all, git, parse_json, run_fallow_raw_with_env, type_aware_sidecar_command,
};

fn init_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
}

fn introduced_labels(json: &serde_json::Value) -> Vec<String> {
    let mut labels = Vec::new();
    for finding in json["dead_code"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if finding["details"]["introduced"].as_bool() != Some(true) {
            continue;
        }
        let symbol = [
            "parameter_name",
            "member_name",
            "export_name",
            "package_name",
        ]
        .into_iter()
        .find_map(|field| finding["details"][field].as_str())
        .unwrap_or_default();
        labels.push(format!(
            "{} {} {}",
            finding["rule"].as_str().unwrap_or_default(),
            finding["location"]["path"]
                .as_str()
                .unwrap_or_default()
                .replace('\\', "/"),
            symbol
        ));
    }
    labels.sort();
    labels
}

#[test]
fn code_config_glob_and_workspace_changes_introduce_unused_type() {
    // Case 1a: deleting a file matched by `ctx.fs.glob` removes an entry point.
    let glob_tmp = TempDir::new().unwrap();
    let dir = glob_tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "app", "private": true}"#,
    )
    .unwrap();
    fs::write(
        dir.join("fallow.config.ts"),
        "export default async (ctx) => {\n  const features = await ctx.fs.glob('*.feature.json');\n  const entry = ['src/index.ts'];\n  if (features.length > 0) entry.push('src/lib.ts');\n  return { entry, rules: { 'unused-type': 'error' } };\n};\n",
    )
    .unwrap();
    fs::write(dir.join("a.feature.json"), "{}").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from \"./lib\";\nconsole.log(used());\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export const used = () => 1;\nexport type Shape = { a: number };\n",
    )
    .unwrap();
    init_repo(dir);
    fs::remove_file(dir.join("a.feature.json")).unwrap();
    commit_all(dir, "delete feature file");

    let run_glob_audit = || {
        let output = run_fallow_raw_with_env(
            &[
                "audit",
                "--root",
                dir.to_str().unwrap(),
                "--base",
                "main",
                "--format",
                "json",
                "--quiet",
                "--no-css",
            ],
            &[("FALLOW_CODE_CONFIG", "allow")],
        );
        assert_eq!(output.code, 1, "stderr: {}", output.stderr);
        introduced_labels(&parse_json(&output))
    };
    assert_eq!(
        run_glob_audit(),
        ["unused-type src/lib.ts Shape"],
        "cold cache must introduce the unused type after glob match deletion"
    );
    assert_eq!(
        run_glob_audit(),
        ["unused-type src/lib.ts Shape"],
        "warm cache must match cold cache for glob match deletion"
    );

    // Case 1b: renaming a workspace observed via `ctx.workspaces` removes an entry point.
    let ws_tmp = TempDir::new().unwrap();
    let dir = ws_tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("packages/alpha")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/alpha/package.json"),
        r#"{"name": "@app/alpha", "version": "1.0.0"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("fallow.config.ts"),
        "export default (ctx) => {\n  const entry = ['src/index.ts'];\n  if (ctx.workspaces.some((w) => w.name === '@app/alpha')) entry.push('src/lib.ts');\n  return { entry, rules: { 'unused-type': 'error' } };\n};\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from \"./lib\";\nconsole.log(used());\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export const used = () => 1;\nexport type Shape = { a: number };\n",
    )
    .unwrap();
    init_repo(dir);
    fs::write(
        dir.join("packages/alpha/package.json"),
        r#"{"name": "@app/beta", "version": "1.0.0"}"#,
    )
    .unwrap();
    commit_all(dir, "rename workspace");

    let output = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-css",
        ],
        &[("FALLOW_CODE_CONFIG", "allow")],
    );
    assert_eq!(output.code, 1, "stderr: {}", output.stderr);
    assert_eq!(
        introduced_labels(&parse_json(&output)),
        ["unused-type src/lib.ts Shape"],
        "workspace rename must trigger own-config pass and introduce the unused type"
    );

    // Case 1c: a glob matching docs (`features/*.md`) must not reuse head as base.
    let doc_tmp = TempDir::new().unwrap();
    let dir = doc_tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("features")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "app", "private": true}"#,
    )
    .unwrap();
    fs::write(
        dir.join("fallow.config.ts"),
        "export default async (ctx) => {\n  const docs = await ctx.fs.glob('features/*.md');\n  const entry = ['src/index.ts'];\n  if (docs.length > 0) entry.push('src/lib.ts');\n  return { entry, rules: { 'unused-type': 'error' } };\n};\n",
    )
    .unwrap();
    fs::write(dir.join("features/a.md"), "# feature\n").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from \"./lib\";\nconsole.log(used());\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export const used = () => 1;\nexport type Shape = { a: number };\n",
    )
    .unwrap();
    init_repo(dir);
    fs::remove_file(dir.join("features/a.md")).unwrap();
    commit_all(dir, "delete doc matched by glob");

    let doc_output = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-css",
        ],
        &[("FALLOW_CODE_CONFIG", "allow")],
    );
    assert_eq!(doc_output.code, 1, "stderr: {}", doc_output.stderr);
    assert_eq!(
        introduced_labels(&parse_json(&doc_output)),
        ["unused-type src/lib.ts Shape"],
        "deleting a doc file matched by a code-config glob must introduce the unused type"
    );

    // Case 1d: gitignored glob matches absent from base must not introduce old findings.
    let ign_tmp = TempDir::new().unwrap();
    let dir = ign_tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("generated")).unwrap();
    fs::write(
        dir.join(".gitignore"),
        ".fallow\nnode_modules\ngenerated/\n",
    )
    .unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "app", "private": true}"#,
    )
    .unwrap();
    fs::write(
        dir.join("fallow.config.ts"),
        "export default async (ctx) => {\n  const gen = await ctx.fs.glob('generated/*.json');\n  const entry = ['src/index.ts'];\n  if (gen.length === 0) entry.push('src/lib.ts');\n  return { entry, rules: { 'unused-export': 'error' } };\n};\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from \"./lib\";\nconsole.log(used());\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export const used = () => 1;\nexport const oldUnused = () => 2;\n",
    )
    .unwrap();
    init_repo(dir);
    fs::write(dir.join("generated/state.json"), "{}").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { used } from \"./lib\";\nconsole.log(used(), 1);\n",
    )
    .unwrap();
    commit_all(dir, "edit index with gitignored generated file present");

    let ign_output = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-css",
        ],
        &[("FALLOW_CODE_CONFIG", "allow")],
    );
    assert_eq!(ign_output.code, 0, "stderr: {}", ign_output.stderr);
    assert!(
        introduced_labels(&parse_json(&ign_output)).is_empty(),
        "gitignored glob match absent from base must not introduce old findings"
    );
}

#[test]
fn a_change_to_a_text_file_that_the_code_config_reads_introduces_unused_type() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    for (path, text) in [
        (".gitignore", ".fallow\nnode_modules\n"),
        ("package.json", r#"{"name": "app", "private": true}"#),
        ("entries.txt", "lib\n"),
        (
            "fallow.config.ts",
            "export default async (ctx) => {\n  const text = await ctx.fs.readText('entries.txt');\n  const entry = ['src/index.ts'];\n  if (text.includes('lib')) entry.push('src/lib.ts');\n  return { entry, rules: { 'unused-type': 'error' } };\n};\n",
        ),
        (
            "src/index.ts",
            "import { used } from \"./lib\";\nconsole.log(used());\n",
        ),
        (
            "src/lib.ts",
            "export const used = () => 1;\nexport type Shape = { a: number };\n",
        ),
    ] {
        fs::write(dir.join(path), text).unwrap();
    }
    init_repo(dir);
    fs::write(dir.join("entries.txt"), "none\n").unwrap();
    commit_all(dir, "edit entries");

    for cache in ["cold", "warm"] {
        let output = run_fallow_raw_with_env(
            &[
                "audit",
                "--root",
                dir.to_str().unwrap(),
                "--base",
                "main",
                "--format",
                "json",
                "--quiet",
                "--no-css",
            ],
            &[("FALLOW_CODE_CONFIG", "allow")],
        );
        assert_eq!(output.code, 1, "stderr: {}", output.stderr);
        assert_eq!(
            introduced_labels(&parse_json(&output)),
            ["unused-type src/lib.ts Shape"],
            "{cache} cache"
        );
    }
}

#[test]
fn type_aware_config_change_introduces_constant_parameter() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "app", "private": true}"#,
    )
    .unwrap();
    fs::write(
        dir.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"Bundler","strict":true,"noEmit":true},"include":["src/**/*"]}"#,
    )
    .unwrap();
    // Enable `typeAware` in config (not via `--type-aware` CLI flag) so the
    // second audit run exercises the persisted base snapshot cache.
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"entry":["src/index.ts","src/lib.ts"],"typeAware":{"enabled":true},"rules":{"constant-parameter":"error"}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.ts"),
        "export function greet(name: string, prefix = 'hi'): string {\n  return prefix + name;\n}\n",
    )
    .unwrap();
    // `src/old.ts` is already non-entry on base, so its constant-parameter finding
    // must remain inherited after the config edit.
    fs::write(
        dir.join("src/old.ts"),
        "export function legacy(name: string, tag = 'v1'): string {\n  return tag + name;\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { greet } from './lib';\nimport { legacy } from './old';\nfunction run(a: string, b: string) {\n  return greet('x', a) + greet('y', b) + legacy('x', a) + legacy('y', b);\n}\nconsole.log(run('p1', 'p2'));\n",
    )
    .unwrap();
    init_repo(dir);
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"entry":["src/index.ts"],"typeAware":{"enabled":true},"rules":{"constant-parameter":"error"}}"#,
    )
    .unwrap();
    commit_all(dir, "remove src/lib.ts from entry");

    let run_audit = || {
        let output = type_aware_sidecar_command(&[
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-css",
        ])
        .output()
        .unwrap();
        let output = CommandOutput::from_process(output);
        assert_eq!(output.code, 1, "stderr: {}", output.stderr);
        introduced_labels(&parse_json(&output))
    };
    assert_eq!(
        run_audit(),
        ["constant-parameter src/lib.ts prefix"],
        "cold cache must introduce src/lib.ts prefix while keeping src/old.ts tag inherited"
    );
    assert_eq!(
        run_audit(),
        ["constant-parameter src/lib.ts prefix"],
        "warm cache must match cold cache for type-aware own-config settlement"
    );
}
