//! Nx monorepo plugin.
//!
//! Detects Nx projects and marks workspace config files as always used.
//! Parses `project.json` to extract executor references as tooling dependencies
//! and `options.main` as entry points.
//!
//! Nx loads the files of a workspace-local plugin at runtime, so no source file
//! imports them. The plugin makes these files entry points:
//!
//! - the `implementation`, `batchImplementation`, `factory` and `hasher` files
//!   of each entry in an `executors.json` or `generators.json` collection;
//! - a local plugin path in the `plugins` array of `nx.json`, and the `main`
//!   file of its `package.json`;
//! - the collections that the `package.json` of a local plugin or a local
//!   executor path (`./tools/plugin:build`) names in its `executors`,
//!   `builders`, `generators` or `schematics` field.

use std::ops::Range;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::config_parser;
use super::{Plugin, PluginResult, UsedExportRule};

define_plugin!(
    struct NxPlugin => "nx",
    enablers: &["nx"],
    config_patterns: &[
        "nx.json",
        "**/project.json",
        "**/executors.json",
        "**/generators.json",
    ],
    always_used: &["nx.json", "**/project.json"],
    tooling_dependencies: &[
        "nx",
        "@nx/workspace",
        "@nx/js",
        "@nx/react",
        "@nx/next",
        "@nx/node",
        "@nx/web",
        "@nx/vite",
        "@nx/jest",
        "@nx/eslint",
        "@nx/angular",
        "@nx/storybook",
        "@nx/webpack",
        "@nx/cypress",
        "@nx/playwright",
        "@nx/rollup",
        "@nx/esbuild",
        "@nx/rspack",
        "@nx/express",
        "@nx/nest",
    ],
    resolve_config(ast, _root) {
        let config_path = ast.path;
        ast.query(|ast| {
            let file_name = config_path.file_name().and_then(|name| name.to_str());
            match file_name {
                Some("nx.json") => return resolve_nx_json(ast, _root),
                Some("executors.json" | "generators.json") => {
                    let mut result = PluginResult::default();
                    resolve_collection(ast, _root, &mut result);
                    return result;
                }
                _ => {}
            }

            let mut result = PluginResult::default();

            let executor_strings = ast.object_nested_strings(&["targets"], &["executor"]);
            credit_executors(&executor_strings, &mut LocalCollections::new(ast, _root), &mut result);

            let project_root_rel = config_path
                .parent()
                .and_then(|p| p.strip_prefix(_root).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();

            for field in &["main", "browser"] {
                let mains = ast.object_nested_strings(&["targets"], &["options", field]);
                for main in &mains {
                    let expanded = expand_nx_tokens(main, &project_root_rel);
                    let path = expanded.trim_start_matches("./");
                    result.push_entry_pattern(path.to_string());
                }
            }

            for field in &["styles", "scripts"] {
                let entries = ast.object_nested_string_or_array(&["targets"], &["options", field]);
                for entry in &entries {
                    let expanded = expand_nx_tokens(entry, &project_root_rel);
                    let path = expanded.trim_start_matches("./");
                    result.push_entry_pattern(path.to_string());
                }
            }

            let tsconfigs = ast.object_nested_strings(&["targets"], &["options", "tsConfig"]);
            for tsconfig in &tsconfigs {
                let expanded = expand_nx_tokens(tsconfig, &project_root_rel);
                let path = expanded.trim_start_matches("./");
                result.always_used_files.push(path.to_string());
            }

            let include_paths = ast.object_nested_string_or_array(
                &["targets"],
                &["options", "stylePreprocessorOptions", "includePaths"],
            );
            for entry in &include_paths {
                let expanded = expand_nx_tokens(entry, &project_root_rel);
                let absolute = _root.join(expanded.trim_start_matches("./"));
                if absolute.is_dir() {
                    result.scss_include_paths.push(absolute);
                }
            }

            result
        })
        .unwrap_or_default()
    },
);

/// Read the workspace-level dependency references out of `nx.json`.
///
/// Nx cannot run a target whose plugin, executor, or task runner is missing, so
/// every package named here is load-bearing.
fn resolve_nx_json(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
    let mut result = PluginResult::default();

    let plugins = ast.shallow_strings_or_object_property("plugins", "plugin");

    let executors = ast.object_nested_strings(&["targetDefaults"], &["executor"]);

    // Nx also accepts an executor string as a `targetDefaults` key, which sets
    // defaults for every target that runs it. A plain target name has no colon.
    let executor_keys: Vec<String> = ast
        .object_keys(&["targetDefaults"])
        .into_iter()
        .filter(|key| key.contains(':'))
        .collect();

    let runners = ast.object_nested_strings(&["tasksRunnerOptions"], &["runner"]);

    let mut collections = LocalCollections::new(ast, root);
    for plugin in &plugins {
        match local_reference_path(plugin) {
            Some(path) => resolve_local_plugin(path, &mut collections, &mut result),
            None => credit_package(plugin, &mut result),
        }
    }
    credit_executors(
        executors.iter().chain(&executor_keys),
        &mut collections,
        &mut result,
    );
    for runner in &runners {
        credit_package(runner, &mut result);
    }

    result
}

/// The keys of an executor or generator collection. Nx reads `builders` and
/// `schematics` as the Angular names of `executors` and `generators`.
pub(super) const COLLECTION_KEYS: &[&str] = &["executors", "builders", "generators", "schematics"];

/// The fields of a collection entry that name a module that Nx loads.
const COLLECTION_MODULE_FIELDS: &[&str] =
    &["implementation", "batchImplementation", "factory", "hasher"];

/// Make the files of each entry in an `executors.json` or `generators.json`
/// collection entry points. The paths are relative to the collection file.
/// A collection takes the entries of the collections in its `extends` value.
fn resolve_collection(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    result: &mut PluginResult,
) {
    resolve_collection_chain(ast, root, &mut vec![ast.path.to_path_buf()], result);
}

/// `chain` holds the collections that the reader already opened, so a cycle in
/// the `extends` values ends.
fn resolve_collection_chain(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    chain: &mut Vec<PathBuf>,
    result: &mut PluginResult,
) {
    let config_path = ast.path;
    for key in COLLECTION_KEYS {
        for field in COLLECTION_MODULE_FIELDS {
            let modules = ast.object_nested_strings(&[key], &[field]);
            for module in &modules {
                push_collection_module(module, config_path, root, result);
            }
        }
        let schemas = ast.object_nested_strings(&[key], &["schema"]);
        for schema in &schemas {
            if let Some(path) = config_parser::normalize_config_path(schema, config_path, root) {
                result.always_used_files.push(path);
            }
        }
    }
    for base in ast.string_or_array(&["extends"]) {
        if config_parser::is_package_specifier(&base) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&base));
            continue;
        }
        let Some(path) = config_parser::normalize_config_path_buf(&base, config_path, root)
            .map(|path| root.join(path))
        else {
            continue;
        };
        if chain.contains(&path) {
            continue;
        }
        if let Some(source) = read_collection(&path, root) {
            chain.push(path.clone());
            parse_collection(&source, &path, root, chain, result);
        }
    }
}

