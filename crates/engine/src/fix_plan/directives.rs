//! Directive comments above removed code.
//!
//! A comment such as `// @ts-expect-error` or `// eslint-disable-next-line`
//! applies to the code after it. When that code goes, the comment applies to
//! the next kept code. There it hides an error or is itself an error, so the
//! plan removes the comment together with the code.
//!
//! The parser gives the comments. Text in a string, in a regular expression
//! or inside another comment is not a directive.

use std::ops::Range;
use std::path::Path;

use rustc_hash::FxHashSet;

use super::SourceEdit;
use crate::source_edits::script_blocks;

/// Remove each directive comment that applies only to code that `edits`
/// remove: with a new deletion, or from the replacement of the edit that
/// writes the comment again.
pub(super) fn remove_orphaned_directives(path: &Path, content: &str, edits: &mut Vec<SourceEdit>) {
    // A statement can go in several edits, and an edit that removes full
    // lines can touch an edit of the next kept line. So read the joined
    // ranges and also each edit alone.
    let alone = edits
        .iter()
        .filter(|edit| edit.removes_its_range())
        .map(|edit| edit.start..edit.end);
    let mut line_starts: Vec<usize> = removed_ranges(edits)
        .into_iter()
        .chain(alone)
        .filter_map(|range| removed_lines_start(content, &range))
        .collect();
    if line_starts.is_empty() {
        return;
    }
    line_starts.sort_unstable();
    line_starts.dedup();
    let comments = Comments::parse(path, content);
    let directives: Vec<Directive> = line_starts
        .into_iter()
        .flat_map(|start| comments.directives_above(content, start))
        .collect();
    // The queue accepts no overlap of two edits when one of them writes text.
    let mut rewrites: Vec<&mut SourceEdit> = edits
        .iter_mut()
        .filter(|edit| !edit.is_deletion())
        .collect();
    rewrites.sort_by_key(|edit| edit.start);
    let mut deletions = Vec::new();
    for directive in directives {
        let before_end = rewrites.partition_point(|edit| edit.start < directive.range.end);
        let rewrite = before_end
            .checked_sub(1)
            .and_then(|last| rewrites.get_mut(last))
            .filter(|edit| directive.range.start < edit.end);
        if let Some(edit) = rewrite {
            remove_from_end(&mut edit.replacement, &content[directive.comment]);
        } else {
            deletions.push(SourceEdit {
                start: directive.range.start,
                end: directive.range.end,
                replacement: String::new(),
            });
        }
    }
    edits.extend(deletions);
}

/// Remove `comment` and the white space in front of it from the end of
/// `text`. The removed code comes directly after the comment, so an edit that
/// writes the comment again has it at the end.
fn remove_from_end(text: &mut String, comment: &str) {
    let end = text.trim_end().len();
    if let Some(before) = text[..end].strip_suffix(comment) {
        let start = before.trim_end().len();
        text.replace_range(start..end, "");
    }
}

/// The ranges whose code `edits` remove, sorted, with neighbours joined.
fn removed_ranges(edits: &[SourceEdit]) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = edits
        .iter()
        .filter(|edit| edit.removes_its_range())
        .map(|edit| edit.start..edit.end)
        .collect();
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut joined: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

/// The start of the first line whose code `range` removes, or `None` when
/// other code stays on the first or the last line of the range, or when the
/// range holds only the keywords in front of a declaration.
fn removed_lines_start(content: &str, range: &Range<usize>) -> Option<usize> {
    let removed = content.get(range.clone())?;
    let code = removed.trim();
    if code
        .split_whitespace()
        .all(|word| matches!(word, "export" | "default"))
    {
        return None;
    }
    let code_start = range.start + (removed.len() - removed.trim_start().len());
    let line_start = line_start_of(content, code_start);
    let code_end = range.start + removed.trim_end().len();
    let rest_of_line = content[code_end..].split('\n').next().unwrap_or_default();
    (content[line_start..code_start].trim().is_empty() && rest_of_line.trim().is_empty())
        .then_some(line_start)
}

