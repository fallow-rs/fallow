//! Files and packages that the options of an Nx target name.
//!
//! The executors of Nx and Angular load these paths from the workspace root.
//! The table lists the options that each executor loads modules from. A
//! configuration of a target replaces single options, so both sets count.

use std::path::Path;

use rustc_hash::FxHashSet;
use serde_json::Value;

use OptionKind::{Files, FilesOrPackages, Globs, NestedFile, Objects, Packages, ProjectGlobs};

use super::config_parser::config_string_package_name;
use super::{PathRule, PluginResult};
use crate::discover::project_read::is_project_file;

/// The options that one executor reads. An option that the executor does not
/// know has no effect, so it gives no credit.
struct ExecutorOptions {
    executors: &'static [&'static str],
    options: &'static [OptionKind],
}

#[derive(Clone, Copy)]
enum OptionKind {
    /// The path of one module, or a list of paths.
    Files(&'static str),
    /// A list of objects with the path of a module at one of the keys.
    Objects(&'static str, &'static [&'static str]),
    /// A list of globs.
    Globs(&'static str),
    /// A list of globs. A glob with a leading `./` starts at the project.
    ProjectGlobs(&'static str),
    /// A module path or a package, or a list of them. An item can be an object
    /// with the module at the `path` key.
    FilesOrPackages(&'static str),
    /// A list of packages. An item can be an object with a `name`.
    Packages(&'static str),
    /// An object with the path of one module at the key.
    NestedFile(&'static str, &'static str),
}

const REPLACEMENTS: OptionKind = Objects("fileReplacements", &["with"]);
/// Only the webpack builders of Angular accept `replaceWith`.
const WEBPACK_REPLACEMENTS: OptionKind = Objects("fileReplacements", &["with", "replaceWith"]);
const ENTRY_OBJECTS: OptionKind = Objects("additionalEntryPoints", &["entryPath"]);
const ENTRY_GLOBS: OptionKind = Globs("additionalEntryPoints");
const TRANSFORMERS: OptionKind = Packages("transformers");
const POLYFILLS: OptionKind = FilesOrPackages("polyfills");
const PLUGINS: OptionKind = FilesOrPackages("plugins");
const INDEX_TRANSFORMER: OptionKind = FilesOrPackages("indexHtmlTransformer");
const CUSTOM_WEBPACK: OptionKind = NestedFile("customWebpackConfig", "path");
const SETUP_FILES: OptionKind = Files("setupFiles");

const EXECUTORS: &[ExecutorOptions] = &[
    ExecutorOptions {
        executors: &["@nx/webpack:webpack", "@nrwl/webpack:webpack"],
        options: &[
            FilesOrPackages("webpackConfig"),
            Files("postcssConfig"),
            Files("polyfills"),
            ENTRY_OBJECTS,
            REPLACEMENTS,
            TRANSFORMERS,
        ],
    },
    ExecutorOptions {
        executors: &["@nx/rspack:rspack"],
        options: &[
            Files("rspackConfig"),
            Files("postcssConfig"),
            Files("polyfills"),
            ENTRY_OBJECTS,
            REPLACEMENTS,
        ],
    },
    ExecutorOptions {
        executors: &["@nx/rollup:rollup", "@nrwl/rollup:rollup"],
        options: &[
            FilesOrPackages("rollupConfig"),
            ProjectGlobs("additionalEntryPoints"),
        ],
    },
    ExecutorOptions {
        executors: &["@nx/esbuild:esbuild", "@nrwl/esbuild:esbuild"],
        options: &[Files("esbuildConfig"), ENTRY_GLOBS],
    },
    ExecutorOptions {
        executors: &["@nx/js:tsc", "@nrwl/js:tsc"],
        options: &[ENTRY_GLOBS, TRANSFORMERS],
    },
    ExecutorOptions {
        executors: &["@nx/js:swc", "@nrwl/js:swc"],
        options: &[ENTRY_GLOBS],
    },
    ExecutorOptions {
        executors: &[
            "@nx/vite:build",
            "@nx/vite:test",
            "@nrwl/vite:build",
            "@nrwl/vite:test",
        ],
        options: &[Files("configFile")],
    },
    ExecutorOptions {
        executors: &["@nx/angular:application"],
        options: &[
            Files("server"),
            NestedFile("ssr", "entry"),
            POLYFILLS,
            REPLACEMENTS,
            PLUGINS,
            INDEX_TRANSFORMER,
        ],
    },
    ExecutorOptions {
        executors: &[
            "@angular/build:application",
            "@angular-devkit/build-angular:application",
        ],
        options: &[
            Files("server"),
            NestedFile("ssr", "entry"),
            POLYFILLS,
            REPLACEMENTS,
        ],
    },
    ExecutorOptions {
        executors: &["@nx/angular:browser-esbuild"],
        options: &[POLYFILLS, REPLACEMENTS, PLUGINS],
    },
    ExecutorOptions {
        executors: &[
            "@nx/angular:webpack-browser",
            "@nrwl/angular:webpack-browser",
        ],
        options: &[
            POLYFILLS,
            WEBPACK_REPLACEMENTS,
            INDEX_TRANSFORMER,
            CUSTOM_WEBPACK,
        ],
    },
    ExecutorOptions {
        executors: &["@nx/angular:webpack-server", "@nrwl/angular:webpack-server"],
        options: &[WEBPACK_REPLACEMENTS, CUSTOM_WEBPACK],
    },
    ExecutorOptions {
        executors: &["@nx/angular:unit-test"],
        options: &[
            SETUP_FILES,
            Files("providersFile"),
            Files("runnerConfig"),
            POLYFILLS,
            PLUGINS,
            INDEX_TRANSFORMER,
        ],
    },
    ExecutorOptions {
        executors: &["@angular/build:unit-test"],
        options: &[
            SETUP_FILES,
            Files("providersFile"),
            Files("runnerConfig"),
            POLYFILLS,
        ],
    },
    ExecutorOptions {
        executors: &["@angular-devkit/build-angular:browser-esbuild"],
        options: &[POLYFILLS, REPLACEMENTS],
    },
    ExecutorOptions {
        executors: &["@angular-devkit/build-angular:browser"],
        options: &[POLYFILLS, WEBPACK_REPLACEMENTS],
    },
    ExecutorOptions {
        executors: &["@angular-devkit/build-angular:server"],
        options: &[WEBPACK_REPLACEMENTS],
    },
];

/// The executors that run tests. A production build loads none of their files.
const TEST_EXECUTORS: &[&str] = &[
    "@nx/vite:test",
    "@nrwl/vite:test",
    "@nx/angular:unit-test",
    "@angular/build:unit-test",
];

/// The entry patterns and the packages that the targets at `targets_path` name
/// in their options. `keep` selects the targets by name. In production mode an
/// executor that runs tests gives no credit.
pub(crate) fn option_credits(
    source: &str,
    targets_path: &[&str],
    project_root: &str,
    root: &Path,
    is_production: bool,
    keep: impl Fn(&str) -> bool,
) -> (Vec<PathRule>, Vec<String>) {
    let mut result = PluginResult::default();
    let source = source.trim_start_matches('\u{FEFF}');
    let project = fallow_config::jsonc::parse_to_value::<Value>(source).unwrap_or_default();
    let targets = targets_path
        .iter()
        .try_fold(&project, |value, key| value.get(key))
        .and_then(Value::as_object);
    let mut reader = OptionReader {
        project_root,
        root,
        seen: FxHashSet::default(),
        result: &mut result,
    };
    for (name, target) in targets.into_iter().flatten() {
        let Some(executor) = target.get("executor").and_then(Value::as_str) else {
            continue;
        };
        let Some(known) = EXECUTORS
            .iter()
            .find(|known| known.executors.contains(&executor))
            .filter(|_| keep(name) && !(is_production && TEST_EXECUTORS.contains(&executor)))
        else {
            continue;
        };
        for options in option_sets(target) {
            for option in known.options {
                if is_loaded(executor, *option, &options) {
                    reader.credit(*option, &options);
                }
            }
        }
    }
    (result.entry_patterns, result.referenced_dependencies)
}

/// The options of a target, and the options with each configuration on top.
fn option_sets(target: &Value) -> Vec<serde_json::Map<String, Value>> {
    let base = target
        .get("options")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let configurations = target.get("configurations").and_then(Value::as_object);
    let mut sets = vec![base.clone()];
    for overrides in configurations
        .into_iter()
        .flat_map(serde_json::Map::values)
        .filter_map(Value::as_object)
    {
        let mut options = base.clone();
        options.extend(
            overrides
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        sets.push(options);
    }
    sets
}

/// Whether the other options of the target let the executor read `option`.
fn is_loaded(executor: &str, option: OptionKind, options: &serde_json::Map<String, Value>) -> bool {
    let flag = |name: &str| options.get(name).and_then(Value::as_bool);
    match option {
        // The compilers read the entry points only for the `exports` field of
        // the `package.json` that they write.
        Globs(_) if executor.ends_with("/js:tsc") => {
            flag("generateExportsField") == Some(true) && flag("generatePackageJson") != Some(false)
        }
        Globs(_) if executor.ends_with("/js:swc") => flag("generateExportsField") == Some(true),
        Files("setupFiles") => options.get("runner").and_then(Value::as_str) != Some("karma"),
        _ => true,
    }
}

struct OptionReader<'a> {
    project_root: &'a str,
    root: &'a Path,
    /// The credits so far. The options of a configuration repeat the values of
    /// the target.
    seen: FxHashSet<String>,
    result: &'a mut PluginResult,
}

impl OptionReader<'_> {
    fn credit(&mut self, option: OptionKind, options: &serde_json::Map<String, Value>) {
        match option {
            Files(name) => {
                for file in strings(options.get(name)) {
                    self.credit_file(file);
                }
            }
            Objects(name, keys) => {
                for file in object_strings(options.get(name), keys) {
                    self.credit_file(file);
                }
            }
            NestedFile(name, key) => {
                let file = options.get(name).and_then(|value| value.get(key));
                if let Some(file) = file.and_then(Value::as_str) {
                    self.credit_file(file);
                }
            }
            Globs(name) => {
                for glob in strings(options.get(name)) {
                    self.credit_glob(glob);
                }
            }
            ProjectGlobs(name) => {
                for glob in strings(options.get(name)) {
                    match glob.strip_prefix("./") {
                        Some(rest) => self.credit_glob(&format!("{{projectRoot}}/{rest}")),
                        None => self.credit_glob(glob),
                    }
                }
            }
            FilesOrPackages(name) => {
                let value = options.get(name);
                for module in strings(value)
                    .into_iter()
                    .chain(object_strings(value, &["path"]))
                {
                    if !self.credit_file(module) {
                        self.credit_package(module);
                    }
                }
            }
            Packages(name) => {
                let value = options.get(name);
                for package in strings(value)
                    .into_iter()
                    .chain(object_strings(value, &["name"]))
                {
                    self.credit_package(package);
                }
            }
        }
    }

    fn credit_glob(&mut self, glob: &str) {
        if let Some(path) = self.workspace_path(glob) {
            self.push_entry(path);
        }
    }

    /// Make `file` an entry point when the project has it.
    fn credit_file(&mut self, file: &str) -> bool {
        let path = self
            .workspace_path(file)
            .filter(|path| is_project_file(self.root, &self.root.join(path)));
        let is_file = path.is_some();
        if let Some(path) = path {
            self.push_entry(globset::escape(&path));
        }
        is_file
    }

    fn push_entry(&mut self, pattern: String) {
        if self.seen.insert(pattern.clone()) {
            self.result.push_entry_pattern(pattern);
        }
    }

    fn credit_package(&mut self, specifier: &str) {
        if let Some(package) = config_string_package_name(specifier)
            && !self.result.referenced_dependencies.contains(&package)
        {
            self.result.referenced_dependencies.push(package);
        }
    }

    /// The path relative to the workspace root, or `None` for a path outside it.
    fn workspace_path(&self, raw: &str) -> Option<String> {
        let path = raw.strip_prefix("{workspaceRoot}/").unwrap_or(raw);
        let path = if self.project_root.is_empty() {
            path.replace("{projectRoot}/", "")
        } else {
            path.replace("{projectRoot}", self.project_root)
        };
        let path = path.trim_start_matches("./");
        let is_inside = !path.is_empty()
            && !path.starts_with('/')
            && !path.contains("{workspaceRoot}")
            && !path.split('/').any(|part| part == "..");
        is_inside.then(|| path.to_owned())
    }
}

/// The value itself or the items of a list.
fn items(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items,
        Some(value) => std::slice::from_ref(value),
        None => &[],
    }
}

fn strings(value: Option<&Value>) -> Vec<&str> {
    items(value).iter().filter_map(Value::as_str).collect()
}

/// The string of each object at the first of `keys` that the object has.
fn object_strings<'v>(value: Option<&'v Value>, keys: &[&str]) -> Vec<&'v str> {
    items(value)
        .iter()
        .filter_map(|item| keys.iter().find_map(|key| item.get(key))?.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credits(project_json: &str, files: &[&str]) -> (Vec<String>, Vec<String>) {
        let project = tempfile::tempdir().expect("temp dir");
        for file in files {
            let path = project.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, "").expect("write file");
        }
        let (entries, packages) = option_credits(
            project_json,
            &["targets"],
            "apps/web",
            project.path(),
            false,
            |name| name != "replaced",
        );
        let mut entries: Vec<String> = entries.into_iter().map(|rule| rule.pattern).collect();
        entries.sort();
        (entries, packages)
    }

    #[test]
    fn credits_the_modules_of_a_bundler_target() {
        let (entries, packages) = credits(
            r#"{ "targets": { "build": {
                "executor": "@nx/webpack:webpack",
                "options": {
                    "webpackConfig": "{projectRoot}/webpack.app.js",
                    "polyfills": "apps/web/src/polyfills.ts",
                    "additionalEntryPoints": [{ "entryName": "worker", "entryPath": "{workspaceRoot}/apps/web/src/worker.ts" }],
                    "transformers": ["ts-plugin-a", { "name": "@scope/ts-plugin/sub" }]
                },
                "configurations": { "production": {
                    "webpackConfig": "apps/web/webpack.prod.js",
                    "fileReplacements": [{ "replace": "apps/web/src/env.ts", "with": "apps/web/src/env.prod.ts" }]
                } }
            } } }"#,
            &[
                "apps/web/webpack.app.js",
                "apps/web/webpack.prod.js",
                "apps/web/src/polyfills.ts",
                "apps/web/src/env.ts",
                "apps/web/src/env.prod.ts",
                "apps/web/src/worker.ts",
            ],
        );
        assert_eq!(
            entries,
            [
                "apps/web/src/env.prod.ts",
                "apps/web/src/polyfills.ts",
                "apps/web/src/worker.ts",
                "apps/web/webpack.app.js",
                "apps/web/webpack.prod.js",
            ]
        );
        assert_eq!(packages, ["ts-plugin-a", "@scope/ts-plugin"]);
    }

