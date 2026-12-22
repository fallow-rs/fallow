//! Dependency aliases and registry-shadowing disambiguation for workspace packages.
//!
//! pnpm installs `"vite": "workspace:@scope/core@*"` as the workspace package
//! `@scope/core` under the name `vite`. An import of `vite/pack` from that
//! package then reaches `@scope/core/pack`, also when another workspace member
//! has the name `vite`.
//!
//! A monorepo workspace can also share its `name` with an external npm registry
//! package (for example `apps/storybook` named `"storybook"`). When an
//! enclosing manifest declares that package with a registry protocol or a
//! non-matching semver range, or when the workspace declares itself as a
//! registry dependency, bare imports target the npm package rather than the
//! local workspace.

use std::path::Path;

use fallow_types::extract::StyleImport;

use super::base_url_directory::names_undeclared_base_url_directory;
use super::fallbacks::{
    find_scss_in_workspace_package, nearest_package_manifest,
    try_workspace_package_exports_fallback, try_workspace_package_fallback,
};
use super::path_info::extract_package_name;
use super::semver_range::{is_wildcard_range, npm_semver_range_matches};
use super::style_context::{is_style_context, uses_sass_lookup};
use super::types::{ResolveContext, ResolveResult};

/// How a bare package import relates to a project package with the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageTargetKind {
    /// The import targets the project workspace package.
    Workspace,
    /// The importing file lives inside a workspace whose manifest (or an
    /// enclosing manifest) declares that same package name as an external
    /// registry dependency. Explicit `exports` self-references still resolve
    /// internally; other specifiers target the registry package.
    SelfShadowedRegistry,
    /// An enclosing manifest declares the package with a registry specifier
    /// that does not link to the project workspace.
    ExternalRegistry,
}

/// The specifier with the dependency alias replaced by the name of the
/// aliased project package.
///
/// The nearest `package.json` of `from_file` must declare the package name of
/// `specifier` as a `workspace:<name>@<range>` dependency, and `<name>` must be
/// a project package. Otherwise the result is `None`.
pub(super) fn aliased_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<String> {
    let alias = extract_package_name(specifier);
    let target = nearest_package_manifest(ctx.package_manifests, from_file)?
        .package_json
        .workspace_alias_target(&alias)?;
    if target == alias || !is_project_package(ctx, target) {
        return None;
    }
    Some(format!("{target}{}", &specifier[alias.len()..]))
}

/// [`try_workspace_package_fallback`] through the dependency alias of
/// `from_file`, when it has one.
///
/// A result keeps the alias as its package name, because the importer declares
/// the alias, not the aliased package. Imports that target an external registry
/// package whose name collides with a workspace skip the workspace fallback so
/// they cannot bind to unrelated local files.
pub(super) fn try_aliased_workspace_package_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let aliased = aliased_specifier(ctx, from_file, specifier);
    let target_kind = if aliased.is_some() {
        PackageTargetKind::Workspace
    } else {
        let pkg_name = extract_package_name(specifier);
        classify_package_target(ctx, from_file, &pkg_name)
    };
    workspace_fallback_through_alias(
        ctx,
        from_file,
        specifier,
        aliased.as_deref(),
        target_kind,
        style,
    )
}

fn workspace_fallback_through_alias(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    aliased: Option<&str>,
    target_kind: PackageTargetKind,
    style: StyleImport,
) -> Option<ResolveResult> {
    let Some(aliased) = aliased else {
        return match target_kind {
            PackageTargetKind::Workspace => {
                resolve_in_workspace_package(ctx, from_file, specifier, style)
            }
            PackageTargetKind::SelfShadowedRegistry => {
                nearest_package_manifest(ctx.package_manifests, from_file).and_then(|manifest| {
                    try_workspace_package_exports_fallback(
                        ctx,
                        manifest,
                        specifier,
                        is_style_context(style, from_file),
                    )
                })
            }
            PackageTargetKind::ExternalRegistry => None,
        };
    };
    let alias = extract_package_name(specifier);
    let result = resolve_in_workspace_package(ctx, from_file, aliased, style)?;
    Some(match result {
        ResolveResult::InternalPackageModule { file_id, .. } => {
            ResolveResult::InternalPackageModule {
                file_id,
                package_name: alias,
            }
        }
        ResolveResult::CommonJsInternalPackageModule { file_id, .. } => {
            ResolveResult::CommonJsInternalPackageModule {
                file_id,
                package_name: alias,
            }
        }
        ResolveResult::NpmPackage(_) => ResolveResult::NpmPackage(alias),
        ResolveResult::CommonJsNpmPackage(_) => ResolveResult::CommonJsNpmPackage(alias),
        other => other,
    })
}

