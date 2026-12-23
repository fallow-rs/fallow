//! The imports of a stylesheet: the directives that name a file or a package.

use std::cell::OnceCell;
use std::ops::Range;
use std::sync::LazyLock;

use fallow_types::extract::{
    DynamicImportPattern, ImportLoadKind, ImportLoadKindOverrideFact, ModuleLoadMechanism,
    SemanticFact, StyleImport,
};
use oxc_span::Span;

use crate::css::mask_css_comments;
use crate::import_rule::import_paths;
use crate::import_target::ImportTarget;
use crate::{ImportInfo, ImportedName};

static CSS_IMPORT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@import[\s"'(]"#));

/// Regex to extract SCSS @use and @forward sources.
/// Matches: @use "path"; @use 'path'; @forward "path"; @forward 'path';
static SCSS_USE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"@(?:use|forward)\s*(?:"([^"]+)"|'([^']+)')"#));

/// Regex to extract the sources of the Tailwind CSS directives that load a file.
/// Matches: @plugin "package"; @config "./tailwind.config.js"; @reference "./app.css";
static CSS_TAILWIND_LOAD_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r#"@(plugin|config|reference)\s*(?:"([^"]+)"|'([^']+)')"#)
});

/// A CSS string on one line, with its escapes.
static CSS_STRING_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r#""(?:\\(?:\r\n|[\s\S])|[^"\\\n])*"|'(?:\\(?:\r\n|[\s\S])|[^'\\\n])*'"#)
});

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
    /// The kind of the import, which selects the lookup.
    pub style: StyleImport,
    /// Span of the source specifier in the original CSS/SCSS input.
    pub span: Span,
}

impl CssImportSource {
    /// The path of an `@import`, `@use` or `@forward` in a stylesheet of `syntax`.
    /// `loader` is the kind of the tool that loads the file.
    fn stylesheet(raw: String, span: Span, syntax: StyleImport, loader: StyleImport) -> Self {
        // A bundler also reads the prefix of a package in the CSS that Sass and
        // Less pass on.
        let package = strip_package_prefix(&raw).filter(|_| syntax != StyleImport::Css);
        let is_css = matches!(loader, StyleImport::Css | StyleImport::CssName);
        let normalized = package.map_or_else(
            || normalize_css_import_path(raw.clone(), !is_css),
            ToOwned::to_owned,
        );
        let is_name = normalized.starts_with("./") && !raw.starts_with('.');
        Self {
            style: if is_name { loader.of_name() } else { loader },
            normalized,
            raw,
            directive: CssDirective::Import,
            span,
        }
    }

    /// The import of this source in a stylesheet that starts at `offset`, and the
    /// fact that marks a build-time import.
    pub(crate) fn into_import(self, offset: u32) -> (ImportInfo, Option<SemanticFact>) {
        let span = Span::new(offset + self.span.start, offset + self.span.end);
        let imported = if matches!(self.style, StyleImport::Plugin | StyleImport::Config) {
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
            .with_style(self.style);
        (import, load_kind)
    }
}

/// Returns true if a CSS import source is a remote URL or data URI that should be skipped.
pub fn is_css_url_import(source: &str) -> bool {
    ["http://", "https://", "//", "data:"]
        .iter()
        .any(|prefix| source.starts_with(prefix))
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

pub fn has_style_extension(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_style_extension)
}

fn is_style_extension(ext: &str) -> bool {
    ext.eq_ignore_ascii_case("css")
        || ext.eq_ignore_ascii_case("scss")
        || ext.eq_ignore_ascii_case("sass")
        || ext.eq_ignore_ascii_case("less")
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
pub fn extract_css_import_sources(source: &str, syntax: StyleImport) -> Vec<CssImportSource> {
    let stripped = mask_css_comments(source, syntax != StyleImport::Css);
    import_sources_from_masked(&stripped, syntax)
}

/// The ranges of the strings of a stylesheet. The text of a string can look like
/// a directive.
struct CssStrings<'s> {
    stripped: &'s str,
    /// Read on the first use, because most stylesheets have no directive.
    ranges: OnceCell<Vec<Range<usize>>>,
}

impl<'s> CssStrings<'s> {
    const fn of(stripped: &'s str) -> Self {
        Self {
            stripped,
            ranges: OnceCell::new(),
        }
    }

    /// Whether the directive at `start` is outside of a string.
    fn is_directive(&self, start: usize) -> bool {
        let ranges = self.ranges.get_or_init(|| {
            CSS_STRING_RE
                .find_iter(self.stripped)
                .map(|string| string.range())
                .collect()
        });
        let next = ranges.partition_point(|string| string.end <= start);
        !ranges
            .get(next)
            .is_some_and(|string| string.contains(&start))
    }
}

/// The path of each `@import` of a stylesheet of `syntax`, with its target.
fn import_rules<'s>(
    stripped: &'s str,
    strings: &CssStrings<'_>,
    syntax: StyleImport,
) -> impl Iterator<Item = (&'s str, Span, ImportTarget)> {
    CSS_IMPORT_RE
        .find_iter(stripped)
        .filter(|rule| strings.is_directive(rule.start()))
        .flat_map(move |rule| import_paths(stripped, rule.start() + "@import".len(), syntax))
        .filter_map(move |path| {
            let text = &stripped[path.range.clone()];
            let target = ImportTarget::new(syntax, &path, text);
            (!is_css_url_import(text)).then(|| (text, span_of(path.range), target))
        })
}

