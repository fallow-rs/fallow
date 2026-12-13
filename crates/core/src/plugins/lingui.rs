//! Lingui plugin.
//!
//! The Lingui CLI, the Vite plugin and the macro load the Lingui config by
//! convention, so no module imports it. `@lingui/conf` searches the package
//! directory for `lingui.config.{js,cjs,ts,mjs}`, the `lingui` key of
//! `package.json`, and `.linguirc`, `.linguirc.json`, `.linguirc.ts` and
//! `.linguirc.js`. The plugin keeps these files used and credits the package
//! imports of a script config.

use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &[
    "@lingui/cli",
    "@lingui/conf",
    "@lingui/vite-plugin",
    "@lingui/macro",
    "@lingui/babel-plugin-lingui-macro",
    "@lingui/metro-transformer",
];

const CONFIG_PATTERNS: &[&str] = &["lingui.config.{js,cjs,ts,mjs}", ".linguirc.{ts,js}"];

const ALWAYS_USED: &[&str] = &[
    "lingui.config.{js,cjs,ts,mjs}",
    ".linguirc",
    ".linguirc.{json,ts,js}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["@lingui/cli"];

const SCRIPT_CONFIG_BINARIES: &[&str] = &["lingui"];

define_plugin! {
    struct LinguiPlugin => "lingui",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    package_json_config_key: "lingui",
    script_config_binaries: SCRIPT_CONFIG_BINARIES,
    resolve_config(config_path, source, _root) {
        let mut result = PluginResult::default();
        crate::plugins::add_import_referenced_dependencies(&mut result, source, config_path);
        result
    },
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn resolve_config_credits_formatter_import() {
        let source = r#"
            import { defineConfig } from "@lingui/cli";
            import { formatter } from "@lingui/format-po";
            export default defineConfig({ locales: ["en"], format: formatter() });
        "#;
        let result =
            LinguiPlugin.resolve_config(Path::new("lingui.config.ts"), source, Path::new("/p"));

        assert!(
            result
                .referenced_dependencies
                .contains(&"@lingui/format-po".to_string()),
            "{:?}",
            result.referenced_dependencies
        );
    }
}
