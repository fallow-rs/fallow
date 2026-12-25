//! The imports of a stylesheet: the directives that name a file or a package.

use std::sync::LazyLock;

use fallow_types::extract::{
    ImportLoadKind, ImportLoadKindOverrideFact, SemanticFact, StyleImport,
};
use oxc_span::Span;

use crate::css::{CSS_APPLY_RE, CSS_TAILWIND_RE, mask_css_comments};
use crate::{ImportInfo, ImportedName};

/// Regex to extract CSS/SCSS/Less `@import` sources.
/// Matches: `@import "path"`, `@import 'path'`, `@import url("path")`,
/// `@import url('path')`, `@import url(path)`, and Less `@import (options) ...`.
static CSS_IMPORT_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"@import\s+(?:\(([^)]*)\)\s*)?(?:url\(\s*(?:["']([^"']+)["']|([^)]+))\s*\)|["']([^"']+)["'])"#,
    )
});

/// Regex to extract SCSS @use and @forward sources.
/// Matches: @use "path"; @use 'path'; @forward "path"; @forward 'path';
static SCSS_USE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@(?:use|forward)\s+["']([^"']+)["']"#));

/// Regex to extract Tailwind CSS `@plugin` script sources.
/// Matches: `@plugin "package";` `@plugin "./local-plugin.js";`
static CSS_PLUGIN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@plugin\s+["']([^"']+)["']"#));

/// Regex to extract Tailwind CSS `@config` script sources.
/// Matches: `@config "../my.config.js";` `@config "tailwind.config.js";`
static CSS_CONFIG_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@config\s+["']([^"']+)["']"#));

/// Regex to extract Tailwind CSS `@reference` stylesheet sources.
/// Matches: `@reference "tailwindcss";` `@reference "./styles/ref.css";`
static CSS_REFERENCE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@reference\s+["']([^"']+)["']"#));

/// The syntax of a stylesheet or of a `<style>` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleSyntax {
    Css,
    Scss,
    /// The indented Sass syntax: the end of the line ends a statement.
    Sass,
    Less,
}

impl StyleSyntax {
    /// The syntax of a stylesheet file. A file with another extension is CSS.
    pub fn of_extension(extension: Option<&str>) -> Self {
        match extension {
            Some("scss") => Self::Scss,
            Some("sass") => Self::Sass,
            Some("less") => Self::Less,
            _ => Self::Css,
        }
    }

    /// Whether the syntax has `//` comments and import paths without an
    /// extension.
    pub const fn is_preprocessor(self) -> bool {
        !matches!(self, Self::Css)
    }
}

/// A CSS import source with both the literal source and fallow's resolver-normalized form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CssImportSource {
    /// The import source exactly as it appeared in `@import`, `@use`, `@forward`,
    /// `@plugin`, `@config`, or `@reference`.
    pub raw: String,
    /// The source normalized for fallow's resolver (`variables` -> `./variables` in SCSS).
    pub normalized: String,
    /// [`StyleImport::Plugin`] for a Tailwind CSS `@plugin` or `@config`,
    /// [`StyleImport::CssFromSass`] for an `@import` that Sass does not load, and
    /// else [`StyleImport::None`].
    pub style: StyleImport,
    /// Span of the source specifier in the original CSS/SCSS input.
    pub span: Span,
}

/// Returns true if a CSS import source is a remote URL or data URI that should be skipped.
pub fn is_css_url_import(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://") || source.starts_with("data:")
}

