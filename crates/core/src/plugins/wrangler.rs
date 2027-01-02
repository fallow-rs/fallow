//! Wrangler / Cloudflare Workers plugin.
//!
//! Detects Cloudflare Workers projects and marks worker entry points
//! and config files.

use std::path::{Path, PathBuf};

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["wrangler"];

const ENTRY_PATTERNS: &[&str] = &[
    "src/index.{ts,tsx,js,jsx,mts,mjs}",
    "src/worker.{ts,tsx,js,jsx,mts,mjs}",
    "functions/**/*.{ts,tsx,js,jsx,mts,mjs}",
];

// `plugin_file_paths` passes a config of each folder, so the pattern matches at
// each depth.
const CONFIG_PATTERNS: &[&str] = &["**/wrangler.{toml,json,jsonc}"];

const ALWAYS_USED: &[&str] = &["wrangler.toml", "wrangler.json", "wrangler.jsonc"];

const TOOLING_DEPENDENCIES: &[&str] = &["wrangler", "@cloudflare/workers-types"];

define_plugin! {
    struct WranglerPlugin => "wrangler",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let config_path = ast.path;

        let mut result = PluginResult::default();
        if !has_higher_precedence_sibling(config_path) {
            for main in main_values(ast) {
                push_main_entry(&mut result, &main, config_path, root);
            }
        }
        result
    },
}

/// Whether `path` has the name of a Wrangler config.
pub fn is_config_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        WRANGLER_CONFIG_PRECEDENCE
            .iter()
            .any(|known| name == *known)
    })
}

/// The paths that plugins match: the discovered source files and each
/// discovered Wrangler or cf config. A config can be the only file of its folder and
/// name a worker elsewhere, so a search next to source files does not find it.
/// A config that `ignorePatterns` excludes names no entry point.
pub fn plugin_file_paths(
    config: &fallow_config::ResolvedConfig,
    files: &[fallow_types::discover::DiscoveredFile],
    config_candidates: &[PathBuf],
) -> Vec<PathBuf> {
    let configs = config_candidates.iter().filter(|path| {
        (is_config_file(path) || path.ends_with(super::cloudflare_cli::CONFIG))
            && path
                .strip_prefix(&config.root)
                .is_ok_and(|relative| !config.ignore_patterns.is_match(relative))
    });
    files
        .iter()
        .map(|file| &file.path)
        .chain(configs)
        .cloned()
        .collect()
}

fn has_higher_precedence_sibling(config_path: &Path) -> bool {
    let Some(file_name) = config_path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(current_index) = WRANGLER_CONFIG_PRECEDENCE
        .iter()
        .position(|candidate| *candidate == file_name)
    else {
        return false;
    };
    let Some(parent) = config_path.parent() else {
        return false;
    };

    WRANGLER_CONFIG_PRECEDENCE[..current_index]
        .iter()
        .any(|candidate| crate::discover::project_read::probed_exists(&parent.join(candidate)))
}

const WRANGLER_CONFIG_PRECEDENCE: &[&str] = &["wrangler.json", "wrangler.jsonc", "wrangler.toml"];

