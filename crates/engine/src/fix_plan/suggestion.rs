use std::path::{Path, PathBuf};

use crate::post_edit::SourceFacts;
use crate::source_edits::{SourceEditIndex, SpanEdit};

use super::SourceEdit;
use super::directives::Comments;

/// A review comment can replace only the line that contains the finding.
pub(super) fn edit(rule_id: &str, path: &Path, source: &str, line: u32) -> Option<SourceEdit> {
    let line_text = source.lines().nth(line.checked_sub(1)? as usize)?;
    let start = line_start(source, line)?;
    let fixed = replacement(rule_id, path, source, line, line_text)?;
    // A suggestion changes one line, so it cannot remove a directive comment
    // above the line. That comment would then apply to the next line.
    if fixed.is_empty()
        && !Comments::parse(path, source)
            .directives_above(source, start)
            .is_empty()
    {
        return None;
    }
    let end = if fixed.is_empty() {
        source[start..]
            .find('\n')
            .map_or(source.len(), |i| start + i + 1)
    } else {
        start + line_text.len()
    };
    Some(SourceEdit {
        start,
        end,
        replacement: fixed.to_owned(),
    })
}
fn replacement<'a>(
    rule_id: &str,
    path: &Path,
    source: &str,
    line: u32,
    line_text: &'a str,
) -> Option<&'a str> {
    if rule_id.contains("unused-import") {
        return unused_import_suggestion(line_text);
    }
    let is_member_rule =
        rule_id.contains("unused-enum-member") || rule_id.contains("unused-class-member");
    let is_export_rule = rule_id.contains("unused-export") || rule_id.contains("unused-type");
    if !is_member_rule && !is_export_rule {
        return None;
    }
    let index = SourceEditIndex::parse(path, source)?;
    let line_start = line_start(source, line)?;
    if is_member_rule {
        let deletable = member_line_is_deletable(&index, source, line, line_start, line_text)
            && line_deletion_keeps_meaning(path, source, line_start, line_text);
        return deletable.then_some("");
    }
    let (fixed, edit, name) = unused_export_line(&index, line, line_start, line_text)?;
    if !can_suggest_edit(path, source, edit, |removed| removed == name) {
        return None;
    }
    Some(fixed)
}
/// The byte offset of the start of the 1-based `line` of `source`.
fn line_start(source: &str, line: u32) -> Option<usize> {
    let index = line.checked_sub(1)? as usize;
    if index == 0 {
        return Some(0);
    }
    source
        .match_indices('\n')
        .nth(index - 1)
        .map(|(offset, _)| offset + 1)
}

/// The text of `line` without the `export` of its one statement, when the
/// line holds one complete edit: one export statement starts at the line
/// start, no other statement covers the line, the statement exports one
/// name, and its keyword edit ends on the line. Also gives the keyword edit
/// and the exported name.
fn unused_export_line<'a, 'i>(
    index: &'i SourceEditIndex,
    line: u32,
    line_start: usize,
    line_text: &'a str,
) -> Option<(&'a str, SpanEdit, &'i str)> {
    let mut on_line = index.export_statements_on_line(line);
    let (Some(statement), None) = (on_line.next(), on_line.next()) else {
        return None;
    };
    let line_idx = line.saturating_sub(1) as usize;
    let covered_by_another = index.statements().iter().any(|other| {
        let (first, last) = index.line_range(other.start, other.end);
        other.start != statement.start && (first..=last).contains(&line_idx)
    });
    // An overload or a merged declaration of the same name must keep its
    // `export` together with the other declarations of the name.
    let shares_its_name = index.statements().iter().any(|other| {
        other.start != statement.start
            && other
                .names
                .iter()
                .any(|name| statement.names.contains(name))
    });
    if covered_by_another
        || shares_its_name
        || statement.start as usize != line_start
        || statement.names.len() != 1
    {
        return None;
    }
    let edit = statement.keyword_edit()?;
    let removed = (edit.end as usize).checked_sub(line_start)?;
    Some((
        line_text.get(removed..)?,
        edit,
        statement.names.first()?.as_str(),
    ))
}

