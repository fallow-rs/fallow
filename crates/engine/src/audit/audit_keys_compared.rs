//! Moves of the findings that an audit compares between two result sets.

use std::path::Path;

use fallow_types::identity::{IdentifiedFinding, IdentityPaths};
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use super::collection_keys;
use super::renames::first_path;

/// Inputs that order equal findings before assigning occurrence numbers so
/// inherited findings keep the base keys.
#[derive(Clone, Copy)]
pub struct EqualFindingOrder<'a> {
    /// Whether the change added the given line in a root-relative path.
    pub on_added_line: &'a dyn Fn(&str, u32) -> bool,
    /// Root-relative paths touched by the change. Base line numbers apply only
    /// to files outside this set, where line numbers match across sides.
    pub touched_paths: &'a FxHashSet<String>,
    /// Sorted base source lines per canonical suppression key.
    pub base_suppression_lines: Option<&'a FxHashMap<String, Vec<u32>>>,
}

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
/// finding. `order` decides the order of equal findings,
/// see [`keys_with_added_lines_last`]. Only the collections of the audit
/// ledger take part.
///
/// `hidden` holds findings of the same side that `results` does not have.
/// They take part first, so `part_of` also gets their keys, with `true` as its
/// last argument, and an equal finding in `results` gets a later occurrence
/// number. They do not move. When a hidden finding is new and an equal finding
/// in `results` is inherited, the two change places.
pub fn split_compared_findings(
    results: &mut AnalysisResults,
    hidden: Option<&AnalysisResults>,
    root: &Path,
    order: &EqualFindingOrder<'_>,
    mut part_of: impl FnMut(&str, &str, bool) -> SplitPart,
) -> [AnalysisResults; 2] {
    let mut first = AnalysisResults::default();
    let mut second = AnalysisResults::default();
    macro_rules! split {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            let hidden = hidden.map_or(&[][..], |hidden| &hidden.$field);
            if !$field.is_empty() || !hidden.is_empty() {
                let mut findings = hidden.to_vec();
                findings.append($field);
                let parts: Vec<SplitPart> = keys_with_added_lines_last(&mut findings, root, order)
                    .iter()
                    .enumerate()
                    .map(|(index, key)| part_of($collection, key, index < hidden.len()))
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

/// The audit keys of `items`, like [`collection_keys`]. Before that, equal
/// findings change places, so those on an added line (or absent from the base
/// line set of an untouched file) come after the others.
///
/// Equal findings have the same key, so the base keys cannot tell them apart.
/// Placing new findings last gives them the occurrence suffixes that the base
/// does not have. When a caller hides the first findings of `items`, it hides
/// the old ones, because a baseline also cannot tell them apart.
fn keys_with_added_lines_last<T: IdentifiedFinding>(
    items: &mut [T],
    root: &Path,
    order: &EqualFindingOrder<'_>,
) -> Vec<String> {
    let keys = collection_keys(items, root);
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
    for (key, places) in equal {
        let Some(path) = first_path(&key).filter(|_| places.len() > 1) else {
            continue;
        };
        let mut added = equal_group_new_flags(items, &places, &key, &path, order);
        // A stable partition, so the old findings keep their order.
        let mut old = 0;
        for index in 0..places.len() {
            if added[index] {
                continue;
            }
            for later in (old..index).rev() {
                items.swap(places[later], places[later + 1]);
                added.swap(later, later + 1);
            }
            old += 1;
        }
    }
    keys
}

/// Classify each occurrence of an equal-finding group as new (`true`) or
/// matched to the base (`false`). Uses base source lines when the file is
/// untouched and the base recorded lines for `key`; otherwise checks added
/// lines from the diff.
fn equal_group_new_flags<T: IdentifiedFinding>(
    items: &[T],
    places: &[usize],
    key: &str,
    path: &str,
    order: &EqualFindingOrder<'_>,
) -> Vec<bool> {
    if !order.touched_paths.contains(path)
        && let Some(base_lines) = order
            .base_suppression_lines
            .and_then(|lines| lines.get(key))
    {
        let mut remaining = base_lines.clone();
        return places
            .iter()
            .map(|&place| {
                let line = items[place].tiebreak_position().0;
                match remaining.binary_search(&line) {
                    Ok(idx) => {
                        remaining.remove(idx);
                        false
                    }
                    Err(_) => true,
                }
            })
            .collect();
    }
    places
        .iter()
        .map(|&place| (order.on_added_line)(path, items[place].tiebreak_position().0))
        .collect()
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::results::{StaleSuppression, SuppressionOrigin};

    use super::*;

    fn suppression(path: &str, line: u32) -> StaleSuppression {
        StaleSuppression {
            path: PathBuf::from(path),
            line,
            col: 0,
            origin: SuppressionOrigin::Comment {
                finding_kind: Some("unused-export".to_owned()),
                reason: None,
                is_file_level: false,
                is_range: false,
                kind_known: true,
            },
            missing_reason: false,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            finding_id: None,
            actions: Vec::new(),
            effective_severity: None,
        }
    }

    const KEY: &str = "stale-suppression:src/lib.ts:comment:unused-export:line";

    #[test]
    fn untouched_file_keeps_base_line_before_new_equal_suppression() {
        let mut items = [suppression("src/lib.ts", 1), suppression("src/lib.ts", 3)];
        let touched = FxHashSet::default();
        let base_lines: FxHashMap<String, Vec<u32>> =
            std::iter::once((KEY.to_owned(), vec![3])).collect();
        let order = EqualFindingOrder {
            on_added_line: &|_, _| false,
            touched_paths: &touched,
            base_suppression_lines: Some(&base_lines),
        };

        let keys = keys_with_added_lines_last(&mut items, Path::new(""), &order);

        assert_eq!(items.iter().map(|s| s.line).collect::<Vec<_>>(), [3, 1]);
        assert_eq!(keys, [KEY.to_owned(), format!("{KEY}:~1")]);
    }

    #[test]
    fn untouched_file_respects_base_line_multiplicity() {
        let mut items = [
            suppression("src/lib.ts", 5),
            suppression("src/lib.ts", 3),
            suppression("src/lib.ts", 3),
        ];
        let touched = FxHashSet::default();
        let base_lines: FxHashMap<String, Vec<u32>> =
            std::iter::once((KEY.to_owned(), vec![3])).collect();
        let order = EqualFindingOrder {
            on_added_line: &|_, _| false,
            touched_paths: &touched,
            base_suppression_lines: Some(&base_lines),
        };

        let keys = keys_with_added_lines_last(&mut items, Path::new(""), &order);

        assert_eq!(items.iter().map(|s| s.line).collect::<Vec<_>>(), [3, 5, 3]);
        assert_eq!(
            keys,
            [KEY.to_owned(), format!("{KEY}:~1"), format!("{KEY}:~2")]
        );
    }

    #[test]
    fn touched_file_uses_added_lines_instead_of_base_lines() {
        let mut items = [suppression("src/lib.ts", 1), suppression("src/lib.ts", 3)];
        let touched: FxHashSet<String> = std::iter::once("src/lib.ts".to_owned()).collect();
        let base_lines: FxHashMap<String, Vec<u32>> =
            std::iter::once((KEY.to_owned(), vec![1])).collect();
        let order = EqualFindingOrder {
            on_added_line: &|_, line| line == 1,
            touched_paths: &touched,
            base_suppression_lines: Some(&base_lines),
        };

        let _ = keys_with_added_lines_last(&mut items, Path::new(""), &order);

        assert_eq!(items.iter().map(|s| s.line).collect::<Vec<_>>(), [3, 1]);
    }

    #[test]
    fn split_swaps_hidden_new_suppression_with_inherited_visible_line() {
        let mut results = AnalysisResults {
            stale_suppressions: vec![suppression("src/lib.ts", 3)],
            ..AnalysisResults::default()
        };
        let hidden = AnalysisResults {
            stale_suppressions: vec![suppression("src/lib.ts", 1)],
            ..AnalysisResults::default()
        };
        let touched = FxHashSet::default();
        let base_lines: FxHashMap<String, Vec<u32>> =
            std::iter::once((KEY.to_owned(), vec![3])).collect();
        let order = EqualFindingOrder {
            on_added_line: &|_, _| false,
            touched_paths: &touched,
            base_suppression_lines: Some(&base_lines),
        };

        let [introduced, _] = split_compared_findings(
            &mut results,
            Some(&hidden),
            Path::new(""),
            &order,
            |_, key, _| {
                if key == KEY {
                    SplitPart::Stays
                } else {
                    SplitPart::First
                }
            },
        );

        assert!(results.stale_suppressions.is_empty());
        assert_eq!(
            introduced
                .stale_suppressions
                .iter()
                .map(|s| s.line)
                .collect::<Vec<_>>(),
            [1]
        );
    }
}
