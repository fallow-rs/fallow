//! Resolution for relative import specifiers that contain a literal `?` in a
//! file or directory name (for example `./what?.ts`, `./what?.cjs`, `./dir?`).
//!
//! `oxc_resolver` splits every specifier at the first `?` and treats the suffix
//! as a URL query. Explicit literal targets and `?`-in-directory paths resolve
//! before `oxc_resolver`, while ambiguous suffix forms such as `./foo?inline`
//! let `oxc_resolver` resolve bundler queries first and only fall back to
//! literal extension inference or directory entry points when `oxc_resolver`
//! fails.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::fallbacks::normalize_path_lexically;
use super::file_attempt::{
    ResolveFileAttempt, resolve_file_with_tsconfig_fallback, skip_platform_self_resolution,
};
use super::style_context::StyleLookup;
use super::types::ResolveContext;
use crate::read_trace::TracedPath;

const MAX_QUERY_STRIPS: usize = 4;
const MAX_DIRECTORY_DEPTH: u8 = 2;

pub(super) enum LiteralOrOxcResolution {
    Literal {
        path: PathBuf,
        used_tsconfig_fallback: bool,
    },
    Oxc {
        resolution: oxc_resolver::Resolution,
        used_tsconfig_fallback: bool,
    },
    Failed {
        used_tsconfig_fallback: bool,
    },
}

/// Resolve a file specifier through the literal-`?` pre-pass, `oxc_resolver`,
/// and literal-`?` fallback pass in Oxc-compatible precedence order.
pub(super) fn resolve_file_with_literal_question_mark(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    lookup: StyleLookup,
) -> LiteralOrOxcResolution {
    let style_context = lookup != StyleLookup::Script;
    if let Some(path) =
        try_literal_question_mark_before_oxc(ctx, from_file, specifier, style_context)
    {
        return LiteralOrOxcResolution::Literal {
            path,
            used_tsconfig_fallback: false,
        };
    }
    match resolve_file_with_tsconfig_fallback(ctx, from_file, specifier, lookup) {
        ResolveFileAttempt::Resolved {
            resolution,
            used_tsconfig_fallback,
        } => LiteralOrOxcResolution::Oxc {
            resolution: skip_platform_self_resolution(
                ctx,
                from_file,
                specifier,
                resolution,
                used_tsconfig_fallback,
            ),
            used_tsconfig_fallback,
        },
        ResolveFileAttempt::Failed {
            used_tsconfig_fallback,
        } => {
            if let Some(path) =
                try_literal_question_mark_after_oxc(ctx, from_file, specifier, style_context)
            {
                LiteralOrOxcResolution::Literal {
                    path,
                    used_tsconfig_fallback,
                }
            } else {
                LiteralOrOxcResolution::Failed {
                    used_tsconfig_fallback,
                }
            }
        }
    }
}

pub(super) fn is_script_extension(extension: &str) -> bool {
    matches!(
        extension.rsplit('.').next(),
        Some("ts" | "tsx" | "mts" | "cts" | "gts" | "js" | "jsx" | "mjs" | "cjs" | "gjs" | "json")
    )
}

/// Resolve unambiguous literal `?` relative paths before `oxc_resolver` splits
/// the specifier at `?`.
///
/// Paths with `?` in a directory segment (`./dir?x/file`), trailing `?`
/// (`./what?`, `./dir?`), or an explicit file / extension-alias match
/// (`./what?.ts`, `./x?.js` -> `x?.ts`) resolve here so they win over a sibling
/// `what.ts`. Ambiguous forms like `./foo?inline` wait for `oxc_resolver` so
/// bundler resource queries keep precedence when `foo.ts` exists.
fn try_literal_question_mark_before_oxc(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style_context: bool,
) -> Option<PathBuf> {
    try_literal_question_mark_in_phase(ctx, from_file, specifier, style_context, false)
}

/// Fall back to extension-inferred and directory literal `?` targets after
/// `oxc_resolver` fails (for example `./bar?inline` -> `bar?inline.ts` or
/// `./dir?name` -> `dir?name/package.json` when no bundler query target exists).
fn try_literal_question_mark_after_oxc(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style_context: bool,
) -> Option<PathBuf> {
    try_literal_question_mark_in_phase(ctx, from_file, specifier, style_context, true)
}

fn try_literal_question_mark_in_phase(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style_context: bool,
    fallback_after_oxc: bool,
) -> Option<PathBuf> {
    if !specifier.contains('?') || (!specifier.starts_with("./") && !specifier.starts_with("../")) {
        return None;
    }
    let from_dir = from_file.parent()?;
    if let Some(path) = try_candidate_with_bounded_query_strips(
        ctx,
        from_dir,
        specifier,
        style_context,
        fallback_after_oxc,
    ) {
        return Some(path);
    }
    if let Some((before_fragment, _)) = specifier.split_once('#')
        && before_fragment.contains('?')
    {
        return try_candidate_with_bounded_query_strips(
            ctx,
            from_dir,
            before_fragment,
            style_context,
            fallback_after_oxc,
        );
    }
    None
}

