//! Inline suppression comment parsing.
//!
//! Parses `fallow-ignore-file`, `fallow-ignore-next-line`, and the
//! `fallow-ignore-start` / `fallow-ignore-end` range comments from source
//! files, supporting `//`, `/* */`, JSDoc `/** */`, preserved `/*! */`, and
//! `<!-- -->` styles.

use oxc_ast::ast::Comment;

use fallow_types::inline_threshold::{
    INLINE_THRESHOLD_MARKER, InlineThresholdOverrides, parse_inline_threshold_override,
};
pub use fallow_types::suppress::{
    RangeMarkerProblem, RangeMarkerProblemKind, Rule, Suppression, SuppressionScope,
    SuppressionTarget, UnknownSuppressionKind, parse_suppression_target,
};

/// Parsed suppressions plus any tokens that did not resolve to a known kind.
///
/// `unknown_kinds` are tokens from a `// fallow-ignore-*` marker that did
/// not parse to any `Rule`. Known tokens on the same marker are still
/// recorded as normal `Suppression` entries.
#[derive(Debug, Default, Clone)]
pub struct ParsedSuppressions {
    /// Suppressions for tokens that parsed to a known `Rule`.
    pub suppressions: Vec<Suppression>,
    /// Tokens from suppression markers that did not parse.
    pub unknown_kinds: Vec<UnknownSuppressionKind>,
    /// Range markers that [`Self::pair_ranges`] has not paired yet.
    pub range_markers: Vec<RangeMarker>,
    /// Range markers with a problem. A marker with a problem has no effect.
    pub range_problems: Vec<RangeMarkerProblem>,
    /// Where each `fallow-ignore-file` and `fallow-ignore-next-line` marker
    /// is, so that a caller with token spans can drop a marker in a string.
    pub line_markers: Vec<LineMarkerAt>,
    /// `fallow-override-threshold-next-line` comments.
    pub inline_thresholds: InlineThresholdOverrides,
}

/// The place of one `fallow-ignore-file` or `fallow-ignore-next-line` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineMarkerAt {
    /// 1-based line of the marker comment.
    pub comment_line: u32,
    /// Byte offset of the marker targets in the source.
    pub offset: u32,
    /// Byte length of the target text that the parser read: the targets and
    /// an optional `-- reason`, without the comment delimiters.
    pub len: u32,
}

/// The only rule that a range marker supports.
const RANGE_KIND: Rule = Rule::CodeDuplication;

fallow_types::flag_set! {
    /// Flags for [`RangeMarker`].
    struct RangeMarkerFlags {
        /// `true` for `fallow-ignore-start`, `false` for `fallow-ignore-end`.
        IS_START,
        /// Whether the marker comment is the only content of its lines. A
        /// marker that shares its line with code has no effect.
        OWN_LINE,
        /// Whether the marker names `code-duplication`.
        HAS_RANGE_KIND,
        /// Whether the marker names no kind at all.
        IS_BLANKET,
    }
}

/// A `fallow-ignore-start` or `fallow-ignore-end` marker before pairing.
#[derive(Debug, Clone)]
pub struct RangeMarker {
    /// Marker direction, placement and suppression scope.
    flags: RangeMarkerFlags,
    /// 1-based line of the marker comment.
    pub comment_line: u32,
    /// 1-based line after the end of the marker comment.
    next_line: u32,
    /// Byte offset of the marker text in the source.
    pub offset: u32,
    /// Kind tokens other than `code-duplication`, verbatim.
    unsupported: Vec<String>,
    /// Human-authored reason after `--`, when present.
    reason: Option<String>,
}

impl ParsedSuppressions {
    /// Keep diagnostic storage out of modules without problems or overrides.
    pub(crate) fn into_module_parts(
        self,
    ) -> (
        Vec<Suppression>,
        Option<Box<fallow_types::extract::SuppressionExtras>>,
    ) {
        let extras = fallow_types::extract::SuppressionExtras {
            unknown_suppression_kinds: self.unknown_kinds,
            range_marker_problems: self.range_problems,
            inline_threshold_overrides: self.inline_thresholds,
        };
        (self.suppressions, extras.into_option())
    }

    /// Pair the range markers and move the result into `suppressions` and
    /// `range_problems`.
    ///
    /// A start opens a range and the next end closes it. A start inside an
    /// open range, an end with no open range, and a start that no end closes
    /// are problems with no effect. A marker without a kind, or with a kind
    /// other than `code-duplication`, is a problem too. In a mixed list the
    /// `code-duplication` part still applies.
    pub fn pair_ranges(&mut self) {
        let mut markers = std::mem::take(&mut self.range_markers);
        markers.sort_by_key(|marker| marker.comment_line);
        let mut open: Option<RangeMarker> = None;
        for marker in markers {
            if !marker.flags.contains(RangeMarkerFlags::OWN_LINE) {
                self.push_range_problem(marker.comment_line, RangeMarkerProblemKind::NotOwnLine);
                continue;
            }
            self.push_kind_problems(&marker);
            if !marker.flags.contains(RangeMarkerFlags::HAS_RANGE_KIND) {
                continue;
            }
            if marker.flags.contains(RangeMarkerFlags::IS_START) {
                if open.is_some() {
                    self.push_range_problem(
                        marker.comment_line,
                        RangeMarkerProblemKind::NestedStart,
                    );
                } else {
                    open = Some(marker);
                }
                continue;
            }
            match open.take() {
                Some(start) => self.suppressions.push(
                    Suppression::range(
                        start.next_line,
                        start.comment_line,
                        marker.comment_line,
                        RANGE_KIND,
                    )
                    .with_reason(start.reason),
                ),
                None => {
                    self.push_range_problem(
                        marker.comment_line,
                        RangeMarkerProblemKind::UnmatchedEnd,
                    );
                }
            }
        }
        if let Some(start) = open {
            self.push_range_problem(start.comment_line, RangeMarkerProblemKind::UnclosedStart);
        }
        self.range_problems.sort_by_key(|problem| problem.line);
    }

    /// Remove each marker whose text is inside one of `literal_spans`, the
    /// byte spans of the string and template literals of the source.
    ///
    /// The source scan does not know string context, so a marker in a
    /// template literal would otherwise suppress the file, a line, or open or
    /// close a range. Call this before [`Self::pair_ranges`].
    pub fn drop_markers_in_literals(&mut self, literal_spans: &[(u32, u32)]) {
        if literal_spans.is_empty() {
            return;
        }
        let in_literal = |offset: u32| {
            literal_spans
                .iter()
                .any(|&(start, end)| start < offset && offset < end)
        };
        self.range_markers
            .retain(|marker| !in_literal(marker.offset));
        let literal_lines: Vec<u32> = self
            .line_markers
            .iter()
            .filter(|marker| in_literal(marker.offset))
            .map(|marker| marker.comment_line)
            .collect();
        self.drop_line_markers(&literal_lines);
    }

