//! Plugin path alias lookups: the alias prefix match, the workspace scope of
//! an alias, and the alias fallback of the resolver.

use std::path::{Path, PathBuf};

use super::super::application_root::is_in_nested_app;
use super::super::package_aliases::is_package_alias_replacement;
use super::super::style_context::StyleLookup;
use super::super::types::{ResolveContext, ResolveResult, ScopedPathAlias};
use super::super::workspace_alias::declares_other_package;
use super::{
    extract_package_name_from_node_modules_path, try_pnpm_workspace_fallback, try_source_fallback,
};

/// Return the post-prefix remainder when `specifier` matches the alias `prefix`
/// at a path boundary, else `None`.
///
/// The match is segment-aware: a bare exact-key alias (e.g. `@scope/sdk` or
/// `vscode`) matches only on an exact hit or a `/`-delimited continuation, so it
/// never captures a longer package that merely shares the prefix
/// (`@scope/sdk-extra`). Prefixes that already end in `/` (`~/`, `@/`, `$lib/`)
/// match any continuation by construction, preserving their existing behavior.
///
/// A trailing `$` is the exact marker of webpack: `react$` matches `react` and
/// not `react/jsx-runtime`.
pub(in crate::resolve) fn alias_match_remainder<'a>(
    specifier: &'a str,
    prefix: &str,
) -> Option<&'a str> {
    if let Some(key) = prefix.strip_suffix('$').filter(|key| !key.is_empty()) {
        return specifier
            .strip_prefix(key)
            .filter(|remainder| remainder.is_empty());
    }
    let remainder = specifier.strip_prefix(prefix)?;
    (remainder.is_empty() || prefix.ends_with('/') || remainder.starts_with('/'))
        .then_some(remainder)
}

/// Return the plugin path aliases that apply to `specifier` in `from_file`,
/// the longest prefix first and otherwise in declaration order.
///
/// The longest prefix wins, as for TypeScript `paths` patterns. Nuxt points `#layers/<name>/` at a named layer, so that alias must win over the
/// static `#layers/` fallback that points at the `layers/` directory.
///
/// A workspace alias applies only to files inside its workspace. The deepest
/// workspace that contains `from_file` and declares a matching prefix owns the
/// specifier, and only its aliases apply. A missing target then stays
/// unresolved, and the specifier does not resolve into another workspace that
/// declares the same prefix. When no workspace owns the specifier, the
/// project-level aliases apply.
///
/// The copy of a nested alias for files outside its package does not apply when
/// the package of `from_file` declares the imported package. See
/// [`is_replaced_by_declared_package`].
///
/// An alias to another package gives no path, so it is not in the list.
pub(in crate::resolve) fn applicable_path_aliases<'c>(
    ctx: &'c ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Vec<(&'c str, &'c str)> {
    let owner = ctx
        .scoped_path_aliases
        .iter()
        .filter(|alias| {
            !is_package_alias_replacement(&alias.replacement)
                && alias_match_remainder(specifier, &alias.prefix).is_some()
                && scope_owns_file(ctx, alias, from_file)
                && !is_replaced_by_declared_package(ctx, from_file, specifier, (*alias).into())
        })
        .map(|alias| alias.scope.as_str())
        .max_by_key(|scope| Path::new(scope).components().count());
    let mut aliases: Vec<(&str, &str)> = match owner {
        Some(owner) => ctx
            .scoped_path_aliases
            .iter()
            .filter(|alias| {
                alias.scope == owner
                    && !is_package_alias_replacement(&alias.replacement)
                    && scope_owns_file(ctx, alias, from_file)
                    && !is_replaced_by_declared_package(ctx, from_file, specifier, (*alias).into())
            })
            .map(|alias| (alias.prefix.as_str(), alias.replacement.as_str()))
            .collect(),
        None => ctx
            .path_aliases
            .iter()
            .filter(|alias| {
                !alias.1.starts_with("../")
                    && !is_package_alias_replacement(&alias.1)
                    && !is_replaced_by_declared_package(ctx, from_file, specifier, (*alias).into())
            })
            .map(|(prefix, replacement)| (prefix.as_str(), replacement.as_str()))
            .collect(),
    };
    aliases.sort_by_key(|(prefix, _)| std::cmp::Reverse(prefix.len()));
    aliases
}

/// Whether `alias` applies to `from_file`. A `/` alias names the root directory
/// of one site. A package or an app below that site has a root of its own.
fn scope_owns_file(ctx: &ResolveContext<'_>, alias: &ScopedPathAlias, from_file: &Path) -> bool {
    let scope = ctx.root.join(&alias.scope);
    from_file.starts_with(&scope)
        && (alias.prefix != "/"
            || !from_file
                .parent()
                .is_some_and(|dir| is_in_nested_app(ctx, &scope, dir)))
}

