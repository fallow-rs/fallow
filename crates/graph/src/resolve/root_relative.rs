//! Resolve a specifier that starts with `/` against a project directory.
//!
//! Vite, Docusaurus and similar tools read such a specifier from a root
//! directory, not from the filesystem root. A plugin that knows the root
//! directory of a site gives the site folder an alias with the prefix `/`.

use std::path::{Path, PathBuf};

use super::package_aliases::is_package_alias_replacement;
use super::project_root::is_inside_project_root;
use super::specifier::{
    is_safe_static_dir_relative_path, resolve_filesystem_path, resolve_with_extension_policy,
};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::strip_url_suffix;
use crate::read_trace::TracedPath;

pub(super) fn try_root_relative_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    from_style: bool,
) -> Option<ResolveResult> {
    if !specifier.starts_with('/') || !is_root_relative_importer(from_file) {
        return None;
    }

    let relative = format!(".{specifier}");
    let source_dir = from_file.parent().unwrap_or(ctx.root);
    let site_dir = site_dir(ctx, from_file, source_dir);
    let base_dirs = match &site_dir {
        Some(site) => [Some(site.as_path()), None, None],
        None => root_relative_base_dirs(ctx.root, from_file, source_dir),
    };
    if let Some(result) = base_dirs
        .iter()
        .flatten()
        .find_map(|dir| resolve_root_relative_from_dir(ctx, dir, &relative, from_style))
    {
        return Some(result);
    }
    if let Some(result) = try_html_root_relative_asset(ctx, from_file, &base_dirs, specifier) {
        return Some(result);
    }
    if is_mdx_importer(from_file)
        && let Some(result) = base_dirs
            .iter()
            .flatten()
            .find_map(|dir| resolve_root_relative_external(ctx, dir, &relative, from_style))
    {
        return Some(result);
    }
    Some(ResolveResult::Unresolvable(specifier.to_string()))
}

/// The target of the `/` alias of the deepest folder that contains
/// `from_file`, a page or a component of a site. It is the only base directory
/// of such an import. A package below the site folder is an app of its own.
fn site_dir(ctx: &ResolveContext<'_>, from_file: &Path, source_dir: &Path) -> Option<PathBuf> {
    let extension = from_file.extension()?.to_str()?;
    if !matches!(extension, "mdx" | "jsx" | "tsx") {
        return None;
    }
    let site = ctx
        .scoped_path_aliases
        .iter()
        .filter(|alias| {
            alias.prefix == "/"
                && !is_package_alias_replacement(&alias.replacement)
                && from_file.starts_with(ctx.root.join(&alias.scope))
        })
        .max_by_key(|alias| Path::new(&alias.scope).components().count())
        .map(|alias| ctx.root.join(&alias.replacement))?;
    let is_other_package = nearest_package_dir(ctx.root, source_dir)
        .is_some_and(|package| package != site && package.starts_with(&site));
    (!is_other_package).then_some(site)
}

fn try_html_root_relative_asset(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    base_dirs: &[Option<&Path>],
    specifier: &str,
) -> Option<ResolveResult> {
    if from_file.extension().and_then(|ext| ext.to_str()) != Some("html") {
        return None;
    }

    let relative = strip_url_suffix(specifier).strip_prefix('/')?;
    if relative.is_empty() || !is_safe_static_dir_relative_path(relative) {
        return None;
    }

    base_dirs.iter().flatten().find_map(|dir| {
        let candidate = dir.join("public").join(relative);
        let resolved = resolve_filesystem_path(ctx, &candidate)?;
        if let ResolveResult::ExternalFile(_) = resolved
            && !candidate.traced_is_file()
        {
            return None;
        }
        Some(resolved)
    })
}

fn is_mdx_importer(from_file: &Path) -> bool {
    from_file
        .extension()
        .is_some_and(|extension| extension == "mdx")
}

/// Resolve a root-relative specifier to an existing project file that is not
/// in the file index. An MDX file imports content partials such as
/// `/docs/partials/_note.md`, and Fallow does not index `.md` files. A
/// relative import of the same file gives an external file too.
fn resolve_root_relative_external(
    ctx: &ResolveContext<'_>,
    base_dir: &Path,
    relative: &str,
    style_context: bool,
) -> Option<ResolveResult> {
    let resolved = resolve_with_extension_policy(ctx, base_dir, relative, style_context).ok()?;
    let path = resolved.path();
    is_inside_project_root(ctx, path).then(|| ResolveResult::ExternalFile(path.to_path_buf()))
}

