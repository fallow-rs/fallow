//! Bundler aliases that replace one package with another, such as
//! `react: "preact/compat"`.
//!
//! The bundler applies the alias before it resolves an import. A bare import
//! of the original package names that package in the primary resolution. This
//! pass gives the import the target of the replacement package. The edge then
//! credits the replacement, and it reaches the exports of a workspace package.

use std::path::Path;

use super::fallbacks::alias_match_remainder;
use super::specifier::resolve_specifier;
use super::types::{ResolveContext, ResolveResult, ResolvedModule};
use super::wildcard_aliases::is_declared_dependency;

/// Marks the replacement of a plugin path alias as a package specifier. Every
/// other replacement is a path.
const PACKAGE_REPLACEMENT_SCHEME: &str = "npm:";

/// The path alias replacement for the package specifier `replacement`, such as
/// `preact/compat`.
#[must_use]
pub fn package_alias_replacement(replacement: &str) -> String {
    format!("{PACKAGE_REPLACEMENT_SCHEME}{replacement}")
}

/// True when [`package_alias_replacement`] made `replacement`.
#[must_use]
pub fn is_package_alias_replacement(replacement: &str) -> bool {
    replacement.starts_with(PACKAGE_REPLACEMENT_SCHEME)
}

/// Point each import that a package alias matches at the replacement package.
///
/// An import of a declared package keeps its target, because the manifest
/// entry needs that credit. A type-only import also keeps its target: the
/// types come from the original package or its `@types` package.
pub(super) fn apply_package_aliases(resolved: &mut [ResolvedModule], ctx: &ResolveContext<'_>) {
    let has_package_alias = ctx
        .path_aliases
        .iter()
        .map(|(_, replacement)| replacement)
        .chain(
            ctx.scoped_path_aliases
                .iter()
                .map(|alias| &alias.replacement),
        )
        .any(|replacement| is_package_alias_replacement(replacement));
    if !has_package_alias {
        return;
    }
    for module in resolved {
        let imports = module
            .resolved_imports
            .iter_mut()
            .chain(&mut module.resolved_dynamic_imports)
            .filter(|import| !import.info.is_type_only)
            .map(|import| (import.info.source.as_str(), &mut import.target));
        let re_exports = module
            .re_exports
            .iter_mut()
            .filter(|re_export| !re_export.info.is_type_only)
            .map(|re_export| (re_export.info.source.as_str(), &mut re_export.target));
        for (specifier, target) in imports.chain(re_exports) {
            if needs_replacement(ctx, target)
                && let Some(aliased) = aliased_specifier(ctx, &module.path, specifier)
                && let Some(replacement) = replacement_target(ctx, &module.path, &aliased)
            {
                *target = replacement;
            }
        }
    }
}

fn needs_replacement(ctx: &ResolveContext<'_>, target: &ResolveResult) -> bool {
    match target {
        ResolveResult::Unresolvable(_) => true,
        ResolveResult::NpmPackage(package) | ResolveResult::CommonJsNpmPackage(package) => {
            !is_declared_dependency(ctx, package)
                && !is_declared_dependency(ctx, &format!("@types/{package}"))
        }
        _ => false,
    }
}

/// The package specifier that the longest matching package alias gives. An
/// alias of the deepest workspace that contains `from_file` goes first.
fn aliased_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<String> {
    let scoped = ctx
        .scoped_path_aliases
        .iter()
        .filter(|alias| from_file.starts_with(ctx.root.join(&alias.scope)))
        .map(|alias| {
            let depth = Path::new(&alias.scope).components().count();
            (depth, alias.prefix.as_str(), alias.replacement.as_str())
        });
    let project = ctx
        .path_aliases
        .iter()
        .map(|(prefix, replacement)| (0, prefix.as_str(), replacement.as_str()));
    scoped
        .chain(project)
        .filter_map(|(depth, prefix, replacement)| {
            let package = replacement.strip_prefix(PACKAGE_REPLACEMENT_SCHEME)?;
            let remainder = alias_match_remainder(specifier, prefix)?;
            Some(((depth, prefix.len()), format!("{package}{remainder}")))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, aliased)| aliased)
}

/// The target of `aliased`, or `None` when the project neither holds nor
/// declares the replacement package.
fn replacement_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    aliased: &str,
) -> Option<ResolveResult> {
    let target = resolve_specifier(ctx, from_file, aliased, false);
    let usable = match &target {
        ResolveResult::NpmPackage(package) | ResolveResult::CommonJsNpmPackage(package) => {
            is_declared_dependency(ctx, package)
        }
        ResolveResult::Unresolvable(_) => false,
        _ => true,
    };
    usable.then_some(target)
}