/// Whether a plugin path alias that applies to `from_file` matches `specifier`.
pub(in crate::resolve) fn matches_plugin_path_alias(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> bool {
    // A workspace that owns the specifier has a matching alias by definition,
    // so this check needs no list of the applicable aliases.
    ctx.scoped_path_aliases.iter().any(|alias| {
        !is_package_alias_replacement(&alias.replacement)
            && alias_match_remainder(specifier, &alias.prefix).is_some()
            && scope_owns_file(ctx, alias, from_file)
            && !is_replaced_by_declared_package(ctx, from_file, specifier, alias.into())
    }) || ctx.path_aliases.iter().any(|alias| {
        !alias.1.starts_with("../")
            && !is_package_alias_replacement(&alias.1)
            && alias_match_remainder(specifier, &alias.0).is_some()
            && !is_replaced_by_declared_package(ctx, from_file, specifier, alias.into())
    })
}

/// An entry of either alias table. A project-level alias has the empty scope.
#[derive(Clone, Copy)]
struct AliasEntry<'a> {
    scope: &'a str,
    prefix: &'a str,
    replacement: &'a str,
}

impl<'a> From<&'a ScopedPathAlias> for AliasEntry<'a> {
    fn from(alias: &'a ScopedPathAlias) -> Self {
        Self {
            scope: &alias.scope,
            prefix: &alias.prefix,
            replacement: &alias.replacement,
        }
    }
}

impl<'a> From<&'a (String, String)> for AliasEntry<'a> {
    fn from((prefix, replacement): &'a (String, String)) -> Self {
        Self {
            scope: "",
            prefix,
            replacement,
        }
    }
}

/// Whether `entry` is the copy of a nested alias for files outside its package,
/// and `from_file` imports a declared package instead.
///
/// The config of `apps/dash` can map `auth-kit` to a local shim. It does not
/// build `apps/play`, so an import in `apps/play` names the package that
/// `apps/play/package.json` declares.
fn is_replaced_by_declared_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    entry: AliasEntry<'_>,
) -> bool {
    alias_match_remainder(specifier, entry.prefix).is_some()
        && ctx.scoped_path_aliases.iter().any(|nested| {
            nested.fallback_scope.as_deref() == Some(entry.scope)
                && nested.prefix == entry.prefix
                && nested.replacement == entry.replacement
        })
        && declares_other_package(ctx, from_file, specifier, &ctx.root.join(entry.replacement))
}

/// Try resolving a specifier using plugin-provided path aliases.
///
/// Substitutes a matching alias prefix (e.g., `~/`) with a directory relative to the
/// project root (e.g., `app/`) and resolves the resulting path. This handles framework
/// aliases like Nuxt's `~/`, `~~/`, `#shared/` that aren't defined in tsconfig.json
/// but map to real filesystem paths.
pub(in crate::resolve) fn try_path_alias_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    applicable_path_aliases(ctx, from_file, specifier)
        .into_iter()
        .find_map(|(prefix, replacement)| {
            let remainder = alias_match_remainder(specifier, prefix)?;
            let substituted = match (replacement.is_empty(), remainder.is_empty()) {
                (true, _) => format!("./{remainder}"),
                (false, true) => format!("./{replacement}"),
                (false, false) => format!("./{replacement}/{remainder}"),
            };
            let resolved = super::super::specifier::resolve_with_extension_policy(
                ctx,
                ctx.root,
                &substituted,
                lookup,
            )
            .ok()?;
            classify_alias_target(ctx, resolved.path())
        })
}

/// The paths that the applicable plugin path aliases substitute for an
/// unresolved `specifier`, in alias order, or `None` when no alias matches.
///
/// An alias can point at generated code that does not exist before the
/// build. The unresolved-import check tests these paths against the ignore
/// rules of the repository, the same as the target of a relative import.
pub(in crate::resolve) fn missing_path_alias_targets(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<Vec<PathBuf>> {
    let paths: Vec<PathBuf> = applicable_path_aliases(ctx, from_file, specifier)
        .into_iter()
        .filter_map(|(prefix, replacement)| {
            let remainder = alias_match_remainder(specifier, prefix)?;
            let remainder = remainder.trim_start_matches('/');
            let path = ctx.root.join(replacement).join(remainder);
            Some(super::normalize_path_lexically(&path))
        })
        .collect();
    (!paths.is_empty()).then_some(paths)
}

/// Map the file that an alias substitution resolved to onto a resolve result.
fn classify_alias_target(ctx: &ResolveContext<'_>, resolved_path: &Path) -> Option<ResolveResult> {
    if let Some(&file_id) = ctx.raw_path_to_id.get(resolved_path) {
        return Some(ResolveResult::InternalModule(file_id));
    }
    let canonical = ctx.canonicalize_cache.get(resolved_path)?;
    if let Some(&file_id) = ctx.path_to_id.get(canonical.as_path()) {
        return Some(ResolveResult::InternalModule(file_id));
    }
    if let Some(file_id) = try_source_fallback(&canonical, ctx.path_to_id) {
        return Some(ResolveResult::InternalModule(file_id));
    }
    if let Some(file_id) =
        try_pnpm_workspace_fallback(&canonical, ctx.path_to_id, ctx.workspace_roots)
    {
        return Some(ResolveResult::InternalModule(file_id));
    }
    if let Some(pkg_name) = extract_package_name_from_node_modules_path(&canonical) {
        return Some(ResolveResult::NpmPackage(pkg_name));
    }
    Some(ResolveResult::ExternalFile(canonical))
}
