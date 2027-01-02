//! Rewrites of `export { ... }` list statements.
//!
//! A list statement can be on one line or span several lines. A formatter
//! puts each specifier on its own line when the list is longer than the print
//! width, and the analysis then reports each name on the line of its
//! specifier, not on the `export` line. The rewrite works on the full
//! statement text, so both layouts get the same result.

use super::directives::Comments;
use crate::import_bindings::{ModuleRequest, module_requests};
use rustc_hash::{FxHashMap, FxHashSet};

/// Upper bound on the number of lines of one export list statement. The scan
/// stops at this bound, so an unclosed brace cannot make it read a full file.
const MAX_STATEMENT_LINES: usize = 2000;

/// The line range of one export list statement (both ends inclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExportListStatement {
    pub(super) start_line: usize,
    pub(super) end_line: usize,
}

/// The new text of a list statement after the removal of some specifiers.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ListRewrite {
    /// No specifier is left: delete each line of the statement.
    DeleteStatement,
    /// Replace the statement lines with these lines.
    Replace(Vec<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ListRewriteOutcome {
    /// The requested names that the statement exports, so the rewrite
    /// removes them.
    pub(super) removed: Vec<String>,
    /// The local name of each removed specifier, once per specifier. Empty
    /// for a statement with a `from` clause, which binds no local name.
    pub(super) removed_locals: Vec<String>,
    /// The names of `removed` without a `type` modifier.
    unmarked: Vec<String>,
    pub(super) rewrite: ListRewrite,
    /// The module specifier when `rewrite` carries a bare import fallback
    /// that keeps the module load of a removed value re-export.
    module_load: Option<String>,
    /// True when the re-export carries `with` or `assert` import attributes,
    /// so its bare import fallback does not deduplicate against unattributed
    /// module loads.
    has_attributes: bool,
    /// The rewrite to use instead when an earlier statement already loads
    /// `module_load` or the removed names have no module to load.
    without_module_load: Option<ListRewrite>,
}

/// The export list statements of one file. Each statement is joined and
/// parsed once, however many of its names the analysis reports.
pub(super) struct ExportListIndex {
    by_start_line: FxHashMap<usize, Option<ParsedStatement>>,
    /// The lines below a `@ts-expect-error` comment.
    expects_error: FxHashSet<usize>,
}

struct ParsedStatement {
    statement: ExportListStatement,
    /// The statement lines, joined with `\n`.
    text: String,
    list: ParsedList,
}

impl ExportListIndex {
    /// An index for the file at `path` with the text `content`.
    pub(super) fn new(path: &std::path::Path, content: &str) -> Self {
        let expects_error = if content.contains("@ts-expect-error") {
            Comments::parse(path, content).lines_that_expect_an_error(content)
        } else {
            FxHashSet::default()
        };
        Self {
            by_start_line: FxHashMap::default(),
            expects_error,
        }
    }

    /// Find the export list statement that holds the specifier on `line_idx`.
    ///
    /// The nearest line at or above `line_idx` that starts with `export` must
    /// open a list statement whose closing brace is at or below `line_idx`.
    pub(super) fn statement_for_line(
        &mut self,
        lines: &[&str],
        line_idx: usize,
    ) -> Option<ExportListStatement> {
        let lower = line_idx.saturating_sub(MAX_STATEMENT_LINES);
        let start = (lower..=line_idx).rev().find(|start| {
            lines
                .get(*start)
                .is_some_and(|line| starts_with_export_keyword(line.trim_start()))
        })?;
        let statement = self
            .by_start_line
            .entry(start)
            .or_insert_with(|| parse_statement_at(lines, start))
            .as_ref()?
            .statement;
        (statement.end_line >= line_idx).then_some(statement)
    }

    /// Remove the specifiers that export one of `names` from `statement`.
    ///
    /// Returns `None` when the statement does not export any of `names`, or
    /// when no safe text edit exists. Examples: other code follows the
    /// statement on its last line and every specifier must go, or a
    /// `@ts-expect-error` comment applies to a statement that stays in a new
    /// form. The new form can have no error, and the comment is then an error.
    pub(super) fn rewrite(
        &self,
        statement: ExportListStatement,
        names: &[&str],
    ) -> Option<ListRewriteOutcome> {
        let parsed = self
            .by_start_line
            .get(&statement.start_line)?
            .as_ref()
            .filter(|parsed| parsed.statement == statement)?;
        rewrite_parsed(parsed, names).filter(|outcome| {
            !self.expects_error.contains(&statement.start_line)
                || outcome.rewrite == ListRewrite::DeleteStatement
        })
    }

    /// Delete each bare import of a rewrite when the module still loads at
    /// the same point of the module evaluation order without it:
    ///
    /// - an earlier statement loads the module, or an earlier rewrite keeps
    ///   a bare import of it;
    /// - the next module request after the statement loads the module. A
    ///   request of another module in between would then evaluate first, so
    ///   that case keeps the bare import.
    ///
    /// The check reads the file as it is after `rewrites` and
    /// `import_removals`. Also delete the bare import when `loads_no_module`
    /// says that the removed names and their module specifier have no module
    /// to load. `rewrites` is keyed by the first line of each statement.
    pub(super) fn drop_redundant_module_loads(
        &self,
        path: &std::path::Path,
        lines: &[&str],
        import_removals: &[super::exports::ImportRemoval],
        rewrites: &mut FxHashMap<usize, ListRewriteOutcome>,
        loads_no_module: impl Fn(&[String], &str) -> bool,
    ) {
        if rewrites
            .values()
            .all(|outcome| outcome.module_load.is_none())
        {
            return;
        }
        let requests = self.requests_after_fix(path, lines, import_removals, rewrites);
        let mut starts: Vec<usize> = rewrites.keys().copied().collect();
        starts.sort_unstable();
        let mut loaded: Vec<String> = Vec::new();
        for start in starts {
            let Some(outcome) = rewrites.get_mut(&start) else {
                continue;
            };
            let Some(source) = outcome.module_load.clone() else {
                continue;
            };
            let end = self.statement_range(start).map_or(start, |(_, end)| end);
            let redundant = loads_no_module(&outcome.unmarked, &source)
                || (!outcome.has_attributes
                    && (loaded.contains(&source)
                        || loads_before(&requests, start, &source)
                        || next_request_loads(&requests, end, &source)));
            if redundant && let Some(without) = outcome.without_module_load.take() {
                outcome.rewrite = without;
                outcome.module_load = None;
            } else if !outcome.has_attributes {
                loaded.push(source);
            }
        }
    }

    /// The module requests of the file after `rewrites` and
    /// `import_removals`, sorted by line. A rewrite that can keep a bare
    /// import adds a request that does not count as a load, because the bare
    /// import can still be dropped.
    fn requests_after_fix(
        &self,
        path: &std::path::Path,
        lines: &[&str],
        import_removals: &[super::exports::ImportRemoval],
        rewrites: &FxHashMap<usize, ListRewriteOutcome>,
    ) -> Vec<ModuleRequest> {
        let mut after: Vec<&str> = lines.to_vec();
        let mut pending: Vec<ModuleRequest> = Vec::new();
        for (start, outcome) in rewrites {
            let Some((first, last)) = self.statement_range(*start) else {
                continue;
            };
            let replacement = match (&outcome.module_load, &outcome.rewrite) {
                (Some(source), _) => {
                    pending.push(ModuleRequest {
                        line: first,
                        specifier: source.clone(),
                        loads_module: false,
                    });
                    None
                }
                (None, ListRewrite::Replace(replaced)) => Some(replaced.as_slice()),
                (None, ListRewrite::DeleteStatement) => None,
            };
            overlay(&mut after, first, last, replacement);
        }
        for removal in import_removals {
            overlay(
                &mut after,
                removal.start_line,
                removal.end_line,
                removal.replacement.as_deref(),
            );
        }
        let mut requests = module_requests(path, &after.join("\n"));
        requests.extend(pending);
        requests.sort_by_key(|request| request.line);
        requests
    }

    fn statement_range(&self, start: usize) -> Option<(usize, usize)> {
        let parsed = self.by_start_line.get(&start)?.as_ref()?;
        Some((parsed.statement.start_line, parsed.statement.end_line))
    }
}

/// Replace lines `first..=last` with `replacement`, or blank them for
/// `None`. Extra replacement lines are left out, so each other line keeps its
/// index.
fn overlay<'a>(
    lines: &mut [&'a str],
    first: usize,
    last: usize,
    replacement: Option<&'a [String]>,
) {
    let Some(slots) = lines.get_mut(first..=last.min(lines.len().saturating_sub(1))) else {
        return;
    };
    for (idx, slot) in slots.iter_mut().enumerate() {
        *slot = replacement
            .and_then(|replaced| replaced.get(idx))
            .map_or("", String::as_str);
    }
}

/// Whether a request before line `start` loads `module`.
fn loads_before(requests: &[ModuleRequest], start: usize, module: &str) -> bool {
    requests
        .iter()
        .take_while(|request| request.line < start)
        .any(|request| request.loads_module && request.specifier == module)
}

/// Whether the first request after line `end` that loads `module` comes
/// before each request of another module.
fn next_request_loads(requests: &[ModuleRequest], end: usize, module: &str) -> bool {
    requests
        .iter()
        .filter(|request| request.line > end)
        .find(|request| request.specifier != module || request.loads_module)
        .is_some_and(|request| request.specifier == module)
}

/// Index of the first line at or after `from` that is not blank or a `//`
/// comment, or `None` when only such trivia remains until EOF.
fn next_non_trivia_line(lines: &[&str], from: usize) -> Option<usize> {
    (from..lines.len()).find(|&idx| {
        let trimmed = lines[idx].trim();
        !trimmed.is_empty() && !trimmed.starts_with("//")
    })
}

/// Parse the list statement that starts on line `start`.
///
/// The text grows to the next line with a `}` until the parse succeeds, so a
/// short statement never joins the rest of the file. A statement without `;`
/// also needs the next code after it, because a `from` or `with` clause on a
/// later line still belongs to the statement.
fn parse_statement_at(lines: &[&str], start: usize) -> Option<ParsedStatement> {
    let indent = indent_len(lines[start]);
    let limit = lines.len().min(start + MAX_STATEMENT_LINES);
    let mut last = start;
    loop {
        while last < limit && !lines[last].contains('}') {
            last += 1;
        }
        if last >= limit {
            return None;
        }
        let context_limit = lines.len().min(last + MAX_STATEMENT_LINES);
        let mut context_end = last;
        let text = loop {
            let text = lines[start..=context_end].join("\n");
            let open_end = parse_list(&text, indent).is_some_and(|list| {
                !list.flags.contains(ParsedListFlags::CLOSED) && is_trivia_only(&text[list.end..])
            });
            if !open_end {
                break text;
            }
            let Some(next_line) = next_non_trivia_line(lines, context_end + 1) else {
                break text;
            };
            if next_line >= context_limit {
                // A non-trivia line follows past the statement line bound, so
                // a `from` or `with` clause could still belong to this export.
                // Refuse to parse rather than deleting half of a re-export.
                return None;
            }
            context_end = next_line;
        };
        if let Some(list) = parse_list(&text, indent) {
            let end_line = start + text[..list.end].matches('\n').count();
            let text = lines[start..=end_line].join("\n");
            return Some(ParsedStatement {
                statement: ExportListStatement {
                    start_line: start,
                    end_line,
                },
                text,
                list,
            });
        }
        last += 1;
    }
}

fn rewrite_parsed(parsed: &ParsedStatement, names: &[&str]) -> Option<ListRewriteOutcome> {
    let text = parsed.text.as_str();
    let specifiers = &parsed.list.specifiers;
    let matched: Vec<bool> = specifiers
        .iter()
        .map(|spec| names.contains(&spec.name.as_str()))
        .collect();

    let mut removed: Vec<String> = Vec::new();
    let mut removed_locals: Vec<String> = Vec::new();
    let mut unmarked: Vec<String> = Vec::new();
    for (spec, _) in specifiers.iter().zip(&matched).filter(|(_, m)| **m) {
        if !spec.type_only {
            unmarked.push(spec.name.clone());
        }
        if !removed.contains(&spec.name) {
            removed.push(spec.name.clone());
        }
        if !parsed.list.flags.contains(ParsedListFlags::HAS_SOURCE) {
            removed_locals.push(spec.local.clone());
        }
    }
    if removed.is_empty() {
        return None;
    }

    if matched.iter().all(|m| *m) {
        let load = module_load(parsed);
        let trivia_after = is_trivia_only(&text[parsed.list.end..]);
        let rewrite = match &load {
            Some(line) => ListRewrite::Replace(vec![line.clone()]),
            None if trivia_after => ListRewrite::DeleteStatement,
            None => return None,
        };
        return Some(ListRewriteOutcome {
            removed,
            removed_locals,
            unmarked,
            rewrite,
            module_load: load.and_then(|_| parsed.list.source_name.clone()),
            has_attributes: parsed.list.flags.contains(ParsedListFlags::HAS_ATTRIBUTES),
            without_module_load: trivia_after.then_some(ListRewrite::DeleteStatement),
        });
    }

    let ranges = removal_ranges(
        text,
        &list_comments(&text[..parsed.list.end]),
        specifiers,
        &matched,
    )?;
    let mut new_text = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in ranges {
        new_text.push_str(&text[cursor..start]);
        cursor = end;
    }
    new_text.push_str(&text[cursor..]);
    let kept_lines: Vec<String> = new_text.split('\n').map(str::to_owned).collect();
    let loses_runtime_load = !parsed.list.flags.contains(ParsedListFlags::TYPE_ONLY)
        && specifiers.iter().any(|spec| !spec.type_only)
        && specifiers
            .iter()
            .zip(&matched)
            .filter(|(_, m)| !**m)
            .all(|(spec, _)| spec.type_only);
    if loses_runtime_load && let Some((src_start, src_end)) = parsed.list.source {
        let indent = &text[..indent_len(text)];
        let mut with_import = Vec::with_capacity(1 + kept_lines.len());
        with_import.push(format!("{indent}import {};", &text[src_start..src_end]));
        with_import.extend(kept_lines.iter().cloned());
        return Some(ListRewriteOutcome {
            removed,
            removed_locals,
            unmarked,
            rewrite: ListRewrite::Replace(with_import),
            module_load: parsed.list.source_name.clone(),
            has_attributes: parsed.list.flags.contains(ParsedListFlags::HAS_ATTRIBUTES),
            without_module_load: Some(ListRewrite::Replace(kept_lines)),
        });
    }
    Some(ListRewriteOutcome {
        removed,
        removed_locals,
        unmarked,
        rewrite: ListRewrite::Replace(kept_lines),
        module_load: None,
        has_attributes: parsed.list.flags.contains(ParsedListFlags::HAS_ATTRIBUTES),
        without_module_load: None,
    })
}

/// The bare import that keeps the module load of a value re-export whose
/// specifiers all go. `export { a } from './m'` loads and runs `./m`, for
/// example a module that registers a custom element. A type-only statement
/// loads nothing, so it needs no import.
fn module_load(parsed: &ParsedStatement) -> Option<String> {
    let list = &parsed.list;
    let (start, end) = list.source?;
    if list.flags.contains(ParsedListFlags::TYPE_ONLY)
        || list.specifiers.iter().all(|spec| spec.type_only)
    {
        return None;
    }
    let text = parsed.text.as_str();
    let indent = &text[..indent_len(text)];
    let semicolon = if list.flags.contains(ParsedListFlags::CLOSED) {
        ";"
    } else {
        ""
    };
    let rest = &text[list.end..];
    let code_follows = !is_trivia_only(rest);
    (!rest.contains('\n') && (list.flags.contains(ParsedListFlags::CLOSED) || !code_follows))
        .then(|| format!("{indent}import {}{semicolon}{rest}", &text[start..end]))
}

/// Byte ranges of `text` to delete, sorted and merged.
///
/// A line that holds only removed specifiers, commas, white space and
/// comments goes away as a full line, so a list with one specifier per line
/// keeps its layout. Otherwise each removed specifier goes away with its
/// comma. The last specifier has no comma of its own, so its range starts at
/// the end of the nearest kept specifier before it and takes that comma.
///
/// Returns `None` when a `@ts-expect-error` comment applies to a line that
/// keeps some of its specifiers. The kept ones can have no error.
fn removal_ranges(
    text: &str,
    comments: &Comments,
    specifiers: &[Specifier],
    matched: &[bool],
) -> Option<Vec<(usize, usize)>> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut idx = 0;
    while idx < specifiers.len() {
        let line_start = line_start_of(text, specifiers[idx].start);
        let mut group_end = idx;
        while group_end + 1 < specifiers.len()
            && line_start_of(text, specifiers[group_end + 1].start) == line_start
        {
            group_end += 1;
        }
        let group = idx..=group_end;
        if let Some(range) = full_line_range(text, line_start, &specifiers[group.clone()])
            && matched[group.clone()].iter().all(|m| *m)
        {
            ranges.push(range);
        } else if group.clone().any(|i| matched[i]) {
            if comments
                .directives_above(text, line_start)
                .iter()
                .any(|directive| directive.expects_error)
            {
                return None;
            }
            for spec_idx in group.filter(|i| matched[*i]) {
                ranges.push(specifier_range(text, specifiers, matched, spec_idx));
            }
        }
        idx = group_end + 1;
    }
    let merged = merge_ranges(ranges);
    let mut extended = Vec::with_capacity(merged.len());
    for range in merged {
        let (start, end) = extend_over_orphan_comments(text, range);
        if start == line_start_of(text, start) && text[..end].ends_with('\n') {
            extended.extend(
                comments
                    .directives_above(text, start)
                    .into_iter()
                    .map(|directive| (directive.range.start, directive.range.end)),
            );
        }
        extended.push((start, end));
    }
    Some(merge_ranges(extended))
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Widen a removal of full lines over the comment lines directly above it
/// when those comments would describe nothing.
///
/// A comment line above a specifier can describe that specifier or a group
/// of specifiers. The comments go only when the next line that stays is
/// blank or closes the list. When a kept specifier follows, the comments
/// stay, because they can be the header of the group of that specifier.
fn extend_over_orphan_comments(text: &str, (start, end): (usize, usize)) -> (usize, usize) {
    if start != line_start_of(text, start) || !text[..end].ends_with('\n') {
        return (start, end);
    }
    let next_line_end = text[end..]
        .find('\n')
        .map_or(text.len(), |offset| end + offset);
    let next_line = text[end..next_line_end].trim();
    if !(next_line.is_empty() || next_line.starts_with('}')) {
        return (start, end);
    }
    let mut new_start = start;
    while new_start > 0 {
        let previous_start = line_start_of(text, new_start - 1);
        if previous_start == 0 {
            break;
        }
        let previous = text[previous_start..new_start - 1].trim();
        let is_comment = previous.starts_with("//") || previous.starts_with("/*");
        if !is_comment || !is_trivia_only(previous) {
            break;
        }
        new_start = previous_start;
    }
    (new_start, end)
}

/// The range of the full line that holds `group`, including its line break,
/// when the line holds nothing else than the group and trailing comments.
fn full_line_range(text: &str, line_start: usize, group: &[Specifier]) -> Option<(usize, usize)> {
    let first = group.first()?;
    let last = group.last()?;
    if !text[line_start..first.start].trim().is_empty() {
        return None;
    }
    let after = last.comma.map_or(last.end, |comma| comma + 1);
    let line_end = after + text[after..].find('\n')?;
    is_trivia_only(&text[after..line_end]).then_some((line_start, line_end + 1))
}

fn specifier_range(
    text: &str,
    specifiers: &[Specifier],
    matched: &[bool],
    idx: usize,
) -> (usize, usize) {
    let spec = &specifiers[idx];
    if let Some(comma) = spec.comma {
        let after = comma + 1;
        let end = after + horizontal_space_len(text[after..].bytes());
        let start = if text[end..].starts_with('\n') {
            spec.start - horizontal_space_len(text[..spec.start].bytes().rev())
        } else {
            spec.start
        };
        return (start, end);
    }
    let previous_kept_end = specifiers[..idx]
        .iter()
        .zip(matched)
        .rev()
        .find(|(_, m)| !**m)
        .map_or(spec.start, |(kept, _)| kept.end);
    (previous_kept_end, spec.end)
}

fn horizontal_space_len(bytes: impl Iterator<Item = u8>) -> usize {
    bytes.take_while(|b| *b == b' ' || *b == b'\t').count()
}

fn line_start_of(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |pos| pos + 1)
}

fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn starts_with_export_keyword(trimmed: &str) -> bool {
    trimmed
        .strip_prefix("export")
        .and_then(|rest| rest.chars().next())
        .is_some_and(|next| next.is_whitespace() || next == '{')
}

/// The comments of the list statement `text`. A list statement holds only
/// names, strings and punctuation besides them.
fn list_comments(text: &str) -> Comments {
    let mut comments = Vec::new();
    let mut c = Cursor { text, pos: 0 };
    while let Some(ch) = c.peek() {
        let start = c.pos;
        let rest = &text[start..];
        if rest.starts_with("//") {
            c.pos += rest.find('\n').unwrap_or(rest.len());
        } else if let Some(body) = rest.strip_prefix("/*") {
            c.pos += body.find("*/").map_or(rest.len(), |close| close + 4);
        } else {
            if !matches!(ch, '"' | '\'') || c.read_string().is_none() {
                c.pos += ch.len_utf8();
            }
            continue;
        }
        comments.push(start..start + text[start..c.pos].trim_end().len());
    }
    Comments::from_sorted(comments)
}

fn is_trivia_only(text: &str) -> bool {
    let mut cursor = Cursor { text, pos: 0 };
    cursor.skip_trivia() && cursor.pos == text.len()
}

struct Specifier {
    /// Byte offset of the first token.
    start: usize,
    /// Byte offset just past the last token.
    end: usize,
    /// Byte offset of the comma that follows the specifier.
    comma: Option<usize>,
    /// The name that the specifier exports.
    name: String,
    /// The name that the specifier reads: `a` in `a as b`.
    local: String,
    /// True for a `type a` specifier, which loads no module.
    type_only: bool,
}

