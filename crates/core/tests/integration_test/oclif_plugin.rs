//! Integration tests for the oclif plugin.

use std::path::Path;

use fallow_types::results::AnalysisResults;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, contents) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
}

fn analyze(files: &[(&str, &str)]) -> (tempfile::TempDir, AnalysisResults) {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(dir.path(), files);
    let results = crate::run(&create_config(dir.path().to_path_buf())).expect("analysis");
    (dir, results)
}

/// The unused exports as `path:name`, under `includeEntryExports`.
fn unused_entry_exports(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    write_files(dir.path(), files);
    let mut config = create_config(dir.path().to_path_buf());
    config.runtime = config
        .runtime
        .with(fallow_config::ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
    let results = crate::run(&config).expect("analysis");
    let mut exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| {
            let export = &finding.export;
            let path = export.path.strip_prefix(dir.path()).unwrap_or(&export.path);
            let path = path.to_string_lossy().replace('\\', "/");
            format!("{path}:{}", export.export_name)
        })
        .collect();
    exports.sort_unstable();
    exports
}

/// The names of the unused dependencies and devDependencies.
fn unused_packages(results: &AnalysisResults) -> Vec<&str> {
    let mut names: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|finding| finding.dep.package_name.as_str()),
        )
        .collect();
    names.sort_unstable();
    names
}

fn unused_files(root: &Path, results: &AnalysisResults) -> Vec<String> {
    let mut paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(root)
                .unwrap_or(&finding.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    paths.sort_unstable();
    paths
}

const COMMAND: &str =
    "import { Command } from '@oclif/core';\nexport default class extends Command {}\n";
const INDEX: &str = "export { run } from '@oclif/core';\n";
const HOOK: &str = "export default async function hook() {}\n";
const ORPHAN: &str = "export const orphan = 1;\n";
const TSCONFIG: &str = r#"{"compilerOptions":{"outDir":"dist","rootDir":"src"},"include":["src"]}"#;

#[test]
fn oclif_plugins_commands_and_hooks_are_used() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": {
                    "@oclif/core": "^4.0.0",
                    "@oclif/plugin-version": "^2.0.0",
                    "left-pad": "1.3.0"
                },
                "devDependencies": { "@oclif/plugin-plugins": "^5.0.0" },
                "oclif": {
                    "commands": "./dist/commands",
                    "plugins": ["@oclif/plugin-version"],
                    "devPlugins": ["@oclif/plugin-plugins"],
                    "hooks": {
                        "init": "./dist/hooks/init",
                        "prerun": ["./dist/hooks/prerun.js"],
                        "postrun": { "target": "./dist/hooks/postrun.js", "identifier": "hook" },
                        "command_not_found": [{ "target": "./dist/hooks/not-found" }]
                    }
                }
            }"#,
        ),
        ("tsconfig.json", TSCONFIG),
        ("src/commands/hello.ts", COMMAND),
        ("src/commands/config/get.ts", COMMAND),
        ("src/hooks/init.ts", HOOK),
        ("src/hooks/prerun.ts", HOOK),
        ("src/hooks/postrun.ts", "export async function hook() {}\n"),
        ("src/hooks/not-found/index.ts", HOOK),
        ("src/hooks/unlisted.ts", HOOK),
        ("src/orphan.ts", ORPHAN),
    ]);

    assert_eq!(unused_packages(&results), ["left-pad"]);
    assert_eq!(
        unused_files(dir.path(), &results),
        ["src/hooks/unlisted.ts", "src/orphan.ts"]
    );
}

#[test]
fn oclif_plugin_globs_match_the_dependencies_that_oclif_loads() {
    let (_dir, results) = analyze(&[
        ("src/index.ts", INDEX),
        (
            "package.json",
            r#"{
            "name": "demo-cli",
            "dependencies": {
                "@oclif/core": "^4.0.0",
                "@oclif/plugin-help": "^6.0.0",
                "@oclif/plugin-version": "^2.0.0",
                "@acme/cli-plugin-a": "^1.0.0",
                "@acme/cli-plugin-b": "^1.0.0",
                "left-pad": "1.3.0",
                "@acme/right-pad": "^1.0.0"
            },
            "devDependencies": {
                "@oclif/plugin-not-loaded": "^1.0.0",
                "cli-dev-tools": "^1.0.0",
                "unused-control": "^1.0.0"
            },
            "oclif": {
                "plugins": ["@oclif/plugin-*", "@acme/cli-plugin-{a,b}", "./local-plugin", "*-pad"],
                "devPlugins": ["cli-dev-*"]
            }
        }"#,
        ),
    ]);

    // `*-pad` matches `left-pad` and no scoped name, because `*` stops at `/`.
    assert_eq!(
        unused_packages(&results),
        [
            "@acme/right-pad",
            "@oclif/plugin-not-loaded",
            "unused-control"
        ]
    );
}

