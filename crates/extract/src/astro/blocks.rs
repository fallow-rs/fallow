//! The `<script>` and `<style>` blocks of an Astro file.
//!
//! One forward pass finds the blocks and the comments together. A block body is
//! raw text, so a tag or a comment marker in a script string or a style comment
//! is not markup. A tag in a comment is not markup either.

use std::ops::Range;
use std::sync::LazyLock;

use crate::template_expression_scan::{merge_ranges, pos_in_ranges};

/// The start of a tag that the pass must know. `<template>`, `<svg>` and
/// `<noscript>` keep the blocks inside them in the page.
static TAG_PREFIX_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r"(?i)<(?:(?P<script>script)|(?P<style>style)|(?P<template>template)|(?P<svg>svg)|(?P<noscript>noscript))\b",
    )
});

/// A closing tag of `TAG_PREFIX_RE`, or the start of an HTML comment or of an
/// expression that starts with a comment (`{/* ... */}`).
static MARKER_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r"(?i)</(?:(?P<script>script)|(?P<style>style)|(?P<template>template)|(?P<svg>svg)|(?P<noscript>noscript))\s*>|(?P<html><!--)|(?P<expression>\{\s*/\*)",
    )
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tag {
    Script,
    Style,
    Template,
    Svg,
    Noscript,
}

impl Tag {
    const ALL: [(&'static str, Self); 5] = [
        ("script", Self::Script),
        ("style", Self::Style),
        ("template", Self::Template),
        ("svg", Self::Svg),
        ("noscript", Self::Noscript),
    ];

    fn of(captures: &regex::Captures<'_>) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find_map(|(name, tag)| captures.name(name).map(|_| tag))
    }

    fn has_raw_body(self) -> bool {
        matches!(self, Self::Script | Self::Style)
    }
}

pub(super) struct Block {
    pub tag: Tag,
    pub start: usize,
    pub attrs: Range<usize>,
    pub body: Range<usize>,
    pub end: usize,
    /// The block is inside a `<template>`, `<svg>` or `<noscript>`. Astro
    /// ships it in the page and does not bundle it.
    pub stays_in_page: bool,
    self_closing: bool,
}

impl Block {
    /// The end of the opening tag.
    pub fn open_end(&self) -> usize {
        self.body.start
    }
}

/// The blocks and the HTML comments of one Astro template, in source order.
pub(super) struct Markup {
    blocks: Vec<Block>,
    comments: Vec<(usize, usize)>,
}

impl Markup {
    pub fn scan(source: &str) -> Self {
        let mut scanner = Scanner::new(source);
        let mut openings = openings(source).into_iter().peekable();
        loop {
            while openings.next_if(|tag| tag.start < scanner.cursor).is_some() {}
            let marker = scanner.next_marker();
            let opening =
                openings.next_if(|tag| marker.as_ref().is_none_or(|(at, _)| tag.start < at.start));
            match (opening, marker) {
                (Some(block), _) => scanner.open(block),
                (None, Some((at, kind))) => scanner.mark(&at, kind),
                (None, None) => break,
            }
        }
        scanner.finish()
    }

    pub fn blocks(&self, tag: Tag) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(move |block| block.tag == tag)
    }

    pub fn all_blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// The disjoint, ascending ranges that hold no template markup: each whole
    /// block with its opening tag, and each HTML comment.
    pub fn masked_ranges(&self) -> Vec<(usize, usize)> {
        merge_ranges(
            self.blocks
                .iter()
                .map(|block| (block.start, block.end))
                .chain(self.comments.iter().copied())
                .collect(),
        )
    }
}

/// The state of the forward pass of [`Markup::scan`].
struct Scanner<'s> {
    source: &'s str,
    markers: Vec<(Range<usize>, Marker)>,
    /// The number of markers before `cursor`.
    markers_seen: usize,
    cursor: usize,
    ends: CommentEnds,
    /// After one search without a result, no later search for the same closing
    /// tag can succeed, so the total work stays linear.
    unclosed: Vec<Tag>,
    hosts: Vec<(Tag, usize)>,
    in_page: Vec<(usize, usize)>,
    blocks: Vec<Block>,
    comments: Vec<(usize, usize)>,
}

