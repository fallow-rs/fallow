//! HTML file parsing for script, stylesheet, and Angular template references.
//!
//! Extracts `<script src="...">` and `<link rel="stylesheet" href="...">` references
//! from HTML files, creating graph edges so that referenced JS/CSS assets (and their
//! transitive imports) are reachable from the HTML entry point.
//!
//! Also scans for Angular template syntax (`{{ }}`, `[prop]`, `(event)`, `@if`, etc.)
//! and stores referenced identifiers as typed semantic facts.

use std::path::Path;
use std::sync::LazyLock;

use oxc_allocator::Allocator;
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::SourceType;

use crate::asset_url::normalize_asset_url;
use crate::sfc_template::angular;
use crate::source_map::{ExtractionResult, ScriptSection};
use crate::suppress_literals::program_literal_spans;
use crate::visitor::ModuleInfoExtractor;
use crate::{
    AngularTemplateMemberAccessFact, ImportInfo, ImportedName, MemberAccess, ModuleInfo,
    SemanticFact,
};
use fallow_types::discover::FileId;

/// Regex to match HTML comments (`<!-- ... -->`) for stripping before extraction.
static HTML_COMMENT_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?s)<!--.*?-->"));

/// Regex to match a complete `<script>` element: the opening tag (group 1), the
/// body, and the closing tag (group 2). The body is raw text, so markup inside
/// it (for example a JS string that builds `<link>` or `<script src>` tags) is
/// not part of the document. The browser ends the body at the first
/// `</script`, so the lazy `.*?` matches the same boundary.
static SCRIPT_ELEMENT_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"(?si)(<script(?:[ \t\n\r\x0c/](?:[^>"']|"[^"]*"|'[^']*')*)?>).*?(</script[ \t\n\r\x0c]*>)"#,
    )
});

/// A whole `<script>` element, with its attributes and its body.
static SCRIPT_PARTS_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"(?si)<script(?:[ \t\n\r\x0c/]((?:[^>"']|"[^"]*"|'[^']*')*))?>(.*?)</script[ \t\n\r\x0c]*>"#,
    )
});

/// An opening `<script ...>` or `<link ...>` tag that carries attributes.
///
/// Matches the tag name (group 1), the attribute text (group 2), and the
/// closing `>` when present (group 3). Keeping `>` optional preserves asset
/// extraction for tagged template literal quasis split after `src`/`href`
/// (for example `` html`<script src="./app.js" nonce="${nonce}">` ``), while
/// group 3 lets unquoted trailing values and `=` without a value distinguish a
/// closed tag from an interpolation split.
static ASSET_OPEN_TAG_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(r#"(?si)<(script|link)[ \t\n\r\x0c/]((?:[^>"']|"[^"]*"|'[^']*')*)(>)?"#)
});

/// JavaScript MIME type essences executed as classic scripts.
const CLASSIC_SCRIPT_TYPES: &[&str] = &[
    "text/javascript",
    "application/javascript",
    "text/ecmascript",
    "application/ecmascript",
    "text/x-javascript",
    "application/x-javascript",
    "text/x-ecmascript",
    "application/x-ecmascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
];

/// The `type` value of a module script.
const MODULE_SCRIPT_TYPE: &str = "module";

/// Astro Partytown script `type` value; kept aligned with
/// `crate::astro::scripts::JS_SCRIPT_TYPES`.
const PARTYTOWN_SCRIPT_TYPE: &str = "text/partytown";

/// `<script>` types in a Vue or Svelte component that hold data or markup, in
/// addition to the `+json` types.
const COMPONENT_DATA_SCRIPT_TYPES: &[&str] = &[
    "application/json",
    "text/json",
    "importmap",
    "speculationrules",
    "text/template",
    "text/x-template",
    "text/html",
    "text/plain",
];

const fn is_html_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

/// One attribute parsed from an HTML opening tag's attribute slice.
struct HtmlAttr<'a> {
    name: &'a str,
    value: AttrValue<'a>,
}

/// Parsed form of an HTML attribute value.
enum AttrValue<'a> {
    /// Boolean attribute with no `=` (for example `defer` or `type`).
    Boolean,
    /// Complete attribute value (quoted, delimited unquoted, or closed-tag empty).
    Complete(HtmlAttrValue<'a>),
    /// Value cut off at the end of an unclosed tag (for example an interpolation
    /// split such as `type="application/${fmt}"` or `rel=stylesheet${suffix}`).
    Truncated,
}

/// The value of an HTML attribute and its byte range in the full source.
///
/// For a quoted attribute (`src="./a.js"`), `span` includes the surrounding
/// quotes. For an unquoted attribute (`src=./a.js`), `span` covers the bare
/// value.
struct HtmlAttrValue<'a> {
    text: &'a str,
    span: std::ops::Range<usize>,
}

/// Linear scanner over attributes inside an HTML opening tag.
struct HtmlAttrIter<'a> {
    attrs: &'a str,
    attrs_start: usize,
    tag_closed: bool,
    pos: usize,
}

impl<'a> HtmlAttrIter<'a> {
    const fn new(attrs: &'a str, attrs_start: usize, tag_closed: bool) -> Self {
        Self {
            attrs,
            attrs_start,
            tag_closed,
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        let bytes = self.attrs.as_bytes();
        while self.pos < bytes.len() && is_html_whitespace(bytes[self.pos]) {
            self.pos += 1;
        }
    }

    fn read_quoted_value(&mut self, quote: u8) -> AttrValue<'a> {
        let bytes = self.attrs.as_bytes();
        let start = self.pos;
        self.pos += 1;
        let val_start = self.pos;
        while self.pos < bytes.len() && bytes[self.pos] != quote {
            self.pos += 1;
        }
        let val_end = self.pos;
        if self.pos < bytes.len() {
            self.pos += 1;
            AttrValue::Complete(HtmlAttrValue {
                text: &self.attrs[val_start..val_end],
                span: (self.attrs_start + start)..(self.attrs_start + self.pos),
            })
        } else {
            AttrValue::Truncated
        }
    }

    fn read_unquoted_value(&mut self) -> AttrValue<'a> {
        let bytes = self.attrs.as_bytes();
        let start = self.pos;
        while self.pos < bytes.len()
            && !is_html_whitespace(bytes[self.pos])
            && bytes[self.pos] != b'>'
        {
            self.pos += 1;
        }
        let end = self.pos;
        if !self.tag_closed && end == bytes.len() {
            return AttrValue::Truncated;
        }
        AttrValue::Complete(HtmlAttrValue {
            text: &self.attrs[start..end],
            span: (self.attrs_start + start)..(self.attrs_start + end),
        })
    }

    fn read_value(&mut self) -> AttrValue<'a> {
        let Some(&first) = self.attrs.as_bytes().get(self.pos) else {
            return if self.tag_closed {
                let offset = self.attrs_start + self.pos;
                AttrValue::Complete(HtmlAttrValue {
                    text: "",
                    span: offset..offset,
                })
            } else {
                AttrValue::Truncated
            };
        };
        if first == b'"' || first == b'\'' {
            self.read_quoted_value(first)
        } else {
            self.read_unquoted_value()
        }
    }
}

