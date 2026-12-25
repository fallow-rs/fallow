//! Queue groups of edits against the original source of each file.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashMap;

use super::directives::remove_orphaned_directives;
use super::{EncodingMetadata, bytes_with_optional_bom};
use crate::source_edits::SpanEdit;

mod statement_boundary;
mod verify;
#[cfg(test)]
pub use verify::UnusedExportNames;
pub use verify::{DroppedEdit, PostEditInput, unused_export_names};

/// One replacement of a byte range of the analysed text of a source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEdit {
    /// First byte to replace.
    pub start: usize,
    /// First byte after the range.
    pub end: usize,
    /// New text for this range.
    pub replacement: String,
}

impl From<SpanEdit> for SourceEdit {
    fn from(edit: SpanEdit) -> Self {
        Self {
            start: edit.start as usize,
            end: edit.end as usize,
            replacement: edit.replacement,
        }
    }
}

impl SourceEdit {
    pub(super) fn is_deletion(&self) -> bool {
        self.replacement.is_empty()
    }

    /// True when the edit removes the code of its range. The class member
    /// fixer can write an empty `;` class element in place of a removed
    /// member, so a replacement of only `;` and whitespace adds no member or
    /// declaration.
    pub(super) fn removes_its_range(&self) -> bool {
        self.replacement
            .bytes()
            .all(|byte| byte == b';' || byte.is_ascii_whitespace())
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }

    /// True when `self` and `other` overlap and cannot both apply. Two line
    /// deletions may share one line ending: the deletion of the last line
    /// starts at the line ending before it, which the deletion of the line
    /// above also removes. The plan applies such a pair as one deletion.
    fn conflicts_with(&self, other: &Self, content: &str, line_ending: &str) -> bool {
        if !self.overlaps(other) {
            return false;
        }
        let shared = self.start.max(other.start)..self.end.min(other.end);
        !(self.is_deletion() && other.is_deletion() && content.get(shared) == Some(line_ending))
    }
}

/// The result of a request to queue a group of edits for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueOutcome {
    /// The plan holds the edits of the group.
    Queued,
    /// Each edit of the group equals a queued edit or lies inside a queued
    /// deletion. The plan holds no new edit.
    Covered,
    /// One edit of the group is not valid, overlaps another edit of the
    /// group, or overlaps a queued edit. The plan holds no edit of the group.
    Conflict,
}

struct SourceSnapshot {
    content: String,
    meta: EncodingMetadata,
    /// Each queued edit, with the number of the group that queued it.
    edits: Vec<(usize, SourceEdit)>,
    /// The number of groups that went in.
    groups: usize,
    /// True when the kept edits remove the last `import` or `export`
    /// statement of the file. The rewritten text then ends with
    /// `export {};`, so that the file stays a module.
    module_marker: bool,
}

/// The analysed text of each source file that a fixer read, with the edits
/// that the fixers queued against it.
#[derive(Default)]
pub struct SourceSnapshots {
    order: Vec<PathBuf>,
    by_path: FxHashMap<PathBuf, SourceSnapshot>,
}

impl SourceSnapshots {
    /// Return the original text and encoding for this path.
    pub fn get(&self, path: &Path) -> Option<(String, EncodingMetadata)> {
        self.by_path
            .get(path)
            .map(|snapshot| (snapshot.content.clone(), snapshot.meta))
    }

    /// Record the original text before the first edit of this file.
    pub fn insert(&mut self, path: &Path, content: String, meta: EncodingMetadata) {
        self.order.push(path.to_path_buf());
        self.by_path.insert(
            path.to_path_buf(),
            SourceSnapshot {
                content,
                meta,
                edits: Vec::new(),
                groups: 0,
                module_marker: false,
            },
        );
    }