/// [`try_workspace_package_fallback`], with the Sass partial and directory
/// index names for a Sass import, see [`uses_sass_lookup`].
///
/// Without an `exports` map, the Sass names go first: `button` then means
/// `_button.scss`, not a `button.tsx` next to it.
fn resolve_in_workspace_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let package =
        || try_workspace_package_fallback(ctx, specifier, is_style_context(style, from_file));
    if !uses_sass_lookup(style, from_file) {
        return package();
    }
    let sass = || find_scss_in_workspace_package(ctx, specifier);
    if ctx
        .package_manifests
        .manifests_named(&extract_package_name(specifier))
        .any(|manifest| manifest.package_json.exports.is_some())
    {
        package().or_else(sass)
    } else {
        sass().or_else(package)
    }
}

/// Resolve a Sass import of an unscoped workspace package.
///
/// The extractor writes the bare `styles/theme` as `./styles/theme`, so it
/// does not reach the bare package fallbacks. A scoped name stays bare.
pub(super) fn try_unscoped_sass_workspace_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    let bare = specifier.strip_prefix("./")?;
    let targets_workspace = aliased_specifier(ctx, from_file, bare).is_none()
        && classify_package_target(ctx, from_file, &extract_package_name(bare))
            == PackageTargetKind::Workspace;
    targets_workspace
        .then(|| find_scss_in_workspace_package(ctx, bare))
        .flatten()
}

/// Classify a bare package specifier that the resolver and the earlier
/// fallbacks could not resolve.
///
/// A project package (or the project package that a dependency alias names)
/// gives an unresolved import unless the enclosing manifest declares it as an
/// external registry package that does not link to the workspace. A specifier
/// that matches a tsconfig `paths` alias or names a directory under `baseUrl`
/// is a project file, so it gives an unresolved import too. Any other package
/// is an npm package.
pub(super) fn resolve_failed_bare_package_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
    matches_tsconfig_path_alias: bool,
) -> ResolveResult {
    let aliased = aliased_specifier(ctx, from_file, specifier);
    let pkg_name = extract_package_name(specifier);
    let (is_project, target_kind) = if let Some(aliased) = aliased.as_deref() {
        let target_name = extract_package_name(aliased);
        (
            is_project_package(ctx, target_name.as_str()),
            PackageTargetKind::Workspace,
        )
    } else if is_project_package(ctx, &pkg_name) {
        (
            true,
            classify_project_package_target(ctx, from_file, &pkg_name),
        )
    } else {
        (false, PackageTargetKind::Workspace)
    };
    if let Some(result) = workspace_fallback_through_alias(
        ctx,
        from_file,
        specifier,
        aliased.as_deref(),
        target_kind,
        style,
    ) {
        return result;
    }
    if matches_tsconfig_path_alias || names_undeclared_base_url_directory(ctx, from_file, specifier)
    {
        return ResolveResult::Unresolvable(specifier.to_string());
    }
    if target_kind != PackageTargetKind::Workspace {
        return ResolveResult::NpmPackage(pkg_name);
    }
    if is_project {
        ResolveResult::Unresolvable(specifier.to_string())
    } else {
        ResolveResult::NpmPackage(pkg_name)
    }
}

fn is_project_package(ctx: &ResolveContext<'_>, package_name: &str) -> bool {
    ctx.workspace_roots.contains_key(package_name) || ctx.package_manifests.has_name(package_name)
}

