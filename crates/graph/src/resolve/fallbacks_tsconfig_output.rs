//! Map TypeScript build output paths back to source with the `rootDir` and
//! `outDir` of the tsconfig files of the package that owns the path, or with
//! a sibling source file of the same stem.

use std::path::{Component, Path, PathBuf};

use fallow_config::TsconfigOutputResolution;
use fallow_types::discover::FileId;

use super::{
    OUTPUT_DIRS, PackageManifestInfo, ResolveContext, ResolveResult, SOURCE_EXTS,
    lookup_internal_file_id, nearest_package_manifest, normalize_path_lexically,
    output_source_stem, pnpm_workspace_direct_path, resolve_package_map_target,
    safe_relative_package_source_path, try_pnpm_workspace_fallback, try_source_fallback,
    try_source_subpath,
};

/// Resolve a relative import of a build output file to its source file:
/// first through the tsconfig output mapping, then through a sibling source
/// file with the same stem.
pub(in crate::resolve) fn try_relative_output_source_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    try_relative_tsconfig_output_fallback(ctx, from_file, specifier)
        .or_else(|| try_output_extension_sibling_fallback(ctx, from_file, specifier))
}

/// Resolve a relative import into a TypeScript output directory to its source.
///
/// A script or a test can import the emitted file (`../lib/types/a.js`) of a
/// package whose tsconfig declares `rootDir` and `outDir`. The output is often
/// not on disk, and `outDir` can have any name. The tsconfig files of the
/// package that owns the target path map the output path to the source file.
fn try_relative_tsconfig_output_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let target = normalize_path_lexically(&from_file.parent()?.join(specifier));
    try_tsconfig_output_source(ctx, &target).map(ResolveResult::InternalModule)
}

/// Map a canonical resolved path outside the file set to a source file: the
/// generic output-directory mapping first, then the pnpm workspace store, then
/// the tsconfig or Svelte-package output mapping of the owning workspace
/// package.
pub(in crate::resolve) fn try_canonical_source_fallbacks(
    ctx: &ResolveContext<'_>,
    canonical: &Path,
) -> Option<FileId> {
    try_source_fallback(canonical, ctx.path_to_id)
        .or_else(|| try_pnpm_workspace_fallback(canonical, ctx.path_to_id, ctx.workspace_roots))
        .or_else(|| {
            let direct = pnpm_workspace_direct_path(canonical, ctx.workspace_roots)?;
            try_workspace_output_source(ctx, &direct)
        })
        .or_else(|| try_workspace_output_source(ctx, canonical))
}

/// Map build output that a workspace package resolves to (through a
/// `node_modules` symlink) back to its source file. A path inside
/// `node_modules` belongs to an installed package and is not mapped.
fn try_workspace_output_source(ctx: &ResolveContext<'_>, canonical: &Path) -> Option<FileId> {
    if canonical
        .components()
        .any(|component| component.as_os_str() == "node_modules")
    {
        return None;
    }
    try_tsconfig_output_source(ctx, canonical)
        .or_else(|| try_svelte_package_output_source(ctx, canonical))
}

/// Map a build output path of a `svelte-package` library to its source file
/// inside the package's lib directory (`kit.files.lib` from `svelte.config.*`
/// via the package's `$lib` alias, or `src/lib` by default).
pub(in crate::resolve) fn try_svelte_package_output_source(
    ctx: &ResolveContext<'_>,
    output_path: &Path,
) -> Option<FileId> {
    let manifest = nearest_package_manifest(ctx.package_manifests, output_path)?;
    try_svelte_package_output_source_for_manifest(ctx, manifest, output_path)
}

