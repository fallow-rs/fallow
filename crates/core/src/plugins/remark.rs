//! Remark plugin.
//!
//! Detects remark projects and marks config files as always used.
//! Parses `.remarkrc.*` (JSON, YAML, and JS/CJS/MJS) and `package.json`
//! `remarkConfig` to credit plugins (with or without the `remark-` prefix)
//! and local plugin files.

use std::path::Path;

use super::config_modules::{config_dir, read_data_config};
use super::config_parser;
use super::module_request::{is_local_module_specifier, push_local_module};
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["remark", "remark-cli"];

const CONFIG_PATTERNS: &[&str] = &[".remarkrc", ".remarkrc.{js,cjs,mjs,json,yml,yaml}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["remark", "remark-cli"];

define_plugin! {
    struct RemarkPlugin => "remark",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "remarkConfig",
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = config_dir(ast, root);
        let plugins = read_data_config(ast, |ast| {
            let mut entries = ast.shallow_strings("plugins");
            entries.extend(ast.object_keys(&["plugins"]));
            entries
        });
        for entry in plugins {
            credit_remark_plugin(&mut result, dir, &entry);
        }
        result
    },
}

/// Credit one `plugins` entry from a remark config. `unified-engine` resolves
/// a local path against the config directory and resolves a bare package name
/// with the `remark-` prefix first, then as written.
fn credit_remark_plugin(result: &mut PluginResult, dir: &Path, entry: &str) {
    let entry = entry.trim();
    if entry.is_empty() {
        return;
    }
    if is_local_module_specifier(entry) {
        push_local_module(result, dir, entry);
        return;
    }
    if !config_parser::is_package_specifier(entry) {
        return;
    }
    let pkg = crate::resolve::extract_package_name(entry);
    if let Some((scope, name)) = pkg.split_once('/') {
        if !name.starts_with("remark-") {
            result
                .referenced_dependencies
                .push(format!("{scope}/remark-{name}"));
        }
    } else if !pkg.starts_with("remark-") {
        result.referenced_dependencies.push(format!("remark-{pkg}"));
    }
    result.referenced_dependencies.push(pkg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_config_credits_prefixed_short_and_local_plugins() {
        let result = RemarkPlugin.resolve_fixture(
            Path::new("/project/.remarkrc.json"),
            r#"{"plugins":["remark-lint",["toc",{}],"./tools/rule.js"]}"#,
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"remark-lint".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"remark-toc".to_string())
        );
        assert_eq!(result.setup_files, [Path::new("/project/tools/rule.js")]);
    }

    #[test]
    fn yaml_object_plugins_credit_packages_and_local_files() {
        let result = RemarkPlugin.resolve_fixture(
            Path::new("/project/.remarkrc.yml"),
            "plugins:\n  remark-gfm: {}\n  ./tools/rule.js: {}\n",
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"remark-gfm".to_string())
        );
        assert_eq!(result.setup_files, [Path::new("/project/tools/rule.js")]);
    }
}
