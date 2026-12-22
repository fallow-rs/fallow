//! Nitro plugin.
//!
//! Detects Nitro server engine projects. Credits the config files, the server
//! entry, the scan directories below `serverDir` and `scanDirs`, and the
//! modules that `nitro.config.*` names. The rules follow `nitro` 3 (`loadOptions`
//! and `scanHandlers`). The defaults for a config without `serverDir` also cover
//! `nitropack` 2, which scans the package root.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;

use crate::discover::project_read;

use super::config_parser::{self, ParsedConfigAst};
use super::registry::EmptyEntryPatterns;
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["nitropack", "nitro"];

/// The module extensions that Nitro scans for, as a brace group.
macro_rules! scan_extensions {
    () => {
        "{js,mjs,cjs,ts,mts,cts,tsx,jsx}"
    };
}

/// The files that Nitro 3 never loads from a scan directory.
const SCAN_IGNORE: &[&str] = &[
    concat!("**/*.{test,spec}.", scan_extensions!()),
    "**/*.d.{ts,mts,cts}",
];

/// The extensions of a detected server entry, in the order that Nitro tries
/// them. Nitro tries `server.<ext>` and then `server.node.<ext>` for each one.
const SERVER_ENTRY_EXTENSIONS: &[&str] = &["ts", "js", "mts", "mjs", "tsx", "jsx"];

/// The scan directories when no config sets `serverDir`. `nitropack` 2 also
/// loads test files from them, so these patterns exclude nothing.
const ENTRY_PATTERNS: &[&str] = &[
    concat!("server/**/*.", scan_extensions!()),
    concat!("routes/**/*.", scan_extensions!()),
    concat!("api/**/*.", scan_extensions!()),
    concat!("middleware/**/*.", scan_extensions!()),
];

const CONFIG_PATTERNS: &[&str] = &[
    "nitro.config.{js,ts,mjs,cjs,mts,cts}",
    "nitro.config.{json,jsonc}",
];

// Nitro loads both module and data configs through c12, which reads only the
// first of these files that exists.
pub(super) const CONFIG_FILES: &[&str] = &[
    "nitro.config.js",
    "nitro.config.ts",
    "nitro.config.mjs",
    "nitro.config.cjs",
    "nitro.config.mts",
    "nitro.config.cts",
    "nitro.config.json",
    "nitro.config.jsonc",
    "nitro.config.json5",
    "nitro.config.yaml",
    "nitro.config.yml",
    "nitro.config.toml",
];

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] =
    &[("nitro.config.{js,ts,mjs,cjs,mts,cts}", &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = ENABLERS;

pub struct NitroPlugin;

impl Plugin for NitroPlugin {
    fn name(&self) -> &'static str {
        "nitro"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn config_file_exports(&self) -> &'static [(&'static str, &'static [&'static str])] {
        CONFIG_FILE_EXPORTS
    }

    fn always_used(&self) -> &'static [&'static str] {
        CONFIG_FILES
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    /// Nitro reads the config of the directory that it runs in. The root run
    /// also reads the config of a nested app, so each path resolves against the
    /// config directory, and only a config at `root` replaces the defaults.
    fn resolve_config(&self, ast: &ParsedConfigAst<'_, '_>, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let Some(app_dir) = ast
            .path
            .parent()
            .and_then(|dir| dir_below_root(dir, root))
            .filter(|_| is_active_config(ast.path))
        else {
            return result;
        };

        result.accumulate_config_entry_patterns = true;
        for module in configured_modules(ast) {
            push_module_entry(&mut result, &module, ast.path, root);
        }

        let server_dir = ServerDir::read(ast, root);
        let server_entry = ServerEntry::read(ast);
        let scan_names = ScanNames::read(ast);
        for dir in ast.string_array(&["scanDirs"]) {
            if let Some(dir) = config_dir_value(Path::new(&dir), ast.path, root) {
                result.entry_patterns.extend(scan_names.rules(&dir));
            }
        }

        if server_dir != ServerDir::Unset || server_entry != ServerEntry::Detect {
            let is_root_config = app_dir.is_empty();
            if is_root_config {
                result.replace_entry_patterns = true;
                result.empty_entry_patterns = EmptyEntryPatterns::RemoveDefaults;
            }
            match &server_dir {
                ServerDir::Unset if is_root_config => {
                    result.entry_patterns.extend(default_scan_rules());
                }
                ServerDir::Unset | ServerDir::NotInPackage => {}
                ServerDir::Path(dir) => result.entry_patterns.extend(scan_names.rules(dir)),
            }
            match server_entry {
                ServerEntry::Disabled => {}
                ServerEntry::Handler(handler) => {
                    push_module_entry(&mut result, &handler, ast.path, root);
                }
                ServerEntry::Detect => {
                    let configured = match &server_dir {
                        ServerDir::Path(dir) => Some(dir.as_str()),
                        ServerDir::Unset | ServerDir::NotInPackage => None,
                    };
                    result.entry_patterns.extend(
                        detect_server_entry(root, configured, &app_dir)
                            .map(|entry| PathRule::new(globset::escape(&entry))),
                    );
                }
            }
        }

        for rule in &mut result.entry_patterns {
            rule.package_relative = true;
        }
        result
    }

    /// Nitro compiles production builds into a self-contained `.output`
    /// directory by bundling code and tracing external runtime packages.
    ///
    /// Without a config, Nitro 3 looks for the server entry in the package
    /// root. `nitropack` 2 has no server entry.
    fn resolve_package_json(&self, pkg: &PackageJson, root: &Path) -> PluginResult {
        let mut result = PluginResult::default();
        let deps = pkg.all_dependency_names();
        let is_nitropack_only =
            deps.iter().any(|dep| dep == "nitropack") && !deps.iter().any(|dep| dep == "nitro");
        let server_entry = (!is_nitropack_only)
            .then(|| detect_server_entry(root, None, ""))
            .flatten();
        result.set_production_output_bundling(super::production_output::nitro_package_bundling(
            root,
            server_entry.is_some(),
        ));
        result
            .entry_patterns
            .extend(server_entry.map(|entry| PathRule {
                package_relative: true,
                ..PathRule::new(entry)
            }));
        result
    }
}

