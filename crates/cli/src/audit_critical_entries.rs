//! The `critical_entries` section of the review brief.
//!
//! Each side of the audit records the eager closure of each
//! `--critical-entry` selector (see `fallow_engine::critical_entries`). This
//! module compares the head side with the base snapshot and renders the
//! result. The section reports static reachability of project modules only.
//! It never changes the verdict or the exit code.

use std::path::{Path, PathBuf};

use fallow_engine::critical_entries::{
    CriticalEntryMatch, CriticalEntrySide, FoundEntry, critical_entry_side, line_of_offset,
};
use fallow_engine::module_graph::relative_key_path;
use fallow_output::{
    AddedEagerModule, CRITICAL_ENTRY_LIST_CAP, CriticalEntriesReport, CriticalEntry,
    CriticalEntryNotMeasuredReason, CriticalEntryStatus, EagerModule, NewEagerEdge,
};
use rustc_hash::FxHashSet;

use crate::check::CheckResult;

/// The critical-entry side of one analysis pass, from the module graph that
/// the pass retained. `None` without selectors or without a retained graph.
/// `import_tree` keeps the import tree for the witnesses of the head side.
pub(super) fn side_from_check(
    check: &CheckResult,
    selectors: &[String],
    import_tree: bool,
) -> Option<CriticalEntrySide> {
    if selectors.is_empty() {
        return None;
    }
    let graph = check
        .shared_parse
        .as_ref()
        .and_then(|shared| shared.analysis_output.as_ref())
        .and_then(|output| output.graph.as_ref())?;
    Some(critical_entry_side(
        graph,
        &check.config.root,
        selectors,
        import_tree,
    ))
}

/// The selectors of a base pass. Each selector that names the head path of
/// a file renamed since `base_ref` names the base path instead, so a renamed
/// entry still compares with its base closure. A selector without an
/// extension follows a rename of the same stem. Git cannot run inside the
/// base checkout, so the renames come from the head checkout.
pub(super) fn base_selectors(
    selectors: &[String],
    head_root: &Path,
    base_ref: Option<&str>,
) -> Vec<String> {
    if selectors.is_empty() {
        return Vec::new();
    }
    let renames = base_ref
        .map(|base_ref| fallow_engine::audit::audit_run::renamed_files(head_root, base_ref))
        .unwrap_or_default();
    // Git names the renamed files under its canonical top-level directory.
    let root = dunce::canonicalize(head_root).unwrap_or_else(|_| head_root.to_path_buf());
    let pairs: Vec<(String, String)> = renames
        .iter()
        .map(|rename| {
            (
                relative_key_path(&rename.to, &root),
                relative_key_path(&rename.from, &root),
            )
        })
        .collect();
    selectors
        .iter()
        .map(|selector| {
            pairs
                .iter()
                .find_map(|(to, from)| {
                    if to == selector {
                        return Some(from.clone());
                    }
                    let to_stem = fallow_engine::critical_entries::path_stem(to)?;
                    let from_stem = fallow_engine::critical_entries::path_stem(from)?;
                    (to_stem == selector).then(|| from_stem.to_string())
                })
                .unwrap_or_else(|| selector.clone())
        })
        .collect()
}

/// The inputs of one comparison.
pub struct CompareInput<'a> {
    pub selectors: &'a [String],
    /// The head side. `None` when the audit ran no analysis.
    pub head: Option<&'a CriticalEntrySide>,
    /// The primary base side and the side of each inherited base. `None`
    /// when the audit has no base snapshot.
    pub base: Option<(&'a CriticalEntrySide, &'a [Option<CriticalEntrySide>])>,
    /// Root-relative paths of the changed files.
    pub changed: &'a FxHashSet<String>,
    /// Root of the head checkout, to read the import lines of the witnesses.
    pub root: &'a Path,
}

