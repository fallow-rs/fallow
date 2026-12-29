//! The parts of the graph cache key that come from the run options, the
//! entry points and the plugin results. `build_graph_cache_manifest` in the
//! crate root combines them with the source fingerprints.

use rustc_hash::FxHashSet;

use crate::{discover, graph, plugins, resolution_inputs, resolve};
use fallow_config::ResolvedConfig;

/// The resolver input that the plugin results give, with no modules, files
/// or workspaces. Import resolution and [`plugin_config_hash`] both read the
/// plugin results through this function. The external stylesheet scanner
/// builds its own input from a subset of the same fields.
pub fn plugin_resolve_input<'a>(
    plugin_result: &'a plugins::AggregatedPluginResult,
    root: &'a std::path::Path,
    extra_conditions: &'a [String],
) -> resolve::ResolveAllImportsInput<'a> {
    resolve::ResolveAllImportsInput {
        modules: &[],
        files: &[],
        workspaces: &[],
        active_plugins: &plugin_result.active_plugins,
        path_aliases: &plugin_result.path_aliases,
        scoped_path_aliases: &plugin_result.scoped_path_aliases,
        wildcard_aliases: &plugin_result.wildcard_aliases,
        auto_imports: &plugin_result.auto_imports,
        jsx_import_sources: &plugin_result.jsx_import_sources,
        scss_include_paths: &plugin_result.scss_include_paths,
        style_load_paths: &plugin_result.style_load_paths,
        static_dir_mappings: &plugin_result.static_dir_mappings,
        framework_static_dir_mappings: &plugin_result.framework_static_dir_mappings,
        root,
        extra_conditions,
        discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks::Unknown,
        record_cache_probes: true,
    }
}

/// Hash the resolver-affecting options: the extraction config hash, the
/// user-supplied resolve `conditions`, and the resolver input files and
/// workspace names (see [`resolution_inputs::resolution_inputs`]).
///
/// The second value holds the resolver input files that the hash covers.
///
/// The source manifest fingerprints source files only. A `package.json`
/// `imports` map, a workspace rename, a Deno import map or a discovered
/// `tsconfig.json` can move an import target without a source edit, so their
/// content keys the mode too. A config above the root is keyed with `../`
/// steps, so its path does not bring the absolute root back into the hash.
///
/// The project root is deliberately NOT hashed. It is not a resolver option:
/// it is where the project happens to sit, and hashing it meant a container
/// job, a matrix over roots, or a copied worktree could never reuse a cache it
/// had fully decoded. Every path this mode covers is hashed root-relative
/// instead.
///
/// `cache_config_hash` covers external plugin names and custom flag settings.
/// `keepExportTags` keys the mode too: the graph build credits re-exports
/// through the visibility tags that the key keeps.
/// [`plugin_config_hash`] includes tsconfig-derived aliases through [`hash_path_aliases`].
///
/// `production` and `ignore_patterns` intentionally stay out of this hash:
/// they shape discovery, so changed file sets already miss through stable file
/// keys and source fingerprints in the manifest.
pub fn resolver_options_hash(
    config: &ResolvedConfig,
    workspaces: &[fallow_config::WorkspaceInfo],
    files: &[discover::DiscoveredFile],
    discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks,
) -> (u64, rustc_hash::FxHashSet<std::path::PathBuf>) {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    config.cache_config_hash.hash(&mut hasher);
    config.resolve.conditions.hash(&mut hasher);
    config.keep_export_tags.canonical().hash(&mut hasher);
    let (inputs_hash, input_files) =
        resolution_inputs::resolution_inputs(&config.root, workspaces, files);
    inputs_hash.hash(&mut hasher);
    hash_discovered_symlinks(&config.root, files, discovered_symlinks, &mut hasher);
    (hasher.finish(), input_files)
}