    /// Whether the scan found a marker that a literal span can drop.
    #[must_use]
    pub fn has_markers(&self) -> bool {
        !self.range_markers.is_empty() || !self.line_markers.is_empty()
    }

    /// Remove the file and next-line suppressions, and the unknown kinds, of
    /// the markers on `comment_lines`.
    pub fn drop_line_markers(&mut self, comment_lines: &[u32]) {
        if comment_lines.is_empty() {
            return;
        }
        self.suppressions.retain(|suppression| {
            matches!(suppression.scope, SuppressionScope::Range { .. })
                || !comment_lines.contains(&suppression.comment_line)
        });
        self.unknown_kinds
            .retain(|unknown| !comment_lines.contains(&unknown.comment_line));
        self.line_markers
            .retain(|marker| !comment_lines.contains(&marker.comment_line));
        self.inline_thresholds.drop_comment_lines(comment_lines);
    }

    fn push_kind_problems(&mut self, marker: &RangeMarker) {
        if marker.flags.contains(RangeMarkerFlags::IS_BLANKET) {
            self.push_range_problem(marker.comment_line, RangeMarkerProblemKind::MissingKind);
        }
        for token in &marker.unsupported {
            self.range_problems.push(RangeMarkerProblem {
                line: marker.comment_line,
                kind: RangeMarkerProblemKind::UnsupportedKind,
                token: Some(token.clone()),
            });
        }
    }

    fn push_range_problem(&mut self, line: u32, kind: RangeMarkerProblemKind) {
        self.range_problems.push(RangeMarkerProblem {
            line,
            kind,
            token: None,
        });
    }
}

/// Convert a byte offset to a 1-based line number.
#[expect(
    clippy::cast_possible_truncation,
    reason = "line count and source length are bounded by file size"
)]
fn byte_offset_to_line(source: &str, byte_offset: u32) -> u32 {
    let byte_offset = byte_offset as usize;
    let prefix = &source[..byte_offset.min(source.len())];
    prefix.bytes().filter(|&b| b == b'\n').count() as u32 + 1
}

/// Split a suppression marker's tail into known targets and unknown tokens.
///
/// Returns the de-duplicated list of known targets in source order, and the
/// list of verbatim unknown tokens (also de-duplicated). Unknown tokens are
/// preserved so the caller can emit a diagnostic per token. Whitespace and
/// commas both separate tokens.
fn parse_suppression_target_list(rest: &str) -> (Vec<SuppressionTarget>, Vec<String>) {
    let mut targets = Vec::new();
    let mut unknown = Vec::new();
    for token in rest
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|token| !token.is_empty())
    {
        match parse_suppression_target(token) {
            Some(target) => {
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
            None => {
                let owned = token.to_string();
                if !unknown.contains(&owned) {
                    unknown.push(owned);
                }
            }
        }
    }
    (targets, unknown)
}

fn split_suppression_reason(rest: &str) -> (&str, Option<String>) {
    for (idx, _) in rest.match_indices("--") {
        let before_ok = idx == 0
            || rest[..idx]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        let after_idx = idx + 2;
        let after_ok = after_idx == rest.len()
            || rest[after_idx..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
        if before_ok && after_ok {
            let targets = rest[..idx].trim_end();
            let reason = rest[after_idx..].trim();
            return (
                targets,
                if reason.is_empty() {
                    None
                } else {
                    Some(reason.to_string())
                },
            );
        }
    }

    (rest, None)
}

fn push_suppressions(parsed: &mut ParsedSuppressions, line: u32, comment_line: u32, rest: &str) {
    let (rest, reason) = split_suppression_reason(rest);

    if rest.is_empty() {
        parsed
            .suppressions
            .push(Suppression::all(line, comment_line).with_reason(reason));
        return;
    }

    let is_file_level = line == 0;
    let (targets, unknown) = parse_suppression_target_list(rest);

    parsed
        .suppressions
        .extend(targets.into_iter().map(|target| Suppression {
            line,
            comment_line,
            target: Some(target),
            reason: reason.clone(),
            scope: SuppressionScope::for_line(line),
        }));

    parsed
        .unknown_kinds
        .extend(unknown.into_iter().map(|token| UnknownSuppressionKind {
            comment_line,
            is_file_level,
            token,
            reason: reason.clone(),
        }));
}

/// Record one range marker. `rest` is the text after the marker word.
fn push_range_marker(parsed: &mut ParsedSuppressions, marker: RangeMarkerAt<'_>) {
    let (rest, reason) = split_suppression_reason(marker.rest);
    let (targets, unknown) = parse_suppression_target_list(rest);
    let mut has_range_kind = false;
    let mut unsupported = unknown;
    for target in targets {
        if target == SuppressionTarget::Finding(RANGE_KIND) {
            has_range_kind = true;
        } else {
            unsupported.push(target.token());
        }
    }
    parsed.range_markers.push(RangeMarker {
        flags: fallow_types::flag_set!(RangeMarkerFlags {
            IS_START: marker.is_start,
            OWN_LINE: marker.own_line,
            HAS_RANGE_KIND: has_range_kind,
            IS_BLANKET: rest.is_empty(),
        }),
        comment_line: marker.comment_line,
        next_line: marker.next_line,
        offset: marker.offset,
        unsupported,
        reason,
    });
}

/// One range marker as the scanners find it, before its targets are parsed.
#[derive(Clone, Copy)]
struct RangeMarkerAt<'a> {
    is_start: bool,
    own_line: bool,
    rest: &'a str,
    comment_line: u32,
    next_line: u32,
    offset: u32,
}

/// Parse all fallow suppression comments from a file's comment list.
///
/// Unknown tokens are collected into `unknown_kinds` rather than discarding
/// the whole marker.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "source length is bounded by file size"
)]
pub(crate) fn parse_suppressions(comments: &[Comment], source: &str) -> ParsedSuppressions {
    let mut parsed = ParsedSuppressions::default();

    for comment in comments {
        let content_span = comment.content_span();
        let text = &source
            [content_span.start as usize..content_span.end.min(source.len() as u32) as usize];
        // Most comments hold no marker. Skip them before the line lookup,
        // which scans the source from its start.
        if !text.contains(MARKER_PREFIX) && !text.contains(INLINE_THRESHOLD_MARKER) {
            continue;
        }

        let first_line = byte_offset_to_line(source, comment.span.start);
        let at = MarkerSite {
            source,
            own_line: comment_is_on_own_line(source, comment.span.start, comment.span.end),
        };
        if comment.is_block() {
            // A block comment may span lines. A next-line marker applies to
            // the line after the comment ENDS, not after the marker line.
            let suppressed_line = byte_offset_to_line(source, comment.span.end) + 1;
            let text = strip_preserved_bang(text);
            push_block_markers(&mut parsed, &at, text.lines(), first_line, suppressed_line);
        } else if let Some(marker) = match_line_marker(text) {
            push_marker(&mut parsed, &at, marker, first_line, first_line + 1);
        }
    }

    parsed.pair_ranges();
    parsed
}

