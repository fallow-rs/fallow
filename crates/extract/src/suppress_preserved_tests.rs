//! Tests for markers in preserved block comments (`/*! ... */`).
//!
//! Minifiers keep a `/*!` comment, so projects use it for license headers.
//! A marker in it works the same way as in a `/* */` comment (issue #5954).

use super::*;

fn parse_oxc(source: &str) -> ParsedSuppressions {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let parser_return = Parser::new(&allocator, source, SourceType::mjs()).parse();
    parse_suppressions(&parser_return.program.comments, source)
}

/// Both parsers, so each test covers the AST path and the line scanner.
fn both(source: &str) -> [ParsedSuppressions; 2] {
    [parse_oxc(source), parse_suppressions_from_source(source)]
}

fn targets(parsed: &ParsedSuppressions) -> Vec<(u32, u32, Option<IssueKind>)> {
    parsed
        .suppressions
        .iter()
        .map(|s| (s.comment_line, s.line, s.issue_kind_target()))
        .collect()
}

#[test]
fn single_line_preserved_next_line_marker() {
    let source = "/*! fallow-ignore-next-line complexity */\nexport function f() {}\n";
    for parsed in both(source) {
        assert_eq!(targets(&parsed), vec![(1, 2, Some(IssueKind::Complexity))]);
        assert!(parsed.unknown_kinds.is_empty());
    }
}

#[test]
fn single_line_preserved_file_marker() {
    let source = "/*! fallow-ignore-file unused-export */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert_eq!(
            targets(&parsed),
            vec![(1, 0, Some(IssueKind::UnusedExport))]
        );
    }
}

#[test]
fn single_line_preserved_marker_without_space() {
    let source = "/*!fallow-ignore-next-line unused-export*/\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert_eq!(
            targets(&parsed),
            vec![(1, 2, Some(IssueKind::UnusedExport))]
        );
    }
}

#[test]
fn multi_line_preserved_marker_on_opening_line() {
    let source = "/*! fallow-ignore-next-line unused-export\n * Kept for the legacy path.\n */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert_eq!(
            targets(&parsed),
            vec![(1, 4, Some(IssueKind::UnusedExport))]
        );
    }
}

#[test]
fn multi_line_preserved_marker_after_bare_opener() {
    let source = "/*!\n * fallow-ignore-file code-duplication\n */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert_eq!(
            targets(&parsed),
            vec![(2, 0, Some(IssueKind::CodeDuplication))]
        );
    }
}

#[test]
fn preserved_range_markers_pair() {
    let source = "/*! fallow-ignore-start code-duplication */\nconst a = 1;\n/*! fallow-ignore-end code-duplication */\n";
    for parsed in both(source) {
        assert!(parsed.range_problems.is_empty());
        let ranges: Vec<_> = parsed
            .suppressions
            .iter()
            .filter_map(|s| s.range_end_line().map(|end| (s.comment_line, s.line, end)))
            .collect();
        assert_eq!(ranges, vec![(1, 2, 3)]);
    }
}

#[test]
fn preserved_range_marker_that_shares_its_line_is_reported() {
    let source = "const a = 1; /*! fallow-ignore-start code-duplication */\nconst b = 2;\n";
    for parsed in both(source) {
        assert!(parsed.suppressions.is_empty());
        let problems: Vec<_> = parsed
            .range_problems
            .iter()
            .map(|problem| (problem.line, problem.kind))
            .collect();
        assert_eq!(
            problems,
            vec![(1, RangeMarkerProblemKind::NotOwnLine)],
            "a shared-line range marker must be reported, not dropped"
        );
    }
}

#[test]
fn preserved_license_header_is_not_a_marker() {
    let source = "/*!\n * my-lib v1.0.0\n * @license MIT\n * Do not use fallow-ignore-file here.\n */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert!(parsed.suppressions.is_empty());
        assert!(parsed.unknown_kinds.is_empty());
    }
}

#[test]
fn bang_inside_a_comment_line_does_not_start_a_marker() {
    let source = "/**\n * ! fallow-ignore-next-line unused-export\n */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert!(
            parsed.suppressions.is_empty(),
            "only the `/*!` opener strips the `!`"
        );
    }
}

#[test]
fn multi_line_preserved_marker_with_crlf_line_ends() {
    let source =
        "/*!\r\n * fallow-ignore-next-line unused-export\r\n */\r\nexport const foo = 1;\r\n";
    for parsed in both(source) {
        assert_eq!(
            targets(&parsed),
            vec![(2, 4, Some(IssueKind::UnusedExport))]
        );
    }
}

#[test]
fn second_bang_after_opener_is_not_stripped() {
    let source = "/*!! fallow-ignore-next-line unused-export */\nexport const foo = 1;\n";
    for parsed in both(source) {
        assert!(parsed.suppressions.is_empty());
    }
}

#[test]
fn preserved_threshold_override_marker() {
    let source = "/*! fallow-override-threshold-next-line maxCognitive=40 -- legacy parser */\nfunction parse() {}\n";
    for parsed in both(source) {
        assert!(parsed.inline_thresholds.problems.is_empty());
        let lines: Vec<_> = parsed
            .inline_thresholds
            .entries
            .iter()
            .map(|entry| (entry.comment_line, entry.line, entry.max_cognitive))
            .collect();
        assert_eq!(lines, vec![(1, 2, Some(40))]);
    }
}
