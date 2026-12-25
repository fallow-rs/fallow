//! The post-edit check of the queued source edits.
//!
//! Before the plan writes a file, this check applies the queued edits of the
//! file and compares the facts of the text before and after the edits (see
//! [`crate::post_edit`]). It also checks that each export that the
//! edits remove is an export that the analysis found unused, and that no kept
//! re-export or import of another file still names it. The check drops each group of
//! edits that fails, and keeps the other groups of the file. A file that the
//! check cannot parse before the edit keeps all its text. When the kept groups
//! remove the last `import` or `export` statement of a file, the check marks
//! the file, and the rewrite adds `export {};` so that the file stays a
//! module.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use crate::module_graph::{NamedImport, NamedReExport};
use crate::post_edit::{PostEditViolation, SourceFacts, checks_file};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{SourceEdit, SourceSnapshot, SourceSnapshots, apply_edits};

/// The names of unused value and type exports by absolute path.
#[derive(Default)]
pub struct UnusedExportNames {
    /// Unused value export names, by absolute path.
    pub values: FxHashMap<PathBuf, FxHashSet<String>>,
    /// Unused type-only export names, by absolute path.
    pub types: FxHashMap<PathBuf, FxHashSet<String>>,
}

/// The analysis facts that the cross-file part of the check reads.
pub struct PostEditInput<'a> {
    /// The names of the exports that the analysis found unused, by absolute
    /// path and namespace. An edit may remove only these exports.
    pub unused_exports: &'a UnusedExportNames,
    /// Every named re-export of the project.
    pub re_exports: &'a [NamedReExport],
    /// The named and default imports of the files with unused exports.
    pub imports: &'a [NamedImport],
}

/// One group of edits that the check dropped.
#[derive(Debug)]
pub struct DroppedEdit {
    /// The absolute path of the file.
    pub path: PathBuf,
    /// The 1-based lines of the analysed text that the edits of the group
    /// touch.
    pub lines: Vec<usize>,
    /// Why the check dropped the group.
    pub violation: PostEditViolation,
}

/// The check state of one edited file.
struct FileCheck {
    path: PathBuf,
    before: SourceFacts,
    /// The number of each queued group, in queue order.
    groups: Vec<usize>,
    /// The 1-based lines that each group touches, by position in `groups`.
    lines: Vec<Vec<usize>>,
    /// True for each group that passes the check, by position in `groups`.
    accepted: Vec<bool>,
    /// The text with the accepted groups applied.
    now: TextNow,
    /// The text with every queued group applied.
    planned: TextNow,
    /// The position of each dropped group, with the violation.
    dropped: Vec<(usize, PostEditViolation)>,
}

/// The facts of one file text that the check of the other files reads.
#[derive(Clone, Default)]
struct TextNow {
    exports: FxHashSet<String>,
    value_exports: FxHashSet<String>,
    type_exports: FxHashSet<String>,
    /// The local names of the import bindings.
    imports: FxHashSet<String>,
    is_module: bool,
}

impl TextNow {
    fn of(facts: &SourceFacts) -> Self {
        Self {
            exports: facts.exports().clone(),
            value_exports: facts.value_exports().clone(),
            type_exports: facts.type_exports().clone(),
            imports: facts.import_locals().cloned().collect(),
            is_module: facts.is_module(),
        }
    }
}

/// Each checked file, by path.
type FilesNow = FxHashMap<PathBuf, FileNow>;

/// The text of a checked file with the accepted groups, and with all groups.
struct FileNow {
    accepted: TextNow,
    planned: TextNow,
}

/// What the edits of a file remove of one export name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RemovedName {
    /// The file no longer exports the name. No reader may stay.
    Whole,
    /// The file still exports a value or a type with this name. A reader can
    /// name the one that stays, so only a reader whose removal the check
    /// dropped counts: the plan removed it together with this export.
    OneNamespace,
}

/// The re-exports and imports that name each `(source path, export name)`.
#[derive(Default)]
struct ReaderIndex<'a> {
    re_exports: FxHashMap<(&'a Path, &'a str), Vec<&'a NamedReExport>>,
    imports: FxHashMap<(&'a Path, &'a str), Vec<&'a NamedImport>>,
    /// The files whose exports each file names.
    sources: FxHashMap<&'a Path, FxHashSet<&'a Path>>,
}