impl<'a> Iterator for HtmlAttrIter<'a> {
    type Item = HtmlAttr<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.attrs.as_bytes();
        loop {
            while self.pos < bytes.len()
                && (is_html_whitespace(bytes[self.pos]) || bytes[self.pos] == b'/')
            {
                self.pos += 1;
            }
            if self.pos >= bytes.len() || bytes[self.pos] == b'>' {
                return None;
            }
            let name_start = self.pos;
            while self.pos < bytes.len()
                && !is_html_whitespace(bytes[self.pos])
                && !matches!(bytes[self.pos], b'=' | b'/' | b'>')
            {
                self.pos += 1;
            }
            let name = &self.attrs[name_start..self.pos];
            self.skip_ws();
            let value = if bytes.get(self.pos) == Some(&b'=') {
                self.pos += 1;
                self.skip_ws();
                self.read_value()
            } else {
                AttrValue::Boolean
            };
            if !name.is_empty() {
                return Some(HtmlAttr { name, value });
            }
        }
    }
}

/// Parsed `type` attribute state of a `<script>` opening tag.
#[derive(Clone, Copy)]
enum ScriptTypeAttr<'a> {
    /// No `type` attribute was present.
    Absent,
    /// A complete `type` attribute value (empty for boolean `type`).
    Present(&'a str),
    /// The `type` value was truncated by an unclosed tag (such as a template
    /// interpolation split), so executability cannot be assumed.
    Truncated,
}

/// First `src` and `type` attributes of a `<script>` opening tag.
struct ScriptTagAttrs<'a> {
    has_src: bool,
    src: Option<HtmlAttrValue<'a>>,
    script_type: ScriptTypeAttr<'a>,
}

fn parse_script_attrs(attrs: &str, attrs_start: usize, tag_closed: bool) -> ScriptTagAttrs<'_> {
    let mut parsed = ScriptTagAttrs {
        has_src: false,
        src: None,
        script_type: ScriptTypeAttr::Absent,
    };
    for attr in HtmlAttrIter::new(attrs, attrs_start, tag_closed) {
        if attr.name.eq_ignore_ascii_case("src") {
            if !parsed.has_src {
                parsed.has_src = true;
                if let AttrValue::Complete(value) = attr.value {
                    parsed.src = Some(value);
                }
            }
        } else if attr.name.eq_ignore_ascii_case("type")
            && matches!(parsed.script_type, ScriptTypeAttr::Absent)
        {
            parsed.script_type = match attr.value {
                AttrValue::Boolean => ScriptTypeAttr::Present(""),
                AttrValue::Complete(value) => ScriptTypeAttr::Present(value.text),
                AttrValue::Truncated => ScriptTypeAttr::Truncated,
            };
        }
    }
    parsed
}

/// First `rel` and `href` attributes of a `<link>` opening tag.
struct LinkTagAttrs<'a> {
    kind: Option<AssetRefKind>,
    href: Option<HtmlAttrValue<'a>>,
}

fn parse_link_attrs(attrs: &str, attrs_start: usize, tag_closed: bool) -> LinkTagAttrs<'_> {
    let mut has_rel = false;
    let mut kind = None;
    let mut has_href = false;
    let mut href = None;
    for attr in HtmlAttrIter::new(attrs, attrs_start, tag_closed) {
        if attr.name.eq_ignore_ascii_case("rel") && !has_rel {
            has_rel = true;
            if let AttrValue::Complete(value) = attr.value {
                kind = AssetRefKind::from_link_rel(value.text);
            }
        } else if attr.name.eq_ignore_ascii_case("href") && !has_href {
            has_href = true;
            if let AttrValue::Complete(value) = attr.value {
                href = Some(value);
            }
        }
    }
    LinkTagAttrs { kind, href }
}

/// The parse mode of a `<script>` element from its `type` attribute.
///
/// An omitted or blank `type` and classic JavaScript MIME types (also accepting
/// legacy `;` parameters such as `text/javascript; charset=utf-8` to avoid
/// false unused-file findings on older HTML templates) run as classic scripts.
/// `"module"` runs as a module script. All other types (for example
/// `application/json`, `importmap`, `speculationrules`, `text/template`, and
/// `application/ld+json`) and truncated template `type` values do not extract
/// as executable JavaScript.
fn script_source_type(script_type: ScriptTypeAttr<'_>) -> Option<SourceType> {
    let raw = match script_type {
        ScriptTypeAttr::Absent => "",
        ScriptTypeAttr::Present(value) => value.trim(),
        ScriptTypeAttr::Truncated => return None,
    };
    if raw.is_empty() {
        return Some(SourceType::script());
    }
    if raw.eq_ignore_ascii_case(MODULE_SCRIPT_TYPE) {
        return Some(SourceType::mjs());
    }
    let essence = raw.split(';').next().unwrap_or("").trim();
    CLASSIC_SCRIPT_TYPES
        .iter()
        .any(|classic| essence.eq_ignore_ascii_case(classic))
        .then(SourceType::script)
}

/// Return `true` when the `type` attribute of a `<script>` opening tag
/// selects an executable JavaScript or Partytown script instead of a data
/// block such as `application/ld+json`, `application/json`, `importmap`, or
/// `speculationrules`.
fn is_executable_script_attrs(attrs: &str) -> bool {
    let parsed = parse_script_attrs(attrs, 0, true);
    script_source_type(parsed.script_type).is_some()
        || matches!(
            parsed.script_type,
            ScriptTypeAttr::Present(value) if value.trim().eq_ignore_ascii_case(PARTYTOWN_SCRIPT_TYPE)
        )
}

/// Return `true` when the `type` attribute of a `<script>` block in a Vue or
/// Svelte component selects code.
///
/// The Vue and Svelte compilers compile a component script for each `type`,
/// so components use values that no browser runs, such as `text/ecmascript-6`
/// or `text/babel`. Thus only the known data types are not code. A list of the
/// known code types would drop the imports of those components.
///
/// A Svelte expression such as `type={ "application/ld+json" }` occurs in
/// `<svelte:head>` markup, which often holds data. It is code only when its
/// type is a known code type.
pub fn is_component_code_script_attrs(attrs: &str) -> bool {
    match parse_script_attrs(attrs, 0, true).script_type {
        ScriptTypeAttr::Present(value) if !value.contains('{') => !is_data_script_type(value),
        _ => is_executable_script_attrs(attrs),
    }
}

/// `true` when the text of a `type` attribute names data or markup.
fn is_data_script_type(script_type: &str) -> bool {
    let essence = script_type
        .split(';')
        .next()
        .unwrap_or("")
        // A `<script>` tag inside a string literal has escaped quotes.
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\\' | '"' | '\''))
        .to_ascii_lowercase();
    essence.ends_with("+json") || COMPONENT_DATA_SCRIPT_TYPES.contains(&essence.as_str())
}

/// `true` when the page has an inline script with a body. A module script can
/// import any module, and a classic script can call `import()`. Extraction
/// records the imports of such a script, but not the calls of the imported
/// functions.
fn has_inline_script(source: &str) -> bool {
    let without_comments = HTML_COMMENT_RE.replace_all(source, "");
    SCRIPT_PARTS_RE
        .captures_iter(&without_comments)
        .any(|parts| {
            let attributes = parts.get(1).map_or("", |m| m.as_str());
            let body = parts.get(2).map_or("", |m| m.as_str());
            inline_script_source_type(attributes).is_some() && !body.trim().is_empty()
        })
}

