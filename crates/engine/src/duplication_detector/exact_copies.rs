//! The exact copies that structural matching misses (issue #7390).
//!
//! Structural matching replaces the name of a local declaration, and it leaves
//! out the type annotations in function bodies. So an exact copy does not
//! match when a helper is local in one file and imported in the other, or
//! when the block falls below `minTokens` without its annotations.
//!
//! In that mode the run thus also compares the corpus as `mode: exact` does,
//! and the report gets the groups that no structural group covers.

use std::path::{Path, PathBuf};

use fallow_config::{DetectionMode, DuplicationConfig};
use fallow_types::results::StaleSuppression;
use rustc_hash::{FxHashMap, FxHashSet};

use super::deepdive::assign_handles;
use super::kept_names::kept_names_config;
use super::near::instances_cover;
use super::normalize::NormalizationPlan;
use super::tokenize::TypeStripping;
use super::types::{CloneGroup, DuplicationReport};
use super::{PreparedCorpus, apply_line_suppressions, detect_clones_in_mode, location, range_mask};
use crate::suppress::Suppression;

/// The config of the exact comparison that completes a run with `config`, or
/// `None` when the run needs no second comparison.
pub(super) fn exact_copies_config(config: &DuplicationConfig) -> Option<DuplicationConfig> {
    if config.mode != DetectionMode::Structural {
        return None;
    }
    let exact = DuplicationConfig {
        mode: DetectionMode::Exact,
        near: false,
        ..config.clone()
    };
    let same_tokens = NormalizationPlan::for_config(config)
        == NormalizationPlan::for_config(&exact)
        && TypeStripping::for_config(config) == TypeStripping::for_config(&exact);
    (!same_tokens).then_some(exact)
}

/// The clones of one comparison, before the filters of the report.
pub(super) struct DetectedClones {
    /// The counted groups, the statistics and the stale markers.
    pub(super) report: DuplicationReport,
    pub(super) near_groups: Vec<CloneGroup>,
    pub(super) suppressions_by_file: FxHashMap<PathBuf, Vec<Suppression>>,
    pub(super) ranges_by_file: FxHashMap<PathBuf, Vec<(usize, usize)>>,
}

impl DetectedClones {
    /// Drop the clones that a marker hides, and give each group that is left
    /// its location.
    fn apply_markers(&mut self, root: &Path, config: &DuplicationConfig) {
        apply_markers(
            &mut self.report,
            &self.ranges_by_file,
            &self.suppressions_by_file,
            root,
            config,
        );
    }

    /// Whether this comparison also found no use of the marker of `stale`.
    fn also_finds_stale(&self, stale: &StaleSuppression) -> bool {
        self.report
            .stale_suppressions
            .iter()
            .any(|other| other.path == stale.path && other.line == stale.line)
    }

    /// Complete a structural comparison with the clones of the exact one, and
    /// with those of the one that keeps module-level names. All of them went
    /// through [`Self::apply_markers`].
    fn add_missed_copies(
        &mut self,
        kept_names: Option<Self>,
        exact: Self,
        config: &DuplicationConfig,
    ) {
        // One comparison that uses a marker proves it.
        self.report.stale_suppressions.retain(|stale| {
            exact.also_finds_stale(stale)
                && kept_names
                    .as_ref()
                    .is_none_or(|kept_names| kept_names.also_finds_stale(stale))
        });
        let groups = &mut self.report.clone_groups;
        add_uncovered_groups(
            groups,
            kept_names.map_or_else(Vec::new, |kept_names| kept_names.report.clone_groups),
            exact.report.clone_groups,
            |group| location::meets_minimums(group, config),
        );
        remove_covered_groups(&mut self.near_groups, groups, |_, _| true);
        // The exact comparison reads each token and each file that the
        // structural one reads, so its totals are the size of the corpus.
        let near_candidates_skipped = self.report.stats.near_candidates_skipped;
        self.report.stats = exact.report.stats;
        self.report.stats.near_candidates_skipped = near_candidates_skipped;
        self.report.stats = crate::duplication::recompute_stats(&self.report);
        self.suppressions_by_file.extend(exact.suppressions_by_file);
        self.ranges_by_file.extend(exact.ranges_by_file);
    }
}