/// [`resolve_collection`] for a collection file that a manifest names.
pub(super) fn resolve_collection_file(path: &Path, root: &Path, result: &mut PluginResult) {
    if let Some(source) = read_collection(path, root) {
        parse_collection(&source, path, root, &mut vec![path.to_path_buf()], result);
    }
}

fn read_collection(path: &Path, root: &Path) -> Option<String> {
    config_parser::is_inside_root(path, root)
        .then(|| crate::discover::project_read::read_project_file(root, path))
        .flatten()
}

fn parse_collection(
    source: &str,
    path: &Path,
    root: &Path,
    chain: &mut Vec<PathBuf>,
    result: &mut PluginResult,
) {
    config_parser::ParsedConfigAst::with(source, path, |ast| {
        ast.query(|ast| resolve_collection_chain(ast, root, chain, result));
    });
}

/// Credit each executor reference: a package for `<package>:<name>`, and the
/// collections of the local plugin for `./<path>:<name>`.
fn credit_executors<'a>(
    executors: impl IntoIterator<Item = &'a String>,
    collections: &mut LocalCollections<'_, '_>,
    result: &mut PluginResult,
) {
    for executor in executors {
        match local_reference_path(executor) {
            Some(path) => {
                let plugin_dir = path.split(':').next().unwrap_or_default();
                resolve_local_manifest(plugin_dir, collections, false, result);
            }
            None => credit_package(executor, result),
        }
    }
}

