//! Linear-time scan of `<script>` and `<style>` blocks in Vue and Svelte files.
//!
//! Outside Svelte `{@html ...}` template tags, the scan gives the same blocks
//! as these leftmost-first regexes:
//!
//! ```text
//! (?is)<script\b(?P<attrs>(?:[^>"'{]|"[^"]*"|'[^']*'|BRACE|\{)*)>(?P<body>[\s\S]*?)</script>
//! (?is)<style\b(?P<attrs>(?:[^>"']|"[^"]*"|'[^']*')*)>(?P<body>[\s\S]*?)</style>
//! ```
//!
//! `BRACE` is a brace expression up to 3 levels deep. Its quoted values (with
//! `"`, `'` or a backtick) can hold `>` (#4828). The innermost level is
//! `\{[^{}]*\}`.
//!
//! A `<script>` or `<style>` opening inside a closed Svelte `{@html ...}`
//! expression (such as JSON-LD structured data in `<svelte:head>`) is skipped
//! when the tag body parses as a single expression without diagnostics.
//!
//! A regex search keeps a thread alive for each tag start whose quoted value
//! is not closed. Each search then reads far past the block that it reports,
//! and the next search reads that text again. On a file with many unclosed
//! quotes, the cost is quadratic. This scan stores each attribute position
//! that cannot reach a usable `>`, so it reads each position a bounded number
//! of times.

use std::ops::Range;
use std::sync::LazyLock;

use oxc_ast::ast::{Expression, Statement};
use oxc_span::SourceType;

static SCRIPT_OPEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)<script\b"));
static SCRIPT_CLOSE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)</script>"));
static STYLE_OPEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)<style\b"));
static STYLE_CLOSE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?i)</style>"));
static HTML_TAG_OPEN_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"\{\s*@html\b"));

#[derive(Clone, Copy)]
struct BlockSpec {
    open: &'static LazyLock<regex::Regex>,
    close: &'static LazyLock<regex::Regex>,
    braces: bool,
}

const SCRIPT_SPEC: BlockSpec = BlockSpec {
    open: &SCRIPT_OPEN_RE,
    close: &SCRIPT_CLOSE_RE,
    braces: true,
};

const STYLE_SPEC: BlockSpec = BlockSpec {
    open: &STYLE_OPEN_RE,
    close: &STYLE_CLOSE_RE,
    braces: false,
};

/// Deepest brace level that a script attribute expression can have.
const MAX_BRACE_DEPTH: u8 = 3;

/// Memo value for a frame position that has no result yet.
const UNKNOWN: usize = 0;
/// Memo value for a frame position whose brace does not close.
const UNCLOSED: usize = usize::MAX;

/// One `<script>` or `<style>` block. All ranges are byte ranges in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SfcBlock {
    /// Byte range of the whole block, from `<` of the opening tag to the end
    /// of the closing tag.
    pub span: Range<usize>,
    /// Byte range of the opening-tag attributes, without the final `>`.
    pub attrs: Range<usize>,
    /// Byte range of the block body.
    pub body: Range<usize>,
}

/// All `<script>` blocks of `source`, in source order.
pub fn script_blocks(source: &str) -> Vec<SfcBlock> {
    scan(source, SCRIPT_SPEC, STYLE_SPEC)
}

/// All `<style>` blocks of `source`, in source order.
pub fn style_blocks(source: &str) -> Vec<SfcBlock> {
    scan(source, STYLE_SPEC, SCRIPT_SPEC)
}

fn scan(source: &str, spec: BlockSpec, other: BlockSpec) -> Vec<SfcBlock> {
    let html_tags = HtmlTags::new(source, other);
    scan_blocks(source, spec, html_tags, &[])
}

fn scan_blocks(
    source: &str,
    spec: BlockSpec,
    mut html_tags: HtmlTags<'_>,
    skip_ranges: &[(usize, usize)],
) -> Vec<SfcBlock> {
    let closes: Vec<Range<usize>> = spec.close.find_iter(source).map(|m| m.range()).collect();
    let Some(last_close) = closes.last() else {
        return Vec::new();
    };
    let mut attrs = AttrScan::new(source.as_bytes(), last_close.start, spec.braces);
    let mut blocks = Vec::new();
    let mut cursor = 0;
    let mut skip_index = 0;
    for opening in spec.open.find_iter(source) {
        let start = opening.start();
        if start < cursor {
            continue;
        }
        while skip_ranges
            .get(skip_index)
            .is_some_and(|&(_, end)| end <= start)
        {
            skip_index += 1;
        }
        if skip_ranges
            .get(skip_index)
            .is_some_and(|&(range_start, _)| range_start <= start)
            || html_tags.hides(start)
        {
            continue;
        }
        let Some(gt) = attrs.end_from(opening.end()) else {
            continue;
        };
        let index = closes.partition_point(|range| range.start <= gt);
        let Some(closing) = closes.get(index) else {
            continue;
        };
        blocks.push(SfcBlock {
            span: start..closing.end,
            attrs: opening.end()..gt,
            body: gt + 1..closing.start,
        });
        cursor = closing.end;
        html_tags.skip_before(cursor);
    }
    blocks
}

