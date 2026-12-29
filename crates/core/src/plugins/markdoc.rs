//! Markdoc plugin for Astro.
//!
//! `@astrojs/markdoc` loads `markdoc.config.*` from the project root. The
//! `component(path, namedExport)` helper names the component that renders a
//! tag or a node. The integration writes the import of that component into the
//! compiled `.mdoc` page, so no source file imports it.

use std::path::{Path, PathBuf};

use oxc_ast::ast::Argument;

use super::alias_replacement::resolve_tsconfig_target;
use super::{Plugin, PluginResult, UsedExportRule, config_parser};
use crate::discover::project_read;

const ENABLERS: &[&str] = &["@astrojs/markdoc"];

const CONFIG_PATTERNS: &[&str] = &["markdoc.config.{js,mjs,mts,ts}"];

const CONFIG_PACKAGE: &str = "@astrojs/markdoc/config";
const COMPONENT_HELPER: &str = "component";

/// The extensions that Vite adds to an import path, in order.
const MODULE_EXTENSIONS: &[&str] = &["mjs", "js", "mts", "ts", "jsx", "tsx"];

define_plugin! {
    struct MarkdocPlugin => "markdoc",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    config_base: super::registry::ConfigBase::WorkingDirectory,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        // Astro loads the config only from its root, which is the package root.
        if ast.path.parent() != Some(root) {
            return result;
        }
        crate::plugins::add_import_referenced_dependencies(&mut result, ast);
        let components =
            ast.read_each_imported_call(CONFIG_PACKAGE, COMPONENT_HELPER, |arguments| {
                let path =
                    config_parser::expression_to_string(arguments.first()?.as_expression()?)?;
                Some((path, export_name(arguments.get(1))))
            });
        for (path, export) in components {
            credit_component(&mut result, &path, &export, ast.path, root);
        }
        result
    },
}

/// The export that the `namedExport` argument selects, or `*` when the value of
/// the argument is not known.
fn export_name(argument: Option<&Argument<'_>>) -> String {
    let Some(argument) = argument else {
        return "default".to_owned();
    };
    argument
        .as_expression()
        .and_then(|value| config_parser::expression_to_string(value.get_inner_expression()))
        .unwrap_or_else(|| "*".to_owned())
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
        let directory = config_path.parent().unwrap_or(root);
        Some(module_file(config_parser::lexical_normalize(
            &directory.join(path),
        )))
    } else {
        resolve_tsconfig_target(path, config_path, root)
    };
    if let Some(file) = file {
        let relative = file.strip_prefix(root).map_or_else(
            |_| config_parser::parent_relative_path(&file, root),
            |path| Some(config_parser::path_to_config_string(path)),
        );
        if let Some(relative) = relative {
            let mut rule = UsedExportRule::new(globset::escape(&relative), [export]);
            rule.path.parent_relative = relative.starts_with("../");
            rule.path.package_relative = !rule.path.parent_relative;
            result.used_exports.push(rule);
        }
        result.setup_files.push(file);
    } else if config_parser::is_package_specifier(path) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(path));
    }
}

/// The file that an import of `path` loads. Vite adds an extension or
/// `/index` to a path that names no file.
pub(super) fn module_file(path: PathBuf) -> PathBuf {
    if project_read::is_probed_file(&path) {
        return path;
    }
    let mut extended = path.clone().into_os_string();
    extended.push(".");
    [extended, path.join("index.").into_os_string()]
        .iter()
        .flat_map(|stem| {
            MODULE_EXTENSIONS.iter().map(move |extension| {
                let mut file = stem.clone();
                file.push(extension);
                PathBuf::from(file)
            })
        })
        .find(|file| project_read::is_probed_file(file))
        .unwrap_or(path)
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
                    any: { render: part('../shared/any.ts', name) },
                    card: { render: part('@acme/ui/components', 'Card') },
                    other: { render: component('./src/Other.astro') },
                },
            });",
            root,
        );
        assert_eq!(
            result.setup_files,
            [
                "/project/src/Aside.astro",
                "/project/src/charts.ts",
                "/shared/any.ts"
            ]
            .map(PathBuf::from)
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
                ("src/charts.ts", "Chart".to_owned()),
                ("../shared/any.ts", "*".to_owned())
            ]
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@acme/ui".to_owned())
        );
    }
}
