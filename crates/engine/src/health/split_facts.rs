//! Per-file split facts for the audit's comparison of a cleared complexity
//! finding across the base and head revisions.

use std::path::PathBuf;

use fallow_output::HealthReport;
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::{FileSplitFacts, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

/// Split facts per absolute file path.
///
/// Holds only the files that the audit can compare: the changed files of the
/// run, and the files with a finding over the cyclomatic or the cognitive
/// threshold. The head run has the first set, and the base run has the second.
pub type SplitFactsByFile = FxHashMap<PathBuf, FileSplitFacts>;

/// Collect the split facts of the changed files and of the files with a
/// complexity finding.
#[must_use]
pub fn split_facts_by_file(
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
    changed_files: Option<&FxHashSet<PathBuf>>,
    report: &HealthReport,
) -> SplitFactsByFile {
    let mut over_limit: FxHashMap<&std::path::Path, Vec<String>> = FxHashMap::default();
    for finding in &report.findings {
        if finding.exceeded.includes_cyclomatic() || finding.exceeded.includes_cognitive() {
            over_limit
                .entry(finding.path.as_path())
                .or_default()
                .push(finding.name.clone());
        }
    }
    if over_limit.is_empty() && changed_files.is_none_or(FxHashSet::is_empty) {
        return SplitFactsByFile::default();
    }
    let mut by_file = SplitFactsByFile::default();
    for module in modules {
        let Some(file) = files.get(module.file_id.0 as usize) else {
            continue;
        };
        let names = over_limit.remove(file.path.as_path());
        if names.is_none() && !changed_files.is_some_and(|changed| changed.contains(&file.path)) {
            continue;
        }
        let mut facts = FileSplitFacts::from_units(&module.complexity);
        if let Some(mut names) = names {
            names.sort_unstable();
            names.dedup();
            facts.over_limit = names;
        }
        if facts.functions.is_empty() {
            continue;
        }
        by_file.insert(file.path.clone(), facts);
    }
    by_file
}
