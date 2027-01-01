use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use rustc_hash::{FxHashMap, FxHashSet};

use super::package_manifests::PackageManifests;
use super::types::{CanonicalizeCache, ResolveContext, TsconfigCache};
use super::{react_native, specifier};

#[cfg(not(miri))]
#[test]
fn platform_variant_import_of_its_base_resolves_to_the_base_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = &dunce::canonicalize(temp.path()).unwrap();
    let base = root.join("Badge.tsx");
    let ios = root.join("Badge.ios.tsx");
    let android_only = root.join("Chip.android.tsx");
    let index = root.join("index.ts");
    for path in [&base, &ios, &android_only, &index] {
        std::fs::write(path, "export const value = 1;").unwrap();
    }

    let plugins = vec!["react-native".to_string()];
    let resolver = specifier::create_resolver(root, &plugins, &[]);
    let script_resolver = specifier::create_script_resolver(&resolver);
    let style_resolvers = crate::resolve::style_context::StyleResolvers::new(&plugins, &[]);
    let extensions = react_native::build_extensions(&plugins);
    let path_to_id: FxHashMap<&Path, FileId> = [
        (base.as_path(), FileId(1)),
        (ios.as_path(), FileId(2)),
        (android_only.as_path(), FileId(3)),
        (index.as_path(), FileId(4)),
    ]
    .into_iter()
    .collect();
    let raw_path_to_id = FxHashMap::default();
    let workspace_roots = FxHashMap::default();
    let condition_names = react_native::build_condition_names(&plugins, &[]);
    let tsconfig_errors = std::sync::Mutex::new(FxHashSet::default());
    let tsconfig_cache = TsconfigCache::default();
    let canonicalize_cache = CanonicalizeCache::default();
    let ctx = ResolveContext {
        resolver: &resolver,
        script_resolver: &script_resolver,
        style_resolvers: &style_resolvers,
        stylesheet_ids: &crate::resolve::style_context::StylesheetIds::default(),
        extensions: &extensions,
        path_to_id: &path_to_id,
        raw_path_to_id: &raw_path_to_id,
        workspace_roots: &workspace_roots,
        package_manifests: &PackageManifests::default(),
        has_deno_import_maps: false,
        condition_names: &condition_names,
        path_aliases: &[],
        scoped_path_aliases: &crate::resolve::scoped_aliases::ScopedAliases::default(),
        scss_include_paths: &[],
        style_load_paths: &[],
        static_dir_mappings: &[],
        framework_static_dir_mappings: &[],
        root,
        canonical_fallback: None,
        tsconfig_errors: &tsconfig_errors,
        tsconfig_cache: &tsconfig_cache,
        canonicalize_cache: &canonicalize_cache,
    };

    let resolve = |from: &Path, spec: &str| {
        specifier::resolve_specifier(&ctx, from, spec, StyleImport::None).internal_file_id()
    };
    assert_eq!(
        resolve(&ios, "./Badge"),
        Some(FileId(1)),
        "a platform variant that imports its own base specifier must reach the base file"
    );
    assert_eq!(
        resolve(&index, "./Badge"),
        Some(FileId(2)),
        "other importers keep the Metro platform-extension resolution"
    );
    assert_eq!(
        resolve(&ios, "./Badge.ios"),
        Some(FileId(2)),
        "a specifier that names the platform variant keeps its explicit target"
    );
    assert_eq!(
        resolve(&android_only, "./Chip"),
        Some(FileId(3)),
        "without a base file the original resolution stays"
    );
}