    /// Queue `group` for `path`. All edits of the group go in, or none.
    pub(crate) fn queue(&mut self, path: &Path, mut group: Vec<SourceEdit>) -> QueueOutcome {
        let Some(snapshot) = self.by_path.get_mut(path) else {
            return QueueOutcome::Conflict;
        };
        let content = snapshot.content.as_str();
        let line_ending = snapshot.meta.line_ending;
        let valid = |edit: &SourceEdit| {
            edit.start < edit.end
                && edit.end <= content.len()
                && content.is_char_boundary(edit.start)
                && content.is_char_boundary(edit.end)
        };
        if !group.iter().all(valid) {
            return QueueOutcome::Conflict;
        }
        group.sort_by_key(|edit| (edit.start, edit.end));
        group.dedup();
        // A deletion of a blank line can nest inside a longer deletion.
        // Check every intersecting span, including those past the blank line.
        for (index, edit) in group.iter().enumerate() {
            if group[index + 1..]
                .iter()
                .take_while(|next| next.start < edit.end)
                .any(|next| edit.conflicts_with(next, content, line_ending))
            {
                return QueueOutcome::Conflict;
            }
        }

        let mut fresh = Vec::with_capacity(group.len());
        for edit in group {
            let mut covered = false;
            for (_, queued) in &snapshot.edits {
                if *queued == edit
                    || (queued.is_deletion()
                        && queued.start <= edit.start
                        && edit.end <= queued.end)
                {
                    covered = true;
                } else if edit.conflicts_with(queued, content, line_ending) {
                    return QueueOutcome::Conflict;
                }
            }
            if !covered {
                fresh.push(edit);
            }
        }
        if fresh.is_empty() {
            return QueueOutcome::Covered;
        }
        let group = snapshot.groups;
        snapshot.groups += 1;
        snapshot
            .edits
            .extend(fresh.into_iter().map(|edit| (group, edit)));
        QueueOutcome::Queued
    }

    /// The files that get the statement `export {};` at their end, in the
    /// order of the first read. [`Self::check_edits`] selects them: the kept
    /// edits of such a file remove its last `import` or `export` statement.
    /// Without the statement, TypeScript reads the file as a global script
    /// (issue #6706).
    pub fn module_marker_paths(&self) -> impl Iterator<Item = &Path> {
        self.order.iter().map(PathBuf::as_path).filter(|path| {
            self.by_path
                .get(*path)
                .is_some_and(|snapshot| snapshot.module_marker && !snapshot.edits.is_empty())
        })
    }

    /// `(path, original bytes, new bytes)` for each file with a queued edit,
    /// in the order of the first read.
    #[cfg(test)]
    pub(super) fn into_rewrites(self) -> Vec<(PathBuf, Vec<u8>, Vec<u8>)> {
        self.into_files()
            .into_iter()
            .map(|file| (file.path, file.before, file.after))
            .collect()
    }

    pub(super) fn into_files(mut self) -> Vec<super::FileEdits> {
        let mut rewrites = Vec::new();
        for path in self.order {
            let Some(snapshot) = self.by_path.remove(&path) else {
                continue;
            };
            if snapshot.edits.is_empty() {
                continue;
            }
            let mut edits = ordered_edits(
                &path,
                &snapshot.content,
                snapshot.edits.into_iter().map(|(_, edit)| edit).collect(),
            );
            let mut result =
                apply_ordered(&snapshot.content, snapshot.meta.line_ending, &mut edits);
            if snapshot.module_marker {
                let suffix = crate::post_edit::module_marker_suffix(
                    &snapshot.content,
                    &result,
                    snapshot.meta.line_ending,
                );
                result.push_str(&suffix);
                edits.push(SourceEdit {
                    start: snapshot.content.len(),
                    end: snapshot.content.len(),
                    replacement: suffix,
                });
            }
            let original = bytes_with_optional_bom(snapshot.content, &snapshot.meta);
            let rewritten = bytes_with_optional_bom(result, &snapshot.meta);
            let bom = usize::from(snapshot.meta.had_bom) * 3;
            for edit in &mut edits {
                edit.start += bom;
                edit.end += bom;
            }
            rewrites.push(super::FileEdits {
                path,
                before: original,
                after: rewritten,
                encoding: snapshot.meta,
                edits,
                fixes: Vec::new(),
            });
        }
        rewrites
    }
}

