//! Angular framework plugin.
//!
//! Detects Angular projects. `angular.json`, `src/main.ts`, and imports
//! decide which files are used. Parses `angular.json` to extract styles,
//! scripts, main, and polyfills from build targets as additional entry
//! points, and the server, test setup and replacement files of each target.
//! The packages that `builder`, `styles`, `scripts`, `polyfills`, `assets` and
//! the Sass `includePaths` name are used dependencies.
//! For ng-packagr library packages, parses `ng-package.json` /
//! `ng-package.prod.json` and treats `lib.entryFile` (default
//! `src/public_api.ts`) as the package public API entry point so the library
//! surface stays reachable.

/// ng-packagr's documented default `lib.entryFile` when the field is omitted.
/// Matches ng-packagr's `ng-package.schema.json` (`"default": "src/public_api.ts"`,
/// underscore); modern libraries scaffolded with a hyphenated `public-api.ts` set
/// `entryFile` explicitly, so the default only applies to configs that omit it.
const NG_PACKAGE_DEFAULT_ENTRY_FILE: &str = "src/public_api.ts";

use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::config_parser;
use super::module_request::has_glob_syntax;
use super::nx::{LocalCollections, credit_executors};
use super::paraglide::node_modules_package;
use super::{Plugin, PluginResult};

define_plugin!(
    struct AngularPlugin => "angular",
    enablers: &["@angular/core", "ng-packagr"],
    entry_patterns: &["src/main.ts", "**/src/main.ts"],
    config_patterns: &[
        "angular.json",
        ".angular.json",
        "ng-package.json",
        "ng-package.prod.json",
    ],
    always_used: &[
        "angular.json",
        ".angular.json",
        "src/polyfills.ts",
        "src/environments/**/*.ts",
        "src/app/app.config.ts",
        "src/app/app.config.server.ts",
    ],
    tooling_dependencies: &[
        "@angular/cli",
        "@angular-devkit/build-angular",
        "@angular/compiler-cli",
        "@angular/compiler",
        "@angular/build",
        "ng-packagr",
        "zone.js",
        "tslib",
        "rxjs",
        "@angular/common",
        "@angular/platform-browser",
        "@angular/platform-browser-dynamic",
    ],
    config_base: super::registry::ConfigBase::WorkingDirectory,
    resolve_config(ast, _root) {
        let config_path = ast.path;

        if is_ng_package_config(config_path) {
            let mut result = PluginResult::default();
            for entry in resolve_ng_package_entries(ast, _root) {
                result.push_entry_pattern(entry);
            }
            return result;
        }

        ast.query(|ast| {
            let mut result = PluginResult::default();
            let targets = target_references(ast);
            for file in &targets.files {
                // A value is a literal path, also with a `[` in it.
                result.push_entry_pattern(globset::escape(file.trim_start_matches("./")));
            }
            // A builder has the same form as an Nx executor.
            let mut collections = LocalCollections::new(ast, _root);
            credit_executors(&targets.builders, &mut collections, &mut result);
            // The CLI reads these paths from the directory of `angular.json`.
            let workspace = config_path.parent().unwrap_or(_root);
            result.referenced_dependencies.extend(
                targets
                    .global_files
                    .iter()
                    .filter_map(|value| global_file_package(value, workspace, _root)),
            );
            result.referenced_dependencies.extend(
                targets
                    .workspace_paths
                    .iter()
                    .filter_map(|path| node_modules_package(path))
                    // A glob can stand for the name, as in `node_modules/**/*`.
                    .filter(|package| !has_glob_syntax(package)),
            );

            let include_paths = ast.object_nested_string_or_array(
                &["projects"],
                &[
                    "architect",
                    "build",
                    "options",
                    "stylePreprocessorOptions",
                    "includePaths",
                ],
            );
            result
                .scss_include_paths
                .extend(resolve_scss_include_paths(&include_paths, _root));

            result
        })
        .unwrap_or_default()
    },
);

/// The keys that hold the targets of a project. `targets` is the newer name.
const TARGET_KEYS: &[&str] = &["architect", "targets"];

/// The options of the build and test targets that name one file or a list of
/// files. A value of another type, such as `"runnerConfig": true`, names none.
const TARGET_FILE_OPTIONS: &[(&str, &[&str])] = &[
    ("build", &["styles", "scripts", "main", "browser", "server"]),
    (
        "test",
        &[
            "main",
            "providersFile",
            "setupFiles",
            "runnerConfig",
            "styles",
            "scripts",
        ],
    ),
];