/// A comment that applies to the code after it.
pub(super) struct Directive {
    /// The bytes to remove: the full lines of the comment with the last line
    /// ending, or only the comment when other text is on these lines.
    pub(super) range: Range<usize>,
    /// The bytes of the comment.
    comment: Range<usize>,
    /// True for `@ts-expect-error`, which is itself an error when the code
    /// after it has no error.
    pub(super) expects_error: bool,
}

/// The comments of one text, sorted, without white space at their ends.
#[derive(Default)]
pub(super) struct Comments(Vec<Range<usize>>);

impl Comments {
    /// `ranges` must be sorted and must not overlap.
    pub(super) fn from_sorted(ranges: Vec<Range<usize>>) -> Self {
        Self(ranges)
    }

    /// The comments in the scripts of a file. A file without the text of a
    /// directive needs no parse and gives no comments.
    pub(super) fn parse(path: &Path, content: &str) -> Self {
        if !["@ts-", "ignore", "next-line"]
            .iter()
            .any(|part| content.contains(part))
        {
            return Self::default();
        }
        let mut comments = Vec::new();
        for block in script_blocks(path, content).unwrap_or_default() {
            let text = block.text.as_ref();
            let offset = block.offset as usize;
            let found = fallow_extract::parse_bounded(text, || {
                let allocator = oxc_allocator::Allocator::default();
                let parsed = oxc_parser::Parser::new(&allocator, text, block.source_type).parse();
                parsed
                    .program
                    .comments
                    .iter()
                    .filter_map(|comment| {
                        let start = comment.span.start as usize;
                        let code = text.get(start..comment.span.end as usize)?;
                        Some(offset + start..offset + start + code.trim_end().len())
                    })
                    .collect::<Vec<_>>()
            });
            comments.extend(found.into_iter().flatten());
        }
        comments.sort_by_key(|comment| comment.start);
        Self(comments)
    }

    /// The directive comments of `text` above the code line that starts at
    /// byte `line_start`, nearest first. Only white space and comments stand
    /// between such a comment and the line. TypeScript also applies its
    /// directives across blank lines, and the other tools do not.
    pub(super) fn directives_above(&self, text: &str, line_start: usize) -> Vec<Directive> {
        let mut found = Vec::new();
        let mut after_blank = false;
        let mut position = line_start;
        let count = self.0.partition_point(|comment| comment.start < line_start);
        for (index, comment) in self.0[..count].iter().enumerate().rev() {
            let Some(gap) = text.get(comment.end..position) else {
                break;
            };
            if !gap.trim().is_empty() {
                break;
            }
            after_blank |= gap.matches('\n').count() > 1;
            position = comment.start;
            let Some(kind) = directive_kind(&text[comment.clone()]) else {
                continue;
            };
            let applies = match kind {
                DirectiveKind::ExpectError | DirectiveKind::TypeScriptIgnore => true,
                DirectiveKind::NextLine => !after_blank,
                // After code, this directive applies to the code on its line.
                DirectiveKind::NextNode => !after_blank && !self.follows_code(text, index),
            };
            if applies {
                found.push(Directive {
                    range: removal_range(text, comment),
                    comment: comment.clone(),
                    expects_error: kind == DirectiveKind::ExpectError,
                });
            }
        }
        found
    }

    /// The 0-based line of the first code after each `@ts-expect-error`
    /// comment of `text`.
    pub(super) fn lines_that_expect_an_error(&self, text: &str) -> FxHashSet<usize> {
        let mut lines = FxHashSet::default();
        let mut line = 0;
        let mut counted = 0;
        let mut expects_error = false;
        for (index, comment) in self.0.iter().enumerate() {
            expects_error |=
                directive_kind(&text[comment.clone()]) == Some(DirectiveKind::ExpectError);
            let next = self.0.get(index + 1).map_or(text.len(), |next| next.start);
            let gap = &text[comment.end..next];
            let code = gap.trim_start();
            if !expects_error || code.is_empty() {
                continue;
            }
            let code_start = next - code.len();
            line += text[counted..code_start].matches('\n').count();
            counted = code_start;
            lines.insert(line);
            expects_error = false;
        }
        lines
    }