/// Drop the clones that a suppression marker hides, and give each group that
/// is left its location.
pub(super) fn apply_markers(
    report: &mut DuplicationReport,
    ranges_by_file: &FxHashMap<PathBuf, Vec<(usize, usize)>>,
    suppressions_by_file: &FxHashMap<PathBuf, Vec<Suppression>>,
    root: &Path,
    config: &DuplicationConfig,
) {
    if !ranges_by_file.is_empty() {
        range_mask::drop_instances_in_ranges(report, ranges_by_file);
    }
    if !suppressions_by_file.is_empty() {
        apply_line_suppressions(report, suppressions_by_file);
    }
    location::tag_locations(report, root, config);
}

/// Find the clones of the prepared corpus that no marker hides, in the mode of
/// `config`.
pub(super) fn detect_clones(
    root: &Path,
    config: &DuplicationConfig,
    mut corpus: PreparedCorpus,
    focus_files: Option<&FxHashSet<PathBuf>>,
) -> DetectedClones {
    let detect = |config: &DuplicationConfig, corpus| {
        let mut clones = detect_clones_in_mode(config, corpus, focus_files);
        clones.apply_markers(root, config);
        clones
    };
    let Some((exact, exact_config)) = corpus.exact.take().zip(exact_copies_config(config)) else {
        return detect(config, corpus);
    };
    let detect_kept_names =
        |corpus: Box<PreparedCorpus>| detect(&kept_names_config(config), *corpus);
    let kept_names = corpus.kept_names.take();
    let ((mut clones, kept_names), exact) = rayon::join(
        || {
            rayon::join(
                || detect(config, corpus),
                || kept_names.map(detect_kept_names),
            )
        },
        || detect(&exact_config, *exact),
    );
    clones.add_missed_copies(kept_names, exact, config);
    clones
}

/// Add the groups of `kept_names` and `exact` that no group of `groups` covers.
/// An added group replaces each group that it covers. Of two equal added
/// groups, the exact one stays.
///
/// `is_kept` tells whether the minimums of the report keep a group. A group
/// that they drop does not cover a group that they keep.
pub(super) fn add_uncovered_groups(
    groups: &mut Vec<CloneGroup>,
    mut kept_names: Vec<CloneGroup>,
    mut exact: Vec<CloneGroup>,
    is_kept: impl Fn(&CloneGroup) -> bool,
) {
    let can_cover = |outer: &CloneGroup, inner: &CloneGroup| is_kept(outer) || !is_kept(inner);
    remove_covered_groups(&mut kept_names, groups, can_cover);
    remove_covered_groups(&mut exact, groups, can_cover);
    remove_covered_groups(&mut kept_names, &exact, can_cover);
    if kept_names.is_empty() && exact.is_empty() {
        return;
    }
    // Users save the handles, so a group must not change one of an earlier part.
    assign_handles([groups, &mut exact, &mut kept_names], &is_kept);
    remove_covered_groups(groups, &exact, can_cover);
    remove_covered_groups(groups, &kept_names, can_cover);
    remove_covered_groups(&mut exact, &kept_names, can_cover);
    groups.append(&mut exact);
    groups.append(&mut kept_names);
}

/// Remove each group whose instances all lie in the instances of one group of
/// `covering`, when `can_cover(covering, covered)` holds for the two.
pub(super) fn remove_covered_groups(
    groups: &mut Vec<CloneGroup>,
    covering: &[CloneGroup],
    can_cover: impl Fn(&CloneGroup, &CloneGroup) -> bool,
) {
    let by_file = groups_by_file(covering);
    groups.retain(|group| {
        let candidates = group
            .instances
            .first()
            .and_then(|first| by_file.get(first.file.as_path()));
        !candidates.is_some_and(|candidates| {
            candidates.iter().any(|outer| {
                instances_cover(&outer.instances, &group.instances) && can_cover(outer, group)
            })
        })
    });
}