/// The test options that the `karma` runner does not support.
const KARMA_IGNORED_OPTIONS: &[&str] = &["providersFile", "setupFiles"];

/// What the targets of `angular.json` name, in their `options` and in each of
/// their `configurations`.
#[derive(Default)]
struct TargetReferences {
    /// The files that a build or test target loads by path.
    files: Vec<String>,
    /// The `<package>:<name>` value of each `builder`.
    builders: Vec<String>,
    /// The `styles`, `scripts` and `polyfills` values of each target. Each is
    /// a path or a module specifier.
    global_files: Vec<String>,
    /// The paths that `assets` and the Sass `includePaths` of each target name.
    /// The CLI does not resolve them as module specifiers.
    workspace_paths: Vec<String>,
}

fn target_references(ast: &config_parser::ParsedConfigAst<'_, '_>) -> TargetReferences {
    ast.read(|program| {
        let mut references = TargetReferences::default();
        let config = config_parser::find_config_object(program)?;
        for project in object_values(config_parser::property_object(config, "projects")?) {
            for targets in TARGET_KEYS
                .iter()
                .filter_map(|key| config_parser::property_object(project, key))
            {
                collect_target_references(targets, &mut references);
            }
        }
        Some(references)
    })
    .unwrap_or_default()
}

fn collect_target_references<'a>(
    targets: &'a ObjectExpression<'a>,
    references: &mut TargetReferences,
) {
    for (name, target) in object_entries(targets) {
        references
            .builders
            .extend(config_parser::property_string(target, "builder"));
        let keys = TARGET_FILE_OPTIONS
            .iter()
            .find(|(target_name, _)| *target_name == name)
            .map_or(&[][..], |(_, keys)| *keys);
        let configurations = config_parser::property_object(target, "configurations");
        let base = config_parser::property_object(target, "options");
        let runner = |options| config_parser::property_string(options, "runner");
        let base_runner = base.and_then(runner);
        let options = base
            .into_iter()
            .chain(configurations.into_iter().flat_map(object_values));
        for options in options {
            collect_option_packages(options, references);
            let is_karma =
                runner(options).or_else(|| base_runner.clone()).as_deref() == Some("karma");
            for value in keys
                .iter()
                .filter(|key| !is_karma || !KARMA_IGNORED_OPTIONS.contains(key))
                .filter_map(|key| config_parser::property_expr(options, key))
            {
                references
                    .files
                    .extend(config_parser::expression_to_string_or_array(value));
            }
            // A polyfill without a `/` is a package, such as `zone.js`.
            if !keys.is_empty()
                && let Some(value) = config_parser::property_expr(options, "polyfills")
            {
                references.files.extend(
                    config_parser::expression_to_string_or_array(value)
                        .into_iter()
                        .filter(|file| file.trim_start_matches("./").contains('/')),
                );
            }
            if name == "build"
                && let Some(ssr) = config_parser::property_object(options, "ssr")
            {
                references
                    .files
                    .extend(config_parser::property_string(ssr, "entry"));
            }
            if let Some(replacements) = config_parser::property_expr(options, "fileReplacements") {
                references.files.extend(
                    config_parser::collect_shallow_string_or_object_property_values(
                        replacements,
                        "with",
                    ),
                );
            }
        }
    }
}

fn collect_option_packages<'a>(
    options: &'a ObjectExpression<'a>,
    references: &mut TargetReferences,
) {
    let values = |key| {
        config_parser::property_expr(options, key)
            .map_or_default(config_parser::expression_to_string_or_array)
    };
    for key in ["styles", "scripts", "polyfills"] {
        references.global_files.extend(values(key));
    }
    if let Some(assets) =
        config_parser::property_expr(options, "assets").and_then(config_parser::array_expression)
    {
        references.workspace_paths.extend(
            assets
                .elements
                .iter()
                .filter_map(|item| asset_path(item.as_expression()?)),
        );
    }
    if let Some(sass) = config_parser::property_object(options, "stylePreprocessorOptions")
        && let Some(paths) = config_parser::property_expr(sass, "includePaths")
    {
        references
            .workspace_paths
            .extend(config_parser::expression_to_string_or_array(paths));
    }
}