fn credit_package(reference: &str, result: &mut PluginResult) {
    if let Some(package) = nx_reference_package(reference) {
        result.referenced_dependencies.push(package);
    }
}

/// Make a local `nx.json` plugin an entry point. The path names a module file,
/// or a directory with an index file or a `package.json`.
fn resolve_local_plugin(
    path: &str,
    collections: &mut LocalCollections<'_, '_>,
    result: &mut PluginResult,
) {
    let Some(relative) = workspace_relative(path, collections.root) else {
        return;
    };
    push_module_path(relative.clone(), result);
    resolve_local_manifest(&relative, collections, true, result);
}

/// Read the `package.json` in the local plugin directory `path` and credit the
/// collections that it names. With `include_main`, its `main` file is an entry
/// point too.
fn resolve_local_manifest(
    path: &str,
    collections: &mut LocalCollections<'_, '_>,
    include_main: bool,
    result: &mut PluginResult,
) {
    let root = collections.root;
    let Some(relative) = workspace_relative(path, root) else {
        return;
    };
    let manifest_path = root.join(&relative).join("package.json");
    if !config_parser::is_inside_root(&manifest_path, root) {
        return;
    }
    let Some(manifest) = crate::discover::project_read::read_project_file(root, &manifest_path)
        .and_then(|source| serde_json::from_str::<serde_json::Value>(&source).ok())
    else {
        return;
    };

    if include_main
        && let Some(main) = manifest.get("main").and_then(serde_json::Value::as_str)
        && let Some(main) = config_parser::normalize_config_path(main, &manifest_path, root)
    {
        push_module_path(main, result);
    }

    for key in COLLECTION_KEYS {
        let Some(collection) = manifest.get(*key).and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(collection) =
            config_parser::normalize_config_path_buf(collection, &manifest_path, root)
        else {
            continue;
        };
        collections.credit(root.join(collection), result);
    }
}

/// Several targets can name the same collection. Repeat its entries in
/// reference order without a second parse.
struct LocalCollections<'p, 'a> {
    config: &'p config_parser::ParsedConfigAst<'p, 'a>,
    root: &'p Path,
    ranges: FxHashMap<PathBuf, (Range<usize>, Range<usize>)>,
}

impl<'p, 'a> LocalCollections<'p, 'a> {
    fn new(config: &'p config_parser::ParsedConfigAst<'p, 'a>, root: &'p Path) -> Self {
        Self {
            config,
            root,
            ranges: FxHashMap::default(),
        }
    }

    fn credit(&mut self, path: PathBuf, result: &mut PluginResult) {
        if let Some((entries, schemas)) = self.ranges.get(&path) {
            result.entry_patterns.extend_from_within(entries.clone());
            result.always_used_files.extend_from_within(schemas.clone());
            return;
        }
        let root = self.root;
        let Some(source) = read_collection(&path, root) else {
            return;
        };
        let entries = result.entry_patterns.len();
        let schemas = result.always_used_files.len();
        if path == root.join(self.config.path) && source == self.config.source {
            resolve_collection(self.config, root, result);
        } else {
            parse_collection(&source, &path, root, &mut vec![path.clone()], result);
        }
        self.ranges.insert(
            path,
            (
                entries..result.entry_patterns.len(),
                schemas..result.always_used_files.len(),
            ),
        );
    }
}

/// Register a module path that Nx loads with `require`. Nx does not expand
/// globs, so a value with glob syntax names no file and must not become a
/// pattern that makes many files entry points.
fn push_module_path(path: String, result: &mut PluginResult) {
    if !super::module_request::has_glob_syntax(&path) {
        result.push_entry_path(path);
    }
}