/// The report of an audit, or `None` off the brief path or without
/// selectors.
pub(super) fn report(
    opts: &super::AuditOptions<'_>,
    check: Option<&CheckResult>,
    base: Option<&fallow_engine::audit::audit_run::AuditKeySnapshot>,
    changed_files: &FxHashSet<PathBuf>,
) -> Option<CriticalEntriesReport> {
    let selectors = opts.critical_entries;
    if !opts.flags.contains(crate::audit::AuditFlags::BRIEF) || selectors.is_empty() {
        return None;
    }
    let head = check.and_then(|check| check.critical_entries.as_ref());
    let root = check.map_or_else(PathBuf::new, |check| check.config.root.clone());
    let changed: FxHashSet<String> = changed_files
        .iter()
        .map(|path| relative_key_path(path, &root))
        .collect();
    let base = base.and_then(|snapshot| {
        snapshot
            .critical_entries
            .as_ref()
            .map(|side| (side, snapshot.inherited_critical_entries.as_slice()))
    });
    Some(compare(&CompareInput {
        selectors,
        head,
        base,
        changed: &changed,
        root: &root,
    }))
}

/// Compare the head side with the base sides, one row per selector.
pub fn compare(input: &CompareInput<'_>) -> CriticalEntriesReport {
    let entries = input
        .selectors
        .iter()
        .enumerate()
        .map(|(index, selector)| entry(input, index, selector))
        .collect();
    CriticalEntriesReport { entries }
}

fn entry(input: &CompareInput<'_>, index: usize, selector: &str) -> CriticalEntry {
    let mut row = empty_row(selector);
    let Some(head) = input.head.and_then(|side| side.entries.get(index)) else {
        row.status = CriticalEntryStatus::NotMeasured;
        row.reason = Some(CriticalEntryNotMeasuredReason::NoAnalysis);
        return row;
    };
    if let CriticalEntryMatch::Found(found) = head {
        row.head_path = Some(found.path.clone());
        row.head_eager_modules = Some(found.eager.len());
    }
    let Some((primary, inherited)) = input.base else {
        row.status = CriticalEntryStatus::NotMeasured;
        row.reason = Some(CriticalEntryNotMeasuredReason::NoBase);
        return row;
    };
    let missing = CriticalEntryMatch::Missing;
    let base = primary.entries.get(index).unwrap_or(&missing);
    // The primary base first, then each inherited base. A base without a
    // side for this selector counts as a base without the entry.
    let bases: Vec<&CriticalEntryMatch> = std::iter::once(base)
        .chain(inherited.iter().map(|side| {
            side.as_ref()
                .and_then(|side| side.entries.get(index))
                .unwrap_or(&missing)
        }))
        .collect();
    let first_found = bases.iter().find_map(|side| match side {
        CriticalEntryMatch::Found(found) => Some(found),
        _ => None,
    });
    if let Some(found) = first_found {
        row.base_path = Some(found.path.clone());
        row.base_eager_modules = Some(found.eager.len());
    }
    row.status = match (head, base) {
        (CriticalEntryMatch::Ambiguous(_), _) | (_, CriticalEntryMatch::Ambiguous(_)) => {
            row.candidates = candidates(head, base);
            CriticalEntryStatus::Ambiguous
        }
        (CriticalEntryMatch::Found(found), _) if !found.reachable => {
            CriticalEntryStatus::Unreachable
        }
        (CriticalEntryMatch::Found(head), _) if first_found.is_some() => {
            fill_changes(&mut row, head, &BaseSets::new(&bases), input);
            CriticalEntryStatus::Measured
        }
        (CriticalEntryMatch::Found(_), _) => CriticalEntryStatus::AddedEntry,
        (CriticalEntryMatch::Missing, CriticalEntryMatch::Found(_)) => {
            CriticalEntryStatus::RemovedEntry
        }
        (CriticalEntryMatch::Missing, CriticalEntryMatch::Missing) => {
            CriticalEntryStatus::Unresolved
        }
    };
    row
}

