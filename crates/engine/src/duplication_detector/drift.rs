//! Deterministic drift scoring for clone groups and near-miss clone groups.
//!
//! A clone group is marked as drifted when its instances diverge in raw AST
//! tokens (for example renamed identifiers, changed literals, differing type
//! annotations, or edits in near-miss clones) rather than being token-identical
//! copies. Comments and whitespace do not count as drift.

use fallow_config::{DetectionMode, DuplicationConfig, NormalizationConfig, ResolvedNormalization};
use rustc_hash::FxHashMap;

use super::normalize::normalize_and_hash_resolved;
use super::tokenize::{FragmentTokenizationStrategy, tokenize_fragment};
use super::types::{CloneGroup, DuplicationReport};

/// Minimum non-zero drift score reported when raw tokens diverge.
const MIN_DRIFT_SCORE: f64 = 0.0001;

/// Scale factor used to round drift scores to four decimal places.
const DRIFT_SCORE_SCALE: f64 = 10_000.0;

/// Whether `config` can produce drifted clone groups in `clone_groups`.
///
/// Default `exact` mode with no normalization overrides and `crossLanguage` off
/// matches only token-identical spans, so it skips raw-token re-comparison.
#[must_use]
pub(super) fn mode_may_drift(config: &DuplicationConfig) -> bool {
    let resolved = ResolvedNormalization::resolve(config.mode, &config.normalization);
    config.mode != DetectionMode::Exact
        || config.cross_language
        || resolved.ignore_identifiers
        || resolved.ignore_string_values
        || resolved.ignore_numeric_values
}

/// Annotate `drifted` and `drift_score` on every clone group in `report`.
pub(super) fn annotate_report_drift(report: &mut DuplicationReport, config: &DuplicationConfig) {
    if mode_may_drift(config) {
        for group in &mut report.clone_groups {
            annotate_group_drift(group);
        }
    }
    for group in &mut report.near_clone_groups {
        annotate_group_drift(group);
    }
}

/// Compute and store `drifted` and `drift_score` for one clone group.
pub(super) fn annotate_group_drift(group: &mut CloneGroup) {
    if group.instances.len() < 2 {
        group.drifted = false;
        group.drift_score = None;
        return;
    }

    let exact =
        ResolvedNormalization::resolve(DetectionMode::Exact, &NormalizationConfig::default());
    let strategy = if group.similarity.is_some() {
        FragmentTokenizationStrategy::Function
    } else {
        FragmentTokenizationStrategy::Fingerprint
    };

    let sequences: Vec<Vec<u64>> = group
        .instances
        .iter()
        .map(|instance| tokenize_instance_raw(instance, strategy, exact))
        .collect();

    let all_identical = sequences.windows(2).all(|pair| pair[0] == pair[1]);
    if all_identical {
        if let Some(similarity) = group.similarity
            && similarity.is_finite()
            && similarity < 1.0
        {
            group.drifted = true;
            group.drift_score = Some(round_drift_score(1.0 - similarity));
            return;
        }
        group.drifted = false;
        group.drift_score = None;
        return;
    }

    let raw_score = if let Some(similarity) = group.similarity
        && similarity.is_finite()
        && similarity < 1.0
    {
        1.0 - similarity
    } else {
        token_sequences_divergence(&sequences)
    };

    group.drifted = true;
    group.drift_score = Some(round_drift_score(raw_score));
}

fn tokenize_instance_raw(
    instance: &super::types::CloneInstance,
    strategy: FragmentTokenizationStrategy,
    exact: ResolvedNormalization,
) -> Vec<u64> {
    let fragment = instance.identity_fragment();
    let mut tokens = tokenize_fragment(&instance.file, fragment, strategy).tokens;
    if tokens.is_empty() && !fragment.trim().is_empty() {
        let wrapped = format!("function __fallow_drift__() {{\n{fragment}\n}}");
        tokens = tokenize_fragment(&instance.file, &wrapped, strategy).tokens;
    }
    if tokens.is_empty() && !fragment.trim().is_empty() {
        tokens = super::tokenize::tokenize_unparsed_fragment(fragment);
    }
    normalize_and_hash_resolved(&tokens, exact)
        .into_iter()
        .map(|token| token.hash)
        .collect()
}