#[test]
fn oclif_negated_plugin_glob_loads_every_other_dependency() {
    // As in `minimatch`, each leading `!` is a negation, also before `(`. So
    // `!(name)` is the negation of the literal `(name)`, not an extglob.
    for (pattern, unused) in [
        (
            "!@acme/cli-plugin-skipped",
            &["@acme/cli-plugin-skipped", "unused-control"][..],
        ),
        ("!(@acme/cli-plugin-skipped)", &["unused-control"]),
        (
            "@acme/cli-plugin-!(skipped)",
            &["@acme/cli-plugin-skipped", "unused-control"],
        ),
        (
            "!!@acme/cli-plugin-a",
            &["@acme/cli-plugin-skipped", "unused-control"],
        ),
    ] {
        let manifest = format!(
            r#"{{
                "name": "demo-cli",
                "dependencies": {{
                    "@oclif/core": "^4.0.0",
                    "@acme/cli-plugin-a": "^1.0.0",
                    "@acme/cli-plugin-skipped": "^1.0.0"
                }},
                "devDependencies": {{ "unused-control": "^1.0.0" }},
                "oclif": {{ "plugins": ["{pattern}"] }}
            }}"#
        );
        let (_dir, results) = analyze(&[("src/index.ts", INDEX), ("package.json", &manifest)]);

        assert_eq!(unused_packages(&results), unused, "{pattern}");
    }
}

#[test]
fn oclif_explicit_command_target_is_the_only_command_entry() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": {
                    "commands": {
                        "strategy": "explicit",
                        "target": "./dist/registry.js",
                        "identifier": "COMMANDS"
                    }
                }
            }"#,
        ),
        ("tsconfig.json", TSCONFIG),
        (
            "src/registry.ts",
            "import Hello from './commands/hello.js';\nexport const COMMANDS = { hello: Hello };\n",
        ),
        ("src/commands/hello.ts", COMMAND),
        ("src/commands/unregistered.ts", COMMAND),
    ]);

    assert_eq!(
        unused_files(dir.path(), &results),
        ["src/commands/unregistered.ts"]
    );
}

#[test]
fn oclif_pattern_command_target_covers_its_directory() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": { "commands": { "strategy": "pattern", "target": "./lib/cmds" } }
            }"#,
        ),
        ("src/cmds/hello.ts", COMMAND),
        ("src/cmds/types.d.ts", "export type Unused = string;\n"),
        ("src/other.ts", ORPHAN),
    ]);

    // oclif does not load declaration files.
    assert_eq!(
        unused_files(dir.path(), &results),
        ["src/cmds/types.d.ts", "src/other.ts"]
    );
}

#[test]
fn oclif_module_named_like_an_output_directory_maps_to_its_source() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": { "hooks": { "init": "./dist/hooks/build" } }
            }"#,
        ),
        ("src/hooks/build.ts", HOOK),
        ("src/orphan.ts", ORPHAN),
    ]);

    assert_eq!(unused_files(dir.path(), &results), ["src/orphan.ts"]);
}

#[test]
fn oclif_output_directory_as_command_directory_maps_to_src() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": { "commands": "./dist" }
            }"#,
        ),
        ("src/hello.ts", COMMAND),
        ("scripts/orphan.ts", ORPHAN),
    ]);

    assert_eq!(unused_files(dir.path(), &results), ["scripts/orphan.ts"]);
}

#[test]
fn oclif_config_files_are_read() {
    for (config_path, contents) in [
        (
            ".oclifrc",
            r#"{ "plugins": ["@oclif/plugin-*"], "commands": "./dist/commands" }"#,
        ),
        (
            ".oclifrc.json",
            r#"{ "plugins": ["@oclif/plugin-help"], "commands": "./dist/commands" }"#,
        ),
        (
            ".oclifrc.cjs",
            "module.exports = { plugins: ['@oclif/plugin-help'], commands: './dist/commands' };\n",
        ),
        (
            "oclif.config.mjs",
            "export default { plugins: ['@oclif/plugin-help'], commands: './dist/commands' };\n",
        ),
    ] {
        let (dir, results) = analyze(&[
            (
                "package.json",
                r#"{
                    "name": "demo-cli",
                    "dependencies": {
                        "@oclif/core": "^4.0.0",
                        "@oclif/plugin-help": "^6.0.0",
                        "left-pad": "1.3.0"
                    }
                }"#,
            ),
            (config_path, contents),
            ("src/commands/hello.ts", COMMAND),
            ("src/orphan.ts", ORPHAN),
        ]);

        assert_eq!(unused_packages(&results), ["left-pad"], "{config_path}");
        assert_eq!(
            unused_files(dir.path(), &results),
            ["src/orphan.ts"],
            "{config_path}"
        );
    }
}

