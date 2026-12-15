//! Targets of the Next.js `turbopack.resolveAlias` option.
//!
//! Turbopack replaces every import of an aliased module with the target,
//! also an import inside a dependency. A local target file can therefore have
//! no importer in the project, and it stands in for the whole module that it
//! replaces. Each local target file is an entry point, and all of its exports
//! are used. A package target is a used dependency.

use std::path::Path;

use super::alias_replacement::is_bare_package_specifier;
use super::module_request::has_source_extension;
use super::{PluginResult, config_parser};

/// The config paths of the option. Next.js 13 to 15 read it from
/// `experimental.turbo`.
const RESOLVE_ALIAS_PATHS: &[&[&str]] = &[
    &["turbopack", "resolveAlias"],
    &["experimental", "turbo", "resolveAlias"],
];

/// The extensions that Turbopack tries, in order, for a target without an
/// extension (the default `turbopack.resolveExtensions`).
const RESOLVE_EXTENSIONS: &[&str] = &["tsx", "ts", "jsx", "js", "mjs"];

/// Add the targets of each `resolveAlias` entry of a `next.config.*` file.
///
/// A target is a string, an array of fallback strings, or an object that
/// maps a condition such as `browser` to a string or an array. Next.js
/// compiles a browser bundle and a server bundle, so the plugin reads the
/// target of every condition.
pub(super) fn apply(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    for alias_path in RESOLVE_ALIAS_PATHS {
        for (find, target, _is_bare) in ast.aliases_kinded(alias_path) {
            add_target(result, Some(&find), &target, ast.path, root);
        }
        for target in ast.object_nested_alias_targets(alias_path) {
            add_target(result, None, &target, ast.path, root);
        }
    }
}

fn add_target(
    result: &mut PluginResult,
    find: Option<&str>,
    target: &str,
    config_path: &Path,
    root: &Path,
) {
    if is_bare_package_specifier(target) {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(target));
        return;
    }
    // A wildcard alias maps a pattern, not one file.
    if target.contains('*') {
        return;
    }
    // Turbopack reads a leading `/` as relative to the project directory, not
    // as a filesystem path.
    let relative = target
        .strip_prefix('/')
        .map_or_else(|| target.to_owned(), |rest| format!("./{rest}"));
    let Some(normalized) = config_parser::normalize_config_path(&relative, config_path, root)
        .and_then(|normalized| resolve_target_file(&normalized, root))
    else {
        return;
    };
    let pattern = globset::escape(&normalized);
    result.push_entry_pattern(pattern.clone());
    result.push_entry_export_credit(pattern, ["*"]);
    // A key without a wildcard also resolves the imports of the project to
    // the target file.
    if let Some(find) = find.filter(|find| !find.contains('*')) {
        result.path_aliases.push((find.to_owned(), normalized));
    }
}

/// The root-relative path of the file that Turbopack loads for a target.
///
/// A target with a source extension names that file. For a target without
/// one, Turbopack tries each extension of [`RESOLVE_EXTENSIONS`] in order,
/// then the index file of the directory. The first file that exists wins.
fn resolve_target_file(normalized: &str, root: &Path) -> Option<String> {
    if has_source_extension(normalized) {
        return Some(normalized.to_owned());
    }
    let base = normalized.trim_end_matches('/');
    let with_extension = RESOLVE_EXTENSIONS.iter().map(|ext| format!("{base}.{ext}"));
    let index = RESOLVE_EXTENSIONS
        .iter()
        .map(|ext| format!("{base}/index.{ext}"));
    with_extension
        .chain(index)
        .find(|candidate| crate::discover::project_read::is_probed_file(&root.join(candidate)))
}