fn round_drift_score(score: f64) -> f64 {
    let clamped = score.clamp(MIN_DRIFT_SCORE, 1.0);
    ((clamped * DRIFT_SCORE_SCALE).round() / DRIFT_SCORE_SCALE).clamp(MIN_DRIFT_SCORE, 1.0)
}

/// Deterministic divergence ratio in `(0.0, 1.0]` across raw token sequences.
///
/// Equal-length sequences count positions where any instance differs from the
/// rest (order-independent). Differing-length sequences use the maximum
/// pairwise multiset Jaccard distance (order-independent).
fn token_sequences_divergence(sequences: &[Vec<u64>]) -> f64 {
    let Some(first) = sequences.first() else {
        return MIN_DRIFT_SCORE;
    };
    let all_same_len = sequences.iter().all(|seq| seq.len() == first.len());
    if all_same_len && !first.is_empty() {
        let differing = (0..first.len())
            .filter(|&pos| sequences[1..].iter().any(|seq| seq[pos] != first[pos]))
            .count();
        return differing as f64 / first.len() as f64;
    }

    let mut max_distance = 0.0_f64;
    let multisets: Vec<FxHashMap<u64, usize>> = sequences
        .iter()
        .map(|seq| {
            let mut counts: FxHashMap<u64, usize> = FxHashMap::default();
            for &hash in seq {
                *counts.entry(hash).or_insert(0) += 1;
            }
            counts
        })
        .collect();
    for (left_idx, left) in multisets.iter().enumerate() {
        for right in &multisets[left_idx + 1..] {
            max_distance = max_distance.max(multiset_jaccard_distance(left, right));
        }
    }
    max_distance.max(MIN_DRIFT_SCORE)
}

