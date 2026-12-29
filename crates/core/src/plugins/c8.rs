//! c8 plugin.
//!
//! Detects c8 (V8 coverage) projects and marks config files as always used.
//! Credits the shared config in `extends` and the packages in `reporter`.

use super::config_modules::{config_dir, credit_module, named_modules};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["c8"];

/// The config files in the order in which c8 looks for them. c8 reads only
/// the first one that a directory has.
const CONFIG_FILES: &[&str] = &[".c8rc", ".c8rc.json", ".nycrc", ".nycrc.json"];

const TOOLING_DEPENDENCIES: &[&str] = &["c8"];

/// The reporters of `istanbul-reports`. c8 loads any other name as a package.
const BUILTIN_REPORTERS: &[&str] = &[
    "clover",
    "cobertura",
    "html",
    "html-spa",
    "json",
    "json-summary",
    "lcov",
    "lcovonly",
    "none",
    "teamcity",
    "text",
    "text-lcov",
    "text-summary",
];

define_plugin! {
    struct C8Plugin => "c8",
    enablers: ENABLERS,
    config_patterns: CONFIG_FILES,
    always_used: CONFIG_FILES,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "c8",
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        let dir = config_dir(ast, root);
        // c8 also reads the `c8` key of the manifest when a config file exists.
        let is_shadowed = CONFIG_FILES
            .iter()
            .position(|name| ast.path.ends_with(name))
            .is_some_and(|rank| {
                CONFIG_FILES[..rank]
                    .iter()
                    .any(|name| crate::discover::project_read::is_probed_file_if_cached(&dir.join(name)))
            });
        if is_shadowed {
            return result;
        }
        // c8 reads each config as JSON. The shared reader also accepts YAML.
        if !ast.source.trim_start().starts_with('{') {
            return result;
        }
        for name in named_modules(ast, &["extends"]) {
            credit_module(&mut result, dir, &name);
        }
        for name in named_modules(ast, &["reporter"]) {
            // c8 does not load a relative reporter from the project.
            if !BUILTIN_REPORTERS.contains(&name.as_str()) && !name.starts_with('.') {
                credit_module(&mut result, dir, &name);
            }
        }
        result
    }
}
