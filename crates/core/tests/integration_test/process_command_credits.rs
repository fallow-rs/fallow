//! Integration tests for graph-scoped dependency and script-file crediting
//! from static process-spawning calls (`child_process`, `execa`, `zx`, `Bun`).

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat};

use super::common::create_config;

fn write_file(root: &Path, rel: &str, contents: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dirs");
    }
    std::fs::write(path, contents).expect("write file");
}

fn sorted_unused_files(
    root: &Path,
    results: &fallow_core::results::AnalysisResults,
) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

fn sorted_unused_deps(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut deps: Vec<String> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.clone())
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|d| d.dep.package_name.clone()),
        )
        .collect();
    deps.sort();
    deps
}

#[cfg_attr(miri, ignore)]
#[test]
fn live_process_commands_credit_packages_and_script_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "process-credits-live",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "execa": "^9.0.0",
    "zx": "^8.0.0",
    "tsx": "^4.0.0",
    "esbuild": "^0.25.0",
    "prettier": "^3.0.0",
    "dotenv": "^16.0.0",
    "truly-unused-dep": "^1.0.0"
  }
}"#,
    );
    write_file(
        root,
        "src/index.ts",
        r"
import { execSync, spawn, execFile } from 'node:child_process';
import { execa } from 'execa';
import { $ } from 'zx';
const run = (cmd, args) => spawn(cmd, args);

export async function main() {
  spawn(process.execPath, ['--no-warnings', 'scripts/direct.mjs']);
  run('node', ['scripts/wrapped.cjs']);
  run(process.execPath, ['scripts/forwarded.mjs']);
  execSync('tsx scripts/gen.ts');
  spawn('node', ['-r', 'dotenv/config', 'scripts/build.js']);
  execFile('./scripts/shebang.mjs', []);
  await execa('esbuild', ['src/bundle.ts', '--bundle']);
  await $`prettier --check .`;
  Bun.spawn(['node', 'scripts/bun-task.ts']);
}
main();
",
    );
    for script in [
        "scripts/direct.mjs",
        "scripts/wrapped.cjs",
        "scripts/forwarded.mjs",
    ] {
        write_file(root, script, "console.log('ran');");
    }
    write_file(root, "scripts/gen.ts", "console.log('gen');\n");
    write_file(
        root,
        "scripts/build.js",
        "import { helper } from './helper.js';\nconsole.log(helper());\n",
    );
    write_file(
        root,
        "scripts/helper.js",
        "export function helper() { return 1; }\n",
    );
    write_file(
        root,
        "scripts/shebang.mjs",
        "#!/usr/bin/env node\nconsole.log('hi');\n",
    );
    write_file(root, "src/bundle.ts", "console.log('bundle');\n");
    write_file(root, "scripts/bun-task.ts", "console.log('bun');\n");
    write_file(root, "scripts/orphan.ts", "console.log('orphan');\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis succeeds");

    assert_eq!(
        sorted_unused_files(root, &results),
        vec!["scripts/orphan.ts"]
    );
    assert_eq!(sorted_unused_deps(&results), vec!["truly-unused-dep"]);
    assert!(
        results.unlisted_dependencies.is_empty(),
        "process commands must not create unlisted dependencies: {:?}",
        results.unlisted_dependencies
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "process commands must not create unresolved imports: {:?}",
        results.unresolved_imports
    );
}

#[cfg_attr(miri, ignore)]
#[test]
fn dead_module_process_commands_do_not_credit_packages_or_scripts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "process-credits-dead",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": {
    "tsx": "^4.0.0",
    "esbuild": "^0.25.0"
  }
}"#,
    );
    write_file(root, "src/index.ts", "console.log('live entry');\n");
    write_file(
        root,
        "src/dead.ts",
        r"
import { execSync, spawn } from 'node:child_process';
export function neverCalled() {
  execSync('tsx scripts/only-from-dead.ts');
  spawn('esbuild', ['src/dead-bundle.ts', '--bundle']);
}
",
    );
    write_file(
        root,
        "scripts/only-from-dead.ts",
        "console.log('dead script');\n",
    );
    write_file(root, "src/dead-bundle.ts", "console.log('dead bundle');\n");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis succeeds");

    assert_eq!(
        sorted_unused_files(root, &results),
        vec![
            "scripts/only-from-dead.ts",
            "src/dead-bundle.ts",
            "src/dead.ts",
        ]
    );
    assert_eq!(sorted_unused_deps(&results), vec!["esbuild", "tsx"]);
}

