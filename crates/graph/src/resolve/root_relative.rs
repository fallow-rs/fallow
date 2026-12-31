//! Resolve a specifier that starts with `/` against a project directory.
//!
//! Vite, Docusaurus and similar tools read such a specifier from a root
//! directory, not from the filesystem root. A plugin that knows the root
//! directory of a site gives the site folder an alias with the prefix `/`.

use std::path::{Path, PathBuf};

use super::application_root::{Framework, application_roots, is_in_nested_app};
use super::fallbacks::{
    lookup_internal_file_id, matches_plugin_path_alias, try_path_alias_fallback,
};
use super::literal_question_mark::with_appended_extension;
use super::package_aliases::is_package_alias_replacement;
use super::project_root::is_inside_project_root;
use super::specifier::{
    is_js_ts_extension, matches_nearest_tsconfig_path_alias, resolve_filesystem_path,
    resolve_with_extension_policy,
};
use super::static_dirs::{
    is_safe_static_dir_relative_path, resolve_through_app_mounts, resolve_through_mounts,
};
use super::style_context::{StyleLookup, is_style_file};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::{has_url_query, strip_url_suffix};
use crate::read_trace::TracedPath;

/// The kind of importer, which decides the root directories of a `/...`
/// specifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootImporter {
    /// An HTML or MDX page. It can be in the root of an app without a
    /// `package.json`.
    Page,
    /// A script. A tool can run it with its own directory as the working
    /// directory.
    Script,
    /// A stylesheet or a component file. Only a bundler reads it.
    Bundled(BundledSyntax),
}

/// The syntax of an import that only a bundler reads. Each one has its own
/// file names, as in the resolvers of Vite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BundledSyntax {
    /// A script import of a component file.
    Script,
    Css,
    Sass,
    Less,
}

impl BundledSyntax {
    /// The extensions that a stylesheet import can leave out, in lookup order.
    const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &[".css"],
            Self::Sass => &[".scss", ".sass", ".css"],
            Self::Less => &[".less", ".css"],
        }
    }
}

impl RootImporter {
    fn of(from_file: &Path, lookup: StyleLookup) -> Option<Self> {
        let extension = from_file.extension()?.to_str()?;
        match extension {
            "html" | "mdx" | "md" => return Some(Self::Page),
            "jsx" | "tsx" | "js" | "ts" | "mjs" | "cjs" | "mts" | "cts" | "gts" | "gjs" => {
                return Some(Self::Script);
            }
            "css" | "scss" | "sass" | "less" | "vue" | "svelte" | "astro" => {}
            _ => return None,
        }
        Some(Self::Bundled(match lookup {
            StyleLookup::Css => BundledSyntax::Css,
            StyleLookup::Sass => BundledSyntax::Sass,
            StyleLookup::Less => BundledSyntax::Less,
            StyleLookup::Script if extension == "less" => BundledSyntax::Less,
            StyleLookup::Script => BundledSyntax::Script,
        }))
    }
}

pub(super) fn try_root_relative_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    if !specifier.starts_with('/') {
        return None;
    }
    let relative = format!(".{specifier}");
    let source_dir = from_file.parent().unwrap_or(ctx.root);
    let importer = match RootImporter::of(from_file, lookup)? {
        RootImporter::Bundled(syntax) => {
            return resolve_bundled(ctx, from_file, specifier, syntax);
        }
        importer => importer,
    };
    let site_dir = site_dir(ctx, from_file, source_dir);
    let base_dirs = match &site_dir {
        Some(site) => [Some(site.as_path()), None, None],
        None => root_relative_base_dirs(ctx.root, importer, source_dir),
    };
    if let Some(result) = base_dirs
        .iter()
        .flatten()
        .find_map(|dir| resolve_root_relative_from_dir(ctx, dir, &relative, lookup))
    {
        return Some(result);
    }
    let served = if has_extension(from_file, "html") {
        base_dirs.iter().flatten().find_map(|dir| {
            try_public_asset(ctx, dir, specifier).or_else(|| try_served_file(ctx, dir, specifier))
        })
    } else {
        resolve_public_import(ctx, source_dir, specifier)
    };
    if served.is_some() {
        return served;
    }
    if is_markdown_page(from_file)
        && let Some(result) = base_dirs
            .iter()
            .flatten()
            .find_map(|dir| resolve_root_relative_external(ctx, dir, &relative, lookup))
    {
        return Some(result);
    }
    // Only now do the aliases apply, as tsconfig `paths` and then plugin
    // aliases in the later steps. An alias can come from a test config or from
    // another package, so it does not replace a file of a root directory.
    // TypeScript applies `paths` to `/...` too, and the alias table holds only
    // one target of a pattern.
    if try_path_alias_fallback(ctx, from_file, specifier, lookup).is_some()
        || importer == RootImporter::Script
            && matches_nearest_tsconfig_path_alias(ctx, from_file, specifier)
    {
        return None;
    }
    Some(ResolveResult::Unresolvable(specifier.to_string()))
}

