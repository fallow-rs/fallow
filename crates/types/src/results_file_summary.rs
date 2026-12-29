//! Partition counted findings for reports that summarize selected files.

use super::{AnalysisResults, FindingIgnorePolicy};
use rustc_hash::FxHashSet;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Source facts available to a human or Markdown report.
#[derive(Clone, Debug, Default)]
pub enum GeneratedFiles {
    /// A saved report can omit header facts. Consult the original checkout.
    #[default]
    Unknown,
    /// The parser checked these headers. Groups share the set of matches.
    Headers(Arc<FxHashSet<PathBuf>>),
    /// A direct file or finding lookup needs the individual locations.
    Targeted,
}

impl GeneratedFiles {
    pub(super) fn merge(&mut self, other: Self) {
        match (self, other) {
            (Self::Headers(current), Self::Headers(more)) => {
                Arc::make_mut(current).extend(Arc::unwrap_or_clone(more));
            }
            (current, Self::Targeted) => *current = Self::Targeted,
            (current @ Self::Unknown, headers) => *current = headers,
            _ => {}
        }
    }
}

/// Counts per result key for a file in a text report.
pub type FileCounts = BTreeMap<&'static str, usize>;

fn count_files<'a, T: FindingIgnorePolicy>(
    findings: &'a [T],
    key: &'static str,
    summarize: &mut dyn FnMut(&'a Path) -> bool,
    counts: &mut BTreeMap<&'a Path, FileCounts>,
) {
    for finding in findings {
        if let Some(path) = finding.single_source()
            && summarize(path)
        {
            *counts
                .entry(path)
                .or_default()
                .entry(finding.report_key(key))
                .or_default() += 1;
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
    ($state:tt, $($field:ident => $key:literal,)+) => {
        partition_findings!(@all $state, $($field => $key,)+
            thin_wrappers => "thin_wrappers",
            duplicate_prop_shapes => "duplicate_prop_shapes",
        )
    };
    (@all ($results:expr, $summarize:expr, $counts:expr), $($field:ident => $key:literal,)+) => {{
        $(count_files(&$results.$field, $key, $summarize, $counts);)+
        (!($counts).is_empty()).then(|| Box::new(AnalysisResults {
            $($field: details(&$results.$field, $counts),)+
            prop_drilling_chains: $results.prop_drilling_chains.clone(),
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
