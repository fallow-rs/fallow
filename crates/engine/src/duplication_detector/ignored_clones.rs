//! The `duplicates.ignoredClones` filter.

use rustc_hash::FxHashSet;

use super::deepdive::CloneFingerprintSet;
use crate::duplicates::DuplicationReport;

/// True for a full clone key, `dup:<16hex>:<count>`.
fn is_full_clone_key(key: &str) -> bool {
    key.strip_prefix("dup:")
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(hash, _)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Remove the groups that `ignored` names, and return them with the key that
/// hid each one.
pub(super) fn apply_ignored_clones_filter(
    report: &mut DuplicationReport,
    ignored: &[String],
) -> Vec<crate::duplicates::IgnoredCloneGroup> {
    if ignored.is_empty() || report.clone_groups.is_empty() {
        return Vec::new();
    }

    // A full key names the group as v4 does. Only a list with one needs the
    // second hash.
    let full_keys = ignored.iter().any(|key| is_full_clone_key(key));
    let ignored = ignored.iter().map(String::as_str).collect::<FxHashSet<_>>();
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let mut hidden = Vec::new();
    for group in std::mem::take(&mut report.clone_groups) {
        let key = fingerprints.ignored_clone_key_for_group(&group);
        let matched = if ignored.contains(key.as_str()) {
            Some(key)
        } else if full_keys {
            CloneFingerprintSet::full_ignored_clone_key(&group, &key)
                .filter(|full| ignored.contains(full.as_str()))
        } else {
            None
        };
        match matched {
            Some(key) => hidden.push(crate::duplicates::IgnoredCloneGroup { key, group }),
            None => report.clone_groups.push(group),
        }
    }
    if hidden.is_empty() {
        return hidden;
    }

    report.stats.clone_groups_ignored = report
        .stats
        .clone_groups_ignored
        .saturating_add(hidden.len());
    report.stats = crate::duplicates::recompute_stats(report);
    hidden
}

#[cfg(test)]
mod tests {
    use super::super::{DuplicatesConfig, detect_duplicates, find_duplicates};
    use super::*;
    use crate::discover::{DiscoveredFile, FileId};

    #[test]
    fn a_full_ignored_clone_key_hides_its_group() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let source = "export function shared(value: number): number {\n  const doubled = value * 2;\n  const shifted = doubled + 3;\n  return shifted * 4;\n}\n";
        let mut files = Vec::new();
        for (index, name) in ["a.ts", "b.ts"].into_iter().enumerate() {
            let path = dir.path().join(name);
            std::fs::write(&path, source).expect("write clone");
            files.push(DiscoveredFile {
                id: FileId(index as u32),
                path,
                size_bytes: source.len() as u64,
            });
        }
        let base_config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };
        let first = find_duplicates(dir.path(), &files, &base_config);
        let group = first.clone_groups.first().expect("clone group");
        let short = CloneFingerprintSet::from_groups(&first.clone_groups)
            .ignored_clone_key_for_group(group);
        let full = CloneFingerprintSet::full_ignored_clone_key(group, &short).expect("full key");
        assert_eq!(full.len(), short.len() + 8);

        let config = DuplicatesConfig {
            ignored_clones: vec![full],
            ..base_config
        };
        let analysis = detect_duplicates(dir.path(), &files, &config, None, None);
        assert!(analysis.report.clone_groups.is_empty());
        assert_eq!(analysis.report.stats.clone_groups_ignored, 1);
    }
}
