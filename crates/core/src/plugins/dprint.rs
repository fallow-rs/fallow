//! dprint formatter plugin.
//!
//! Marks the dprint config files as used, and credits the packages that their
//! `plugins` and `extends` entries load from `node_modules`.

use std::path::Path;

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["dprint", "@dprint/"];

const CONFIG_PATTERNS: &[&str] = &["dprint.{json,jsonc}", ".dprint.{json,jsonc}"];

const TOOLING_DEPENDENCIES: &[&str] = &["dprint"];

define_plugin! {
    struct DprintPlugin => "dprint",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, _root) {
        let mut result = PluginResult::default();
        for key in ["plugins", "extends"] {
            let entries = ast.string_or_array(&[key]);
            result
                .referenced_dependencies
                .extend(entries.iter().filter_map(|entry| installed_package(entry)));
        }
        result
    }
}

/// The package that dprint reads from `node_modules` for a config entry.
///
/// An `npm:` entry with a version is a download from the registry, and so is a
/// URL. Neither uses the installed package.
fn installed_package(entry: &str) -> Option<String> {
    let Some(specifier) = entry.strip_prefix("npm:") else {
        if entry.contains("://") {
            return None;
        }
        return crate::resolve::extract_package_name_from_node_modules_path(Path::new(entry));
    };
    let package = crate::resolve::extract_package_name(specifier);
    let name = package.strip_prefix('@').unwrap_or(&package);
    (!name.is_empty() && !name.contains('@')).then_some(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_credits_the_packages_that_dprint_reads_from_node_modules() {
        let source = r#"{
            // comment
            "extends": "npm:shared-dprint-config",
            "plugins": [
                "./node_modules/@dprint/typescript/plugin.wasm",
                "node_modules/dprint-plugin-yaml/plugin.wasm",
                "npm:@dprint/json",
                "npm:@dprint/example/json/plugin.wasm",
                "npm:@dprint/markdown@0.19.0",
                "npm:dprint-plugin-toml@0.7.0/plugin.json@abc",
                "https://plugins.dprint.dev/node_modules/dockerfile-0.3.2.wasm",
                "./tools/plugin.wasm",
            ],
        }"#;
        let result =
            DprintPlugin.resolve_fixture(Path::new("dprint.jsonc"), source, Path::new("/project"));

        assert_eq!(
            result.referenced_dependencies,
            [
                "@dprint/typescript",
                "dprint-plugin-yaml",
                "@dprint/json",
                "@dprint/example",
                "shared-dprint-config",
            ]
        );
    }
}