/// True when the line holds exactly one member, from its first byte to its
/// last, with only white space before it and only an optional `,` or `;`,
/// white space and an optional `//` comment after it.
fn member_line_is_deletable(
    index: &SourceEditIndex,
    source: &str,
    line: u32,
    line_start: usize,
    line_text: &str,
) -> bool {
    let mut on_line = index.members_on_line(line);
    let (Some(member), None) = (on_line.next(), on_line.next()) else {
        return false;
    };
    let (first, last) = index.line_range(member.start, member.end);
    if first != last || member.shares_its_key {
        return false;
    }
    let Some(before) = source.get(line_start..member.start as usize) else {
        return false;
    };
    let Some(after) = line_text.get(member.end as usize - line_start..) else {
        return false;
    };
    let after = after.trim_start();
    let after = after
        .strip_prefix(',')
        .or_else(|| after.strip_prefix(';'))
        .unwrap_or(after)
        .trim();
    before.trim().is_empty() && (after.is_empty() || after.starts_with("//"))
}

/// True when the deletion of the line passes the post-edit check that
/// `fallow fix` also runs: the text still parses, each other member stays,
/// and each kept enum member keeps its value. A suggestion block can change
/// only the line of the finding, so it cannot pin the value of the next enum
/// member the way `fallow fix` does.
fn line_deletion_keeps_meaning(
    path: &Path,
    source: &str,
    line_start: usize,
    line_text: &str,
) -> bool {
    let line_end = source[line_start..]
        .find('\n')
        .map_or(source.len(), |newline| line_start + newline + 1);
    let (Ok(start), Ok(end)) = (u32::try_from(line_start), u32::try_from(line_end)) else {
        return false;
    };
    debug_assert!(line_end >= line_start + line_text.len());
    let edit = SpanEdit {
        start,
        end,
        replacement: String::new(),
    };
    can_suggest_edit(path, source, edit, |_| false)
}

/// A one-line suggestion cannot append the `export {};` that keeps the file
/// a module after its last export is removed (#6728).
fn can_suggest_edit(
    path: &Path,
    source: &str,
    edit: SpanEdit,
    removable: impl Fn(&str) -> bool,
) -> bool {
    // The comment builders visit the findings of one file together.
    type Cached = (PathBuf, u64, std::rc::Rc<Option<SourceFacts>>);
    thread_local! {
        static BEFORE: std::cell::RefCell<Option<Cached>> = const { std::cell::RefCell::new(None) };
    }
    let hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());
    let facts = BEFORE.with_borrow_mut(|cached| match cached {
        Some((cached_path, cached_hash, facts)) if cached_path == path && *cached_hash == hash => {
            std::rc::Rc::clone(facts)
        }
        _ => {
            let facts = std::rc::Rc::new(SourceFacts::collect(path, source));
            *cached = Some((path.to_path_buf(), hash, std::rc::Rc::clone(&facts)));
            facts
        }
    });
    let Some(facts) = facts.as_ref() else {
        return false;
    };
    matches!(
        facts.check_edits_keeping_module(path, source, &[edit], removable),
        Ok(None)
    )
}

fn unused_import_suggestion(line: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with("import ") {
        return None;
    }

    let import_target = trimmed.strip_prefix("import ")?.trim_start();
    if import_target.starts_with('"') || import_target.starts_with('\'') {
        return None;
    }

    let (clause, _) = import_target.split_once(" from ")?;
    let clause = clause
        .trim()
        .strip_prefix("type ")
        .unwrap_or_else(|| clause.trim())
        .trim();
    if clause.contains(',') {
        return None;
    }
    if let Some(named) = clause
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
    {
        let named = named.trim();
        if named.is_empty() || named.contains(',') {
            return None;
        }
    }

    Some("")
}