/// Normalize a CSS/SCSS import path to use `./` prefix for relative paths.
/// Bare file names such as `reset.css` stay relative for CSS ergonomics, while
/// package subpaths such as `tailwindcss/theme.css` stay bare so bundler-style
/// package CSS imports resolve through `node_modules`.
///
/// When `is_scss` is true, extensionless specifiers that are not SCSS built-in
/// modules (`sass:*`) are treated as relative imports (SCSS partial convention).
/// This handles `@use 'variables'` resolving to `./_variables.scss`.
///
/// Scoped npm packages (`@scope/pkg`) are always kept bare, even when they have
/// CSS extensions (e.g., `@fontsource/monaspace-neon/400.css`). Bundlers like
/// Vite resolve these from node_modules, not as relative paths.
///
/// In Sass, a `pkg:` URL and a webpack `~` prefix name a package, so the result
/// is the bare package path without the prefix. In plain CSS, the same text can
/// be the start of a file name.
pub fn normalize_css_import_path(path: String, is_scss: bool) -> String {
    if is_scss && let Some(package_path) = strip_package_prefix(&path) {
        return package_path.to_owned();
    }
    if path.starts_with('.') || path.starts_with('/') || path.contains("://") {
        return path;
    }
    if path.starts_with('@') && path.contains('/') {
        return path;
    }
    let path_ref = std::path::Path::new(&path);
    if !is_scss
        && path.contains('/')
        && path_ref
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(is_style_extension)
    {
        return path;
    }
    let ext = std::path::Path::new(&path)
        .extension()
        .and_then(|e| e.to_str());
    match ext {
        Some(e) if is_style_extension(e) => format!("./{path}"),
        _ => {
            if is_scss && !path.contains(':') {
                format!("./{path}")
            } else {
                path
            }
        }
    }
}

/// The package path of `pkg:<package>/<path>` or `~<package>/<path>`.
///
/// Webpack also applies its aliases to the text after `~`, so `~@/styles` gives
/// `@/styles`. `~/` and `~~/` are path aliases themselves and stay as they are.
fn strip_package_prefix(source: &str) -> Option<&str> {
    source.strip_prefix("pkg:").or_else(|| {
        source
            .strip_prefix('~')
            .filter(|path| !path.is_empty() && !path.starts_with(['/', '~']))
    })
}

fn is_style_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("css")
        || ext.eq_ignore_ascii_case("scss")
        || ext.eq_ignore_ascii_case("sass")
        || ext.eq_ignore_ascii_case("less")
}

/// Normalize a Tailwind CSS `@plugin` target.
///
/// Unlike SCSS `@use`, extensionless targets such as `daisyui` are package
/// specifiers, not local partials. Keep bare specifiers bare and only preserve
/// explicit relative/root-relative paths.
fn normalize_css_plugin_path(path: String) -> String {
    path
}

/// Normalize a Tailwind CSS `@config` target.
///
/// Bare script filenames without a path separator (such as `tailwind.config.js`)
/// resolve relative to the stylesheet in Tailwind v3 and v4, so prefix them
/// with `./` to avoid reporting them as unlisted packages. Keep explicit paths,
/// scoped packages, and extensionless package specifiers unchanged.
fn normalize_css_config_path(path: String) -> String {
    if path.starts_with('.') || path.starts_with('/') || path.contains("://") {
        return path;
    }
    if path.starts_with('@') || path.contains('/') {
        return path;
    }
    let ext = std::path::Path::new(&path)
        .extension()
        .and_then(|e| e.to_str());
    if ext.is_some_and(is_script_extension) {
        format!("./{path}")
    } else {
        path
    }
}

fn is_script_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("js")
        || ext.eq_ignore_ascii_case("cjs")
        || ext.eq_ignore_ascii_case("mjs")
        || ext.eq_ignore_ascii_case("ts")
        || ext.eq_ignore_ascii_case("cts")
        || ext.eq_ignore_ascii_case("mts")
}

fn push_directive_sources(
    out: &mut Vec<CssImportSource>,
    stripped: &str,
    regex: &regex::Regex,
    style: StyleImport,
    normalize: impl Fn(String) -> String,
) {
    for cap in regex.captures_iter(stripped) {
        let Some(m) = cap.get(1) else {
            continue;
        };
        let (raw, span) = trimmed_match_with_span(m);
        if raw.is_empty() || is_css_url_import(&raw) {
            continue;
        }
        out.push(CssImportSource {
            normalized: normalize(raw.clone()),
            raw,
            style,
            span,
        });
    }
}

/// Extract the raw paths of Tailwind CSS `@config` directives from `source`.
#[must_use]
pub fn extract_css_config_sources(source: &str, is_scss: bool) -> Vec<String> {
    let stripped = mask_css_comments(source, is_scss);
    let mut out = Vec::new();
    push_directive_sources(
        &mut out,
        &stripped,
        &CSS_CONFIG_RE,
        StyleImport::Plugin,
        normalize_css_config_path,
    );
    out.into_iter().map(|source| source.raw).collect()
}

