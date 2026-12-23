//! Stylesheet imports: which imports load a stylesheet, which ones use the Sass
//! file names, and the Sass fallbacks.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use oxc_resolver::ResolveOptions;
use rustc_hash::FxHashSet;

use super::fallbacks::{
    try_css_extension_fallback, try_scss_include_path_fallback, try_scss_node_modules_fallback,
    try_scss_partial_fallback,
};
use super::literal_question_mark::{is_script_extension, with_appended_extension};
use super::path_info::is_bare_specifier;
use super::react_native::build_condition_names;
use super::specifier::{resolve_specifier};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::installed_package_dir;
use super::workspace_alias::try_unscoped_sass_workspace_fallback;
use crate::read_trace::Resolver;

/// The file names that an import without an extension can select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StyleLookup {
    /// A script import, or an `@plugin` or `@config` of a stylesheet. A stylesheet has no
    /// priority.
    Script,
    /// A plain CSS import: the stylesheet extensions, without the Sass names.
    Css,
    /// A Sass import: also partials, directory indexes and load paths.
    Sass,
}

impl StyleLookup {
    /// The extensions that the import can leave out, in lookup order.
    const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &[".css", ".scss", ".sass"],
            Self::Sass => &[".scss", ".sass", ".css"],
        }
    }

    /// The `exports` conditions that the import adds.
    pub(super) const fn export_conditions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &["style"],
            Self::Sass => &["sass", "style"],
        }
    }

    /// Whether `path` is a file that the import can load. A stylesheet import
    /// never loads a script or a component file.
    pub(super) fn accepts(self, path: &Path) -> bool {
        self == Self::Script
            || !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    is_script_extension(ext) || matches!(ext, "vue" | "svelte" | "astro")
                })
    }
}

/// The resolvers of stylesheet imports. They add only stylesheet extensions, so
/// a script with the same name does not hide a stylesheet. They share the
/// filesystem and PnP caches of the main resolver.
pub(super) struct StyleResolvers {
    css: Resolver,
    sass: Resolver,
}

impl StyleResolvers {
    pub(super) fn new(
        resolver: &Resolver,
        active_plugins: &[String],
        extra_conditions: &[String],
    ) -> Self {
        let create = |lookup: StyleLookup| {
            let names = || lookup.export_conditions().iter().map(ToString::to_string);
            let mut conditions = extra_conditions.to_vec();
            conditions.extend(names());
            let options = resolver.options().clone();
            resolver.clone_with_options(ResolveOptions {
                condition_names: build_condition_names(active_plugins, &conditions),
                // A bundler reads the fields with the names of the conditions.
                main_fields: names().chain(options.main_fields.clone()).collect(),
                extensions: lookup
                    .extensions()
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                ..options
            })
        };
        Self {
            css: create(StyleLookup::Css),
            sass: create(StyleLookup::Sass),
        }
    }

    /// The resolver of a stylesheet import, or `None` for a script import. A
    /// result that is not a stylesheet does not count.
    pub(super) const fn get(&self, lookup: StyleLookup) -> Option<&Resolver> {
        match lookup {
            StyleLookup::Script => None,
            StyleLookup::Css => Some(&self.css),
            StyleLookup::Sass => Some(&self.sass),
        }
    }

    /// [`Self::get`] for a specifier that leaves out the stylesheet extension.
    pub(super) fn for_extensionless(
        &self,
        lookup: StyleLookup,
        specifier: &str,
    ) -> Option<&Resolver> {
        self.get(lookup)
            .filter(|_| !is_style_file(Path::new(specifier)))
    }
}

/// The stylesheets of the project, collected on the first use.
#[derive(Default)]
pub(super) struct StylesheetIds(OnceLock<FxHashSet<FileId>>);

impl StylesheetIds {
    fn contains(&self, ctx: &ResolveContext<'_>, file_id: FileId) -> bool {
        self.0
            .get_or_init(|| {
                ctx.raw_path_to_id
                    .iter()
                    .filter(|(path, _)| {
                        is_style_file(path) || path.extension().is_some_and(|ext| ext == "less")
                    })
                    .map(|(_, file_id)| *file_id)
                    .collect()
            })
            .contains(&file_id)
    }
}

/// The lookup of an import. The extension of the importer decides when the
/// import has no syntax of its own.
pub(super) fn style_lookup(style: StyleImport, from_file: &Path) -> StyleLookup {
    match style {
        StyleImport::Sass => StyleLookup::Sass,
        StyleImport::Css => StyleLookup::Css,
        StyleImport::Plugin | StyleImport::Config => StyleLookup::Script,
        StyleImport::None => match from_file.extension().and_then(|ext| ext.to_str()) {
            Some("scss" | "sass") => StyleLookup::Sass,
            Some("css") => StyleLookup::Css,
            _ => StyleLookup::Script,
        },
    }
}