/// `content`, the text of the file at `path`, with `edits` applied. A text
/// that ends with a line ending keeps it.
fn apply_edits(path: &Path, content: &str, line_ending: &str, edits: Vec<SourceEdit>) -> String {
    apply_ordered(
        content,
        line_ending,
        &mut ordered_edits(path, content, edits),
    )
}

/// The edits that the plan writes for the queued `edits`, sorted by start:
/// joined deletions, the deletion of each directive comment that would apply
/// to other code, and a `;` where a deletion would join two statements.
fn ordered_edits(path: &Path, content: &str, mut edits: Vec<SourceEdit>) -> Vec<SourceEdit> {
    remove_orphaned_directives(path, content, &mut edits);
    statement_boundary::separate_statements(path, content, merge_shared_line_endings(edits))
}

fn apply_ordered(content: &str, line_ending: &str, edits: &mut [SourceEdit]) -> String {
    let mut result = content.to_owned();
    for edit in edits.iter().rev() {
        result.replace_range(edit.start..edit.end, &edit.replacement);
    }
    if content.ends_with(line_ending) && !result.ends_with(line_ending) {
        result.push_str(line_ending);
        if let Some(last) = edits.last_mut() {
            last.replacement.push_str(line_ending);
        }
    }
    result
}

/// The edits sorted by start, with each pair of deletions that share a line
/// ending joined to one deletion.
fn merge_shared_line_endings(mut edits: Vec<SourceEdit>) -> Vec<SourceEdit> {
    edits.sort_by_key(|edit| (edit.start, edit.end));
    let mut merged: Vec<SourceEdit> = Vec::with_capacity(edits.len());
    for edit in edits {
        if let Some(last) = merged.last_mut()
            && last.is_deletion()
            && edit.is_deletion()
            && edit.start < last.end
        {
            last.end = last.end.max(edit.end);
            continue;
        }
        merged.push(edit);
    }
    merged
}

/// The byte offset of the start of each element of
/// `content.split(line_ending)`.
fn split_line_starts(content: &str, line_ending: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(
            content
                .match_indices(line_ending)
                .map(|(offset, _)| offset + line_ending.len()),
        )
        .collect()
}

/// The edit that replaces the split elements `first..=last` of `content`
/// with `replacement`, or deletes them when `replacement` is `None`.
pub fn line_edit(
    content: &str,
    line_ending: &str,
    first: usize,
    last: usize,
    replacement: Option<&[String]>,
) -> SourceEdit {
    let starts = split_line_starts(content, line_ending);
    let count = starts.len();
    let text_end = |index: usize| {
        if index + 1 == count {
            content.len()
        } else {
            starts[index + 1] - line_ending.len()
        }
    };
    match replacement {
        Some(lines) if !lines.is_empty() => SourceEdit {
            start: starts[first],
            end: text_end(last),
            replacement: lines.join(line_ending),
        },
        _ if last + 1 < count => SourceEdit {
            start: starts[first],
            end: starts[last + 1],
            replacement: String::new(),
        },
        _ => SourceEdit {
            start: if first > 0 {
                starts[first] - line_ending.len()
            } else {
                0
            },
            end: content.len(),
            replacement: String::new(),
        },
    }
}

/// One deletion for each run of neighbour indexes in `lines`.
pub fn line_deletions(content: &str, line_ending: &str, lines: &[usize]) -> Vec<SourceEdit> {
    let mut sorted = lines.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut edits = Vec::new();
    let mut iter = sorted.into_iter();
    let Some(mut run_first) = iter.next() else {
        return edits;
    };
    let mut run_last = run_first;
    for index in iter {
        if index == run_last + 1 {
            run_last = index;
            continue;
        }
        edits.push(line_edit(content, line_ending, run_first, run_last, None));
        run_first = index;
        run_last = index;
    }
    edits.push(line_edit(content, line_ending, run_first, run_last, None));
    edits
}