    #[test]
    fn credits_the_modules_of_an_angular_target() {
        let (entries, packages) = credits(
            r#"{ "targets": { "build": { "executor": "@nx/angular:application", "options": {
                "server": "apps/web/src/main.server.ts",
                "ssr": { "entry": "apps/web/src/server.ts" },
                "polyfills": ["zone.js", "apps/web/src/polyfills.ts"],
                "plugins": ["apps/web/a.plugin.js", "esbuild-plugin", { "path": "apps/web/b.plugin.js", "options": {} }]
            } } } }"#,
            &[
                "apps/web/src/main.server.ts",
                "apps/web/src/server.ts",
                "apps/web/src/polyfills.ts",
                "apps/web/a.plugin.js",
                "apps/web/b.plugin.js",
            ],
        );
        assert_eq!(
            entries,
            [
                "apps/web/a.plugin.js",
                "apps/web/b.plugin.js",
                "apps/web/src/main.server.ts",
                "apps/web/src/polyfills.ts",
                "apps/web/src/server.ts",
            ]
        );
        assert_eq!(packages, ["zone.js", "esbuild-plugin"]);
    }

    #[test]
    fn other_executors_and_outside_paths_give_no_credit() {
        let files = &["apps/web/custom.js"];
        for json in [
            r#"{ "targets": { "replaced": { "executor": "@nx/webpack:webpack", "options": { "webpackConfig": "apps/web/custom.js" } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/esbuild:esbuild", "options": { "webpackConfig": "apps/web/custom.js", "transformers": ["ts-plugin"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/js:tsc", "options": { "generateExportsField": true, "generatePackageJson": false, "additionalEntryPoints": ["apps/web/*.js"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/js:tsc", "options": { "additionalEntryPoints": ["apps/web/*.js"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/js:swc", "options": { "generateExportsField": false, "additionalEntryPoints": ["apps/web/*.js"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/rspack:rspack", "options": { "transformers": ["ts-plugin"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/webpack:webpack", "options": { "fileReplacements": ["apps/web/custom.js", { "replaceWith": "apps/web/custom.js" }] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/angular:unit-test", "options": { "runner": "karma", "setupFiles": ["apps/web/custom.js"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "my-tool:run", "options": { "webpackConfig": "apps/web/custom.js" } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/rollup:rollup", "options": { "rollupConfig": "../custom.js", "additionalEntryPoints": ["/abs.ts", "../x.ts"] } } } }"#,
            r#"{ "targets": { "x": { "executor": "@nx/esbuild:esbuild", "options": { "server": "apps/web/custom.js", "esbuildConfig": true } } } }"#,
            "{ not json",
        ] {
            assert_eq!(credits(json, files), (Vec::new(), Vec::new()), "{json}");
        }
    }

    #[test]
    fn a_configuration_changes_single_options() {
        let (entries, _) = credits(
            r#"{ "targets": {
                "build": { "executor": "@nx/js:swc",
                    "options": { "additionalEntryPoints": ["{projectRoot}/src/*.ts"] },
                    "configurations": { "publish": { "generateExportsField": true } } },
                "bundle": { "executor": "@nx/rollup:rollup", "options": { "additionalEntryPoints": ["./src/extra.ts", "apps/web/lib.ts"] } },
                "server": { "executor": "@nx/angular:webpack-server", "options": { "fileReplacements": [{ "src": "a.ts", "replaceWith": "apps/web/b.ts" }] } }
            } }"#,
            &["apps/web/b.ts"],
        );
        assert_eq!(
            entries,
            [
                "apps/web/b.ts",
                "apps/web/lib.ts",
                "apps/web/src/*.ts",
                "apps/web/src/extra.ts"
            ]
        );
    }

    #[test]
    fn a_test_executor_gives_no_credit_in_production() {
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::write(project.path().join("setup.ts"), "").expect("write file");
        let count = |is_production| {
            let source = r#"{ "targets": { "build": { "executor": "@angular/build:unit-test", "options": { "setupFiles": ["setup.ts"] } } } }"#;
            option_credits(
                source,
                &["targets"],
                "",
                project.path(),
                is_production,
                |_| true,
            )
            .0
            .len()
        };
        assert_eq!((count(false), count(true)), (1, 0));
    }
}
