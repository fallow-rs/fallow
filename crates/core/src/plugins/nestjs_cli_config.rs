//! Files and packages that a `nest-cli.json` file names.
//!
//! The Nest CLI starts one application for the root options, or one for each
//! application in `projects`. A project value replaces the root value of the
//! same key. The CLI runs from the workspace root, so each path starts there.

use std::path::Path;

use serde_json::Value;

use super::PluginResult;
use super::config_parser::{config_string_package_name, normalize_filesystem_config_path};
use crate::discover::project_read::is_project_file;

const DEFAULT_SOURCE_ROOT: &str = "src";
const DEFAULT_ENTRY_FILE: &str = "main";

/// The key of the build options in `nest-cli.json`. The file is no tsconfig
/// and has no `extends`.
// tsconfig-reads: allow
const COMPILER_OPTIONS: &str = "compilerOptions";

/// The endings that Node tries for the path of a bundler config.
const CONFIG_ENDINGS: &[&str] = &["", ".js", ".json", "/index.js", "/index.json"];

/// The package that runs the build of the `swc` builder.
const SWC_CLI_PACKAGE: &str = "@swc/cli";

/// The optional peer packages that the CLI loads for the `webpack` builder.
const WEBPACK_PACKAGES: &[&str] = &[
    "webpack",
    "webpack-node-externals",
    "tsconfig-paths-webpack-plugin",
    "ts-loader",
];

/// The optional peer packages that the CLI loads for the `rspack` builder.
const RSPACK_PACKAGES: &[&str] = &["@rspack/core", "webpack-node-externals"];

/// The type checker of a bundler build.
const TYPE_CHECKER_PACKAGE: &str = "fork-ts-checker-webpack-plugin";

/// Credit the entry files, the bundler configs and the compiler packages of a
/// `nest-cli.json` source.
pub(super) fn apply(result: &mut PluginResult, source: &str, config_path: &Path, root: &Path) {
    // The CLI stops on a file with comments, so this is strict JSON.
    let Ok(config) = serde_json::from_str::<Value>(source) else {
        return;
    };
    if is_shadowed(config_path, root) {
        return;
    }
    let projects = config.get("projects").and_then(Value::as_object);
    let scopes = projects
        .into_iter()
        .flat_map(serde_json::Map::values)
        .map(|project| Scope {
            project: Some(project),
            config: &config,
        })
        .chain([Scope {
            project: None,
            config: &config,
        }]);
    for scope in scopes {
        // The CLI stops on an unknown builder.
        let Some(builder) = scope.builder() else {
            continue;
        };
        scope.credit_entry(builder, result, config_path, root);
        scope.credit_builder(builder, result, config_path, root);
        scope.credit_plugins(builder, result);
    }
}

/// The CLI reads `.nest-cli.json` only when the folder has no `nest-cli.json`.
pub(super) fn is_shadowed(config_path: &Path, root: &Path) -> bool {
    config_path
        .file_name()
        .is_some_and(|name| name == ".nest-cli.json")
        && is_project_file(root, &config_path.with_file_name("nest-cli.json"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Builder {
    Tsc,
    Swc,
    Webpack,
    Rspack,
}

impl Builder {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "tsc" => Some(Self::Tsc),
            "swc" => Some(Self::Swc),
            "webpack" => Some(Self::Webpack),
            "rspack" => Some(Self::Rspack),
            _ => None,
        }
    }

    /// The source extensions that give the `.js` output that `nest start` runs.
    /// A bundler reads only the `.ts` entry.
    fn entry_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Tsc => &["ts", "tsx", "js", "jsx"],
            Self::Swc => &["ts", "js"],
            Self::Webpack | Self::Rspack => &["ts"],
        }
    }

    fn is_bundler(self) -> bool {
        matches!(self, Self::Webpack | Self::Rspack)
    }
}

