//! Bounded target and directory lookup for tsconfig path aliases.
//!
//! Tracks visited canonical directories and enforces a hop limit when
//! following `package.json` `module` and `main` fields so self-referential or
//! cyclic directory manifests cannot overflow the stack or recurse without
//! bound.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;
use serde_json::Value;

use super::{
    ResolveContext, ResolveResult, StyleLookup, TracedPath, normalize_path_lexically,
    read_json_file, resolve_tsconfig_alias_candidate, resolve_with_extension_policy,
    stylesheet_candidates, try_tsconfig_alias_extension_alias, with_appended_extension,
};

/// Maximum `package.json` `module`/`main` hops followed inside
/// `try_tsconfig_alias_directory` to prevent unbounded recursion.
const MAX_TSCONFIG_ALIAS_DIRECTORY_DEPTH: u8 = 8;

pub(super) fn try_tsconfig_alias_target(
    ctx: &ResolveContext<'_>,
    target: &Path,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    let mut visited_dirs = FxHashSet::default();
    try_tsconfig_alias_target_inner(ctx, target, lookup, 0, &mut visited_dirs)
}

fn try_tsconfig_alias_target_inner(
    ctx: &ResolveContext<'_>,
    target: &Path,
    lookup: StyleLookup,
    depth: u8,
    visited_dirs: &mut FxHashSet<PathBuf>,
) -> Option<ResolveResult> {
    if let Some(result) = resolve_tsconfig_alias_candidate(ctx, target, lookup) {
        return Some(result);
    }

    if let Some(result) = try_tsconfig_alias_extension_alias(ctx, target, lookup) {
        return Some(result);
    }

    if let Some(result) = stylesheet_candidates(target, lookup)
        .iter()
        .find_map(|candidate| resolve_tsconfig_alias_candidate(ctx, candidate, lookup))
    {
        return Some(result);
    }

    if let Some(result) = try_tsconfig_alias_directory(ctx, target, lookup, depth, visited_dirs) {
        return Some(result);
    }

    if should_probe_extensions(ctx, target) {
        for ext in ctx.extensions {
            if let Some(result) =
                resolve_tsconfig_alias_candidate(ctx, &with_appended_extension(target, ext), lookup)
            {
                return Some(result);
            }
        }
    }

    if target.extension().is_none() {
        for ext in ctx.extensions {
            let index = target.join(format!("index{ext}"));
            if let Some(result) = resolve_tsconfig_alias_candidate(ctx, &index, lookup) {
                return Some(result);
            }
        }
    }

    None
}

fn should_probe_extensions(ctx: &ResolveContext<'_>, target: &Path) -> bool {
    target
        .extension()
        .and_then(|ext| ext.to_str())
        .is_none_or(|ext| {
            !ctx.extensions
                .iter()
                .any(|known| known.trim_start_matches('.') == ext)
        })
}

fn try_tsconfig_alias_directory(
    ctx: &ResolveContext<'_>,
    target: &Path,
    lookup: StyleLookup,
    depth: u8,
    visited_dirs: &mut FxHashSet<PathBuf>,
) -> Option<ResolveResult> {
    if !target.traced_is_dir() {
        return None;
    }
    let dir_key = ctx
        .canonicalize_cache
        .get(target)
        .unwrap_or_else(|| normalize_path_lexically(target));
    if !visited_dirs.insert(dir_key) {
        return None;
    }
    if depth < MAX_TSCONFIG_ALIAS_DIRECTORY_DEPTH
        && let Some(package_json) = read_json_file(&target.join("package.json"))
    {
        for field in ["module", "main"] {
            if let Some(entry) = package_json.get(field).and_then(Value::as_str)
                && !entry.is_empty()
                && let Some(result) = try_tsconfig_alias_target_inner(
                    ctx,
                    &target.join(entry),
                    lookup,
                    depth + 1,
                    visited_dirs,
                )
            {
                return Some(result);
            }
        }
    }
    let parent = target.parent()?;
    let name = target.file_name()?.to_str()?;
    let relative = format!("./{name}");
    let resolved = resolve_with_extension_policy(ctx, parent, &relative, lookup).ok()?;
    resolve_tsconfig_alias_candidate(ctx, resolved.path(), lookup)
}