/// The `main` values of the config and of each environment.
fn main_values(ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<String> {
    let is_toml = ast.path.extension().is_some_and(|ext| ext == "toml");
    let mut values = if is_toml {
        toml_main_values(ast.source)
    } else {
        let main = ast.path(&["main"]);
        main.iter()
            .map(|path| config_parser::path_to_config_string(path))
            .chain(ast.object_nested_strings(&["env"], &["main"]))
            .collect()
    };
    values.sort();
    values.dedup();
    values
}

fn toml_main_values(source: &str) -> Vec<String> {
    let Ok(value) = fallow_config::toml_input::from_str::<toml::Table>(source) else {
        return Vec::new();
    };
    let envs = value.get("env").and_then(toml::Value::as_table);
    value
        .get("main")
        .into_iter()
        .chain(
            envs.into_iter()
                .flat_map(toml::Table::values)
                .filter_map(|env| env.get("main")),
        )
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Register the file that a `main` value names. Wrangler resolves it from the
/// directory of the config. The value is a file path and not a glob. A
/// workspace that holds only the config can name a file of the project above
/// it. An absolute path is a path of the file system, not of the project.
fn push_main_entry(result: &mut PluginResult, main: &str, config_path: &Path, root: &Path) {
    if Path::new(main).has_root() {
        if let Ok(path) = Path::new(main).strip_prefix(root) {
            let path = path.to_string_lossy().replace('\\', "/");
            result.push_entry_pattern(globset::escape(&path));
        }
    } else if let Some(path) = config_parser::normalize_config_path(main, config_path, root) {
        result.push_entry_pattern(globset::escape(&path));
    } else if let Some(path) = config_parser::parent_relative_config_path(main, config_path, root) {
        result.push_parent_relative_entry_pattern(globset::escape(&path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_patterns_cover_worker_js_like_extensions() {
        let plugin = WranglerPlugin;

        assert!(
            plugin
                .entry_patterns()
                .contains(&"src/worker.{ts,tsx,js,jsx,mts,mjs}")
        );
    }

    /// Each `[]` inside an inline table that expects a key lowers the depth
    /// counter of the TOML parser, so the nested array after it would
    /// overflow the stack without the nesting check.
    #[test]
    fn toml_config_with_nesting_that_evades_the_parser_limit_is_skipped() {
        const REPEATS: usize = 200_000;
        let source = format!(
            "main = \"src/index.ts\"\na = {{{}}}\nb = {}{}\n",
            "[]".repeat(REPEATS),
            "[".repeat(REPEATS),
            "]".repeat(REPEATS)
        );
        let result = WranglerPlugin.resolve_fixture(
            Path::new("/repo/wrangler.toml"),
            &source,
            Path::new("/repo"),
        );
        assert!(result.entry_patterns.is_empty());
    }

    #[test]
    fn jsonc_config_main_entries_are_entry_patterns() {
        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/repo/apps/site/wrangler.jsonc"),
            r#"{
                "main": "src/worker.tsx",
                "env": {
                    "staging": { "main": "worker/entry.ts" }
                }
            }"#,
            Path::new("/repo"),
        );

        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|entry| entry.pattern.as_str())
            .collect();

        assert!(entries.contains(&"apps/site/src/worker.tsx"));
        assert!(entries.contains(&"apps/site/worker/entry.ts"));
    }

    #[test]
    fn toml_config_main_entries_are_entry_patterns() {
        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/repo/wrangler.toml"),
            r#"
                name = "demo"
                main = "src/index.mts"

                [env.production]
                main = "src/production-worker.ts"
            "#,
            Path::new("/repo"),
        );

        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|entry| entry.pattern.as_str())
            .collect();

        assert!(
            entries.contains(&"src/index.mts"),
            "missing top-level main, entries={entries:?}"
        );
        assert!(
            entries.contains(&"src/production-worker.ts"),
            "missing env main, entries={entries:?}"
        );
    }

    #[test]
    fn wrangler_json_suppresses_jsonc_sibling_main_entries() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("wrangler.json"), r#"{ "name": "demo" }"#).expect("json config");

        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            &root.join("wrangler.jsonc"),
            r#"{ "main": "src/jsonc-worker.ts" }"#,
            root,
        );

        assert!(
            result.entry_patterns.is_empty(),
            "wrangler.json presence should suppress wrangler.jsonc entries"
        );
    }

    #[test]
    fn wrangler_json_suppresses_toml_sibling_main_entries() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("wrangler.json"), r#"{ "name": "demo" }"#).expect("json config");

        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            &root.join("wrangler.toml"),
            r#"main = "src/toml-worker.ts""#,
            root,
        );

        assert!(
            result.entry_patterns.is_empty(),
            "wrangler.json presence should suppress wrangler.toml entries"
        );
    }

    #[test]
    fn wrangler_jsonc_suppresses_toml_sibling_main_entries() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("wrangler.jsonc"), r#"{ "name": "demo" }"#).expect("jsonc config");

        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            &root.join("wrangler.toml"),
            r#"main = "src/toml-worker.ts""#,
            root,
        );

        assert!(
            result.entry_patterns.is_empty(),
            "wrangler.jsonc presence should suppress wrangler.toml entries"
        );
    }

    #[test]
    fn wrangler_higher_precedence_presence_does_not_fallback_to_lower_main() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(root.join("wrangler.json"), "{").expect("invalid json config");

        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            &root.join("wrangler.toml"),
            r#"main = "src/toml-worker.ts""#,
            root,
        );

        assert!(
            result.entry_patterns.is_empty(),
            "a present higher-precedence config should suppress lower entries even without a usable main"
        );
    }

    #[test]
    fn wrangler_sibling_precedence_does_not_cross_directories() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let app_a = root.join("apps/a");
        let app_b = root.join("apps/b");
        std::fs::create_dir_all(&app_a).expect("app a");
        std::fs::create_dir_all(&app_b).expect("app b");
        std::fs::write(app_b.join("wrangler.json"), r#"{ "name": "demo" }"#).expect("json config");

        let plugin = WranglerPlugin;
        let result = plugin.resolve_fixture(
            &app_a.join("wrangler.toml"),
            r#"main = "src/toml-worker.ts""#,
            root,
        );
        let entries: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|entry| entry.pattern.as_str())
            .collect();

        assert!(
            entries.contains(&"apps/a/src/toml-worker.ts"),
            "configs in different directories should not suppress each other: {entries:?}"
        );
    }

    /// Issue #7229: a folder can hold only a Wrangler config, also in a
    /// production run. The config adds no search root for other plugins.
    #[test]
    fn discovered_configs_are_plugin_files_and_not_search_roots() {
        let dir = tempfile::tempdir().expect("create temp dir");
        for file in [
            "workers/og/wrangler.jsonc",
            "workers/old/wrangler.jsonc",
            "templates/.prettierrc.json",
        ] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
            std::fs::write(path, "{}").expect("write config");
        }
        for production in [false, true] {
            let config = fallow_config::FallowConfig {
                ignore_patterns: vec!["workers/old/**".to_owned()],
                production: production.into(),
                ..Default::default()
            }
            .resolve(
                dir.path().to_path_buf(),
                fallow_config::OutputFormat::Human,
                1,
                true,
                true,
                None,
            );
            let (files, candidates) =
                crate::discover::discover_files_and_config_candidates(&config, &[]);
            let paths = plugin_file_paths(&config, &files, &candidates);
            assert_eq!(paths, [config.root.join("workers/og/wrangler.jsonc")]);
            let roots =
                crate::config_search_roots::collect_config_search_roots(&config, &paths, &[]);
            assert_eq!(roots, std::slice::from_ref(&config.root));
        }
    }

    /// An absolute `main` is a path of the file system.
    #[test]
    fn absolute_main_names_a_project_file_only_below_the_root() {
        let root = Path::new("/repo");
        let config = root.join("workers/wrangler.jsonc");
        for (main, expected) in [("/src/og.ts", None), ("/repo/src/og.ts", Some("src/og.ts"))] {
            let source = format!(r#"{{ "main": "{main}" }}"#);
            let result = WranglerPlugin.resolve_fixture(&config, &source, root);
            let entry = result.entry_patterns.first();
            assert_eq!(entry.map(|rule| rule.pattern.as_str()), expected, "{main}");
        }
    }

    /// Issue #7229: a workspace package that holds only the config names a
    /// worker of the project above it.
    #[test]
    fn main_above_the_workspace_root_is_a_parent_relative_entry() {
        for (file, source) in [
            (
                "wrangler.jsonc",
                r#"{ "main": "../../src/og.ts", "env": { "dev": { "main": "../../src/dev.ts" } } }"#,
            ),
            (
                "wrangler.toml",
                "main = \"../../src/og.ts\"\n[env.dev]\nmain = \"../../src/dev.ts\"\n",
            ),
        ] {
            let root = Path::new("/repo/workers/og");
            let result = WranglerPlugin.resolve_fixture(&root.join(file), source, root);
            let entries: Vec<(&str, bool)> = result
                .entry_patterns
                .iter()
                .map(|rule| (rule.pattern.as_str(), rule.parent_relative))
                .collect();
            assert_eq!(
                entries,
                [("../../src/dev.ts", true), ("../../src/og.ts", true)],
                "{file}"
            );
        }
    }

    #[test]
    fn main_entry_with_brackets_is_literal() {
        let result = WranglerPlugin.resolve_fixture(
            Path::new("/repo/wrangler.jsonc"),
            r#"{ "main": "src/[worker].ts" }"#,
            Path::new("/repo"),
        );

        let entry = fallow_config::compile_path_glob(&result.entry_patterns[0].pattern)
            .unwrap()
            .compile_matcher();
        assert!(entry.is_match("src/[worker].ts"));
        assert!(!entry.is_match("src/w.ts"));
    }
}