/// Drops each `(start, _)` pair in sorted `starts` that falls inside one of the
/// sorted, disjoint `ranges`, in linear time.
fn drop_in_ranges(starts: &mut Vec<(usize, usize)>, ranges: &[(usize, usize)]) {
    let mut range_index = 0;
    starts.retain(|&(start, _)| {
        while ranges
            .get(range_index)
            .is_some_and(|&(_, end)| end <= start)
        {
            range_index += 1;
        }
        ranges
            .get(range_index)
            .is_none_or(|&(range_start, _)| range_start > start)
    });
}

/// Tracks Svelte `{@html ...}` template tags whose expression text can contain
/// `<script>` or `<style>` strings that must not open SFC blocks.
struct HtmlTags<'a> {
    source: &'a str,
    /// `(brace_start, expr_start)` byte offsets for candidate `{@html` starts
    /// outside comments and blocks of the other kind.
    starts: Vec<(usize, usize)>,
    next: usize,
    scanned_until: usize,
    hidden: Option<Range<usize>>,
}

impl<'a> HtmlTags<'a> {
    fn new(source: &'a str, other: BlockSpec) -> Self {
        let mut starts: Vec<(usize, usize)> = HTML_TAG_OPEN_RE
            .find_iter(source)
            .map(|m| (m.start(), m.end()))
            .collect();
        if starts.is_empty() {
            return Self::empty(source);
        }

        let comment_ranges: Vec<(usize, usize)> = crate::sfc::HTML_COMMENT_RE
            .find_iter(source)
            .map(|m| (m.start(), m.end()))
            .collect();
        drop_in_ranges(&mut starts, &comment_ranges);
        if starts.is_empty() {
            return Self::empty(source);
        }

        let other_tags = Self::from_starts(source, starts.clone());
        let other_ranges: Vec<(usize, usize)> =
            scan_blocks(source, other, other_tags, &comment_ranges)
                .into_iter()
                .map(|block| (block.span.start, block.span.end))
                .collect();
        drop_in_ranges(&mut starts, &other_ranges);
        Self::from_starts(source, starts)
    }

    const fn empty(source: &'a str) -> Self {
        Self::from_starts(source, Vec::new())
    }

    const fn from_starts(source: &'a str, starts: Vec<(usize, usize)>) -> Self {
        Self {
            source,
            starts,
            next: 0,
            scanned_until: 0,
            hidden: None,
        }
    }

    fn skip_before(&mut self, offset: usize) {
        self.scanned_until = self.scanned_until.max(offset);
        while self
            .starts
            .get(self.next)
            .is_some_and(|&(start, _)| start < offset)
        {
            self.next += 1;
        }
    }

    fn hides(&mut self, opening_start: usize) -> bool {
        if self
            .hidden
            .as_ref()
            .is_some_and(|range| range.contains(&opening_start))
        {
            return true;
        }

        while let Some(&(brace_start, expr_start)) = self.starts.get(self.next) {
            if brace_start >= opening_start {
                break;
            }
            self.next += 1;
            if brace_start < self.scanned_until {
                continue;
            }
            let Some(end) = HtmlTagScanner::new(self.source.as_bytes(), expr_start).scan_end()
            else {
                // Stop scanning further tags after the first unclosed section
                // so repeated unclosed tags stay linear in input size.
                self.next = self.starts.len();
                return false;
            };
            self.scanned_until = end;
            if end <= opening_start {
                continue;
            }
            let Some(expr) = self.source.get(expr_start..end.saturating_sub(1)) else {
                return false;
            };
            if is_valid_html_tag_expression(expr) {
                self.hidden = Some(brace_start..end);
                return true;
            }
            return false;
        }

        false
    }
}

