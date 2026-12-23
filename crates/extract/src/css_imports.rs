//! The imports of a stylesheet: the directives that name a file or a package.

use std::cell::LazyCell;
use std::sync::LazyLock;

use fallow_types::extract::{
    ImportLoadKind, ImportLoadKindOverrideFact, SemanticFact, StyleImport,
};
use oxc_span::Span;

use crate::css::mask_css_comments;
use crate::{ImportInfo, ImportedName};

/// Regex to extract CSS @import sources.
/// Matches: @import "path"; @import 'path'; @import url("path"); @import url('path'); @import url(path);
static CSS_IMPORT_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"@import\s+(?:url\(\s*(?:["']([^"']+)["']|([^)]+))\s*\)|["']([^"']+)["'])"#,
    )
});

/// Regex to extract SCSS @use and @forward sources.
/// Matches: @use "path"; @use 'path'; @forward "path"; @forward 'path';
static SCSS_USE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@(?:use|forward)\s+["']([^"']+)["']"#));

/// Regex to extract the sources of the Tailwind CSS directives that load a file.
/// Matches: @plugin "package"; @config "./tailwind.config.js"; @reference "./app.css";
static CSS_TAILWIND_LOAD_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@(plugin|config|reference)\s+["']([^"']+)["']"#));

/// A CSS string on one line, with its escapes.
static CSS_STRING_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#""(?:\\[\s\S]|[^"\\\n])*"|'(?:\\[\s\S]|[^'\\\n])*'"#));

/// The directive that names a CSS import source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CssDirective {
    /// `@import`, `@use` or `@forward`.
    Import,
    /// Tailwind CSS `@plugin`.
    Plugin,
    /// Tailwind CSS `@config`.
    Config,
    /// Tailwind CSS `@reference`.
    Reference,
}

impl CssDirective {
    /// The syntax of an import in a stylesheet of `syntax`. Tailwind reads a
    /// `@reference` as plain CSS, also in a Sass file.
    const fn style(self, syntax: StyleImport) -> StyleImport {
        match self {
            Self::Import => syntax,
            Self::Plugin => StyleImport::Plugin,
            Self::Config => StyleImport::Config,
            Self::Reference => StyleImport::Css,
        }
    }

    /// Whether only the CSS compiler reads the target. A `@reference` gives its
    /// definitions to the importer and adds no CSS to the output.
    const fn is_build_time(self) -> bool {
        !matches!(self, Self::Import)
    }
}

/// A CSS import source with both the literal source and fallow's resolver-normalized form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CssImportSource {
    /// The import source exactly as it appeared in the directive.
    pub raw: String,
    /// The source normalized for fallow's resolver (`variables` -> `./variables` in SCSS).
    pub normalized: String,
    /// The directive that names this source.
    pub directive: CssDirective,
    /// Span of the source specifier in the original CSS/SCSS input.
    pub span: Span,
}