fn empty_row(selector: &str) -> CriticalEntry {
    CriticalEntry {
        selector: selector.to_string(),
        status: CriticalEntryStatus::Unresolved,
        reason: None,
        base_path: None,
        head_path: None,
        base_eager_modules: None,
        head_eager_modules: None,
        candidates: Vec::new(),
        added_eager_count: None,
        added_eager: None,
        removed_eager_count: None,
        removed_eager: None,
        changed_eager_count: None,
        changed_eager: None,
    }
}

fn candidates(head: &CriticalEntryMatch, base: &CriticalEntryMatch) -> Vec<String> {
    let mut all: Vec<String> = [head, base]
        .into_iter()
        .flat_map(|side| match side {
            CriticalEntryMatch::Ambiguous(paths) => paths.clone(),
            CriticalEntryMatch::Found(found) => vec![found.path.clone()],
            CriticalEntryMatch::Missing => Vec::new(),
        })
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The eager closures of all bases of one entry. A module that any base
/// loads eagerly is not new. A module that one base does not load eagerly
/// was not removed by the change. A base without the entry loads nothing
/// eagerly for it.
struct BaseSets<'a> {
    any: FxHashSet<&'a str>,
    every: FxHashSet<&'a str>,
}

impl<'a> BaseSets<'a> {
    fn new(bases: &[&'a CriticalEntryMatch]) -> Self {
        let mut any: FxHashSet<&str> = FxHashSet::default();
        let mut every: Option<FxHashSet<&str>> = None;
        for side in bases {
            let eager: FxHashSet<&str> = match side {
                CriticalEntryMatch::Found(found) => {
                    found.eager.iter().map(String::as_str).collect()
                }
                _ => FxHashSet::default(),
            };
            every = Some(match every {
                Some(mut kept) => {
                    kept.retain(|path| eager.contains(path));
                    kept
                }
                None => eager.clone(),
            });
            any.extend(eager);
        }
        Self {
            any,
            every: every.unwrap_or_default(),
        }
    }
}

fn fill_changes(
    row: &mut CriticalEntry,
    head: &FoundEntry,
    bases: &BaseSets<'_>,
    input: &CompareInput<'_>,
) {
    let head_set: FxHashSet<&str> = head.eager.iter().map(String::as_str).collect();
    let added: Vec<usize> = (0..head.eager.len())
        .filter(|&at| !bases.any.contains(head.eager[at].as_str()))
        .collect();
    let mut removed: Vec<&str> = bases
        .every
        .iter()
        .copied()
        .filter(|path| !head_set.contains(path))
        .collect();
    removed.sort_unstable();
    let changed: Vec<&str> = head
        .eager
        .iter()
        .map(String::as_str)
        .filter(|path| input.changed.contains(*path) && bases.any.contains(path))
        .collect();

    row.added_eager_count = Some(added.len());
    row.added_eager = Some(
        added
            .iter()
            .take(CRITICAL_ENTRY_LIST_CAP)
            .map(|&at| added_module(head, at, bases, input.root))
            .collect(),
    );
    row.removed_eager_count = Some(removed.len());
    row.removed_eager = Some(eager_modules(&removed));
    row.changed_eager_count = Some(changed.len());
    row.changed_eager = Some(eager_modules(&changed));
}

fn eager_modules(paths: &[&str]) -> Vec<EagerModule> {
    paths
        .iter()
        .take(CRITICAL_ENTRY_LIST_CAP)
        .map(|path| EagerModule {
            path: (*path).to_string(),
        })
        .collect()
}

fn added_module(
    head: &FoundEntry,
    at: usize,
    bases: &BaseSets<'_>,
    root: &Path,
) -> AddedEagerModule {
    let chain = head.chain_to(at).unwrap_or_default();
    let witness = chain.iter().map(|&step| head.eager[step].clone()).collect();
    // The import after the last module on the chain that a base loads
    // eagerly. Every later module is new, so this import brings the module
    // in even when an earlier part of the chain is new as well.
    let new_edge = chain
        .iter()
        .rposition(|&step| bases.any.contains(head.eager[step].as_str()))
        .filter(|&position| position + 1 < chain.len())
        .map(|position| {
            let importer = &head.eager[chain[position]];
            let target = chain[position + 1];
            let line = head
                .reached_by
                .get(target)
                .copied()
                .flatten()
                .and_then(|link| link.span_start)
                .and_then(|start| line_of_offset(root, importer, start));
            NewEagerEdge {
                importer: importer.clone(),
                line,
                target: head.eager[target].clone(),
            }
        });
    AddedEagerModule {
        path: head.eager[at].clone(),
        witness,
        new_edge,
    }
}

/// The human lines of the section, or no lines without the section.
pub fn human_lines(report: Option<&CriticalEntriesReport>) -> Vec<String> {
    let Some(report) = report else {
        return Vec::new();
    };
    let mut lines = vec!["  critical entries:".to_string()];
    for entry in &report.entries {
        lines.extend(entry_lines(entry, "    "));
    }
    lines
}

/// The human lines of one entry: the summary line, then one line for each
/// listed added and removed module. Each line starts with `indent`.
pub fn entry_lines(entry: &CriticalEntry, indent: &str) -> Vec<String> {
    let mut lines = vec![format!("{indent}{}", summary_line(entry))];
    for module in entry.added_eager.iter().flatten() {
        let via = module.new_edge.as_ref().map_or_else(String::new, |edge| {
            let line = edge
                .line
                .map_or_else(String::new, |line| format!(":{line}"));
            format!("  via {}{line}", edge.importer)
        });
        lines.push(format!("{indent}  + {}{via}", module.path));
    }
    for module in entry.removed_eager.iter().flatten() {
        lines.push(format!("{indent}  - {}", module.path));
    }
    let shown = entry.added_eager.as_ref().map_or(0, Vec::len)
        + entry.removed_eager.as_ref().map_or(0, Vec::len);
    let total = entry.added_eager_count.unwrap_or(0) + entry.removed_eager_count.unwrap_or(0);
    if total > shown {
        lines.push(format!("{indent}  ... {} more not listed", total - shown));
    }
    lines
}

fn summary_line(entry: &CriticalEntry) -> String {
    let name = entry.head_path.as_deref().unwrap_or(&entry.selector);
    match entry.status {
        CriticalEntryStatus::Measured => {
            let added = entry.added_eager_count.unwrap_or(0);
            let removed = entry.removed_eager_count.unwrap_or(0);
            let changed = entry.changed_eager_count.unwrap_or(0);
            let counts = format!(
                "{} -> {} eager modules",
                entry.base_eager_modules.unwrap_or(0),
                entry.head_eager_modules.unwrap_or(0)
            );
            if added == 0 && removed == 0 {
                format!("{name}: no eager change ({counts}, {changed} edited)")
            } else {
                format!("{name}: +{added} / -{removed} eager ({counts}, {changed} edited)")
            }
        }
        CriticalEntryStatus::AddedEntry => format!(
            "{name}: new entry, {} eager modules",
            entry.head_eager_modules.unwrap_or(0)
        ),
        CriticalEntryStatus::RemovedEntry => format!(
            "{}: not on head (was {} eager modules)",
            entry.base_path.as_deref().unwrap_or(&entry.selector),
            entry.base_eager_modules.unwrap_or(0)
        ),
        CriticalEntryStatus::Unresolved => {
            format!("{name}: no module has this path on base or head")
        }
        CriticalEntryStatus::Unreachable => {
            format!("{name}: no runtime entry point loads this module")
        }
        CriticalEntryStatus::Ambiguous => format!(
            "{name}: matches {}; pass the full path",
            entry.candidates.join(", ")
        ),
        CriticalEntryStatus::NotMeasured => match entry.reason {
            Some(CriticalEntryNotMeasuredReason::NoAnalysis) => {
                format!("{name}: not measured, the change has no analyzed file")
            }
            _ => format!("{name}: not measured, no base snapshot"),
        },
    }
}

#[cfg(test)]
#[path = "audit_critical_entries_tests.rs"]
mod tests;
