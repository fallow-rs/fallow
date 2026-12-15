//! The place of the targets of each file and next-line suppression marker,
//! for a tool that rewrites the target tokens.
//!
//! The analysis reads the markers of a JavaScript or TypeScript file from the
//! comments of the parser, and the markers of other files from a line scan.
//! A rewrite must not change text that only looks like a comment, so a
//! marker of the line scan counts as confirmed only inside a parsed script
//! comment, or on a line that holds one whole `<!-- -->` or `/* */` comment.

use std::ops::Range;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_parser::Parser;

use crate::source_map::{ExtractionResult, ScriptSection};
use crate::suppress::{LineMarkerAt, ParsedSuppressions, parse_suppressions};
use crate::suppress_literals::{parse_suppressions_for_file, script_sections_for_path};

/// One `fallow-ignore-next-line` or `fallow-ignore-file` marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuppressionMarker {
    /// 1-based line of the marker comment.
    pub line: u32,
    /// Byte offset of the target text.
    pub offset: usize,
    /// The byte range of the target text that the analysis reads. `None` when
    /// no parser confirms that the marker is in a comment.
    pub targets: Option<Range<usize>>,
}

/// The file and next-line suppression markers of the file at `path`.
#[must_use]
pub fn suppression_markers_for_file(path: &Path, source: &str) -> Vec<SuppressionMarker> {
    if !source.contains("fallow-ignore-") {
        return Vec::new();
    }
    let sections = script_sections_for_path(path, source);
    if let [section] = sections.as_slice()
        && is_whole_file(section, source)
    {
        let Some(parsed) = crate::parse_bounded(source, || {
            let allocator = Allocator::default();
            let program = Parser::new(&allocator, source, section.source_type).parse();
            parse_suppressions(&program.program.comments, source)
        }) else {
            return Vec::new();
        };
        return markers(source, &parsed, |_| true);
    }
    let comments = section_comment_spans(&sections);
    let parsed = parse_suppressions_for_file(path, source);
    markers(source, &parsed, |marker| {
        let offset = marker.offset as usize;
        comments
            .iter()
            .any(|span| span.start < offset && offset < span.end)
            || is_one_comment_line(source, offset)
    })
}

fn is_whole_file(section: &ScriptSection, source: &str) -> bool {
    section.extraction.body.len() == source.len()
}

fn markers(
    source: &str,
    parsed: &ParsedSuppressions,
    confirmed: impl Fn(&LineMarkerAt) -> bool,
) -> Vec<SuppressionMarker> {
    parsed
        .line_markers
        .iter()
        .filter(|marker| is_ignore_marker(source, marker.offset as usize))
        .map(|marker| SuppressionMarker {
            line: marker.comment_line,
            offset: marker.offset as usize,
            targets: confirmed(marker).then(|| target_range(source, marker)),
        })
        .collect()
}

/// A `fallow-override-threshold-next-line` marker has no rule tokens.
fn is_ignore_marker(source: &str, offset: usize) -> bool {
    let before = source.get(..offset).unwrap_or_default().trim_end();
    before.ends_with("fallow-ignore-next-line") || before.ends_with("fallow-ignore-file")
}

/// The target text of `marker`, cut at the first line terminator.
fn target_range(source: &str, marker: &LineMarkerAt) -> Range<usize> {
    let start = marker.offset as usize;
    let end = (start + marker.len as usize).min(source.len());
    let text = source.get(start..end).unwrap_or_default();
    let cut = text
        .find(['\n', '\r', '\u{2028}', '\u{2029}'])
        .unwrap_or(text.len());
    start..start + cut
}

/// The spans of the comments of the inline scripts, as byte ranges in the
/// file.
fn section_comment_spans(sections: &[ScriptSection]) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    for section in sections {
        let body = section.extraction.body.as_str();
        let found = crate::parse_bounded(body, || comment_spans(section, &section.extraction))
            .unwrap_or_default();
        spans.extend(found);
    }
    spans
}

fn comment_spans(section: &ScriptSection, extraction: &ExtractionResult) -> Vec<Range<usize>> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &extraction.body, section.source_type).parse();
    parsed
        .program
        .comments
        .iter()
        .map(|comment| {
            let span = extraction.remap_span(comment.span);
            span.start as usize..span.end as usize
        })
        .collect()
}

/// Whether the line at `offset` holds one whole `<!-- -->` or `/* */`
/// comment and nothing else.
fn is_one_comment_line(source: &str, offset: usize) -> bool {
    let start = source[..offset].rfind('\n').map_or(0, |at| at + 1);
    let end = source[offset..]
        .find('\n')
        .map_or(source.len(), |at| offset + at);
    let line = source[start..end].trim();
    [("<!--", "-->"), ("/*", "*/")].iter().any(|(open, close)| {
        line.strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(close))
            .is_some_and(|body| !body.contains(close))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(path: &str, source: &str) -> Vec<(u32, Option<String>)> {
        suppression_markers_for_file(Path::new(path), source)
            .into_iter()
            .map(|marker| {
                (
                    marker.line,
                    marker.targets.map(|range| source[range].to_owned()),
                )
            })
            .collect()
    }

    #[test]
    fn script_markers_come_from_parser_comments() {
        let source = "\u{feff}foo(); // fallow-ignore-next-line unused-export\n\
            /** Prose first.\n * fallow-ignore-file unused-dev-deps**/\n\
            const a = <pre>\n// fallow-ignore-file coverage-gaps\n</pre>;\n\
            // fallow-ignore-file unused-file\rconsole.log(coverage_gaps);\n\
            const s = '// fallow-ignore-next-line unused-export';\n";
        assert_eq!(
            targets("a.tsx", source),
            vec![
                (1, Some("unused-export".into())),
                (3, Some("unused-dev-deps".into())),
                (7, Some("unused-file".into())),
            ]
        );
    }

    #[test]
    fn markup_markers_need_a_comment() {
        let source = "<!-- fallow-ignore-file coverage-gaps -->\n\
            <div title=\"\n// fallow-ignore-file coverage-gaps\n\"></div>\n\
            <script>\n// fallow-ignore-next-line unused-export -- kept\nexport const a = 1;\n</script>\n";
        assert_eq!(
            targets("a.vue", source),
            vec![
                (1, Some("coverage-gaps".into())),
                (3, None),
                (6, Some("unused-export -- kept".into())),
            ]
        );
    }

    #[test]
    fn stylesheet_markers_need_a_whole_comment_line() {
        let source = "/* fallow-ignore-file css-token-drift */\na { color: red; }\n";
        assert_eq!(
            targets("a.css", source),
            vec![(1, Some("css-token-drift".into()))]
        );
    }
}