impl<'a> ReaderIndex<'a> {
    fn new(input: &PostEditInput<'a>) -> Self {
        let mut index = Self::default();
        for re_export in input.re_exports {
            index
                .sources
                .entry(re_export.path.as_path())
                .or_default()
                .insert(re_export.source_path.as_path());
            index
                .re_exports
                .entry((
                    re_export.source_path.as_path(),
                    re_export.imported_name.as_str(),
                ))
                .or_default()
                .push(re_export);
        }
        for import in input.imports {
            index
                .sources
                .entry(import.path.as_path())
                .or_default()
                .insert(import.source_path.as_path());
            index
                .imports
                .entry((import.source_path.as_path(), import.imported_name.as_str()))
                .or_default()
                .push(import);
        }
        index
    }

    /// Whether a kept re-export or a kept import names the removed export
    /// `name` of the file at `path`. `after` holds the exports that stay in
    /// this file. A file without an entry in `files_now` has no edit.
    fn names_removed_export(
        &self,
        (path, name): (&Path, &str),
        removed: RemovedName,
        after: &ExportSets<'_>,
        files_now: &FilesNow,
    ) -> bool {
        let stays = |reader: &Path, names: fn(&TextNow) -> &FxHashSet<String>, local: &String| {
            let now = files_now.get(reader);
            match removed {
                RemovedName::Whole => now.is_none_or(|now| names(&now.accepted).contains(local)),
                RemovedName::OneNamespace => now.is_some_and(|now| {
                    names(&now.accepted).contains(local) && !names(&now.planned).contains(local)
                }),
            }
        };
        let re_exported = self.re_exports.get(&(path, name)).is_some_and(|readers| {
            readers.iter().any(|re_export| {
                if removed == RemovedName::Whole && re_export.path == path {
                    after.all.contains(&re_export.exported_name)
                } else {
                    stays(
                        &re_export.path,
                        |now| &now.exports,
                        &re_export.exported_name,
                    )
                }
            })
        });
        re_exported
            || self.imports.get(&(path, name)).is_some_and(|readers| {
                readers.iter().any(|import| {
                    import.path != path
                        && stays(&import.path, |now| &now.imports, &import.local_name)
                })
            })
    }
}

impl SourceSnapshots {
    /// Check the queued edits of each file, drop each group that fails, and
    /// return the dropped groups.
    pub(crate) fn check_edits(&mut self, input: &PostEditInput<'_>) -> Vec<DroppedEdit> {
        let readers = ReaderIndex::new(input);
        let (mut checks, unchecked) = self.file_checks();
        self.settle_exports(&mut checks, input.unused_exports, &readers);
        self.take_dropped(checks, unchecked)
    }

    /// One check per edited file, with the groups that pass the file-local
    /// part of the check. Also gives each file of a parsed type that does not
    /// parse before the edit.
    fn file_checks(&self) -> (Vec<FileCheck>, Vec<PathBuf>) {
        let mut checks: Vec<FileCheck> = Vec::new();
        let mut unchecked: Vec<PathBuf> = Vec::new();
        for path in &self.order {
            let Some(snapshot) = self.by_path.get(path) else {
                continue;
            };
            if snapshot.edits.is_empty() {
                continue;
            }
            let Some(before) = SourceFacts::collect(path, &snapshot.content) else {
                if checks_file(path) {
                    unchecked.push(path.clone());
                }
                continue;
            };
            let groups = group_numbers(snapshot);
            let line_starts = line_starts(&snapshot.content);
            let mut check = FileCheck {
                path: path.clone(),
                before,
                lines: groups
                    .iter()
                    .map(|group| group_lines(snapshot, &line_starts, *group))
                    .collect(),
                accepted: vec![true; groups.len()],
                groups,
                now: TextNow::default(),
                planned: TextNow::default(),
                dropped: Vec::new(),
            };
            check.settle(snapshot, |_, _| Ok(()));
            check.planned = if check.dropped.is_empty() {
                check.now.clone()
            } else {
                planned_text(path, snapshot)
            };
            checks.push(check);
        }
        (checks, unchecked)
    }