/// Keywords after which a `/` starts a JavaScript regex literal.
const REGEX_KEYWORDS: &[&[u8]] = &[
    b"await",
    b"case",
    b"delete",
    b"do",
    b"else",
    b"in",
    b"instanceof",
    b"new",
    b"of",
    b"return",
    b"throw",
    b"typeof",
    b"void",
    b"yield",
];

const fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

fn line_terminator_len(bytes: &[u8], pos: usize) -> usize {
    match bytes.get(pos..) {
        Some([b'\r', b'\n', ..]) => 2,
        Some([b'\n' | b'\r', ..]) => 1,
        Some([0xE2, 0x80, 0xA8 | 0xA9, ..]) => 3,
        _ => 0,
    }
}

enum TemplateChunk {
    Closed(usize),
    Interpolation(usize),
    Unclosed,
}

fn scan_template_chunk(bytes: &[u8], mut pos: usize) -> TemplateChunk {
    while pos < bytes.len() {
        crate::cost::walk_step();
        match bytes[pos] {
            b'\\' => pos += 2,
            b'`' => return TemplateChunk::Closed(pos + 1),
            b'$' if bytes.get(pos + 1) == Some(&b'{') => {
                return TemplateChunk::Interpolation(pos + 2);
            }
            _ => pos += 1,
        }
    }
    TemplateChunk::Unclosed
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut pos = start + 1;
    while pos < bytes.len() {
        crate::cost::walk_step();
        let byte = bytes[pos];
        if byte == b'\\' {
            pos += 2;
            continue;
        }
        if byte == quote {
            return Some(pos + 1);
        }
        pos += 1;
    }
    None
}

fn scan_line_comment(bytes: &[u8], start: usize) -> usize {
    let mut pos = start + 2;
    while pos < bytes.len() {
        crate::cost::walk_step();
        let term = line_terminator_len(bytes, pos);
        if term > 0 {
            return pos + term;
        }
        pos += 1;
    }
    bytes.len()
}

fn scan_block_comment(bytes: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 2;
    while pos + 1 < bytes.len() {
        crate::cost::walk_step();
        if bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
            return Some(pos + 2);
        }
        pos += 1;
    }
    None
}

fn scan_regex_literal(bytes: &[u8], slash: usize) -> Result<usize, usize> {
    let mut pos = slash + 1;
    let mut in_class = false;
    while pos < bytes.len() {
        crate::cost::walk_step();
        let term = line_terminator_len(bytes, pos);
        if term > 0 {
            return Err(pos + term);
        }
        match bytes[pos] {
            b'\\' => {
                pos += 1;
                if pos >= bytes.len() {
                    return Err(pos);
                }
                let escaped_term = line_terminator_len(bytes, pos);
                if escaped_term > 0 {
                    return Err(pos + escaped_term);
                }
                pos += 1;
            }
            b'[' => {
                in_class = true;
                pos += 1;
            }
            b']' => {
                in_class = false;
                pos += 1;
            }
            b'/' if !in_class => return Ok(pos + 1),
            _ => pos += 1,
        }
    }
    Err(bytes.len())
}

enum CloseBrace {
    Continue,
    Done(usize),
    Unclosed,
}

/// Finds the byte offset right after the closing `}` of a Svelte `{@html ...}`
/// tag expression. Tracks strings, nested template literals (`${...}`),
/// comments, regex literals, and nested braces in linear time.
struct HtmlTagScanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    brace_depth: u32,
    template_braces: Vec<u32>,
    regex_allowed: bool,
    after_dot: bool,
    no_regex_until: usize,
}

impl<'a> HtmlTagScanner<'a> {
    const fn new(bytes: &'a [u8], expr_start: usize) -> Self {
        Self {
            bytes,
            pos: expr_start,
            brace_depth: 0,
            template_braces: Vec::new(),
            regex_allowed: true,
            after_dot: false,
            no_regex_until: 0,
        }
    }