/// Map a build output path owned by `manifest` to its source file under the
/// package's Svelte lib directory (`kit.files.lib`, or `src/lib` by default).
pub(in crate::resolve) fn try_svelte_package_output_source_for_manifest(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
    output_path: &Path,
) -> Option<FileId> {
    let rel_lib_dir = svelte_package_lib_dir(ctx, manifest)?;
    let relative = [manifest.root.as_path(), manifest.canonical_root.as_path()]
        .into_iter()
        .find_map(|root| output_path.strip_prefix(root).ok())?;

    // `svelte-package` copies the lib folder into one output folder at the
    // package root, so only the first component is the output folder. A
    // deeper folder named `build` or `out` is part of the lib layout.
    let mut components = relative.components();
    let is_output_dir = matches!(
        components.next(),
        Some(Component::Normal(name)) if name.to_str().is_some_and(|name| OUTPUT_DIRS.contains(&name))
    );
    if !is_output_dir {
        return None;
    }
    let suffix = components.as_path();
    let file_name = suffix.file_name()?.to_str()?;
    let stem = output_source_stem(file_name);
    // `svelte-package` copies a component verbatim and emits
    // `Button.svelte.d.ts` for it, so both names point at `Button.svelte`.
    let component_name = file_name
        .strip_suffix(".d.ts")
        .filter(|name| name.ends_with(".svelte"))
        .or_else(|| file_name.ends_with(".svelte").then_some(file_name));

    for base in [&manifest.root, &manifest.canonical_root] {
        let lib_root = base.join(&rel_lib_dir);
        let source_dir = match suffix.parent() {
            Some(parent) => lib_root.join(parent),
            None => lib_root,
        };

        if let Some(component_name) = component_name
            && let Some(file_id) = lookup_internal_file_id(ctx, &source_dir.join(component_name))
        {
            return Some(file_id);
        }

        for ext in SOURCE_EXTS {
            let candidate = source_dir.join(format!("{stem}.{ext}"));
            if let Some(file_id) = lookup_internal_file_id(ctx, &candidate) {
                return Some(file_id);
            }
        }

        // Preserve verbatim emitted assets copied from the lib folder, such as
        // `.svelte` components and hand-written `.d.ts` files.
        if let Some(file_id) = lookup_internal_file_id(ctx, &source_dir.join(file_name)) {
            return Some(file_id);
        }

        for ext in SOURCE_EXTS {
            let candidate = source_dir.join(stem).join(format!("index.{ext}"));
            if let Some(file_id) = lookup_internal_file_id(ctx, &candidate) {
                return Some(file_id);
            }
        }
    }

    None
}

/// Package-relative Svelte lib folder for `manifest`: `kit.files.lib` from the
/// package's `$lib` alias when configured, or `src/lib` by default for a
/// `svelte-package` library. Returns `None` for a package that is not a
/// `svelte-package` library, also when it is a `SvelteKit` app with a `$lib`
/// alias: the build output of an app is not a copy of its lib folder.
fn svelte_package_lib_dir(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
) -> Option<PathBuf> {
    if !manifest.package_json.is_svelte_package() {
        return None;
    }
    Some(svelte_lib_dir_from_aliases(ctx, manifest).unwrap_or_else(|| PathBuf::from("src/lib")))
}

fn svelte_lib_dir_from_aliases(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
) -> Option<PathBuf> {
    for prefix in ["$lib/", "$lib"] {
        if let Some(alias) = ctx
            .scoped_path_aliases
            .with_prefix_in_any_scope(prefix)
            .find(|alias| scope_matches_manifest(ctx, &alias.scope, manifest))
        {
            let relative = Path::new(&alias.replacement)
                .strip_prefix(&alias.scope)
                .ok()
                .and_then(Path::to_str)
                .and_then(safe_relative_package_source_path)?;
            return Some(relative.to_path_buf());
        }
    }

    let is_root_manifest = [manifest.root.as_path(), manifest.canonical_root.as_path()]
        .contains(&ctx.root)
        || ctx
            .canonicalize_cache
            .get(ctx.root)
            .is_some_and(|canonical_root| canonical_root == manifest.canonical_root);
    if is_root_manifest {
        for prefix in ["$lib/", "$lib"] {
            if let Some((_, replacement)) = ctx.path_aliases.iter().find(|(p, _)| p == prefix) {
                let relative = safe_relative_package_source_path(replacement)?;
                return Some(relative.to_path_buf());
            }
        }
    }

    None
}

