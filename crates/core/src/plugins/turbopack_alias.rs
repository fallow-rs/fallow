//! Targets of the Next.js `turbopack.resolveAlias` option.
//!
//! Turbopack replaces every import of an aliased module with the target,
//! also an import inside a dependency. A local target file can therefore have
//! no importer in the project, and it stands in for the whole module that it
//! replaces. Each local target file is an entry point, and all of its exports
//! are used. A package target is a used dependency.

use std::path::Path;

use fallow_graph::resolve::WildcardAlias;

use super::alias_replacement::{
    is_bare_package_specifier, resolve_tsconfig_target, resolve_tsconfig_wildcard_targets,
};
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
        for (find, target) in ast.object_nested_alias_targets(alias_path) {
            add_target(result, Some(&find), &target, ast.path, root);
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
    if target.contains('*') {
        add_wildcard_target(result, find, target, config_path, root);
        return;
    }
    let Some((normalized, parent_relative)) =
        resolve_single_target(result, target, config_path, root)
    else {
        return;
    };
    let pattern = globset::escape(&normalized);
    if parent_relative {
        result.push_parent_relative_entry_pattern(pattern.clone());
        result.push_parent_relative_entry_export_credit(pattern, ["*"]);
    } else {
        result.push_entry_pattern(pattern.clone());
        result.push_entry_export_credit(pattern, ["*"]);
    }
    // A key without a wildcard also resolves the imports of the project to
    // the target file.
    if let Some(find) = find.filter(|find| !find.contains('*')) {
        result.path_aliases.push((find.to_owned(), normalized));
    }
}

/// Resolve a non-wildcard `resolveAlias` target to `(normalized, parent_relative)`.
///
/// Non-relative targets resolve through tsconfig `paths` / `baseUrl` first,
/// then fall back to npm package dependency credit. Relative and root-relative
/// targets resolve against `config_path` / `root`, including parent-relative
/// targets outside the workspace package.
fn resolve_single_target(
    result: &mut PluginResult,
    target: &str,
    config_path: &Path,
    root: &Path,
) -> Option<(String, bool)> {
    if !is_relative_or_root_target(target) {
        if let Some(resolved) = resolve_tsconfig_target(target, config_path, root) {
            return normalize_absolute_target(&resolved, root);
        }
        if is_bare_package_specifier(target) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(target));
        }
        return None;
    }
    let (normalized, parent_relative) = normalize_relative_target(target, config_path, root)?;
    let resolved = resolve_target_file(&normalized, root)?;
    Some((resolved, parent_relative))
}

/// Register a wildcard alias such as `"foo/*": "./stubs/*"`.
fn add_wildcard_target(
    result: &mut PluginResult,
    find: Option<&str>,
    target: &str,
    config_path: &Path,
    root: &Path,
) {
    let Some((find_prefix, find_suffix)) = find.and_then(split_single_wildcard) else {
        return;
    };
    let targets = resolve_wildcard_target_parts(result, target, config_path, root);
    if targets.is_empty() {
        return;
    }
    let scope = config_scope(config_path, root);
    let mut added_path_alias = false;
    for (target_prefix, target_suffix) in targets {
        if !added_path_alias
            && scope.is_empty()
            && find_suffix.is_empty()
            && target_suffix.is_empty()
            && !find_prefix.is_empty()
            && (target_prefix.is_empty() || target_prefix.ends_with('/'))
        {
            let dir = target_prefix.trim_end_matches('/').to_owned();
            result.path_aliases.push((find_prefix.to_owned(), dir));
            added_path_alias = true;
        }
        let rule = WildcardAlias {
            scope: scope.clone(),
            find_prefix: find_prefix.to_owned(),
            find_suffix: find_suffix.to_owned(),
            target_prefix,
            target_suffix,
        };
        if !result.wildcard_aliases.contains(&rule) {
            result.wildcard_aliases.push(rule);
        }
    }
}

