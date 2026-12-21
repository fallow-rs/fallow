//! Resolution for relative import specifiers that contain a literal `?` in a
//! file or directory name (for example `./what?.ts`, `./what?.cjs`, `./dir?`).
//!
//! `oxc_resolver` splits every specifier at the first `?` and treats the suffix
//! as a URL query. Checking for an existing relative target first resolves
//! literal `?` filenames while preserving bundler resource queries such as
//! `./what.ts?raw` when both files exist.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::fallbacks::normalize_path_lexically;
use super::types::ResolveContext;
use crate::read_trace::TracedPath;

pub(super) fn is_script_extension(extension: &str) -> bool {
    matches!(
        extension.rsplit('.').next(),
        Some("ts" | "tsx" | "mts" | "cts" | "gts" | "js" | "jsx" | "mjs" | "cjs" | "gjs" | "json")
    )
}

/// Resolve a relative specifier that contains a literal `?` in a file or
/// directory name before `oxc_resolver` splits the specifier at `?` as a query.
pub(super) fn try_literal_question_mark_relative_path(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style_context: bool,
) -> Option<PathBuf> {
    if !specifier.contains('?') || (!specifier.starts_with("./") && !specifier.starts_with("../")) {
        return None;
    }
    let from_dir = from_file.parent()?;
    if let Some(path) = try_literal_relative_target(ctx, from_dir, specifier, style_context) {
        return Some(path);
    }
    // Support a bundler query suffix on a filename that also contains a literal
    // `?`, such as `./what?.ts?raw`. Stop once the prefix has no `?` left so
    // ordinary resource queries fall through to `oxc_resolver`.
    let mut prefix = specifier;
    while let Some((before_query, _)) = prefix.rsplit_once('?') {
        if !before_query.contains('?') {
            break;
        }
        if let Some(path) = try_literal_relative_target(ctx, from_dir, before_query, style_context)
        {
            return Some(path);
        }
        prefix = before_query;
    }
    None
}

fn try_literal_relative_target(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    specifier: &str,
    style_context: bool,
) -> Option<PathBuf> {
    let raw_target = from_dir.join(specifier);
    let normalized = normalize_path_lexically(&raw_target);
    let fs_target = if specifier.contains("..") {
        raw_target.as_path()
    } else {
        normalized.as_path()
    };

    if let Some(path) = resolve_literal_file_candidate(ctx, &normalized, fs_target, true) {
        return Some(path);
    }

    if let Some(import_ext) = fs_target.extension().and_then(|ext| ext.to_str()) {
        for ext in literal_extension_alias_candidates(import_ext) {
            let norm_candidate = with_exact_extension(&normalized, ext);
            let fs_candidate = with_exact_extension(fs_target, ext);
            if let Some(path) =
                resolve_literal_file_candidate(ctx, &norm_candidate, &fs_candidate, true)
            {
                return Some(path);
            }
        }
    }

    // Only probe the filesystem for inferred extensions or directory indexes
    // when `?` ends the specifier (such as `./what?` or `./dir?`) or sits in a
    // directory segment (`./dir?/leaf`). Ordinary query imports like
    // `./what.ts?raw` still check the in-memory index at zero syscall cost.
    let probe_fs = specifier.ends_with('?')
        || specifier
            .rsplit_once('?')
            .is_some_and(|(_, after)| after.contains('/'));

    if let Some(path) =
        probe_literal_extensions(ctx, &normalized, fs_target, style_context, probe_fs)
    {
        return Some(path);
    }

    probe_literal_directory(ctx, &normalized, fs_target, style_context, probe_fs)
}

fn resolve_literal_file_candidate(
    ctx: &ResolveContext<'_>,
    normalized: &Path,
    fs_path: &Path,
    allow_fs_probe: bool,
) -> Option<PathBuf> {
    if ctx.raw_path_to_id.contains_key(normalized) || ctx.path_to_id.contains_key(normalized) {
        return Some(normalized.to_path_buf());
    }
    if allow_fs_probe && fs_path.traced_is_file() {
        return Some(fs_path.to_path_buf());
    }
    None
}

fn literal_extension_alias_candidates(import_ext: &str) -> &'static [&'static str] {
    match import_ext {
        "js" => &[".ts", ".tsx", ".gts", ".js", ".gjs", ".d.ts"],
        "ts" => &[".gts", ".ts", ".d.ts"],
        "jsx" => &[".tsx", ".jsx"],
        "mjs" => &[".mts", ".mjs", ".d.mts"],
        "cjs" => &[".cts", ".cjs", ".d.cts"],
        _ => &[],
    }
}

fn probe_literal_extensions(
    ctx: &ResolveContext<'_>,
    normalized: &Path,
    fs_target: &Path,
    style_context: bool,
    probe_fs: bool,
) -> Option<PathBuf> {
    if !style_context {
        for ext in ctx.extensions.iter().filter(|ext| is_script_extension(ext)) {
            if let Some(path) = resolve_literal_file_candidate(
                ctx,
                &with_appended_extension(normalized, ext),
                &with_appended_extension(fs_target, ext),
                probe_fs,
            ) {
                return Some(path);
            }
        }
    }
    for ext in ctx
        .extensions
        .iter()
        .filter(|ext| style_context || !is_script_extension(ext))
    {
        if let Some(path) = resolve_literal_file_candidate(
            ctx,
            &with_appended_extension(normalized, ext),
            &with_appended_extension(fs_target, ext),
            probe_fs,
        ) {
            return Some(path);
        }
    }
    None
}