/// Base directories probed for a root-relative `/...` specifier.
///
/// HTML and MDX importers may live in a subdirectory app root without a local
/// `package.json`, so they probe `source_dir` first, then the nearest parent
/// package directory below `root`, then `root`.
///
/// JavaScript and TypeScript importers (such as `ssrLoadModule`, Vite
/// `configFile`, and `esbuild` `entryPoints`) resolve against the working
/// directory (the nearest package root or project root) rather than the
/// script's own subdirectory, falling back to `source_dir` only when neither
/// root matches.
fn root_relative_base_dirs<'p>(
    root: &'p Path,
    from_file: &Path,
    source_dir: &'p Path,
) -> [Option<&'p Path>; 3] {
    if is_html_or_mdx_importer(from_file) {
        let package_dir = nearest_package_dir_below_root(root, source_dir);
        return [
            Some(source_dir),
            package_dir,
            (source_dir != root).then_some(root),
        ];
    }
    let package_dir = nearest_package_dir(root, source_dir);
    let fallback_source =
        (source_dir != root && package_dir != Some(source_dir)).then_some(source_dir);
    [package_dir, Some(root), fallback_source]
}

fn is_html_or_mdx_importer(from_file: &Path) -> bool {
    from_file
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "html" | "mdx"))
}

/// Return the nearest directory at or above `source_dir` that holds a
/// `package.json`, when that directory is below the project root.
fn nearest_package_dir<'p>(root: &Path, source_dir: &'p Path) -> Option<&'p Path> {
    source_dir
        .ancestors()
        .take_while(|dir| *dir != root && dir.starts_with(root))
        .find(|dir| dir.join("package.json").traced_is_file())
}

/// Return the nearest directory above `source_dir` that holds a
/// `package.json`, when that directory is below the project root.
///
/// A Vite root is usually the package directory, so a root-relative
/// specifier in a nested package resolves against that package. The source
/// directory and the project root are tried separately.
fn nearest_package_dir_below_root<'p>(root: &Path, source_dir: &'p Path) -> Option<&'p Path> {
    source_dir
        .ancestors()
        .skip(1)
        .take_while(|dir| *dir != root && dir.starts_with(root))
        .find(|dir| dir.join("package.json").traced_is_file())
}

fn is_root_relative_importer(from_file: &Path) -> bool {
    from_file.extension().is_some_and(|extension| {
        matches!(
            extension.to_str(),
            Some(
                "html"
                    | "jsx"
                    | "tsx"
                    | "js"
                    | "ts"
                    | "mjs"
                    | "cjs"
                    | "mts"
                    | "cts"
                    | "gts"
                    | "gjs"
                    | "mdx"
            )
        )
    })
}

fn resolve_root_relative_from_dir(
    ctx: &ResolveContext<'_>,
    source_dir: &Path,
    relative: &str,
    style_context: bool,
) -> Option<ResolveResult> {
    let resolved = resolve_with_extension_policy(ctx, source_dir, relative, style_context).ok()?;
    let resolved_path = resolved.path();
    if let Some(&file_id) = ctx.raw_path_to_id.get(resolved_path) {
        return Some(ResolveResult::InternalModule(file_id));
    }
    let canonical = ctx.canonicalize_cache.get(resolved_path)?;
    if let Some(&file_id) = ctx.path_to_id.get(canonical.as_path()) {
        return Some(ResolveResult::InternalModule(file_id));
    }
    if let Some(fallback) = ctx.canonical_fallback
        && let Some(file_id) = fallback.get(&canonical)
    {
        return Some(ResolveResult::InternalModule(file_id));
    }
    None
}

#[cfg(all(test, not(miri)))]
mod tests {
    use std::fs;
    use std::path::Path;

    use fallow_types::discover::FileId;
    use fallow_types::extract::StyleImport;
    use rustc_hash::{FxHashMap, FxHashSet};

    use super::super::package_manifests::PackageManifests;
    use super::super::react_native;
    use super::super::specifier;
    use super::super::types::{
        CanonicalizeCache, ResolveContext, ResolveResult, ScopedPathAlias, TsconfigCache,
    };

    fn with_indexed_ctx<F: FnOnce(&ResolveContext<'_>)>(
        root: &Path,
        indexed: &[(&Path, FileId)],
        scoped_path_aliases: &[ScopedPathAlias],
        f: F,
    ) {
        let resolver = specifier::create_resolver(root, &[], &[]);
        let style_resolver = specifier::create_resolver(root, &[], &["style".to_string()]);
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
            style_resolver: &style_resolver,
            extensions: &extensions,
            path_to_id: &path_to_id,
            raw_path_to_id: &raw_path_to_id,
            workspace_roots: &workspace_roots,
            package_manifests: &PackageManifests::default(),
            has_deno_import_maps: false,
            condition_names: &condition_names,
            path_aliases: &[],
            scoped_path_aliases,
            scss_include_paths: &[],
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
    fn html_root_relative_resolves_subpackage_public_and_nested_package_public() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("web/public/sub")).unwrap();
        fs::create_dir_all(root.join("web/pages")).unwrap();
        fs::create_dir_all(root.join("public")).unwrap();

