//! Lunaria plugin.
//!
//! `lunaria build` loads `lunaria.config.*` from the working directory, or the
//! file that `--config` names. No module needs to import the config. The
//! command copies the text of each `dashboard.customCss` file into the
//! translation dashboard.

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["@lunariajs/core"];

const CONFIG_PATTERNS: &[&str] = &["lunaria.config.{mjs,js,ts,mts,cjs,cts}"];

const SCRIPT_CONFIG_BINARIES: &[&str] = &["lunaria"];

define_plugin! {
    struct LunariaPlugin => "lunaria",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: ENABLERS,
    script_config_binaries: SCRIPT_CONFIG_BINARIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        crate::plugins::add_import_referenced_dependencies(&mut result, ast);
        for file in ast.string_array(&["dashboard", "customCss"]) {
            // Lunaria resolves the path from its working directory: the
            // directory of the config, or the package directory for a script
            // that passes `--config`.
            for base in [ast.path, &root.join("package.json")] {
                if let Some(path) = config_parser::normalize_config_path(&file, base, root)
                    && !result.always_used_files.contains(&path)
                {
                    result.always_used_files.push(path);
                }
            }
        }
        result
    },
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn custom_css_starts_at_the_working_directory() {
        let source = "export default { dashboard: { customCss: ['./lunaria/a.css'] } };";
        let used = |config: &str| {
            let root = Path::new("/project");
            LunariaPlugin
                .resolve_fixture(&root.join(config), source, root)
                .always_used_files
        };
        assert_eq!(used("lunaria.config.ts"), ["lunaria/a.css"]);
        assert_eq!(
            used("i18n/dashboard.ts"),
            ["i18n/lunaria/a.css", "lunaria/a.css"]
        );
    }
}