    /// Drop the groups that remove an export in use. A drop in one file can
    /// restore an import or a re-export, so the files that it names get a new
    /// check.
    fn settle_exports(
        &self,
        checks: &mut [FileCheck],
        unused_exports: &UnusedExportNames,
        readers: &ReaderIndex<'_>,
    ) {
        let mut files_now: FilesNow = checks
            .iter()
            .map(|check| {
                let file = FileNow {
                    accepted: check.now.clone(),
                    planned: check.planned.clone(),
                };
                (check.path.clone(), file)
            })
            .collect();
        let positions: FxHashMap<PathBuf, usize> = checks
            .iter()
            .enumerate()
            .map(|(position, check)| (check.path.clone(), position))
            .collect();
        let mut queue: VecDeque<usize> = (0..checks.len()).collect();
        let mut queued = vec![true; checks.len()];
        while let Some(position) = queue.pop_front() {
            queued[position] = false;
            let check = &mut checks[position];
            let snapshot = &self.by_path[&check.path];
            let path = check.path.clone();
            let exports_check = |before: &SourceFacts, after: &ExportSets<'_>| {
                removed_exports_are_unused(
                    &path,
                    before,
                    after,
                    unused_exports,
                    readers,
                    &files_now,
                )
            };
            let current = ExportSets {
                all: &check.now.exports,
                values: &check.now.value_exports,
                types: &check.now.type_exports,
            };
            if exports_check(&check.before, &current).is_ok() {
                continue;
            }
            check.settle(snapshot, exports_check);
            if let Some(file) = files_now.get_mut(&path) {
                file.accepted = check.now.clone();
            }
            let mut affected: Vec<usize> = readers
                .sources
                .get(path.as_path())
                .into_iter()
                .flatten()
                .filter_map(|source| positions.get(*source).copied())
                .filter(|source| !queued[*source])
                .collect();
            affected.sort_unstable();
            for source in affected {
                queued[source] = true;
                queue.push_back(source);
            }
        }
    }

    /// Remove the edits of each dropped group, and return the dropped groups.
    fn take_dropped(
        &mut self,
        checks: Vec<FileCheck>,
        unchecked: Vec<PathBuf>,
    ) -> Vec<DroppedEdit> {
        let mut dropped = Vec::new();
        for path in unchecked {
            let Some(snapshot) = self.by_path.get_mut(&path) else {
                continue;
            };
            let line_starts = line_starts(&snapshot.content);
            for group in group_numbers(snapshot) {
                dropped.push(DroppedEdit {
                    path: path.clone(),
                    lines: group_lines(snapshot, &line_starts, group),
                    violation: PostEditViolation::DoesNotParse,
                });
            }
            snapshot.edits.clear();
        }
        for check in checks {
            let Some(snapshot) = self.by_path.get_mut(&check.path) else {
                continue;
            };
            snapshot.module_marker = check.before.is_module() && !check.now.is_module;
            for (position, violation) in check.dropped {
                let group = check.groups[position];
                snapshot.edits.retain(|(number, _)| *number != group);
                dropped.push(DroppedEdit {
                    path: check.path.clone(),
                    lines: check.lines[position].clone(),
                    violation,
                });
            }
        }
        dropped
    }
}

/// Borrowed export sets of a checked file after edits.
struct ExportSets<'a> {
    all: &'a FxHashSet<String>,
    values: &'a FxHashSet<String>,
    types: &'a FxHashSet<String>,
}