/// The directory of `config_path` relative to `root` (empty when `config_path`
/// sits at `root`), used to scope wildcard aliases of nested apps when the root
/// run reads their `next.config.*`.
fn config_scope(config_path: &Path, root: &Path) -> String {
    let Some(dir) = config_path.parent() else {
        return String::new();
    };
    let rel = if dir.is_absolute() {
        let normalized_dir = config_parser::lexical_normalize(dir);
        let normalized_root = config_parser::lexical_normalize(root);
        let Ok(stripped) = normalized_dir.strip_prefix(&normalized_root) else {
            return String::new();
        };
        stripped.to_path_buf()
    } else {
        dir.to_path_buf()
    };
    config_parser::path_to_config_string(&rel)
        .trim_matches('/')
        .to_owned()
}

fn resolve_wildcard_target_parts(
    result: &mut PluginResult,
    target: &str,
    config_path: &Path,
    root: &Path,
) -> Vec<(String, String)> {
    let Some((raw_prefix, raw_suffix)) = split_single_wildcard(target) else {
        return Vec::new();
    };
    if !is_relative_or_root_target(target) {
        let resolved: Vec<(String, String)> =
            resolve_tsconfig_wildcard_targets(target, config_path, root)
                .into_iter()
                .filter_map(|(abs_prefix, trailing_slash, suffix)| {
                    let prefix = normalize_wildcard_abs_prefix(&abs_prefix, trailing_slash, root)?;
                    Some((prefix, suffix))
                })
                .collect();
        if !resolved.is_empty() {
            return resolved;
        }
        let pkg_candidate = raw_prefix.trim_end_matches('/');
        if !pkg_candidate.is_empty() && is_bare_package_specifier(pkg_candidate) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(pkg_candidate));
        }
        return Vec::new();
    }
    let trailing_slash = raw_prefix.ends_with('/');
    let prefix = if raw_prefix == "./" || raw_prefix == "/" {
        String::new()
    } else {
        let Some((mut norm, _)) = normalize_relative_target(raw_prefix, config_path, root) else {
            return Vec::new();
        };
        if trailing_slash && !norm.ends_with('/') {
            norm.push('/');
        }
        norm
    };
    vec![(prefix, raw_suffix.to_owned())]
}

fn normalize_wildcard_abs_prefix(
    abs_prefix: &Path,
    trailing_slash: bool,
    root: &Path,
) -> Option<String> {
    let normalized_root = config_parser::lexical_normalize(root);
    if abs_prefix == normalized_root {
        return Some(String::new());
    }
    let (mut rel, _) = normalize_absolute_target(abs_prefix, root)?;
    if trailing_slash && !rel.ends_with('/') {
        rel.push('/');
    }
    Some(rel)
}

fn split_single_wildcard(value: &str) -> Option<(&str, &str)> {
    let (prefix, suffix) = value.split_once('*')?;
    (!suffix.contains('*')).then_some((prefix, suffix))
}

fn is_relative_or_root_target(target: &str) -> bool {
    target.starts_with("./") || target.starts_with("../") || target.starts_with('/')
}

fn normalize_relative_target(
    target: &str,
    config_path: &Path,
    root: &Path,
) -> Option<(String, bool)> {
    // Turbopack reads a leading `/` as relative to the project directory, not
    // as a filesystem path.
    let relative = target
        .strip_prefix('/')
        .map_or_else(|| target.to_owned(), |rest| format!("./{rest}"));
    if let Some(normalized) = config_parser::normalize_config_path(&relative, config_path, root) {
        return Some((normalized, false));
    }
    config_parser::parent_relative_config_path(&relative, config_path, root)
        .map(|normalized| (normalized, true))
}

fn normalize_absolute_target(abs_path: &Path, root: &Path) -> Option<(String, bool)> {
    let normalized_root = config_parser::lexical_normalize(root);
    let normalized_target = config_parser::lexical_normalize(abs_path);
    if let Ok(rel) = normalized_target.strip_prefix(&normalized_root) {
        return (!rel.as_os_str().is_empty())
            .then(|| (config_parser::path_to_config_string(rel), false));
    }
    config_parser::parent_relative_path(&normalized_target, &normalized_root).map(|rel| (rel, true))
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
    with_extension.chain(index).find(|candidate| {
        let abs = config_parser::lexical_normalize(&root.join(candidate));
        crate::discover::project_read::is_probed_file(&abs)
    })
}