/// Index each group once per file, in the order of the input.
pub(super) fn groups_by_file(covering: &[CloneGroup]) -> FxHashMap<&Path, Vec<&CloneGroup>> {
    let mut by_file: FxHashMap<&Path, Vec<&CloneGroup>> = FxHashMap::default();
    for group in covering {
        for instance in &group.instances {
            let candidates = by_file.entry(&instance.file).or_default();
            // The instances of one file are neighbors in a group.
            if !candidates
                .last()
                .is_some_and(|last| std::ptr::eq(*last, group))
            {
                candidates.push(group);
            }
        }
    }
    by_file
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_config::NormalizationConfig;
    use fallow_types::discover::{DiscoveredFile, FileId};

    use super::super::deepdive::CloneFingerprintSet;
    use super::*;
    use crate::duplication::types::{CloneInstance, DuplicationReport};

    /// Assert that both modes report the same one group.
    fn assert_structural_reports_the_exact_copy(sources: &[&str], min_tokens: usize) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let files: Vec<DiscoveredFile> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let path = dir.path().join(format!("{index}.ts"));
                std::fs::write(&path, source).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: source.len() as u64,
                }
            })
            .collect();
        let [exact, structural] = [DetectionMode::Exact, DetectionMode::Structural].map(|mode| {
            let config = DuplicationConfig {
                mode,
                min_tokens,
                ..DuplicationConfig::default()
            };
            super::super::find_duplication(dir.path(), &files, &config)
        });

        assert_eq!(exact.clone_groups.len(), 1);
        for (structural, exact) in [
            (
                serde_json::to_value(&structural.clone_groups),
                serde_json::to_value(&exact.clone_groups),
            ),
            (
                serde_json::to_value(&structural.stats),
                serde_json::to_value(&exact.stats),
            ),
        ] {
            assert_eq!(structural.expect("serialize"), exact.expect("serialize"));
        }
        let handles = |report: &DuplicationReport| {
            CloneFingerprintSet::from_groups_with_ordered(&report.clone_groups).1
        };
        assert_eq!(handles(&structural), handles(&exact));
    }

    #[test]
    fn a_copy_that_imports_a_helper_of_the_original_is_a_structural_clone() {
        let function = "export function invoice(items: any[]): string[] {
  const lines: string[] = [];
  let total = 0;
  for (const item of items) {
    const price = item.price * item.quantity;
    const label = formatLabel(item.name);
    if (item.discount > 0 && item.member) {
      total -= item.discount;
    }
    lines.push(formatLabel(label) + price);
    total += price;
  }
  return lines;
}
";
        let original =
            format!("export const formatLabel = (value: string) => value.trim();\n{function}");
        let copy = format!("import {{ formatLabel }} from './0';\n{function}");

        assert_structural_reports_the_exact_copy(&[&original, &copy], 50);
    }

    #[test]
    fn a_copy_below_the_minimum_without_annotations_is_a_structural_clone() {
        let source = "export function run(input: string): void {
  const first: Map<string, Array<number>> = read(input);
  const second: Map<string, Array<number>> = read(input);
  const third: Map<string, Array<number>> = read(input);
  write(first, second, third);
}
";
        assert_structural_reports_the_exact_copy(&[source, source], 60);
    }

    #[test]
    fn a_run_without_structural_rules_has_no_second_comparison() {
        let config = |mode, normalization| DuplicationConfig {
            mode,
            normalization,
            ..DuplicationConfig::default()
        };
        let default = NormalizationConfig::default;
        assert!(exact_copies_config(&config(DetectionMode::Exact, default())).is_none());
        assert!(exact_copies_config(&config(DetectionMode::Loose, default())).is_none());
        assert!(exact_copies_config(&config(DetectionMode::Structural, default())).is_some());
    }

    fn group(ranges: &[(&str, usize, usize)]) -> CloneGroup {
        CloneGroup {
            instances: ranges
                .iter()
                .map(|&(file, start_line, end_line)| CloneInstance {
                    file: PathBuf::from(file),
                    start_line,
                    end_line,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    is_symlink: false,
                    added: None,
                    token_end: None,
                })
                .collect(),
            ..CloneGroup::default()
        }
    }

    fn first_lines(groups: &[CloneGroup]) -> Vec<usize> {
        groups
            .iter()
            .map(|group| group.instances[0].start_line)
            .collect()
    }

    #[test]
    fn the_wider_group_of_two_nested_groups_stays() {
        let mut groups = vec![
            group(&[("a", 1, 20), ("b", 1, 20)]),
            group(&[("a", 32, 35), ("b", 32, 35)]),
            // One group with a third copy, which no exact group has.
            group(&[("a", 52, 55), ("b", 52, 55), ("c", 1, 4)]),
        ];
        let exact = vec![
            group(&[("a", 2, 19), ("b", 2, 19)]),
            group(&[("a", 30, 40), ("b", 30, 40)]),
            group(&[("a", 50, 60), ("b", 50, 60)]),
        ];

        add_uncovered_groups(&mut groups, Vec::new(), exact, |_| true);

        assert_eq!(first_lines(&groups), [1, 52, 30, 50]);
    }

    #[test]
    fn a_group_that_the_minimums_drop_covers_no_group_that_they_keep() {
        let mut groups = vec![group(&[("a", 1, 20), ("b", 1, 20)])];
        let exact = vec![group(&[("a", 2, 5), ("a", 8, 11), ("b", 2, 5)])];

        add_uncovered_groups(&mut groups, Vec::new(), exact, |group| {
            group.instances.len() >= 3
        });

        assert_eq!(first_lines(&groups), [1, 2]);
    }

    #[test]
    fn a_marker_on_the_wider_group_does_not_hide_the_exact_copy_in_it() {
        let copy = "  const lines = read(input.first, input.second);
  const total = sum(lines, input.third);
  const label = format(total, input.fourth);
  write(lines, total, label, input.fifth);
";
        let source = |name: &str, marker: &str| {
            format!(
                "export function run(input) {{\n{marker}  const {name} = open(input.path);\n  use({name}, input.mode);\n{copy}}}\n"
            )
        };
        let marker = "  // fallow-ignore-next-line code-duplication\n";
        assert_structural_reports_the_exact_copy(
            &[&source("first", marker), &source("second", marker)],
            30,
        );
    }

    /// Two exact groups have one content hash. A wider group that keeps
    /// module-level names replaces the first one.
    #[test]
    fn a_replaced_exact_group_leaves_the_handles_of_the_other_exact_groups() {
        let with_text = |start, end| {
            let mut group = group(&[("a", start, end), ("b", start, end)]);
            for instance in &mut group.instances {
                "read(value.size);".clone_into(&mut instance.fragment);
            }
            group
        };
        let handles =
            |groups: &[CloneGroup]| CloneFingerprintSet::from_groups_with_ordered(groups).1;
        let exact = vec![with_text(1, 3), with_text(11, 13)];
        let mut before = Vec::new();
        add_uncovered_groups(&mut before, Vec::new(), exact.clone(), |_| true);
        let mut after = Vec::new();
        let wider = group(&[("a", 1, 5), ("b", 1, 5)]);
        add_uncovered_groups(&mut after, vec![wider], exact, |_| true);

        assert_eq!(first_lines(&after), [11, 1]);
        assert!(handles(&before)[1].ends_with("-r2"));
        assert_eq!(handles(&after)[0], handles(&before)[1]);
    }

    /// Three structural groups and one added group with one content hash. The
    /// added group replaces the last one.
    #[test]
    fn an_added_group_leaves_the_handles_of_the_structural_groups() {
        let with_text = |line, end, fragment: &str| {
            let mut group = group(&[("a", line, end), ("b", line, end)]);
            for instance in &mut group.instances {
                fragment.clone_into(&mut instance.fragment);
            }
            group
        };
        let handles =
            |groups: &[CloneGroup]| CloneFingerprintSet::from_groups_with_ordered(groups).1;
        let mut groups = vec![
            with_text(1, 3, "read(value.size);"),
            with_text(11, 13, "read( value.size);"),
            with_text(21, 23, "read(value .size);"),
        ];
        let mut alone = groups[..1].to_vec();
        let saved = handles(&groups);
        assert!(
            saved.iter().all(|handle| handle.contains("-r")),
            "{saved:?}"
        );
        let added = with_text(20, 24, "read(value. size);");

        add_uncovered_groups(&mut groups, Vec::new(), vec![added.clone()], |_| true);
        let merged = handles(&groups);
        assert_eq!(merged[..2], saved[..2]);
        assert!(merged[2].ends_with("-r4"), "{merged:?}");

        // One structural group keeps the bare handle next to an added group.
        let bare = handles(&alone);
        add_uncovered_groups(&mut alone, Vec::new(), vec![added], |_| true);
        assert_eq!(
            handles(&alone),
            [bare[0].clone(), format!("{}-r2", bare[0])]
        );
        assert_eq!(handles(&alone[..1]), bare);
        assert!(handles(&alone[1..])[0].ends_with("-r2"));
    }
}
