//! Markdoc plugin for Astro.
//!
//! `@astrojs/markdoc` loads `markdoc.config.*` from the project root. The
//! `component(path, namedExport)` helper names the component that renders a
//! tag or a node. The integration writes the import of that component into the
//! compiled `.mdoc` page, so no source file imports it.

use std::path::Path;

use super::alias_replacement::resolve_tsconfig_target;
use super::{Plugin, PluginResult, UsedExportRule, config_parser};

const ENABLERS: &[&str] = &["@astrojs/markdoc"];

const CONFIG_PATTERNS: &[&str] = &["markdoc.config.{js,mjs,mts,ts}"];

const CONFIG_PACKAGE: &str = "@astrojs/markdoc/config";
const COMPONENT_HELPER: &str = "component";

define_plugin! {
    struct MarkdocPlugin => "markdoc",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        crate::plugins::add_import_referenced_dependencies(&mut result, ast);
        let components =
            ast.read_each_imported_call(CONFIG_PACKAGE, COMPONENT_HELPER, |arguments| {
                let string = |index: usize| {
                    config_parser::expression_to_string(arguments.get(index)?.as_expression()?)
                };
                Some((string(0)?, string(1)))
            });
        for (path, export) in components {
            credit_component(
                &mut result,
                &path,
                export.as_deref().unwrap_or("default"),
                ast.path,
                root,
            );
        }
        result
    },
}

/// Credit the component that one `component(path, export)` call names. A
/// relative path starts at the project root, which holds the config. Another
/// path is an import specifier: a package or a `paths` alias of the tsconfig.
fn credit_component(
    result: &mut PluginResult,
    path: &str,
    export: &str,
    config_path: &Path,
    root: &Path,
) {
    let file = if path.starts_with(['.', '/']) {
        config_parser::normalize_filesystem_config_path(path, config_path, root)
    } else {
        resolve_tsconfig_target(path, config_path, root).and_then(|target| {
            config_parser::normalize_filesystem_config_path(target, config_path, root)
        })
    };
    if let Some(file) = file {
        let pattern = globset::escape(&file);
        result.always_used_files.push(pattern.clone());
        result
            .used_exports
            .push(UsedExportRule::new(pattern, [export]));
    } else if config_parser::is_package_specifier(path) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_calls_credit_files_exports_and_packages() {
        let root = Path::new("/project");
        let result = MarkdocPlugin.resolve_fixture(
            &root.join("markdoc.config.mjs"),
            "import { component as part, defineMarkdocConfig } from '@astrojs/markdoc/config';
            import { component } from './local.mjs';
            export default defineMarkdocConfig({
                tags: {
                    aside: { render: part('./src/Aside.astro') },
                    chart: { render: part('./src/charts.ts', 'Chart') },
                    card: { render: part('@acme/ui/components', 'Card') },
                    other: { render: component('./src/Other.astro') },
                },
            });",
            root,
        );
        assert_eq!(
            result.always_used_files,
            ["src/Aside.astro", "src/charts.ts"]
        );
        let exports: Vec<_> = result
            .used_exports
            .iter()
            .map(|rule| (rule.path.pattern.as_str(), rule.exports.join(",")))
            .collect();
        assert_eq!(
            exports,
            [
                ("src/Aside.astro", "default".to_owned()),
                ("src/charts.ts", "Chart".to_owned())
            ]
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@acme/ui".to_owned())
        );
    }
}