fn multiset_jaccard_distance(left: &FxHashMap<u64, usize>, right: &FxHashMap<u64, usize>) -> f64 {
    let mut intersection = 0_usize;
    let mut union = 0_usize;
    for (&hash, &left_count) in left {
        let right_count = right.get(&hash).copied().unwrap_or(0);
        intersection += left_count.min(right_count);
        union += left_count.max(right_count);
    }
    for (&hash, &right_count) in right {
        if !left.contains_key(&hash) {
            union += right_count;
        }
    }
    if union == 0 {
        0.0
    } else {
        1.0 - (intersection as f64 / union as f64)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::duplication::types::CloneInstance;

    fn instance(file: &str, fragment: &str) -> CloneInstance {
        CloneInstance {
            file: PathBuf::from(file),
            start_line: 1,
            end_line: 5,
            fragment: fragment.to_owned(),
            ..CloneInstance::default()
        }
    }

    #[test]
    fn identical_tokens_with_different_whitespace_and_comments_are_not_drifted() {
        let mut group = CloneGroup {
            instances: vec![
                instance(
                    "src/a.ts",
                    "function f(x) {\n  // comment a\n  return x + 1;\n}",
                ),
                instance(
                    "src/b.ts",
                    "function f(x) {\n    /* comment b */\n    return x + 1;\n}",
                ),
            ],
            token_count: 10,
            line_count: 4,
            ..CloneGroup::default()
        };
        annotate_group_drift(&mut group);
        assert!(!group.drifted);
        assert_eq!(group.drift_score, None);
    }

    #[test]
    fn identical_class_methods_differing_only_by_comment_are_not_drifted() {
        let mut group = CloneGroup {
            instances: vec![
                instance(
                    "src/a.ts",
                    "async load(id: string): Promise<number> {\n  // fetch from store\n  const item = await this.fetch(id);\n  return item.value + 1;\n}",
                ),
                instance(
                    "src/b.ts",
                    "async load(id: string): Promise<number> {\n  /* different comment */\n  const item = await this.fetch(id);\n  return item.value + 1;\n}",
                ),
            ],
            token_count: 20,
            line_count: 5,
            ..CloneGroup::default()
        };
        annotate_group_drift(&mut group);
        assert!(!group.drifted);
        assert_eq!(group.drift_score, None);
    }

    #[test]
    fn renamed_identifiers_and_changed_literals_are_marked_drifted() {
        let mut group = CloneGroup {
            instances: vec![
                instance(
                    "src/a.ts",
                    "function formatA(user) {\n  return user.name + \"-v1\";\n}",
                ),
                instance(
                    "src/b.ts",
                    "function formatB(account) {\n  return account.name + \"-v2\";\n}",
                ),
            ],
            token_count: 14,
            line_count: 3,
            ..CloneGroup::default()
        };
        annotate_group_drift(&mut group);
        assert!(group.drifted);
        let score = group.drift_score.expect("drift_score");
        assert!(score > 0.0 && score <= 1.0, "unexpected score {score}");
    }

    #[test]
    fn near_clone_uses_similarity_complement_as_drift_score() {
        let mut group = CloneGroup {
            instances: vec![
                instance("src/a.ts", "function f(x) { const a = x + 1; return a; }"),
                instance(
                    "src/b.ts",
                    "function f(x) { const a = x + 1; const b = a * 2; return b; }",
                ),
            ],
            token_count: 15,
            line_count: 1,
            similarity: Some(0.85),
            ..CloneGroup::default()
        };
        annotate_group_drift(&mut group);
        assert!(group.drifted);
        assert_eq!(group.drift_score, Some(0.15));
    }

    #[test]
    fn exact_mode_without_overrides_cannot_drift() {
        assert!(!mode_may_drift(&DuplicationConfig::default()));
        assert!(mode_may_drift(&DuplicationConfig {
            mode: DetectionMode::Structural,
            ..DuplicationConfig::default()
        }));
        assert!(mode_may_drift(&DuplicationConfig {
            mode: DetectionMode::Loose,
            ..DuplicationConfig::default()
        }));
        assert!(mode_may_drift(&DuplicationConfig {
            cross_language: true,
            ..DuplicationConfig::default()
        }));
    }

    #[test]
    fn loose_mode_ranks_drifted_helper_above_larger_exact_clone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let exact_block = "\
export function exactLargeHelper(input: number): number {
  const step1 = input * 2;
  const step2 = step1 + 3;
  const step3 = step2 * 4;
  const step4 = step3 - 5;
  const step5 = step4 + 6;
  const step6 = step5 * 7;
  const step7 = step6 - 8;
  return step7 + input;
}
";
        let drifted_a = "\
export function formatInvoiceA(order: { total: number; tax: number }): string {
  const gross = order.total + order.tax;
  const rounded = Math.round(gross * 100) / 100;
  return \"INV-\" + String(rounded);
}
";
        let drifted_b = "\
export function formatReceiptB(bill: { amount: number; fee: number }): string {
  const total = bill.amount + bill.fee;
  const normalized = Math.round(total * 100) / 100;
  return \"RCP-\" + String(normalized);
}
";
        let exact_a = dir.path().join("src/exact_a.ts");
        let exact_b = dir.path().join("src/exact_b.ts");
        let drifted_path_a = dir.path().join("src/drifted_a.ts");
        let drifted_path_b = dir.path().join("src/drifted_b.ts");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        std::fs::write(&exact_a, exact_block).expect("write exact a");
        std::fs::write(&exact_b, exact_block).expect("write exact b");
        std::fs::write(&drifted_path_a, drifted_a).expect("write drifted a");
        std::fs::write(&drifted_path_b, drifted_b).expect("write drifted b");

        let files = vec![
            crate::discover::DiscoveredFile {
                id: crate::discover::FileId(0),
                path: exact_a,
                size_bytes: exact_block.len() as u64,
            },
            crate::discover::DiscoveredFile {
                id: crate::discover::FileId(1),
                path: exact_b,
                size_bytes: exact_block.len() as u64,
            },
            crate::discover::DiscoveredFile {
                id: crate::discover::FileId(2),
                path: drifted_path_a,
                size_bytes: drifted_a.len() as u64,
            },
            crate::discover::DiscoveredFile {
                id: crate::discover::FileId(3),
                path: drifted_path_b,
                size_bytes: drifted_b.len() as u64,
            },
        ];
        let config = DuplicationConfig {
            mode: DetectionMode::Loose,
            min_tokens: 15,
            min_lines: 3,
            ..DuplicationConfig::default()
        };
        let report = super::super::find_duplication(dir.path(), &files, &config);
        assert_eq!(
            report.clone_groups.len(),
            2,
            "expected drifted + exact groups"
        );
        assert!(
            report.clone_groups[0].drifted,
            "drifted clone must rank first"
        );
        assert!(
            report.clone_groups[0]
                .drift_score
                .is_some_and(|score| score > 0.0)
        );
        assert!(
            !report.clone_groups[1].drifted,
            "exact clone must rank after drifted clone"
        );
        assert_eq!(report.clone_groups[1].drift_score, None);
    }
}
