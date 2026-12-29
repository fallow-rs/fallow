//! Moves of the findings that an audit compares between two result sets.

use std::path::Path;

use fallow_types::results::AnalysisResults;

use super::collection_keys;

/// Move the findings that `takes` accepts out of `results`, in result order.
///
/// `takes` gets the JSON key of the collection and the audit key of the
/// finding. Only the collections of the audit ledger take part.
pub fn take_compared_findings(
    results: &mut AnalysisResults,
    root: &Path,
    takes: impl Fn(&str, &str) -> bool,
) -> AnalysisResults {
    let mut taken = AnalysisResults::default();
    macro_rules! take {
        ($(@no_slot)? $field:ident, $collection:literal) => {
            if !$field.is_empty() {
                let keys = collection_keys($field, root);
                let mut keys = keys.iter();
                taken.$field = $field
                    .extract_if(.., |_| {
                        keys.next().is_some_and(|key| takes($collection, key))
                    })
                    .collect();
            }
        };
    }
    for_each_ledger_collection!(results, take);
    taken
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
