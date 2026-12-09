//! Bun plugin.
//!
//! Detects Bun runtime projects and marks config files as always used.
//! Models Bun's default `bun test` file discovery and parses `bunfig.toml`
//! to seed `[test] preload` and top-level `preload` files as setup files, so
//! they are not reported unused. A preload file is not a test file: bun runs
//! it before the tests, the same role as a Vitest setup file. The mutation
//! result cache keys on the content of the preload files.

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
            result.setup_files.push(root.join(path));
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
    let test_preload = value
        .get("test")
        .and_then(toml::Value::as_table)
        .and_then(|test| test.get("preload"));
    let mut entries: Vec<String> = [value.get("preload"), test_preload]
        .into_iter()
        .flatten()
        .flat_map(preload_values)
        .filter_map(|raw| config_parser::normalize_config_path(raw, config_path, root))
        .collect();
    entries.sort();
    entries.dedup();
    entries
}

/// The paths of one `preload` value. Bun accepts one string or a list of
/// strings.
fn preload_values(value: &toml::Value) -> Vec<&str> {
    match value {
        toml::Value::String(path) => vec![path.as_str()],
        toml::Value::Array(items) => items.iter().filter_map(toml::Value::as_str).collect(),
        _ => Vec::new(),
    }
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

    /// Bun accepts `preload` as one string or as a list of strings.
    #[test]
    fn a_preload_string_is_a_setup_file() {
        let result = BunPlugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
preload = "./src/global-preload.ts"

[test]
preload = "./test/setup.ts"
"#,
            Path::new("/repo"),
        );

        assert_eq!(
            result.setup_files,
            vec![
                Path::new("/repo").join("src/global-preload.ts"),
                Path::new("/repo").join("test/setup.ts"),
            ]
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
    fn test_root_preserves_preload_setup_files() {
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

        assert_eq!(
            result.setup_files,
            vec![
                Path::new("/repo").join("src/global-setup.ts"),
                Path::new("/repo").join("test/setup.ts"),
            ],
            "test.root must keep both preload sections"
        );
    }

    /// A preload file is a setup file, not a test file. `bun test` does not
    /// list it, so a test entry pattern for it made `fallow mutation` report
    /// it as an undiscovered static test file (#6036).
    #[test]
    fn preload_files_are_not_test_entry_patterns() {
        let result = BunPlugin.resolve_config(
            Path::new("/repo/bunfig.toml"),
            r#"
preload = ["./src/global-setup.ts"]

[test]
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
            !entries.contains(&"src/global-setup.ts") && !entries.contains(&"test/setup.ts"),
            "preload files must not be test entry patterns, got: {entries:?}"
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