fn classify_package_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    pkg_name: &str,
) -> PackageTargetKind {
    if !is_project_package(ctx, pkg_name) {
        return PackageTargetKind::Workspace;
    }
    classify_project_package_target(ctx, from_file, pkg_name)
}

fn classify_project_package_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    pkg_name: &str,
) -> PackageTargetKind {
    let Some(declaring) = ctx
        .package_manifests
        .nearest_declaring_dependency(from_file, pkg_name)
    else {
        return PackageTargetKind::Workspace;
    };
    if declaring
        .specs
        .iter()
        .any(|spec| is_workspace_or_local_protocol(spec))
    {
        return PackageTargetKind::Workspace;
    }

    if declaring.manifest.name.as_deref() == Some(pkg_name) {
        return PackageTargetKind::SelfShadowedRegistry;
    }

    if declaring
        .specs
        .iter()
        .any(|spec| spec_links_to_workspace(ctx, pkg_name, spec))
    {
        return PackageTargetKind::Workspace;
    }

    let importer_is_target = nearest_package_manifest(ctx.package_manifests, from_file)
        .is_some_and(|nearest| nearest.name.as_deref() == Some(pkg_name));
    if importer_is_target {
        PackageTargetKind::SelfShadowedRegistry
    } else {
        PackageTargetKind::ExternalRegistry
    }
}

fn is_workspace_or_local_protocol(spec: &str) -> bool {
    let trimmed = spec.trim();
    trimmed.starts_with("workspace:")
        || trimmed.starts_with("link:")
        || trimmed.starts_with("file:")
        || trimmed.starts_with("portal:")
}

fn is_explicit_external_protocol(spec: &str) -> bool {
    let trimmed = spec.trim();
    trimmed.starts_with("catalog:")
        || trimmed.starts_with("npm:")
        || trimmed.starts_with("jsr:")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("git+")
        || trimmed.starts_with("git://")
        || trimmed.starts_with("github:")
        || trimmed.starts_with("gitlab:")
        || trimmed.starts_with("bitbucket:")
}

