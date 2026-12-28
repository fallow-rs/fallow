//! `PandaCSS` plugin.
//!
//! Detects `PandaCSS` projects (via `@pandacss/dev`) and marks the convention-based
//! `panda.config.{ts,js,mts,mjs,cts,cjs}` as always used. The `panda` CLI discovers the
//! config by filesystem convention with no import edge, so static analysis cannot
//! see it as used.
//!
//! Parses the config to collect imports as referenced dependencies so preset and
//! plugin packages (e.g. `@pandacss/preset-panda`, `@park-ui/panda-preset`) are
//! not flagged as unused.

use std::path::Path;

use oxc_ast::ast::ObjectExpression;

use super::config_modules::{read_data_config, read_named_config};
use super::config_parser::{
    ParsedConfigAst, expression_to_string, find_config_object, has_spread, object_expression,
    property_expr, property_object,
};
use super::registry::find_config_file;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["@pandacss/dev"];

const CONFIG_PATTERNS: &[&str] = &["panda.config.{ts,js,mts,mjs,cts,cjs}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@pandacss/dev",
    "@pandacss/studio",
    "@pandacss/eslint-plugin",
];

define_plugin! {
    struct PandaCssPlugin => "pandacss",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, _root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);

        let preset_strings =
            ast.shallow_strings("presets");
        for preset in &preset_strings {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(preset));
        }

        result
    }
}

const POSTCSS_PLUGIN: &str = "@pandacss/dev/postcss";
const DEFAULT_LAYERS: [&str; 5] = ["reset", "base", "tokens", "recipes", "utilities"];

enum PandaConfig {
    Discover,
    File(String),
}

/// An installed package alone does not mean that `PostCSS` runs Panda.
pub(super) fn postcss_layers(root: &Path, stylesheet: &Path) -> Option<[String; 5]> {
    // A workspace can inherit either config. A nearer PostCSS config takes
    // precedence even when it does not enable Panda.
    let mut dirs = stylesheet
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root));
    let patterns = super::postcss::PostCssPlugin.config_patterns();
    let postcss = dirs
        .clone()
        .find_map(|dir| find_config_file(patterns.iter().copied(), &[dir]))?;
    let selection = read_named_config(&postcss, root, |ast| read_data_config(ast, panda_plugin))??;
    let panda = match selection {
        PandaConfig::Discover => {
            dirs.find_map(|dir| find_config_file(CONFIG_PATTERNS.iter().copied(), &[dir]))?
        }
        PandaConfig::File(path) => postcss.parent()?.join(path),
    };
    read_named_config(&panda, root, |ast| {
        ast.read(|program| layer_names(find_config_object(program)?))
    })?
}

fn panda_plugin(ast: &ParsedConfigAst<'_, '_>) -> Option<PandaConfig> {
    if ast.truthy_bool_or_object(&["plugins", POSTCSS_PLUGIN]) {
        return ast.read(|program| {
            let config = find_config_object(program)?;
            let plugins = property_object(config, "plugins")?;
            if has_spread(config) || has_spread(plugins) {
                return None;
            }
            panda_options(property_object(plugins, POSTCSS_PLUGIN))
        });
    }
    if ast
        .require_strings("plugins")
        .iter()
        .any(|name| name == POSTCSS_PLUGIN)
    {
        return Some(PandaConfig::Discover);
    }
    ast.read_each_plugin_call("plugins", POSTCSS_PLUGIN, "default", |_, options| {
        panda_options(options)
    })?
    .into_iter()
    .next()
}

fn panda_options(options: Option<&ObjectExpression<'_>>) -> Option<PandaConfig> {
    if let Some(options) = options {
        if has_spread(options) || property_expr(options, "cwd").is_some() {
            return None;
        }
        if let Some(path) = property_expr(options, "configPath") {
            return expression_to_string(path).map(PandaConfig::File);
        }
    }
    Some(PandaConfig::Discover)
}

fn layer_names(config: &ObjectExpression<'_>) -> Option<[String; 5]> {
    if has_spread(config) {
        return None;
    }
    let mut names = DEFAULT_LAYERS.map(str::to_owned);
    if let Some(value) = property_expr(config, "layers") {
        let layers = object_expression(value)?;
        if has_spread(layers) {
            return None;
        }
        for (key, name) in DEFAULT_LAYERS.into_iter().zip(&mut names) {
            if let Some(value) = property_expr(layers, key) {
                *name = expression_to_string(value)?;
            }
        }
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_extracts_preset_imports() {
        let source = r"
            import { defineConfig } from '@pandacss/dev';
            import pandaPreset from '@pandacss/preset-panda';
            import parkPreset from '@park-ui/panda-preset';
            export default defineConfig({
                presets: [pandaPreset, parkPreset],
            });
        ";
        let plugin = PandaCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("panda.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@pandacss/dev".to_string()));
        assert!(deps.contains(&"@pandacss/preset-panda".to_string()));
        assert!(deps.contains(&"@park-ui/panda-preset".to_string()));
    }

    #[test]
    fn resolve_config_extracts_preset_string_entries() {
        let source = r"
            import { defineConfig } from '@pandacss/dev';
            export default defineConfig({
                presets: ['@pandacss/preset-panda', '@park-ui/panda-preset'],
            });
        ";
        let plugin = PandaCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("panda.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@pandacss/preset-panda".to_string()));
        assert!(deps.contains(&"@park-ui/panda-preset".to_string()));
    }
}