fn scope_matches_manifest(
    ctx: &ResolveContext<'_>,
    scope: &str,
    manifest: &PackageManifestInfo,
) -> bool {
    let scope_root = ctx.root.join(scope);
    scope_root == manifest.root
        || scope_root == manifest.canonical_root
        || ctx
            .canonicalize_cache
            .get(&scope_root)
            .is_some_and(|canonical| canonical == manifest.canonical_root)
}

/// Map a build output path of a project package to its source file with the
/// `rootDir` and `outDir` of the tsconfig files of that package.
///
/// The output path does not need to exist on disk. With `rootDir: "./"`, `tsc`
/// emits `src/index.ts` as `dist/src/index.js`, which the generic
/// output-directory mapping does not cover.
pub(in crate::resolve) fn try_tsconfig_output_source(
    ctx: &ResolveContext<'_>,
    output_path: &Path,
) -> Option<FileId> {
    let manifest = nearest_package_manifest(ctx.package_manifests, output_path)?;
    let output_map = ctx.tsconfig_cache.output_map(&manifest.root);
    let TsconfigOutputResolution::Resolved(source) =
        output_map.resolve_source_for_output_path(output_path, SOURCE_EXTS)
    else {
        return None;
    };
    lookup_internal_file_id(ctx, &source)
}

/// The output extensions that a package subpath without an extension can name.
const OUTPUT_SUBPATH_EXTS: &[&str] = &["js", "mjs", "cjs", "jsx"];

/// Resolve a package subpath (empty for the package root) through the source
/// layout of the package, then through the output-to-source mapping.
pub(in crate::resolve) fn try_package_source_or_output(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
    subpath: &str,
) -> Option<FileId> {
    try_source_subpath(ctx, manifest, Path::new(subpath))
        .or_else(|| try_output_subpath_source(ctx, manifest, subpath))
}

/// Map a package subpath that names build output to its source file.
///
/// The package root (an empty `subpath`) maps through `main`, then through
/// `types` and `typings`. TypeScript resolves a package that has only a
/// declaration entry, such as a native module that ships its specification
/// file.
///
/// A deep import such as `pkg/dist/util` names the output file `dist/util.js`
/// or `dist/util/index.js`. Node resolves these paths at run time, so they
/// get the same output-to-source mapping as a package map target.
fn try_output_subpath_source(
    ctx: &ResolveContext<'_>,
    manifest: &PackageManifestInfo,
    subpath: &str,
) -> Option<FileId> {
    let resolve = |target: &str| resolve_package_map_target(ctx, manifest, target, None);
    if subpath.is_empty() {
        let package_json = &manifest.package_json;
        return [
            &package_json.main,
            &package_json.svelte,
            &package_json.types,
            &package_json.typings,
        ]
        .into_iter()
        .flatten()
        .filter(|entry| safe_relative_package_source_path(entry).is_some())
        .find_map(|entry| resolve(&format!("./{}", entry.trim_start_matches("./"))));
    }
    safe_relative_package_source_path(subpath)?;
    let has_output_extension = Path::new(subpath)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| OUTPUT_SUBPATH_EXTS.contains(&ext));
    if has_output_extension {
        return resolve(&format!("./{subpath}"));
    }
    resolve(&format!("./{subpath}.js")).or_else(|| resolve(&format!("./{subpath}/index.js")))
}

/// The source extensions of the files that a bundler compiles. TypeScript
/// itself maps `.cjs` only to `.cts` and `.mjs` only to `.mts`, and the
/// resolver already applies that mapping.
const COMPILED_SOURCE_EXTS: &[&str] = &["ts", "tsx", "mts", "cts"];

/// The output extensions that a bundler can give a compiled source file.
const OUTPUT_EXTS: &[&str] = &["cjs", "mjs"];

