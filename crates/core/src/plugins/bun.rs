//! Bun plugin.
//!
//! Detects Bun runtime projects and marks config files as always used.
//! Models Bun's default `bun test` file discovery and parses `bunfig.toml`
//! to seed `[test] preload` and top-level `preload` entries so they are not
//! reported unused. The preload files are also setup files: bun runs them
//! before the tests, so the mutation result cache keys on their content.

use std::path::{Path, PathBuf};

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["bun-types", "@types/bun"];

const CONFIG_PATTERNS: &[&str] = &["bunfig.toml"];

const ALWAYS_USED: &[&str] = &["bunfig.toml"];

const TOOLING_DEPENDENCIES: &[&str] = &["bun-types", "@types/bun"];

const DEFAULT_TEST_ENTRY_PATTERNS: &[&str] = &[
    "**/*.test.{js,jsx,ts,tsx}",
    "**/*_test.{js,jsx,ts,tsx}",
    "**/*.spec.{js,jsx,ts,tsx}",
    "**/*_spec.{js,jsx,ts,tsx}",
];

define_plugin! {
    struct BunPlugin => "bun",
    enablers: ENABLERS,
    entry_patterns: DEFAULT_TEST_ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(config_path, source, root) {
        let mut result = PluginResult::default();

        let Ok(value) = fallow_config::toml_input::from_str::<toml::Table>(source) else {
            return result;
        };

        for path in extract_preload_entries(&value, config_path, root) {
            result.setup_files.push(root.join(&path));
            result.push_entry_pattern(path);
        }
        if let Some(test_root) = extract_test_root(&value, config_path, root) {
            result.replace_entry_patterns = true;
            result.extend_entry_patterns(scoped_test_entry_patterns(&test_root));
        }
        result
    },
}

/// The preload files of the `bunfig.toml` at `root`, as absolute paths.
/// Bun runs them before the tests of each `bun test` run, also when no
/// package enables this plugin. A missing or invalid file gives none.
#[must_use]
pub(super) fn preload_files(root: &Path) -> Vec<PathBuf> {
    let config_path = root.join(CONFIG_PATTERNS[0]);
    let Some(source) = crate::discover::project_read::read_project_file(root, &config_path) else {
        return Vec::new();
    };
    let Ok(value) = fallow_config::toml_input::from_str::<toml::Table>(&source) else {
        return Vec::new();
    };
    extract_preload_entries(&value, &config_path, root)
        .into_iter()
        .map(|path| root.join(path))
        .collect()
}

fn extract_preload_entries(value: &toml::Table, config_path: &Path, root: &Path) -> Vec<String> {
    let mut entries = Vec::new();

    if let Some(arr) = value.get("preload").and_then(toml::Value::as_array) {
        for item in arr {
            if let Some(raw) = item.as_str()
                && let Some(path) = config_parser::normalize_config_path(raw, config_path, root)
            {
                entries.push(path);
            }
        }
    }

    if let Some(test) = value.get("test").and_then(toml::Value::as_table)
        && let Some(arr) = test.get("preload").and_then(toml::Value::as_array)
    {
        for item in arr {
            if let Some(raw) = item.as_str()
                && let Some(path) = config_parser::normalize_config_path(raw, config_path, root)
            {
                entries.push(path);
            }
        }
    }

    entries.sort();
    entries.dedup();
    entries
}

fn extract_test_root(value: &toml::Table, config_path: &Path, root: &Path) -> Option<String> {
    let raw = value
        .get("test")
        .and_then(toml::Value::as_table)
        .and_then(|test| test.get("root"))
        .and_then(toml::Value::as_str)?;
    config_parser::normalize_config_path(raw, config_path, root)
}

fn scoped_test_entry_patterns(test_root: &str) -> Vec<String> {
    let root = test_root.trim_matches('/');
    if root.is_empty() || root == "." {
        return DEFAULT_TEST_ENTRY_PATTERNS
            .iter()
            .map(ToString::to_string)
            .collect();
    }

    DEFAULT_TEST_ENTRY_PATTERNS
        .iter()
        .map(|pattern| format!("{root}/{pattern}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `bunfig.toml` that links out of the project gives no preload files.
    #[test]
    #[cfg(unix)]
    fn a_bunfig_that_links_out_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::write(
            outside.join("bunfig.toml"),
            "[test]\npreload = [\"./setup.ts\"]\n",
        )
        .expect("write");
        std::os::unix::fs::symlink(outside.join("bunfig.toml"), root.join("bunfig.toml"))
            .expect("link");
        assert!(preload_files(&root).is_empty());
    }

    #[test]
    fn preload_files_are_setup_files() {
        let result = BunPlugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
preload = ["./src/global-preload.ts"]

[test]
preload = ["./src/test-preload.ts"]
"#,
            Path::new("/repo"),
        );

        assert_eq!(
            result.setup_files,
            vec![
                Path::new("/repo").join("src/global-preload.ts"),
                Path::new("/repo").join("src/test-preload.ts"),
            ],
            "bun runs each preload file before the tests, the same role as a Vitest setup file"
        );
    }

    #[test]
    fn test_root_replaces_unscoped_default_test_patterns() {
        let plugin = BunPlugin;
        let result = plugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
[test]
root = "./test/unit"
"#,
            Path::new("/repo"),
        );

        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|e| e.pattern.as_str())
            .collect();

        assert!(
            result.replace_entry_patterns,
            "test.root must replace unscoped Bun defaults"
        );
        assert!(
            entries.contains(&"test/unit/**/*.test.{js,jsx,ts,tsx}"),
            "root-scoped .test patterns must be present, got: {entries:?}"
        );
        assert!(
            entries.contains(&"test/unit/**/*_spec.{js,jsx,ts,tsx}"),
            "root-scoped _spec patterns must be present, got: {entries:?}"
        );
    }

    #[test]
    fn test_root_preserves_preload_entries() {
        let plugin = BunPlugin;
        let result = plugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
preload = ["./src/global-setup.ts"]

[test]
root = "./test/unit"
preload = ["./test/setup.ts"]
"#,
            Path::new("/repo"),
        );

        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|e| e.pattern.as_str())
            .collect();

        assert!(
            entries.contains(&"src/global-setup.ts"),
            "top-level preload must be preserved with test.root, got: {entries:?}"
        );
        assert!(
            entries.contains(&"test/setup.ts"),
            "test preload must be preserved with test.root, got: {entries:?}"
        );
    }

    #[test]
    fn empty_bunfig_produces_no_entry_patterns() {
        let plugin = BunPlugin;
        let result = plugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r"
[install]
exact = true
",
            Path::new("/repo"),
        );

        assert!(
            result.entry_patterns.is_empty(),
            "no preload sections must yield no entry patterns, got: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn both_preload_sections_are_combined() {
        let plugin = BunPlugin;
        let result = plugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
preload = ["./src/global-setup.ts"]

[test]
preload = ["./src/test-setup.ts"]
"#,
            Path::new("/repo"),
        );

        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|e| e.pattern.as_str())
            .collect();

        assert!(
            entries.contains(&"src/global-setup.ts"),
            "top-level preload must be present, got: {entries:?}"
        );
        assert!(
            entries.contains(&"src/test-setup.ts"),
            "test preload must be present, got: {entries:?}"
        );
    }

    #[test]
    fn invalid_toml_produces_no_entry_patterns() {
        let plugin = BunPlugin;
        let result = plugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            "not valid [[[ toml",
            Path::new("/repo"),
        );

        assert!(
            result.entry_patterns.is_empty(),
            "invalid TOML must produce no entry patterns"
        );
    }
}
