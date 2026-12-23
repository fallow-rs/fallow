//! Bundler aliases that replace one package with another, such as
//! `react: "preact/compat"`.
//!
//! The bundler applies the alias before it resolves an import. A bare import
//! of the original package names that package in the primary resolution. This
//! pass gives the import the target of the replacement package. The edge then
//! credits the replacement, and it reaches the exports of a workspace package.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ModuleInfo, StyleImport};
use rustc_hash::FxHashMap;

use super::fallbacks::{alias_match_remainder, try_node_modules_stylesheet};
use super::specifier::resolve_specifier;
use super::style_context::{is_project_stylesheet, style_lookup};
use super::types::{ResolveContext, ResolveResult, ResolvedModule};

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
/// An import of a package that an enclosing manifest declares keeps its
/// target, because the manifest entry needs that credit. A type-only import
/// also keeps its target: the types come from the original package or its
/// `@types` package. The target of a `require()` call stays a CommonJS target.
pub(super) fn apply_package_aliases(
    resolved: &mut [ResolvedModule],
    modules: &[ModuleInfo],
    ctx: &ResolveContext<'_>,
) {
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
    let sources: FxHashMap<FileId, &ModuleInfo> = modules
        .iter()
        .filter(|module| !module.require_calls.is_empty())
        .map(|module| (module.file_id, module))
        .collect();
    for module in resolved {
        let source = sources.get(&module.file_id).copied();
        for import in &mut module.resolved_imports {
            if !import.info.is_type_only
                && let Some(target) = aliased_target(
                    ctx,
                    &module.path,
                    &import.info.source,
                    import.info.style,
                    &import.target,
                )
            {
                import.target = if source.is_some_and(|source| is_require(source, &import.info)) {
                    target.into_commonjs_require()
                } else {
                    target
                };
            }
        }
        for import in &mut module.resolved_dynamic_imports {
            if !import.info.is_type_only
                && let Some(target) = aliased_target(
                    ctx,
                    &module.path,
                    &import.info.source,
                    StyleImport::None,
                    &import.target,
                )
            {
                import.target = target;
            }
        }
        for re_export in &mut module.re_exports {
            if !re_export.info.is_type_only
                && let Some(target) = aliased_target(
                    ctx,
                    &module.path,
                    &re_export.info.source,
                    StyleImport::None,
                    &re_export.target,
                )
            {
                re_export.target = target;
            }
        }
    }
}

/// True when a `require()` call of `module` gives `import`. An unresolved
/// target does not hold this fact, so the call spans decide.
fn is_require(module: &ModuleInfo, import: &ImportInfo) -> bool {
    module
        .require_calls
        .iter()
        .any(|call| call.span == import.span && call.source == import.source)
}

/// The target that a package alias gives to `specifier`, or `None` when the
/// import keeps `target`.
///
/// The extractor writes the bare `styles/theme` of a Sass import as
/// `./styles/theme`. The bundler matches its aliases against the source text.
/// That specifier can also name a missing relative file, so the alias counts
/// only when the stylesheet exists.
fn aliased_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
    target: &ResolveResult,
) -> Option<ResolveResult> {
    let package = match target {
        ResolveResult::Unresolvable(_) => None,
        ResolveResult::NpmPackage(package) | ResolveResult::CommonJsNpmPackage(package) => {
            Some(package)
        }
        _ => return None,
    };
    let lookup = style_lookup(style, from_file);
    let load_path = specifier
        .strip_prefix("./")
        .filter(|_| style.can_name_package());
    let aliased = aliased_specifier(ctx, from_file, load_path.unwrap_or(specifier))?;
    let declares = |package: &str| {
        ctx.package_manifests
            .declares_dependency(from_file, package)
    };
    if package.is_some_and(|package| declares(package) || declares(&format!("@types/{package}"))) {
        return None;
    }
    replacement_target(ctx, from_file, &aliased, style).filter(|target| {
        load_path.is_none()
            || is_project_stylesheet(ctx, target)
            || matches!(target, ResolveResult::ExternalFile(_))
            || try_node_modules_stylesheet(ctx, from_file, &aliased, lookup).is_some()
    })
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

/// The target of `aliased`, or `None` when the project does not hold the
/// replacement package and no manifest that encloses `from_file` declares it.
fn replacement_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    aliased: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let target = resolve_specifier(ctx, from_file, aliased, style);
    let usable = match &target {
        ResolveResult::NpmPackage(package) | ResolveResult::CommonJsNpmPackage(package) => ctx
            .package_manifests
            .declares_dependency(from_file, package),
        ResolveResult::Unresolvable(_) => false,
        _ => true,
    };
    usable.then_some(target)
}