/// The path that one `assets` item names. An object matches `glob` inside
/// `input`, so the package name can be in either one.
fn asset_path(item: &Expression) -> Option<String> {
    let Some(object) = config_parser::object_expression(item) else {
        return config_parser::expression_to_string(item);
    };
    let input = config_parser::property_string(object, "input")?;
    let glob = config_parser::property_string(object, "glob").unwrap_or_default();
    Some(format!("{}/{glob}", input.trim_end_matches('/')))
}

/// The package that a `styles`, `scripts` or `polyfills` value names. The CLI
/// reads a bare path as a file of the workspace first, then as a module of a
/// package.
fn global_file_package(value: &str, workspace: &Path, root: &Path) -> Option<String> {
    node_modules_package(value).or_else(|| {
        // The probe also traces a missing file, so a later file at that path
        // invalidates the plugin cache.
        (crate::resolve::is_bare_specifier(value)
            && !crate::discover::project_read::is_probed_project_file(root, &workspace.join(value)))
        .then(|| crate::resolve::extract_package_name(value))
    })
}

fn object_entries<'a>(
    object: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = (String, &'a ObjectExpression<'a>)> {
    object.properties.iter().filter_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else {
            return None;
        };
        Some((
            config_parser::property_key_to_string(&property.key)?,
            config_parser::object_expression(&property.value)?,
        ))
    })
}

fn object_values<'a>(
    object: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = &'a ObjectExpression<'a>> {
    object_entries(object).map(|(_, value)| value)
}

/// Resolve each SCSS include path entry to an absolute directory.
///
/// Skips entries whose resolved directory does not exist on disk — a missing
/// include path cannot resolve anything and would only waste syscalls during
/// SCSS resolution.
fn resolve_scss_include_paths(entries: &[String], root: &Path) -> Vec<std::path::PathBuf> {
    entries
        .iter()
        .map(|entry| root.join(entry.trim_start_matches("./")))
        .filter(|path| crate::discover::project_read::is_probed_dir_if_cached(path))
        .collect()
}

/// Maximum subdirectory depth scanned for nested (secondary-entry-point)
/// ng-package configs, relative to the primary config's directory. ng-packagr
/// secondary entry points sit a level or two below the primary; the cap bounds
/// the walk on pathological trees.
const NG_PACKAGE_SCAN_MAX_DEPTH: usize = 6;

/// Directory names never traversed when scanning for nested ng-package configs.
const NG_PACKAGE_SCAN_SKIP_DIRS: &[&str] = &["node_modules", "dist", "out", "tmp", "coverage"];

/// Whether `name` is an ng-packagr library-descriptor file name.
fn is_ng_package_file_name(name: &str) -> bool {
    name == "ng-package.json" || name == "ng-package.prod.json"
}

/// Whether `config_path` is an ng-packagr library descriptor.
fn is_ng_package_config(config_path: &Path) -> bool {
    config_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_ng_package_file_name)
}

/// Resolve every ng-packagr entry file reachable from a primary ng-package
/// config: the primary `lib.entryFile` plus each nested secondary-entry-point
/// config in the package subtree. Each entry file is resolved relative to the
/// directory of the config that declares it, matching ng-packagr's per-entry
/// semantics. Returns deduped project-relative entry patterns (workspace runs
/// have them prefixed back by the registry).
fn resolve_ng_package_entries(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) -> Vec<String> {
    let config_path = ast.path;
    let mut entries = Vec::new();
    if let Some(entry) = resolve_ng_package_entry_from_source(ast, root) {
        entries.push(entry);
    }

    if let Some(base) = config_path.parent() {
        let mut nested = Vec::new();
        collect_nested_ng_package_configs(base, 0, &mut nested);
        for nested_path in nested {
            let Some(nested_source) =
                crate::discover::project_read::read_project_file(root, &nested_path)
            else {
                continue;
            };
            if let Some(entry) =
                config_parser::ParsedConfigAst::with(&nested_source, &nested_path, |ast| {
                    resolve_ng_package_entry_from_source(ast, root)
                })
            {
                entries.push(entry);
            }
        }
    }

    entries.sort();
    entries.dedup();
    entries
}