impl CssImportSource {
    /// The import of this source in a stylesheet of `syntax` that starts at
    /// `offset`, and the fact that marks a build-time import.
    pub(crate) fn into_import(
        self,
        syntax: StyleImport,
        offset: u32,
    ) -> (ImportInfo, Option<SemanticFact>) {
        let span = Span::new(offset + self.span.start, offset + self.span.end);
        let style = self.directive.style(syntax);
        let imported = if matches!(style, StyleImport::Plugin | StyleImport::Config) {
            ImportedName::Default
        } else {
            ImportedName::SideEffect
        };
        let load_kind =
            self.directive
                .is_build_time()
                .then_some(SemanticFact::ImportLoadKindOverride(
                    ImportLoadKindOverrideFact {
                        span_start: span.start,
                        kind: ImportLoadKind::BuildTime,
                    },
                ));
        let import = ImportInfo::new(self.normalized, imported, String::new())
            .with_spans(span, span, Span::default())
            .with_style(style);
        (import, load_kind)
    }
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
/// A name that starts with `#` is a key of the `imports` map of a package, so it
/// stays bare. In Sass, `#{` starts an interpolation.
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
    if path.starts_with('#') && !path.starts_with("#{") {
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

/// Normalize the target of a Tailwind CSS directive that loads a file.
///
/// - `@plugin`: an extensionless target such as `daisyui` is a package, not a
///   local partial, so a bare specifier stays bare.
/// - `@config`: a bare path stays bare, because Tailwind 3 reads it from the
///   directory of the stylesheet and Tailwind 4 reads it from a package. The
///   resolver tries both.
/// - `@reference`: the same as an `@import` of plain CSS.
fn normalize_tailwind_path(directive: CssDirective, path: String) -> String {
    match directive {
        CssDirective::Reference => normalize_css_import_path(path, false),
        _ => path,
    }
}

/// Extract the source paths of `@import`, `@use`, `@forward`, `@plugin`,
/// `@config` and `@reference` from a CSS/SCSS string.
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
    import_sources_from_masked(&mask_css_comments(source, is_scss), is_scss)
}

/// [`extract_css_import_sources`] on a source whose comments are already
/// masked by [`mask_css_comments`].
pub fn import_sources_from_masked(stripped: &str, is_scss: bool) -> Vec<CssImportSource> {
    let mut out = Vec::new();
    // The text of a string can look like a directive.
    let strings = LazyCell::new(|| {
        CSS_STRING_RE
            .find_iter(stripped)
            .map(|string| string.range())
            .collect::<Vec<_>>()
    });
    let is_directive = |cap: &regex::Captures<'_>| {
        let start = cap.get_match().start();
        let next = strings.partition_point(|string| string.end <= start);
        !strings
            .get(next)
            .is_some_and(|string| string.contains(&start))
    };

    for cap in CSS_IMPORT_RE.captures_iter(stripped).filter(is_directive) {
        let raw = cap.get(1).or_else(|| cap.get(2)).or_else(|| cap.get(3));
        if let Some(m) = raw {
            let (src, span) = trimmed_match_with_span(m);
            if !src.is_empty() && !is_css_url_import(&src) {
                out.push(CssImportSource {
                    normalized: normalize_css_import_path(src.clone(), is_scss),
                    raw: src,
                    directive: CssDirective::Import,
                    span,
                });
            }
        }
    }

    if is_scss {
        for cap in SCSS_USE_RE.captures_iter(stripped).filter(is_directive) {
            if let Some(m) = cap.get(1).filter(|m| !m.as_str().trim().is_empty()) {
                let (raw, span) = trimmed_match_with_span(m);
                out.push(CssImportSource {
                    normalized: normalize_css_import_path(raw.clone(), true),
                    raw,
                    directive: CssDirective::Import,
                    span,
                });
            }
        }
    }

    for cap in CSS_TAILWIND_LOAD_RE
        .captures_iter(stripped)
        .filter(is_directive)
    {
        if let Some(m) = cap.get(2) {
            let directive = match &cap[1] {
                "plugin" => CssDirective::Plugin,
                "config" => CssDirective::Config,
                _ => CssDirective::Reference,
            };
            let (raw, span) = trimmed_match_with_span(m);
            if !raw.is_empty() && !is_css_url_import(&raw) {
                out.push(CssImportSource {
                    normalized: normalize_tailwind_path(directive, raw.clone()),
                    raw,
                    directive,
                    span,
                });
            }
        }
    }

    out
}

pub fn trimmed_match_with_span(m: regex::Match<'_>) -> (String, Span) {
    let raw = m.as_str();
    let trimmed_start = raw.len() - raw.trim_start().len();
    let trimmed_end = raw.trim_end().len().max(trimmed_start);
    let start = m.start() + trimmed_start;
    let end = m.start() + trimmed_end;
    (raw.trim().to_string(), Span::new(start as u32, end as u32))
}

/// Extract the normalized source paths of [`extract_css_import_sources`].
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
