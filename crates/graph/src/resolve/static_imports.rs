//! Resolution of static ES module imports (`import x from './y'`).
//!
//! Handles standard ES module `import` declarations by delegating each specifier
//! to the specifier resolver. Each [`ImportInfo`] is paired with its resolution
//! result to produce a [`ResolvedImport`].
//!
//! This is the simplest resolution submodule. Called from
//! [`super::resolve_all_imports`] as the first resolution step for each module.

use std::path::Path;

use fallow_types::extract::{ImportInfo, ImportedName};

use super::ResolvedImport;
use super::fallbacks::nearest_package_manifest;
use super::specifier::resolve_import_specifier;
use super::style_context::is_style_file;
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::installed_package_dir;

/// The specifier of the side-effect import that CSS extraction adds to a
/// stylesheet with `@apply` or `@tailwind`.
const TAILWIND_PACKAGE: &str = "tailwindcss";

/// Resolve standard ES module imports (`import x from './y'`).
pub(super) fn resolve_static_imports(
    ctx: &ResolveContext,
    file_path: &Path,
    imports: &[ImportInfo],
) -> Vec<ResolvedImport> {
    imports
        .iter()
        .filter_map(|imp| {
            let target = resolve_import_specifier(ctx, file_path, &imp.source, imp.style);
            if is_tailwind_self_import(ctx, file_path, imp, &target)
                || (imp.style.is_optional() && is_missing(ctx, file_path, &target))
            {
                return None;
            }
            Some(ResolvedImport {
                info: imp.clone(),
                target,
            })
        })
        .collect()
}

/// Whether an import without a target gave `target`. A package that the project
/// does not declare counts only when it is on disk.
fn is_missing(ctx: &ResolveContext, file_path: &Path, target: &ResolveResult) -> bool {
    match target {
        ResolveResult::Unresolvable(_) => true,
        ResolveResult::NpmPackage(package) => {
            !ctx.package_manifests
                .declares_dependency(file_path, package)
                && installed_package_dir(file_path, package).is_none()
        }
        _ => false,
    }
}

/// Drop the unresolved imports of the root-absolute stylesheet links of an
/// HTML document (`ModuleInfo::runtime_stylesheet_urls`). The build keeps such
/// a URL as it is, and the server serves it at runtime, so it is not a module
/// edge. A link that resolves to a project file keeps its edge, so the file
/// stays reachable.
pub(super) fn drop_runtime_stylesheet_urls(imports: &mut Vec<ResolvedImport>, urls: &[String]) {
    if urls.is_empty() {
        return;
    }
    imports.retain(|import| {
        !matches!(import.target, ResolveResult::Unresolvable(_))
            || !urls.contains(&import.info.source)
    });
}

/// The synthetic `tailwindcss` import of a stylesheet inside the `tailwindcss`
/// package resolves to a file of that same package. The stylesheet does not
/// load that file, so the edge would only invent an import cycle.
fn is_tailwind_self_import(
    ctx: &ResolveContext,
    file_path: &Path,
    imp: &ImportInfo,
    target: &ResolveResult,
) -> bool {
    imp.source == TAILWIND_PACKAGE
        && imp.span.is_empty()
        && matches!(imp.imported_name(), ImportedName::SideEffect)
        && target.internal_file_id().is_some()
        && is_style_file(file_path)
        && nearest_package_manifest(ctx.package_manifests, file_path)
            .is_some_and(|manifest| manifest.name.as_deref() == Some(TAILWIND_PACKAGE))
}