/// Whether the import loads a stylesheet: it comes from a stylesheet file or from
/// an SFC `<style>` block. An `@plugin` or `@config` loads a script.
pub(super) fn is_style_context(style: StyleImport, from_file: &Path) -> bool {
    style_lookup(style, from_file) != StyleLookup::Script
}

/// Whether the import uses the Sass file names: partials, directory indexes and
/// load paths. Plain CSS and `@plugin` do not.
pub(super) fn uses_sass_lookup(style: StyleImport, from_file: &Path) -> bool {
    style_lookup(style, from_file) == StyleLookup::Sass
}

pub(super) fn is_style_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass"))
}

/// Whether `result` is a stylesheet of the project. The extractor writes the
/// bare Sass specifier `ui/theme` as `./ui/theme`, so an alias lookup for it can
/// also match a relative path to a missing file. A script then does not count.
pub(super) fn is_project_stylesheet(ctx: &ResolveContext<'_>, result: &ResolveResult) -> bool {
    result
        .internal_file_id()
        .is_some_and(|file_id| ctx.stylesheet_ids.contains(ctx, file_id))
}

/// The files that a stylesheet import can mean when an alias or a load path
/// expands it to `target`, in lookup order. Empty for a script import:
/// `_name.scss` is not a module that a script can name.
///
/// Sass tries a file and its partial with each extension, and then the index
/// files of a directory. A plain CSS import has no partial and no index.
pub(super) fn stylesheet_candidates(target: &Path, lookup: StyleLookup) -> Vec<PathBuf> {
    let partial = target
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|_| lookup == StyleLookup::Sass)
        .map(|name| target.with_file_name(format!("_{name}")));
    if lookup != StyleLookup::Script && is_style_file(target) {
        return std::iter::once(target.to_path_buf())
            .chain(partial)
            .collect();
    }
    let names = match lookup {
        StyleLookup::Script => vec![],
        StyleLookup::Css => vec![(target.to_path_buf(), None)],
        StyleLookup::Sass => vec![
            (target.to_path_buf(), partial),
            (target.join("index"), Some(target.join("_index"))),
        ],
    };
    let mut candidates = Vec::with_capacity(12);
    for (plain, partial) in names {
        for extension in lookup.extensions() {
            candidates.push(with_appended_extension(&plain, extension));
            candidates.extend(
                partial
                    .iter()
                    .map(|partial| with_appended_extension(partial, extension)),
            );
        }
    }
    candidates
}

/// Try the SCSS-specific resolution fallbacks in order: local partial,
/// framework-supplied include paths, workspace packages, and `node_modules/`.
///
/// Applies to a Sass import, see [`uses_sass_lookup`].
/// Returns `None` when none of the fallbacks produce a hit, so the outer error
/// path continues to the generic alias / bare / workspace fallbacks.
pub(super) fn try_scss_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if !uses_sass_lookup(style, from_file) {
        return None;
    }
    try_css_extension_fallback(ctx, from_file, specifier)
        .or_else(|| try_scss_partial_fallback(ctx, from_file, specifier))
        .or_else(|| try_scss_include_path_fallback(ctx, from_file, specifier))
        .or_else(|| try_unscoped_sass_workspace_fallback(ctx, from_file, specifier, style))
        .or_else(|| try_scss_node_modules_fallback(ctx, from_file, specifier))
}

/// Resolve the path of a Tailwind CSS `@config`.
///
/// Tailwind 3 reads each path from the directory of the stylesheet. Tailwind 4
/// reads a bare path from a package. A file next to the stylesheet goes first,
/// because a build with Tailwind 4 fails when only that file exists.
pub(super) fn resolve_tailwind_config(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> ResolveResult {
    let resolve =
        |specifier: &str| resolve_specifier(ctx, from_file, specifier, StyleImport::Plugin);
    if !is_bare_specifier(specifier) {
        return resolve(specifier);
    }
    let local = resolve(&format!("./{specifier}"));
    if local.internal_file_id().is_some() {
        return local;
    }
    match resolve(specifier) {
        // The name of a missing file is not the name of a missing package.
        ResolveResult::NpmPackage(package)
            if !ctx
                .package_manifests
                .declares_dependency(from_file, &package)
                && installed_package_dir(from_file, &package).is_none()
                && Path::new(specifier)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(is_script_extension) =>
        {
            ResolveResult::Unresolvable(specifier.to_string())
        }
        result => result,
    }
}

/// The package that a plain CSS import such as `animate.css` names.
///
/// The extractor writes the name as `./animate.css`, because a file next to the
/// stylesheet goes first. Only a declared dependency counts, so that a missing
/// file is still reported.
pub(super) fn try_css_named_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let name = specifier.strip_prefix("./")?;
    (is_style_context(style, from_file)
        && is_style_file(Path::new(name))
        && ctx.package_manifests.declares_dependency(from_file, name))
    .then(|| ResolveResult::NpmPackage(name.to_owned()))
}