#[cfg_attr(miri, ignore)]
#[test]
fn warm_graph_cache_preserves_process_command_credits_and_updates_on_body_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "process-credits-cache",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": {
    "tsx": "^4.0.0"
  }
}"#,
    );
    write_file(
        root,
        "src/index.ts",
        r"
import { execSync } from 'node:child_process';
execSync('tsx scripts/initial.ts');
",
    );
    write_file(root, "scripts/initial.ts", "console.log('initial');\n");
    write_file(root, "scripts/added.ts", "console.log('added');\n");

    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        1,
        false,
        true,
        None,
    );

    let cold = crate::run(&config).expect("cold run");
    assert_eq!(sorted_unused_files(root, &cold), vec!["scripts/added.ts"]);
    assert!(sorted_unused_deps(&cold).is_empty());

    let warm = crate::run(&config).expect("warm run");
    assert_eq!(sorted_unused_files(root, &warm), vec!["scripts/added.ts"]);
    assert!(sorted_unused_deps(&warm).is_empty());

    // Body-only edit (imports stay unchanged) adds a second spawned script.
    write_file(
        root,
        "src/index.ts",
        r"
import { execSync } from 'node:child_process';
execSync('tsx scripts/initial.ts');
execSync('node scripts/added.ts');
",
    );

    let after_edit = crate::run(&config).expect("warm run after body edit");
    assert!(
        sorted_unused_files(root, &after_edit).is_empty(),
        "body edit adding a spawned script must update warm graph reachability: {:?}",
        sorted_unused_files(root, &after_edit)
    );
    assert!(sorted_unused_deps(&after_edit).is_empty());
}

#[cfg_attr(miri, ignore)]
#[test]
fn workspace_scoped_process_commands_resolve_workspace_scripts_and_deps() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "monorepo",
  "private": true,
  "workspaces": ["packages/*"]
}"#,
    );
    write_file(
        root,
        "packages/app/package.json",
        r#"{
  "name": "@mono/app",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": {
    "tsx": "^4.0.0",
    "unused-ws-dep": "^1.0.0"
  }
}"#,
    );
    write_file(
        root,
        "packages/app/src/index.ts",
        r"
import { spawnSync } from 'node:child_process';
spawnSync('tsx', ['scripts/task.ts']);
",
    );
    write_file(
        root,
        "packages/app/scripts/task.ts",
        "console.log('ws task');\n",
    );
    write_file(
        root,
        "packages/app/scripts/orphan.ts",
        "console.log('ws orphan');\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis succeeds");

    assert_eq!(
        sorted_unused_files(root, &results),
        vec!["packages/app/scripts/orphan.ts"]
    );
    assert_eq!(sorted_unused_deps(&results), vec!["unused-ws-dep"]);
}

#[cfg_attr(miri, ignore)]
#[test]
fn interpolated_templates_and_non_module_runners_do_not_overcredit_index_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "process-credits-precision",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "zx": "^8.0.0",
    "tsx": "^4.0.0",
    "vitest": "^3.0.0"
  }
}"#,
    );
    write_file(
        root,
        "src/index.ts",
        r"
import { execSync } from 'node:child_process';
import { $ } from 'zx';

export async function main(name: string, sfx: string) {
  await $`tsx src/partial/${name}`;
  await $`node scripts/build${sfx}.js`;
  execSync('vitest run src/filter-dir');
  execSync('node scripts/mod-dir');
  execSync('node scripts/compiled.js');
}
main('a', 'b');
",
    );
    write_file(
        root,
        "src/partial/index.ts",
        "export const deadPartial = 1;\n",
    );
    write_file(root, "scripts/build.js", "console.log('dead build');\n");
    write_file(
        root,
        "src/filter-dir/index.ts",
        "export const deadFilterIndex = 1;\n",
    );
    write_file(
        root,
        "scripts/mod-dir/index.ts",
        "console.log('live module dir');\n",
    );
    write_file(
        root,
        "scripts/compiled.ts",
        "console.log('live swapped ts');\n",
    );

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis succeeds");

    assert_eq!(
        sorted_unused_files(root, &results),
        vec![
            "scripts/build.js",
            "src/filter-dir/index.ts",
            "src/partial/index.ts",
        ]
    );
    assert!(sorted_unused_deps(&results).is_empty());
}