impl FileCheck {
    /// Keep the accepted groups when they pass together. Otherwise split
    /// them in halves until each failing group is alone, and drop it. After
    /// [`MAX_BISECT_RUNS`] checks, each group of a failing half goes without
    /// more splits. Then drop each accepted group that shares a line with a
    /// dropped group, so that each line of the fix output belongs to written
    /// edits only. `extra` gets the facts before and the exports after the edits.
    fn settle(
        &mut self,
        snapshot: &SourceSnapshot,
        extra: impl Fn(&SourceFacts, &ExportSets<'_>) -> Result<(), PostEditViolation>,
    ) {
        let run = |mask: &[bool]| {
            let facts = evaluate(&self.path, &self.before, snapshot, &self.groups, mask)?;
            let sets = ExportSets {
                all: facts.exports(),
                values: facts.value_exports(),
                types: facts.type_exports(),
            };
            extra(&self.before, &sets)?;
            Ok::<SourceFacts, PostEditViolation>(facts)
        };
        let failure = match run(&self.accepted) {
            Ok(facts) => {
                self.now = TextNow::of(&facts);
                return;
            }
            Err(violation) => violation,
        };
        let candidates: Vec<usize> = (0..self.groups.len())
            .filter(|position| self.accepted[*position])
            .collect();
        let mut mask = vec![false; self.groups.len()];
        let mut dropped = Vec::new();
        let mut budget = MAX_BISECT_RUNS;
        bisect(
            Bisect {
                candidates: &candidates,
                failure: &failure,
            },
            (&mut mask, &mut dropped, &mut budget),
            &run,
        );
        self.drop_shared_lines(&mut mask, &mut dropped);
        match run(&mask) {
            Ok(facts) => {
                self.now = TextNow::of(&facts);
            }
            Err(violation) => {
                for (position, accepted) in mask.iter_mut().enumerate() {
                    if *accepted {
                        *accepted = false;
                        dropped.push((position, violation.clone()));
                    }
                }
                self.now = TextNow::of(&self.before);
            }
        }
        self.accepted = mask;
        self.dropped.extend(dropped);
    }

    fn drop_shared_lines(&self, mask: &mut [bool], dropped: &mut Vec<(usize, PostEditViolation)>) {
        let mut gone_lines: FxHashSet<usize> = FxHashSet::default();
        let mut position = 0;
        while position < dropped.len() {
            let (gone, violation) = dropped[position].clone();
            gone_lines.extend(self.lines[gone].iter().copied());
            for kept in 0..mask.len() {
                if mask[kept]
                    && self.lines[kept]
                        .iter()
                        .any(|line| gone_lines.contains(line))
                {
                    mask[kept] = false;
                    dropped.push((kept, violation.clone()));
                }
            }
            position += 1;
        }
    }
}

/// The number of checks that one failing file gets before each group of a
/// failing half goes without more splits. Each check parses the file.
const MAX_BISECT_RUNS: usize = 64;

/// One step of [`bisect`]: the candidates, and the violation of the set that
/// holds them.
#[derive(Clone, Copy)]
struct Bisect<'c> {
    candidates: &'c [usize],
    failure: &'c PostEditViolation,
}

/// Accept the candidates on top of `mask` when they pass together.
/// Otherwise split them, and drop a candidate that fails alone. When the
/// budget is used up, drop each candidate of a failing set.
fn bisect(
    step: Bisect<'_>,
    (mask, dropped, budget): (
        &mut Vec<bool>,
        &mut Vec<(usize, PostEditViolation)>,
        &mut usize,
    ),
    run: &impl Fn(&[bool]) -> Result<SourceFacts, PostEditViolation>,
) {
    let Bisect {
        candidates,
        failure,
    } = step;
    if candidates.is_empty() {
        return;
    }
    if *budget == 0 {
        dropped.extend(
            candidates
                .iter()
                .map(|position| (*position, failure.clone())),
        );
        return;
    }
    *budget -= 1;
    let mut trial = mask.clone();
    for position in candidates {
        trial[*position] = true;
    }
    let Err(violation) = run(&trial) else {
        *mask = trial;
        return;
    };
    if let [only] = candidates {
        dropped.push((*only, violation));
        return;
    }
    let (left, right) = candidates.split_at(candidates.len() / 2);
    let half = |candidates| Bisect {
        candidates,
        failure: &violation,
    };
    bisect(half(left), (mask, dropped, budget), run);
    bisect(half(right), (mask, dropped, budget), run);
}

/// The text of a file with every queued edit applied, without a check. Empty
/// when that text does not parse.
fn planned_text(path: &Path, snapshot: &SourceSnapshot) -> TextNow {
    let edits: Vec<SourceEdit> = snapshot
        .edits
        .iter()
        .map(|(_, edit)| edit.clone())
        .collect();
    let text = apply_edits(path, &snapshot.content, snapshot.meta.line_ending, edits);
    SourceFacts::collect(path, &text)
        .map(|facts| TextNow::of(&facts))
        .unwrap_or_default()
}

