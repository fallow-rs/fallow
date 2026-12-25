//! SVGR plugin.
//!
//! Detects SVGR projects and marks config files as always used. Parses
//! `.svgrrc*` and `svgr.config.*` to credit plugins.

use super::config_modules::{config_dir, credit_module, read_data_config};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &[
    "@svgr/core",
    "@svgr/cli",
    "@svgr/webpack",
    "@svgr/rollup",
    "@svgr/vite",
];

const CONFIG_PATTERNS: &[&str] = &[
    ".svgrrc",
    ".svgrrc.{js,cjs,mjs,json,yaml,yml}",
    "svgr.config.{js,cjs,mjs,ts}",
];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[
    ("svgr.config.{js,cjs,mjs,ts}", &["default"]),
    (".svgrrc.{js,cjs,mjs}", &["default"]),
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@svgr/core",
    "@svgr/cli",
    "@svgr/webpack",
    "@svgr/rollup",
    "@svgr/vite",
];

define_plugin! {
    struct SvgrPlugin => "svgr",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);
        let plugins = read_data_config(ast, |ast| ast.shallow_strings("plugins"));
        for plugin in plugins {
            credit_module(&mut result, dir, &plugin);
        }
        result
    },
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn svgr_config_credits_plugins() {
        let result = SvgrPlugin.resolve_fixture(
            Path::new("/project/svgr.config.js"),
            "module.exports = { plugins: ['@svgr/plugin-svgo', '@svgr/plugin-jsx'] };",
            Path::new("/project"),
        );
        assert_eq!(
            result.referenced_dependencies,
            ["@svgr/plugin-svgo", "@svgr/plugin-jsx"]
        );
    }

    #[test]
    fn svgrrc_yaml_credits_packages_and_local_plugins() {
        let result = SvgrPlugin.resolve_fixture(
            Path::new("/project/.svgrrc"),
            "plugins:\n  - '@svgr/plugin-svgo'\n  - ./tools/svgr-plugin.js\n",
            Path::new("/project"),
        );
        assert_eq!(result.referenced_dependencies, ["@svgr/plugin-svgo"]);
        assert_eq!(
            result.setup_files,
            [Path::new("/project/tools/svgr-plugin.js")]
        );
    }
}
