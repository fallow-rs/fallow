//! Checks of an import specifier against the `paths` and `baseUrl` of the
//! config that decides the aliases of the importing file.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::specifier::{
    merged_tsconfig_cached, path_alias_pattern_matches, same_path, select_path_alias,
};
use super::tsconfig_scope::local_tsconfig_chain;
use super::types::ResolveContext;

/// Whether a `paths` pattern of the config of `from_file` matches `specifier`.
/// The catch-all pattern `*` does not count, because it matches each package.
pub(super) fn matches_nearest_tsconfig_path_alias(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> bool {
    for tsconfig_path in local_tsconfig_chain(ctx, from_file).iter() {
        let Some(merged) = merged_tsconfig_cached(ctx, tsconfig_path) else {
            continue;
        };
        let Some(paths) = merged.paths() else {
            continue;
        };
        return paths
            .patterns
            .keys()
            .any(|pattern| path_alias_pattern_matches(pattern, specifier));
    }
    false
}

/// Whether `path` is the file that a catch-all `paths` pattern or `baseUrl`
/// gives for the bare `specifier`, such as `assets/data.json` below
/// `baseUrl: "src"`. Such a specifier has the shape of a package subpath.
pub(super) fn is_tsconfig_mapped_file(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    path: &Path,
) -> bool {
    local_tsconfig_chain(ctx, from_file)
        .iter()
        .filter_map(|config| merged_tsconfig_cached(ctx, config))
        .any(|merged| {
            let is_file = |target: PathBuf| same_path(ctx.canonicalize_cache, &target, path);
            if merged
                .path_option("baseUrl")
                .is_some_and(|base| is_file(base.join(specifier)))
            {
                return true;
            }
            let Some(paths) = merged.paths() else {
                return false;
            };
            let Some((_, capture, targets)) = select_path_alias(paths.patterns, specifier) else {
                return false;
            };
            targets
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|target| target.replacen('*', capture, 1))
                .any(|target| {
                    paths
                        .base_dirs()
                        .filter_map(|base| merged.resolve_path(&target, base))
                        .any(is_file)
                })
        })
}