fn probe_literal_directory(
    ctx: &ResolveContext<'_>,
    normalized: &Path,
    fs_target: &Path,
    style_context: bool,
    probe_fs: bool,
) -> Option<PathBuf> {
    if let Some(path) = probe_literal_extensions(
        ctx,
        &normalized.join("index"),
        &fs_target.join("index"),
        style_context,
        false,
    ) {
        return Some(path);
    }
    if !probe_fs || !fs_target.traced_is_dir() {
        return None;
    }
    if let Some(package_json) = read_package_json(&fs_target.join("package.json")) {
        for field in ["module", "main"] {
            if let Some(entry) = package_json.get(field).and_then(Value::as_str) {
                let entry_raw = fs_target.join(entry);
                let entry_norm = normalize_path_lexically(&entry_raw);
                if let Some(path) =
                    resolve_literal_file_candidate(ctx, &entry_norm, &entry_raw, true)
                {
                    return Some(path);
                }
            }
        }
    }
    probe_literal_extensions(
        ctx,
        &normalized.join("index"),
        &fs_target.join("index"),
        style_context,
        true,
    )
}

pub(super) fn with_appended_extension(path: &Path, extension: &str) -> PathBuf {
    let mut value = OsString::from(path.as_os_str());
    value.push(extension);
    PathBuf::from(value)
}

pub(super) fn with_exact_extension(path: &Path, extension: &str) -> PathBuf {
    let Some(file_stem) = path.file_stem() else {
        return path.to_path_buf();
    };
    let mut file_name = OsString::from(file_stem);
    file_name.push(extension);
    path.with_file_name(file_name)
}