/// The files that a stylesheet can import, see [`ImportTarget::Pattern`]. Each one
/// loads with the stylesheet, which the fact of its span records. The spans start
/// at `offset`.
pub fn import_patterns_from_masked(
    stripped: &str,
    syntax: StyleImport,
    offset: u32,
) -> (Vec<DynamicImportPattern>, Vec<SemanticFact>) {
    import_rules(stripped, &CssStrings::of(stripped), syntax)
        .filter_map(|(_, span, target)| {
            let ImportTarget::Pattern(glob) = target else {
                return None;
            };
            let span = Span::new(offset + span.start, offset + span.end);
            let pattern = DynamicImportPattern {
                prefix: glob,
                suffix: None,
                excludes: Vec::new(),
                span,
                mechanism: ModuleLoadMechanism::EsModule,
                imported_name: ImportedName::SideEffect,
            };
            let load_kind = SemanticFact::ImportLoadKindOverride(ImportLoadKindOverrideFact {
                span_start: span.start,
                kind: ImportLoadKind::Static,
            });
            Some((pattern, load_kind))
        })
        .unzip()
}

/// [`extract_css_import_sources`] on a source whose comments are already
/// masked by [`mask_css_comments`].
pub fn import_sources_from_masked(stripped: &str, syntax: StyleImport) -> Vec<CssImportSource> {
    let strings = CssStrings::of(stripped);
    let mut out: Vec<_> = import_rules(stripped, &strings, syntax)
        .filter_map(|(text, span, target)| {
            let ImportTarget::File(loader) = target else {
                return None;
            };
            Some(CssImportSource::stylesheet(
                text.to_owned(),
                span,
                syntax,
                loader,
            ))
        })
        .collect();

    if syntax != StyleImport::Css {
        for cap in SCSS_USE_RE
            .captures_iter(stripped)
            .filter(|cap| strings.is_directive(cap.get_match().start()))
        {
            if let Some(m) = first_group(&cap, 1).filter(|m| !m.as_str().trim().is_empty()) {
                let (raw, span) = trimmed_match_with_span(m);
                out.push(CssImportSource::stylesheet(raw, span, syntax, syntax));
            }
        }
    }

    for cap in CSS_TAILWIND_LOAD_RE
        .captures_iter(stripped)
        .filter(|cap| strings.is_directive(cap.get_match().start()))
    {
        if let Some(m) = first_group(&cap, 2) {
            let (directive, style) = match &cap[1] {
                "plugin" => (CssDirective::Plugin, StyleImport::Plugin),
                "config" => (CssDirective::Config, StyleImport::Config),
                _ => (CssDirective::Reference, StyleImport::Reference),
            };
            let (raw, span) = trimmed_match_with_span(m);
            if !raw.is_empty() && !is_css_url_import(&raw) {
                out.push(CssImportSource {
                    // Tailwind has its own lookup of a bare path.
                    normalized: raw.clone(),
                    raw,
                    directive,
                    style,
                    span,
                });
            }
        }
    }

    out
}

/// The path of a directive: the first group at or after `first` that matched.
/// Each group has its own form of quotes.
fn first_group<'s>(cap: &regex::Captures<'s>, first: usize) -> Option<regex::Match<'s>> {
    (first..cap.len()).find_map(|group| cap.get(group))
}

pub fn trimmed_match_with_span(m: regex::Match<'_>) -> (String, Span) {
    let raw = m.as_str();
    let trimmed_start = raw.len() - raw.trim_start().len();
    let trimmed_end = raw.trim_end().len().max(trimmed_start);
    let range = m.start() + trimmed_start..m.start() + trimmed_end;
    (raw.trim().to_string(), span_of(range))
}

fn span_of(range: Range<usize>) -> Span {
    Span::new(range.start as u32, range.end as u32)
}

/// Extract the normalized source paths of [`extract_css_import_sources`].
///
/// Returns specifiers normalized via `normalize_css_import_path`. URL imports
/// (`http://`, `https://`, `data:`) are skipped. Used by callers that only need
/// entry/dependency source paths; callers that need import kind information
/// should use [`extract_css_import_sources`].
#[must_use]
pub fn extract_css_imports(source: &str, is_scss: bool) -> Vec<String> {
    let syntax = if is_scss {
        StyleImport::Sass
    } else {
        StyleImport::Css
    };
    extract_css_import_sources(source, syntax)
        .into_iter()
        .map(|source| source.normalized)
        .collect()
}