/// Resolve `./name.cjs` or `./name.mjs` to a sibling TypeScript source file.
///
/// A bundler can compile `src/loader.ts` and `src/app.ts` into one output
/// folder as `loader.cjs` and `app.cjs`. The loader then loads `./app.cjs`,
/// which exists only in the output folder. This fallback applies only when
/// the importer is a compiled source file, the target is not on disk, and a
/// source file with the same stem is in the same folder as the target.
///
/// The fallback does not read the bundler or the tsconfig module settings. A
/// project that builds with plain `tsc` emits `x.js` for `x.ts`, so there
/// `./x.mjs` fails at run time. TypeScript reports that import as TS2307.
fn try_output_extension_sibling_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    if !has_extension(from_file, COMPILED_SOURCE_EXTS) {
        return None;
    }
    let target = normalize_path_lexically(&from_file.parent()?.join(specifier));
    if !has_extension(&target, OUTPUT_EXTS) {
        return None;
    }
    COMPILED_SOURCE_EXTS
        .iter()
        .find_map(|ext| lookup_internal_file_id(ctx, &target.with_extension(ext)))
        .map(ResolveResult::InternalModule)
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| extensions.contains(&ext))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::discover::FileId;

    use super::super::tests::with_package_map_ctx;
    use super::super::{resolve_package_map_target, resolve_package_map_targets};

    #[test]
    #[cfg_attr(miri, ignore)]
    fn package_map_targets_use_first_reachable_target() {
        let root = PathBuf::from("/project");
        let src_path = root.join("src/feature.ts");
        let targets = vec![
            "./dist/missing.js".to_string(),
            "./src/feature.ts".to_string(),
        ];

        with_package_map_ctx(
            root,
            Some("pkg"),
            fallow_config::PackageJson::default(),
            &[(src_path, FileId(9))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_targets(ctx, manifest, &targets, None),
                    Some(FileId(9))
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn package_map_lib_mapping_ignores_lib_above_package_root() {
        let root = PathBuf::from("/project/packages/lib");
        let outer_src = PathBuf::from("/project/packages/src/index.ts");

        with_package_map_ctx(
            root,
            Some("pkg"),
            fallow_config::PackageJson::default(),
            &[(outer_src, FileId(5))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./index.js", None),
                    None
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_dist_target_maps_to_src_lib_by_default() {
        let root = PathBuf::from("/project/packages/ui");
        let index_src = root.join("src/lib/index.ts");
        let button_svelte = root.join("src/lib/components/Button.svelte");
        let package_json = fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            exports: Some(serde_json::json!({
                ".": {
                    "types": "./dist/index.d.ts",
                    "svelte": "./dist/index.js"
                },
                "./Button.svelte": {
                    "svelte": "./dist/components/Button.svelte"
                }
            })),
            ..Default::default()
        };

        with_package_map_ctx(
            root.clone(),
            Some("@acme/ui"),
            package_json,
            &[(index_src, FileId(11)), (button_svelte, FileId(12))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/index.d.ts", None),
                    Some(FileId(11))
                );
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/index.js", None),
                    Some(FileId(11))
                );
                assert_eq!(
                    resolve_package_map_target(
                        ctx,
                        manifest,
                        "./dist/components/Button.svelte",
                        None,
                    ),
                    Some(FileId(12))
                );
                assert_eq!(
                    super::try_canonical_source_fallbacks(ctx, &root.join("dist/index.js")),
                    Some(FileId(11))
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn non_svelte_package_dist_target_does_not_map_to_src_lib() {
        let root = PathBuf::from("/project/packages/plain");
        let lib_index = root.join("src/lib/index.ts");
        let package_json = fallow_config::PackageJson {
            name: Some("@acme/plain".to_string()),
            exports: Some(serde_json::json!({
                ".": {
                    "import": "./dist/index.js"
                }
            })),
            ..Default::default()
        };

        with_package_map_ctx(
            root.clone(),
            Some("@acme/plain"),
            package_json,
            &[(lib_index, FileId(21))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/index.js", None),
                    None
                );
                assert_eq!(
                    super::try_canonical_source_fallbacks(ctx, &root.join("dist/index.js")),
                    None
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_prefers_src_over_src_lib_when_both_exist() {
        let root = PathBuf::from("/project/packages/ui");
        let src_index = root.join("src/index.ts");
        let lib_index = root.join("src/lib/index.ts");
        let package_json = fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            exports: Some(serde_json::json!({
                ".": {
                    "types": "./dist/index.d.ts",
                    "svelte": "./dist/index.js"
                }
            })),
            ..Default::default()
        };

        with_package_map_ctx(
            root,
            Some("@acme/ui"),
            package_json,
            &[(src_index, FileId(31)), (lib_index, FileId(32))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/index.js", None),
                    Some(FileId(31))
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_top_level_svelte_field_and_svelte_only_exports_resolve() {
        let root = PathBuf::from("/project/packages/ui");
        let index_src = root.join("src/lib/index.ts");
        let button_src = root.join("src/lib/Button.svelte");

        let top_level_pkg = fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            svelte: Some("./dist/index.js".to_string()),
            ..Default::default()
        };
        with_package_map_ctx(
            root.clone(),
            Some("@acme/ui"),
            top_level_pkg,
            &[(index_src.clone(), FileId(41))],
            |ctx, manifest, _| {
                assert_eq!(
                    super::try_package_source_or_output(ctx, manifest, ""),
                    Some(FileId(41))
                );
            },
        );

        let exports_only_svelte = fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            exports: Some(serde_json::json!({
                ".": { "svelte": "./dist/index.js" },
                "./Button.svelte": { "svelte": "./dist/Button.svelte" }
            })),
            ..Default::default()
        };
        with_package_map_ctx(
            root,
            Some("@acme/ui"),
            exports_only_svelte,
            &[(index_src, FileId(41)), (button_src, FileId(42))],
            |ctx, _, _| {
                assert!(matches!(
                    super::super::try_workspace_package_fallback(
                        ctx,
                        "@acme/ui",
                        crate::resolve::style_context::StyleLookup::Script
                    ),
                    Some(super::ResolveResult::InternalPackageModule {
                        file_id: FileId(41),
                        ..
                    })
                ));
                assert!(matches!(
                    super::super::try_workspace_package_fallback(
                        ctx,
                        "@acme/ui/Button.svelte",
                        crate::resolve::style_context::StyleLookup::Script,
                    ),
                    Some(super::ResolveResult::InternalPackageModule {
                        file_id: FileId(42),
                        ..
                    })
                ));
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_uses_scoped_dollar_lib_alias_and_pnpm_store_path() {
        let project_root = PathBuf::from("/project");
        let ws_root = project_root.join("packages/ui");
        let custom_index = ws_root.join("src/components/index.ts");
        let package_json = fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            exports: Some(serde_json::json!({
                ".": {
                    "types": "./dist/index.d.ts",
                    "svelte": "./dist/index.js"
                }
            })),
            ..Default::default()
        };

        let manifest = super::PackageManifestInfo {
            root: ws_root.clone(),
            canonical_root: ws_root.clone(),
            name: Some("@acme/ui".to_string()),
            package_json,
            deno_import_map: Vec::new(),
        };
        let manifests = super::super::PackageManifests::new(vec![manifest]);
        let mut path_to_id = rustc_hash::FxHashMap::default();
        path_to_id.insert(custom_index.as_path(), FileId(51));
        let mut workspace_roots = rustc_hash::FxHashMap::default();
        workspace_roots.insert("@acme/ui", ws_root.as_path());
        let scoped_aliases = vec![crate::resolve::ScopedPathAlias {
            scope: "packages/ui".to_string(),
            prefix: "$lib/".to_string(),
            replacement: "packages/ui/src/components".to_string(),
            fallback_scope: None,
        }];
        let condition_names = crate::resolve::react_native::build_condition_names(&[], &[]);
        let resolver = crate::read_trace::Resolver::new(oxc_resolver::ResolveOptions::default());
        let script_resolver = crate::resolve::specifier::create_script_resolver(&resolver);
        let tsconfig_errors = std::sync::Mutex::new(rustc_hash::FxHashSet::default());
        let tsconfig_cache = crate::resolve::types::TsconfigCache::default();
        let canonicalize_cache = crate::resolve::types::CanonicalizeCache::default();
        let ctx = super::ResolveContext {
            resolver: &resolver,
            script_resolver: &script_resolver,
            style_resolvers: &crate::resolve::style_context::StyleResolvers::new(&[], &[]),
            stylesheet_ids: &crate::resolve::style_context::StylesheetIds::default(),
            extensions: &[],
            path_to_id: &path_to_id,
            raw_path_to_id: &path_to_id,
            workspace_roots: &workspace_roots,
            package_manifests: &manifests,
            has_deno_import_maps: false,
            condition_names: &condition_names,
            path_aliases: &[],
            scoped_path_aliases: &crate::resolve::scoped_aliases::ScopedAliases::new(
                &project_root,
                &scoped_aliases,
            ),
            scss_include_paths: &[],
            style_load_paths: &[],
            static_dir_mappings: &[],
            framework_static_dir_mappings: &[],
            root: &project_root,
            canonical_fallback: None,
            tsconfig_errors: &tsconfig_errors,
            tsconfig_cache: &tsconfig_cache,
            canonicalize_cache: &canonicalize_cache,
        };

        assert_eq!(
            resolve_package_map_target(&ctx, &manifests[0], "./dist/index.js", None),
            Some(FileId(51))
        );
        let pnpm_path = project_root
            .join("node_modules/.pnpm/@acme+ui@1.0.0/node_modules/@acme/ui/dist/index.js");
        assert_eq!(
            super::try_canonical_source_fallbacks(&ctx, &pnpm_path),
            Some(FileId(51))
        );
    }

    fn svelte_ui_package(exports: serde_json::Value) -> fallow_config::PackageJson {
        fallow_config::PackageJson {
            name: Some("@acme/ui".to_string()),
            exports: Some(exports),
            ..Default::default()
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_keeps_lib_subfolder_named_like_an_output_dir() {
        let root = PathBuf::from("/project/packages/ui");
        let nested = root.join("src/lib/build/Card.ts");
        let top = root.join("src/lib/Card.ts");
        let deep = root.join("src/lib/utils/out/x.ts");
        let package_json = svelte_ui_package(serde_json::json!({
            ".": { "svelte": "./dist/index.js" }
        }));

        with_package_map_ctx(
            root,
            Some("@acme/ui"),
            package_json,
            &[(nested, FileId(61)), (top, FileId(62)), (deep, FileId(63))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/build/Card.js", None),
                    Some(FileId(61))
                );
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/utils/out/x.js", None),
                    Some(FileId(63))
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn svelte_package_component_target_prefers_the_component_over_a_same_stem_module() {
        let root = PathBuf::from("/project/packages/ui");
        let module = root.join("src/lib/Button.ts");
        let component = root.join("src/lib/Button.svelte");
        let package_json = svelte_ui_package(serde_json::json!({
            ".": { "svelte": "./dist/index.js" },
            "./Button.svelte": {
                "types": "./dist/Button.svelte.d.ts",
                "svelte": "./dist/Button.svelte"
            }
        }));

        with_package_map_ctx(
            root,
            Some("@acme/ui"),
            package_json,
            &[(module, FileId(71)), (component, FileId(72))],
            |ctx, manifest, _| {
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/Button.svelte", None),
                    Some(FileId(72))
                );
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/Button.svelte.d.ts", None),
                    Some(FileId(72))
                );
                assert_eq!(
                    resolve_package_map_target(ctx, manifest, "./dist/Button.js", None),
                    Some(FileId(71))
                );
            },
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn sveltekit_app_build_output_does_not_map_to_src_lib() {
        let root = PathBuf::from("/project/app");
        let handler = root.join("src/lib/handler.ts");
        let package_json = fallow_config::PackageJson {
            name: Some("app".to_string()),
            ..Default::default()
        };
        let aliases = [
            ("$lib/".to_string(), "src/lib".to_string()),
            ("$lib".to_string(), "src/lib".to_string()),
        ];

        super::super::tests::with_package_map_ctx_aliases(
            root.clone(),
            Some("app"),
            package_json,
            &[(handler, FileId(81))],
            &aliases,
            |ctx, _, _| {
                assert_eq!(
                    super::try_canonical_source_fallbacks(ctx, &root.join("build/handler.js")),
                    None
                );
            },
        );
    }
}