/// Where a marker was found: the source it is a slice of, and whether its
/// comment is the only content of its lines. A range marker must be on its
/// own line.
struct MarkerSite<'a> {
    source: &'a str,
    own_line: bool,
}

impl MarkerSite<'_> {
    /// Byte offset of `text` in the source. `text` must be a slice of it.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "source length is bounded by file size"
    )]
    fn offset_of(&self, text: &str) -> u32 {
        (text.as_ptr() as usize).saturating_sub(self.source.as_ptr() as usize) as u32
    }
}

/// True when only whitespace stands before `start` and after `end` on their
/// lines.
fn comment_is_on_own_line(source: &str, start: u32, end: u32) -> bool {
    let start = (start as usize).min(source.len());
    let end = (end as usize).min(source.len());
    let before = source[..start].rsplit('\n').next().unwrap_or("");
    let after = source[end..].split('\n').next().unwrap_or("");
    before.trim().is_empty() && after.trim().is_empty()
}

/// The text that each suppression marker starts with.
const MARKER_PREFIX: &str = "fallow-ignore-";

/// A `fallow-ignore-*` marker and the rest of its line (the targets).
#[derive(Clone, Copy)]
enum Marker<'a> {
    File(&'a str),
    NextLine(&'a str),
    RangeStart(&'a str),
    RangeEnd(&'a str),
    /// A `fallow-override-threshold-next-line` comment.
    ThresholdNextLine(&'a str),
}

impl<'a> Marker<'a> {
    const fn rest(&self) -> &'a str {
        match self {
            Self::File(rest)
            | Self::NextLine(rest)
            | Self::RangeStart(rest)
            | Self::RangeEnd(rest)
            | Self::ThresholdNextLine(rest) => rest,
        }
    }
}

/// Strip the `!` of a preserved block comment (`/*! ... */`) from the text
/// right after `/*`.
///
/// Minifiers keep a `/*!` comment, so a marker in it works the same way as in
/// a `/* */` comment. Only the opener carries the `!`: a later comment line
/// that starts with `!` is prose.
fn strip_preserved_bang(after_opener: &str) -> &str {
    after_opener.strip_prefix('!').unwrap_or(after_opener)
}

/// Match a marker at the start of the text.
fn split_marker(text: &str) -> Option<Marker<'_>> {
    if let Some(rest) = text.strip_prefix("fallow-ignore-file") {
        Some(Marker::File(rest.trim()))
    } else if let Some(rest) = text.strip_prefix("fallow-ignore-next-line") {
        Some(Marker::NextLine(rest.trim()))
    } else if let Some(rest) = strip_marker_word(text, INLINE_THRESHOLD_MARKER) {
        Some(Marker::ThresholdNextLine(rest.trim()))
    } else if let Some(rest) = strip_marker_word(text, "fallow-ignore-start") {
        Some(Marker::RangeStart(rest.trim()))
    } else {
        strip_marker_word(text, "fallow-ignore-end").map(|rest| Marker::RangeEnd(rest.trim()))
    }
}

/// Strip `word` when it is a whole word at the start of `text`.
fn strip_marker_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(word)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

/// Match a marker at the start of a line comment (`//` or `<!-- -->`).
fn match_line_marker(text: &str) -> Option<Marker<'_>> {
    split_marker(text.trim())
}

/// Strip decorative trailing `*` runs from a block-comment line, such as
/// `/** fallow-ignore-file **/` or `/** fallow-ignore-file**/`, while keeping
/// a trailing `/*` scope wildcard such as
/// `policy-violation:banned-dependencies/@legacy/*`.
fn trim_decorative_trailing_stars(text: &str) -> &str {
    let trimmed = text.trim();
    let without_stars = trimmed.trim_end_matches('*');
    if without_stars.len() == trimmed.len() {
        return trimmed;
    }
    // Preserve a single trailing `*` immediately after `/` (for example
    // `@legacy/*`), while trimming decorative stars like `**/` or `/** foo**/`.
    if without_stars.ends_with('/') && trimmed.len() - without_stars.len() == 1 {
        trimmed
    } else if without_stars.ends_with('/') {
        &trimmed[..=without_stars.len()]
    } else {
        without_stars.trim_end()
    }
}

/// Match a marker at the start of one line of a block comment.
///
/// Leading runs of `*` and decorative trailing runs of `*` are stripped first,
/// so the JSDoc forms `/** fallow-ignore-next-line */`,
/// ` * fallow-ignore-next-line`, `/** fallow-ignore-file **/`, and
/// `/** fallow-ignore-file**/` match, while a trailing `/*` wildcard target
/// such as `policy-violation:banned-dependencies/@legacy/*` stays intact.
///
/// A block comment holds prose, and a wrapped prose line can start with the
/// marker word. Accept a single token, a comma list or a list of rule
/// codes. A sentence such as `fallow-ignore-next-line well-known pattern.`
/// must stay prose.
fn match_block_marker(line: &str) -> Option<Marker<'_>> {
    let text = trim_decorative_trailing_stars(line.trim().trim_start_matches('*'));
    let marker = split_marker(text)?;
    let (targets, _reason) = split_suppression_reason(marker.rest());
    if matches!(marker, Marker::ThresholdNextLine(_)) {
        // A threshold comment has `key=value` targets. A prose line that
        // starts with the marker word has none, so it is not a marker.
        return targets.contains('=').then_some(marker);
    }
    let is_marker = !targets.trim().contains(char::is_whitespace)
        || (targets.contains(',')
            && targets
                .split(',')
                .all(|part| part.split_whitespace().count() == 1))
        || targets
            .split(|c: char| c == ',' || c.is_whitespace())
            .any(|token| parse_suppression_target(token).is_some())
        || targets.split_whitespace().all(has_finding_kind_shape);
    is_marker.then_some(marker)
}

/// True for two or more lowercase ASCII words joined by `-`, like
/// `unused-export`.
fn has_finding_kind_shape(token: &str) -> bool {
    token.contains('-')
        && token
            .split('-')
            .all(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()))
}

/// True when the rest of a line after `/*` opens a multi-line block comment
/// that the source scan follows: a bare `/*` or `/**`, or a marker.
///
/// Text such as `/* glob` inside a template literal then does not open a
/// block that hides later lines.
fn opens_source_block(rest: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty() || rest == "*" || match_block_marker(rest).is_some()
}

