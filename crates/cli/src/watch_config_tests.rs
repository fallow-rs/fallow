//! Tests for shared watch/LSP session config input filtering.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat};

use super::{WatchFilter, is_relevant_config};

#[test]
fn relevant_config_files() {
    for path in [
        "package.json",
        "/project/package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "pnpm-workspace.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
        "deno.json",
        "deno.jsonc",
        "deno.lock",
        ".gitignore",
        "packages/app/.gitignore",
        ".fallowrc.json",
        ".fallowrc.jsonc",
        "fallow.toml",
        ".fallow.toml",
        "tsconfig.json",
        "tsconfig.base.json",
        "tsconfig.app.json",
        "tsconfig.app.jsonc",
        "jsconfig.json",
        "fallow-plugin-custom.toml",
        ".fallow/plugins/custom.json",
    ] {
        assert!(
            is_relevant_config(Path::new(path)),
            "{path} must be a relevant watch config"
        );
    }
}

#[test]
fn not_relevant_config() {
    assert!(!is_relevant_config(Path::new("eslint.config.js")));
    assert!(!is_relevant_config(Path::new("jest.config.ts")));
    assert!(!is_relevant_config(Path::new("tsconfig.ts")));
    assert!(!is_relevant_config(Path::new(".fallow/cache.bin")));
    assert!(!is_relevant_config(Path::new("README.md")));
}

#[test]
fn watch_filter_allows_shared_session_config_inputs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let filter =
        WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
    for rel in [
        "tsconfig.base.json",
        "tsconfig.app.json",
        "jsconfig.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "deno.lock",
        "fallow-plugin-local.toml",
        ".fallow/plugins/local.json",
        ".gitignore",
        "packages/web/.gitignore",
    ] {
        assert!(
            filter.allows(&root.join(rel)),
            "watch filter must admit {rel}"
        );
    }
    assert!(!filter.allows(&root.join(".fallow/cache.bin")));
    assert!(!filter.allows(&root.join(".fallow/.gitignore")));
}

#[test]
fn watch_filter_allows_default_plugins_when_fallow_dir_is_gitignored() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(root.join(".gitignore"), ".fallow/\n").expect("write .gitignore");
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let filter =
        WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
    assert!(filter.allows(&root.join(".fallow/plugins/local.json")));
    assert!(!filter.allows(&root.join(".fallow/cache.bin")));
    assert!(!filter.allows(&root.join(".fallow/.gitignore")));
}

#[test]
fn watch_filter_allows_pnpm_include_files_even_under_hidden_dir_and_before_creation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\ninclude:\n  ./.config/pnpm/catalog.yaml: '*'\n",
    )
    .expect("write pnpm-workspace.yaml");
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let filter =
        WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
    let include_path = root.join(".config/pnpm/catalog.yaml");
    assert!(
        filter.allows(&include_path),
        "watch filter must admit declared pnpm include targets even before creation"
    );
    assert!(
        filter.selected_configs.contains(&include_path),
        "watch filter must track declared pnpm include targets in selected_configs"
    );
}
