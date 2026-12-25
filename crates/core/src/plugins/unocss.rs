//! UnoCSS atomic CSS engine plugin.
//!
//! Detects UnoCSS projects and marks config files as always used.
//! Parses uno.config to extract preset and plugin dependencies.

use fallow_extract::JsText;
use oxc_ast::ast::{
    IdentifierReference, ImportDeclaration, ImportDeclarationSpecifier, Statement,
    StaticMemberExpression, TSType,
};
use oxc_ast_visit::{Visit, walk};

use super::config_parser::ParsedConfigAst;
use super::{Plugin, PluginResult};

const ENABLERS: &[&str] = &["unocss", "@unocss/"];

const CONFIG_PATTERNS: &[&str] = &[
    "uno.config.{ts,js,mjs,cjs}",
    "unocss.config.{ts,js,mjs,cjs}",
];

const ALWAYS_USED: &[&str] = &[
    "uno.config.{ts,js,mjs,cjs}",
    "unocss.config.{ts,js,mjs,cjs}",
];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "unocss",
    "@unocss/cli",
    "@unocss/postcss",
    "@unocss/vite",
    "@unocss/webpack",
    "@unocss/astro",
    "@unocss/nuxt",
    "@unocss/svelte-scoped",
    "@unocss/eslint-plugin",
    "@unocss/eslint-config",
    "@unocss/reset",
];

define_plugin! {
    struct UnoCssPlugin => "unocss",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, _root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        credit_icon_collection(&mut result, ast);
        result
    }
}

/// The package that holds every Iconify icon set.
pub(super) const ICON_COLLECTION_PACKAGE: &str = "@iconify/json";

const ICON_PRESET_PACKAGE: &str = "@unocss/preset-icons";

/// Credit `@iconify/json` when a config uses `presetIcons`. The preset loads an
/// icon set by name, from `@iconify-json/<set>` first and from `@iconify/json`
/// next, so no import names the package. A Vite, Astro or Nuxt config can hold
/// the UnoCSS options in place of `uno.config`.
pub(super) fn credit_icon_collection(result: &mut PluginResult, ast: &ParsedConfigAst<'_, '_>) {
    let uses_preset = ast
        .read(|program| {
            let mut uses = IconPresetUse::default();
            for statement in &program.body {
                if let Statement::ImportDeclaration(declaration) = statement {
                    uses.record_import_names(declaration);
                }
            }
            uses.visit_program(program);
            Some(uses.found)
        })
        .unwrap_or_default();
    if uses_preset {
        result
            .referenced_dependencies
            .push(ICON_COLLECTION_PACKAGE.to_string());
    }
}

const ICON_PRESET: &str = "presetIcons";

/// Finds a reference to the icon preset: `presetIcons`, also as a member such
/// as `unocss.presetIcons`, or the local name of an import of the preset.
#[derive(Default)]
struct IconPresetUse {
    import_names: Vec<String>,
    found: bool,
}

impl IconPresetUse {
    fn record_import_names(&mut self, declaration: &ImportDeclaration<'_>) {
        let source = declaration.source.value.text();
        let is_preset_package = source == ICON_PRESET_PACKAGE;
        if !is_preset_package && source != "unocss" {
            return;
        }
        for specifier in declaration.specifiers.iter().flatten() {
            let imports_preset = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    let name = named.imported.name();
                    name == ICON_PRESET || (is_preset_package && name == "default")
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => is_preset_package,
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => false,
            };
            if imports_preset {
                self.import_names.push(specifier.name().to_string());
            }
        }
    }
}

impl<'a> Visit<'a> for IconPresetUse {
    fn visit_ts_type(&mut self, _ty: &TSType<'a>) {}

    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        let name = identifier.name.as_str();
        self.found |= name == ICON_PRESET || self.import_names.iter().any(|local| local == name);
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        self.found |= member.property.name == ICON_PRESET;
        walk::walk_static_member_expression(self, member);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_extracts_preset_imports() {
        let source = r"
            import { defineConfig, presetUno, presetAttributify } from 'unocss';
            import presetIcons from '@unocss/preset-icons';
            export default defineConfig({
                presets: [presetUno(), presetAttributify(), presetIcons()],
            });
        ";
        let plugin = UnoCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("uno.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"unocss".to_string()));
        assert!(deps.contains(&"@unocss/preset-icons".to_string()));
        assert!(deps.contains(&"@iconify/json".to_string()));
    }

    #[test]
    fn only_the_icon_preset_credits_the_icon_collection() {
        let credits = |source: &str| {
            UnoCssPlugin
                .resolve_fixture(
                    std::path::Path::new("uno.config.ts"),
                    source,
                    std::path::Path::new("/project"),
                )
                .referenced_dependencies
                .contains(&"@iconify/json".to_string())
        };
        for source in [
            "export default defineConfig({ presets: [presetIcons()] });",
            "import { presetIcons as icons } from 'unocss';
             export default { presets: [icons()] };",
            "import * as uno from 'unocss';
             export default { presets: [uno.presetIcons()] };",
            "const { presetIcons } = require('unocss');
             module.exports = { presets: [presetIcons()] };",
        ] {
            assert!(credits(source), "{source}");
        }
        for source in [
            "import { presetWind3 } from 'unocss';
             export default { presets: [presetWind3()] };",
            "import { type presetIcons, presetIcons as icons } from 'unocss';
             export default { presets: [] };",
        ] {
            assert!(!credits(source), "{source}");
        }
    }

    #[test]
    fn resolve_config_extracts_transformer_imports() {
        let source = r"
            import { defineConfig } from 'unocss';
            import transformerDirectives from '@unocss/transformer-directives';
            import transformerVariantGroup from '@unocss/transformer-variant-group';
            export default defineConfig({
                transformers: [transformerDirectives(), transformerVariantGroup()],
            });
        ";
        let plugin = UnoCssPlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("uno.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"@unocss/transformer-directives".to_string()));
        assert!(deps.contains(&"@unocss/transformer-variant-group".to_string()));
    }
}