/// Extract `@import`, `@use`, `@forward`, `@plugin`, `@config`, and `@reference`
/// source paths from a CSS/SCSS string.
///
/// Returns both the raw source and the normalized source. URL imports
/// (`http://`, `https://`, `data:`) are skipped. Use [`extract_css_imports`]
/// when only the normalized form is needed.
///
/// Regex-based by design: this path also handles the SCSS `@use` / `@forward`
/// forms, which lightningcss does not parse, so unlike class extraction there is
/// no parser-backed set to defer the membership decision to.
#[must_use]
pub fn extract_css_import_sources(source: &str, is_scss: bool) -> Vec<CssImportSource> {
    let syntax = if is_scss {
        StyleSyntax::Scss
    } else {
        StyleSyntax::Css
    };
    import_sources_from_masked(&mask_css_comments(source, is_scss), syntax)
}

/// [`extract_css_import_sources`] on a source whose comments are already
/// masked by [`mask_css_comments`].
pub fn import_sources_from_masked(stripped: &str, syntax: StyleSyntax) -> Vec<CssImportSource> {
    let is_scss = syntax.is_preprocessor();
    let mut out = Vec::new();

    for cap in CSS_IMPORT_RE.captures_iter(stripped) {
        if let Some(source) = css_import_from_capture(&cap, stripped, syntax, is_scss) {
            out.push(source);
        }
    }

    if matches!(syntax, StyleSyntax::Scss | StyleSyntax::Sass) {
        push_directive_sources(&mut out, stripped, &SCSS_USE_RE, StyleImport::None, |raw| {
            normalize_css_import_path(raw, true)
        });
    }
    push_directive_sources(
        &mut out,
        stripped,
        &CSS_PLUGIN_RE,
        StyleImport::Plugin,
        normalize_css_plugin_path,
    );
    push_directive_sources(
        &mut out,
        stripped,
        &CSS_CONFIG_RE,
        StyleImport::Plugin,
        normalize_css_config_path,
    );
    push_directive_sources(
        &mut out,
        stripped,
        &CSS_REFERENCE_RE,
        StyleImport::None,
        |raw| normalize_css_import_path(raw, false),
    );

    out
}

fn css_import_from_capture(
    cap: &regex::Captures<'_>,
    stripped: &str,
    syntax: StyleSyntax,
    is_scss: bool,
) -> Option<CssImportSource> {
    let options = cap.get(1).map(|m| m.as_str());
    if options.is_some() && syntax != StyleSyntax::Less {
        return None;
    }
    let is_url = cap.get(4).is_none();
    let m = cap.get(2).or_else(|| cap.get(3)).or_else(|| cap.get(4))?;
    let (src, span) = trimmed_match_with_span(m);
    if src.is_empty() || is_css_url_import(&src) {
        return None;
    }
    if syntax == StyleSyntax::Less && src.contains("@{") {
        return None;
    }
    let style = import_style(
        syntax,
        is_url,
        &src,
        options,
        &stripped[cap.get_match().end()..],
    );
    Some(CssImportSource {
        normalized: normalize_css_import_path(src.clone(), is_scss),
        raw: src,
        style,
        span,
    })
}

/// The kind of an `@import` before the text `rest`.
fn import_style(
    syntax: StyleSyntax,
    is_url: bool,
    src: &str,
    options: Option<&str>,
    rest: &str,
) -> StyleImport {
    if syntax == StyleSyntax::Less {
        return less_import_style(src, options);
    }
    let rest = match syntax {
        StyleSyntax::Css | StyleSyntax::Less => return StyleImport::None,
        StyleSyntax::Scss => rest,
        StyleSyntax::Sass => rest.lines().next().unwrap_or_default(),
    };
    // A condition such as `screen` follows the path. A `,` starts the next path.
    let has_condition = rest
        .trim_start()
        .starts_with(|c| !matches!(c, ',' | ';' | '{' | '}'));
    if is_url || has_condition {
        StyleImport::CssFromSass
    } else {
        StyleImport::None
    }
}