/// The distinct group numbers of the queued edits, in queue order.
fn group_numbers(snapshot: &SourceSnapshot) -> Vec<usize> {
    let mut groups: Vec<usize> = snapshot.edits.iter().map(|(group, _)| *group).collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

/// Check the text with the edits of the groups that `mask` selects applied.
fn evaluate(
    path: &Path,
    before: &SourceFacts,
    snapshot: &SourceSnapshot,
    groups: &[usize],
    mask: &[bool],
) -> Result<SourceFacts, PostEditViolation> {
    let selected: FxHashSet<usize> = groups
        .iter()
        .zip(mask)
        .filter(|(_, selected)| **selected)
        .map(|(group, _)| *group)
        .collect();
    let edits: Vec<SourceEdit> = snapshot
        .edits
        .iter()
        .filter(|(group, _)| selected.contains(group))
        .map(|(_, edit)| edit.clone())
        .collect();
    let deleted: Vec<(u32, u32)> = edits
        .iter()
        .filter(|edit| removes_its_range(edit))
        .map(|edit| {
            (
                u32::try_from(edit.start).unwrap_or(u32::MAX),
                u32::try_from(edit.end).unwrap_or(u32::MAX),
            )
        })
        .collect();
    let after = apply_edits(path, &snapshot.content, snapshot.meta.line_ending, edits);
    before.check(path, &after, &deleted)
}

/// True when the edit removes the code of its range. The class member fixer
/// can write an empty `;` class element in place of a removed member, so a
/// replacement of only `;` and whitespace adds no member or declaration.
fn removes_its_range(edit: &SourceEdit) -> bool {
    edit.replacement
        .bytes()
        .all(|byte| byte == b';' || byte.is_ascii_whitespace())
}

/// Check that each export that the edits remove is unused in its namespace,
/// and that no kept re-export or import names it.
fn removed_exports_are_unused(
    path: &Path,
    before: &SourceFacts,
    after: &ExportSets<'_>,
    unused_exports: &UnusedExportNames,
    readers: &ReaderIndex<'_>,
    files_now: &FilesNow,
) -> Result<(), PostEditViolation> {
    let unused_values = unused_exports.values.get(path);
    let unused_types = unused_exports.types.get(path);
    let mut removed_values: Vec<&String> =
        before.value_exports().difference(after.values).collect();
    removed_values.sort();
    if let Some(name) = removed_values
        .into_iter()
        .find(|name| !unused_values.is_some_and(|names| names.contains(*name)))
    {
        return Err(PostEditViolation::ExportInUse { name: name.clone() });
    }
    let mut removed_types: Vec<&String> = before.type_exports().difference(after.types).collect();
    removed_types.sort();
    if let Some(name) = removed_types.into_iter().find(|name| {
        let in_types = unused_types.is_some_and(|names| names.contains(*name));
        let in_values = unused_values.is_some_and(|names| names.contains(*name));
        if before.value_exports().contains(*name) {
            !in_types
        } else {
            !in_types && !in_values
        }
    }) {
        return Err(PostEditViolation::ExportInUse { name: name.clone() });
    }
    let restored_reader = before
        .value_exports()
        .difference(after.values)
        .chain(before.type_exports().difference(after.types))
        .filter(|name| after.all.contains(*name))
        .filter(|name| {
            readers.names_removed_export((path, name), RemovedName::OneNamespace, after, files_now)
        })
        .min();
    if let Some(name) = restored_reader {
        return Err(PostEditViolation::ExportInUse { name: name.clone() });
    }
    let mut removed: Vec<&String> = before.exports().difference(after.all).collect();
    removed.sort();
    for name in removed {
        let found_unused = unused_values.is_some_and(|names| names.contains(name))
            || unused_types.is_some_and(|names| names.contains(name));
        if !found_unused
            || readers.names_removed_export((path, name), RemovedName::Whole, after, files_now)
        {
            return Err(PostEditViolation::ExportInUse { name: name.clone() });
        }
    }
    Ok(())
}

/// The byte offset of the start of each line of `content`.
fn line_starts(content: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(content.match_indices('\n').map(|(offset, _)| offset + 1))
        .collect()
}

/// The 1-based lines that the edits of `group` touch. A deletion that starts
/// at the line ending before a line touches that line, not the line before.
/// `line_starts` holds the start of each line of the analysed text.
fn group_lines(snapshot: &SourceSnapshot, line_starts: &[usize], group: usize) -> Vec<usize> {
    let content = snapshot.content.as_str();
    let line_ending = snapshot.meta.line_ending;
    let line_of = |offset: usize| line_starts.partition_point(|start| *start <= offset);
    let mut lines = Vec::new();
    for (_, edit) in snapshot.edits.iter().filter(|(number, _)| *number == group) {
        let mut start = edit.start;
        if edit.replacement.is_empty()
            && content
                .get(start..edit.end)
                .is_some_and(|text| text.len() > line_ending.len() && text.starts_with(line_ending))
        {
            start += line_ending.len();
        }
        let last = edit.end.saturating_sub(1).max(start);
        lines.extend(line_of(start)..=line_of(last));
    }
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// The names of the value and type exports that the analysis found unused,
/// separated by namespace and keyed by absolute path. The namespace comes from
/// the declaration, not from the report section: `effect.schemaExportsAsTypes`
/// reports a schema value as an unused type.
pub fn unused_export_names(results: &fallow_types::results::AnalysisResults) -> UnusedExportNames {
    let mut names = UnusedExportNames::default();
    for finding in &results.unused_exports {
        names
            .values
            .entry(finding.export.path.clone())
            .or_default()
            .insert(finding.export.export_name.clone());
    }
    for finding in &results.unused_types {
        let namespace = if finding.export.is_type_only {
            &mut names.types
        } else {
            &mut names.values
        };
        namespace
            .entry(finding.export.path.clone())
            .or_default()
            .insert(finding.export.export_name.clone());
    }
    names
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_replacement_of_only_semicolons_removes_its_range() {
        let edit = |replacement: &str| SourceEdit {
            start: 0,
            end: 1,
            replacement: replacement.to_string(),
        };
        assert!(removes_its_range(&edit("")));
        assert!(removes_its_range(&edit("  ;")));
        assert!(removes_its_range(&edit("  ;\r\n")));
        assert!(!removes_its_range(&edit("export ")));
        assert!(!removes_its_range(&edit("a;")));
    }

    /// Run the bisect over `count` candidates, where the candidates in `bad`
    /// fail, and return the dropped positions and the number of checks.
    fn run_bisect(count: usize, bad: &[usize]) -> (Vec<usize>, usize) {
        let runs = Cell::new(0);
        let run = |mask: &[bool]| {
            runs.set(runs.get() + 1);
            if bad.iter().any(|position| mask[*position]) {
                Err(PostEditViolation::DoesNotParse)
            } else {
                Ok(SourceFacts::default())
            }
        };
        let candidates: Vec<usize> = (0..count).collect();
        let mut mask = vec![false; count];
        let mut dropped = Vec::new();
        let mut budget = MAX_BISECT_RUNS;
        bisect(
            Bisect {
                candidates: &candidates,
                failure: &PostEditViolation::DoesNotParse,
            },
            (&mut mask, &mut dropped, &mut budget),
            &run,
        );
        let mut positions: Vec<usize> = dropped.into_iter().map(|(position, _)| position).collect();
        positions.sort_unstable();
        for position in &positions {
            assert!(!mask[*position], "a dropped group is not accepted");
        }
        (positions, runs.get())
    }

    #[test]
    fn bisect_finds_one_failing_group_in_few_checks() {
        let (dropped, runs) = run_bisect(1000, &[637]);
        assert_eq!(dropped, [637]);
        assert!(runs <= 2 * 11, "{runs} checks");
    }

    #[test]
    fn bisect_stops_after_its_budget_when_every_group_fails() {
        let bad: Vec<usize> = (0..1000).collect();
        let (dropped, runs) = run_bisect(1000, &bad);
        assert_eq!(runs, MAX_BISECT_RUNS);
        assert_eq!(dropped, bad);
    }
}