/// The parse mode of an inline script body. A script with a `src` attribute
/// does not run its body, and a script of another type holds data.
fn inline_script_source_type(attributes: &str) -> Option<SourceType> {
    let parsed = parse_script_attrs(attributes, 0, true);
    if parsed.has_src {
        return None;
    }
    script_source_type(parsed.script_type)
}

/// Whether an Astro `<script>` opening tag holds inline JavaScript code.
/// Matches `crate::astro::scripts::JS_SCRIPT_TYPES`, including Partytown.
fn is_astro_inline_script(attributes: &str) -> bool {
    let parsed = parse_script_attrs(attributes, 0, true);
    if parsed.has_src {
        return false;
    }
    matches!(
        parsed.script_type,
        ScriptTypeAttr::Present(raw) if raw.trim().eq_ignore_ascii_case(PARTYTOWN_SCRIPT_TYPE)
    ) || script_source_type(parsed.script_type).is_some()
}

/// The inline `<script>` blocks of a page that the browser runs, with the
/// parse mode of each body. A `<script>` tag inside an HTML comment does not
/// run, and a body with only whitespace has nothing to parse.
pub fn page_script_sections(source: &str) -> Vec<ScriptSection> {
    let mut scanned = source.to_owned();
    for comment in HTML_COMMENT_RE.find_iter(source) {
        blank(&mut scanned, comment.range());
    }
    SCRIPT_PARTS_RE
        .captures_iter(&scanned)
        .filter_map(|parts| {
            let attributes = parts.get(1).map_or("", |m| m.as_str());
            let body = parts.get(2)?;
            let source_type = inline_script_source_type(attributes)?;
            let body_text = &source[body.range()];
            if body_text.trim().is_empty() {
                return None;
            }
            Some(ScriptSection {
                extraction: ExtractionResult::contiguous(body_text, body.start()),
                source_type,
            })
        })
        .collect()
}

/// The parsed inline scripts of a page, with spans in the page, and the spans
/// of the string and template literals when the caller asks for them.
#[derive(Default)]
struct InlineScriptFacts {
    extractors: Vec<ModuleInfoExtractor>,
    literal_spans: Vec<(u32, u32)>,
}

/// Parse each inline script body of the page. A module script can import
/// modules, and a classic or module script can call `import()`. The browser
/// loads these modules, so they are part of the graph of the page. Each
/// extractor later merges into the page through `merge_into`, the same merge
/// that SFC scripts use, so the page gets every fact of its scripts.
///
/// With `collect_literal_spans`, the same parse also gives the spans of the
/// string and template literals, so a suppression marker inside a literal
/// has no effect.
/// Parse one inline `<script>` section into a [`ModuleInfoExtractor`] and
/// optional string/template literal spans.
fn parse_inline_script_section(
    section: &ScriptSection,
    collect_literal_spans: bool,
) -> Option<(ModuleInfoExtractor, Vec<(u32, u32)>)> {
    let body_text = section.extraction.body.as_str();
    // The whole-file nesting scan reads the page as script, so quotes in
    // the HTML text can hide the brackets of a script body. Each body
    // therefore gets its own bounded parse. A too-deep body adds no facts
    // and no literal spans, so its markers keep their effect.
    let (mut extractor, literal_spans) = crate::parse_bounded(body_text, || {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, body_text, section.source_type).parse();
        let literal_spans = if collect_literal_spans {
            program_literal_spans(&parsed.program, &section.extraction)
        } else {
            Vec::new()
        };
        let mut extractor = ModuleInfoExtractor::new();
        extractor.visit_program(&parsed.program);
        extractor.remap_spans_with(|span| section.extraction.remap_span(span));
        (extractor, literal_spans)
    })?;
    // A classic script with an `import` declaration is a syntax error in
    // the browser, so only a module script gives static imports.
    // A server template can put a placeholder such as `{{ STATIC_URL }}`
    // in a specifier. The `src` and `href` values skip these, so the
    // script specifiers skip them too.
    extractor.retain_import_specifiers(section.source_type.is_module(), |specifier| {
        !is_template_placeholder(specifier)
    });
    // A page has no exports, and a top-level declaration of a classic
    // script is a global of the page, not an export.
    extractor.clear_script_only_facts();
    Some((extractor, literal_spans))
}

fn collect_inline_script_facts(source: &str, collect_literal_spans: bool) -> InlineScriptFacts {
    let mut found = InlineScriptFacts::default();
    for section in page_script_sections(source) {
        let Some((extractor, literal_spans)) =
            parse_inline_script_section(&section, collect_literal_spans)
        else {
            continue;
        };
        found.literal_spans.extend(literal_spans);
        found.extractors.push(extractor);
    }
    found
}

/// The inline `<script>` blocks of an Astro component that hold script, not
/// data. Astro bundles each such block as a module.
pub fn inline_script_sections(source: &str) -> Vec<ScriptSection> {
    SCRIPT_PARTS_RE
        .captures_iter(source)
        .filter_map(|parts| {
            let attributes = parts.get(1).map_or("", |m| m.as_str());
            let body = parts.get(2)?;
            let is_script = is_astro_inline_script(attributes) && !body.as_str().trim().is_empty();
            is_script.then(|| ScriptSection {
                extraction: ExtractionResult::contiguous(body.as_str(), body.start()),
                source_type: SourceType::mjs(),
            })
        })
        .collect()
}

/// Check if a path is an HTML file.
pub fn is_html_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext == "html")
}

/// Returns true if an HTML asset reference is a remote URL that should be skipped.
pub fn is_remote_url(src: &str) -> bool {
    src.starts_with("http://")
        || src.starts_with("https://")
        || src.starts_with("//")
        || src.starts_with("data:")
}

/// Build-time template placeholders that aren't valid import specifiers and
/// never resolve to a real file. Skip them at extraction time so they don't
/// enter the import graph as unresolvable specifiers.
///
/// - `{{ ... }}` covers Handlebars (Ember `index.html`'s `{{rootURL}}`,
///   `{{config.assetsPath}}`), Mustache (Jekyll, Hugo), Jinja2 (Pelican /
///   11ty plugins), and pre-compiled Vue / Angular templates whose
///   interpolation has leaked into a checked-in HTML scaffold.
/// - `###...###` covers ember-cli blueprint scaffold placeholders
///   (`###APPNAME###`, `###DUMMY###`) checked in as addon-fixture templates.
/// - `${...}` covers JS template-literal interpolation and JSP / EL
///   expressions (`${contextPath}/app.js`) in server-rendered templates.
///
/// None of these shapes is a legal URL or path outside template engines, so
/// the skip is generic across frameworks rather than gated on a plugin.
/// Returns `true` for any `src` / `href` value that contains one of the markers.
pub fn is_template_placeholder(value: &str) -> bool {
    value.contains("{{") || value.contains("###") || value.contains("${")
}

/// One asset reference and the byte range of its attribute value in the source.
pub struct AssetRef {
    pub value: String,
    /// For a quoted attribute, starts at the opening quote and ends after the
    /// closing quote. For an unquoted attribute, covers the bare value.
    pub quoted: std::ops::Range<usize>,
    pub kind: AssetRefKind,
}