/// Hash discovered source symlink targets root-relative so retargeting a
/// symlink invalidates the graph cache even when the old and new targets have
/// identical content, while relocating a checkout preserves cache hits.
fn hash_discovered_symlinks(
    root: &std::path::Path,
    files: &[discover::DiscoveredFile],
    discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;

    let mut pairs: Vec<(String, String)> = match discovered_symlinks {
        fallow_types::discover::DiscoveredSymlinks::Known(targets) => {
            if targets.is_empty() {
                0usize.hash(hasher);
                return;
            }
            let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            targets
                .iter()
                .map(|(link_path, canonical_target)| {
                    (
                        root_relative_key(root, link_path),
                        root_relative_key(&canonical_root, dunce::simplified(canonical_target)),
                    )
                })
                .collect()
        }
        fallow_types::discover::DiscoveredSymlinks::Unknown => {
            let mut canonical_root: Option<std::path::PathBuf> = None;
            files
                .iter()
                .filter_map(|file| {
                    let meta = std::fs::symlink_metadata(&file.path).ok()?;
                    if !meta.file_type().is_symlink() {
                        return None;
                    }
                    let target = dunce::canonicalize(&file.path).ok()?;
                    let canon_root = canonical_root.get_or_insert_with(|| {
                        dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
                    });
                    Some((
                        root_relative_key(root, &file.path),
                        root_relative_key(canon_root, &target),
                    ))
                })
                .collect()
        }
    };
    pairs.sort_unstable();
    pairs.len().hash(hasher);
    for pair in &pairs {
        pair.hash(hasher);
    }
}

/// Render `path` the way every graph-cache mode hash spells a path: relative to
/// the project root where possible, with forward slashes, so an identical
/// project under a different absolute path hashes identically.
fn root_relative_key(root: &std::path::Path, path: &std::path::Path) -> String {
    fallow_types::discover::host_path_text(path.strip_prefix(root).unwrap_or(path))
}