impl<'s> Scanner<'s> {
    fn new(source: &'s str) -> Self {
        Self {
            source,
            markers: MARKER_RE
                .captures_iter(source)
                .filter_map(|captures| Some((captures.get(0)?.range(), marker_kind(&captures))))
                .collect(),
            markers_seen: 0,
            cursor: 0,
            ends: CommentEnds::default(),
            unclosed: Vec::new(),
            hosts: Vec::new(),
            in_page: Vec::new(),
            blocks: Vec::new(),
            comments: Vec::new(),
        }
    }

    /// The index of the first marker at or after `position`.
    fn marker_index(&self, position: usize) -> usize {
        self.markers_seen
            + self.markers[self.markers_seen..].partition_point(|(at, _)| at.start < position)
    }

    fn next_marker(&mut self) -> Option<(Range<usize>, Marker)> {
        self.markers_seen = self.marker_index(self.cursor);
        self.markers.get(self.markers_seen).cloned()
    }

    fn open(&mut self, block: Block) {
        self.cursor = block.end;
        match (block.tag.has_raw_body(), block.self_closing) {
            (true, true) => self.blocks.push(block),
            (true, false) => self.open_raw(block),
            (false, true) => {}
            (false, false) => self.hosts.push((block.tag, block.start)),
        }
    }

    /// Read the raw body of `block` up to its closing tag.
    fn open_raw(&mut self, mut block: Block) {
        if self.unclosed.contains(&block.tag) {
            return;
        }
        let close = self.markers[self.marker_index(block.end)..]
            .iter()
            .find(|(_, kind)| *kind == Marker::Close(block.tag));
        let Some((close, _)) = close else {
            self.unclosed.push(block.tag);
            return;
        };
        block.body.end = close.start;
        block.end = close.end;
        self.cursor = close.end;
        self.blocks.push(block);
    }

    fn mark(&mut self, at: &Range<usize>, kind: Marker) {
        self.cursor = at.end;
        match kind {
            Marker::Close(tag) => self.close_host(tag, at.end),
            Marker::HtmlComment => {
                if let Some(end) = self.ends.html(self.source, at.end) {
                    self.comments.push((at.start, end));
                    self.cursor = end;
                }
            }
            Marker::ExpressionComment => {
                if let Some(end) = self.ends.expression(self.source, at.end) {
                    self.cursor = end;
                }
            }
        }
    }

    fn close_host(&mut self, tag: Tag, end: usize) {
        if let Some(open) = self.hosts.iter().rposition(|(host, _)| *host == tag) {
            self.in_page.push((self.hosts[open].1, end));
            self.hosts.truncate(open);
        }
    }