/// The target of the `/` alias of the deepest folder that contains
/// `from_file`, a page or a component of a site. It is the only base directory
/// of such an import. A package or an app below the site folder does not use it.
fn site_dir(ctx: &ResolveContext<'_>, from_file: &Path, source_dir: &Path) -> Option<PathBuf> {
    let extension = from_file.extension()?.to_str()?;
    if !matches!(extension, "mdx" | "md" | "jsx" | "tsx") {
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
    (!is_in_nested_app(ctx, &site, source_dir)).then_some(site)
}

/// Resolve a root-relative import of a stylesheet or a component file as Vite
/// does. A plain CSS import reads the `public` directory first. A bundler alias
/// goes next, also when its target does not exist. The application root goes
/// last.
///
/// Sass and Less keep an `@import` of a `.css` file as a plain CSS import. A
/// Sass `@use` does not read `public`, but the import does not say which
/// directive it comes from.
///
/// `None` leaves the specifier to the later steps, which apply the aliases.
fn resolve_bundled(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    syntax: BundledSyntax,
) -> Option<ResolveResult> {
    let source_dir = from_file.parent().unwrap_or(ctx.root);
    let roots = application_roots(ctx, source_dir);
    let is_plain_css = match syntax {
        BundledSyntax::Script => false,
        BundledSyntax::Css => true,
        BundledSyntax::Sass | BundledSyntax::Less => {
            has_extension(Path::new(strip_url_suffix(specifier)), "css")
        }
    };
    if is_plain_css
        && roots.serves_public
        && let Some(result) = roots
            .dirs
            .iter()
            .find_map(|root| try_public_asset(ctx, root, specifier))
    {
        return Some(result);
    }
    if matches_plugin_path_alias(ctx, from_file, specifier) {
        return None;
    }
    if syntax == BundledSyntax::Script {
        return roots
            .dirs
            .iter()
            .find_map(|root| resolve_component_script(ctx, root, specifier))
            .or_else(|| resolve_public_import(ctx, source_dir, specifier));
    }
    let relative = strip_url_suffix(specifier).strip_prefix('/')?;
    roots
        .dirs
        .iter()
        .flat_map(|root| stylesheet_names(&root.join(relative), syntax))
        .find_map(|path| resolve_existing_file(ctx, &path))
}

/// Resolve a script import of a component file. A script import names a
/// stylesheet only with its extension.
fn resolve_component_script(
    ctx: &ResolveContext<'_>,
    root: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    let relative = format!(".{specifier}");
    let resolved = resolve_with_extension_policy(ctx, root, &relative, StyleLookup::Script).ok()?;
    let is_stylesheet = |path: &Path| is_style_file(path) || has_extension(path, "less");
    if is_stylesheet(resolved.path()) && !is_stylesheet(Path::new(strip_url_suffix(specifier))) {
        return None;
    }
    lookup_internal_file_id(ctx, resolved.path()).map(ResolveResult::InternalModule)
}

/// The files that a stylesheet import of `target` can mean, in the lookup order
/// of Vite: the exact name, then each extension. Sass then tries the partial
/// and the index file of a directory, which can also have the partial prefix.
fn stylesheet_names(target: &Path, syntax: BundledSyntax) -> Vec<PathBuf> {
    let mut stems = vec![target.to_path_buf()];
    if syntax == BundledSyntax::Sass {
        let partial = target
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| target.with_file_name(format!("_{name}")));
        stems.extend(partial.clone());
        for dir in std::iter::once(stems[0].clone()).chain(partial) {
            stems.extend([dir.join("index"), dir.join("_index")]);
        }
    }
    stems
        .into_iter()
        .flat_map(|stem| {
            let named = syntax
                .extensions()
                .iter()
                .map(|extension| with_appended_extension(&stem, extension))
                .collect::<Vec<_>>();
            std::iter::once(stem).chain(named)
        })
        .filter(|path| StyleLookup::Css.accepts(path))
        .collect()
}