/// Register the module of a collection entry, and credit the export that the
/// tool calls: `./src/executor#buildExecutor` names an export of the module.
///
/// The tool loads one module, so only one file becomes an entry point. A bare
/// value that names no file is a module of a package.
fn push_collection_module(
    reference: &str,
    config_path: &Path,
    root: &Path,
    result: &mut PluginResult,
) {
    let (module, export) = reference.split_once('#').unwrap_or((reference, "default"));
    let Some(path) = config_parser::normalize_config_path(module, config_path, root) else {
        return;
    };
    let first = result.entry_patterns.len();
    match collection_module_file(&path, root) {
        Some(file) if !super::module_request::has_glob_syntax(&file) => {
            result.push_entry_pattern(file);
        }
        Some(_) => {}
        None if config_parser::is_package_specifier(module) => {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(module));
        }
        None => push_module_path(path, result),
    }
    for rule in &mut result.entry_patterns[first..] {
        rule.package_relative = true;
    }
    let credits = result.entry_patterns[first..]
        .iter()
        .map(|rule| UsedExportRule {
            path: rule.clone(),
            exports: vec![export.to_owned()],
        });
    result.entry_export_credits.extend(credits);
}

/// The file below `root` that the module `path` of a collection entry names.
///
/// A collection can name the compiled `./add.js` of `add.ts`. The source comes
/// first, so the result does not change when a build writes `add.js`.
fn collection_module_file(path: &str, root: &Path) -> Option<String> {
    let source = [(".js", ".ts"), (".mjs", ".mts"), (".cjs", ".cts")]
        .iter()
        .find_map(|(output, source)| Some(format!("{}{source}", path.strip_suffix(output)?)))
        .filter(|source| root.join(source).is_file());
    if source.is_some() {
        return source;
    }
    let file = super::module_request::resolve_local_module(root, path);
    if !file.is_file() {
        return None;
    }
    let relative = file.strip_prefix(root).ok()?;
    Some(config_parser::path_to_config_string(relative))
}

/// Nx resolves a local plugin or executor path from the workspace root.
fn workspace_relative(path: &str, root: &Path) -> Option<String> {
    config_parser::normalize_filesystem_config_path(path, &root.join("nx.json"), root)
}

/// The path of a workspace-local plugin or executor reference, which Nx marks
/// with a leading `./` or `/`.
fn local_reference_path(reference: &str) -> Option<&str> {
    (reference.starts_with("./") || reference.starts_with('/')).then_some(reference)
}

/// Resolve an Nx plugin, executor, or task-runner reference to its npm package.
///
/// Executors are `<package>:<executor>` and a plugin may name a subpath such as
/// `@nx/vite/plugin`. A workspace-local plugin is addressed by path, which is a
/// file rather than a dependency.
fn nx_reference_package(reference: &str) -> Option<String> {
    if reference.starts_with("./") || reference.starts_with('/') {
        return None;
    }
    let package = reference.split(':').next()?;
    if package.is_empty() {
        return None;
    }
    Some(crate::resolve::extract_package_name(package))
}

