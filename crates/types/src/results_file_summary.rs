//! Partition counted findings for reports that summarize selected files.

use super::{AnalysisResults, FindingIgnorePolicy};
use std::collections::BTreeMap;
use std::path::Path;

/// Counts per result key for a file in a text report.
pub type FileCounts = BTreeMap<&'static str, usize>;

fn count_files<'a, T: FindingIgnorePolicy>(
    findings: &'a [T],
    key: &'static str,
    summarize: &mut dyn FnMut(&'a Path) -> bool,
    counts: &mut BTreeMap<&'a Path, FileCounts>,
) {
    for path in findings.iter().filter_map(T::single_source) {
        if summarize(path) {
            *counts.entry(path).or_default().entry(key).or_default() += 1;
        }
    }
}

fn details<T: FindingIgnorePolicy + Clone>(
    findings: &[T],
    counts: &BTreeMap<&Path, FileCounts>,
) -> Vec<T> {
    findings
        .iter()
        .filter(|finding| {
            finding
                .single_source()
                .is_none_or(|path| !counts.contains_key(path))
        })
        .cloned()
        .collect()
}

macro_rules! partition_findings {
    (($results:expr, $summarize:expr, $counts:expr), $($field:ident => $key:literal,)+) => {{
        $(count_files(&$results.$field, $key, $summarize, $counts);)+
        (!($counts).is_empty()).then(|| Box::new(AnalysisResults {
            $($field: details(&$results.$field, $counts),)+
            prop_drilling_chains: $results.prop_drilling_chains.clone(),
            thin_wrappers: $results.thin_wrappers.clone(),
            duplicate_prop_shapes: $results.duplicate_prop_shapes.clone(),
            ..AnalysisResults::default()
        }))
    }};
}

impl AnalysisResults {
    /// Count dead-code findings by file and result key for a text report.
    ///
    /// The optional copy contains only the remaining detail rows. Use the
    /// original for totals and metadata. No match requires no copy.
    #[must_use]
    pub fn file_summary<'a>(
        &'a self,
        mut summarize: impl FnMut(&'a Path) -> bool,
    ) -> (BTreeMap<&'a Path, FileCounts>, Option<Box<Self>>) {
        let mut counts = BTreeMap::new();
        let details = counted_analysis_result_fields!(
            partition_findings,
            (self, &mut summarize, &mut counts)
        );
        (counts, details)
    }
}
