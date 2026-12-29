//! Whether an import names the package that its own `package.json` declares,
//! and not a file that the config of another package maps that name to.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dashmap::DashMap;
use fallow_config::PackageJson;
use fallow_types::discover::FileId;
use rustc_hash::FxBuildHasher;

use super::fallbacks::{matches_plugin_path_alias, normalize_path_lexically};
use super::package_credit::package_usage_name_for_external_bare_specifier;
use super::types::ResolveContext;
use super::workspace_alias::is_project_package;
use crate::read_trace;

/// The manifests of the directories that the project index does not hold, by
/// directory. The files of one directory share the lookup.
#[derive(Debug, Clone, Default)]
pub(super) struct UnindexedManifests(DashMap<PathBuf, Option<Arc<PackageJson>>, FxBuildHasher>);

impl UnindexedManifests {
    /// The manifest of the package in `dir`. A manifest with no name and no
    /// dependency, such as `{"type": "module"}`, only sets the module format.
    fn get(&self, dir: &Path) -> Option<Arc<PackageJson>> {
        if let Some(manifest) = self.0.get(dir) {
            return manifest.clone();
        }
        let manifest = read_trace::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|content| PackageJson::parse(&content).ok())
            .filter(|json| json.name.is_some() || !json.all_dependency_names().is_empty())
            .map(Arc::new);
        self.0.insert(dir.to_path_buf(), manifest.clone());
        manifest
    }
}

enum Manifest<'a> {
    Indexed(&'a PackageJson),
    Unindexed(Arc<PackageJson>),
}

impl Deref for Manifest<'_> {
    type Target = PackageJson;

    fn deref(&self) -> &PackageJson {
        match self {
            Self::Indexed(manifest) => manifest,
            Self::Unindexed(manifest) => manifest,
        }
    }
}

/// The package that holds an importing file.
struct ImportingPackage<'a> {
    dir: &'a Path,
    package_json: Manifest<'a>,
}

/// The nearest package above `from_file`. A package outside the workspaces of
/// the project also counts.
fn importing_package<'a>(
    ctx: &'a ResolveContext<'_>,
    from_file: &'a Path,
) -> Option<ImportingPackage<'a>> {
    let indexed = ctx.package_manifests.nearest(from_file);
    let is_indexed_root = |dir: &Path| {
        dir == ctx.root
            || indexed
                .is_some_and(|manifest| dir == manifest.root || dir == manifest.canonical_root)
    };
    from_file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(ctx.root) && !is_indexed_root(dir))
        .find_map(|dir| {
            let manifest = ctx.package_manifests.unindexed.get(dir)?;
            Some(ImportingPackage {
                dir,
                package_json: Manifest::Unindexed(manifest),
            })
        })
        .or_else(|| {
            indexed.map(|manifest| ImportingPackage {
                dir: &manifest.root,
                package_json: Manifest::Indexed(&manifest.package_json),
            })
        })
}

impl ImportingPackage<'_> {
    /// Whether this package declares `package` and `target` is not its source.
    fn declares_other(&self, ctx: &ResolveContext<'_>, package: &str, target: &Path) -> bool {
        self.package_json.has_dependency(package) && !self.is_source_of(ctx, package, target)
    }

    /// Whether `target` is in the local package that provides `package`.
    fn is_source_of(&self, ctx: &ResolveContext<'_>, package: &str, target: &Path) -> bool {
        let installed_name = self
            .package_json
            .workspace_alias_target(package)
            .unwrap_or(package);
        let target_name = ctx
            .package_manifests
            .nearest(target)
            .and_then(|manifest| manifest.name.as_deref());
        target_name == Some(installed_name)
            || self
                .package_json
                .concrete_dependency_specs(package)
                .any(|spec| match local_dependency_path(spec) {
                    Some(path) => {
                        target.starts_with(normalize_path_lexically(&self.dir.join(path)))
                    }
                    // The project does not hold this workspace package, so its
                    // source is not known.
                    None => {
                        spec.trim().starts_with("workspace:")
                            && !is_project_package(ctx, installed_name)
                    }
                })
    }
}

/// The directory that a `file:`, `link:`, `portal:` or `workspace:` dependency
/// names. A `workspace:` range such as `workspace:*` names no directory.
fn local_dependency_path(spec: &str) -> Option<&str> {
    let spec = spec.trim();
    ["file:", "link:", "portal:"]
        .iter()
        .find_map(|protocol| spec.strip_prefix(protocol))
        .or_else(|| {
            spec.strip_prefix("workspace:")
                .filter(|path| path.starts_with('.'))
        })
}

/// Whether the package of `from_file` is not the package of the config that
/// declares an alias, and declares the package of `specifier` itself.
///
/// The config of `apps/dash` can map `auth-kit` to a local shim. It does not
/// build `apps/play`, so an import in `apps/play` names the package that
/// `apps/play/package.json` declares.
///
/// `is_shared` is true for the copy of a nested alias that applies outside its
/// package. Any other alias of a nested `scope` skips only the packages below
/// that scope. An alias of the root config, with the empty scope, stays.
pub(super) fn replaces_nested_alias(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    (scope, target): (&str, &Path),
    is_shared: bool,
) -> bool {
    if !is_shared && scope.is_empty() {
        return false;
    }
    let Some(package) = package_usage_name_for_external_bare_specifier(specifier) else {
        return false;
    };
    let scope = ctx.root.join(scope);
    importing_package(ctx, from_file).is_some_and(|importer| {
        (is_shared || importer.dir != scope && importer.dir.starts_with(&scope))
            && importer.declares_other(ctx, &package, target)
    })
}

/// The check that keeps a package import from the internal target that another
/// file has for the same specifier. The arguments are the importing file, the
/// specifier and the target. An alias that applies to the importing file wins
/// over the declared package.
pub(super) fn keeps_declared_package<'a>(
    ctx: &'a ResolveContext<'_>,
    file_paths: &'a [&Path],
) -> impl Fn(FileId, &str, FileId) -> bool + 'a {
    let path = |file: FileId| file_paths.get(file.0 as usize).copied();
    move |from_file, specifier, target| {
        let (Some(from_file), Some(target)) = (path(from_file), path(target)) else {
            return false;
        };
        package_usage_name_for_external_bare_specifier(specifier).is_some_and(|package| {
            importing_package(ctx, from_file)
                .is_some_and(|importer| importer.declares_other(ctx, &package, target))
        }) && !matches_plugin_path_alias(ctx, from_file, specifier)
    }
}