fn spec_links_to_workspace(ctx: &ResolveContext<'_>, pkg_name: &str, spec: &str) -> bool {
    let trimmed = spec.trim();
    if is_workspace_or_local_protocol(trimmed) {
        return true;
    }
    if is_explicit_external_protocol(trimmed) {
        return false;
    }
    if trimmed.starts_with("patch:") {
        return trimmed.contains("workspace:");
    }
    if is_wildcard_range(trimmed) {
        return true;
    }
    let mut has_manifest = false;
    for target in ctx.package_manifests.manifests_named(pkg_name) {
        has_manifest = true;
        if target
            .package_json
            .version
            .as_deref()
            .is_some_and(|version| npm_semver_range_matches(version, trimmed))
        {
            return true;
        }
    }
    !has_manifest
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use fallow_types::discover::FileId;
    use rustc_hash::{FxHashMap, FxHashSet};

    use super::*;
    use crate::resolve::package_manifests::PackageManifests;
    use crate::resolve::types::{CanonicalizeCache, PackageManifestInfo, TsconfigCache};

    fn make_manifest(root: &str, json: &str) -> PackageManifestInfo {
        let package_json =
            fallow_config::PackageJson::parse(json).expect("valid test package.json");
        let name = package_json.name.clone();
        let path = PathBuf::from(root);
        PackageManifestInfo {
            root: path.clone(),
            canonical_root: path,
            name,
            package_json,
            deno_import_map: Vec::new(),
        }
    }

    fn with_ctx(
        manifests_vec: Vec<PackageManifestInfo>,
        raw_files: &[(PathBuf, FileId)],
        f: impl FnOnce(&ResolveContext<'_>),
    ) {
        let manifests = PackageManifests::new(manifests_vec);
        let mut workspace_roots: FxHashMap<&str, &Path> = FxHashMap::default();
        for manifest in manifests.iter().skip(1) {
            if let Some(name) = manifest.name.as_deref() {
                workspace_roots.insert(name, manifest.canonical_root.as_path());
            }
        }
        let mut raw_path_to_id: FxHashMap<&Path, FileId> = FxHashMap::default();
        for (path, file_id) in raw_files {
            raw_path_to_id.insert(path.as_path(), *file_id);
        }
        let path_to_id: FxHashMap<&Path, FileId> = FxHashMap::default();
        let condition_names = vec![
            "development".to_string(),
            "import".to_string(),
            "default".to_string(),
        ];
        let resolver = crate::read_trace::Resolver::new(oxc_resolver::ResolveOptions::default());
        let script_resolver = crate::resolve::specifier::create_script_resolver(&resolver);
        let tsconfig_errors = std::sync::Mutex::new(FxHashSet::default());
        let tsconfig_cache = TsconfigCache::default();
        let canonicalize_cache = CanonicalizeCache::default();
        let ctx = ResolveContext {
            resolver: &resolver,
            script_resolver: &script_resolver,
            style_resolver: &resolver,
            extensions: &[],
            path_to_id: &path_to_id,
            raw_path_to_id: &raw_path_to_id,
            workspace_roots: &workspace_roots,
            package_manifests: &manifests,
            has_deno_import_maps: false,
            condition_names: &condition_names,
            path_aliases: &[],
            scoped_path_aliases: &[],
            scss_include_paths: &[],
            static_dir_mappings: &[],
            framework_static_dir_mappings: &[],
            root: &manifests[0].root,
            canonical_fallback: None,
            tsconfig_errors: &tsconfig_errors,
            tsconfig_cache: &tsconfig_cache,
            canonicalize_cache: &canonicalize_cache,
        };
        f(&ctx);
    }

    #[test]
    #[cfg_attr(miri, ignore = "filesystem metadata is blocked by Miri isolation")]
    fn explicit_registry_protocols_do_not_match_sibling_workspace_files() {
        let sb_index = PathBuf::from("/repo/apps/storybook/src/index.ts");
        for spec in [
            "catalog:",
            "catalog:storybook",
            "npm:storybook@^9.0.0",
            "jsr:@std/storybook@^1.0.0",
            "^9.0.0",
            "latest",
            "patch:storybook@npm%3A9.0.0#./patch",
        ] {
            let manifests = vec![
                make_manifest("/repo", r#"{"name":"root","private":true}"#),
                make_manifest(
                    "/repo/apps/storybook",
                    r#"{"name":"storybook","private":true,"version":"0.1.0","main":"src/index.ts"}"#,
                ),
                make_manifest(
                    "/repo/apps/web",
                    &format!(
                        r#"{{"name":"web","private":true,"devDependencies":{{"storybook":"{spec}"}}}}"#
                    ),
                ),
            ];
            with_ctx(manifests, &[(sb_index.clone(), FileId(1))], |ctx| {
                let from_web = Path::new("/repo/apps/web/src/helper.ts");
                assert!(
                    try_aliased_workspace_package_fallback(
                        ctx,
                        from_web,
                        "storybook",
                        StyleImport::None
                    )
                    .is_none(),
                    "spec `{spec}` must not fall back to apps/storybook/src/index.ts"
                );
                let result = resolve_failed_bare_package_specifier(
                    ctx,
                    from_web,
                    "storybook/test",
                    StyleImport::None,
                    false,
                );
                assert!(
                    matches!(result, ResolveResult::NpmPackage(ref pkg) if pkg == "storybook"),
                    "spec `{spec}` must resolve to NpmPackage(\"storybook\"), got {result:?}"
                );
            });
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "filesystem metadata is blocked by Miri isolation")]
    fn workspace_protocols_and_matching_semver_remain_workspace_targets() {
        let ui_index = PathBuf::from("/repo/packages/ui/src/index.ts");
        for spec in [
            "workspace:*",
            "workspace:^",
            "link:../ui",
            "file:../ui",
            "portal:../ui",
            "*",
            "1.0.0",
            "^1.0.0",
            "~1.0.0",
            "patch:@acme/ui@workspace:packages/ui#./fix.patch",
        ] {
            let manifests = vec![
                make_manifest("/repo", r#"{"name":"root","private":true}"#),
                make_manifest(
                    "/repo/packages/ui",
                    r#"{"name":"@acme/ui","version":"1.0.0","exports":{".":"./src/index.ts"}}"#,
                ),
                make_manifest(
                    "/repo/packages/app",
                    &format!(r#"{{"name":"@acme/app","dependencies":{{"@acme/ui":"{spec}"}}}}"#),
                ),
            ];
            with_ctx(manifests, &[(ui_index.clone(), FileId(2))], |ctx| {
                let from_app = Path::new("/repo/packages/app/src/index.ts");
                assert!(
                    matches!(
                        try_aliased_workspace_package_fallback(ctx, from_app, "@acme/ui", StyleImport::None),
                        Some(ResolveResult::InternalPackageModule {
                            file_id: FileId(2),
                            ref package_name,
                        }) if package_name == "@acme/ui"
                    ),
                    "spec `{spec}` must resolve workspace root entry"
                );
                let missing = resolve_failed_bare_package_specifier(
                    ctx,
                    from_app,
                    "@acme/ui/missing",
                    StyleImport::None,
                    false,
                );
                assert!(
                    matches!(missing, ResolveResult::Unresolvable(ref s) if s == "@acme/ui/missing"),
                    "spec `{spec}` must keep missing subpath unresolved, got {missing:?}"
                );
            });
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "filesystem metadata is blocked by Miri isolation")]
    fn self_shadowed_package_only_resolves_explicit_exports_internally() {
        let local_file = PathBuf::from("/repo/apps/storybook/src/local.ts");
        let root_index = PathBuf::from("/repo/apps/storybook/src/index.ts");
        let manifests = vec![
            make_manifest("/repo", r#"{"name":"root","private":true}"#),
            make_manifest(
                "/repo/apps/storybook",
                r#"{"name":"storybook","private":true,"version":"9.0.0","main":"src/index.ts","exports":{"./local":"./src/local.ts"},"devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
        ];
        with_ctx(
            manifests,
            &[(local_file, FileId(3)), (root_index, FileId(4))],
            |ctx| {
                let from_sb = Path::new("/repo/apps/storybook/src/manager.ts");
                let local = resolve_failed_bare_package_specifier(
                    ctx,
                    from_sb,
                    "storybook/local",
                    StyleImport::None,
                    false,
                );
                assert!(matches!(
                    local,
                    ResolveResult::InternalPackageModule {
                        file_id: FileId(3),
                        ..
                    }
                ));
                let external = resolve_failed_bare_package_specifier(
                    ctx,
                    from_sb,
                    "storybook/manager-api",
                    StyleImport::None,
                    false,
                );
                assert!(matches!(
                    external,
                    ResolveResult::NpmPackage(ref pkg) if pkg == "storybook"
                ));
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "filesystem metadata is blocked by Miri isolation")]
    fn self_shadowed_package_without_exports_does_not_resolve_main_for_root_import() {
        let root_index = PathBuf::from("/repo/apps/storybook/src/index.ts");
        let manifests = vec![
            make_manifest("/repo", r#"{"name":"root","private":true}"#),
            make_manifest(
                "/repo/apps/storybook",
                r#"{"name":"storybook","private":true,"main":"src/index.ts","devDependencies":{"storybook":"^9.0.0"}}"#,
            ),
        ];
        with_ctx(manifests, &[(root_index, FileId(4))], |ctx| {
            let from_sb = Path::new("/repo/apps/storybook/src/manager.ts");
            assert!(
                try_aliased_workspace_package_fallback(
                    ctx,
                    from_sb,
                    "storybook",
                    StyleImport::None
                )
                .is_none()
            );
            let external = resolve_failed_bare_package_specifier(
                ctx,
                from_sb,
                "storybook",
                StyleImport::None,
                false,
            );
            assert!(matches!(
                external,
                ResolveResult::NpmPackage(ref pkg) if pkg == "storybook"
            ));
        });
    }
}
