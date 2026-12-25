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
use super::react_native::build_condition_names;
use super::specifier::resolve_request;
use super::style_load_paths::try_config_load_paths;
use super::types::{ResolveContext, ResolveResult};
use super::workspace_alias::try_unscoped_sass_workspace_fallback;
use crate::read_trace::Resolver;

/// The file names that an import without an extension can select.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum StyleLookup {
    /// A script import, or an `@plugin` of a stylesheet. A stylesheet has no
    /// priority.
    Script,
    /// A plain CSS import: the stylesheet extensions, without the Sass names.
    Css,
    /// A Sass import: also partials, directory indexes and load paths.
    Sass,
    /// A Less import: tries `.less` then `.css`, without partials.
    Less,
}

impl StyleLookup {
    /// The extensions that the import can leave out, in lookup order.
    const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Script => &[],
            Self::Css => &[".css", ".scss", ".sass"],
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

    /// Whether `path` is a file that the import can load. A stylesheet import
    /// never loads a script or a component file.
    pub(super) fn accepts(self, path: &Path) -> bool {
        self.accepts_with_json(path, false)
    }

    /// Like [`Self::accepts`], but accepts `.json` when `specifier` explicitly
    /// names a `.json` file, so extensionless `@use "tokens"` still falls
    /// through to `_tokens.scss` instead of selecting a sibling `tokens.json`.
    pub(super) fn accepts_for_specifier(self, path: &Path, specifier: &str) -> bool {
        let bare = specifier.split(['?', '#']).next().unwrap_or(specifier);
        let explicit_json = Path::new(bare)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
        self.accepts_with_json(path, explicit_json)
    }

    fn accepts_with_json(self, path: &Path, allow_json: bool) -> bool {
        self == Self::Script
            || !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    (is_script_extension(ext) && !(allow_json && ext.eq_ignore_ascii_case("json")))
                        || matches!(ext, "vue" | "svelte" | "astro")
                })
    }
}

/// The resolvers of stylesheet imports. They add only stylesheet extensions, so
/// a script with the same name does not hide a stylesheet. They share the
/// filesystem and PnP caches of the main resolver. The first import that needs
/// a resolver builds it, because many projects have no such import.
pub(super) struct StyleResolvers {
    active_plugins: Vec<String>,
    extra_conditions: Vec<String>,
    css: OnceLock<Resolver>,
    sass: OnceLock<Resolver>,
    less: OnceLock<Resolver>,
}

impl StyleResolvers {
    pub(super) fn new(active_plugins: &[String], extra_conditions: &[String]) -> Self {
        Self {
            active_plugins: active_plugins.to_vec(),
            extra_conditions: extra_conditions.to_vec(),
            css: OnceLock::new(),
            sass: OnceLock::new(),
            less: OnceLock::new(),
        }
    }

    fn create(&self, resolver: &Resolver, lookup: StyleLookup) -> Resolver {
        let names = || lookup.export_conditions().iter().map(ToString::to_string);
        let mut conditions = self.extra_conditions.clone();
        conditions.extend(names());
        let options = resolver.options().clone();
        resolver.clone_with_options(ResolveOptions {
            condition_names: build_condition_names(&self.active_plugins, &conditions),
            // A bundler reads the fields with the names of the conditions.
            main_fields: names().chain(options.main_fields.clone()).collect(),
            extensions: lookup
                .extensions()
                .iter()
                .map(ToString::to_string)
                .collect(),
            ..options
        })
    }

    /// The resolver of a stylesheet import, or `None` for a script import. A
    /// result that is not a stylesheet does not count. `resolver` is the main
    /// resolver of the session.
    pub(super) fn get(&self, resolver: &Resolver, lookup: StyleLookup) -> Option<&Resolver> {
        let cell = match lookup {
            StyleLookup::Script => return None,
            StyleLookup::Css => &self.css,
            StyleLookup::Sass => &self.sass,
            StyleLookup::Less => &self.less,
        };
        Some(cell.get_or_init(|| self.create(resolver, lookup)))
    }

    /// [`Self::get`] for a specifier that leaves out the stylesheet extension.
    pub(super) fn for_extensionless(
        &self,
        resolver: &Resolver,
        lookup: StyleLookup,
        specifier: &str,
    ) -> Option<&Resolver> {
        if is_style_file(Path::new(specifier)) {
            return None;
        }
        self.get(resolver, lookup)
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
        StyleImport::Sass | StyleImport::CssFromSass => StyleLookup::Sass,
        StyleImport::Css => StyleLookup::Css,
        StyleImport::LessOptional => StyleLookup::Less,
        StyleImport::Plugin => StyleLookup::Script,
        StyleImport::None => match from_file.extension().and_then(|ext| ext.to_str()) {
            Some("scss" | "sass") => StyleLookup::Sass,
            Some("less") => StyleLookup::Less,
            Some("css") => StyleLookup::Css,
            _ => StyleLookup::Script,
        },
    }
}

/// The kind of a plain Sass import in this file: a Sass file, or an SFC with a
/// Sass `<style>` block.
fn sass_import_of(from_file: &Path) -> StyleImport {
    match style_lookup(StyleImport::None, from_file) {
        StyleLookup::Sass => StyleImport::None,
        StyleLookup::Script | StyleLookup::Css | StyleLookup::Less => StyleImport::Sass,
    }
}

/// Whether the import loads a stylesheet: it comes from a stylesheet file or from
/// an SFC `<style>` block. An `@plugin` loads a script.
pub(super) fn is_style_context(style: StyleImport, from_file: &Path) -> bool {
    style_lookup(style, from_file) != StyleLookup::Script
}

/// Whether the import uses the Sass file names: partials, directory indexes and
/// load paths. Plain CSS, Less, and `@plugin` do not.
pub(super) fn uses_sass_lookup(style: StyleImport, from_file: &Path) -> bool {
    style_lookup(style, from_file) == StyleLookup::Sass
}

pub(super) fn is_style_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass" | "less"))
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

/// Resolve a single import specifier to a target.
///
/// `style` is the stylesheet syntax of the import. It enables the Sass
/// fallbacks for a Sass `<style>` block of an SFC, without applying them to the
/// script imports of the same file.
pub(super) fn resolve_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> ResolveResult {
    if style == StyleImport::CssFromSass {
        // A bare path has the `./` prefix of a Sass path, so the CSS lookup alone
        // can miss a package.
        let target = resolve_request(ctx, from_file, specifier, StyleImport::Css);
        if target.internal_file_id().is_some() || matches!(target, ResolveResult::ExternalFile(_)) {
            return target;
        }
        // The CSS step does not read the load paths of Sass.
        return resolve_request(ctx, from_file, specifier, sass_import_of(from_file));
    }
    let target = resolve_request(ctx, from_file, specifier, style);
    try_config_load_paths(ctx, from_file, specifier, style, &target).unwrap_or(target)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::StyleLookup;

    #[test]
    fn stylesheet_lookup_accepts_explicit_json_and_rejects_extensionless_json() {
        assert!(StyleLookup::Sass.accepts_for_specifier(Path::new("tokens.json"), "./tokens.json"));
        assert!(!StyleLookup::Sass.accepts_for_specifier(Path::new("tokens.json"), "./tokens"));
        assert!(!StyleLookup::Sass.accepts(Path::new("tokens.json")));
        assert!(!StyleLookup::Sass.accepts_for_specifier(Path::new("theme.ts"), "./theme.ts"));
        assert!(!StyleLookup::Css.accepts(Path::new("App.vue")));
    }
}