#[test]
fn oclif_plugins_of_a_workspace_do_not_credit_a_sibling() {
    let (_dir, results) = analyze(&[
        (
            "package.json",
            r#"{ "name": "root", "private": true, "workspaces": ["packages/*"] }"#,
        ),
        (
            "packages/cli/package.json",
            r#"{
                "name": "cli",
                "dependencies": { "@oclif/core": "^4.0.0", "@oclif/plugin-help": "^6.0.0" },
                "oclif": { "plugins": ["@oclif/plugin-help"] }
            }"#,
        ),
        (
            "packages/other/package.json",
            r#"{ "name": "other", "dependencies": { "@oclif/plugin-help": "^6.0.0" } }"#,
        ),
    ]);

    let unused: Vec<String> = results
        .unused_dependencies
        .iter()
        .filter(|finding| finding.dep.package_name == "@oclif/plugin-help")
        .map(|finding| finding.dep.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(unused.len(), 1, "{unused:?}");
    assert!(
        unused[0].ends_with("packages/other/package.json"),
        "{unused:?}"
    );
}

#[test]
fn oclif_output_paths_map_to_sources_with_and_without_src() {
    // With the package root as `rootDir`, `outDir/src/x` comes from `src/x`
    // and `outDir/x` comes from `x`.
    for (output, source) in [
        ("./dist/src", "src/"),
        ("./build/src", "src/"),
        ("./dist", ""),
        ("./dist/esm", ""),
    ] {
        let manifest = format!(
            r#"{{
                "name": "demo-cli",
                "dependencies": {{ "@oclif/core": "^4.0.0" }},
                "oclif": {{
                    "commands": "{output}/commands",
                    "hooks": {{ "init": "{output}/hooks/init", "prerun": "{output}/prerun" }}
                }}
            }}"#
        );
        let command = format!("{source}commands/hello.ts");
        let hook = format!("{source}hooks/init.ts");
        let top_level_hook = format!("{source}prerun.ts");
        let (dir, results) = analyze(&[
            ("package.json", &manifest),
            (&command, COMMAND),
            (&hook, HOOK),
            (&top_level_hook, HOOK),
            ("scripts/orphan.ts", ORPHAN),
        ]);

        assert_eq!(
            unused_files(dir.path(), &results),
            ["scripts/orphan.ts"],
            "{output}"
        );
    }
}

#[test]
fn oclif_help_class_is_loaded_like_a_hook() {
    for help_class in [
        r#""./dist/help""#,
        r#"{ "target": "./dist/help", "identifier": "Help" }"#,
    ] {
        let manifest = format!(
            r#"{{
                "name": "demo-cli",
                "dependencies": {{
                    "@oclif/core": "^4.0.0",
                    "chalk": "^5.0.0",
                    "left-pad": "1.3.0"
                }},
                "oclif": {{ "helpClass": {help_class} }}
            }}"#
        );
        let (dir, results) = analyze(&[
            ("src/index.ts", INDEX),
            ("package.json", &manifest),
            (
                "src/help.ts",
                "import chalk from 'chalk';\nimport { format } from './format.js';\n\
                 export default class Help { show() { return chalk(format()); } }\n",
            ),
            ("src/format.ts", "export const format = () => 'help';\n"),
            ("src/orphan.ts", ORPHAN),
        ]);

        assert_eq!(unused_packages(&results), ["left-pad"], "{help_class}");
        assert_eq!(
            unused_files(dir.path(), &results),
            ["src/orphan.ts"],
            "{help_class}"
        );
    }
}

#[test]
fn oclif_paths_with_a_leading_slash_are_relative_to_the_package() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": {
                    "commands": "/dist/commands",
                    "helpClass": "/dist/help",
                    "hooks": {
                        "preparse": "/dist/hooks/preparse",
                        "init": "/dist/../outside/init"
                    }
                }
            }"#,
        ),
        ("src/commands/hello.ts", COMMAND),
        ("src/help.ts", HOOK),
        ("src/hooks/preparse.ts", HOOK),
        // A path with `..` is not followed.
        ("outside/init.ts", HOOK),
    ]);

    assert_eq!(unused_files(dir.path(), &results), ["outside/init.ts"]);
}

