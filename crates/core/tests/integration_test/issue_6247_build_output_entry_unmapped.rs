//! A `package.json` entry can point to a bundle that a build step makes from
//! a source file with another name, for example through a bundler plugin and
//! a virtual module (issue #6247). Fallow maps no source file to such an
//! entry, so the source and its imports can show as unused files. When the
//! run reports an unused file, the dead-code pass records one
//! `build-output-entry-unmapped` diagnostic for each such entry. The message
//! names the `entry` config option as the fix.

use std::fs;
use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, ResolvedConfig};

use super::common::create_config;

const KIND: &str = "build-output-entry-unmapped";

fn write_file(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, contents).expect("write fixture file");
}

/// The serialized entries of this kind that the registry holds for the root.
fn reported(config: &ResolvedConfig) -> Vec<serde_json::Value> {
    fallow_config::workspace_diagnostics_for(&config.root)
        .into_iter()
        .filter(|diagnostic| diagnostic.kind.id() == KIND)
        .map(|diagnostic| {
            let relative = diagnostic.into_root_relative(&config.root);
            serde_json::to_value(&relative).expect("diagnostic serializes")
        })
        .collect()
}

/// The project of the issue: the `./widget` export names a bundle that a
/// Vite plugin builds from `src/widget.tsx`. No file name connects the two.
fn write_widget_project(root: &Path, exports: &str) {
    write_file(
        root,
        "package.json",
        &format!(r#"{{ "name": "issue-6247", "type": "module", "exports": {exports} }}"#),
    );
    write_file(
        root,
        "src/server.ts",
        "export const add = (a: number, b: number): number => a + b;\n",
    );
    write_file(
        root,
        "src/widget.tsx",
        "import { helper } from './widget-helper';\nexport const render = (): string => helper();\n",
    );
    write_file(
        root,
        "src/widget-helper.ts",
        "export const helper = (): string => 'hi';\n",
    );
}

const WIDGET_EXPORTS: &str = r#"{
    ".": "./src/server.ts",
    "./widget": "./dist/widget-bundle.cjs",
    "./style.css": "./dist/style.css",
    "./types": { "types": "./dist/types.d.ts" }
}"#;

/// The root-relative paths of the unused files, sorted.
fn unused_paths(
    config: &ResolvedConfig,
    results: &fallow_core::results::AnalysisResults,
) -> Vec<String> {
    let mut paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| {
            finding
                .file
                .path
                .strip_prefix(&config.root)
                .expect("unused file under the root")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    paths.sort();
    paths
}

fn analyze(config: &ResolvedConfig) -> fallow_core::results::AnalysisResults {
    fallow_core::analyze(config).expect("analysis succeeds")
}

#[test]
fn an_export_of_a_bundle_with_no_source_names_the_entry_option() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(&root, WIDGET_EXPORTS);

    let config = create_config(root);
    let results = analyze(&config);
    assert_eq!(
        unused_paths(&config, &results),
        ["src/widget-helper.ts", "src/widget.tsx"],
        "the widget source is unused without an entry"
    );

    let entries = reported(&config);
    assert_eq!(
        entries.len(),
        1,
        "only the script bundle is reported, not the stylesheet or the declaration file: {entries:?}"
    );
    let entry = &entries[0];
    assert_eq!(entry["field"], "exports");
    assert_eq!(entry["entry"], "./dist/widget-bundle.cjs");
    assert_eq!(entry["path"], "package.json");
    assert_eq!(entry["degrades_analysis"], true);
    let message = entry["message"].as_str().expect("message is a string");
    assert!(
        message.contains("./dist/widget-bundle.cjs") && message.contains("`entry`"),
        "the message names the export target and the `entry` option: {message}"
    );
}

#[test]
fn a_configured_entry_for_the_source_clears_the_diagnostic() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(&root, WIDGET_EXPORTS);
    write_file(&root, "src/unused.ts", "export const unused = 1;\n");

    let config = FallowConfig {
        entry: vec!["src/widget.tsx".to_owned()],
        ..Default::default()
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let results = analyze(&config);
    assert_eq!(
        unused_paths(&config, &results),
        ["src/unused.ts"],
        "the entry reaches the widget, and src/unused.ts stays unused"
    );
    assert!(
        reported(&config).is_empty(),
        "a config with an `entry` pattern already uses the remedy"
    );
}