fn push_marker(
    parsed: &mut ParsedSuppressions,
    site: &MarkerSite<'_>,
    marker: Marker<'_>,
    comment_line: u32,
    suppressed_line: u32,
) {
    if let Marker::File(rest) | Marker::NextLine(rest) | Marker::ThresholdNextLine(rest) = marker {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "source length is bounded by file size"
        )]
        parsed.line_markers.push(LineMarkerAt {
            comment_line,
            offset: site.offset_of(rest),
            len: rest.len() as u32,
        });
    }
    match marker {
        Marker::File(rest) => push_suppressions(parsed, 0, comment_line, rest),
        Marker::NextLine(rest) => push_suppressions(parsed, suppressed_line, comment_line, rest),
        Marker::ThresholdNextLine(rest) => {
            let (targets, reason) = split_suppression_reason(rest);
            match parse_inline_threshold_override(suppressed_line, comment_line, targets, reason) {
                Ok(entry) => parsed.inline_thresholds.entries.push(entry),
                Err(problem) => parsed.inline_thresholds.problems.push(problem),
            }
        }
        Marker::RangeStart(rest) | Marker::RangeEnd(rest) => push_range_marker(
            parsed,
            RangeMarkerAt {
                is_start: matches!(marker, Marker::RangeStart(_)),
                own_line: site.own_line,
                rest,
                comment_line,
                next_line: suppressed_line,
                offset: site.offset_of(rest),
            },
        ),
    }
}

/// Record every marker line of one block comment.
///
/// `lines` is the comment content, `first_line` is the 1-based line of the
/// first content line, and `suppressed_line` is the line after the comment.
/// Only a marker line carries targets: the other lines are prose.
fn push_block_markers<'a>(
    parsed: &mut ParsedSuppressions,
    site: &MarkerSite<'_>,
    lines: impl Iterator<Item = &'a str>,
    first_line: u32,
    suppressed_line: u32,
) {
    for (line, comment_line) in lines.zip(first_line..) {
        if let Some(marker) = match_block_marker(line) {
            push_marker(parsed, site, marker, comment_line, suppressed_line);
        }
    }
}

/// Parse suppressions from raw source text using simple string scanning.
///
/// A `//` line, a one-line `<!-- -->` comment, and a `/* */` block comment
/// that starts a line can carry a marker. A block comment may span lines, as
/// in a multi-line JSDoc comment. A single-line block comment counts only
/// when `*/` ends the line.
#[must_use]
pub fn parse_suppressions_from_source(source: &str) -> ParsedSuppressions {
    let mut parsed = scan_suppressions_from_source(source);
    parsed.pair_ranges();
    parsed
}

/// Scan raw source text as [`parse_suppressions_from_source`] does, but
/// leave the range markers unpaired in `range_markers`.
///
/// The scan does not know string context. A caller with token spans can drop
/// the markers whose offset is inside a string: range markers from
/// `range_markers`, and file and next-line markers with
/// [`ParsedSuppressions::drop_line_markers`]. Then it calls
/// [`ParsedSuppressions::pair_ranges`].
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "line count is bounded by file size"
)]
pub fn scan_suppressions_from_source(source: &str) -> ParsedSuppressions {
    // Both `MARKER_PREFIX` (`fallow-ignore-`) and `INLINE_THRESHOLD_MARKER`
    // (`fallow-override-threshold-next-line`) start with `fallow-`.
    if memchr::memmem::find(source.as_bytes(), b"fallow-").is_none() {
        return ParsedSuppressions::default();
    }
    let mut parsed = ParsedSuppressions::default();
    let lines: Vec<&str> = source.lines().collect();
    // Each scanned marker starts its line, and a block comment or HTML
    // comment must end it, so every marker of this scan is on its own line.
    let site = MarkerSite {
        source,
        own_line: true,
    };
    let shared_line = MarkerSite {
        source,
        own_line: false,
    };

    let mut idx = 0;
    while idx < lines.len() {
        let comment_line = (idx as u32) + 1;
        let trimmed = lines[idx].trim();

        if let Some(rest) = trimmed.strip_prefix("//") {
            if let Some(marker) = match_line_marker(rest) {
                push_marker(&mut parsed, &site, marker, comment_line, comment_line + 1);
            }
        } else if let Some(rest) = trimmed.strip_prefix("<!--") {
            if let Some(marker) = rest.strip_suffix("-->").and_then(match_line_marker) {
                push_marker(&mut parsed, &site, marker, comment_line, comment_line + 1);
            } else {
                push_shared_line_range_marker(&mut parsed, &shared_line, trimmed, comment_line);
            }
        } else if let Some(rest) = trimmed.strip_prefix("/*") {
            let rest = strip_preserved_bang(rest);
            if rest
                .find("*/")
                .is_some_and(|end| end + "*/".len() != rest.len())
            {
                push_shared_line_range_marker(&mut parsed, &shared_line, trimmed, comment_line);
            }
            idx = scan_source_block(&mut parsed, &site, &lines, idx, rest);
        } else {
            push_shared_line_range_marker(&mut parsed, &shared_line, trimmed, comment_line);
        }
        idx += 1;
    }

    parsed
}

/// Parse the `fallow-ignore-file` and `fallow-ignore-next-line` markers of the
/// `--` comment lines of a SQL file.
pub(crate) fn parse_sql_suppressions(source: &str) -> ParsedSuppressions {
    let mut parsed = ParsedSuppressions::default();
    let site = MarkerSite {
        source,
        own_line: true,
    };
    if !source.contains(MARKER_PREFIX) {
        return parsed;
    }
    for (comment_line, comment) in crate::orm_schema::sql_comment_lines(source) {
        if let Some(marker) = comment
            .trim()
            .strip_prefix("--")
            .and_then(match_line_marker)
        {
            push_marker(&mut parsed, &site, marker, comment_line, comment_line + 1);
        }
    }
    parsed.pair_ranges();
    parsed
}

/// Record a range marker in a comment that shares its line with code, such as
/// `foo(); // fallow-ignore-start code-duplication`.
///
/// Such a marker has no effect. The scan records it so that the pairing
/// reports it, instead of a silent drop that leaves only an unmatched end.
fn push_shared_line_range_marker(
    parsed: &mut ParsedSuppressions,
    site: &MarkerSite<'_>,
    line: &str,
    comment_line: u32,
) {
    let Some(idx) = line.find(MARKER_PREFIX) else {
        return;
    };
    let before = line[..idx].trim_end();
    if !["//", "/*", "/**", "/*!", "<!--"]
        .iter()
        .any(|opener| before.ends_with(opener))
    {
        return;
    }
    let text = &line[idx..];
    let text = text
        .find("*/")
        .or_else(|| text.find("-->"))
        .map_or(text, |end| &text[..end]);
    if let Some(marker @ (Marker::RangeStart(_) | Marker::RangeEnd(_))) =
        split_marker(text.trim_end())
    {
        push_marker(parsed, site, marker, comment_line, comment_line + 1);
    }
}