/// The `serverDir` option, relative to the package root.
#[derive(Debug, PartialEq, Eq)]
enum ServerDir {
    /// The config does not set the option, or the value is not static.
    Unset,
    /// `false`, or a directory outside the package. No file of the package is
    /// in it.
    NotInPackage,
    /// Empty for the package root.
    Path(String),
}

impl ServerDir {
    fn read(ast: &ParsedConfigAst<'_, '_>, root: &Path) -> Self {
        let raw = match ast.boolean(&["serverDir"]) {
            Some(false) => return Self::NotInPackage,
            Some(true) => PathBuf::from("server"),
            None => match ast.path(&["serverDir"]) {
                Some(raw) => raw,
                None => return Self::Unset,
            },
        };
        config_dir_value(&raw, ast.path, root).map_or(Self::NotInPackage, Self::Path)
    }
}

/// The `serverEntry` option.
#[derive(Debug, PartialEq, Eq)]
enum ServerEntry {
    /// Nitro looks for a `server` module.
    Detect,
    Disabled,
    Handler(PathBuf),
}

impl ServerEntry {
    fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        if ast.boolean(&["serverEntry"]) == Some(false) {
            return Self::Disabled;
        }
        ast.path(&["serverEntry"])
            .or_else(|| ast.path(&["serverEntry", "handler"]))
            .filter(|handler| !handler.as_os_str().is_empty())
            .map_or(Self::Detect, Self::Handler)
    }
}

/// The names of the directories that Nitro scans recursively below each scan
/// directory.
struct ScanNames(Vec<String>);

impl ScanNames {
    fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        let configured = |key: &str, default: &str| {
            ast.string(&[key])
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        let mut names = vec![
            configured("apiDir", "api"),
            configured("routesDir", "routes"),
            "middleware".to_owned(),
            "plugins".to_owned(),
        ];
        if ast.boolean(&["experimental", "tasks"]) == Some(true) {
            names.push("tasks".to_owned());
        }
        Self(names)
    }