#[test]
fn a_bundle_with_a_same_stem_source_is_not_reported() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(
        &root,
        r#"{ ".": "./dist/server.js", "./widget": "./dist/widget.js" }"#,
    );
    write_file(&root, "src/unused.ts", "export const unused = 1;\n");

    let config = create_config(root);
    let results = analyze(&config);
    assert!(
        !results.unused_files.is_empty(),
        "src/unused.ts is unused, so the pass runs"
    );
    assert!(
        reported(&config).is_empty(),
        "both exports map to a source file of the same stem"
    );
}

/// With a `src/index.ts`, an output entry with no source of its own falls
/// back to that index file. The fallback ties no source to the bundle, so
/// the entry is still reported.
#[test]
fn a_bundle_that_only_falls_back_to_the_source_index_is_reported() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(
        &root,
        r#"{ ".": "./src/index.ts", "./widget": "./dist/widget-bundle.cjs" }"#,
    );
    write_file(&root, "src/index.ts", "export const index = 1;\n");

    let config = create_config(root);
    let results = analyze(&config);
    assert!(!results.unused_files.is_empty(), "the widget is unused");
    let entries = reported(&config);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["entry"], "./dist/widget-bundle.cjs");
}

/// `index` alone does not tie `dist/widget/index.js` to `src/index.ts`: the
/// module paths below `dist/` and below `src/` differ.
#[test]
fn a_nested_index_bundle_is_not_tied_to_the_root_source_index() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(
        &root,
        r#"{ ".": "./src/index.ts", "./widget": "./dist/widget/index.js" }"#,
    );
    write_file(&root, "src/index.ts", "export const index = 1;\n");

    let config = create_config(root);
    let _ = analyze(&config);
    let entries = reported(&config);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["entry"], "./dist/widget/index.js");
}

/// The `source` field names the source of the package build, so an output
/// entry that resolves to it is mapped.
#[test]
fn an_output_entry_that_resolves_to_the_source_field_is_not_reported() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_file(
        &root,
        "package.json",
        r#"{ "name": "lib", "source": "./src/index.ts", "main": "./dist/lib.cjs", "module": "./dist/lib.mjs" }"#,
    );
    write_file(&root, "src/index.ts", "export const index = 1;\n");
    write_file(&root, "src/orphan.ts", "export const orphan = 1;\n");

    let config = create_config(root);
    let results = analyze(&config);
    assert_eq!(results.unused_files.len(), 1, "src/orphan.ts is unused");
    assert!(reported(&config).is_empty(), "{:?}", reported(&config));
}

/// A run whose unused files `ignoreFindings` hides shows no finding, so it
/// needs no hint.
#[test]
fn unused_files_that_ignore_findings_hides_give_no_hint() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(&root, WIDGET_EXPORTS);

    let config = FallowConfig {
        ignore_findings: vec!["src/widget*".to_owned()],
        ..Default::default()
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let _ = analyze(&config);
    assert!(reported(&config).is_empty(), "{:?}", reported(&config));
}

/// An unused file in a workspace package does not make an output entry of
/// the root package a suspect.
#[test]
fn an_unused_file_in_a_workspace_does_not_flag_the_root_package() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_file(
        &root,
        "package.json",
        r#"{ "name": "root", "private": true, "main": "./dist/root-bundle.js", "workspaces": ["packages/*"] }"#,
    );
    write_file(
        &root,
        "packages/app/package.json",
        r#"{ "name": "app", "main": "./src/index.ts" }"#,
    );
    write_file(
        &root,
        "packages/app/src/index.ts",
        "export const app = 1;\n",
    );
    write_file(
        &root,
        "packages/app/src/orphan.ts",
        "export const orphan = 1;\n",
    );

    let config = create_config(root);
    let results = analyze(&config);
    assert_eq!(results.unused_files.len(), 1, "the orphan is unused");
    assert!(reported(&config).is_empty(), "{:?}", reported(&config));
}

/// A Deno project declares its exports in `deno.json`, so the diagnostic
/// names that file.
#[test]
fn a_deno_manifest_is_named_as_the_path() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("project");
    write_widget_project(&root, WIDGET_EXPORTS);
    fs::remove_file(root.join("package.json")).expect("remove package.json");
    write_file(
        &root,
        "deno.json",
        r#"{ "name": "@scope/widget", "version": "0.1.0", "exports": { ".": "./src/server.ts", "./widget": "./dist/widget-bundle.cjs" } }"#,
    );

    let config = create_config(root);
    let _ = analyze(&config);
    let entries = reported(&config);
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["path"], "deno.json");
}