#[test]
fn oclif_command_directory_skips_colocated_tests() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": { "commands": "./src/commands" }
            }"#,
        ),
        ("src/commands/hello.tsx", COMMAND),
        ("src/commands/hello.test.tsx", ORPHAN),
        ("src/commands/hello.spec.tsx", ORPHAN),
        ("src/commands/hello.test.ts", ORPHAN),
    ]);

    assert_eq!(
        unused_files(dir.path(), &results),
        [
            "src/commands/hello.spec.tsx",
            "src/commands/hello.test.ts",
            "src/commands/hello.test.tsx"
        ]
    );
}

#[test]
fn oclif_module_paths_are_not_read_as_globs() {
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": {
                    "helpClass": "./src/{a}/help",
                    "hooks": { "init": "./src/[h]ooks/init.js" }
                }
            }"#,
        ),
        ("src/{a}/help.ts", HOOK),
        ("src/a/help.ts", HOOK),
        ("src/[h]ooks/init.js", HOOK),
        ("src/hooks/init.js", HOOK),
    ]);

    assert_eq!(
        unused_files(dir.path(), &results),
        ["src/a/help.ts", "src/hooks/init.js"]
    );
}

#[test]
fn oclif_loaded_exports_are_used_under_include_entry_exports() {
    let unused = unused_entry_exports(&[
        (
            "package.json",
            r#"{
                "name": "demo-cli",
                "dependencies": { "@oclif/core": "^4.0.0" },
                "oclif": {
                    "commands": "./dist/commands",
                    "helpClass": { "target": "./dist/help", "identifier": "Help" },
                    "hooks": {
                        "init": { "target": "./dist/hooks/init", "identifier": "default" },
                        "prerun": { "target": "./dist/hooks/prerun", "identifier": "hook" },
                        "postrun": [{ "target": "./dist/hooks/postrun", "identifier": "run" }]
                    }
                }
            }"#,
        ),
        (
            "src/commands/hello.ts",
            "export default class Hello {}\nexport const topic = 1;\n",
        ),
        ("src/hooks/init.ts", "export async function init() {}\n"),
        ("src/hooks/prerun.ts", "export async function hook() {}\n"),
        (
            "src/hooks/postrun.ts",
            "export async function run() {}\nexport const extra = 1;\n",
        ),
        (
            "src/help.ts",
            "export class Help {}\nexport const extra = 1;\n",
        ),
    ]);

    // `init.ts` has no default export, so oclif takes another function of it.
    assert_eq!(unused, ["src/help.ts:extra", "src/hooks/postrun.ts:extra"]);
}

#[test]
fn oclif_command_target_exports_are_used_under_include_entry_exports() {
    for (strategy, unused) in [
        ("explicit", &["src/registry.ts:extra"][..]),
        // The target is a command file, which oclif scans for its class.
        ("single", &[]),
    ] {
        let manifest = format!(
            r#"{{
                "name": "demo-cli",
                "dependencies": {{ "@oclif/core": "^4.0.0" }},
                "oclif": {{ "commands": {{
                    "strategy": "{strategy}", "target": "./dist/registry", "identifier": "COMMANDS"
                }} }}
            }}"#
        );
        let exports = unused_entry_exports(&[
            ("package.json", &manifest),
            (
                "src/registry.ts",
                "export const COMMANDS = {};\nexport const extra = 1;\n",
            ),
        ]);

        assert_eq!(exports, unused, "{strategy}");
    }
}

#[test]
fn oclif_workspace_config_file_is_read_from_the_workspace() {
    // The root also depends on `@oclif/core`, so the root run reads the config
    // file of the workspace too.
    let (dir, results) = analyze(&[
        (
            "package.json",
            r#"{
                "name": "root",
                "private": true,
                "workspaces": ["packages/*"],
                "dependencies": { "@oclif/core": "^4.0.0", "@oclif/plugin-unused": "^1.0.0" }
            }"#,
        ),
        (
            "packages/cli/package.json",
            r#"{
                "name": "cli",
                "dependencies": { "@oclif/plugin-help": "^6.0.0", "left-pad": "1.3.0" }
            }"#,
        ),
        (
            "packages/cli/.oclifrc.json",
            r#"{
                "plugins": ["@oclif/plugin-*"],
                "commands": "./dist/commands",
                "hooks": { "init": "./dist/hooks/init" }
            }"#,
        ),
        ("packages/cli/src/commands/hello.ts", COMMAND),
        ("packages/cli/src/hooks/init.ts", HOOK),
        ("packages/cli/src/orphan.ts", ORPHAN),
    ]);

    assert_eq!(
        unused_packages(&results),
        ["@oclif/plugin-unused", "left-pad"]
    );
    assert_eq!(
        unused_files(dir.path(), &results),
        ["packages/cli/src/orphan.ts"]
    );
}