    fn finish(mut self) -> Markup {
        let in_page = merge_ranges(self.in_page);
        for block in &mut self.blocks {
            block.stays_in_page = pos_in_ranges(&in_page, block.start);
        }
        Markup {
            blocks: self.blocks,
            comments: self.comments,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Close(Tag),
    HtmlComment,
    ExpressionComment,
}

fn marker_kind(captures: &regex::Captures<'_>) -> Marker {
    match Tag::of(captures) {
        Some(tag) => Marker::Close(tag),
        None if captures.name("html").is_some() => Marker::HtmlComment,
        None => Marker::ExpressionComment,
    }
}

/// Finds the end of a comment. After one search without a result, no later
/// search for the same end can succeed, so the total work stays linear.
#[derive(Default)]
struct CommentEnds {
    no_html: bool,
    no_expression: bool,
}

impl CommentEnds {
    fn html(&mut self, source: &str, from: usize) -> Option<usize> {
        Self::find(source, from, "-->", &mut self.no_html)
    }

    fn expression(&mut self, source: &str, from: usize) -> Option<usize> {
        Self::find(source, from, "*/", &mut self.no_expression)
    }

    fn find(source: &str, from: usize, end: &str, exhausted: &mut bool) -> Option<usize> {
        if *exhausted {
            return None;
        }
        let found = source[from..].find(end).map(|at| from + at + end.len());
        *exhausted = found.is_none();
        found
    }
}

#[derive(Clone, Copy)]
enum CloseKind {
    Plain,
    Slash { value_eq: Option<usize> },
}

#[derive(Clone, Copy)]
struct OpenEnd {
    end: usize,
    kind: CloseKind,
}

fn is_tag_name_boundary(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>')
}

/// Return the byte index of an `=` that binds the `/` at `slash_pos` into an
/// unquoted attribute value (`attr=val/`, `attr= val/`, or `attr= /`).
/// Stopping at `>` keeps the total work across all `/>` sites O(n).
fn unquoted_value_eq_before_slash(bytes: &[u8], slash_pos: usize) -> Option<usize> {
    let mut idx = slash_pos;
    if idx == 0 {
        return None;
    }
    let prev = bytes[idx - 1];
    if matches!(prev, b'"' | b'\'' | b'}' | b'>') {
        return None;
    }
    if !prev.is_ascii_whitespace() {
        while idx > 0 {
            let byte = bytes[idx - 1];
            if byte == b'=' {
                return Some(idx - 1);
            }
            if byte.is_ascii_whitespace() || matches!(byte, b'"' | b'\'' | b'}' | b'>') {
                break;
            }
            idx -= 1;
        }
        if idx == 0 || !bytes[idx - 1].is_ascii_whitespace() {
            return None;
        }
    }
    while idx > 0 && bytes[idx - 1].is_ascii_whitespace() {
        idx -= 1;
    }
    if idx > 0 && bytes[idx - 1] == b'=' {
        Some(idx - 1)
    } else {
        None
    }
}

/// Resolve quoted opening tags backwards so failed candidates never rescan a suffix.
///
/// A `>` inside a quoted value or a `{ ... }` attribute expression does not end
/// the tag. Astro allows `define:vars={{ f: () => 1 }}`, so each `{` takes the
/// tag end that follows its matching `}`. The brace stack keeps the scan linear.
fn openings(source: &str) -> Vec<Block> {
    let bytes = source.as_bytes();
    let mut tags: Vec<_> = TAG_PREFIX_RE
        .captures_iter(source)
        .filter_map(|captures| Some((captures.get(0)?.range(), Tag::of(&captures)?)))
        .filter(|(at, _)| {
            at.end < bytes.len()
                && !bytes[at.start + 1].is_ascii_uppercase()
                && is_tag_name_boundary(bytes[at.end])
        })
        .map(|(at, tag)| Block {
            tag,
            start: at.start,
            attrs: at.end..at.end,
            body: at.end..at.end,
            end: 0,
            stays_in_page: false,
            self_closing: false,
        })
        .collect();
    if tags.is_empty() {
        return tags;
    }
    let mut pending = tags.len();
    let mut end: Option<OpenEnd> = None;
    let mut after_single: Option<OpenEnd> = None;
    let mut after_double: Option<OpenEnd> = None;
    let mut after_braces: Vec<Option<OpenEnd>> = Vec::new();
    for (pos, byte) in bytes.iter().copied().enumerate().rev() {
        let after = end;
        end = match byte {
            b'>' => {
                let kind = if pos > 0 && bytes[pos - 1] == b'/' {
                    CloseKind::Slash {
                        value_eq: unquoted_value_eq_before_slash(bytes, pos - 1),
                    }
                } else {
                    CloseKind::Plain
                };
                Some(OpenEnd { end: pos + 1, kind })
            }
            b'\'' => {
                let paired = after_single;
                after_single = after;
                paired
            }
            b'"' => {
                let paired = after_double;
                after_double = after;
                paired
            }
            b'}' => {
                after_braces.push(after);
                after
            }
            b'{' => after_braces.pop().unwrap_or(after),
            _ => end,
        };
        if pending > 0 && tags[pending - 1].attrs.start == pos {
            pending -= 1;
            if let Some(open_end) = end {
                let attrs_start = tags[pending].attrs.start;
                let self_closing = match open_end.kind {
                    CloseKind::Plain => false,
                    CloseKind::Slash { value_eq } => {
                        open_end.end >= attrs_start + 2
                            && value_eq.is_none_or(|eq| eq < attrs_start)
                    }
                };
                let attrs_end = if self_closing {
                    open_end.end - 2
                } else {
                    open_end.end - 1
                };
                tags[pending].attrs.end = attrs_end;
                tags[pending].body = open_end.end..open_end.end;
                tags[pending].end = open_end.end;
                tags[pending].self_closing = self_closing;
            }
        }
    }
    tags.retain(|tag| tag.end != 0);
    tags
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::{Block, Markup, Tag};

    fn scan(source: &str, tag: Tag) -> Vec<Block> {
        Markup::scan(source)
            .blocks
            .into_iter()
            .filter(|block| block.tag == tag)
            .collect()
    }

    #[test]
    fn only_real_markup_gives_a_block_or_a_comment() {
        let source = concat!(
            "<!-- <style> --><style>a</style>",
            "{/* <style> */}<style>b</style>",
            "<script>const s = '<style><!--</svg>';</script><style>/* <script> */</style>",
            "<svg><g><style>in svg</style></g></svg><style>c</style>",
            "<svg/><template><script>in template</script></template>",
            "<svg><style>unclosed host</style><!-- open",
        );
        let markup = Markup::scan(source);
        let blocks: Vec<(&str, bool)> = markup
            .all_blocks()
            .iter()
            .map(|block| (&source[block.body.clone()], block.stays_in_page))
            .collect();
        assert_eq!(
            blocks,
            [
                ("a", false),
                ("b", false),
                ("const s = '<style><!--</svg>';", false),
                ("/* <script> */", false),
                ("in svg", true),
                ("c", false),
                ("in template", true),
                ("unclosed host", false),
            ]
        );
        assert_eq!(markup.comments, [(0, "<!-- <style> -->".len())]);
    }

    #[test]
    fn self_closing_script_and_style_tags_do_not_consume_later_closing_tags() {
        let source = concat!(
            r#"<script is:inline src="/init.js" />"#,
            "\n<main>{label}</main>\n",
            "<script>import './boot';</script>\n",
            "<style is:inline />\n",
            "<style>.box { color: red; }</style>",
        );

        let scripts = scan(source, Tag::Script);
        assert_eq!(scripts.len(), 2);
        assert_eq!(
            &source[scripts[0].start..scripts[0].end],
            r#"<script is:inline src="/init.js" />"#
        );
        assert_eq!(
            &source[scripts[0].attrs.clone()],
            r#" is:inline src="/init.js" "#
        );
        assert!(source[scripts[0].body.clone()].is_empty());
        assert_eq!(&source[scripts[1].body.clone()], "import './boot';");

        let styles = scan(source, Tag::Style);
        assert_eq!(styles.len(), 2);
        assert!(source[styles[0].body.clone()].is_empty());
        assert_eq!(&source[styles[1].body.clone()], ".box { color: red; }");
    }

    #[test]
    fn self_closing_forms_vs_slashes_in_attribute_values() {
        let source = concat!(
            "<script/>",
            r#"<script src="./a.ts"/>"#,
            "<script define:vars={{ x }}/>",
            "<script is:inline/>",
            "<script data-path=assets />",
            r#"<script data-dir="/dir/">const a = 1;</script>"#,
            "<script data-url=https://example.com/>const b = 2;</script>",
            "<script data-path= assets/>const c = 3;</script>",
            "<script data-path= />const d = 4;</script>",
        );

        let blocks = scan(source, Tag::Script);
        assert_eq!(blocks.len(), 9);
        assert_eq!(&source[blocks[0].attrs.clone()], "");
        assert!(source[blocks[0].body.clone()].is_empty());
        assert_eq!(&source[blocks[1].attrs.clone()], r#" src="./a.ts""#);
        assert!(source[blocks[1].body.clone()].is_empty());
        assert_eq!(&source[blocks[2].attrs.clone()], " define:vars={{ x }}");
        assert!(source[blocks[2].body.clone()].is_empty());
        assert_eq!(&source[blocks[3].attrs.clone()], " is:inline");
        assert!(source[blocks[3].body.clone()].is_empty());
        assert_eq!(&source[blocks[4].attrs.clone()], " data-path=assets ");
        assert!(source[blocks[4].body.clone()].is_empty());
        assert_eq!(&source[blocks[5].body.clone()], "const a = 1;");
        assert_eq!(&source[blocks[6].body.clone()], "const b = 2;");
        assert_eq!(&source[blocks[7].body.clone()], "const c = 3;");
        assert_eq!(&source[blocks[8].body.clone()], "const d = 4;");
    }

    #[test]
    fn greater_than_inside_attribute_expressions_does_not_end_the_tag() {
        let source = concat!(
            "<script is:inline define:vars={{ f: () => 1 }} />\n",
            "<p>{label}</p>\n",
            "<script define:vars={{ big: count > 1, nested: { a: '>' } }}>const a = 1;</script>\n",
            "<script>const b = 2;</script>",
        );

        let blocks = scan(source, Tag::Script);
        assert_eq!(blocks.len(), 3);
        assert_eq!(
            &source[blocks[0].attrs.clone()],
            " is:inline define:vars={{ f: () => 1 }} "
        );
        assert!(source[blocks[0].body.clone()].is_empty());
        assert_eq!(
            &source[blocks[1].attrs.clone()],
            " define:vars={{ big: count > 1, nested: { a: '>' } }}"
        );
        assert_eq!(&source[blocks[1].body.clone()], "const a = 1;");
        assert_eq!(&source[blocks[2].body.clone()], "const b = 2;");
    }

    #[test]
    fn component_and_custom_element_tags_are_not_scanned_as_native_blocks() {
        let source = concat!(
            "<script.Card />\n",
            "<style.Card />\n",
            "<Script src=\"./c.js\" />\n",
            "<Style />\n",
            "<script-widget />\n",
            "<style-widget />\n",
        );

        assert!(scan(source, Tag::Script).is_empty());
        assert!(scan(source, Tag::Style).is_empty());
    }

    #[test]
    fn leading_whitespace_before_compact_self_closing_tags_does_not_underflow() {
        let compact = "\n<script/>";
        let blocks = scan(compact, Tag::Script);
        assert_eq!(blocks.len(), 1);
        assert_eq!(&compact[blocks[0].start..blocks[0].end], "<script/>");
        assert!(compact[blocks[0].attrs.clone()].is_empty());
        assert!(compact[blocks[0].body.clone()].is_empty());

        let with_other_tag = "\n<br/>\n<script>const x = 1;</script>";
        let blocks = scan(with_other_tag, Tag::Script);
        assert_eq!(blocks.len(), 1);
        assert_eq!(&with_other_tag[blocks[0].body.clone()], "const x = 1;");
    }

    #[test]
    fn repeated_script_prefixes_before_self_closing_suffix_stay_fast() {
        use std::time::{Duration, Instant};

        let repeated = "<script/".repeat(20_000);
        let source = format!("<script>const s = \"{repeated}a/>\";</script>");
        let start = Instant::now();
        let blocks = scan(&source, Tag::Script);
        assert_eq!(blocks.len(), 1);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "repeated script prefixes exceeded extraction budget"
        );
    }
}
