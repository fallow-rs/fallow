//! The request handler of an Astro app.
//!
//! The build of Astro 7 imports the default export of `fetch.*` in the source
//! directory. `fetchFile` names another file, and `null` turns the import off.
//! Astro 6 has the same feature behind `experimental.advancedRouting`, with
//! `app.*` as the default file. Earlier versions have no request handler.

use std::path::Path;

use oxc_ast::ast::Expression;

use super::super::config_parser::{self, ParsedConfigAst};
use super::super::package_major::package_major;
use super::super::{PathRule, PluginResult, UsedExportRule};

const ADVANCED_ROUTING: &[&str] = &["experimental", "advancedRouting"];

/// Credit the default request handler of an app without a config file.
pub(super) fn credit_default(result: &mut PluginResult, root: &Path) {
    if package_major("astro", root, root).is_none_or(|major| major >= 7) {
        push_handler(result, "src", "fetch", root);
    }
}

/// Credit the request handler that the config selects in the directory `src`,
/// which is relative to `root`.
pub(super) fn credit(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    src: &str,
    root: &Path,
) {
    let app_dir = ast.path.parent().unwrap_or(root);
    let (option, default): (&[&str], &str) = match package_major("astro", app_dir, root) {
        Some(..=5) => return,
        Some(6) if !ast.truthy_bool_or_object(ADVANCED_ROUTING) => return,
        Some(6) => (&["experimental", "advancedRouting", "fetchFile"], "app"),
        _ => (&["fetchFile"], "fetch"),
    };
    if is_null(ast, option) {
        return;
    }
    let mut names = ast.option_paths(option);
    if names.is_empty() {
        names.push(None);
    }
    for name in names {
        push_handler(result, src, name.as_deref().unwrap_or(default), root);
    }
}

fn is_null(ast: &ParsedConfigAst<'_, '_>, option: &[&str]) -> bool {
    ast.read(|program| {
        let config = config_parser::find_config_object(program)?;
        let value = config_parser::get_nested_expression(config, option)?;
        Some(matches!(value, Expression::NullLiteral(_)))
    })
    .unwrap_or(false)
}

fn push_handler(result: &mut PluginResult, src: &str, name: &str, root: &Path) {
    let file = config_parser::lexical_normalize(&root.join(src).join(name));
    let path = match file.strip_prefix(root) {
        Ok(path) => config_parser::path_to_config_string(path),
        Err(_) => match config_parser::parent_relative_path(&file, root) {
            Some(path) => path,
            None => return,
        },
    };
    let path = globset::escape(&path);
    let patterns = if [".js", ".ts", ".mjs", ".mts"]
        .iter()
        .any(|extension| name.ends_with(extension))
    {
        vec![path]
    } else {
        vec![
            format!("{path}.{{js,ts,mjs,mts}}"),
            format!("{path}/index.{{js,ts,mjs,mts}}"),
        ]
    };
    for pattern in patterns {
        let mut entry = PathRule::new(pattern.clone());
        entry.parent_relative = pattern.starts_with("../");
        entry.package_relative = !entry.parent_relative;
        let mut exports = UsedExportRule::new(pattern, ["default"]);
        exports.path = entry.clone();
        result.entry_patterns.push(entry);
        result.used_exports.push(exports);
    }
}