/// The options that apply to one project, or to the root application.
struct Scope<'a> {
    project: Option<&'a Value>,
    config: &'a Value,
}

impl<'a> Scope<'a> {
    fn value(&self, path: &[&str]) -> Option<&'a Value> {
        self.project
            .and_then(|project| nested(project, path))
            .or_else(|| nested(self.config, path))
    }

    /// The string at `path`, or `default` when no scope sets the key. A value
    /// of another type gives `None`.
    fn string_or<'s>(&'s self, path: &[&str], default: &'s str) -> Option<&'s str> {
        self.value(path).map_or(Some(default), Value::as_str)
    }

    fn is_true(&self, path: &[&str]) -> bool {
        self.value(path).and_then(Value::as_bool) == Some(true)
    }

    /// The builder that the CLI selects. `webpack: true` replaces the builder,
    /// unless the project sets a builder and no `webpack` value of its own.
    fn builder(&self) -> Option<Builder> {
        let project_selects_builder = self.project.is_some_and(|project| {
            nested(project, &[COMPILER_OPTIONS, "builder"]).is_some()
                && nested(project, &[COMPILER_OPTIONS, "webpack"]).is_none()
        });
        if !project_selects_builder && self.is_true(&[COMPILER_OPTIONS, "webpack"]) {
            return Some(Builder::Webpack);
        }
        match self.value(&[COMPILER_OPTIONS, "builder"]) {
            Some(builder) => builder_type(builder),
            None => Some(Builder::Tsc),
        }
    }

    /// `nest start` runs the output of `<sourceRoot>/<entryFile>`. Without a
    /// bundler it falls back to `<entryFile>`, for a build that keeps the
    /// source folder in its output. A library has no process to start: its
    /// index file is in use only through an import.
    fn credit_entry(
        &self,
        builder: Builder,
        result: &mut PluginResult,
        config_path: &Path,
        root: &Path,
    ) {
        let is_library = self
            .project
            .and_then(|project| project.get("type"))
            .and_then(Value::as_str)
            == Some("library");
        if is_library {
            return;
        }
        let (Some(source_root), Some(entry)) = (
            self.string_or(&["sourceRoot"], DEFAULT_SOURCE_ROOT),
            self.string_or(&["entryFile"], DEFAULT_ENTRY_FILE),
        ) else {
            return;
        };
        let in_source_root = |entry: &str| {
            if source_root.is_empty() {
                entry.to_owned()
            } else {
                format!("{source_root}/{entry}")
            }
        };
        let mut bases = Vec::with_capacity(2);
        if builder.is_bundler() {
            let entry = entry.strip_suffix(".ts").unwrap_or(entry);
            bases.push(in_source_root(entry));
        } else {
            let entry = entry.strip_suffix(".js").unwrap_or(entry);
            bases.push(in_source_root(entry));
            bases.push(entry.to_owned());
        }
        let candidates = bases.iter().flat_map(|base| {
            builder
                .entry_extensions()
                .iter()
                .map(move |extension| format!("{base}.{extension}"))
        });
        credit_first_file(candidates, result, config_path, root);
    }

    fn credit_builder(
        &self,
        builder: Builder,
        result: &mut PluginResult,
        config_path: &Path,
        root: &Path,
    ) {
        let mut credit = |packages: &[&str]| {
            result
                .referenced_dependencies
                .extend(packages.iter().map(|&package| package.to_owned()));
        };
        let config_file = match builder {
            Builder::Tsc => return,
            Builder::Swc => {
                credit(&[SWC_CLI_PACKAGE]);
                return;
            }
            Builder::Webpack => {
                credit(WEBPACK_PACKAGES);
                // `ts-loader` checks the types when a compiler plugin is set.
                if self.plugins().is_empty() {
                    credit(&[TYPE_CHECKER_PACKAGE]);
                }
                // The CLI takes the next value when a path is empty or null.
                self.value(&[COMPILER_OPTIONS, "webpackConfigPath"])
                    .filter(|path| !is_empty_path(path))
                    .or_else(|| self.builder_config_path(builder))
                    .filter(|path| !is_empty_path(path))
                    .map_or(Some("webpack.config.js"), Value::as_str)
            }
            Builder::Rspack => {
                credit(RSPACK_PACKAGES);
                if !self.is_true(&[COMPILER_OPTIONS, "typeCheck"]) {
                    credit(&[TYPE_CHECKER_PACKAGE]);
                }
                self.builder_config_path(builder)
                    .filter(|path| !path.is_null())
                    .map_or(Some("rspack.config.js"), Value::as_str)
                    .filter(|path| !path.is_empty())
            }
        };
        if let Some(file) = config_file {
            let candidates = CONFIG_ENDINGS
                .iter()
                .map(|ending| format!("{file}{ending}"));
            credit_first_file(candidates, result, config_path, root);
        }
    }

    /// The `configPath` option of the builder. The CLI ignores the options of
    /// a builder that it does not run.
    fn builder_config_path(&self, builder: Builder) -> Option<&'a Value> {
        let value = self.value(&[COMPILER_OPTIONS, "builder"])?;
        (builder_type(value) == Some(builder))
            .then(|| nested(value, &["options", "configPath"]))
            .flatten()
    }

    fn plugins(&self) -> &'a [Value] {
        self.value(&[COMPILER_OPTIONS, "plugins"])
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    /// The compiler plugins, for example `@nestjs/swagger`. The CLI resolves
    /// each name in `node_modules`, so a relative path names no plugin. The
    /// `swc` builder loads them only for its type check.
    fn credit_plugins(&self, builder: Builder, result: &mut PluginResult) {
        if builder == Builder::Swc && !self.is_true(&[COMPILER_OPTIONS, "typeCheck"]) {
            return;
        }
        for plugin in self.plugins() {
            let name = plugin
                .as_str()
                .or_else(|| plugin.get("name").and_then(Value::as_str));
            result
                .referenced_dependencies
                .extend(name.and_then(config_string_package_name));
        }
    }
}