    fn scan_end(mut self) -> Option<usize> {
        while self.pos < self.bytes.len() {
            crate::cost::walk_step();
            let byte = self.bytes[self.pos];
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C) {
                self.pos += 1;
                continue;
            }
            match byte {
                b'/' => self.step_slash()?,
                b'\'' | b'"' => {
                    self.pos = scan_quoted(self.bytes, self.pos, byte)?;
                    self.regex_allowed = false;
                    self.after_dot = false;
                }
                b'`' => self.step_template(self.pos + 1)?,
                b'{' => self.step_open_brace(),
                b'}' => match self.step_close_brace() {
                    CloseBrace::Continue => {}
                    CloseBrace::Done(end) => return Some(end),
                    CloseBrace::Unclosed => return None,
                },
                b'.' => {
                    self.pos += 1;
                    self.regex_allowed = true;
                    self.after_dot = true;
                }
                b')' | b']' => {
                    self.pos += 1;
                    self.regex_allowed = false;
                    self.after_dot = false;
                }
                b'!' => {
                    self.pos += 1;
                    self.after_dot = false;
                }
                b'+' | b'-' if self.bytes.get(self.pos + 1) == Some(&byte) => {
                    self.pos += 2;
                    self.after_dot = false;
                }
                b if is_ident_byte(b) => self.step_ident(),
                _ => {
                    self.pos += 1;
                    self.regex_allowed = true;
                    self.after_dot = false;
                }
            }
        }
        None
    }

    fn step_slash(&mut self) -> Option<()> {
        match self.bytes.get(self.pos + 1) {
            Some(b'/') => {
                self.pos = scan_line_comment(self.bytes, self.pos);
                return Some(());
            }
            Some(b'*') => {
                self.pos = scan_block_comment(self.bytes, self.pos)?;
                return Some(());
            }
            _ => {}
        }
        if self.regex_allowed && self.pos >= self.no_regex_until {
            match scan_regex_literal(self.bytes, self.pos) {
                Ok(end) => {
                    self.pos = end;
                    self.regex_allowed = false;
                    self.after_dot = false;
                    return Some(());
                }
                Err(line_end) => {
                    self.no_regex_until = self.no_regex_until.max(line_end);
                }
            }
        }
        self.pos += 1;
        self.regex_allowed = true;
        self.after_dot = false;
        Some(())
    }

    fn step_template(&mut self, start: usize) -> Option<()> {
        match scan_template_chunk(self.bytes, start) {
            TemplateChunk::Closed(end) => {
                self.pos = end;
                self.regex_allowed = false;
                self.after_dot = false;
                Some(())
            }
            TemplateChunk::Interpolation(next) => {
                self.template_braces.push(0);
                self.pos = next;
                self.regex_allowed = true;
                self.after_dot = false;
                Some(())
            }
            TemplateChunk::Unclosed => None,
        }
    }

    fn step_open_brace(&mut self) {
        if let Some(depth) = self.template_braces.last_mut() {
            *depth += 1;
        } else {
            self.brace_depth += 1;
        }
        self.pos += 1;
        self.regex_allowed = true;
        self.after_dot = false;
    }

    fn step_close_brace(&mut self) -> CloseBrace {
        if let Some(depth) = self.template_braces.last_mut() {
            if *depth > 0 {
                *depth -= 1;
                self.pos += 1;
                self.regex_allowed = false;
                self.after_dot = false;
            } else {
                self.template_braces.pop();
                if self.step_template(self.pos + 1).is_none() {
                    return CloseBrace::Unclosed;
                }
            }
            return CloseBrace::Continue;
        }
        if self.brace_depth > 0 {
            self.brace_depth -= 1;
            self.pos += 1;
            self.regex_allowed = false;
            self.after_dot = false;
            return CloseBrace::Continue;
        }
        CloseBrace::Done(self.pos + 1)
    }

    fn step_ident(&mut self) {
        let start = self.pos;
        self.pos += 1;
        while self.pos < self.bytes.len() && is_ident_byte(self.bytes[self.pos]) {
            crate::cost::walk_step();
            self.pos += 1;
        }
        let word = &self.bytes[start..self.pos];
        self.regex_allowed = !self.after_dot && REGEX_KEYWORDS.contains(&word);
        self.after_dot = false;
    }
}

/// Checks whether `expr` parses as a single JavaScript or TypeScript expression
/// without diagnostics.
fn is_valid_html_tag_expression(expr: &str) -> bool {
    let wrapped = format!("(\n{expr}\n)");
    let Ok(expected_len) = u32::try_from(wrapped.len()) else {
        return false;
    };
    crate::parse_bounded_or_default(&wrapped, SourceType::ts().with_module(true), |parsed| {
        !parsed.fatal_error
            && parsed.diagnostics.is_empty()
            && matches!(
                parsed.program.body.as_slice(),
                [Statement::ExpressionStatement(stmt)]
                    if matches!(
                        &stmt.expression,
                        Expression::ParenthesizedExpression(paren)
                            if paren.span.start == 0 && paren.span.end == expected_len
                    )
            )
    })
}