/// Expand Nx workspace tokens in a path string.
///
/// - `{projectRoot}` → the project's root directory relative to the workspace root
/// - `{workspaceRoot}` → empty string (paths are already resolved from workspace root)
///
/// See: <https://nx.dev/concepts/how-caching-works#runtime-hash-inputs>
fn expand_nx_tokens(path: &str, project_root_rel: &str) -> String {
    if !path.contains('{') {
        return path.to_string();
    }
    let result = if project_root_rel.is_empty() {
        path.replace("{projectRoot}/", "")
            .replace("{projectRoot}", "")
    } else {
        path.replace("{projectRoot}", project_root_rel)
    };
    result
        .replace("{workspaceRoot}/", "")
        .replace("{workspaceRoot}", "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_entry_pattern(result: &PluginResult, pattern: &str) -> bool {
        result
            .entry_patterns
            .iter()
            .any(|entry_pattern| entry_pattern.pattern == pattern)
    }

    #[test]
    fn resolve_config_extracts_executor() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application"
                },
                "test": {
                    "executor": "@nx/vite:test"
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(
            result
                .referenced_dependencies
                .contains(&"@angular/build".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@nx/vite".to_string())
        );
    }

    #[test]
    fn resolve_config_extracts_main() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "main": "apps/client/src/main.ts"
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "apps/client/src/main.ts"));
    }

    #[test]
    fn resolve_config_extracts_browser_as_entry() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "browser": "apps/client/src/main.ts"
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "apps/client/src/main.ts"));
    }

    #[test]
    fn resolve_config_extracts_styles_object_form() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "styles": [
                            "src/styles.scss",
                            { "input": "src/theme.scss", "bundleName": "theme", "inject": false }
                        ]
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "src/styles.scss"));
        assert!(
            has_entry_pattern(&result, "src/theme.scss"),
            "object-form entry `input` must be extracted as entry pattern"
        );
    }

    #[test]
    fn resolve_config_extracts_scripts_as_entry() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "scripts": ["src/analytics.ts"]
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "src/analytics.ts"));
    }

    #[test]
    fn resolve_config_expands_project_root_in_styles() {
        let source = r#"{
            "targets": {
                "build": {
                    "options": {
                        "styles": ["{projectRoot}/src/styles.scss"]
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/repo/apps/client/project.json"),
            source,
            Path::new("/repo"),
        );
        assert!(has_entry_pattern(&result, "apps/client/src/styles.scss"));
    }

    #[test]
    fn resolve_config_extracts_tsconfig() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "tsConfig": "apps/client/tsconfig.app.json"
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(
            result
                .always_used_files
                .contains(&"apps/client/tsconfig.app.json".to_string())
        );
    }

    #[test]
    fn resolve_config_extracts_scss_include_paths() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("libs/shared/scss")).unwrap();

        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "stylePreprocessorOptions": {
                            "includePaths": ["libs/shared/scss", "missing/dir"]
                        }
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(Path::new("project.json"), source, root);
        assert_eq!(result.scss_include_paths.len(), 1);
        assert_eq!(result.scss_include_paths[0], root.join("libs/shared/scss"));
    }

    #[test]
    fn resolve_config_empty_targets() {
        let source = r#"{ "targets": {} }"#;
        let plugin = NxPlugin;
        let result =
            plugin.resolve_fixture(Path::new("project.json"), source, Path::new("/project"));
        assert!(result.referenced_dependencies.is_empty());
        assert!(result.entry_patterns.is_empty());
    }

    #[test]
    fn resolve_config_expands_project_root_in_main() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "main": "{projectRoot}/src/main.ts"
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/workspace/apps/myapp/project.json"),
            source,
            Path::new("/workspace"),
        );
        assert!(has_entry_pattern(&result, "apps/myapp/src/main.ts"));
    }

    #[test]
    fn resolve_config_expands_project_root_in_tsconfig() {
        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "tsConfig": "{projectRoot}/tsconfig.app.json"
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/workspace/apps/myapp/project.json"),
            source,
            Path::new("/workspace"),
        );
        assert!(
            result
                .always_used_files
                .contains(&"apps/myapp/tsconfig.app.json".to_string())
        );
    }

    #[test]
    fn resolve_config_expands_project_root_token() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/style-paths")).unwrap();

        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "stylePreprocessorOptions": {
                            "includePaths": ["{projectRoot}/src/style-paths"]
                        }
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(root.join("project.json").as_path(), source, root);
        assert_eq!(result.scss_include_paths.len(), 1);
        assert_eq!(result.scss_include_paths[0], root.join("src/style-paths"));
    }

    #[test]
    fn resolve_config_expands_project_root_token_in_subproject() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("apps/myapp/src/styles")).unwrap();

        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "stylePreprocessorOptions": {
                            "includePaths": ["{projectRoot}/src/styles"]
                        }
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let config_path = root.join("apps/myapp/project.json");
        let result = plugin.resolve_fixture(config_path.as_path(), source, root);
        assert_eq!(result.scss_include_paths.len(), 1);
        assert_eq!(
            result.scss_include_paths[0],
            root.join("apps/myapp/src/styles")
        );
    }

    #[test]
    fn resolve_config_expands_workspace_root_token() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("shared/styles")).unwrap();

        let source = r#"{
            "targets": {
                "build": {
                    "executor": "@angular/build:application",
                    "options": {
                        "stylePreprocessorOptions": {
                            "includePaths": ["{workspaceRoot}/shared/styles"]
                        }
                    }
                }
            }
        }"#;
        let plugin = NxPlugin;
        let result = plugin.resolve_fixture(root.join("project.json").as_path(), source, root);
        assert_eq!(result.scss_include_paths.len(), 1);
        assert_eq!(result.scss_include_paths[0], root.join("shared/styles"));
    }

    #[test]
    fn resolve_nx_json_credits_plugins_target_defaults_and_runner() {
        let source = r#"{
            "plugins": [
                "nx-stylelint",
                { "plugin": "@monodon/rust/plugin", "options": {} },
                "./tools/local-plugin"
            ],
            "targetDefaults": {
                "@jscutlery/semver:version": { "cache": true },
                "build": { "executor": "@nx/vite:build" }
            },
            "tasksRunnerOptions": {
                "default": { "runner": "nx-cloud" }
            }
        }"#;
        let result = NxPlugin.resolve_fixture(Path::new("nx.json"), source, Path::new("/project"));
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"nx-stylelint".to_string()), "{deps:?}");
        assert!(
            deps.contains(&"@monodon/rust".to_string()),
            "a plugin subpath must credit its scoped package, not the subpath: {deps:?}"
        );
        assert!(deps.contains(&"@jscutlery/semver".to_string()), "{deps:?}");
        assert!(deps.contains(&"@nx/vite".to_string()), "{deps:?}");
        assert!(deps.contains(&"nx-cloud".to_string()), "{deps:?}");
    }

    #[test]
    fn resolve_nx_json_skips_local_paths_and_plain_target_names() {
        let source = r#"{
            "plugins": ["./tools/local-plugin", "/abs/plugin"],
            "targetDefaults": {
                "build": { "cache": true },
                "e2e": { "executor": "./tools/executors/e2e:run" }
            }
        }"#;
        let result = NxPlugin.resolve_fixture(Path::new("nx.json"), source, Path::new("/project"));
        assert!(
            result.referenced_dependencies.is_empty(),
            "workspace-local paths and plain target names are not packages: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn resolve_config_project_json_ignores_nx_json_keys() {
        let source = r#"{
            "plugins": ["nx-stylelint"],
            "tasksRunnerOptions": { "default": { "runner": "nx-cloud" } },
            "targets": { "build": { "executor": "@nx/vite:build" } }
        }"#;
        let result = NxPlugin.resolve_fixture(
            Path::new("apps/app/project.json"),
            source,
            Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@nx/vite".to_string()), "{deps:?}");
        assert!(
            !deps.contains(&"nx-stylelint".to_string()),
            "nx.json-only keys must not be read from project.json: {deps:?}"
        );
        assert!(!deps.contains(&"nx-cloud".to_string()), "{deps:?}");
    }

    fn write(root: &Path, path: &str, contents: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn project_json_local_executor_reads_plugin_collections() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        write(
            root,
            "tools/local-executors/package.json",
            r#"{"builders":"./custom-builders.json"}"#,
        );
        write(
            root,
            "tools/local-executors/custom-builders.json",
            r#"{"builders":{"e2e":{"implementation":"./impl/e2e.ts#runE2e","schema":"./impl/schema.json"}}}"#,
        );
        let source = r#"{"targets":{"e2e":{"executor":"./tools/local-executors:e2e"}}}"#;
        let result = NxPlugin.resolve_fixture(&root.join("apps/web/project.json"), source, root);
        assert!(
            has_entry_pattern(&result, "tools/local-executors/impl/e2e.ts"),
            "{:?}",
            result.entry_patterns
        );
        assert!(
            result
                .always_used_files
                .contains(&"tools/local-executors/impl/schema.json".to_string()),
            "{:?}",
            result.always_used_files
        );
        assert!(
            result.referenced_dependencies.is_empty(),
            "a local executor path is not a package: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn collection_credits_modules_and_schemas_relative_to_the_file() {
        let source = r#"{
            "executors": {
                "build": {
                    "implementation": "./src/executors/build/executor#buildExecutor",
                    "batchImplementation": "./src/executors/build/batch",
                    "schema": "./src/executors/build/schema.json"
                },
                "alias": "@nx/js:tsc"
            },
            "generators": {
                "lib": { "factory": "./src/generators/lib/generator", "schema": "./src/generators/lib/schema.json" },
                "app": { "implementation": "./src/generators/app/generator.ts", "schema": "./schema.json" }
            },
            "schematics": {
                "old": { "factory": "./src/schematics/old/index", "schema": "./old.json" }
            }
        }"#;
        let result = NxPlugin.resolve_fixture(
            Path::new("/repo/tools/plugin/generators.json"),
            source,
            Path::new("/repo"),
        );
        for pattern in [
            "tools/plugin/src/executors/build/executor",
            "tools/plugin/src/executors/build/batch",
            "tools/plugin/src/generators/lib/generator",
            "tools/plugin/src/generators/app/generator.ts",
            "tools/plugin/src/schematics/old/index",
        ] {
            assert!(
                has_entry_pattern(&result, pattern),
                "{pattern}: {:?}",
                result.entry_patterns
            );
        }
        assert!(
            result
                .always_used_files
                .contains(&"tools/plugin/src/executors/build/schema.json".to_string()),
            "{:?}",
            result.always_used_files
        );
    }

    /// Node loads one module for a request, so a second candidate stays
    /// reportable (issue #7377).
    #[test]
    fn a_collection_entry_names_one_file() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        for file in ["add.ts", "add/index.ts", "pack.js", "pack.ts"] {
            write(root, &format!("schematics/{file}"), "");
        }
        write(
            root,
            "schematics/base.json",
            r#"{"extends":"./collection.json","schematics":{"pack":{"factory":"./pack.js"}}}"#,
        );
        let source = r#"{
            "extends": ["./base.json", "@schematics/angular"],
            "schematics": {
                "add": { "factory": "./add#create" },
                "shared": { "factory": "@acme/shared/add" }
            }
        }"#;
        let path = root.join("schematics/collection.json");
        write(root, "schematics/collection.json", source);
        let result =
            NxPlugin.resolve_fixture(&path.with_file_name("generators.json"), source, root);
        let files: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        // The cycle opens `collection.json` one time, because the test gives
        // its content the name `generators.json`.
        assert_eq!(
            files,
            [
                "schematics/add.ts",
                "schematics/pack.ts",
                "schematics/add.ts"
            ]
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .all(|rule| rule.package_relative)
        );
        for package in ["@acme/shared", "@schematics/angular"] {
            assert!(
                result
                    .referenced_dependencies
                    .iter()
                    .any(|dep| dep == package),
                "{package}: {:?}",
                result.referenced_dependencies
            );
        }
    }

    #[test]
    fn collection_drops_paths_outside_the_root() {
        let source = r#"{"executors":{"x":{"implementation":"../../../outside/impl","schema":"../../../outside/schema.json"}}}"#;
        let result = NxPlugin.resolve_fixture(
            Path::new("/repo/tools/plugin/executors.json"),
            source,
            Path::new("/repo"),
        );
        assert!(
            result.entry_patterns.is_empty(),
            "{:?}",
            result.entry_patterns
        );
        assert!(
            result.always_used_files.is_empty(),
            "{:?}",
            result.always_used_files
        );
    }

    #[test]
    fn nx_json_local_plugin_paths_are_entry_points() {
        let source = r#"{
            "plugins": [
                "./tools/file-plugin.ts",
                { "plugin": "./tools/dir-plugin", "options": {} },
                "@nx/vite/plugin"
            ]
        }"#;
        let result =
            NxPlugin.resolve_fixture(Path::new("/repo/nx.json"), source, Path::new("/repo"));
        assert!(
            has_entry_pattern(&result, "tools/file-plugin.ts"),
            "{:?}",
            result.entry_patterns
        );
        assert!(
            has_entry_pattern(
                &result,
                "tools/dir-plugin/index.{ts,tsx,mts,cts,gts,js,jsx,mjs,cjs,gjs,vue,svelte,astro,mdx}"
            ),
            "{:?}",
            result.entry_patterns
        );
        assert_eq!(result.referenced_dependencies, vec!["@nx/vite".to_string()]);
    }

    #[test]
    fn collection_skips_glob_values_and_empty_export_names() {
        let source = r#"{"executors":{
            "all": {"implementation": "./**"},
            "dynamic": {"implementation": "./src/[id]/executor"},
            "empty": {"implementation": "./src/empty/executor#"}
        }}"#;
        let result = NxPlugin.resolve_fixture(
            Path::new("/repo/tools/plugin/executors.json"),
            source,
            Path::new("/repo"),
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .all(|rule| !rule.pattern.contains("**") && !rule.pattern.contains("[id]")),
            "a glob value names no module: {:?}",
            result.entry_patterns
        );
        assert!(
            has_entry_pattern(&result, "tools/plugin/src/empty/executor"),
            "{:?}",
            result.entry_patterns
        );
    }
}