    /// The rules for one scan directory, which is relative to the package root.
    /// Nitro loads a module only from `modules/<name>.<ext>` and
    /// `modules/<name>/index.<ext>`.
    fn rules(&self, scan_dir: &str) -> Vec<PathRule> {
        let below = |name: &str, glob: &str| {
            let dir = config_parser::lexical_normalize(&Path::new(scan_dir).join(name));
            let dir = globset::escape(&config_parser::path_to_config_string(&dir));
            join_relative(&dir, glob)
        };
        self.0
            .iter()
            .map(|name| below(name, concat!("**/*.", scan_extensions!())))
            .chain([
                below("modules", concat!("*.", scan_extensions!())),
                below("modules", concat!("*/index.", scan_extensions!())),
            ])
            .map(|pattern| PathRule::new(pattern).with_excluded_globs(SCAN_IGNORE.iter().copied()))
            .collect()
    }
}

/// The static defaults, for a config that changes only the server entry.
fn default_scan_rules() -> impl Iterator<Item = PathRule> {
    ENTRY_PATTERNS.iter().map(|pattern| PathRule {
        default_name: Some((*pattern).to_owned()),
        ..PathRule::new(*pattern)
    })
}

/// The server entry that Nitro detects, relative to `root`. Nitro looks in
/// `server_dir` before `app_dir`, the directory that it runs in. Both are
/// relative to `root`.
fn detect_server_entry(root: &Path, server_dir: Option<&str>, app_dir: &str) -> Option<String> {
    server_dir
        .into_iter()
        .chain([app_dir])
        .flat_map(|dir| {
            SERVER_ENTRY_EXTENSIONS.iter().flat_map(move |ext| {
                [format!("server.{ext}"), format!("server.node.{ext}")]
                    .map(|name| join_relative(dir, &name))
            })
        })
        .find(|entry| project_read::is_probed_file(&root.join(entry)))
}

/// The modules that a config names by path. A `modules` value without a leading
/// `.` or `/` can name a package, so it is not a path.
fn configured_modules(ast: &ParsedConfigAst<'_, '_>) -> Vec<PathBuf> {
    let mut modules = ast.array_object_strings(&["handlers"], "handler");
    modules.extend(ast.array_object_strings(&["devHandlers"], "handler"));
    modules.extend(ast.string_array(&["plugins"]));
    modules.extend(ast.string_or_array(&["errorHandler"]));
    modules.extend(ast.string_or_array(&["routes"]));
    modules.extend(ast.object_nested_strings(&["routes"], &["handler"]));
    modules.extend(ast.object_nested_strings(&["tasks"], &["handler"]));
    modules.extend(ast.string(&["renderer", "handler"]));
    modules.extend(
        ast.string_array(&["modules"])
            .into_iter()
            .filter(|module| module.starts_with(['.', '/'])),
    );
    modules.into_iter().map(PathBuf::from).collect()
}

fn push_module_entry(result: &mut PluginResult, module: &Path, config_path: &Path, root: &Path) {
    if let Some(path) = config_parser::normalize_filesystem_config_path(module, config_path, root) {
        result.push_entry_path(globset::escape(&path));
    }
}

/// Whether c12 reads this config: no config file with a higher priority exists
/// in the same directory.
fn is_active_config(config_path: &Path) -> bool {
    let own_name = config_path.file_name();
    !CONFIG_FILES
        .iter()
        .take_while(|name| Some(std::ffi::OsStr::new(name)) != own_name)
        .any(|name| project_read::is_probed_file(&config_path.with_file_name(name)))
}

/// A directory option of the config, relative to `root`: empty for `root`
/// itself, `None` for a directory outside it. Nitro reads a leading `/` as a
/// filesystem path and an empty value as the config directory.
fn config_dir_value(raw: &Path, config_path: &Path, root: &Path) -> Option<String> {
    config_parser::normalize_filesystem_config_path(raw, config_path, root).or_else(|| {
        let dir = config_path
            .parent()?
            .join(config_parser::path_from_config_string(
                &config_parser::path_to_config_string(raw),
            ));
        dir_below_root(&dir, root)
    })
}

/// `dir` relative to `root`, or `None` when it is outside `root`.
fn dir_below_root(dir: &Path, root: &Path) -> Option<String> {
    config_parser::lexical_normalize(dir)
        .strip_prefix(root)
        .ok()
        .map(config_parser::path_to_config_string)
}

fn join_relative(dir: &str, path: &str) -> String {
    if dir.is_empty() {
        path.to_owned()
    } else {
        format!("{dir}/{path}")
    }
}

#[cfg(test)]
#[path = "nitro_tests.rs"]
mod tests;