/// Record the markers of a `/*` comment that starts line `idx` of the source
/// scan, and return the index of the last line of the comment.
///
/// An unclosed or unrecognized opener carries no markers and returns `idx`, so
/// the scan goes on with the next line and a later marker still counts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "line count is bounded by file size"
)]
fn scan_source_block(
    parsed: &mut ParsedSuppressions,
    site: &MarkerSite<'_>,
    lines: &[&str],
    idx: usize,
    rest: &str,
) -> usize {
    const BLOCK_END: &str = "*/";
    let comment_line = (idx as u32) + 1;
    if let Some(end) = rest.find(BLOCK_END) {
        if end + BLOCK_END.len() == rest.len() {
            let content = std::iter::once(&rest[..end]);
            push_block_markers(parsed, site, content, comment_line, comment_line + 1);
        }
        return idx;
    }
    if !opens_source_block(rest) {
        return idx;
    }
    let Some(close_idx) = (idx + 1..lines.len()).find(|&i| lines[i].contains(BLOCK_END)) else {
        return idx;
    };
    // A `//` marker line inside the block still counts: the scan cannot tell a
    // real block comment from text in a string.
    for (inner_idx, line) in lines.iter().enumerate().take(close_idx).skip(idx + 1) {
        let inner_line = (inner_idx as u32) + 1;
        if let Some(marker) = line.trim().strip_prefix("//").and_then(match_line_marker) {
            push_marker(parsed, site, marker, inner_line, inner_line + 1);
        }
    }
    let close_line = lines[close_idx];
    let content = std::iter::once(rest)
        .chain(lines[idx + 1..close_idx].iter().copied())
        .chain(std::iter::once(
            &close_line[..close_line.find(BLOCK_END).unwrap_or(close_line.len())],
        ));
    let suppressed_line = (close_idx as u32) + 2;
    push_block_markers(parsed, site, content, comment_line, suppressed_line);
    close_idx
}

#[cfg(test)]
#[path = "suppress_range_tests.rs"]
mod range_tests;

#[cfg(test)]
#[path = "suppress_preserved_tests.rs"]
mod preserved_tests;