fn read_package_json(path: &Path) -> Option<Value> {
    let content = crate::read_trace::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

#[cfg(all(test, not(windows), not(miri)))]
mod tests {
    use std::fs;
    use std::path::Path;

    use fallow_types::discover::{DiscoveredFile, DiscoveredSymlinks, FileId};
    use fallow_types::extract::{ImportInfo, ImportedName, ModuleInfo, RequireCallInfo};
    use oxc_span::Span;
    use rustc_hash::{FxHashMap, FxHashSet};
    use tempfile::tempdir;

    use super::super::package_manifests::PackageManifests;
    use super::super::react_native;
    use super::super::specifier;
    use super::super::types::{CanonicalizeCache, ResolveContext, ResolveResult, TsconfigCache};

    fn with_indexed_ctx<F: FnOnce(&ResolveContext<'_>)>(
        root: &Path,
        indexed: &[(&Path, FileId)],
        f: F,
    ) {
        let resolver = specifier::create_resolver(root, &[], &[]);
        let style_resolver = specifier::create_resolver(root, &[], &["style".to_string()]);
        let script_resolver = specifier::create_script_resolver(&resolver);
        let extensions = react_native::build_extensions(&[]);
        let condition_names = react_native::build_condition_names(&[], &[]);
        let tsconfig_warned = std::sync::Mutex::new(FxHashSet::default());
        let tsconfig_cache = TsconfigCache::default();
        let canonicalize_cache = CanonicalizeCache::default();

        let canonicals: Vec<_> = indexed
            .iter()
            .map(|(path, id)| (fs::canonicalize(path).unwrap(), *id))
            .collect();
        let mut raw_path_to_id: FxHashMap<&Path, FileId> = FxHashMap::default();
        let mut path_to_id: FxHashMap<&Path, FileId> = FxHashMap::default();
        for ((raw, id), (canon, _)) in indexed.iter().zip(&canonicals) {
            raw_path_to_id.insert(raw, *id);
            path_to_id.insert(canon.as_path(), *id);
        }
        let workspace_roots: FxHashMap<&str, &Path> = FxHashMap::default();

        let ctx = ResolveContext {
            resolver: &resolver,
            script_resolver: &script_resolver,
            style_resolver: &style_resolver,
            extensions: &extensions,
            path_to_id: &path_to_id,
            raw_path_to_id: &raw_path_to_id,
            workspace_roots: &workspace_roots,
            package_manifests: &PackageManifests::default(),
            has_deno_import_maps: false,
            condition_names: &condition_names,
            path_aliases: &[],
            scoped_path_aliases: &[],
            scss_include_paths: &[],
            static_dir_mappings: &[],
            framework_static_dir_mappings: &[],
            root,
            canonical_fallback: None,
            tsconfig_warned: &tsconfig_warned,
            tsconfig_cache: &tsconfig_cache,
            canonicalize_cache: &canonicalize_cache,
        };
        f(&ctx);
    }

    #[test]
    fn literal_question_mark_filenames_resolve_alongside_resource_queries() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src/dir?")).unwrap();

        let index = root.join("src/index.ts");
        let what_ts = root.join("src/what.ts");
        let what_q_ts = root.join("src/what?.ts");
        let what_q_cjs = root.join("src/what?.cjs");
        let dir_q_index = root.join("src/dir?/index.ts");
        let dir_q_leaf = root.join("src/dir?/leaf.ts");

        fs::write(&index, "export {};\n").unwrap();
        fs::write(&what_ts, "export const x = 1;\n").unwrap();
        fs::write(&what_q_ts, "export const y = 2;\n").unwrap();
        fs::write(&what_q_cjs, "module.exports = 42;\n").unwrap();
        fs::write(&dir_q_index, "export const d = 3;\n").unwrap();
        fs::write(&dir_q_leaf, "export const l = 4;\n").unwrap();

        let files = [
            (index.as_path(), FileId(0)),
            (what_ts.as_path(), FileId(1)),
            (what_q_ts.as_path(), FileId(2)),
            (what_q_cjs.as_path(), FileId(3)),
            (dir_q_index.as_path(), FileId(4)),
            (dir_q_leaf.as_path(), FileId(5)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.cjs", false),
                ResolveResult::InternalModule(FileId(3))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts", false),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?", false),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.js", false),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what.ts?raw", false),
                ResolveResult::InternalModule(FileId(1))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts?raw", false),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./dir?", false),
                ResolveResult::InternalModule(FileId(4))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./dir?/leaf", false),
                ResolveResult::InternalModule(FileId(5))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./missing?.ts", false),
                ResolveResult::Unresolvable(ref s) if s == "./missing?.ts"
            ));
        });
    }

    fn assert_literal_question_mark_targets(resolved: &crate::resolve::ResolvedProject) {
        let imports = &resolved.modules[0].resolved_imports;
        assert!(matches!(
            imports[0].target,
            ResolveResult::InternalModule(FileId(2))
        ));
        assert!(matches!(
            imports[1].target,
            ResolveResult::InternalModule(FileId(1))
        ));
        assert!(matches!(
            imports[2].target,
            ResolveResult::Unresolvable(ref s) if s == "./missing?.ts"
        ));
        assert!(matches!(
            imports[3].target,
            ResolveResult::CommonJsInternalModule(FileId(3))
        ));
    }

    #[test]
    fn literal_question_mark_cold_and_warm_graph_cache_parity() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src")).unwrap();

        let paths = [
            (FileId(0), root.join("src/index.ts"), "export {};\n"),
            (FileId(1), root.join("src/what.ts"), "export const x = 1;\n"),
            (
                FileId(2),
                root.join("src/what?.ts"),
                "export const y = 2;\n",
            ),
            (
                FileId(3),
                root.join("src/what?.cjs"),
                "module.exports = 42;\n",
            ),
        ];
        let discovered: Vec<DiscoveredFile> = paths
            .into_iter()
            .map(|(id, path, content)| {
                fs::write(&path, content).unwrap();
                DiscoveredFile {
                    id,
                    path,
                    size_bytes: content.len() as u64,
                }
            })
            .collect();

        let mut index_module = ModuleInfo::empty(FileId(0));
        index_module.imports = vec![
            ImportInfo::new(
                "./what?.ts".into(),
                ImportedName::Named("y".into()),
                "y".into(),
            ),
            ImportInfo::new("./what.ts?raw".into(), ImportedName::Default, "raw".into()),
            ImportInfo::new(
                "./missing?.ts".into(),
                ImportedName::SideEffect,
                String::new(),
            ),
        ];
        index_module.require_calls = vec![RequireCallInfo {
            source: "./what?.cjs".into(),
            span: Span::new(0, 1),
            source_span: Span::new(0, 1),
            destructured_names: Vec::new(),
            destructured_locals: Vec::new(),
            local_name: Some("c".into()),
            is_type_only: false,
        }];
        let modules = vec![
            index_module,
            ModuleInfo::empty(FileId(1)),
            ModuleInfo::empty(FileId(2)),
            ModuleInfo::empty(FileId(3)),
        ];

        let symlinks = DiscoveredSymlinks::default();
        let cold = crate::resolve::resolve_all_imports(&crate::resolve::ResolveAllImportsInput {
            modules: &modules,
            files: &discovered,
            discovered_symlinks: &symlinks,
            root,
            workspaces: &[],
            path_aliases: &[],
            scoped_path_aliases: &[],
            wildcard_aliases: &[],
            auto_imports: &[],
            scss_include_paths: &[],
            static_dir_mappings: &[],
            framework_static_dir_mappings: &[],
            active_plugins: &[],
            extra_conditions: &[],
            jsx_import_sources: &[],
            record_cache_probes: true,
        });

        assert_literal_question_mark_targets(&cold);
        let cached = crate::cache::cache_resolved_project(root, &discovered, &cold)
            .expect("resolved project with literal '?' filenames should cache");
        let warm = crate::cache::restore_resolved_project(root, &modules, &discovered, &cached)
            .expect("warm restore should succeed without probe mismatch");
        assert_literal_question_mark_targets(&warm);
    }
}