fallow_types::flag_set! {
    /// Flags for [`ParsedList`].
    struct ParsedListFlags {
        /// True when the statement ends with `;`, so no later text can still
        /// belong to it. Without `;`, a `from` or `with` clause on a later line
        /// is still part of the statement.
        CLOSED,
        /// True when the statement has a `from` clause.
        HAS_SOURCE,
        /// True for `export type { ... }`, which loads no module.
        TYPE_ONLY,
        /// True when the statement has `with { ... }` or `assert { ... }`
        /// import attributes.
        HAS_ATTRIBUTES,
    }
}

struct ParsedList {
    specifiers: Vec<Specifier>,
    /// Byte offset just past the statement (after `;` when present).
    end: usize,
    flags: ParsedListFlags,
    /// Byte range of the module specifier and its import attributes, such
    /// as `'./data.json' with { type: 'json' }`.
    source: Option<(usize, usize)>,
    /// The module specifier without its quotes.
    source_name: Option<String>,
}

/// Parse `export [type] { ... } [from '...' [with { ... }]] [;]` at `start`.
fn parse_list(text: &str, start: usize) -> Option<ParsedList> {
    let mut c = Cursor { text, pos: start };
    if !c.eat_keyword("export") || !c.skip_trivia() {
        return None;
    }
    let type_only = c.eat_keyword("type");
    if type_only && !c.skip_trivia() {
        return None;
    }
    if !c.eat('{') {
        return None;
    }
    let mut specifiers = Vec::new();
    loop {
        if !c.skip_trivia() {
            return None;
        }
        if c.eat('}') {
            break;
        }
        specifiers.push(c.parse_specifier()?);
    }
    let after_brace = c.pos;
    if !c.skip_trivia() {
        return None;
    }
    let has_source = c.eat_keyword("from");
    let mut has_attributes = false;
    let mut source = None;
    let mut source_name = None;
    if has_source {
        if !c.skip_trivia() {
            return None;
        }
        let source_start = c.pos;
        source_name = Some(c.read_string()?);
        let after_source = c.pos;
        if c.skip_trivia() && (c.eat_keyword("with") || c.eat_keyword("assert")) {
            if !c.skip_trivia() {
                return None;
            }
            c.skip_balanced_braces()?;
            has_attributes = true;
        } else {
            c.pos = after_source;
        }
        source = Some((source_start, c.pos));
    } else {
        c.pos = after_brace;
    }
    let before_semicolon = c.pos;
    c.skip_horizontal_space();
    let closed = c.eat(';');
    if !closed {
        c.pos = before_semicolon;
    }
    Some(ParsedList {
        specifiers,
        end: c.pos,
        flags: fallow_types::flag_set!(ParsedListFlags {
            CLOSED: closed,
            HAS_SOURCE: has_source,
            TYPE_ONLY: type_only,
            HAS_ATTRIBUTES: has_attributes,
        }),
        source,
        source_name,
    })
}

