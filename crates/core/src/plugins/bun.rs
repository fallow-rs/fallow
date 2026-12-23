//! Bun plugin.
//!
//! Detects Bun runtime projects and marks config files as always used.
//! Models Bun's default `bun test` file discovery and parses `bunfig.toml`
//! to seed `[test] preload` and top-level `preload` files as setup files, so
//! they are not reported unused. A preload file is not a test file: `bun test`
//! runs the `[test]` preload files before the tests, the same role as a Vitest
//! setup file, and a `bun` child process of a test runs the top-level preload
//! files. The mutation result cache keys on the content of both. A bare
//! preload specifier names a package, so it credits that dependency. The
//! bundler plugins in `[serve.static] plugins` follow the same rule.

use std::path::{Path, PathBuf};

use super::{Plugin, PluginResult, config_parser};
use crate::discover::SOURCE_EXTENSIONS;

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
    resolve_config(ast, root) {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = PluginResult::default();

        let Ok(value) = fallow_config::toml_input::from_str::<toml::Table>(source) else {
            return result;
        };

        let modules = extract_preloads(&value, config_path, root)
            .into_iter()
            .chain(extract_static_plugins(&value, config_path, root));
        for module in modules {
            match module {
                ConfigModule::File(path) => result.setup_files.push(path),
                ConfigModule::Package(name) => result.referenced_dependencies.push(name),
            }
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
    extract_preloads(&value, &config_path, root)
        .into_iter()
        .filter_map(|preload| match preload {
            ConfigModule::File(path) => Some(path),
            ConfigModule::Package(_) => None,
        })
        .collect()
}

/// The test file patterns of a `bun test` run at `root`: the Bun defaults
/// inside the `[test] root` directory of `bunfig.toml`.
#[must_use]
pub(super) fn default_test_patterns(root: &Path) -> Vec<String> {
    let config_path = root.join(CONFIG_PATTERNS[0]);
    let test_root = crate::discover::project_read::read_project_file(root, &config_path)
        .and_then(|source| fallow_config::toml_input::from_str::<toml::Table>(&source).ok())
        .and_then(|value| extract_test_root(&value, &config_path, root))
        .unwrap_or_default();
    let dir = match test_root.trim_matches('/') {
        "." => "",
        dir => dir,
    };
    crate::scripts::node_test::bun_default_test_patterns(&globset::escape(dir))
}

/// One module that `bunfig.toml` names.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ConfigModule {
    /// A project file, as an absolute path.
    File(PathBuf),
    /// The name of the package that a bare specifier loads.
    Package(String),
}

fn extract_preloads(value: &toml::Table, config_path: &Path, root: &Path) -> Vec<ConfigModule> {
    let test_preload = value
        .get("test")
        .and_then(toml::Value::as_table)
        .and_then(|test| test.get("preload"));
    let mut preloads: Vec<ConfigModule> = [value.get("preload"), test_preload]
        .into_iter()
        .flatten()
        .flat_map(preload_values)
        .filter_map(|raw| config_module(raw, config_path, root))
        .collect();
    preloads.sort();
    preloads.dedup();
    preloads
}

/// The bundler plugins that `Bun.serve` loads for static routes.
fn extract_static_plugins(
    value: &toml::Table,
    config_path: &Path,
    root: &Path,
) -> Vec<ConfigModule> {
    value
        .get("serve")
        .and_then(|serve| serve.get("static")?.get("plugins"))
        .map(preload_values)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|raw| config_module(raw, config_path, root))
        .collect()
}

fn config_module(raw: &str, config_path: &Path, root: &Path) -> Option<ConfigModule> {
    if let Some(request) = super::module_request(raw) {
        return Some(ConfigModule::Package(crate::resolve::extract_package_name(
            request,
        )));
    }
    config_parser::normalize_config_path(raw, config_path, root)
        .map(|path| ConfigModule::File(resolve_preload_file(root, &root.join(path))))
}

/// The file that Bun loads for a preload path: the path itself, the path with
/// a source extension, or the index file of the directory at the path. A path
/// that names no project file stays as it is.
fn resolve_preload_file(root: &Path, path: &Path) -> PathBuf {
    let is_project_file = |candidate: &Path| {
        candidate.is_file() && crate::discover::project_read::is_inside_scope(root, candidate)
    };
    let with_extension = |base: &Path| {
        SOURCE_EXTENSIONS.iter().find_map(|extension| {
            let mut name = base.as_os_str().to_owned();
            name.push(".");
            name.push(extension);
            let candidate = PathBuf::from(name);
            is_project_file(&candidate).then_some(candidate)
        })
    };
    if is_project_file(path) {
        return path.to_path_buf();
    }
    with_extension(path)
        .or_else(|| with_extension(&path.join("index")))
        .unwrap_or_else(|| path.to_path_buf())
}

/// The modules of one `preload` or `plugins` value. Bun accepts one string or a list of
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
        let result = BunPlugin.resolve_fixture(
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
        let result = BunPlugin.resolve_fixture(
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

    /// Bun loads a bare preload specifier as a package, also when a project
    /// file has the same name.
    #[test]
    fn a_bare_preload_specifier_is_a_package() {
        let result = BunPlugin.resolve_fixture(
            Path::new("/repo/bunfig.toml"),
            "[test]\npreload = [\"hook\", \"@scope/register/auto\"]\n",
            Path::new("/repo"),
        );

        assert!(
            result.setup_files.is_empty(),
            "got: {:?}",
            result.setup_files
        );
        assert_eq!(
            result.referenced_dependencies,
            vec!["@scope/register", "hook"]
        );
    }

    /// Bun loads the index file of a preload path that names a directory.
    #[test]
    fn a_preload_directory_resolves_to_its_index_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("setup")).expect("create setup");
        std::fs::write(root.join("setup/index.ts"), "").expect("write index");
        std::fs::write(root.join("env.ts"), "").expect("write env");
        let source = "preload = \"./env\"\n[test]\npreload = \"./setup\"\n";
        std::fs::write(root.join("bunfig.toml"), source).expect("write bunfig");

        let result = BunPlugin.resolve_fixture(&root.join("bunfig.toml"), source, root);

        let expected = vec![root.join("env.ts"), root.join("setup/index.ts")];
        assert_eq!(result.setup_files, expected);
        assert_eq!(preload_files(root), expected);
    }

    #[test]
    fn test_root_replaces_unscoped_default_test_patterns() {
        let plugin = BunPlugin;
        let result = plugin.resolve_fixture(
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
        let result = plugin.resolve_fixture(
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
        let result = BunPlugin.resolve_fixture(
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
        let result = plugin.resolve_fixture(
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
        let result = plugin.resolve_fixture(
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
