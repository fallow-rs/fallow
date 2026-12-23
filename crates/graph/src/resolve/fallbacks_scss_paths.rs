//! Load-path lookups of Sass and Less: the file index lookup, the plugin path aliases and
//! the workspace packages.

use std::path::Path;

use fallow_types::discover::FileId;

use super::{
    ResolveContext, ResolveResult, alias_match_remainder, applicable_path_aliases,
    find_package_manifest, find_stylesheet_in_dir,
};
use crate::resolve::style_context::{StyleLookup, stylesheet_candidates};

/// Look up an absolute candidate path in the file index, falling back to
/// canonical path lookup for intra-project symlinks.
pub(in crate::resolve) fn lookup_stylesheet_path(
    candidate: &Path,
    ctx: &ResolveContext<'_>,
) -> Option<FileId> {
    if let Some(&file_id) = ctx.raw_path_to_id.get(candidate) {
        return Some(file_id);
    }
    if let Some(canonical) = ctx.canonicalize_cache.get(candidate) {
        if let Some(&file_id) = ctx.path_to_id.get(canonical.as_path()) {
            return Some(file_id);
        }
        if let Some(fallback) = ctx.canonical_fallback
            && let Some(file_id) = fallback.get(&canonical)
        {
            return Some(file_id);
        }
    }
    None
}

/// Resolve a bare Sass or Less specifier through a plugin path alias, such as a Vite
/// `resolve.alias` entry `src -> <root>/src` for `@use "src/styles/tokens"`.
///
/// Vite runs the URL through its own resolver after the file next to the
/// stylesheet, so the alias applies with the names of
/// [`stylesheet_candidates`].
pub(super) fn find_stylesheet_through_path_alias(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    bare: &str,
    lookup: StyleLookup,
) -> Option<FileId> {
    applicable_path_aliases(ctx, from_file, bare)
        .into_iter()
        .find_map(|(prefix, replacement)| {
            let remainder = alias_match_remainder(bare, prefix)?.trim_start_matches('/');
            let target_dir = ctx.root.join(replacement);
            if remainder.is_empty() {
                return lookup_stylesheet_path(&target_dir, ctx);
            }
            find_stylesheet_in_dir(&target_dir, remainder, lookup, ctx)
        })
}

/// Resolve a stylesheet import of a workspace package, such as
/// `@acme/styles/theme` for `_theme.scss`, in the directory of the package.
///
/// Sass and Less read a load path as plain directories, so the `exports` map of the
/// package does not limit the lookup.
pub(in crate::resolve) fn find_stylesheet_in_workspace_package(
    ctx: &ResolveContext<'_>,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    let package_name = crate::resolve::path_info::extract_package_name(specifier);
    let subpath = specifier
        .strip_prefix(package_name.as_str())?
        .trim_start_matches('/');
    let root = match find_package_manifest(ctx.package_manifests, &package_name) {
        Some(manifest) => manifest.root.as_path(),
        None => ctx.workspace_roots.get(package_name.as_str())?,
    };
    stylesheet_candidates(&root.join(subpath), lookup)
        .into_iter()
        // The package root itself has no name with an extension, only an index.
        .filter(|candidate| candidate.starts_with(root))
        .find_map(|candidate| lookup_stylesheet_path(&candidate, ctx))
        .map(|file_id| ResolveResult::InternalPackageModule {
            file_id,
            package_name,
        })
}