/// The local name of a specifier from its tokens: `a` in `a`, `type a`,
/// `a as b`, or `type a as b`.
fn local_name(tokens: &[String]) -> Option<String> {
    match tokens {
        [name] | [_, name] | [name, _, _] | [_, name, _, _] => Some(name.clone()),
        _ => None,
    }
}

/// The exported name of a specifier from its tokens: `a`, `type a`,
/// `a as b`, or `type a as b`. String names (`"a-b"`) arrive unquoted.
fn exported_name(tokens: &[String]) -> Option<String> {
    match tokens {
        [name] => Some(name.clone()),
        [modifier, name] if modifier == "type" => Some(name.clone()),
        [_, keyword, alias] if keyword == "as" => Some(alias.clone()),
        [modifier, _, keyword, alias] if modifier == "type" && keyword == "as" => {
            Some(alias.clone())
        }
        _ => None,
    }
}

struct Cursor<'a> {
    text: &'a str,
    pos: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.pos..].chars().next()
    }

    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, keyword: &str) -> bool {
        let rest = &self.text[self.pos..];
        if !rest.starts_with(keyword) {
            return false;
        }
        if rest[keyword.len()..]
            .chars()
            .next()
            .is_some_and(is_identifier_char)
        {
            return false;
        }
        self.pos += keyword.len();
        true
    }

    /// Skip white space and comments. Returns `false` for a block comment
    /// without an end, because a cut through such a comment breaks the file.
    fn skip_trivia(&mut self) -> bool {
        loop {
            let rest = &self.text[self.pos..];
            if rest.starts_with("//") {
                self.pos += rest.find('\n').unwrap_or(rest.len());
            } else if let Some(body) = rest.strip_prefix("/*") {
                let Some(close) = body.find("*/") else {
                    return false;
                };
                self.pos += close + 4;
            } else if let Some(ch) = rest.chars().next()
                && ch.is_whitespace()
            {
                self.pos += ch.len_utf8();
            } else {
                return true;
            }
        }
    }

    fn skip_horizontal_space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    fn read_identifier(&mut self) -> Option<String> {
        let rest = &self.text[self.pos..];
        let len: usize = rest
            .chars()
            .take_while(|ch| is_identifier_char(*ch))
            .map(char::len_utf8)
            .sum();
        if len == 0 {
            return None;
        }
        self.pos += len;
        Some(rest[..len].to_owned())
    }

    /// Read a quoted string literal and return its content without quotes.
    fn read_string(&mut self) -> Option<String> {
        let quote = self.peek().filter(|ch| *ch == '"' || *ch == '\'')?;
        let body_start = self.pos + 1;
        let mut escaped = false;
        for (offset, ch) in self.text[body_start..].char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '\n' {
                return None;
            } else if ch == quote {
                let body = self.text[body_start..body_start + offset].to_owned();
                self.pos = body_start + offset + 1;
                return Some(body);
            }
        }
        None
    }

    fn skip_balanced_braces(&mut self) -> Option<()> {
        if !self.eat('{') {
            return None;
        }
        let mut depth = 1usize;
        while depth > 0 {
            if !self.skip_trivia() {
                return None;
            }
            match self.peek()? {
                '"' | '\'' => {
                    self.read_string()?;
                }
                '{' => {
                    depth += 1;
                    self.pos += 1;
                }
                '}' => {
                    depth -= 1;
                    self.pos += 1;
                }
                ch => self.pos += ch.len_utf8(),
            }
        }
        Some(())
    }

    /// Parse one specifier and its comma. The cursor stops before the `}`
    /// when the specifier is the last one without a trailing comma.
    fn parse_specifier(&mut self) -> Option<Specifier> {
        let start = self.pos;
        let mut end = start;
        let mut tokens: Vec<String> = Vec::new();
        loop {
            match self.peek()? {
                ',' | '}' => break,
                '"' | '\'' => tokens.push(self.read_string()?),
                _ => tokens.push(self.read_identifier()?),
            }
            end = self.pos;
            if !self.skip_trivia() {
                return None;
            }
        }
        let name = exported_name(&tokens)?;
        let local = local_name(&tokens)?;
        let type_only = matches!(tokens.len(), 2 | 4) && tokens[0] == "type";
        let comma = if self.peek() == Some(',') {
            let comma = self.pos;
            self.pos += 1;
            Some(comma)
        } else {
            None
        };
        Some(Specifier {
            start,
            end,
            comma,
            name,
            local,
            type_only,
        })
    }
}