/// Whether the CLI treats a config path as absent.
fn is_empty_path(value: &Value) -> bool {
    value.is_null() || value.as_str() == Some("")
}

/// The type of a builder value: a name, or an object with a `type`.
fn builder_type(value: &Value) -> Option<Builder> {
    value
        .as_str()
        .or_else(|| value.get("type").and_then(Value::as_str))
        .and_then(Builder::from_name)
}

/// Credit the first candidate that is a file of the project.
fn credit_first_file(
    candidates: impl Iterator<Item = String>,
    result: &mut PluginResult,
    config_path: &Path,
    root: &Path,
) {
    let file = candidates
        .filter_map(|file| normalize_filesystem_config_path(&file, config_path, root))
        .find(|file| is_project_file(root, &root.join(file)));
    if let Some(file) = file {
        // The CLI loads exactly this file.
        result.push_entry_pattern(globset::escape(&file));
    }
}

fn nested<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| value.get(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entry patterns and the packages that a config gives in a project
    /// with `files`.
    fn credits(config: &str, files: &[&str]) -> (Vec<String>, Vec<String>) {
        let project = tempfile::tempdir().expect("temp dir");
        for file in files {
            let path = project.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, "").expect("write file");
        }
        let mut result = PluginResult::default();
        apply(
            &mut result,
            config,
            &project.path().join("nest-cli.json"),
            project.path(),
        );
        let mut entries: Vec<String> = result
            .entry_patterns
            .into_iter()
            .map(|rule| rule.pattern)
            .collect();
        entries.sort();
        entries.dedup();
        let mut packages = result.referenced_dependencies;
        packages.sort();
        packages.dedup();
        (entries, packages)
    }

    #[test]
    fn each_application_of_a_monorepo_starts_from_its_entry_file() {
        let (entries, packages) = credits(
            r#"{
                "sourceRoot": "apps/web/src",
                "projects": {
                    "web": { "type": "application", "sourceRoot": "apps/web/src" },
                    "api": { "type": "application", "sourceRoot": "apps/api/src", "entryFile": "boot" },
                    "jobs": { "sourceRoot": "apps/jobs/src", "entryFile": "apps/jobs/src/run.js" },
                    "shared": { "type": "library", "sourceRoot": "libs/shared/src", "entryFile": "index" }
                }
            }"#,
            &[
                "apps/web/src/main.ts",
                "apps/api/src/boot.ts",
                "apps/api/src/main.ts",
                "apps/jobs/src/run.ts",
                "libs/shared/src/index.ts",
            ],
        );
        assert_eq!(
            entries,
            [
                "apps/api/src/boot.ts",
                "apps/jobs/src/run.ts",
                "apps/web/src/main.ts"
            ]
        );
        assert!(packages.is_empty());
    }

    #[test]
    fn a_project_builder_replaces_the_root_builder() {
        let (entries, packages) = credits(
            r#"{
                "compilerOptions": {
                    "webpack": true,
                    "webpackConfigPath": "build/api.webpack.js",
                    "plugins": ["@nestjs/swagger", { "name": "nest-plugin-x/sub" }, "./local-plugin"]
                },
                "projects": {
                    "api": { "compilerOptions": { "builder": "swc", "typeCheck": true, "plugins": ["project-plugin"] } },
                    "web": { "compilerOptions": { "builder": { "type": "rspack", "options": { "configPath": "build/web.rspack.js" } } } }
                }
            }"#,
            &[
                "build/api.webpack.js",
                "build/web.rspack.js",
                "webpack.config.js",
            ],
        );
        assert_eq!(entries, ["build/api.webpack.js", "build/web.rspack.js"]);
        assert_eq!(
            packages,
            [
                "@nestjs/swagger",
                "@rspack/core",
                "@swc/cli",
                "fork-ts-checker-webpack-plugin",
                "nest-plugin-x",
                "project-plugin",
                "ts-loader",
                "tsconfig-paths-webpack-plugin",
                "webpack",
                "webpack-node-externals"
            ]
        );
    }

    #[test]
    fn the_default_builder_credits_no_bundler_config() {
        let files = &["webpack.config.js", "rspack.config.js", "build/custom.js"];
        for config in [
            "{}",
            r#"{ "compilerOptions": { "builder": "tsc" } }"#,
            r#"{ "compilerOptions": { "webpackConfigPath": "build/custom.js" } }"#,
            r#"{ "compilerOptions": { "webpack": true "#,
        ] {
            assert_eq!(credits(config, files), (Vec::new(), Vec::new()), "{config}");
        }
        assert_eq!(
            credits(
                r#"{ "compilerOptions": { "webpack": true } }"#,
                &["webpack.config.js", "rspack.config.js"]
            )
            .0,
            ["webpack.config.js"]
        );
    }

    #[test]
    fn credits_only_the_files_that_the_selected_builder_loads() {
        let files = &[
            "boot.ts",
            "src/boot.mts",
            "src/boot.js",
            "tools/build.js",
            "tools/build.ts",
            "rspack.custom.js",
            "webpack.config.js",
        ];
        let entries = |config: &str| credits(config, files).0;
        assert_eq!(
            entries(r#"{ "entryFile": "boot", "compilerOptions": { "builder": "swc" } }"#),
            ["src/boot.js"]
        );
        // A bundler reads `src/boot.ts` only, which is not in this project.
        assert_eq!(
            entries(
                r#"{ "entryFile": "boot", "compilerOptions": { "webpack": true, "webpackConfigPath": "tools/build" } }"#
            ),
            ["tools/build.js"]
        );
        // `webpack: true` ignores the options of another builder.
        assert_eq!(
            entries(
                r#"{ "entryFile": "none", "compilerOptions": { "webpack": true, "builder": { "type": "rspack", "options": { "configPath": "rspack.custom.js" } } } }"#
            ),
            ["webpack.config.js"]
        );
    }

    #[test]
    fn an_empty_or_null_config_path_gives_the_next_value() {
        let files = &["build/custom.js", "webpack.config.js", "rspack.config.js"];
        for (options, expected) in [
            (
                r#""webpackConfigPath": "", "builder": { "type": "webpack", "options": { "configPath": "build/custom.js" } }"#,
                "build/custom.js",
            ),
            (
                r#""webpackConfigPath": null, "builder": { "type": "webpack", "options": { "configPath": "" } }"#,
                "webpack.config.js",
            ),
            (
                r#""builder": { "type": "rspack", "options": { "configPath": null } }"#,
                "rspack.config.js",
            ),
        ] {
            let config = format!(r#"{{ "compilerOptions": {{ {options} }} }}"#);
            assert_eq!(credits(&config, files).0, [expected], "{config}");
        }
    }

    #[test]
    fn credits_the_exact_file_and_an_empty_source_root() {
        assert_eq!(
            credits(
                r#"{ "sourceRoot": "", "compilerOptions": { "webpack": true, "webpackConfigPath": "tools/webpack" } }"#,
                &["main.ts", "tools/webpack.json", "tools/webpack.json.ts"]
            )
            .0,
            ["main.ts", "tools/webpack.json"]
        );
    }

    #[test]
    fn a_bundler_build_loads_the_optional_packages_of_the_cli() {
        let packages =
            |options: &str| credits(&format!(r#"{{ "compilerOptions": {{ {options} }} }}"#), &[]).1;
        assert_eq!(
            packages(r#""webpack": true"#),
            [
                "fork-ts-checker-webpack-plugin",
                "ts-loader",
                "tsconfig-paths-webpack-plugin",
                "webpack",
                "webpack-node-externals"
            ]
        );
        assert!(
            !packages(r#""webpack": true, "plugins": ["nest-plugin-x"]"#)
                .contains(&"fork-ts-checker-webpack-plugin".to_owned())
        );
        assert_eq!(
            packages(r#""builder": "rspack", "typeCheck": true"#),
            ["@rspack/core", "webpack-node-externals"]
        );
    }

    #[test]
    fn swc_loads_compiler_plugins_only_for_its_type_check() {
        let packages = |type_check: bool| {
            let config = format!(
                r#"{{ "compilerOptions": {{ "builder": "swc", "typeCheck": {type_check}, "plugins": ["nest-plugin-x"] }} }}"#
            );
            credits(&config, &[]).1
        };
        assert_eq!(packages(false), ["@swc/cli"]);
        assert_eq!(packages(true), ["@swc/cli", "nest-plugin-x"]);
    }

    #[test]
    fn a_config_that_the_cli_rejects_or_skips_gives_no_credit() {
        let files = &["src/main.ts", "app/main.ts"];
        assert!(
            credits(r#"{ "sourceRoot": "app", "entryFile": 42 }"#, files)
                .0
                .is_empty()
        );
        assert!(
            credits("{ /* note */ \"sourceRoot\": \"app\" }", files)
                .0
                .is_empty()
        );

        let project = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(project.path().join("app")).expect("create dir");
        std::fs::write(project.path().join("app/main.ts"), "").expect("write file");
        let hidden = project.path().join(".nest-cli.json");
        let entries = || {
            let mut result = PluginResult::default();
            apply(
                &mut result,
                r#"{ "sourceRoot": "app" }"#,
                &hidden,
                project.path(),
            );
            result.entry_patterns.len()
        };
        assert_eq!(entries(), 1);
        std::fs::write(project.path().join("nest-cli.json"), "{}").expect("write file");
        assert_eq!(entries(), 0);
    }
}
