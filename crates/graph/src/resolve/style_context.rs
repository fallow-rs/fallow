//! Stylesheet imports: which imports load a stylesheet, which ones use the Sass
//! file names, and the Sass fallbacks.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_types::discover::FileId;
use fallow_types::extract::StyleImport;
use oxc_resolver::ResolveOptions;
use rustc_hash::FxHashSet;

use super::fallbacks::{
    matches_plugin_path_alias, try_css_extension_fallback, try_include_path_fallback,
    try_node_modules_stylesheet, try_path_alias_fallback, try_scss_partial_fallback,
};
use super::file_attempt::{ResolveFileAttempt, resolve_file_with_tsconfig_fallback};
use super::literal_question_mark::{is_script_extension, with_appended_extension};
use super::path_info::{extract_package_name, is_bare_specifier};
use super::react_native::build_condition_names;
use super::root_relative::try_root_relative_specifier;
use super::specifier::{
    resolve_request, resolve_specifier, try_style_condition_package_resolution,
};
use super::style_load_paths::try_config_load_paths;
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::{installed_package_dir, strip_url_suffix};
use super::workspace_alias::try_unscoped_workspace_stylesheet;
use crate::read_trace::Resolver;

/// The file names that an import without an extension can select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StyleLookup {
    /// A script import, or an `@plugin` or `@config` of a stylesheet. A stylesheet has no
    /// priority.
    Script,
    /// An import of the CSS step of a bundler: only the `.css` extension.
    Css,
    /// A Sass import: also partials, directory indexes and load paths.
    Sass,
    /// A Less import: also load paths, without partials and directory indexes.
    Less,
}

impl StyleLookup {
    /// The extensions that the import can leave out, in lookup order.
    pub(super) const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &[".css"],
            Self::Sass => &[".scss", ".sass", ".css"],
            Self::Less => &[".less", ".css"],
        }
    }

    /// The `exports` conditions that the import adds.
    pub(super) const fn export_conditions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &["style"],
            Self::Sass => &["sass", "style"],
            Self::Less => &["less", "style"],
        }
    }

    /// Whether the import `specifier` can select `path`. An import without an
    /// extension loads only a file with one of [`Self::extensions`].
    pub(super) fn selects(self, specifier: &str, path: &Path) -> bool {
        let is_other_extension = self != Self::Script
            && is_style_file(path)
            && !is_style_file(Path::new(strip_url_suffix(specifier)))
            && !self.appends_extension_of(path);
        self.accepts(path) && !is_other_extension
    }

    /// Whether the import can leave out the extension of `path`.
    fn appends_extension_of(self, path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                self.extensions()
                    .iter()
                    .any(|allowed| allowed.trim_start_matches('.') == ext)
            })
    }

    /// Whether a bare name is a file next to the stylesheet first, and then a
    /// file of a load path or of a package. The extractor writes such a name
    /// with a `./` prefix.
    pub(super) const fn reads_load_paths(self) -> bool {
        matches!(self, Self::Sass | Self::Less)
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
    less: Resolver,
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
            less: create(StyleLookup::Less),
        }
    }

    /// The resolver of a stylesheet import, or `None` for a script import. A
    /// result that is not a stylesheet does not count.
    pub(super) const fn get(&self, lookup: StyleLookup) -> Option<&Resolver> {
        match lookup {
            StyleLookup::Script => None,
            StyleLookup::Css => Some(&self.css),
            StyleLookup::Sass => Some(&self.sass),
            StyleLookup::Less => Some(&self.less),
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
                    .filter(|(path, _)| is_style_file(path))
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
        StyleImport::Css | StyleImport::CssName | StyleImport::Reference => StyleLookup::Css,
        StyleImport::Less
        | StyleImport::LessName
        | StyleImport::LessOptional
        | StyleImport::LessOptionalName => StyleLookup::Less,
        StyleImport::Plugin | StyleImport::Config => StyleLookup::Script,
        StyleImport::None => match from_file.extension().and_then(|ext| ext.to_str()) {
            Some("scss" | "sass") => StyleLookup::Sass,
            Some("less") => StyleLookup::Less,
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

/// [`StyleLookup::reads_load_paths`] of an import.
pub(super) fn reads_load_paths(style: StyleImport, from_file: &Path) -> bool {
    style_lookup(style, from_file).reads_load_paths()
}

pub(super) fn is_style_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass" | "less"))
}

/// The path that a stylesheet import can look up in a package or through an
/// alias, without the `./` prefix that the extractor adds to a bare name.
/// `None` for an explicit path of CSS or Less.
pub(super) fn package_path(style: StyleImport, specifier: &str) -> Option<&str> {
    match specifier.strip_prefix("./") {
        Some(name) => style.can_name_package().then_some(name),
        None => is_bare_specifier(specifier).then_some(specifier),
    }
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
/// files of a directory. A plain CSS or Less import has no partial and no index.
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
        StyleLookup::Css | StyleLookup::Less => vec![(target.to_path_buf(), None)],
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

/// Try the load-path fallbacks of a Sass or Less import in order: the file next
/// to the stylesheet, framework-supplied include paths, workspace packages,
/// `node_modules/`, and the load paths of a bundler config.
///
/// Applies to an import that [`StyleLookup::reads_load_paths`].
/// Returns `None` when none of the fallbacks produce a hit, so the outer error
/// path continues to the generic alias / bare / workspace fallbacks.
pub(super) fn try_load_path_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let lookup = style_lookup(style, from_file);
    if !lookup.reads_load_paths() {
        return None;
    }
    try_css_extension_fallback(ctx, from_file, specifier, lookup)
        .or_else(|| {
            (lookup == StyleLookup::Sass)
                .then(|| try_scss_partial_fallback(ctx, from_file, specifier))?
        })
        .or_else(|| try_include_path_fallback(ctx, from_file, specifier, style))
        .or_else(|| try_unscoped_workspace_stylesheet(ctx, from_file, specifier, style))
        .or_else(|| {
            let path = package_path(style, specifier)?;
            try_node_modules_stylesheet(ctx, from_file, path, lookup)
        })
        .or_else(|| try_config_load_paths(ctx, from_file, specifier, style))
}

/// [`try_load_path_fallbacks`] for an import in a style block. The extensions of the
/// main resolver include `.vue`, so its result can be the component itself.
pub(super) fn try_style_block_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    (style.loads_stylesheet() && !is_style_file(from_file))
        .then(|| try_load_path_fallbacks(ctx, from_file, specifier, style))?
}

/// Resolve a specifier that is not a webpack inline loader request.
pub(super) fn resolve_plain_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> ResolveResult {
    resolve_tailwind_path(ctx, from_file, specifier, style)
        .unwrap_or_else(|| resolve_request(ctx, from_file, specifier, style))
}

/// Resolve the path of a Tailwind CSS `@config` or `@reference`. Returns `None`
/// for another import.
///
/// Tailwind 4 reads a bare path from a package. Tailwind 3 has only `@config`,
/// and reads each path from the directory of the stylesheet. A build with
/// Tailwind 4 fails when only that file exists, so the file goes last.
fn resolve_tailwind_path(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let target = match style {
        StyleImport::Config => StyleImport::Plugin,
        StyleImport::Reference => style,
        _ => return None,
    };
    let resolve = |specifier: &str| resolve_request(ctx, from_file, specifier, target);
    if !is_bare_specifier(specifier) || names_a_file(ctx, from_file, specifier, target) {
        return Some(resolve(specifier));
    }
    let local = resolve(&format!("./{specifier}"));
    if local.internal_file_id().is_some() {
        return Some(local);
    }
    // The Vite plugin of Tailwind also reads a stylesheet from the root.
    if style == StyleImport::Reference
        && let Some(result) =
            try_root_relative_specifier(ctx, from_file, &format!("/{specifier}"), style)
                .filter(|result| result.internal_file_id().is_some())
    {
        return Some(result);
    }
    Some(match resolve(specifier) {
        // The name of a missing file is not the name of a missing package.
        ResolveResult::NpmPackage(package)
            if !ctx
                .package_manifests
                .declares_dependency(from_file, &package)
                && installed_package_dir(from_file, &package).is_none()
                && Path::new(specifier)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        is_script_extension(ext) || is_style_file(Path::new(specifier))
                    }) =>
        {
            ResolveResult::Unresolvable(specifier.to_string())
        }
        result => result,
    })
}