/// The tag that holds an asset reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetRefKind {
    /// The `src` of a `<script>`.
    Script,
    /// The `href` of a `<link rel="stylesheet">`.
    Stylesheet,
    /// The `href` of a `<link rel="modulepreload">`.
    ModulePreload,
}

impl AssetRefKind {
    fn from_link_rel(rel: &str) -> Option<Self> {
        for token in rel.split_ascii_whitespace() {
            if token.eq_ignore_ascii_case("stylesheet") {
                return Some(Self::Stylesheet);
            }
            if token.eq_ignore_ascii_case("modulepreload") {
                return Some(Self::ModulePreload);
            }
        }
        None
    }
}

/// Extract the local asset references of HTML-like markup, with the location
/// and the tag kind of each value. Remote URLs and template placeholders are
/// skipped.
///
/// The HTML file parser and the JS/TS visitor for tagged template literals
/// share this scan, so `` html`<script src="...">` `` in Hono, lit-html or htm
/// layouts gives the same asset edges as a real `.html` file.
///
/// Comments and inline script bodies become blanks of the same byte length,
/// so an offset in the scanned text is an offset in `source`.
pub fn collect_asset_ref_spans(source: &str) -> Vec<AssetRef> {
    let mut scanned = source.to_owned();
    for comment in HTML_COMMENT_RE.find_iter(source) {
        blank(&mut scanned, comment.range());
    }
    // Keep the opening tag so `<script src="...">` still matches, but drop the
    // inline body: markup inside it is script text, not document markup.
    let bodies: Vec<std::ops::Range<usize>> = SCRIPT_ELEMENT_RE
        .captures_iter(&scanned)
        .filter_map(|element| Some(element.get(1)?.end()..element.get(2)?.start()))
        .collect();
    for body in bodies {
        blank(&mut scanned, body);
    }

    let mut refs: Vec<AssetRef> = Vec::new();
    let mut push = |value: Option<HtmlAttrValue<'_>>, kind: AssetRefKind| {
        let Some(value) = value else {
            return;
        };
        let trimmed = value.text.trim();
        if !trimmed.is_empty() && !is_remote_url(trimmed) && !is_template_placeholder(trimmed) {
            refs.push(AssetRef {
                value: trimmed.to_string(),
                quoted: value.span,
                kind,
            });
        }
    };
    for cap in ASSET_OPEN_TAG_RE.captures_iter(&scanned) {
        let (Some(tag), Some(attrs)) = (cap.get(1), cap.get(2)) else {
            continue;
        };
        let tag_closed = cap.get(3).is_some();
        if tag.as_str().eq_ignore_ascii_case("script") {
            let parsed = parse_script_attrs(attrs.as_str(), attrs.start(), tag_closed);
            if script_source_type(parsed.script_type).is_some() {
                push(parsed.src, AssetRefKind::Script);
            }
        } else {
            let parsed = parse_link_attrs(attrs.as_str(), attrs.start(), tag_closed);
            if let Some(kind) = parsed.kind {
                push(parsed.href, kind);
            }
        }
    }
    refs
}

/// Whether an HTML page references at least one local script, stylesheet, or
/// module.
///
/// Checks `<script src>`, `<link rel="stylesheet|modulepreload">`, and inline
/// `<script>` blocks that import modules or create workers. Remote URLs,
/// template placeholders, comments, and plain markup return `false`.
#[must_use]
pub fn html_has_local_references(source: &str) -> bool {
    if !collect_asset_ref_spans(source).is_empty() {
        return true;
    }
    page_script_sections(source).iter().any(|section| {
        let body = section.extraction.body.as_str();
        (body.contains("import") || body.contains("Worker"))
            && parse_inline_script_section(section, false)
                .is_some_and(|(extractor, _)| extractor.has_html_inline_module_references())
    })
}

/// Replace a byte range with spaces and keep its line breaks, so the byte
/// offsets and the line numbers of the text after it do not change.
fn blank(text: &mut String, range: std::ops::Range<usize>) {
    let replacement: String = text[range.clone()]
        .bytes()
        .map(|byte| if byte == b'\n' { '\n' } else { ' ' })
        .collect();
    text.replace_range(range, &replacement);
}

/// Regex matching an opening or closing custom-element tag. The HTML spec
/// requires a custom-element name to contain a hyphen, so `[a-z][a-z0-9]*-...`
/// captures `<x-foo>` / `<my-element>` while native tags (`div`, `span`) never
/// match. The capture stops before attributes / `>` / `/`.
static CUSTOM_ELEMENT_TAG_RE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| crate::static_regex(r"</?\s*([a-z][a-z0-9]*-[a-z0-9-]*)"));

/// Collect the custom-element tag names rendered in an `html` template snippet
/// (`<x-foo>` / `</x-foo>` -> `x-foo`). HTML comments are stripped first so a
/// commented-out `<!-- <x-foo> -->` does not credit the element. Deduped; native
/// HTML tags are excluded by the hyphen requirement. Feeds the Lit
/// `unrendered-component` arm's project-wide rendered-tag union.
pub fn collect_custom_element_tags(source: &str) -> Vec<String> {
    let stripped = HTML_COMMENT_RE.replace_all(source, "");
    let mut tags: Vec<String> = Vec::new();
    for cap in CUSTOM_ELEMENT_TAG_RE.captures_iter(&stripped) {
        if let Some(m) = cap.get(1) {
            let tag = m.as_str();
            if !tags.iter().any(|t| t == tag) {
                tags.push(tag.to_string());
            }
        }
    }
    tags
}

/// Parse an HTML file, extracting script and stylesheet references as imports.
#[cfg(test)]
fn parse_html_to_module(file_id: FileId, source: &str, content_hash: u64) -> ModuleInfo {
    parse_html_to_module_with_complexity(file_id, source, content_hash, false)
}

/// Computed building blocks for an HTML [`ModuleInfo`], gathered before the
/// struct is assembled.
struct HtmlModuleParts {
    imports: Vec<ImportInfo>,
    /// See `ModuleInfo::runtime_stylesheet_urls`. `html_module_info` removes
    /// the URLs that an inline script also names.
    runtime_stylesheet_urls: Vec<String>,
    /// The facts of the inline scripts. Their imports are in `imports`.
    inline_scripts: InlineScriptFacts,
    member_accesses: Vec<MemberAccess>,
    semantic_facts: Vec<SemanticFact>,
    security_sinks: Vec<fallow_types::extract::SinkSite>,
    angular_used_selectors: Vec<String>,
    has_dynamic_component_render: bool,
    complexity: Vec<fallow_types::extract::FunctionComplexity>,
}