/// Resolve a single ng-package config's `lib.entryFile` to a project-relative
/// entry pattern, falling back to ng-packagr's documented default
/// (`src/public_api.ts`) when omitted or empty. Returns `None` only when
/// normalization escapes the project root.
fn resolve_ng_package_entry_from_source(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) -> Option<String> {
    let config_path = ast.path;
    let entry_file = { ast.string(&["lib", "entryFile"]) }
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| NG_PACKAGE_DEFAULT_ENTRY_FILE.to_string());

    config_parser::normalize_config_path(&entry_file, config_path, root)
}

/// Recursively collect nested ng-package config paths in subdirectories of
/// `dir`, bounded by depth and a skip-dir list. Configs in `dir` itself
/// (depth 0) are intentionally not collected: they are either the primary
/// config or same-directory siblings that config discovery already surfaces.
fn collect_nested_ng_package_configs(
    dir: &Path,
    depth: usize,
    found: &mut Vec<std::path::PathBuf>,
) {
    if depth > NG_PACKAGE_SCAN_MAX_DEPTH {
        return;
    }
    crate::discover::project_read::record_traced_dir(dir);
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            let skip = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with('.') || NG_PACKAGE_SCAN_SKIP_DIRS.contains(&name)
                });
            if !skip {
                collect_nested_ng_package_configs(&path, depth + 1, found);
            }
        } else if depth >= 1
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_ng_package_file_name)
        {
            found.push(path);
        }
    }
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
    fn resolve_config_extracts_styles_object_form() {
        let source = r#"{
            "projects": {
                "my-app": {
                    "architect": {
                        "build": {
                            "options": {
                                "styles": [
                                    "src/styles.scss",
                                    { "input": "src/theme.scss", "bundleName": "theme", "inject": false }
                                ]
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result =
            plugin.resolve_fixture(Path::new("angular.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "src/styles.scss"));
        assert!(
            has_entry_pattern(&result, "src/theme.scss"),
            "object-form entry `input` must be extracted as entry pattern"
        );
    }

    #[test]
    fn resolve_config_extracts_scripts() {
        let source = r#"{
            "projects": {
                "my-app": {
                    "architect": {
                        "build": {
                            "options": {
                                "scripts": ["node_modules/some-lib/dist/script.js"]
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result =
            plugin.resolve_fixture(Path::new("angular.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(
            &result,
            "node_modules/some-lib/dist/script.js"
        ));
    }

    #[test]
    fn resolve_config_multiple_projects() {
        let source = r#"{
            "projects": {
                "app-one": {
                    "architect": {
                        "build": {
                            "options": {
                                "styles": ["apps/one/src/styles.css"],
                                "main": "apps/one/src/main.ts"
                            }
                        }
                    }
                },
                "app-two": {
                    "architect": {
                        "build": {
                            "options": {
                                "styles": ["apps/two/src/styles.css"],
                                "main": "apps/two/src/main.ts"
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result =
            plugin.resolve_fixture(Path::new("angular.json"), source, Path::new("/project"));
        assert!(has_entry_pattern(&result, "apps/one/src/styles.css"));
        assert!(has_entry_pattern(&result, "apps/two/src/styles.css"));
        assert!(has_entry_pattern(&result, "apps/one/src/main.ts"));
        assert!(has_entry_pattern(&result, "apps/two/src/main.ts"));
    }

    #[test]
    fn resolve_config_extracts_scss_include_paths() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/styles")).unwrap();
        std::fs::create_dir_all(root.join("libs/shared/scss")).unwrap();

        let source = r#"{
            "projects": {
                "my-app": {
                    "architect": {
                        "build": {
                            "options": {
                                "stylePreprocessorOptions": {
                                    "includePaths": ["src/styles", "./libs/shared/scss"]
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(Path::new("angular.json"), source, root);
        assert_eq!(result.scss_include_paths.len(), 2);
        assert!(result.scss_include_paths.contains(&root.join("src/styles")));
        assert!(
            result
                .scss_include_paths
                .contains(&root.join("libs/shared/scss"))
        );
    }

    #[test]
    fn resolve_config_scss_include_paths_skips_missing_dirs() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/styles")).unwrap();

        let source = r#"{
            "projects": {
                "my-app": {
                    "architect": {
                        "build": {
                            "options": {
                                "stylePreprocessorOptions": {
                                    "includePaths": ["src/styles", "missing/dir"]
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(Path::new("angular.json"), source, root);
        assert_eq!(result.scss_include_paths.len(), 1);
        assert_eq!(result.scss_include_paths[0], root.join("src/styles"));
    }

    #[test]
    fn resolve_config_ng_package_entry_file_nested_dir() {
        let source = r#"{
            "lib": { "entryFile": "src/public-api.ts" }
        }"#;
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/repo/packages/angular/ng-package.json"),
            source,
            Path::new("/repo"),
        );
        assert!(has_entry_pattern(
            &result,
            "packages/angular/src/public-api.ts"
        ));
    }

    #[test]
    fn resolve_config_ng_package_prod_variant() {
        let source = r#"{ "lib": { "entryFile": "src/prod-api.ts" } }"#;
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/ng-package.prod.json"),
            source,
            Path::new("/project"),
        );
        assert!(has_entry_pattern(&result, "src/prod-api.ts"));
    }

    #[test]
    fn resolve_config_ng_package_empty_entry_file_uses_default() {
        let source = r#"{ "lib": { "entryFile": "" } }"#;
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/ng-package.json"),
            source,
            Path::new("/project"),
        );
        assert!(has_entry_pattern(&result, "src/public_api.ts"));
    }

    #[test]
    fn resolve_config_ng_package_malformed_does_not_panic() {
        let source = "{ this is not valid json";
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/ng-package.json"),
            source,
            Path::new("/project"),
        );
        assert!(has_entry_pattern(&result, "src/public_api.ts"));
    }

    #[test]
    fn resolve_config_ng_package_collects_nested_secondary_entries() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("client")).unwrap();
        std::fs::create_dir_all(root.join("server")).unwrap();
        std::fs::write(
            root.join("ng-package.json"),
            r#"{ "lib": { "entryFile": "src/public-api.ts" } }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("client/ng-package.json"),
            r#"{ "lib": { "entryFile": "src/public_api.ts" } }"#,
        )
        .unwrap();
        std::fs::write(root.join("server/ng-package.json"), r"{}").unwrap();

        let source = std::fs::read_to_string(root.join("ng-package.json")).unwrap();
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(&root.join("ng-package.json"), &source, root);

        assert!(has_entry_pattern(&result, "src/public-api.ts"));
        assert!(has_entry_pattern(&result, "client/src/public_api.ts"));
        assert!(has_entry_pattern(&result, "server/src/public_api.ts"));
    }

    #[test]
    fn resolve_config_ng_package_skips_node_modules_nested_configs() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("node_modules/some-lib")).unwrap();
        std::fs::write(
            root.join("ng-package.json"),
            r#"{ "lib": { "entryFile": "src/public-api.ts" } }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("node_modules/some-lib/ng-package.json"),
            r#"{ "lib": { "entryFile": "src/leaked.ts" } }"#,
        )
        .unwrap();

        let source = std::fs::read_to_string(root.join("ng-package.json")).unwrap();
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(&root.join("ng-package.json"), &source, root);

        assert!(has_entry_pattern(&result, "src/public-api.ts"));
        assert!(
            !has_entry_pattern(&result, "node_modules/some-lib/src/leaked.ts"),
            "node_modules configs must not be collected: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_ng_package_same_dir_sibling_left_to_discovery() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path();
        std::fs::write(
            root.join("ng-package.json"),
            r#"{ "lib": { "entryFile": "src/public-api.ts" } }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("ng-package.prod.json"),
            r#"{ "lib": { "entryFile": "src/prod-api.ts" } }"#,
        )
        .unwrap();

        let source = std::fs::read_to_string(root.join("ng-package.json")).unwrap();
        let plugin = AngularPlugin;
        let result = plugin.resolve_fixture(&root.join("ng-package.json"), &source, root);

        assert_eq!(result.entry_patterns.len(), 1);
        assert!(has_entry_pattern(&result, "src/public-api.ts"));
    }

    #[test]
    fn resolve_config_polyfills_skips_packages() {
        let source = r#"{
            "projects": {
                "my-app": {
                    "architect": {
                        "build": {
                            "options": {
                                "polyfills": ["zone.js", "src/polyfills.ts"]
                            }
                        }
                    }
                }
            }
        }"#;
        let plugin = AngularPlugin;
        let result =
            plugin.resolve_fixture(Path::new("angular.json"), source, Path::new("/project"));
        assert!(!has_entry_pattern(&result, "zone.js"));
        assert!(has_entry_pattern(&result, "src/polyfills.ts"));
    }

    fn sorted_packages(result: &PluginResult) -> Vec<&str> {
        let mut packages: Vec<&str> = result
            .referenced_dependencies
            .iter()
            .map(String::as_str)
            .collect();
        packages.sort_unstable();
        packages
    }

    #[test]
    fn resolve_config_credits_packages_of_global_files_and_assets() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = tmp.path();
        for file in [
            "src/styles.scss",
            "src/polyfills.ts",
            "ngx-toastr/toastr.css",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        std::fs::create_dir_all(root.join("ngx-spinner")).unwrap();

        let source = r#"{
            "projects": { "app": { "architect": {
                "build": {
                    "options": {
                        "styles": [
                            "node_modules/bootstrap/dist/css/bootstrap.css",
                            "./node_modules/primeicons/primeicons.css",
                            "@angular/material/prebuilt-themes/azure-blue.css",
                            "src/styles.scss",
                            "ngx-toastr/toastr.css",
                            "./local/theme.css",
                            { "input": "ngx-spinner/animations/ball.css" }
                        ],
                        "polyfills": [
                            "zone.js",
                            "@angular/localize/init",
                            "src/polyfills.ts"
                        ],
                        "assets": [
                            "src/favicon.ico",
                            { "glob": "**/*", "input": "node_modules/monaco-editor/min" },
                            { "glob": "pdfjs-dist/build/pdf.worker.mjs", "input": "node_modules" },
                            { "glob": "icons/**", "input": "./node_modules/@scope/" },
                            { "glob": "**/*", "input": "node_modules" },
                            { "glob": "**/*", "input": "public" }
                        ],
                        "stylePreprocessorOptions": {
                            "includePaths": ["node_modules/foundation-sites/scss", "src/scss"]
                        }
                    },
                    "configurations": { "legacy": { "scripts": ["jquery/dist/jquery.js"] } }
                }
            } } }
        }"#;
        let result = AngularPlugin.resolve_fixture(&root.join("angular.json"), source, root);

        assert_eq!(
            sorted_packages(&result),
            [
                "@angular/localize",
                "@angular/material",
                "@scope/icons",
                "bootstrap",
                "foundation-sites",
                "jquery",
                "monaco-editor",
                "ngx-spinner",
                "pdfjs-dist",
                "primeicons",
                "zone.js",
            ]
        );
    }

    #[test]
    fn resolve_config_traces_a_missing_global_file() {
        let tmp = tempfile::tempdir().expect("temp dir");
        // The trace compares paths with the resolved root.
        let root = &dunce::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(root.join("ngx-toastr")).unwrap();
        let source = r#"{ "projects": { "app": { "architect": { "build": {
            "options": { "styles": ["ngx-toastr/toastr.styl"] }
        } } } } }"#;

        let scope = crate::discover::project_read::ReadTraceScope::open(root);
        let result = AngularPlugin.resolve_fixture(&root.join("angular.json"), source, root);
        let trace = scope.finish();

        assert_eq!(sorted_packages(&result), ["ngx-toastr"]);
        // An open directory listing answers the probe and traces the directory.
        assert!(
            trace.missing.contains(&root.join("ngx-toastr/toastr.styl"))
                || trace.dirs.contains(&root.join("ngx-toastr"))
        );
    }

    #[test]
    fn resolve_config_credits_builder_packages() {
        let source = r#"{
            "projects": {
                "app": { "architect": {
                    "build": { "builder": "@angular-builders/custom-webpack:browser" },
                    "deploy": { "builder": "angular-cli-ghpages:deploy" },
                    "local": { "builder": "./tools/builder:run" }
                } },
                "lib": { "targets": { "lint": { "builder": "@angular-eslint/builder:lint" } } }
            }
        }"#;
        let result = AngularPlugin.resolve_fixture(
            Path::new("/project/angular.json"),
            source,
            Path::new("/project"),
        );

        assert_eq!(
            sorted_packages(&result),
            [
                "@angular-builders/custom-webpack",
                "@angular-eslint/builder",
                "angular-cli-ghpages",
            ]
        );
    }

    #[test]
    fn ng_packagr_is_enabler_and_tooling_dependency() {
        let plugin = AngularPlugin;
        assert!(plugin.enablers().contains(&"ng-packagr"));
        assert!(plugin.tooling_dependencies().contains(&"ng-packagr"));
    }
}