        fs::write(root.join("web/package.json"), r#"{"name":"web"}"#).unwrap();
        let web_index = root.join("web/index.html");
        let nested_html = root.join("web/pages/about.html");
        let web_theme = root.join("web/public/theme-init.js");
        let web_icon = root.join("web/public/icon.svg");
        let web_secret = root.join("web/secret.js");
        let root_only = root.join("public/root-only.js");
        let root_theme = root.join("public/theme-init.js");

        fs::write(&web_index, "<script src=\"/theme-init.js\"></script>").unwrap();
        fs::write(&nested_html, "<script src=\"/theme-init.js\"></script>").unwrap();
        fs::write(&web_theme, "console.log('web');").unwrap();
        fs::write(&web_icon, "<svg/>").unwrap();
        fs::write(&web_secret, "console.log('secret');").unwrap();
        fs::write(&root_only, "console.log('root');").unwrap();
        fs::write(&root_theme, "console.log('root-theme');").unwrap();

        let indexed = [
            (web_theme.as_path(), FileId(1)),
            (root_only.as_path(), FileId(2)),
            (root_theme.as_path(), FileId(3)),
        ];
        with_indexed_ctx(root, &indexed, &[], |ctx| {
            assert!(
                matches!(
                    specifier::resolve_specifier(
                        ctx,
                        &web_index,
                        "/theme-init.js",
                        StyleImport::None
                    ),
                    ResolveResult::InternalModule(FileId(1))
                ),
                "subpackage public asset must take precedence over repo root public asset"
            );
            assert!(
                matches!(
                    specifier::resolve_specifier(
                        ctx,
                        &web_index,
                        "/theme-init.js?v=1",
                        StyleImport::None
                    ),
                    ResolveResult::InternalModule(FileId(1))
                ),
                "query suffix on subpackage public asset must still resolve"
            );
            assert!(
                matches!(
                    specifier::resolve_specifier(ctx, &web_index, "/icon.svg", StyleImport::None),
                    ResolveResult::ExternalFile(ref p) if p.ends_with("web/public/icon.svg")
                ),
                "unindexed external asset in subpackage public/ must resolve"
            );
            assert!(
                matches!(
                    specifier::resolve_specifier(
                        ctx,
                        &nested_html,
                        "/theme-init.js",
                        StyleImport::None
                    ),
                    ResolveResult::InternalModule(FileId(1))
                ),
                "nested HTML under subpackage must resolve via nearest package public/"
            );
            assert!(
                matches!(
                    specifier::resolve_specifier(
                        ctx,
                        &web_index,
                        "/root-only.js",
                        StyleImport::None
                    ),
                    ResolveResult::InternalModule(FileId(2))
                ),
                "missing in subpackage public/ must still fall back to repo root public/"
            );
            for bad in ["/", "/?v=1", "/sub", "/../secret.js", "/missing.js"] {
                assert!(
                    matches!(
                        specifier::resolve_specifier(ctx, &web_index, bad, StyleImport::None),
                        ResolveResult::Unresolvable(ref s) if s == bad
                    ),
                    "invalid or missing path {bad} must stay Unresolvable"
                );
            }
        });
    }

    /// Issue #7216: a page of a site folder without a `package.json` resolves a
    /// snippet import only from that folder. A nested package and a file outside
    /// the site do not use the site folder.
    #[test]
    fn site_alias_resolves_root_relative_imports_of_its_own_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for file in [
            "docs/guides/page.mdx",
            "docs/snippets/note.mdx",
            "docs/demo/package.json",
            "docs/demo/src/boot.jsx",
            "docs/src/boot.jsx",
            "src/app.jsx",
            "other/page.mdx",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}").unwrap();
        }
        let note = root.join("docs/snippets/note.mdx");
        let alias = ScopedPathAlias {
            scope: "docs".to_string(),
            prefix: "/".to_string(),
            replacement: "docs".to_string(),
        };
        let demo = root.join("docs/demo/src/boot.jsx");
        let app = root.join("src/app.jsx");
        let indexed = [
            (note.as_path(), FileId(1)),
            (demo.as_path(), FileId(2)),
            (app.as_path(), FileId(3)),
        ];
        with_indexed_ctx(root, &indexed, &[alias], |ctx| {
            for (from, specifier, expected) in [
                ("docs/guides/page.mdx", "/snippets/note.mdx", Some(1)),
                ("docs/guides/page.mdx", "/src/app.jsx", None),
                ("docs/demo/index.jsx", "/src/boot.jsx", Some(2)),
                ("other/page.mdx", "/snippets/note.mdx", None),
                ("other/page.mdx", "/src/app.jsx", Some(3)),
            ] {
                let result = specifier::resolve_specifier(
                    ctx,
                    &root.join(from),
                    specifier,
                    StyleImport::None,
                );
                let file = match result {
                    ResolveResult::InternalModule(FileId(id)) => Some(id),
                    _ => None,
                };
                assert_eq!(file, expected, "{specifier} in {from}");
            }
        });
    }
}
