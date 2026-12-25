//! dependency-cruiser plugin.
//!
//! Detects dependency-cruiser projects and marks config files as always used.
//! Credits the base configs in `extends`, and the webpack and Babel configs that
//! `options` names.

use super::config_modules::{
    config_dir, credit_module, named_modules, package_dir, read_data_config,
};
use super::module_request::push_local_module;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["dependency-cruiser"];

const CONFIG_PATTERNS: &[&str] = &[
    ".dependency-cruiser.json",
    ".dependency-cruiser.{js,cjs,mjs,ts,mts,cts}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["dependency-cruiser"];

define_plugin! {
    struct DependencyCruiserPlugin => "dependency-cruiser",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        for name in named_modules(ast, &["extends"]) {
            credit_module(&mut result, config_dir(ast, root), &name);
        }
        // The tool resolves these files from the working directory.
        let files: Vec<String> = read_data_config(ast, |ast| {
            ["webpackConfig", "babelConfig"]
                .iter()
                .filter_map(|key| ast.string(&["options", key, "fileName"]))
                .collect()
        });
        for file in files {
            push_local_module(&mut result, package_dir(ast, root), &file);
        }
        result
    }
}