/// Resolve a file of the `public` directory, which the server gives at `/`.
fn try_public_asset(
    ctx: &ResolveContext<'_>,
    base_dir: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    try_served_file(ctx, &base_dir.join("public"), specifier)
}

/// Resolve a script import to a file that Vite serves at `/`: a file of the
/// configured directory, else of `public`. A config can also name a directory
/// outside its app.
fn resolve_public_import(
    ctx: &ResolveContext<'_>,
    source_dir: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    let roots = application_roots(ctx, source_dir);
    if !can_import_from_public(specifier, roots.framework) {
        return None;
    }
    let url_path = strip_url_suffix(specifier);
    let app_dir = nearest_package_dir(ctx.root, source_dir).unwrap_or(ctx.root);
    if let Some(result) = resolve_through_app_mounts(ctx, app_dir, url_path) {
        return Some(result);
    }
    if !matches!(roots.framework, Framework::Vite | Framework::Astro) {
        return None;
    }
    roots
        .dirs
        .iter()
        .find_map(|root| try_public_asset(ctx, root, specifier))
        .or_else(|| resolve_through_mounts(ctx, ctx.framework_static_dir_mappings, url_path))
}

/// Whether Vite accepts a script import of a served file. With `?url` it
/// accepts each file. Without it, it refuses a script, a stylesheet and a JSON
/// file, and Astro refuses an image without a query.
fn can_import_from_public(specifier: &str, framework: Framework) -> bool {
    if has_url_query(specifier) {
        return true;
    }
    let target = Path::new(strip_url_suffix(specifier));
    let is_astro_image =
        framework == Framework::Astro && !specifier.contains('?') && is_image(target);
    !(is_js_ts_extension(target)
        || is_style_file(target)
        || has_extension(target, "json")
        || is_astro_image)
}

/// Whether Astro reads the file as an image.
fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension,
                "heic" | "heif" | "avif" | "jpeg" | "jpg" | "png" | "tiff" | "webp" | "gif" | "svg"
            )
        })
}

/// Resolve a root-relative URL to an existing file below `served_dir`. The file
/// can have an extension that Fallow does not index, such as `.tsrx`.
fn try_served_file(
    ctx: &ResolveContext<'_>,
    served_dir: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    let relative = strip_url_suffix(specifier).strip_prefix('/')?;
    if relative.is_empty() || !is_safe_static_dir_relative_path(relative) {
        return None;
    }

    resolve_existing_file(ctx, &served_dir.join(relative))
}

/// Resolve a URL path to a project file in the public directory of the app at
/// `app_dir`. Vite, Next.js, Astro, Create React App and similar tools serve
/// `public/` at the root of the site.
pub(super) fn resolve_public_dir_file(
    ctx: &ResolveContext<'_>,
    app_dir: &Path,
    url_path: &str,
) -> Option<ResolveResult> {
    let relative = url_path.trim_start_matches("./").trim_start_matches('/');
    if relative.is_empty() || !is_safe_static_dir_relative_path(relative) {
        return None;
    }
    let candidate = app_dir.join("public").join(relative);
    resolve_filesystem_path(ctx, &candidate).filter(|target| target.internal_file_id().is_some())
}

pub(super) fn resolve_existing_file(
    ctx: &ResolveContext<'_>,
    path: &Path,
) -> Option<ResolveResult> {
    let resolved = resolve_filesystem_path(ctx, path)?;
    if let ResolveResult::ExternalFile(_) = resolved
        && !path.traced_is_file()
    {
        return None;
    }
    Some(resolved)
}

fn has_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .is_some_and(|extension| extension == expected)
}

fn is_markdown_page(path: &Path) -> bool {
    has_extension(path, "mdx") || has_extension(path, "md")
}

/// Resolve a root-relative specifier to an existing project file that is not
/// in the file index. An MDX file imports content partials such as
/// `/docs/partials/_note.md`, and Fallow does not index `.md` files. A
/// relative import of the same file gives an external file too.
fn resolve_root_relative_external(
    ctx: &ResolveContext<'_>,
    base_dir: &Path,
    relative: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    let resolved = resolve_with_extension_policy(ctx, base_dir, relative, lookup).ok()?;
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
    importer: RootImporter,
    source_dir: &'p Path,
) -> [Option<&'p Path>; 3] {
    if importer == RootImporter::Page {
        let package_dir = nearest_package_dir_below_root(root, source_dir);
        return [
            Some(source_dir),
            package_dir,
            (source_dir != root).then_some(root),
        ];
    }
    let package_dir = nearest_package_dir(root, source_dir);
    let fallback_source =
        (importer == RootImporter::Script && source_dir != root && package_dir != Some(source_dir))
            .then_some(source_dir);
    [package_dir, Some(root), fallback_source]
}