/// Collect the asset-reference imports, Angular template member accesses /
/// security sinks / used selectors, and (optionally) template complexity for an
/// HTML source.
fn collect_html_module_parts(
    source: &str,
    need_complexity: bool,
    collect_literal_spans: bool,
) -> HtmlModuleParts {
    let asset_refs: Vec<(String, AssetRefKind)> = collect_asset_ref_spans(source)
        .into_iter()
        .map(|asset| (normalize_asset_url(&asset.value), asset.kind))
        .collect();
    let runtime_stylesheet_urls = runtime_stylesheet_urls(&asset_refs);
    let mut imports: Vec<ImportInfo> = asset_refs
        .into_iter()
        .map(|(source, _)| ImportInfo::new(source, ImportedName::SideEffect, String::new()))
        .collect();

    imports.sort_unstable_by(|a, b| a.source.cmp(&b.source));
    imports.dedup_by(|a, b| a.source == b.source);
    let inline_scripts = collect_inline_script_facts(source, collect_literal_spans);

    let angular::AngularTemplateRefs {
        identifiers,
        member_accesses: template_member_accesses,
        security_sinks,
    } = angular::collect_angular_template_refs(source);
    let identifiers: Vec<String> = identifiers.into_iter().collect();
    let semantic_facts: Vec<SemanticFact> = identifiers
        .iter()
        .cloned()
        .map(|member| {
            SemanticFact::AngularTemplateMemberAccess(AngularTemplateMemberAccessFact { member })
        })
        .collect();
    let member_accesses = template_member_accesses;

    // Angular external template (`templateUrl`): harvest the custom element
    // selector tags rendered here so the Angular `unrendered-component` detector
    // unions them into the project-wide used-selector set, and flag the
    // `*ngComponentOutlet` dynamic-render escape hatch (project-wide abstain).
    let angular_used_selectors = angular::collect_angular_used_selectors(source);
    let has_dynamic_component_render = source.contains("ngComponentOutlet");

    let complexity = if need_complexity {
        crate::template_complexity::compute_angular_template_complexity(source)
            .into_iter()
            .collect()
    } else {
        Vec::new()
    };

    HtmlModuleParts {
        imports,
        runtime_stylesheet_urls,
        inline_scripts,
        member_accesses,
        semantic_facts,
        security_sinks,
        angular_used_selectors,
        has_dynamic_component_render,
        complexity,
    }
}

/// The root-absolute stylesheet `href` values that no script `src` or
/// `modulepreload` link of the page also names, sorted and without duplicates.
///
/// The build tool keeps a stylesheet URL that no file holds and leaves it to
/// the server at runtime. A module script or a preloaded module is bundled,
/// so a missing file fails the build. A relative `href` names a file next to
/// the page, so a missing file there is still a defect.
pub fn runtime_stylesheet_urls(asset_refs: &[(String, AssetRefKind)]) -> Vec<String> {
    let mut urls: Vec<String> = asset_refs
        .iter()
        .filter(|(source, kind)| {
            *kind == AssetRefKind::Stylesheet
                && source.starts_with('/')
                && asset_refs.iter().all(|(other, other_kind)| {
                    *other_kind == AssetRefKind::Stylesheet || other != source
                })
        })
        .map(|(source, _)| source.clone())
        .collect();
    urls.sort_unstable();
    urls.dedup();
    urls
}

/// The root-absolute stylesheet URLs of `links` that no other import of the
/// file names, sorted and without duplicates.
///
/// `links` holds every asset link of the file that also gives an import in
/// `imports`. A URL stays in the list only when each import of the URL comes
/// from a stylesheet link. A script `src`, a `modulepreload` link or an ESM
/// import of the same URL needs the file at build time.
pub fn runtime_stylesheet_urls_of_links(
    links: &[(String, AssetRefKind)],
    imports: &[ImportInfo],
) -> Vec<String> {
    let mut urls = runtime_stylesheet_urls(links);
    urls.retain(|url| {
        let link_count = links.iter().filter(|(source, _)| source == url).count();
        let import_count = imports
            .iter()
            .filter(|import| import.source == *url)
            .count();
        link_count == import_count
    });
    urls
}

/// Parse an HTML file and optionally compute Angular template complexity.
pub fn parse_html_to_module_with_complexity(
    file_id: FileId,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
) -> ModuleInfo {
    // One parse of each inline script gives both the graph facts and the
    // literal spans that drop the suppression markers inside strings.
    let mut parsed_suppressions = crate::suppress::scan_suppressions_from_source(source);
    let has_markers = parsed_suppressions.has_markers();
    let parts = collect_html_module_parts(source, need_complexity, has_markers);
    parsed_suppressions.drop_markers_in_literals(&parts.inline_scripts.literal_spans);
    parsed_suppressions.pair_ranges();
    html_module_info(file_id, content_hash, source, parsed_suppressions, parts)
}

