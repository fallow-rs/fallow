//! Moves of the findings that an audit compares between two result sets.

use std::path::Path;

use fallow_types::identity::{IdentifiedFinding, IdentityPaths};
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashMap;

use super::collection_keys;
use super::renames::first_path;

/// Where [`split_compared_findings`] puts one finding.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SplitPart {
    /// The finding stays in the input.
    Stays,
    /// The finding moves to the first result.
    First,
    /// The finding moves to the second result.
    Second,
}

/// Move findings out of `results` into two other result sets, in result order.
///
/// `part_of` gets the JSON key of the collection and the audit key of the
/// finding. `on_added_line` decides the occurrence number of equal findings,
/// see [`keys_with_added_lines_last`]. Only the collections of the audit
/// ledger take part.
///
/// `hidden` holds findings of the same side that `results` does not have.
/// They take part first, so `part_of` also gets their keys, and an equal
/// finding in `results` gets a later occurrence number. They do not move.
pub fn split_compared_findings(
    results: &mut AnalysisResults,
    hidden: Option<&AnalysisResults>,
    root: &Path,
    on_added_line: &dyn Fn(&str, u32) -> bool,
    mut part_of: impl FnMut(&str, &str) -> SplitPart,
) -> [AnalysisResults; 2] {
    let mut first = AnalysisResults::default();
    let mut second = AnalysisResults::default();
    macro_rules! split {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            let hidden = hidden.map_or(&[][..], |hidden| &hidden.$field);
            if !$field.is_empty() || !hidden.is_empty() {
                let mut findings = hidden.to_vec();
                findings.append($field);
                let parts: Vec<SplitPart> =
                    keys_with_added_lines_last(&findings, hidden.len(), root, on_added_line)
                        .iter()
                        .map(|key| part_of($collection, key))
                        .collect();
                for (finding, part) in findings.into_iter().zip(parts).skip(hidden.len()) {
                    match part {
                        SplitPart::Stays => $field.push(finding),
                        SplitPart::First => first.$field.push(finding),
                        SplitPart::Second => second.$field.push(finding),
                    }
                }
            }
        };
    }
    for_each_ledger_collection!(results, split);
    [first, second]
}

/// The audit keys of `items`, like [`collection_keys`], but a finding on an
/// added line gets its occurrence number after the equal findings on other
/// lines.
///
/// Equal findings have the same key, so the base keys cannot tell them apart.
/// The finding that the change wrote then gets the occurrence that the base
/// does not have. `on_added_line` gets a root-relative path and a line, and
/// runs only for equal findings. The first `hidden` items come before every
/// other equal finding.
fn keys_with_added_lines_last<T: IdentifiedFinding>(
    items: &[T],
    hidden: usize,
    root: &Path,
    on_added_line: &dyn Fn(&str, u32) -> bool,
) -> Vec<String> {
    let mut keys = collection_keys(items, root);
    if !keys.iter().any(|key| key.contains(":~")) {
        return keys;
    }
    let paths = IdentityPaths::new(root);
    let mut equal: FxHashMap<String, Vec<usize>> = FxHashMap::default();
    for (index, item) in items.iter().enumerate() {
        equal
            .entry(item.canonical_key(&paths))
            .or_default()
            .push(index);
    }
    for (key, indexes) in equal {
        if indexes.len() < 2 {
            continue;
        }
        let Some(path) = first_path(&key) else {
            continue;
        };
        let numbered: Vec<String> = indexes
            .iter()
            .map(|&index| std::mem::take(&mut keys[index]))
            .collect();
        let mut order = indexes;
        order.sort_by_cached_key(|&index| {
            index >= hidden && on_added_line(&path, items[index].tiebreak_position().0)
        });
        for (index, key) in order.into_iter().zip(numbered) {
            keys[index] = key;
        }
    }
    keys
}

/// One finding of the audit ledger: its collection, its canonical key and its
/// position.
pub type ComparedFinding = (&'static str, String, (u32, u32, u32));

/// Visit the findings of the audit ledger collections of `results` in ledger
/// order, each with the audit key that the ledger gives it.
pub fn visit_compared_findings(
    results: &AnalysisResults,
    root: &Path,
    mut visit: impl FnMut(ComparedFinding, &str),
) {
    let paths = IdentityPaths::new(root);
    macro_rules! visit_collection {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            for (finding, key) in $field.iter().zip(collection_keys($field, root)) {
                let position = finding.tiebreak_position();
                visit(($collection, finding.canonical_key(&paths), position), &key);
            }
        };
    }
    for_each_ledger_collection!(results, visit_collection);
}

/// Run `narrow` on `results`, and return its result with the findings of the
/// audit ledger collections that it removed or changed.
pub fn hiding_compared_findings<R>(
    results: &mut AnalysisResults,
    root: &Path,
    narrow: impl FnOnce(&mut AnalysisResults) -> R,
) -> (R, AnalysisResults) {
    let mut hidden = clone_compared_findings(results);
    let output = narrow(results);
    let mut kept = FindingCounts::of(results, root);
    let paths = IdentityPaths::new(root);
    macro_rules! remove_kept {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            $field.retain(|finding| {
                let key = finding.canonical_key(&paths);
                !kept.take(&($collection, key, finding.tiebreak_position()))
            });
        };
    }
    let compared = &mut hidden;
    for_each_ledger_collection!(compared, remove_kept);
    (output, hidden)
}

/// The number of findings with one key and one position.
pub struct FindingCounts(FxHashMap<ComparedFinding, usize>);

impl FindingCounts {
    pub fn of(results: &AnalysisResults, root: &Path) -> Self {
        let mut counts: FxHashMap<ComparedFinding, usize> = FxHashMap::default();
        visit_compared_findings(results, root, |finding, _| {
            *counts.entry(finding).or_default() += 1;
        });
        Self(counts)
    }

    /// Remove one such finding. `false` when none is left.
    pub fn take(&mut self, finding: &ComparedFinding) -> bool {
        match self.0.get_mut(finding) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        }
    }
}

/// Move every finding of the audit ledger collections of `from` to the end of
/// the same collection of `results`.
pub fn append_compared_findings(results: &mut AnalysisResults, from: &mut AnalysisResults) {
    macro_rules! append {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            $field.append(&mut from.$field);
        };
    }
    for_each_ledger_collection!(results, append);
}

/// Run `narrow` on `results` without the collections that an audit compares.
///
/// The suppressed semantic groups stay as well: type-aware refinement turns
/// them into stale suppressions, and an audit compares those.
pub fn keeping_compared_findings(
    results: &mut AnalysisResults,
    narrow: impl FnOnce(&mut AnalysisResults),
) {
    let mut compared = AnalysisResults::default();
    append_compared_findings(&mut compared, results);
    let groups = std::mem::take(&mut results.suppressed_semantic_groups);
    narrow(results);
    results.suppressed_semantic_groups = groups;
    append_compared_findings(results, &mut compared);
}

/// A copy of the audit ledger collections of `results`.
pub fn clone_compared_findings(results: &AnalysisResults) -> AnalysisResults {
    let mut copy = AnalysisResults::default();
    macro_rules! clone_into {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            copy.$field.clone_from($field);
        };
    }
    for_each_ledger_collection!(results, clone_into);
    copy
}