/// Return the nearest directory at or above `source_dir` that holds a
/// `package.json`, when that directory is below the project root.
pub(super) fn nearest_package_dir<'p>(root: &Path, source_dir: &'p Path) -> Option<&'p Path> {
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

fn resolve_root_relative_from_dir(
    ctx: &ResolveContext<'_>,
    source_dir: &Path,
    relative: &str,
    lookup: StyleLookup,
) -> Option<ResolveResult> {
    let resolved = resolve_with_extension_policy(ctx, source_dir, relative, lookup).ok()?;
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
            scoped_path_aliases,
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

    /// `expected` is the target, or `None` for an unresolved import.
    fn assert_resolves(
        ctx: &ResolveContext<'_>,
        from: &Path,
        style: StyleImport,
        specifier: &str,
        expected: Option<FileId>,
    ) {
        let result = specifier::resolve_specifier(ctx, from, specifier, style);
        let message = format!("{} {style:?} {specifier}: {result:?}", from.display());
        assert_eq!(result.internal_file_id(), expected, "{message}");
        assert_eq!(
            matches!(result, ResolveResult::Unresolvable(_)),
            expected.is_none(),
            "{message}"
        );
    }

    /// A bundler reads `/a.css` from the application root with the file names of
    /// the stylesheet syntax. Only an import of plain CSS reads `public`.
    #[test]
    fn stylesheets_and_components_resolve_from_the_package_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let files = [
            "web/src/theme.css",
            "web/src/_grid.scss",
            "web/src/vars.less",
            "web/src/util.ts",
            "web/public/reset.css",
            "shared/tokens.css",
            "web/src/deep/local.css",
            "web/public/both.css",
            "web/both.css",
            "web/src/vars.ts",
            "web/public/only.scss",
            "web/src/_kit/_index.scss",
            "plain/main.css",
            "plain/site/main.css",
            "plain/site/page.css",
            "laravel/public/main.css",
            "plain/nx/main.css",
        ]
        .map(|file| root.join(file));
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        fs::write(root.join("web/package.json"), r#"{"name":"web"}"#).unwrap();
        fs::write(root.join("web/index.html"), "").unwrap();
        fs::write(root.join("web/src/package.json"), r#"{"type":"module"}"#).unwrap();
        fs::write(root.join("plain/package.json"), r#"{"dependencies":{}}"#).unwrap();
        fs::write(root.join("plain/site/index.html"), "").unwrap();
        for (file, contents) in [
            (
                "laravel/package.json",
                r#"{"devDependencies":{"laravel-vite-plugin":"3"}}"#,
            ),
            ("plain/nx/index.html", ""),
            ("plain/nx/project.json", "{}"),
        ] {
            fs::write(root.join(file), contents).unwrap();
        }
        let indexed: Vec<_> = files
            .iter()
            .map(|file| file.as_path())
            .zip((1..).map(FileId))
            .collect();

        with_indexed_ctx(root, &indexed, &[], |ctx| {
            for (importer, style, specifier, expected) in [
                ("a.css", StyleImport::None, "/src/theme.css", Some(1)),
                ("a.css", StyleImport::None, "/src/theme", Some(1)),
                ("a.css", StyleImport::None, "/src/grid", None),
                ("a.css", StyleImport::None, "/src/missing.css", None),
                ("a.css", StyleImport::None, "/reset.css", Some(5)),
                ("a.css", StyleImport::None, "/shared/tokens.css", None),
                ("a.css", StyleImport::None, "/both.css", Some(8)),
                ("a.css", StyleImport::None, "/local.css", None),
                ("a.css", StyleImport::Plugin, "/src/util", Some(4)),
                ("a.scss", StyleImport::None, "/src/grid", Some(2)),
                ("a.scss", StyleImport::None, "/src/grid?v=1", Some(2)),
                ("a.scss", StyleImport::None, "/only.scss", None),
                ("a.scss", StyleImport::None, "/reset.css", Some(5)),
                ("a.less", StyleImport::None, "/src/vars", Some(3)),
                ("a.less", StyleImport::None, "/both.css", Some(8)),
                ("A.vue", StyleImport::Css, "/src/theme.css", Some(1)),
                ("A.vue", StyleImport::Css, "/src/grid", None),
                ("A.vue", StyleImport::Sass, "/src/grid", Some(2)),
                ("A.vue", StyleImport::None, "/src/util", Some(4)),
                ("A.vue", StyleImport::None, "/src/theme", None),
                ("A.svelte", StyleImport::None, "/src/missing", None),
                ("a.scss", StyleImport::None, "/src/kit", Some(12)),
                // The Laravel plugin turns `public` off.
                ("laravel/css/a.css", StyleImport::None, "/main.css", None),
                // An Nx application has no manifest of its own.
                ("plain/nx/a.css", StyleImport::None, "/main.css", Some(17)),
                // A page below the package is the root only for its own files.
                ("plain/site/a.css", StyleImport::None, "/main.css", Some(13)),
                ("plain/site/a.css", StyleImport::None, "/page.css", Some(15)),
            ] {
                let from = if importer.contains('/') {
                    root.join(importer)
                } else {
                    root.join("web/src/deep").join(importer)
                };
                assert_resolves(ctx, &from, style, specifier, expected.map(FileId));
            }
        });
    }

    /// The `~/` alias of the Nuxt plugin names the source directory of a project.
    /// A layer has no alias, and the project around it builds the layer.
    #[test]
    fn nuxt_stylesheets_resolve_from_the_source_directory() {
        const APP: FileId = FileId(1);
        const ROOT: FileId = FileId(2);
        const PLAYGROUND: FileId = FileId(3);
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for file in [
            "nuxt.config.ts",
            "app/theme.css",
            "theme.css",
            "public/icons.css",
            "layers/ui/nuxt.config.ts",
            "playground/nuxt.config.ts",
            "playground/app/only.css",
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        let (app, outer) = (root.join("app/theme.css"), root.join("theme.css"));
        let playground = root.join("playground/app/only.css");
        let indexed: &[(&Path, FileId)] = &[(&app, APP), (&outer, ROOT), (&playground, PLAYGROUND)];

        with_indexed_ctx(root, indexed, &[], |ctx| {
            for (source_dir, expected) in [("app", APP), ("", ROOT)] {
                let aliases = [("~/".to_owned(), source_dir.to_owned())];
                let ctx = &ResolveContext {
                    path_aliases: &aliases,
                    ..*ctx
                };
                let resolves = |importer: &str, specifier: &str, expected| {
                    let style = StyleImport::None;
                    assert_resolves(ctx, &root.join(importer), style, specifier, expected);
                };
                for importer in ["app/a.css", "shared/a.css", "layers/ui/a.css"] {
                    resolves(importer, "/theme.css", Some(expected));
                    resolves(importer, "/only.css", None);
                }
                if expected == APP {
                    resolves("app/a.css", "/icons.css", None);
                }
                resolves("playground/app/a.css", "/only.css", Some(PLAYGROUND));
            }
        });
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
            "docs/kit/vite.config.ts",
            "docs/kit/src/boot.jsx",
            "docs/src/boot.jsx",
            "docs/ui/button.jsx",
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
            fallback_scope: None,
        };
        // A second alias of the site folder that also matches `/ui/...`.
        let ui_alias = ScopedPathAlias {
            scope: "docs".to_string(),
            prefix: "/ui/".to_string(),
            replacement: "docs/ui-kit".to_string(),
            fallback_scope: None,
        };
        let button = root.join("docs/ui/button.jsx");
        let demo = root.join("docs/demo/src/boot.jsx");
        let kit = root.join("docs/kit/src/boot.jsx");
        let app = root.join("src/app.jsx");
        let indexed = [
            (note.as_path(), FileId(1)),
            (demo.as_path(), FileId(2)),
            (app.as_path(), FileId(3)),
            (kit.as_path(), FileId(4)),
            (button.as_path(), FileId(5)),
        ];
        with_indexed_ctx(root, &indexed, &[alias, ui_alias], |ctx| {
            for (from, specifier, expected) in [
                ("docs/index.mdx", "/snippets/note.mdx", Some(1)),
                ("docs/guides/page.mdx", "/snippets/note.mdx", Some(1)),
                ("docs/guides/page.md", "/snippets/note.mdx", Some(1)),
                ("docs/guides/page.mdx", "/src/app.jsx", None),
                ("docs/guides/page.md", "/src/app.jsx", None),
                ("docs/demo/index.jsx", "/src/boot.jsx", Some(2)),
                ("docs/demo/App.vue", "/src/boot.jsx", Some(2)),
                ("docs/kit/App.vue", "/src/boot.jsx", Some(4)),
                ("docs/kit/index.jsx", "/src/boot.jsx", Some(4)),
                ("docs/guides/Card.vue", "/ui/button.jsx", Some(5)),
                ("docs/demo/App.vue", "/ui/button.jsx", None),
                ("other/page.mdx", "/snippets/note.mdx", None),
                ("other/page.mdx", "/src/app.jsx", Some(3)),
                ("other/page.md", "/src/app.jsx", Some(3)),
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

    /// An HTML page also reads `public` before an alias, and it does not read
    /// the `paths` of a tsconfig.
    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn aliases_that_start_with_a_slash_resolve_after_the_root_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let files = [
            "src/lib/util.ts",
            "src/both.ts",
            "lib/both.ts",
            "types/shim.ts",
            "src/lib/mocked.ts",
            "src/only.ts",
            "web/src/lib/util.ts",
            "public/boot.js",
            "src/boot.js",
        ]
        .map(|file| root.join(file));
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        fs::write(root.join("web/package.json"), r#"{"name":"web"}"#).unwrap();
        fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"paths":{"/#/*":["./types/*"],"/lib/*":["./src/lib/*"]}},"include":["src"]}"#,
        )
        .unwrap();
        let indexed: Vec<_> = files
            .iter()
            .map(|file| file.as_path())
            .zip((1..).map(FileId))
            .collect();
        let aliases = [
            ("/@", "src"),
            ("/src/lib", "types"),
            ("/", "src"),
            ("/lib/mocked", "types/shim"),
        ]
        .map(|(prefix, target)| (prefix.to_owned(), target.to_owned()));

        with_indexed_ctx(root, &indexed, &[], |ctx| {
            let ctx = &ResolveContext {
                path_aliases: &aliases,
                ..*ctx
            };
            for (importer, specifier, expected) in [
                ("src/main.ts", "/@/lib/util", Some(1)),
                ("src/main.tsx", "/@/lib/util", Some(1)),
                ("vite.config.js", "/@/lib/util", Some(1)),
                ("index.html", "/@/lib/util.ts", Some(1)),
                ("src/main.ts", "/@/lib/missing", None),
                ("src/main.ts", "/@x/lib/util", None),
                // The alias `/` applies too.
                ("vite.config.js", "/only", Some(6)),
                // A file of a root directory stays, also below a nested package.
                ("src/main.ts", "/lib/both", Some(3)),
                ("web/src/main.ts", "/src/lib/util", Some(7)),
                // A `public` file stays for a page.
                ("index.html", "/boot.js", Some(8)),
                // TypeScript `paths`, also from a script outside `include`.
                ("src/main.ts", "/#/shim", Some(4)),
                ("scripts/build.js", "/#/shim", Some(4)),
                ("src/main.ts", "/#/missing", None),
                // `paths` applies before a plugin alias, as for other aliases.
                ("src/main.ts", "/lib/mocked", Some(5)),
                ("index.html", "/#/shim.ts", None),
            ] {
                let from = root.join(importer);
                assert_resolves(
                    ctx,
                    &from,
                    StyleImport::None,
                    specifier,
                    expected.map(FileId),
                );
            }
        });
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn sass_import_prefers_partial_over_sibling_json_unless_json_is_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        for file in [
            "src/app.scss",
            "src/_tokens.scss",
            "src/tokens.json",
            "src/theme.json",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}").unwrap();
        }
        let partial = root.join("src/_tokens.scss");
        let tokens_json = root.join("src/tokens.json");
        let theme_json = root.join("src/theme.json");
        let indexed = [
            (partial.as_path(), FileId(1)),
            (tokens_json.as_path(), FileId(2)),
            (theme_json.as_path(), FileId(3)),
        ];
        with_indexed_ctx(root, &indexed, &[], |ctx| {
            let from = root.join("src/app.scss");
            for style_import in [StyleImport::None, StyleImport::Sass] {
                for (specifier, expected) in [
                    ("./tokens", Some(1)),
                    ("./tokens.json", Some(2)),
                    ("./tokens.json?raw", Some(2)),
                    ("./theme", None),
                ] {
                    let result = specifier::resolve_specifier(ctx, &from, specifier, style_import);
                    let file = match result {
                        ResolveResult::InternalModule(FileId(id)) => Some(id),
                        _ => None,
                    };
                    assert_eq!(file, expected, "{style_import:?} {specifier}");
                }
            }
        });
    }
}
