//! Stylesheet imports: which imports load a stylesheet, which ones use the Sass
//! file names, and the Sass fallbacks.

use std::path::Path;

use fallow_types::extract::StyleImport;

use super::fallbacks::{
    try_css_extension_fallback, try_scss_include_path_fallback, try_scss_node_modules_fallback,
    try_scss_partial_fallback,
};
use super::types::{ResolveContext, ResolveResult};
use super::workspace_alias::try_unscoped_sass_workspace_fallback;

/// Try the SCSS-specific resolution fallbacks in order: local partial,
/// framework-supplied include paths, workspace packages, and `node_modules/`.
///
/// Applies to a Sass import, see [`uses_sass_lookup`]. An import of a plain CSS
/// `<style>` block gets only the stylesheet extensions, so `./Foo` does not
/// resolve to the importing `Foo.vue`.
/// Returns `None` when none of the fallbacks produce a hit, so the outer error
/// path continues to the generic alias / bare / workspace fallbacks.
pub(super) fn try_scss_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if !uses_sass_lookup(style, from_file) {
        return (style == StyleImport::Css)
            .then(|| try_css_extension_fallback(ctx, from_file, specifier))
            .flatten();
    }
    try_css_extension_fallback(ctx, from_file, specifier)
        .or_else(|| try_scss_partial_fallback(ctx, from_file, specifier))
        .or_else(|| try_scss_include_path_fallback(ctx, from_file, specifier))
        .or_else(|| try_unscoped_sass_workspace_fallback(ctx, from_file, specifier))
        .or_else(|| try_scss_node_modules_fallback(ctx, from_file, specifier))
}

/// Whether the import loads a stylesheet: it comes from a stylesheet file or from
/// an SFC `<style>` block. An `@plugin` of a `<style>` block loads a script.
pub(super) fn is_style_context(style: StyleImport, from_file: &Path) -> bool {
    style.loads_stylesheet() || is_style_file(from_file)
}

/// Whether the import uses the Sass file names: partials, directory indexes and
/// load paths. Plain CSS and `@plugin` do not.
pub(super) fn uses_sass_lookup(style: StyleImport, from_file: &Path) -> bool {
    match style {
        StyleImport::Sass => true,
        StyleImport::Css | StyleImport::Plugin => false,
        StyleImport::None => from_file
            .extension()
            .is_some_and(|ext| ext == "scss" || ext == "sass"),
    }
}

pub(super) fn is_style_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass"))
}