fn try_candidate_with_bounded_query_strips(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    candidate: &str,
    style_context: bool,
    fallback_after_oxc: bool,
) -> Option<PathBuf> {
    if let Some(path) =
        try_single_candidate(ctx, from_dir, candidate, style_context, fallback_after_oxc)
    {
        return Some(path);
    }
    // Support a bundler query suffix on a filename that also contains a literal
    // `?`, such as `./what?.ts?raw`. Cap retries so specifiers with many `?`
    // characters stay bounded.
    let mut prefix = candidate;
    for _ in 0..MAX_QUERY_STRIPS {
        let Some((before_query, _)) = prefix.rsplit_once('?') else {
            break;
        };
        if !before_query.contains('?') {
            break;
        }
        if let Some(path) = try_single_candidate(
            ctx,
            from_dir,
            before_query,
            style_context,
            fallback_after_oxc,
        ) {
            return Some(path);
        }
        prefix = before_query;
    }
    None
}

fn try_single_candidate(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    specifier: &str,
    style_context: bool,
    fallback_after_oxc: bool,
) -> Option<PathBuf> {
    let allow_inferred = fallback_after_oxc || is_unambiguous_inferred_candidate(specifier);
    if fallback_after_oxc {
        // Explicit file/alias checks already ran before oxc_resolver.
        resolve_literal_inferred_or_directory(ctx, from_dir, specifier, style_context, 0)
    } else if allow_inferred {
        resolve_literal_target(ctx, from_dir, specifier, style_context, 0)
    } else {
        resolve_literal_file_or_alias(ctx, from_dir, specifier)
    }
}

fn is_unambiguous_inferred_candidate(specifier: &str) -> bool {
    specifier.ends_with('?')
        || specifier
            .rsplit_once('?')
            .is_some_and(|(_, after)| after.contains('/'))
}