/// Assemble the `ModuleInfo` for an HTML file from its computed parts. The
/// JS-level fields hold only the imports of the inline scripts and the uses
/// of their bindings, because a page has no exports.
fn html_module_info(
    file_id: FileId,
    content_hash: u64,
    source: &str,
    parsed_suppressions: crate::suppress::ParsedSuppressions,
    parts: HtmlModuleParts,
) -> ModuleInfo {
    let HtmlModuleParts {
        imports,
        runtime_stylesheet_urls,
        inline_scripts,
        member_accesses,
        semantic_facts,
        security_sinks,
        angular_used_selectors,
        has_dynamic_component_render,
        complexity,
    } = parts;

    let function_contracts = has_inline_script(source).then(|| {
        Box::new(fallow_types::extract::FunctionContractFacts {
            template_callers: true,
            ..Default::default()
        })
    });
    let (suppressions, suppression_extras) = parsed_suppressions.into_module_parts();
    let mut info = ModuleInfo {
        security_facts: fallow_types::extract::SecurityFacts {
            security_sinks,
            ..Default::default()
        }
        .into_option(),
        angular_facts: fallow_types::extract::AngularFacts {
            angular_used_selectors,
            has_dynamic_component_render,
            ..Default::default()
        }
        .into_option(),
        // Standalone pages can render a custom element that no script references.
        template_facts: fallow_types::extract::TemplateFacts {
            used_custom_element_tags: collect_custom_element_tags(source),
            ..Default::default()
        }
        .into_option(),
        suppression_extras,
        function_contracts,
        imports,
        member_accesses: member_accesses.into(),
        semantic_facts: semantic_facts.into(),
        content_hash,
        suppressions,
        line_offsets: fallow_types::extract::compute_line_offsets(source).into(),
        complexity,
        ..ModuleInfo::empty(file_id)
    };
    let mut packages = Vec::new();
    crate::node_modules_path::add_asset_packages(&info.imports, &mut packages);
    info.update_package_facts(|facts| {
        facts.package_path_references = packages.into_boxed_slice();
    });
    // The page gives one import per URL, so each page stylesheet URL counts
    // as one link. The links of the inline-script templates follow.
    let mut links: Vec<(String, AssetRefKind)> = runtime_stylesheet_urls
        .into_iter()
        .map(|url| (url, AssetRefKind::Stylesheet))
        .collect();
    for mut extractor in inline_scripts.extractors {
        links.append(&mut extractor.take_html_template_assets());
        extractor.merge_into(&mut info);
    }
    let urls = runtime_stylesheet_urls_of_links(&links, &info.imports);
    info.update_resolver_facts(|facts| facts.runtime_stylesheet_urls = urls);
    let contracts = crate::sfc_template::component_contracts::collect(
        source,
        &info.imports,
        fallow_types::extract::ComponentFramework::Angular,
        0,
        &[],
        &[],
    );
    info.component_contracts = Some(Box::new(contracts));
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_html_file_html() {
        assert!(is_html_file(Path::new("index.html")));
    }

    #[test]
    fn is_html_file_rejects_htm() {
        assert!(!is_html_file(Path::new("index.htm")));
    }

    #[test]
    fn is_html_file_rejects_ts() {
        assert!(!is_html_file(Path::new("app.ts")));
    }

    #[test]
    fn remote_url_http() {
        assert!(is_remote_url("http://example.com/script.js"));
    }

    #[test]
    fn remote_url_https() {
        assert!(is_remote_url("https://cdn.example.com/style.css"));
    }

    #[test]
    fn remote_url_protocol_relative() {
        assert!(is_remote_url("//cdn.example.com/lib.js"));
    }

    #[test]
    fn remote_url_data() {
        assert!(is_remote_url("data:text/javascript;base64,abc"));
    }

    #[test]
    fn local_relative_not_remote() {
        assert!(!is_remote_url("./src/entry.js"));
    }

    #[test]
    fn node_modules_assets_credit_local_packages_only() {
        let info = parse_html_to_module(
            FileId(0),
            r#"
            <script src="./node_modules/site-js/main.js"></script>
            <link rel="stylesheet" href="/node_modules/@site/styles/main.css">
            <script src="https://cdn.test/node_modules/remote/main.js"></script>
        "#,
            0,
        );
        assert_eq!(info.package_path_references(), ["site-js", "@site/styles"]);
    }

    #[test]
    fn extracts_multiple_scripts() {
        let info = parse_html_to_module(
            FileId(0),
            r#"
            <script type="module" src="./src/entry.js"></script>
            <script src="./src/polyfills.js"></script>
            "#,
            0,
        );
        assert_eq!(info.imports.len(), 2);
    }

    #[test]
    fn an_inline_script_marks_template_callers() {
        for source in [
            "<script type=\"module\">import { f } from './f.js'; f(2);</script>",
            "<SCRIPT type=module>\n  go();\n</SCRIPT>",
            "<script>import('./f.js').then((m) => m.f(2));</script>",
            "<script type=\"text/javascript\">go();</script>",
        ] {
            assert!(has_inline_script(source), "{source}");
        }
        for source in [
            "<script type=\"module\" src=\"./main.js\"></script>",
            "<!-- <script type=\"module\">go();</script> -->",
            "<script type=\"module\">  </script>",
            "<script type=\"importmap\">{\"imports\":{}}</script>",
            "<script type=\"application/ld+json\">{}</script>",
            "<script type=\"text/x-template\"><p></p></script>",
        ] {
            assert!(!has_inline_script(source), "{source}");
        }
    }

    #[test]
    fn inline_module_script_imports_enter_the_graph() {
        let source = "<!doctype html>\n<script type=\"module\">\n  import { x } from 'foo'\n  import './side.js'\n  console.log(x)\n</script>\n";
        let info = parse_html_to_module(FileId(0), source, 0);
        let foo = info
            .imports
            .iter()
            .find(|import| import.source == "foo")
            .expect("the inline script import of `foo`");
        assert!(matches!(foo.imported_name(), ImportedName::Named(name) if name == "x"));
        assert_eq!(
            &source[foo.source_span.start as usize..foo.source_span.end as usize],
            "'foo'"
        );
        assert!(
            info.imports
                .iter()
                .any(|import| import.source == "./side.js")
        );
    }

    #[test]
    fn inline_classic_script_dynamic_import_enters_the_graph() {
        let source = "<script>import('./lazy.js').then((m) => m.run());</script>";
        let info = parse_html_to_module(FileId(0), source, 0);
        let lazy = info
            .dynamic_imports
            .iter()
            .find(|import| import.source == "./lazy.js")
            .expect("the dynamic import of the classic script");
        assert_eq!(
            &source[lazy.span.start as usize..lazy.span.end as usize],
            "import('./lazy.js')"
        );
    }

    #[test]
    fn inline_script_records_the_uses_of_imported_bindings() {
        let source = "<script type=\"module\">\n  import('./dynamic.js').then((m) => m.default)\n  import * as ns from './ns.js'\n  ns.a\n</script>";
        let info = parse_html_to_module(FileId(0), source, 0);
        for (object, member) in [("m", "default"), ("ns", "a")] {
            assert!(
                info.member_accesses
                    .iter()
                    .any(|access| access.object == object && access.member == member),
                "{object}.{member}: {:?}",
                info.member_accesses
            );
        }
    }

    #[test]
    fn inline_script_template_placeholders_add_no_imports() {
        let source = "<script type=\"module\">\n  import '{{ STATIC_URL }}app.js'\n  import('{{ STATIC_URL }}lazy.js')\n  import(`${base}/x.js`)\n  import './kept.js'\n</script>";
        let info = parse_html_to_module(FileId(0), source, 0);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert!(sources.contains(&"./kept.js"), "{sources:?}");
        assert!(
            sources.iter().all(|s| !is_template_placeholder(s)),
            "{sources:?}"
        );
        assert!(
            info.dynamic_imports
                .iter()
                .all(|import| !is_template_placeholder(&import.source)),
            "{:?}",
            info.dynamic_imports
        );
        assert!(
            info.dynamic_import_patterns
                .iter()
                .all(|pattern| !is_template_placeholder(&pattern.prefix)),
            "{:?}",
            info.dynamic_import_patterns
        );
    }

    #[test]
    fn inactive_inline_scripts_add_no_imports() {
        for source in [
            "<!-- <script type=\"module\">import 'foo'</script> -->",
            "<script type=\"importmap\">{\"imports\":{\"foo\":\"./foo.js\"}}</script>",
            "<script type=\"text/x-template\">import 'foo'</script>",
            "<script type=\"module\" src=\"./main.js\">import 'foo'</script>",
            "<script>import 'foo'</script>",
        ] {
            let info = parse_html_to_module(FileId(0), source, 0);
            assert!(
                info.imports.iter().all(|import| import.source != "foo"),
                "{source}: {:?}",
                info.imports
            );
        }
    }

    #[test]
    fn skips_inline_script() {
        let info = parse_html_to_module(FileId(0), r#"<script>console.log("hello");</script>"#, 0);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn skips_script_tag_string_inside_inline_script_body() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script>const markup = '<script src="./widget.js"></' + 'script>';</script>"#,
            0,
        );
        assert!(
            info.imports.is_empty(),
            "markup inside an inline script body is not an asset reference; got {:?}",
            info.imports
        );
    }

    #[test]
    fn skips_link_tag_string_inside_inline_script_body() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script type="module">
                 const css = `<link rel="stylesheet" href="./themes/dark.css">`;
               </script>"#,
            0,
        );
        assert!(
            info.imports.is_empty(),
            "markup inside an inline script body is not an asset reference; got {:?}",
            info.imports
        );
    }

    #[test]
    fn extracts_script_src_next_to_inline_script() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script>window.flags = { debug: true };</script>
               <script src="./a.js"></script>
               <script type="module" src="./b.js">/* ignored body */</script>"#,
            0,
        );
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["./a.js", "./b.js"]);
    }

    #[test]
    fn skips_js_interpolation_placeholder_in_link_href() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link href="${base}/x.css" rel="stylesheet">
               <script src="${contextPath}/app.js"></script>"#,
            0,
        );
        assert!(
            info.imports.is_empty(),
            "`${{...}}` interpolation placeholders should not enter the import graph; got {:?}",
            info.imports
        );
    }

    #[test]
    fn skips_handlebars_placeholder_in_link_href() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="stylesheet" href="{{rootURL}}assets/app.css">"#,
            0,
        );
        assert!(info.imports.is_empty());
    }

    #[test]
    fn skips_ember_cli_blueprint_placeholder() {
        let info = parse_html_to_module(
            FileId(0),
            r####"<script src="###APPNAME###/app.js"></script>"####,
            0,
        );
        assert!(info.imports.is_empty());
    }

    #[test]
    fn extracts_normal_specifier_alongside_placeholders() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script src="{{rootURL}}assets/app.js"></script>
               <script src="./src/main.ts"></script>"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/main.ts");
    }

    #[test]
    fn skips_remote_script() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script src="https://cdn.example.com/lib.js"></script>"#,
            0,
        );
        assert!(info.imports.is_empty());
    }

    #[test]
    fn extracts_stylesheet_link() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="stylesheet" href="./src/global.css" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/global.css");
    }

    #[test]
    fn extracts_modulepreload_link() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="modulepreload" href="./src/vendor.js" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/vendor.js");
    }

    #[test]
    fn extracts_link_with_reversed_attrs() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link href="./src/global.css" rel="stylesheet" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/global.css");
    }

    #[test]
    fn bare_script_src_normalized_to_relative() {
        let info = parse_html_to_module(FileId(0), r#"<script src="app.js"></script>"#, 0);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./app.js");
    }

    #[test]
    fn bare_stylesheet_link_href_normalized_to_relative() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="stylesheet" href="styles.css" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./styles.css");
    }

    #[test]
    fn bare_link_href_reversed_attrs_normalized_to_relative() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link href="styles.css" rel="stylesheet" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./styles.css");
    }

    #[test]
    fn bare_modulepreload_link_href_normalized_to_relative() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="modulepreload" href="vendor.js" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./vendor.js");
    }

    #[test]
    fn root_absolute_script_src_unchanged() {
        let info = parse_html_to_module(FileId(0), r#"<script src="/src/main.ts"></script>"#, 0);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "/src/main.ts");
    }

    #[test]
    fn skips_preload_link() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="preload" href="./src/font.woff2" as="font" />"#,
            0,
        );
        assert!(info.imports.is_empty());
    }

    #[test]
    fn skips_icon_link() {
        let info =
            parse_html_to_module(FileId(0), r#"<link rel="icon" href="./favicon.ico" />"#, 0);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn skips_remote_stylesheet() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<link rel="stylesheet" href="https://fonts.googleapis.com/css" />"#,
            0,
        );
        assert!(info.imports.is_empty());
    }

    #[test]
    fn skips_commented_out_script() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<!-- <script src="./old.js"></script> -->
            <script src="./new.js"></script>"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./new.js");
    }

    #[test]
    fn skips_commented_out_link() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<!-- <link rel="stylesheet" href="./old.css" /> -->
            <link rel="stylesheet" href="./new.css" />"#,
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./new.css");
    }

    #[test]
    fn handles_multiline_script_tag() {
        let info = parse_html_to_module(
            FileId(0),
            "<script\n  type=\"module\"\n  src=\"./src/entry.js\"\n></script>",
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/entry.js");
    }

    #[test]
    fn handles_multiline_link_tag() {
        let info = parse_html_to_module(
            FileId(0),
            "<link\n  rel=\"stylesheet\"\n  href=\"./src/global.css\"\n/>",
            0,
        );
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/global.css");
    }

    #[test]
    fn full_vite_html() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<!doctype html>
<html>
  <head>
    <link rel="stylesheet" href="./src/global.css" />
    <link rel="icon" href="/favicon.ico" />
  </head>
  <body>
    <div id="app"></div>
    <script type="module" src="./src/entry.js"></script>
  </body>
</html>"#,
            0,
        );
        assert_eq!(info.imports.len(), 2);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert!(sources.contains(&"./src/global.css"));
        assert!(sources.contains(&"./src/entry.js"));
    }

    #[test]
    fn empty_html() {
        let info = parse_html_to_module(FileId(0), "", 0);
        assert!(info.imports.is_empty());
    }

    #[test]
    fn single_quoted_attributes() {
        let info = parse_html_to_module(FileId(0), r"<script src='./src/entry.js'></script>", 0);
        assert_eq!(info.imports.len(), 1);
        assert_eq!(info.imports[0].source, "./src/entry.js");
    }

    #[test]
    fn all_imports_are_side_effect() {
        let info = parse_html_to_module(
            FileId(0),
            r#"<script src="./entry.js"></script>
            <link rel="stylesheet" href="./style.css" />"#,
            0,
        );
        for imp in &info.imports {
            assert!(matches!(imp.imported_name(), ImportedName::SideEffect));
            assert!(imp.local_name().is_empty());
            assert!(!imp.is_type_only);
        }
    }

    #[test]
    fn angular_template_extracts_member_refs() {
        let info = parse_html_to_module(
            FileId(0),
            "<h1>{{ title() }}</h1>\n\
             <p [class.highlighted]=\"isHighlighted\">{{ greeting() }}</p>\n\
             <button (click)=\"onButtonClick()\">Toggle</button>",
            0,
        );
        let fact_names: rustc_hash::FxHashSet<&str> = info
            .semantic_facts
            .iter()
            .filter_map(|fact| {
                if let SemanticFact::AngularTemplateMemberAccess(access) = fact {
                    Some(access.member.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert!(fact_names.contains("title"), "should contain 'title'");
        assert!(
            fact_names.contains("isHighlighted"),
            "should contain 'isHighlighted'"
        );
        assert!(fact_names.contains("greeting"), "should contain 'greeting'");
        assert!(
            fact_names.contains("onButtonClick"),
            "should contain 'onButtonClick'"
        );
        assert!(
            info.member_accesses.is_empty(),
            "Angular template refs should emit typed facts instead of member accesses: {:?}",
            info.member_accesses
        );
    }

    #[test]
    fn plain_html_no_angular_refs() {
        let info = parse_html_to_module(
            FileId(0),
            "<!doctype html><html><body><h1>Hello</h1></body></html>",
            0,
        );
        assert!(info.member_accesses.is_empty());
    }

    fn runtime_stylesheet_urls_of(source: &str) -> Vec<String> {
        parse_html_to_module(FileId(0), source, 0)
            .runtime_stylesheet_urls()
            .to_vec()
    }

    #[test]
    fn root_absolute_stylesheet_links_are_runtime_urls() {
        let urls = runtime_stylesheet_urls_of(
            r#"<link rel="stylesheet" href="/custom.css" />
               <link href="/theme/dark.css?v=2" rel="STYLESHEET" />
               <link rel="stylesheet" href="/custom.css" />"#,
        );
        assert_eq!(urls, ["/custom.css", "/theme/dark.css?v=2"]);
    }

    #[test]
    fn relative_stylesheet_links_are_not_runtime_urls() {
        let urls = runtime_stylesheet_urls_of(
            r#"<link rel="stylesheet" href="./a.css" />
               <link rel="stylesheet" href="b.css" />
               <link rel="stylesheet" href="../c.css" />"#,
        );
        assert!(urls.is_empty(), "{urls:?}");
    }

    #[test]
    fn script_and_modulepreload_urls_are_not_runtime_urls() {
        let urls = runtime_stylesheet_urls_of(
            r#"<script type="module" src="/entry.js"></script>
               <link rel="modulepreload" href="/chunk.js" />
               <link rel="stylesheet" href="/chunk.js" />
               <link rel="stylesheet" href="/entry.js" />"#,
        );
        assert!(urls.is_empty(), "{urls:?}");
    }

    #[test]
    fn a_url_that_an_inline_module_script_imports_is_not_a_runtime_url() {
        let urls = runtime_stylesheet_urls_of(
            r#"<link rel="stylesheet" href="/shared.css" />
               <link rel="stylesheet" href="/only-linked.css" />
               <script type="module">import "/shared.css";</script>"#,
        );
        assert_eq!(urls, ["/only-linked.css"]);
    }

    #[test]
    fn html_has_local_references_detects_local_assets_and_inline_imports() {
        for source in [
            r#"<script type="module" src="./app.js"></script>"#,
            r#"<script src="./classic.js"></script>"#,
            r#"<link rel="stylesheet" href="./style.css">"#,
            r#"<link rel="modulepreload" href="./chunk.js">"#,
            r#"<script type="module">import './app.js';</script>"#,
            r"<script>import('./lazy.js');</script>",
            r"<script>new Worker('./worker.js');</script>",
        ] {
            assert!(
                html_has_local_references(source),
                "expected local reference in: {source}"
            );
        }

        for source in [
            "<div>{{ user.name }}</div>",
            r#"<script src="https://cdn.example.com/lib.js"></script>"#,
            r#"<link rel="stylesheet" href="https://cdn.example.com/app.css">"#,
            r#"<script src="{{rootURL}}app.js"></script>"#,
            r#"<!-- <script type="module" src="./dead.js"></script> -->"#,
            r#"<script>const html = '<script src="./fake.js"></' + 'script>';</script>"#,
            r#"<script type="module">import 'https://cdn.example.com/pkg.js';</script>"#,
        ] {
            assert!(
                !html_has_local_references(source),
                "did not expect local reference in: {source}"
            );
        }
    }

    #[test]
    fn skips_prefixed_attributes_and_non_executable_script_types() {
        // Prefixed attribute names, non-executable script types, and custom
        // elements sharing a tag prefix must not create edges or seed entries.
        for source in [
            r#"<script data-src="./unused.js"></script>"#,
            r#"<script x-src="./unused.js"></script>"#,
            r#"<script data-note="src='./unused.js'"></script>"#,
            r#"<script type="application/json" src="./data.js"></script>"#,
            r#"<script src="./data.js" type="application/json"></script>"#,
            r#"<script type="importmap" src="./map.json"></script>"#,
            r#"<script type="speculationrules" src="./rules.json"></script>"#,
            r#"<script type="text/template" src="./tpl.js"></script>"#,
            r#"<script type="application/ld+json" src="./ld.js"></script>"#,
            r#"<script type="; charset=utf-8" src="./bad.js"></script>"#,
            r#"<script type="application/json" type="module" src="./bad.js"></script>"#,
            r#"<script-loader src="./unused.js"></script-loader>"#,
            r#"<link rel="stylesheet" data-href="./unused.css">"#,
            r#"<link data-href="./unused.css" rel="stylesheet">"#,
            r#"<link data-rel="stylesheet" href="./unused.css">"#,
            r#"<link href="./unused.css" data-rel="stylesheet">"#,
            r#"<link-preview rel="stylesheet" href="./unused.css">"#,
        ] {
            let info = parse_html_to_module(FileId(0), source, 0);
            assert!(
                info.imports.is_empty(),
                "expected no imports for {source}, got {:?}",
                info.imports
            );
            assert!(
                !html_has_local_references(source),
                "expected no local references for {source}"
            );
        }

        // Positive controls: executable script types and valid link attributes
        // across quoting styles, case, MIME parameters, and whitespace around `=`.
        for source in [
            r#"<script src="./app.js"></script>"#,
            r#"<script type="module" src="./app.js"></script>"#,
            r#"<script type="MODULE" src="./app.js"></script>"#,
            r#"<script type="text/javascript" src="./app.js"></script>"#,
            r#"<script type="TEXT/JAVASCRIPT; charset=utf-8" src="./app.js"></script>"#,
            r#"<script type="application/javascript" src="./app.js"></script>"#,
            r#"<script type="application/ecmascript" src="./app.js"></script>"#,
            r#"<script type="" src="./app.js"></script>"#,
            r#"<script type="   " src="./app.js"></script>"#,
            r#"<script type src="./app.js"></script>"#,
            r#"<script data-type="application/json" src="./app.js"></script>"#,
            r#"<script data-src="./unused.js" src="./app.js"></script>"#,
            r#"<script type="module" type="application/json" src="./app.js"></script>"#,
            r"<script type = 'module' src = './app.js'></script>",
            r"<script type=module src=./app.js></script>",
        ] {
            let info = parse_html_to_module(FileId(0), source, 0);
            let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
            assert_eq!(sources, vec!["./app.js"], "for {source}");
            assert!(
                html_has_local_references(source),
                "expected local references for {source}"
            );
        }

        for source in [
            r"<link rel = 'stylesheet' href = './style.css' />",
            r"<link rel=stylesheet href=./style.css />",
            r#"<link rel="alternate stylesheet" href="./style.css">"#,
            r#"<link rel="stylesheet" data-href="./unused.css" href="./style.css">"#,
        ] {
            let info = parse_html_to_module(FileId(0), source, 0);
            let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
            assert_eq!(sources, vec!["./style.css"], "for {source}");
            assert!(
                html_has_local_references(source),
                "expected local references for {source}"
            );
        }
    }

    #[test]
    fn inline_script_ignores_prefixed_src_and_type_attributes() {
        let with_data_src =
            r#"<script data-src="./unused.js" type="module">import './real.js';</script>"#;
        let info = parse_html_to_module(FileId(0), with_data_src, 0);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["./real.js"]);
        assert!(has_inline_script(with_data_src));

        let with_data_type =
            r#"<script data-type="application/json" type="module">import './real.js';</script>"#;
        let info = parse_html_to_module(FileId(0), with_data_type, 0);
        let sources: Vec<&str> = info.imports.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, vec!["./real.js"]);
        assert!(has_inline_script(with_data_type));

        let with_charset =
            r#"<script type="text/javascript; charset=utf-8">import('./lazy.js');</script>"#;
        let info = parse_html_to_module(FileId(0), with_charset, 0);
        assert!(
            info.dynamic_imports
                .iter()
                .any(|imp| imp.source == "./lazy.js")
        );
        assert!(has_inline_script(with_charset));
    }

    #[test]
    fn unclosed_template_quasi_and_utf8_unquoted_spans() {
        assert!(collect_asset_ref_spans("<script src=./").is_empty());
        assert!(
            collect_asset_ref_spans(r#"<script src="./ghost.js" type="application/"#).is_empty()
        );
        assert!(collect_asset_ref_spans(r#"<link href="./ghost.css" rel=stylesheet"#).is_empty());
        assert!(collect_asset_ref_spans("<script\u{00a0}src=\"./ghost.js\"></script>").is_empty());

        let refs = collect_asset_ref_spans(r#"<script src="./app.js" nonce=""#);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].value, "./app.js");

        let utf8 = "<script src=./café.js></script>";
        let refs = collect_asset_ref_spans(utf8);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].value, "./café.js");
        assert_eq!(&utf8[refs[0].quoted.clone()], "./café.js");
    }
}