/// Classify a Less `@import` from its path and optional option keywords.
///
/// Less leaves an import with the `css` option, or a `.css` path without
/// `less` or `inline`, for the bundler as a plain CSS `@import`. The bundler
/// does not honor `optional`, so those stay `StyleImport::Css`.
fn less_import_style(src: &str, options: Option<&str>) -> StyleImport {
    let mut has_optional = false;
    let mut has_css = false;
    let mut has_less = false;
    let mut has_inline = false;
    if let Some(opts) = options {
        for opt in opts.split(',').map(str::trim) {
            if opt.eq_ignore_ascii_case("optional") {
                has_optional = true;
            } else if opt.eq_ignore_ascii_case("css") {
                has_css = true;
            } else if opt.eq_ignore_ascii_case("less") {
                has_less = true;
            } else if opt.eq_ignore_ascii_case("inline") {
                has_inline = true;
            }
        }
    }
    let bare = src.split(['?', '#']).next().unwrap_or(src);
    let is_css_ext = std::path::Path::new(bare)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("css"));
    let left_for_bundler = has_css || (is_css_ext && !has_less && !has_inline);
    if left_for_bundler {
        StyleImport::Css
    } else if has_optional {
        StyleImport::LessOptional
    } else {
        StyleImport::None
    }
}

pub fn trimmed_match_with_span(m: regex::Match<'_>) -> (String, Span) {
    let raw = m.as_str();
    let trimmed_start = raw.len() - raw.trim_start().len();
    let trimmed_end = raw.trim_end().len().max(trimmed_start);
    let start = m.start() + trimmed_start;
    let end = m.start() + trimmed_end;
    (raw.trim().to_string(), Span::new(start as u32, end as u32))
}

/// Extract normalized `@import`, `@use`, `@forward`, `@plugin`, `@config`, and
/// `@reference` source paths from a CSS/SCSS string.
///
/// Returns specifiers normalized via `normalize_css_import_path`. URL imports
/// (`http://`, `https://`, `data:`) are skipped. Used by callers that only need
/// entry/dependency source paths; callers that need import kind information
/// should use [`extract_css_import_sources`].
#[must_use]
pub fn extract_css_imports(source: &str, is_scss: bool) -> Vec<String> {
    extract_css_import_sources(source, is_scss)
        .into_iter()
        .map(|source| source.normalized)
        .collect()
}

/// Build the import edges and load-kind overrides for a CSS/SCSS source: every
/// `@import`, `@use`, `@forward`, `@plugin`, `@config`, and `@reference`
/// directive plus a synthetic `tailwindcss` side-effect import when `@apply` or
/// `@tailwind` is present.
///
/// Each `@plugin` and `@config` directive runs at build time inside the CSS
/// compiler, so it records an [`ImportLoadKind::BuildTime`] override keyed by
/// its specifier span start.
pub fn build_css_imports(
    stripped: &str,
    syntax: StyleSyntax,
) -> (Vec<ImportInfo>, Vec<SemanticFact>) {
    let mut imports = Vec::new();
    let mut semantic_facts = Vec::new();

    for css_source in import_sources_from_masked(stripped, syntax) {
        if css_source.style == StyleImport::Plugin {
            semantic_facts.push(SemanticFact::ImportLoadKindOverride(
                ImportLoadKindOverrideFact {
                    span_start: css_source.span.start,
                    kind: ImportLoadKind::BuildTime,
                },
            ));
        }
        imports.push(
            ImportInfo::new(
                css_source.normalized,
                if css_source.style == StyleImport::Plugin {
                    ImportedName::Default
                } else {
                    ImportedName::SideEffect
                },
                String::new(),
            )
            .with_spans(css_source.span, css_source.span, oxc_span::Span::default())
            .with_style(css_source.style),
        );
    }

    if CSS_APPLY_RE.is_match(stripped) || CSS_TAILWIND_RE.is_match(stripped) {
        imports.push(ImportInfo::new(
            "tailwindcss".to_string(),
            ImportedName::SideEffect,
            String::new(),
        ));
    }

    (imports, semantic_facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn less_import_options_without_space_are_extracted() {
        let sources = import_sources_from_masked(r#"@import (less)"mixins";"#, StyleSyntax::Less);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].raw, "mixins");
        assert_eq!(sources[0].normalized, "./mixins");
        assert_eq!(sources[0].style, StyleImport::None);
    }
}