#[cfg(test)]
#[path = "suppress_threshold_tests.rs"]
mod threshold_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_file_wide_suppression() {
        let source = "// fallow-ignore-file\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert!(suppressions[0].finding_kind_target().is_none());
    }

    #[test]
    fn parse_file_wide_suppression_with_kind() {
        let source = "// fallow-ignore-file unused-export\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_next_line_suppression() {
        let source =
            "import { x } from './x';\n// fallow-ignore-next-line\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 3); // suppresses line 3 (the export)
        assert!(suppressions[0].finding_kind_target().is_none());
    }

    #[test]
    fn sql_comments_carry_markers() {
        let source = "-- fallow-ignore-file added-dependency\n-- AlterTable\n-- fallow-ignore-next-line dropped-mapped-column -- the app stops first\nALTER TABLE a DROP COLUMN b;\n";
        let found: Vec<_> = parse_sql_suppressions(source)
            .suppressions
            .into_iter()
            .map(|entry| (entry.line, entry.finding_kind_target(), entry.reason))
            .collect();
        assert_eq!(
            found,
            [
                (0, Some(Rule::AddedDependency), None),
                (
                    4,
                    Some(Rule::DroppedMappedColumn),
                    Some("the app stops first".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn sql_text_that_is_not_a_comment_carries_no_marker() {
        for source in [
            "SELECT $doc$\n-- fallow-ignore-file dropped-mapped-column\n$doc$;",
            "/*\n-- fallow-ignore-file dropped-mapped-column\n*/",
            "SELECT 1; -- fallow-ignore-file dropped-mapped-column",
        ] {
            assert!(
                parse_sql_suppressions(source).suppressions.is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn parse_next_line_suppression_with_reason() {
        let source = "// fallow-ignore-next-line unused-export -- legacy public API\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].reason.as_deref(), Some("legacy public API"));
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_blanket_file_suppression_with_reason() {
        let source = "// fallow-ignore-file -- generated route map\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert!(suppressions[0].finding_kind_target().is_none());
        assert_eq!(
            suppressions[0].reason.as_deref(),
            Some("generated route map")
        );
    }

    #[test]
    fn parse_next_line_suppression_with_comma_kind_list() {
        let source =
            "// fallow-ignore-next-line unused-export, complexity\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 2);
        assert_eq!(suppressions[0].line, 2);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert_eq!(suppressions[1].line, 2);
        assert_eq!(
            suppressions[1].target_token().as_deref(),
            Some("complexity")
        );
    }

    #[test]
    fn parse_next_line_suppression_with_space_kind_list() {
        let source = "// fallow-ignore-next-line unused-export complexity\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 2);
        assert_eq!(suppressions[0].line, 2);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert_eq!(suppressions[1].line, 2);
        assert_eq!(
            suppressions[1].target_token().as_deref(),
            Some("complexity")
        );
    }

    #[test]
    fn parse_scoped_policy_suppression() {
        let source =
            "// fallow-ignore-next-line policy-violation:team-policy/no-child-process\nexec();\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 2);
        let target = suppressions[0]
            .policy_rule_target()
            .expect("scoped policy target should parse");
        assert_eq!(target.pack, "team-policy");
        assert_eq!(target.rule_id, "no-child-process");
    }

    #[test]
    fn parse_scoped_policy_suppression_mixed_with_regular_kind() {
        let source = "// fallow-ignore-next-line policy-violation:team-policy/no-child-process, unused-export\nexec();\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 2);
        assert!(suppressions[0].policy_rule_target().is_some());
        assert_eq!(
            suppressions[1].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_banned_dependency_scope_wildcard_in_block_and_jsdoc_comments() {
        let block = "/* fallow-ignore-next-line policy-violation:banned-dependencies/@legacy/* */\nimport '@legacy/foo';\n";
        let parsed_block = parse_suppressions_from_source(block);
        assert!(parsed_block.unknown_kinds.is_empty());
        assert_eq!(parsed_block.suppressions.len(), 1);
        let target = parsed_block.suppressions[0]
            .policy_rule_target()
            .expect("block wildcard token should parse");
        assert_eq!(target.pack, "banned-dependencies");
        assert_eq!(target.rule_id, "@legacy/*");

        let jsdoc = "/**\n * fallow-ignore-next-line policy-violation:banned-dependencies/@legacy/* -- migration\n */\nimport '@legacy/foo';\n";
        let parsed_jsdoc = parse_suppressions_from_source(jsdoc);
        assert!(parsed_jsdoc.unknown_kinds.is_empty());
        assert_eq!(parsed_jsdoc.suppressions.len(), 1);
        let target = parsed_jsdoc.suppressions[0]
            .policy_rule_target()
            .expect("jsdoc wildcard token with reason should parse");
        assert_eq!(target.pack, "banned-dependencies");
        assert_eq!(target.rule_id, "@legacy/*");
        assert_eq!(
            parsed_jsdoc.suppressions[0].reason.as_deref(),
            Some("migration")
        );

        let decorative = "/** fallow-ignore-file unused-file **/\nexport const x = 1;\n";
        let parsed_decorative = parse_suppressions_from_source(decorative);
        assert!(parsed_decorative.unknown_kinds.is_empty());
        assert_eq!(parsed_decorative.suppressions.len(), 1);
    }

    #[test]
    fn parse_malformed_scoped_policy_suppression_as_unknown() {
        let source =
            "// fallow-ignore-next-line policy-violation:team-policy/no:child-process\nexec();\n";
        let parsed = parse_suppressions_from_source(source);
        assert!(parsed.suppressions.is_empty());
        assert_eq!(parsed.unknown_kinds.len(), 1);
        assert_eq!(
            parsed.unknown_kinds[0].token,
            "policy-violation:team-policy/no:child-process"
        );
    }

    #[test]
    fn parse_unknown_kind_surfaces_as_unknown() {
        let source = "// fallow-ignore-next-line typo-kind\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert!(
            parsed.suppressions.is_empty(),
            "no known kinds on the marker, so no suppression should be recorded"
        );
        assert_eq!(parsed.unknown_kinds.len(), 1);
        assert_eq!(parsed.unknown_kinds[0].token, "typo-kind");
        assert_eq!(parsed.unknown_kinds[0].comment_line, 1);
        assert!(!parsed.unknown_kinds[0].is_file_level);
    }

    #[test]
    fn parse_partial_accept_known_kinds_recorded() {
        let source = "// fallow-ignore-next-line unused-export, complexity-typo -- tracked migration\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 2);
        assert_eq!(
            parsed.suppressions[0].reason.as_deref(),
            Some("tracked migration")
        );
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert_eq!(parsed.unknown_kinds.len(), 1);
        assert_eq!(parsed.unknown_kinds[0].token, "complexity-typo");
        assert_eq!(
            parsed.unknown_kinds[0].reason.as_deref(),
            Some("tracked migration")
        );
        assert_eq!(parsed.unknown_kinds[0].comment_line, 1);
        assert!(!parsed.unknown_kinds[0].is_file_level);
    }

    #[test]
    fn parse_multiple_unknown_kinds_each_recorded() {
        let source = "// fallow-ignore-next-line typo-a, typo-b typo-c\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert!(parsed.suppressions.is_empty());
        assert_eq!(parsed.unknown_kinds.len(), 3);
        let tokens: Vec<&str> = parsed
            .unknown_kinds
            .iter()
            .map(|u| u.token.as_str())
            .collect();
        assert_eq!(tokens, vec!["typo-a", "typo-b", "typo-c"]);
    }

    #[test]
    fn parse_unknown_kind_file_level_carries_is_file_level() {
        let source = "// fallow-ignore-file typo-kind\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert!(parsed.suppressions.is_empty());
        assert_eq!(parsed.unknown_kinds.len(), 1);
        assert_eq!(parsed.unknown_kinds[0].token, "typo-kind");
        assert!(parsed.unknown_kinds[0].is_file_level);
    }

    #[test]
    fn parse_unknown_kind_deduplicates_repeats() {
        let source = "// fallow-ignore-next-line typo, typo\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert_eq!(parsed.unknown_kinds.len(), 1);
    }

    #[test]
    fn parse_oxc_comments() {
        use oxc_allocator::Allocator;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let source = "// fallow-ignore-file\n// fallow-ignore-next-line unused-export\nexport const foo = 1;\nexport const bar = 2;\n";
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();

        let suppressions = parse_suppressions(&parser_return.program.comments, source).suppressions;
        assert_eq!(suppressions.len(), 2);

        assert_eq!(suppressions[0].line, 0);
        assert!(suppressions[0].finding_kind_target().is_none());

        assert_eq!(suppressions[1].line, 3);
        assert_eq!(
            suppressions[1].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_block_comment_suppression() {
        let source = "/* fallow-ignore-file */\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert!(suppressions[0].finding_kind_target().is_none());
    }

    #[test]
    fn parse_html_comment_file_suppression() {
        let source = "<!-- fallow-ignore-file complexity -->\n@if (enabled) { <p /> }\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert_eq!(
            suppressions[0].target_token().as_deref(),
            Some("complexity")
        );
    }

    #[test]
    fn parse_block_comment_next_line_suppression() {
        let source = "/* fallow-ignore-next-line unused-export */\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 2);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_html_comment_next_line_suppression() {
        let source = "<!-- fallow-ignore-next-line complexity -->\n@if (enabled) { <p /> }\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 2);
        assert_eq!(
            suppressions[0].target_token().as_deref(),
            Some("complexity")
        );
    }

    #[test]
    fn parse_multiple_suppressions_on_adjacent_lines() {
        let source = "// fallow-ignore-next-line unused-export\n// fallow-ignore-next-line unused-type\nexport const foo = 1;\nexport type Bar = string;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 2);
        assert_eq!(suppressions[0].line, 2);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert_eq!(suppressions[1].line, 3);
        assert_eq!(
            suppressions[1].finding_kind_target(),
            Some(Rule::UnusedType)
        );
    }

    #[test]
    fn parse_file_wide_and_next_line_combined() {
        let source = "// fallow-ignore-file unused-file\n// fallow-ignore-next-line unused-export\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 2);
        assert_eq!(suppressions[0].line, 0);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedFile)
        );
        assert_eq!(suppressions[1].line, 3);
        assert_eq!(
            suppressions[1].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_suppression_all_finding_kinds() {
        let kinds = [
            ("unused-file", Rule::UnusedFile),
            ("unused-export", Rule::UnusedExport),
            ("unused-type", Rule::UnusedType),
            ("unused-dependency", Rule::UnusedDependency),
            ("unused-dev-dependency", Rule::UnusedDevDependency),
            ("unused-enum-member", Rule::UnusedEnumMember),
            ("unused-class-member", Rule::UnusedClassMember),
            ("unresolved-import", Rule::UnresolvedImport),
            ("unlisted-dependency", Rule::UnlistedDependency),
            ("duplicate-export", Rule::DuplicateExport),
            ("duplicate-export-alias", Rule::DuplicateExportAlias),
            ("code-duplication", Rule::CodeDuplication),
            ("circular-dependency", Rule::CircularDependency),
        ];
        for (token, expected_kind) in &kinds {
            let source = format!("// fallow-ignore-file {token}\nexport const foo = 1;\n");
            let suppressions = parse_suppressions_from_source(&source).suppressions;
            assert_eq!(suppressions.len(), 1, "Expected 1 suppression for {token}");
            assert_eq!(suppressions[0].finding_kind_target(), Some(*expected_kind));
        }
    }

    #[test]
    fn unknown_single_word_in_a_block_comment_has_a_finding() {
        let source = "/* fallow-ignore-next-line typo */\nexport const x = 1;";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(parsed.suppressions.is_empty());
            assert_eq!(parsed.unknown_kinds.len(), 1);
            assert_eq!(parsed.unknown_kinds[0].token, "typo");
        }
    }

    #[test]
    fn retired_tokens_do_not_hide_the_valid_target() {
        let parsed = parse_suppressions_from_source(
            "/* fallow-ignore-next-line circular-dependencies, unused-export, policy-violations:team/no-log */\nexport const x = 1;",
        );
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert_eq!(parsed.unknown_kinds.len(), 2);
        assert_eq!(parsed.unknown_kinds[0].token, "circular-dependencies");
        assert_eq!(
            parsed.unknown_kinds[1].token,
            "policy-violations:team/no-log"
        );
    }

    #[test]
    fn parse_no_suppression_comments() {
        let source = "// regular comment\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert!(suppressions.is_empty());
    }

    #[test]
    fn parse_suppression_not_at_line_start_ignored() {
        let source = "export const foo = 1; // fallow-ignore-file\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert!(
            suppressions.is_empty(),
            "Inline comment after code should not be parsed as suppression"
        );
    }

    #[test]
    fn parse_block_comment_without_closing_ignored() {
        let source = "/* fallow-ignore-file\nexport const foo = 1;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert!(suppressions.is_empty());
    }

    #[test]
    fn byte_offset_to_line_beyond_source() {
        assert_eq!(byte_offset_to_line("abc\n", 100), 2);
    }

    #[test]
    fn parse_oxc_block_comment_suppression() {
        use oxc_allocator::Allocator;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let source = "/* fallow-ignore-file unused-file */\nexport const foo = 1;\n";
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();

        let suppressions = parse_suppressions(&parser_return.program.comments, source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(suppressions[0].line, 0);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::UnusedFile)
        );
    }

    #[test]
    fn parse_oxc_multiline_block_comment_suppresses_line_after_comment_end() {
        use oxc_allocator::Allocator;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let source = "/* fallow-ignore-next-line unused-export\n   kept for the legacy import path */\nexport const foo = 1;\n";
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();

        let parsed = parse_suppressions(&parser_return.program.comments, source);
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(
            parsed.suppressions[0].line, 3,
            "suppression must land on the line after `*/`, not inside the comment"
        );
        assert_eq!(parsed.suppressions[0].comment_line, 1);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert!(
            parsed.unknown_kinds.is_empty(),
            "prose after the marker line must not be tokenized into unknown kinds"
        );
    }

    #[test]
    fn parse_oxc_unknown_kind_surfaces_as_unknown() {
        use oxc_allocator::Allocator;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let source = "// fallow-ignore-next-line nonexistent-kind\nexport const foo = 1;\n";
        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();

        let parsed = parse_suppressions(&parser_return.program.comments, source);
        assert!(parsed.suppressions.is_empty());
        assert_eq!(parsed.unknown_kinds.len(), 1);
        assert_eq!(parsed.unknown_kinds[0].token, "nonexistent-kind");
    }

    fn parse_oxc(source: &str) -> ParsedSuppressions {
        use oxc_allocator::Allocator;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let allocator = Allocator::default();
        let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();
        parse_suppressions(&parser_return.program.comments, source)
    }

    #[test]
    fn parse_oxc_single_line_jsdoc_next_line_suppression() {
        let parsed =
            parse_oxc("/** fallow-ignore-next-line unused-export */\nexport const foo = 1;\n");
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 2);
        assert_eq!(parsed.suppressions[0].comment_line, 1);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert!(parsed.unknown_kinds.is_empty());
    }

    #[test]
    fn parse_oxc_multi_line_jsdoc_marker_after_prose() {
        let parsed = parse_oxc(
            "/**\n * Kept for the legacy import path.\n * fallow-ignore-next-line unused-export -- legacy\n * More prose.\n */\nexport const foo = 1;\n",
        );
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 6);
        assert_eq!(parsed.suppressions[0].comment_line, 3);
        assert_eq!(parsed.suppressions[0].reason.as_deref(), Some("legacy"));
        assert!(
            parsed.unknown_kinds.is_empty(),
            "prose lines must not be tokenized into unknown kinds"
        );
    }

    #[test]
    fn parse_oxc_jsdoc_file_suppression() {
        let parsed = parse_oxc("/** fallow-ignore-file unused-export */\nexport const foo = 1;\n");
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 0);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
    }

    #[test]
    fn parse_oxc_line_comment_marker_after_text_ignored() {
        let parsed =
            parse_oxc("// see fallow-ignore-next-line unused-export\nexport const foo = 1;\n");
        assert!(parsed.suppressions.is_empty());
        assert!(parsed.unknown_kinds.is_empty());
    }

    #[test]
    fn parse_oxc_jsdoc_marker_inside_prose_ignored() {
        let parsed = parse_oxc(
            "/** Do not use fallow-ignore-next-line here */\nexport const foo = 1;\n/**\n * Do not use fallow-ignore-file here.\n */\nexport const bar = 2;\n",
        );
        assert!(parsed.suppressions.is_empty());
        assert!(parsed.unknown_kinds.is_empty());
    }

    #[test]
    fn parse_source_single_line_jsdoc_suppressions() {
        let parsed = parse_suppressions_from_source(
            "/** fallow-ignore-file code-duplication */\n/** fallow-ignore-next-line unused-export */\nexport const foo = 1;\n",
        );
        assert_eq!(parsed.suppressions.len(), 2);
        assert_eq!(parsed.suppressions[0].line, 0);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::CodeDuplication)
        );
        assert_eq!(parsed.suppressions[1].line, 3);
        assert_eq!(
            parsed.suppressions[1].finding_kind_target(),
            Some(Rule::UnusedExport)
        );
        assert!(parsed.unknown_kinds.is_empty());
    }

    #[test]
    fn parse_source_multi_line_jsdoc_file_suppression() {
        let parsed = parse_suppressions_from_source(
            "/**\n * fallow-ignore-file code-duplication\n */\nexport const foo = 1;\n",
        );
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 0);
        assert_eq!(parsed.suppressions[0].comment_line, 2);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::CodeDuplication)
        );
    }

    #[test]
    fn parse_source_multi_line_jsdoc_next_line_targets_line_after_close() {
        let parsed = parse_suppressions_from_source(
            "/**\n * Kept for the legacy path.\n * fallow-ignore-next-line unused-export\n */\nexport const foo = 1;\n",
        );
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].line, 5);
        assert_eq!(parsed.suppressions[0].comment_line, 3);
        assert!(parsed.unknown_kinds.is_empty());
    }

    #[test]
    fn parse_source_block_comment_with_code_after_close_is_scanned_once() {
        let parsed = parse_suppressions_from_source(
            "/*\n * fallow-ignore-next-line unused-export\n */\nexport const foo = 1;\n// fallow-ignore-next-line unused-type\nexport type Bar = 1;\n",
        );
        let lines: Vec<u32> = parsed.suppressions.iter().map(|s| s.line).collect();
        assert_eq!(lines, vec![4, 6]);
    }

    #[test]
    fn jsdoc_wrapped_prose_line_is_not_a_marker() {
        let source = "/**\n * Use the comment below to hide a finding:\n * fallow-ignore-next-line is how you hide a finding.\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(parsed.suppressions.is_empty(), "{:?}", parsed.suppressions);
            assert!(
                parsed.unknown_kinds.is_empty(),
                "{:?}",
                parsed.unknown_kinds
            );
        }
    }

    #[test]
    fn jsdoc_distinguishes_comma_lists_from_prose() {
        let source = "/**\n * fallow-ignore-next-line comments, when present, need a reason.\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(parsed.suppressions.is_empty());
            assert!(parsed.unknown_kinds.is_empty());
        }
        let source =
            "/**\n * fallow-ignore-next-line unused-exports, unknown\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            let names: Vec<_> = parsed
                .unknown_kinds
                .iter()
                .map(|kind| kind.token.as_str())
                .collect();
            assert_eq!(names, ["unused-exports", "unknown"]);
        }
    }

    #[test]
    fn jsdoc_marker_reason_prose_does_not_fail_the_target_rule() {
        // The reason text after `--` is prose. Without the `--` split, its
        // words fail the finding-kind shape and the line is not a marker.
        let source = "/**\n * fallow-ignore-next-line unused-export -- kept for the legacy path, see notes.\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert_eq!(parsed.suppressions.len(), 1);
            assert_eq!(
                parsed.suppressions[0].finding_kind_target(),
                Some(Rule::UnusedExport)
            );
            assert_eq!(
                parsed.suppressions[0].reason.as_deref(),
                Some("kept for the legacy path, see notes.")
            );
            assert!(parsed.unknown_kinds.is_empty());
        }

        let parsed = parse_oxc(
            "/**\n * fallow-ignore-next-line -- kept for the legacy path\n */\nexport const foo = 1;\n",
        );
        assert_eq!(parsed.suppressions.len(), 1);
        assert_eq!(parsed.suppressions[0].target, None);
        assert_eq!(
            parsed.suppressions[0].reason.as_deref(),
            Some("kept for the legacy path")
        );
    }

    #[test]
    fn jsdoc_prose_line_with_hyphenated_first_word_is_not_a_marker() {
        let source = "/**\n * Cache keys follow the\n * fallow-ignore-next-line well-known pattern for caches.\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(parsed.suppressions.is_empty(), "{:?}", parsed.suppressions);
            assert!(
                parsed.unknown_kinds.is_empty(),
                "{:?}",
                parsed.unknown_kinds
            );
        }
    }

    #[test]
    fn jsdoc_marker_with_typo_kind_still_warns() {
        let source = "/**\n * fallow-ignore-next-line unused-exprt\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            let tokens: Vec<&str> = parsed
                .unknown_kinds
                .iter()
                .map(|u| u.token.as_str())
                .collect();
            assert_eq!(tokens, vec!["unused-exprt"]);
        }
    }

    #[test]
    fn source_scan_unclosed_opener_in_string_keeps_later_marker() {
        let source = "const glob = `\n/* glob\n`;\n// fallow-ignore-file code-duplication\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert_eq!(parsed.suppressions.len(), 1, "{:?}", parsed.suppressions);
        assert_eq!(parsed.suppressions[0].line, 0);
        assert_eq!(parsed.suppressions[0].comment_line, 4);
        assert_eq!(
            parsed.suppressions[0].finding_kind_target(),
            Some(Rule::CodeDuplication)
        );
    }

    #[test]
    fn source_scan_comment_shape_in_string_is_not_a_marker() {
        let source = "const doc = `\n/* start\n * fallow-ignore-file code-duplication\n */\n`;\nexport const foo = 1;\n";
        let parsed = parse_suppressions_from_source(source);
        assert!(parsed.suppressions.is_empty(), "{:?}", parsed.suppressions);
    }

    #[test]
    fn source_scan_unclosed_block_mid_file_keeps_later_line_marker() {
        let source = "export const a = 1;\n/**\n * never closed\n// fallow-ignore-next-line unused-export\nexport const b = 2;\n";
        let parsed = parse_suppressions_from_source(source);
        assert_eq!(parsed.suppressions.len(), 1, "{:?}", parsed.suppressions);
        assert_eq!(parsed.suppressions[0].line, 5);
        assert_eq!(parsed.suppressions[0].comment_line, 4);
    }

    #[test]
    fn source_scan_line_marker_inside_candidate_block_counts() {
        let source = "/**\n// fallow-ignore-next-line unused-export\nexport const b = 2;\nconst end = \"*/\";\n";
        let parsed = parse_suppressions_from_source(source);
        assert_eq!(parsed.suppressions.len(), 1, "{:?}", parsed.suppressions);
        assert_eq!(parsed.suppressions[0].line, 3);
        assert_eq!(parsed.suppressions[0].comment_line, 2);
    }

    #[test]
    fn jsdoc_block_with_two_marker_lines_records_both() {
        let source = "/**\n * fallow-ignore-file code-duplication\n * fallow-ignore-next-line unused-export\n */\nexport const foo = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            let found: Vec<(u32, Option<Rule>)> = parsed
                .suppressions
                .iter()
                .map(|s| (s.line, s.finding_kind_target()))
                .collect();
            assert_eq!(
                found,
                vec![
                    (0, Some(Rule::CodeDuplication)),
                    (5, Some(Rule::UnusedExport)),
                ]
            );
        }
    }

    #[test]
    fn line_comment_does_not_strip_stars() {
        let source = "//* fallow-ignore-next-line unused-export\nexport const foo = 1;\n// fallow-ignore-next-line unused-export*\nexport const bar = 1;\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(parsed.suppressions.is_empty(), "{:?}", parsed.suppressions);
            let tokens: Vec<&str> = parsed
                .unknown_kinds
                .iter()
                .map(|u| u.token.as_str())
                .collect();
            assert_eq!(tokens, vec!["unused-export*"]);
        }
    }

    #[test]
    fn duplicate_export_token_does_not_suppress_alias_kind() {
        let source = "// fallow-ignore-next-line duplicate-export\nexport default a;\n";
        let suppressions = parse_suppressions_from_source(source).suppressions;
        assert_eq!(suppressions.len(), 1);
        assert_eq!(
            suppressions[0].finding_kind_target(),
            Some(Rule::DuplicateExport)
        );
        assert!(!suppressions[0].matches_finding_kind(2, Rule::DuplicateExportAlias));
    }

    #[test]
    fn tight_jsdoc_closing_stars_strip_without_breaking_scope_wildcard() {
        let source = "/** fallow-ignore-file**/\n/** fallow-ignore-next-line unused-export**/\nexport const a = 1;\n/* fallow-ignore-next-line policy-violation:banned-dependencies/@legacy/* */\nimport '@legacy/x';\n";
        for parsed in [parse_oxc(source), parse_suppressions_from_source(source)] {
            assert!(
                parsed.unknown_kinds.is_empty(),
                "unexpected unknown kinds: {:?}",
                parsed.unknown_kinds
            );
            assert_eq!(parsed.suppressions.len(), 3, "{:?}", parsed.suppressions);
            assert_eq!(parsed.suppressions[0].line, 0);
            assert_eq!(
                parsed.suppressions[1].finding_kind_target(),
                Some(Rule::UnusedExport)
            );
            assert!(parsed.suppressions[2].matches_policy_rule(
                5,
                "banned-dependencies",
                "@legacy/*"
            ));
        }
    }
}