    /// True when code stands in front of the comment on its first line.
    fn follows_code(&self, text: &str, index: usize) -> bool {
        let mut position = self.0[index].start;
        let line_start = line_start_of(text, position);
        for comment in self.0[..index].iter().rev() {
            if comment.end <= line_start || !text[comment.end..position].trim().is_empty() {
                break;
            }
            position = comment.start;
        }
        text.get(line_start..position)
            .is_some_and(|before| !before.trim().is_empty())
    }
}

/// The bytes to remove with `comment`.
fn removal_range(text: &str, comment: &Range<usize>) -> Range<usize> {
    let line_start = line_start_of(text, comment.start);
    let line_end = text[comment.end..]
        .find('\n')
        .map_or(text.len(), |newline| comment.end + newline + 1);
    let before = text[line_start..comment.start].trim_end();
    let after = &text[comment.end..line_end];
    if !before.trim().is_empty() {
        line_start + before.len()..comment.end
    } else if after.trim().is_empty() {
        line_start..line_end
    } else {
        comment.start..comment.end + (after.len() - after.trim_start().len())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirectiveKind {
    /// `@ts-expect-error`.
    ExpectError,
    /// `@ts-ignore`.
    TypeScriptIgnore,
    /// A directive of another tool for the next line.
    NextLine,
    /// A directive of another tool for the next statement or member.
    NextNode,
}

/// The directives of other tools that apply to the code after them.
const DIRECTIVES: &[(&str, DirectiveKind)] = &[
    ("fallow-ignore-next-line", DirectiveKind::NextLine),
    (
        "fallow-override-threshold-next-line",
        DirectiveKind::NextLine,
    ),
    ("eslint-disable-next-line", DirectiveKind::NextLine),
    ("oxlint-disable-next-line", DirectiveKind::NextLine),
    ("tslint:disable-next-line", DirectiveKind::NextLine),
    ("cspell:disable-next-line", DirectiveKind::NextLine),
    ("Stryker disable next-line", DirectiveKind::NextLine),
    ("biome-ignore", DirectiveKind::NextNode),
    ("deno-lint-ignore", DirectiveKind::NextNode),
    ("deno-fmt-ignore", DirectiveKind::NextNode),
    ("dprint-ignore", DirectiveKind::NextNode),
    ("oxfmt-ignore", DirectiveKind::NextNode),
    ("prettier-ignore", DirectiveKind::NextNode),
    ("istanbul ignore next", DirectiveKind::NextNode),
    ("c8 ignore next", DirectiveKind::NextNode),
    ("v8 ignore next", DirectiveKind::NextNode),
];

/// The kind of the comment `comment`, or `None` for other text.
fn directive_kind(comment: &str) -> Option<DirectiveKind> {
    let body = comment.strip_suffix("*/").unwrap_or(comment);
    // A directive starts a line. A block comment can have a `*` in front.
    let mut lines = body
        .lines()
        .map(|line| {
            line.trim_start_matches(|it: char| matches!(it, '/' | '*' | '!') || it.is_whitespace())
        })
        .filter(|line| !line.is_empty());
    // TypeScript reads the last line of a block comment.
    let last_line = lines.clone().next_back()?;
    if last_line.starts_with("@ts-expect-error") {
        return Some(DirectiveKind::ExpectError);
    }
    if last_line.starts_with("@ts-ignore") {
        return Some(DirectiveKind::TypeScriptIgnore);
    }
    lines.find_map(|line| {
        DIRECTIVES.iter().find_map(|(name, kind)| {
            let rest = line.strip_prefix(name)?;
            // `biome-ignore-all` applies to the file, and `c8 ignore next 3`
            // applies to more lines than the removed code can have.
            let other_directive = rest
                .starts_with(|next: char| next == '-' || next.is_alphanumeric())
                || rest
                    .trim_start()
                    .starts_with(|next: char| next.is_ascii_digit());
            (!other_directive).then_some(*kind)
        })
    })
}

fn line_start_of(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |newline| newline + 1)
}

#[cfg(test)]
#[path = "directives_tests.rs"]
mod tests;