/// Hash the entry-point set (sorted root-relative paths per role) so any change
/// in reachability roots misses the cache. The declaration seeding overrides
/// (unseeded orphan declarations and seeded ambient `.ts`/`.tsx` scripts) are
/// reachability roots too: they depend on package.json, tsconfig and sibling
/// files the manifest does not track.
/// `consumer_checked` holds the entry points that `includeEntryExports`
/// covers: their `export *` lines credit fewer names in the graph. The
/// fixture-only and fixture-like entry files are hashed too,
/// because the graph build checks the exports of each one that a module
/// imports.
pub fn entry_points_hash(
    entry_points: &discover::CategorizedEntryPoints,
    files: &[discover::DiscoveredFile],
    declaration_seeding: &graph::DeclarationSeeding,
    consumer_checked: &FxHashSet<discover::FileId>,
    root: &std::path::Path,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    let roles = [
        &entry_points.all,
        &entry_points.runtime,
        &entry_points.test,
        &entry_points.support,
    ];
    for role in roles {
        let mut keys: Vec<String> = role
            .iter()
            .map(|ep| root_relative_key(root, &ep.path))
            .collect();
        keys.sort_unstable();
        keys.len().hash(&mut hasher);
        for key in keys {
            key.hash(&mut hasher);
        }
    }
    let excluded = entry_points.production_excluded();
    excluded.len().hash(&mut hasher);
    for path in excluded {
        root_relative_key(root, path).hash(&mut hasher);
    }
    for paths in [
        entry_points.fixture_only(),
        entry_points.fixture_like_only(),
    ] {
        paths.len().hash(&mut hasher);
        for path in paths {
            root_relative_key(root, path).hash(&mut hasher);
        }
    }
    for set in [
        &declaration_seeding.unseeded_declarations,
        &declaration_seeding.seeded_ambient_scripts,
    ] {
        let mut keys: Vec<String> = files
            .iter()
            .filter(|file| set.contains(&file.id))
            .map(|file| root_relative_key(root, &file.path))
            .collect();
        keys.sort_unstable();
        keys.len().hash(&mut hasher);
        for key in keys {
            key.hash(&mut hasher);
        }
    }
    let mut checked: Vec<String> = files
        .iter()
        .filter(|file| consumer_checked.contains(&file.id))
        .map(|file| root_relative_key(root, &file.path))
        .collect();
    checked.sort_unstable();
    checked.len().hash(&mut hasher);
    for key in checked {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

/// Hash the plugin-derived graph-affecting configuration, with every path
/// spelled root-relative.
///
/// The hash reads the plugin results through [`plugin_resolve_input`], the
/// same view that import resolution gets. The destructure names each field of
/// `ResolveAllImportsInput`. A new resolver field does not compile until this
/// function hashes it, or ignores it with a comment that names its key.
///
/// The resolver does not read the entry patterns, setup files and always-used
/// files. They reach the graph through the entry points, which
/// [`entry_points_hash`] keys.
pub fn plugin_config_hash(
    plugin_result: &plugins::AggregatedPluginResult,
    root: &std::path::Path,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let resolve::ResolveAllImportsInput {
        // The manifest keys the files and modules. `resolver_options_hash`
        // keys the workspaces and the conditions.
        modules: _,
        files: _,
        workspaces: _,
        extra_conditions: _,
        // `resolver_options_hash` keys discovered source symlink targets.
        // Probe-recording flags do not alter resolved targets.
        discovered_symlinks: _,
        record_cache_probes: _,
        // Each path below is hashed root-relative, so the root stays out.
        root: _,
        active_plugins,
        path_aliases,
        scoped_path_aliases,
        wildcard_aliases,
        auto_imports,
        jsx_import_sources,
        scss_include_paths,
        style_load_paths,
        static_dir_mappings,
        framework_static_dir_mappings,
    } = plugin_resolve_input(plugin_result, root, &[]);
    let mut hasher = rustc_hash::FxHasher::default();

    hash_active_plugins(active_plugins, &mut hasher);
    hash_path_aliases(path_aliases, root, &mut hasher);
    hash_scoped_path_aliases(scoped_path_aliases, root, &mut hasher);
    hash_wildcard_aliases(wildcard_aliases, root, &mut hasher);

    let mut auto_imports: Vec<AutoImportHashKey<'_>> = auto_imports
        .iter()
        .map(|rule| {
            let mut scope: Vec<String> = rule
                .scope
                .iter()
                .map(|scope_root| root_relative_key(root, scope_root))
                .collect();
            scope.sort_unstable();
            (
                rule.name.as_str(),
                root_relative_key(root, &rule.source),
                auto_import_kind_rank(rule.kind),
                scope,
            )
        })
        .collect();
    auto_imports.sort_unstable();
    auto_imports.len().hash(&mut hasher);
    for key in &auto_imports {
        key.hash(&mut hasher);
    }

    fn sorted(patterns: &[String]) -> Vec<&str> {
        let mut patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
        patterns.sort_unstable();
        patterns
    }
    let mut jsx_import_sources: Vec<(&str, String, Vec<&str>, Vec<&str>)> = jsx_import_sources
        .iter()
        .map(|rule| {
            (
                rule.source.as_str(),
                root_relative_key(root, &rule.config_dir),
                sorted(&rule.include),
                sorted(&rule.exclude),
            )
        })
        .collect();
    jsx_import_sources.sort_unstable();
    jsx_import_sources.dedup();
    jsx_import_sources.len().hash(&mut hasher);
    for key in &jsx_import_sources {
        key.hash(&mut hasher);
    }

    let mut scss_include_paths: Vec<String> = scss_include_paths
        .iter()
        .map(|path| root_relative_key(root, path))
        .collect();
    scss_include_paths.sort_unstable();
    scss_include_paths.len().hash(&mut hasher);
    for path in scss_include_paths {
        path.hash(&mut hasher);
    }

    hash_style_load_paths(style_load_paths, root, &mut hasher);

    hash_static_dir_mappings(static_dir_mappings, root, &mut hasher);
    hash_static_dir_mappings(framework_static_dir_mappings, root, &mut hasher);

    hasher.finish()
}

/// Hash the load paths of the bundler configs. The order of the directories is
/// the lookup order, so it stays.
fn hash_style_load_paths(
    configs: &[resolve::StyleLoadPaths],
    root: &std::path::Path,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;
    let mut keys: Vec<_> = configs
        .iter()
        .map(|config| {
            let dirs: Vec<String> = config
                .dirs
                .iter()
                .map(|dir| root_relative_key(root, dir))
                .collect();
            (
                root_relative_key(root, &config.config_dir),
                config.syntax,
                dirs,
                config.has_unknown_dirs,
            )
        })
        .collect();
    keys.sort_unstable();
    keys.len().hash(hasher);
    for key in keys {
        key.hash(hasher);
    }
}

/// Hash `(directory, mount)` pairs sorted, with each directory root-relative.
fn hash_static_dir_mappings(
    mappings: &[(std::path::PathBuf, String)],
    root: &std::path::Path,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;
    let mut keys: Vec<(String, &str)> = mappings
        .iter()
        .map(|(from_dir, mount)| (root_relative_key(root, from_dir), mount.as_str()))
        .collect();
    keys.sort_unstable();
    keys.len().hash(hasher);
    for (from_dir, mount) in keys {
        from_dir.hash(hasher);
        mount.hash(hasher);
    }
}

fn hash_active_plugins(active_plugins: &[String], hasher: &mut rustc_hash::FxHasher) {
    use std::hash::Hash;
    let mut active: Vec<&str> = active_plugins.iter().map(String::as_str).collect();
    active.sort_unstable();
    active.len().hash(hasher);
    for name in active {
        name.hash(hasher);
    }
}

/// Hash tsconfig- and plugin-derived path aliases. Replacements are absolute
/// filesystem paths, so they are spelled root-relative like every other path in
/// the mode hash.
fn hash_path_aliases(
    path_aliases: &[(String, String)],
    root: &std::path::Path,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;
    let mut aliases: Vec<(&str, String)> = path_aliases
        .iter()
        .map(|(prefix, replacement)| {
            (
                prefix.as_str(),
                root_relative_key(root, std::path::Path::new(replacement)),
            )
        })
        .collect();
    aliases.sort_unstable();
    aliases.len().hash(hasher);
    for (prefix, replacement) in aliases {
        prefix.hash(hasher);
        replacement.hash(hasher);
    }
}

/// Hash the workspace-scoped plugin path aliases with their workspace, so a
/// changed alias or a moved workspace misses the cache.
fn hash_scoped_path_aliases(
    aliases: &[resolve::ScopedPathAlias],
    root: &std::path::Path,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;
    let mut keys: Vec<(String, &str, String, Option<String>)> = aliases
        .iter()
        .map(|alias| {
            (
                root_relative_key(root, &root.join(&alias.scope)),
                alias.prefix.as_str(),
                root_relative_key(root, &root.join(&alias.replacement)),
                alias
                    .fallback_scope
                    .as_ref()
                    .map(|scope| root_relative_key(root, &root.join(scope))),
            )
        })
        .collect();
    keys.sort_unstable();
    keys.len().hash(hasher);
    keys.hash(hasher);
}

/// Hash wildcard alias rules so a changed pattern or target misses the cache.
fn hash_wildcard_aliases(
    aliases: &[resolve::WildcardAlias],
    root: &std::path::Path,
    hasher: &mut rustc_hash::FxHasher,
) {
    use std::hash::Hash;
    let mut keys: Vec<(String, &str, &str, &str, &str)> = aliases
        .iter()
        .map(|alias| {
            (
                root_relative_key(root, &root.join(&alias.scope)),
                alias.find_prefix.as_str(),
                alias.find_suffix.as_str(),
                alias.target_prefix.as_str(),
                alias.target_suffix.as_str(),
            )
        })
        .collect();
    keys.sort_unstable();
    keys.len().hash(hasher);
    keys.hash(hasher);
}

/// The fields of one auto-import rule that decide its graph edges: name,
/// root-relative source, kind rank, and sorted root-relative scope.
type AutoImportHashKey<'a> = (&'a str, String, u8, Vec<String>);

fn auto_import_kind_rank(kind: fallow_config::AutoImportKind) -> u8 {
    match kind {
        fallow_config::AutoImportKind::Named => 0,
        fallow_config::AutoImportKind::Default => 1,
        fallow_config::AutoImportKind::DefaultComponent => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_with_scoped_alias(scope: &str, replacement: &str) -> u64 {
        let mut result = plugins::AggregatedPluginResult::default();
        result.scoped_path_aliases.push(resolve::ScopedPathAlias {
            scope: scope.to_string(),
            prefix: "$lib/".to_string(),
            replacement: replacement.to_string(),
            fallback_scope: None,
        });
        plugin_config_hash(&result, std::path::Path::new("/project"))
    }

    #[test]
    fn scoped_path_alias_changes_the_plugin_hash() {
        let base = hash_with_scoped_alias("apps/alpha", "apps/alpha/src/lib");
        assert_eq!(
            base,
            hash_with_scoped_alias("apps/alpha", "apps/alpha/src/lib")
        );
        assert_ne!(
            base,
            hash_with_scoped_alias("apps/alpha", "apps/alpha/src/library")
        );
        assert_ne!(
            base,
            hash_with_scoped_alias("apps/beta", "apps/alpha/src/lib")
        );
        assert_ne!(
            base,
            plugin_config_hash(
                &plugins::AggregatedPluginResult::default(),
                std::path::Path::new("/project")
            )
        );
    }

    #[test]
    fn seeded_ambient_scripts_change_the_entry_points_hash() {
        let root = std::path::Path::new("/project");
        let files = [discover::DiscoveredFile {
            id: discover::FileId(0),
            path: root.join("src/types.ts"),
            size_bytes: 10,
        }];
        let entries = discover::CategorizedEntryPoints::default();
        let checked = FxHashSet::default();

        let empty = entry_points_hash(
            &entries,
            &files,
            &graph::DeclarationSeeding::default(),
            &checked,
            root,
        );
        let seeded = entry_points_hash(
            &entries,
            &files,
            &graph::DeclarationSeeding {
                unseeded_declarations: FxHashSet::default(),
                seeded_ambient_scripts: std::iter::once(discover::FileId(0)).collect(),
            },
            &checked,
            root,
        );
        assert_ne!(empty, seeded);
    }

    #[test]
    fn graph_cache_resolver_hash_includes_resolve_conditions() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let config_a = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let mut config_b = config_a.clone();
        config_b.resolve.conditions.push("react-server".to_string());

        let symlinks = fallow_types::discover::DiscoveredSymlinks::empty_known();

        assert_ne!(
            resolver_options_hash(&config_a, &[], &[], &symlinks).0,
            resolver_options_hash(&config_b, &[], &[], &symlinks).0,
            "resolve condition changes must invalidate the graph cache"
        );
    }

    #[cfg(unix)]
    #[test]
    fn known_and_unknown_discovered_symlinks_hash_identically_and_relocate() {
        let dir_a = tempfile::tempdir().expect("create temp dir a");
        let dir_b = tempfile::tempdir().expect("create temp dir b");
        let setup = |root: &std::path::Path| {
            std::fs::create_dir_all(root.join("src")).expect("create src");
            let target = root.join("src/target.ts");
            let link = root.join("src/link.ts");
            std::fs::write(&target, "export const value = 1;\n").expect("write target");
            std::os::unix::fs::symlink("target.ts", &link).expect("create symlink");
            let config = fallow_config::FallowConfig::default().resolve(
                root.to_path_buf(),
                fallow_config::OutputFormat::Human,
                1,
                true,
                true,
                None,
            );
            let files = vec![
                discover::DiscoveredFile {
                    id: discover::FileId(0),
                    path: target,
                    size_bytes: 24,
                },
                discover::DiscoveredFile {
                    id: discover::FileId(1),
                    path: link.clone(),
                    size_bytes: 24,
                },
            ];
            let canonical_target = std::fs::canonicalize(&link).expect("canonicalize link");
            let known =
                fallow_types::discover::DiscoveredSymlinks::Known(vec![(link, canonical_target)]);
            (config, files, known)
        };

        let (config_a, files_a, known_a) = setup(dir_a.path());
        let (config_b, files_b, known_b) = setup(dir_b.path());
        let unknown = fallow_types::discover::DiscoveredSymlinks::Unknown;

        let hash_known_a = resolver_options_hash(&config_a, &[], &files_a, &known_a).0;
        let hash_unknown_a = resolver_options_hash(&config_a, &[], &files_a, &unknown).0;
        let hash_known_b = resolver_options_hash(&config_b, &[], &files_b, &known_b).0;

        assert_eq!(
            hash_known_a, hash_unknown_a,
            "Known and Unknown symlink modes must produce the same resolver hash"
        );
        assert_eq!(
            hash_known_a, hash_known_b,
            "identical symlinked projects under different roots must hash identically"
        );
    }
}