/// Finds the `>` that ends the attributes of an opening tag.
///
/// The attributes match only at a `>` before `limit`, the start of the last
/// closing tag, because a block needs a closing tag after its `>`.
struct AttrScan<'a> {
    bytes: &'a [u8],
    limit: usize,
    braces: bool,
    /// Attribute positions that a scan visited. A visited position cannot
    /// reach a usable `>`: the scan stops at the first usable `>`, and the
    /// next search starts after the block that it found.
    visited: Vec<u64>,
    /// Frame results for depths 2 and 3, filled on the first brace.
    frames: [Vec<usize>; 2],
}

impl<'a> AttrScan<'a> {
    fn new(bytes: &'a [u8], limit: usize, braces: bool) -> Self {
        Self {
            bytes,
            limit,
            braces,
            visited: vec![0; limit / 64 + 1],
            frames: [Vec::new(), Vec::new()],
        }
    }

    /// The position of the `>` that ends attributes starting at `start`.
    ///
    /// A `{` is the only choice point: the regex first tries a closed brace
    /// expression, then a plain `{`. The scan tries them in that order and
    /// keeps the plain-`{` alternatives on a stack.
    fn end_from(&mut self, start: usize) -> Option<usize> {
        let mut alternatives = Vec::new();
        let mut pos = start;
        loop {
            if let Some(gt) = self.walk(pos, &mut alternatives) {
                return Some(gt);
            }
            pos = alternatives.pop()?;
        }
    }

    fn walk(&mut self, mut pos: usize, alternatives: &mut Vec<usize>) -> Option<usize> {
        while pos < self.limit && !self.visit(pos) {
            match self.bytes[pos] {
                b'>' => return Some(pos),
                quote @ (b'"' | b'\'') => pos = self.after_quote(quote, pos)?,
                b'{' if self.braces => {
                    if let Some(end) = self.frame(MAX_BRACE_DEPTH, pos + 1) {
                        alternatives.push(pos + 1);
                        pos = end;
                    } else {
                        pos += 1;
                    }
                }
                _ => pos += 1,
            }
        }
        None
    }

    /// Marks `pos` as visited and returns whether it was visited before.
    fn visit(&mut self, pos: usize) -> bool {
        let (word, bit) = (pos / 64, 1u64 << (pos % 64));
        let seen = self.visited[word] & bit != 0;
        self.visited[word] |= bit;
        seen
    }

    /// The position after the quote that closes the quote at `pos`.
    fn after_quote(&self, quote: u8, pos: usize) -> Option<usize> {
        self.bytes[pos + 1..self.limit]
            .iter()
            .position(|&byte| byte == quote)
            .map(|offset| pos + offset + 2)
    }

    /// The position after the `}` that closes a brace expression at `depth`,
    /// for a scan that is at `from` in that expression.
    fn frame(&mut self, depth: u8, from: usize) -> Option<usize> {
        if depth == 1 {
            return self.innermost(from);
        }
        if self.frames[0].is_empty() {
            self.frames = [vec![UNKNOWN; self.limit], vec![UNKNOWN; self.limit]];
        }
        let memo = usize::from(depth - 2);
        let mut walked = Vec::new();
        let mut pos = from;
        let end = loop {
            if pos >= self.limit {
                break None;
            }
            match self.frames[memo][pos] {
                UNKNOWN => {}
                UNCLOSED => break None,
                end => break Some(end),
            }
            walked.push(pos);
            match self.bytes[pos] {
                b'}' => break Some(pos + 1),
                b'{' => match self.frame(depth - 1, pos + 1) {
                    Some(end) => pos = end,
                    None => break None,
                },
                quote @ (b'"' | b'\'' | b'`') => match self.after_quote(quote, pos) {
                    Some(end) => pos = end,
                    None => break None,
                },
                _ => pos += 1,
            }
        };
        let value = end.unwrap_or(UNCLOSED);
        for pos in walked {
            self.frames[memo][pos] = value;
        }
        end
    }

    /// The position after the `}` that closes `\{[^{}]*\}` at `from`.
    fn innermost(&self, from: usize) -> Option<usize> {
        let offset = self.bytes[from.min(self.limit)..self.limit]
            .iter()
            .position(|&byte| matches!(byte, b'{' | b'}'))?;
        let pos = from + offset;
        (self.bytes[pos] == b'}').then_some(pos + 1)
    }
}