fn has_parent_dir_component(specifier: &str) -> bool {
    Path::new(specifier)
        .components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn target_paths(from_dir: &Path, specifier: &str) -> (Option<PathBuf>, PathBuf) {
    let raw_target = from_dir.join(specifier);
    if has_parent_dir_component(specifier) {
        // Never collapse `..` lexically when traversing upward, because a
        // symlinked parent directory changes what `..` points to on disk.
        (None, raw_target)
    } else {
        let normalized = normalize_path_lexically(&raw_target);
        (Some(normalized.clone()), normalized)
    }
}

fn resolve_literal_target(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    specifier: &str,
    style_context: bool,
    depth: u8,
) -> Option<PathBuf> {
    if let Some(path) = resolve_literal_file_or_alias(ctx, from_dir, specifier) {
        return Some(path);
    }
    resolve_literal_inferred_or_directory(ctx, from_dir, specifier, style_context, depth)
}

fn resolve_literal_file_or_alias(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    specifier: &str,
) -> Option<PathBuf> {
    let (normalized, fs_target) = target_paths(from_dir, specifier);
    // Apply Oxc's extension-alias order before falling back to an exact file
    // match so `./x?.js` resolves to `x?.ts` when both files exist.
    if let Some(import_ext) = fs_target.extension().and_then(|ext| ext.to_str()) {
        let aliases = literal_extension_alias_candidates(import_ext);
        if !aliases.is_empty() {
            for ext in aliases {
                let norm_candidate = normalized
                    .as_deref()
                    .map(|norm| with_exact_extension(norm, ext));
                let fs_candidate = with_exact_extension(&fs_target, ext);
                if let Some(path) =
                    resolve_literal_file_candidate(ctx, norm_candidate.as_deref(), &fs_candidate)
                {
                    return Some(path);
                }
            }
            return None;
        }
    }
    resolve_literal_file_candidate(ctx, normalized.as_deref(), &fs_target)
}

fn resolve_literal_inferred_or_directory(
    ctx: &ResolveContext<'_>,
    from_dir: &Path,
    specifier: &str,
    style_context: bool,
    depth: u8,
) -> Option<PathBuf> {
    let (normalized, fs_target) = target_paths(from_dir, specifier);
    if let Some(path) =
        probe_literal_extensions(ctx, normalized.as_deref(), &fs_target, style_context)
    {
        return Some(path);
    }
    probe_literal_directory(ctx, normalized.as_deref(), &fs_target, style_context, depth)
}

fn resolve_literal_file_candidate(
    ctx: &ResolveContext<'_>,
    normalized: Option<&Path>,
    fs_path: &Path,
) -> Option<PathBuf> {
    if let Some(norm) = normalized
        && (ctx.raw_path_to_id.contains_key(norm) || ctx.path_to_id.contains_key(norm))
    {
        return Some(norm.to_path_buf());
    }
    if fs_path.traced_is_file() {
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
    normalized: Option<&Path>,
    fs_target: &Path,
    style_context: bool,
) -> Option<PathBuf> {
    if !style_context {
        for ext in ctx.extensions.iter().filter(|ext| is_script_extension(ext)) {
            let norm_candidate = normalized.map(|norm| with_appended_extension(norm, ext));
            if let Some(path) = resolve_literal_file_candidate(
                ctx,
                norm_candidate.as_deref(),
                &with_appended_extension(fs_target, ext),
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
        let norm_candidate = normalized.map(|norm| with_appended_extension(norm, ext));
        if let Some(path) = resolve_literal_file_candidate(
            ctx,
            norm_candidate.as_deref(),
            &with_appended_extension(fs_target, ext),
        ) {
            return Some(path);
        }
    }
    None
}

fn probe_literal_directory(
    ctx: &ResolveContext<'_>,
    normalized: Option<&Path>,
    fs_target: &Path,
    style_context: bool,
    depth: u8,
) -> Option<PathBuf> {
    if !fs_target.traced_is_dir() {
        return None;
    }
    // Check `package.json` main fields before falling back to `index.*`,
    // matching `oxc_resolver`'s directory resolution order.
    if depth < MAX_DIRECTORY_DEPTH
        && let Some(package_json) = read_package_json(&fs_target.join("package.json"))
    {
        for field in ["module", "main"] {
            if let Some(entry) = package_json.get(field).and_then(Value::as_str)
                && let Some(path) =
                    resolve_literal_target(ctx, fs_target, entry, style_context, depth + 1)
            {
                return Some(path);
            }
        }
    }
    let norm_index = normalized.map(|norm| norm.join("index"));
    probe_literal_extensions(
        ctx,
        norm_index.as_deref(),
        &fs_target.join("index"),
        style_context,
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

    use fallow_types::extract::StyleImport;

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
        let style_resolvers = crate::resolve::style_context::StyleResolvers::new(&[], &[]);
        let script_resolver = specifier::create_script_resolver(&resolver);
        let extensions = react_native::build_extensions(&[]);
        let condition_names = react_native::build_condition_names(&[], &[]);
        let tsconfig_errors = std::sync::Mutex::new(FxHashSet::default());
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
                specifier::resolve_specifier(ctx, &index, "./what?.cjs", StyleImport::None),
                ResolveResult::InternalModule(FileId(3))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.js", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what.ts?raw", StyleImport::None),
                ResolveResult::InternalModule(FileId(1))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts?raw", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./dir?", StyleImport::None),
                ResolveResult::InternalModule(FileId(4))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./dir?/leaf", StyleImport::None),
                ResolveResult::InternalModule(FileId(5))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./missing?.ts", StyleImport::None),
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
            style_load_paths: &[],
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

    #[test]
    fn extension_alias_takes_precedence_over_exact_js_family_files() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src")).unwrap();

        let index = root.join("src/index.ts");
        let x_ts = root.join("src/x?.ts");
        let x_js = root.join("src/x?.js");
        let y_tsx = root.join("src/y?.tsx");
        let y_jsx = root.join("src/y?.jsx");
        let z_cts = root.join("src/z?.cts");
        let z_cjs = root.join("src/z?.cjs");
        let w_mts = root.join("src/w?.mts");
        let w_mjs = root.join("src/w?.mjs");

        for file in [
            &index, &x_ts, &x_js, &y_tsx, &y_jsx, &z_cts, &z_cjs, &w_mts, &w_mjs,
        ] {
            fs::write(file, "export {};\n").unwrap();
        }

        let files = [
            (index.as_path(), FileId(0)),
            (x_ts.as_path(), FileId(1)),
            (x_js.as_path(), FileId(2)),
            (y_tsx.as_path(), FileId(3)),
            (y_jsx.as_path(), FileId(4)),
            (z_cts.as_path(), FileId(5)),
            (z_cjs.as_path(), FileId(6)),
            (w_mts.as_path(), FileId(7)),
            (w_mjs.as_path(), FileId(8)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./x?.js", StyleImport::None),
                ResolveResult::InternalModule(FileId(1))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./y?.jsx", StyleImport::None),
                ResolveResult::InternalModule(FileId(3))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./z?.cjs", StyleImport::None),
                ResolveResult::InternalModule(FileId(5))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./w?.mjs", StyleImport::None),
                ResolveResult::InternalModule(FileId(7))
            ));
        });
    }

    #[test]
    fn directory_package_json_main_takes_precedence_over_index() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src/dir?name")).unwrap();

        let index = root.join("src/index.ts");
        let dir_entry = root.join("src/dir?name/entry.ts");
        let dir_index = root.join("src/dir?name/index.ts");
        fs::write(&index, "export {};\n").unwrap();
        fs::write(&dir_entry, "export const entry = 1;\n").unwrap();
        fs::write(&dir_index, "export const fallback = 2;\n").unwrap();
        fs::write(
            root.join("src/dir?name/package.json"),
            r#"{"main":"./entry"}"#,
        )
        .unwrap();

        let files = [
            (index.as_path(), FileId(0)),
            (dir_entry.as_path(), FileId(1)),
            (dir_index.as_path(), FileId(2)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./dir?name", StyleImport::None),
                ResolveResult::InternalModule(FileId(1))
            ));
        });
    }

    #[test]
    fn bundler_query_takes_precedence_over_inferred_literal_extension() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src")).unwrap();

        let index = root.join("src/index.ts");
        let foo_ts = root.join("src/foo.ts");
        let foo_inline_ts = root.join("src/foo?inline.ts");
        let bar_inline_ts = root.join("src/bar?inline.ts");
        let what_ts = root.join("src/what.ts");
        let what_q_ts = root.join("src/what?.ts");

        for file in [
            &index,
            &foo_ts,
            &foo_inline_ts,
            &bar_inline_ts,
            &what_ts,
            &what_q_ts,
        ] {
            fs::write(file, "export {};\n").unwrap();
        }

        let files = [
            (index.as_path(), FileId(0)),
            (foo_ts.as_path(), FileId(1)),
            (foo_inline_ts.as_path(), FileId(2)),
            (bar_inline_ts.as_path(), FileId(3)),
            (what_ts.as_path(), FileId(4)),
            (what_q_ts.as_path(), FileId(5)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            // Both foo.ts and foo?inline.ts exist: bundler query ?inline wins.
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./foo?inline", StyleImport::None),
                ResolveResult::InternalModule(FileId(1))
            ));
            // Only bar?inline.ts exists: falls back to literal inferred extension.
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./bar?inline", StyleImport::None),
                ResolveResult::InternalModule(FileId(3))
            ));
            // Explicit literal extension still wins over sibling what.ts.
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts", StyleImport::None),
                ResolveResult::InternalModule(FileId(5))
            ));
        });
    }

    #[test]
    fn fragment_stripping_and_many_question_marks() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("src")).unwrap();

        let index = root.join("src/index.ts");
        let what_ts = root.join("src/what.ts");
        let what_q_ts = root.join("src/what?.ts");

        for file in [&index, &what_ts, &what_q_ts] {
            fs::write(file, "export {};\n").unwrap();
        }

        let files = [
            (index.as_path(), FileId(0)),
            (what_ts.as_path(), FileId(1)),
            (what_q_ts.as_path(), FileId(2)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts#frag", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what.ts?raw#frag", StyleImport::None),
                ResolveResult::InternalModule(FileId(1))
            ));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, "./what?.ts?raw#frag", StyleImport::None),
                ResolveResult::InternalModule(FileId(2))
            ));
            let many_q = format!("./missing{}", "?".repeat(256));
            assert!(matches!(
                specifier::resolve_specifier(ctx, &index, &many_q, StyleImport::None),
                ResolveResult::Unresolvable(ref s) if s == &many_q
            ));
        });
    }

    #[test]
    fn parent_traversal_across_symlink_resolves_real_target_not_lexical_sibling() {
        let temp = tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        fs::create_dir_all(root.join("real/sub")).unwrap();

        let real_importer = root.join("real/sub/importer.ts");
        let real_target = root.join("real/what?.ts");
        let lexical_sibling = root.join("what?.ts");
        fs::write(&real_importer, "export {};\n").unwrap();
        fs::write(&real_target, "export const real = 1;\n").unwrap();
        fs::write(&lexical_sibling, "export const wrong = 2;\n").unwrap();

        let symlink_dir = root.join("link");
        std::os::unix::fs::symlink(root.join("real/sub"), &symlink_dir).unwrap();
        let symlinked_importer = symlink_dir.join("importer.ts");

        let files = [
            (real_importer.as_path(), FileId(0)),
            (real_target.as_path(), FileId(1)),
            (lexical_sibling.as_path(), FileId(2)),
        ];

        with_indexed_ctx(root, &files, |ctx| {
            assert!(matches!(
                specifier::resolve_specifier(
                    ctx,
                    &symlinked_importer,
                    "../what?.ts",
                    StyleImport::None
                ),
                ResolveResult::InternalModule(FileId(1))
            ));
        });
    }
}