/// Whether the resolver finds a file for `specifier`. A result can name a
/// package without a file, because the package can be missing on disk.
fn names_a_file(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> bool {
    let lookup = style_lookup(style, from_file);
    try_style_condition_package_resolution(ctx, from_file, specifier, style).is_some()
        || matches!(
            resolve_file_with_tsconfig_fallback(ctx, from_file, specifier, lookup),
            ResolveFileAttempt::Resolved { .. }
        )
}

/// The alias or the package that a stylesheet import such as
/// `@import "animate.css"` names.
///
/// The extractor writes the name as `./animate.css`, because a file next to the
/// stylesheet goes first. A package that is not on disk counts only when the
/// project declares it, and an installed package only with a stylesheet, so that
/// a missing file is still reported.
///
/// A path of a package, such as `kit/theme`, comes only from Less. Less writes
/// `./kit/theme` without the prefix for the CSS step of the bundler.
pub(super) fn try_css_named_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let name = specifier
        .strip_prefix("./")
        .filter(|_| style.can_name_package())?;
    let is_file_name = !name.contains('/') && is_style_file(Path::new(name));
    if !is_file_name && style != StyleImport::CssName {
        return None;
    }
    let package = extract_package_name(name);
    if matches_plugin_path_alias(ctx, from_file, name)
        && let Some(result) = try_path_alias_fallback(ctx, from_file, name, StyleLookup::Css)
    {
        return Some(result);
    }
    let is_declared = || {
        ctx.package_manifests
            .declares_dependency(from_file, &package)
    };
    match resolve_specifier(ctx, from_file, name, StyleImport::Css) {
        ResolveResult::NpmPackage(_) | ResolveResult::Unresolvable(_) => {
            (installed_package_dir(from_file, &package).is_none() && is_declared())
                .then_some(ResolveResult::NpmPackage(package))
        }
        // The source has a `./` prefix, so only the result can name the package. A
        // `paths` pattern of a tsconfig can also give a file of the project.
        ResolveResult::InternalModule(file_id)
            if is_declared() || ctx.package_manifests.has_name(&package) =>
        {
            Some(ResolveResult::InternalPackageModule {
                file_id,
                package_name: package,
            })
        }
        result => Some(result),
    }
}