fn is_identifier_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$' || !ch.is_ascii()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str) -> Vec<&str> {
        source.split('\n').collect()
    }

    fn find(lines: &[&str], line_idx: usize) -> Option<ExportListStatement> {
        ExportListIndex::new(std::path::Path::new("a.ts"), &lines.join("\n"))
            .statement_for_line(lines, line_idx)
    }

    /// Apply the rewrite for `names` to the statement that holds `line_idx`
    /// and return the new source.
    fn rewrite(source: &str, line_idx: usize, names: &[&str]) -> Option<String> {
        let lines = lines(source);
        let mut index = ExportListIndex::new(std::path::Path::new("a.ts"), source);
        let statement = index.statement_for_line(&lines, line_idx)?;
        let outcome = index.rewrite(statement, names)?;
        let mut out: Vec<String> = lines[..statement.start_line]
            .iter()
            .map(ToString::to_string)
            .collect();
        if let ListRewrite::Replace(new_lines) = outcome.rewrite {
            out.extend(new_lines);
        }
        out.extend(
            lines[statement.end_line + 1..]
                .iter()
                .map(ToString::to_string),
        );
        Some(out.join("\n"))
    }

    #[test]
    fn finds_statement_from_a_specifier_line() {
        let source = "import x from './x';\nexport {\n\ta,\n\tb\n} from './mod';\nexport { c };\n";
        let lines = lines(source);
        let expected = Some(ExportListStatement {
            start_line: 1,
            end_line: 4,
        });
        assert_eq!(find(&lines, 2), expected);
        assert_eq!(find(&lines, 3), expected);
        assert_eq!(find(&lines, 1), expected);
        assert_eq!(
            find(&lines, 5),
            Some(ExportListStatement {
                start_line: 5,
                end_line: 5,
            })
        );
        assert_eq!(find(&lines, 0), None);
    }

    #[test]
    fn does_not_claim_a_line_after_the_statement() {
        let source = "export { a };\nconst b = 1;\n";
        assert_eq!(find(&lines(source), 1), None);
    }

    #[test]
    fn does_not_claim_a_line_of_a_declaration() {
        let source = "export const value = {\n  a: 1,\n};\n";
        assert_eq!(find(&lines(source), 1), None);
    }

    #[test]
    fn deletes_a_multi_line_statement_with_one_name() {
        let source = "export {\n\ta\n};\nexport { used };\n";
        assert_eq!(
            rewrite(source, 1, &["a"]).as_deref(),
            Some("export { used };\n")
        );
    }

    #[test]
    fn keeps_the_module_load_of_a_removed_value_re_export() {
        let source =
            "export {\n\tWidget\n} from './widget.element';\nexport { other } from './other';\n";
        assert_eq!(
            rewrite(source, 1, &["Widget"]).as_deref(),
            Some("import './widget.element';\nexport { other } from './other';\n")
        );
    }

    #[test]
    fn a_directive_does_not_move_to_another_name_or_statement() {
        assert_eq!(
            rewrite(
                "export {\n  // the group\n  // @ts-ignore\n  a,\n  b,\n}",
                3,
                &["a"]
            )
            .as_deref(),
            Some("export {\n  // the group\n  b,\n}")
        );
        // The new statement can have no error, so the edit is refused.
        let source = "// @ts-expect-error no types\nexport { a } from \"./a.svgx\";";
        assert_eq!(rewrite(source, 1, &["a"]), None);
        assert_eq!(
            rewrite(&source.replace("expect-error", "ignore"), 1, &["a"]).as_deref(),
            Some("// @ts-ignore no types\nimport \"./a.svgx\";")
        );
        let source = "// @ts-expect-error\nexport { missing, b };";
        assert_eq!(rewrite(source, 1, &["b"]), None);
        let source = "export {\n  // @ts-expect-error\n  missing, b,\n  c,\n}";
        assert_eq!(rewrite(source, 2, &["missing"]), None);
        assert_eq!(
            rewrite(source, 2, &["missing", "b"]).as_deref(),
            Some("export {\n  c,\n}")
        );
    }

    #[test]
    fn keeps_the_import_attributes_and_layout_of_the_module_load() {
        assert_eq!(
            rewrite(
                "  export { data } from \"./data.json\" with { type: \"json\" } // note",
                0,
                &["data"]
            )
            .as_deref(),
            Some("  import \"./data.json\" with { type: \"json\" } // note")
        );
    }

    /// The full fix of one file: every list statement rewrite for `names`,
    /// with the drop of redundant module loads.
    fn rewrite_file_at(path: &str, source: &str, names: &[&str]) -> String {
        let lines = lines(source);
        let mut index = ExportListIndex::new(std::path::Path::new("a.ts"), source);
        let mut rewrites: FxHashMap<usize, ListRewriteOutcome> = FxHashMap::default();
        let mut ends: FxHashMap<usize, usize> = FxHashMap::default();
        for idx in 0..lines.len() {
            if let Some(statement) = index.statement_for_line(&lines, idx)
                && statement.start_line == idx
                && let Some(outcome) = index.rewrite(statement, names)
            {
                rewrites.insert(idx, outcome);
                ends.insert(idx, statement.end_line);
            }
        }
        index.drop_redundant_module_loads(
            std::path::Path::new(path),
            &lines,
            &[],
            &mut rewrites,
            |names, _| names == ["Types"],
        );
        let mut out: Vec<String> = Vec::new();
        let mut idx = 0;
        while idx < lines.len() {
            let Some(outcome) = rewrites.get(&idx) else {
                out.push(lines[idx].to_string());
                idx += 1;
                continue;
            };
            if let ListRewrite::Replace(new_lines) = &outcome.rewrite {
                out.extend(new_lines.iter().cloned());
            }
            idx = ends[&idx] + 1;
        }
        out.join("\n")
    }

    fn rewrite_file(source: &str, names: &[&str]) -> String {
        rewrite_file_at("barrel.ts", source, names)
    }

    #[test]
    fn deletes_a_re_export_whose_module_another_import_loads() {
        let js_source = "import { setup } from './widget';\nexport { Widget } from './widget';\n";
        assert_eq!(
            rewrite_file_at("barrel.js", js_source, &["Widget"]),
            "import { setup } from './widget';\n"
        );
        let js_empty = "import {} from './widget';\nexport { Widget } from './widget';\n";
        assert_eq!(
            rewrite_file_at("barrel.js", js_empty, &["Widget"]),
            "import {} from './widget';\n"
        );
        let ts_bare = "import './widget';\nexport { Widget } from './widget';\n";
        assert_eq!(rewrite_file(ts_bare, &["Widget"]), "import './widget';\n");
        let ts_export_all = "export * from './widget';\nexport { Widget } from './widget';\n";
        assert_eq!(
            rewrite_file(ts_export_all, &["Widget"]),
            "export * from './widget';\n"
        );
        for ts_maybe_elided in [
            "import {\n  SetupShape,\n} from './setup';\nfunction identity(SetupShape: number) { return SetupShape; }\nexport { unused } from './setup';\nimport './consumer';\nexport function run(_v: SetupShape) { return identity(1); }\n",
            "import { Flags } from './setup';\nconst read = Flags.Read;\nexport { unused } from './setup';\nimport './consumer';\nexport { read };\n",
            "import {} from './setup';\nexport {} from './setup';\nexport { unused } from './setup';\nimport './consumer';\n",
        ] {
            let rewritten = rewrite_file(ts_maybe_elided, &["unused"]);
            assert!(!rewritten.contains("export { unused }"), "{rewritten}");
            let bare_idx = rewritten.find("\nimport './setup';\n").unwrap();
            let consumer_idx = rewritten.find("\nimport './consumer';\n").unwrap();
            assert!(bare_idx < consumer_idx, "{rewritten}");
        }
    }

    #[test]
    fn keeps_bare_import_when_only_a_later_import_loads_the_module() {
        let source = "export { unused } from './setup';\nimport './consumer';\nimport './setup';\n";
        assert_eq!(
            rewrite_file(source, &["unused"]),
            "import './setup';\nimport './consumer';\nimport './setup';\n"
        );
    }

    #[test]
    fn deletes_a_re_export_when_the_next_request_loads_the_same_module() {
        let source = "export {\n\ta,\n\tb\n} from './mod';\nexport { c } from './mod';\nexport { used } from './mod';\n";
        assert_eq!(
            rewrite_file(source, &["a", "b", "c"]),
            "export { used } from './mod';\n"
        );
        let comment_between =
            "export { unused } from './setup';\n// note\nimport './setup';\nimport './consumer';\n";
        assert_eq!(
            rewrite_file(comment_between, &["unused"]),
            "// note\nimport './setup';\nimport './consumer';\n"
        );
    }

    #[test]
    fn keeps_bare_import_when_a_request_of_another_module_comes_first() {
        for between in [
            "import { helper } from './consumer';\n",
            "import type { Shape } from './types';\nimport './consumer';\n",
            "export { other } from './consumer';\n",
            "import data from './data.json' with { type: 'json' };\n",
        ] {
            let source = format!(
                "export {{ unused }} from './setup';\n{between}export {{ used }} from './setup';\n"
            );
            let rewritten = rewrite_file(&source, &["unused"]);
            assert!(rewritten.starts_with("import './setup';\n"), "{rewritten}");
        }
        let type_only_between = "export { unused } from './setup';\nimport type { Shape } from './types';\nexport { used } from './setup';\n";
        assert_eq!(
            rewrite_file(type_only_between, &["unused"]),
            "import type { Shape } from './types';\nexport { used } from './setup';\n"
        );
    }

    #[test]
    fn keeps_bare_import_before_a_kept_bare_import_of_another_module() {
        let source = "export { a } from './setup';\nexport { b } from './consumer';\nimport './consumer';\nexport { used } from './setup';\n";
        assert_eq!(
            rewrite_file(source, &["a", "b"]),
            "import './setup';\nimport './consumer';\nexport { used } from './setup';\n"
        );
    }

    #[test]
    fn keeps_bare_import_in_place_when_re_export_rewrite_becomes_type_only() {
        let interleaved = "export { unused, type Kept } from './setup';\nimport './consumer';\nexport { alsoUnused } from './setup';\n";
        assert_eq!(
            rewrite_file(interleaved, &["unused", "alsoUnused"]),
            "import './setup';\nexport { type Kept } from './setup';\nimport './consumer';\n"
        );

        let single = "export { unused, type Kept } from './setup';\nimport './consumer';\n";
        assert_eq!(
            rewrite_file(single, &["unused"]),
            "import './setup';\nexport { type Kept } from './setup';\nimport './consumer';\n"
        );

        let already_loaded = "import './setup';\nexport { unused, type Kept } from './setup';\n";
        assert_eq!(
            rewrite_file(already_loaded, &["unused"]),
            "import './setup';\nexport { type Kept } from './setup';\n"
        );
        let already_loaded_js =
            "import { init } from './setup';\nexport { unused, type Kept } from './setup';\n";
        assert_eq!(
            rewrite_file_at("barrel.js", already_loaded_js, &["unused"]),
            "import { init } from './setup';\nexport { type Kept } from './setup';\n"
        );

        let declaration_only = "export { Types, type Kept } from './types';\n";
        assert_eq!(
            rewrite_file(declaration_only, &["Types"]),
            "export { type Kept } from './types';\n"
        );

        let with_attrs = "export { data, type Schema } from './data.json' with { type: 'json' };\n";
        assert_eq!(
            rewrite_file(with_attrs, &["data"]),
            "import './data.json' with { type: 'json' };\nexport { type Schema } from './data.json' with { type: 'json' };\n"
        );
    }

    #[test]
    fn deletes_a_re_export_from_a_declaration_file() {
        let source = "export { Types } from './types';\n";
        assert_eq!(rewrite_file(source, &["Types"]), "");
    }

    #[test]
    fn keeps_one_bare_import_for_two_removed_re_exports_of_a_module() {
        let source = "export { A } from './m';\nexport { B } from './m';\n";
        assert_eq!(rewrite_file(source, &["A", "B"]), "import './m';\n");
    }

    #[test]
    fn a_load_that_does_not_run_with_the_file_keeps_the_bare_import() {
        for other in [
            "import type {\n  Props,\n} from './widget';",
            "import { type Props } from './widget';",
            "export async function open() {\n  await import('./widget');\n}",
            "const lazy = () => require('./widget');",
            "// import './widget';",
            "/*\nimport './widget';\n*/",
            "const sample = \"import './widget'\";",
            "const multiline = `\nimport './widget';\n`;",
            "import './other'; // './widget'",
            "export const note = \"from './widget'\";",
        ] {
            let source = format!("{other}\nexport {{ Widget }} from './widget';\n");
            assert_eq!(
                rewrite_file(&source, &["Widget"]),
                format!("{other}\nimport './widget';\n"),
                "{other}"
            );
        }
    }

    #[test]
    fn deletes_a_type_only_re_export() {
        let source = "export type { A } from './types';\nexport { type B, type C } from './more';\nexport { kept };\n";
        let without_a = rewrite(source, 0, &["A"]).unwrap();
        assert_eq!(
            rewrite(&without_a, 0, &["B", "C"]).as_deref(),
            Some("export { kept };\n")
        );
    }

    #[test]
    fn removes_some_lines_of_a_multi_line_statement() {
        let source = "export {\n  a,\n  kept,\n  b,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 1, &["a", "b"]).as_deref(),
            Some("export {\n  kept,\n} from './mod';\n")
        );
    }

    #[test]
    fn removes_the_last_name_without_a_trailing_comma() {
        let source = "export {\n  kept,\n  b\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 2, &["b"]).as_deref(),
            Some("export {\n  kept,\n} from './mod';\n")
        );
    }

    #[test]
    fn keeps_comments_of_kept_names_and_drops_trailing_comments_of_removed_names() {
        let source = "export {\n  // group\n  a, // gone\n  /* keep */ kept,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 2, &["a"]).as_deref(),
            Some("export {\n  // group\n  /* keep */ kept,\n} from './mod';\n")
        );
    }

    #[test]
    fn handles_type_lists_and_type_modifiers() {
        let source = "export type {\n  A,\n  B,\n} from './types';\nexport {\n  type C,\n  d,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 1, &["A"]).as_deref(),
            Some(
                "export type {\n  B,\n} from './types';\nexport {\n  type C,\n  d,\n} from './mod';\n"
            )
        );
        assert_eq!(
            rewrite(source, 5, &["C"]).as_deref(),
            Some("export type {\n  A,\n  B,\n} from './types';\nexport {\n  d,\n} from './mod';\n")
        );
    }

    fn removed_locals(source: &str, names: &[&str]) -> Vec<String> {
        let lines = lines(source);
        let mut index = ExportListIndex::new(std::path::Path::new("a.ts"), source);
        let statement = index.statement_for_line(&lines, 0).unwrap();
        index.rewrite(statement, names).unwrap().removed_locals
    }

    #[test]
    fn reports_the_local_name_of_each_removed_specifier() {
        assert_eq!(
            removed_locals("export { a as b, type c, a, d };\n", &["b", "c", "a"]),
            vec!["a".to_owned(), "c".to_owned(), "a".to_owned()]
        );
        assert!(removed_locals("export { a } from './mod';\n", &["a"]).is_empty());
    }

    #[test]
    fn matches_the_exported_alias_not_the_local_name() {
        let source = "export {\n  a as b,\n  a,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 1, &["b"]).as_deref(),
            Some("export {\n  a,\n} from './mod';\n")
        );
    }

    #[test]
    fn handles_names_on_the_brace_lines() {
        let source = "export { a,\n  kept, b } from './mod';\n";
        assert_eq!(
            rewrite(source, 0, &["a", "b"]).as_deref(),
            Some("export {\n  kept } from './mod';\n")
        );
    }

    #[test]
    fn single_line_lists_keep_their_format() {
        assert_eq!(
            rewrite("export { Foo, Bar, Baz } from \"./mod\";", 0, &["Bar"]).as_deref(),
            Some("export { Foo, Baz } from \"./mod\";")
        );
        assert_eq!(
            rewrite("export { Foo, Bar, Baz } from \"./mod\";", 0, &["Baz"]).as_deref(),
            Some("export { Foo, Bar } from \"./mod\";")
        );
        assert_eq!(
            rewrite("export { A, B, C };", 0, &["B", "C"]).as_deref(),
            Some("export { A };")
        );
    }

    #[test]
    fn handles_import_attributes_and_no_semicolon() {
        let source =
            "export {\n  a,\n  kept\n} from './data.json' with { type: 'json' }\nconst x = 1;\n";
        assert_eq!(
            rewrite(source, 1, &["a"]).as_deref(),
            Some("export {\n  kept\n} from './data.json' with { type: 'json' }\nconst x = 1;\n")
        );
        assert_eq!(
            rewrite(source, 1, &["a", "kept"]).as_deref(),
            Some("import './data.json' with { type: 'json' }\nconst x = 1;\n")
        );
    }

    #[test]
    fn keeps_code_after_the_module_load_on_the_last_line() {
        let source = "export {\n  a\n} from './mod'; const x = 1;\n";
        assert_eq!(
            rewrite(source, 1, &["a"]).as_deref(),
            Some("import './mod'; const x = 1;\n")
        );
    }

    #[test]
    fn refuses_a_full_delete_when_code_follows_on_the_last_line() {
        let source = "export {\n  a\n}; const x = 1;\n";
        assert_eq!(rewrite(source, 1, &["a"]), None);
    }

    #[test]
    fn returns_none_when_no_name_matches() {
        let source = "export {\n  a\n} from './mod';\n";
        assert_eq!(rewrite(source, 1, &["z"]), None);
    }

    #[test]
    fn handles_string_names() {
        let source = "export {\n  \"a-b\" as c,\n  d,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 1, &["c"]).as_deref(),
            Some("export {\n  d,\n} from './mod';\n")
        );
    }

    #[test]
    fn removes_a_comment_that_would_describe_nothing() {
        let source = "export {\n  kept,\n  // about b\n  /* more */\n  b,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 4, &["b"]).as_deref(),
            Some("export {\n  kept,\n} from './mod';\n")
        );
        let grouped =
            "export {\n  // group one\n  a,\n\n  // group two\n  kept,\n} from './mod';\n";
        assert_eq!(
            rewrite(grouped, 2, &["a"]).as_deref(),
            Some("export {\n\n  // group two\n  kept,\n} from './mod';\n")
        );
    }

    #[test]
    fn keeps_a_comment_above_the_next_kept_name() {
        let source = "export {\n  // group\n  a,\n  kept,\n} from './mod';\n";
        assert_eq!(
            rewrite(source, 2, &["a"]).as_deref(),
            Some("export {\n  // group\n  kept,\n} from './mod';\n")
        );
    }

    #[test]
    fn reads_a_from_clause_on_a_later_line() {
        let source = "export {\n  a,\n  kept\n}\nfrom './mod'\nconst x = 1;\n";
        assert_eq!(
            rewrite(source, 1, &["a", "kept"]).as_deref(),
            Some("import './mod'\nconst x = 1;\n")
        );
        assert_eq!(
            rewrite(source, 1, &["a"]).as_deref(),
            Some("export {\n  kept\n}\nfrom './mod'\nconst x = 1;\n")
        );
    }

    #[test]
    fn refuses_an_unclosed_block_comment() {
        let source = "export {\n  a, /* open\n  b\n} from './mod';\n";
        assert_eq!(rewrite(source, 1, &["a"]), None);
    }

    #[test]
    fn trailing_trivia_after_unclosed_export_list_stays_bounded() {
        let mut source = String::from("export { a }\n");
        for _ in 0..10_000 {
            source.push_str("// trailing comment padding line\n");
        }
        let start = std::time::Instant::now();
        let rewritten = rewrite(&source, 0, &["a"]).expect("rewrite removes export list");
        assert!(
            start.elapsed() < std::time::Duration::from_millis(250),
            "trailing trivia took {:?}",
            start.elapsed()
        );
        assert!(!rewritten.contains("export { a }"));
        assert!(rewritten.contains("// trailing comment padding line"));

        // Positive control: a `from` clause after blank and comment lines is still parsed.
        let with_from = "export {\n  a,\n  kept\n}\n// comment\n\nfrom './mod'\nconst x = 1;\n";
        assert_eq!(
            rewrite(with_from, 1, &["a"]).as_deref(),
            Some("export {\n  kept\n}\n// comment\n\nfrom './mod'\nconst x = 1;\n")
        );

        // Safety bound: a `from` clause beyond MAX_STATEMENT_LINES refuses the
        // rewrite rather than deleting `export { a }` and leaving `from './mod'`.
        let mut far_from = String::from("export { a }\n");
        for _ in 0..MAX_STATEMENT_LINES + 5 {
            far_from.push_str("// comment\n");
        }
        far_from.push_str("from './mod'\n");
        assert_eq!(rewrite(&far_from, 0, &["a"]), None);
    }
}
