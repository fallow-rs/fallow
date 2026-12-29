//! In-memory base duplication delta detection reusing HEAD's tokenized corpus.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use fallow_config::DuplicationConfig;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::{FxHashMap, FxHashSet};

use super::normalize::NormalizationPlan;
use super::symlinks::SymlinkMemo;
use super::tokenize::TypeStripping;
use super::{
    DuplicationTokenizeContext, IgnoreSet, PreparedCorpus, TokenCacheMode, TokenizeOutcome,
    TokenizedCorpus, build_default_ignore_skips, build_ignore_set, detect_and_postprocess,
    exact_copies::exact_copies_config, shingle_filter, should_skip_duplicate_file, stale_markers,
    token_cache_entry, tokenize_duplication_source, without_byte_order_mark,
};
use crate::results::DuplicationAnalysis;

/// Slot capturing HEAD's pre-detection tokenized corpus for an in-memory base
/// duplication delta pass.
pub type AuditDupeDeltaSlot = Mutex<Option<AuditDupeDeltaState>>;

/// Pre-detection tokenized corpus captured during HEAD's duplication run.
pub struct AuditDupeDeltaState {
    pub(super) corpus: TokenizedCorpus,
}

/// Capture `corpus` into `delta_slot` and return the prepared corpus for HEAD
/// detection.
///
/// The detector copies the candidates for the current run. The full corpus
/// moves into `delta_slot` for the base comparison.
pub(super) fn capture_corpus_for_delta(
    mut corpus: TokenizedCorpus,
    delta_slot: &AuditDupeDeltaSlot,
    focus_files: Option<&FxHashSet<PathBuf>>,
    config: &DuplicationConfig,
) -> PreparedCorpus {
    let prepared = prepare_copy(&mut corpus, focus_files, config);
    if let Ok(mut guard) = delta_slot.lock() {
        *guard = Some(AuditDupeDeltaState { corpus });
    }
    prepared
}

fn prepare_copy(
    corpus: &mut TokenizedCorpus,
    focus_files: Option<&FxHashSet<PathBuf>>,
    config: &DuplicationConfig,
) -> PreparedCorpus {
    for file in &mut corpus.files {
        file.metadata = None;
    }
    let stale_check = stale_markers::StaleMarkerCheck::prepare(
        &corpus.files,
        &corpus.small_files,
        focus_files,
        config,
    );
    let active_count = corpus
        .files
        .iter()
        .filter(|file| !file.file_suppressed)
        .count();

    let (file_data, already_focus_filtered) = if !config.near
        && let Some(focus) = focus_files
        && active_count >= config.min_corpus_size_for_shingle_filter
    {
        (
            shingle_filter::clone_focused_active_candidates(
                &corpus.files,
                focus,
                config.min_tokens,
            ),
            true,
        )
    } else {
        (
            corpus
                .files
                .iter()
                .filter(|file| !file.file_suppressed)
                .cloned()
                .collect(),
            false,
        )
    };
    let exact_config = exact_copies_config(config);
    let exact = corpus
        .exact
        .as_deref_mut()
        .zip(exact_config.as_ref())
        .map(|(exact, config)| Box::new(prepare_copy(exact, focus_files, config)));

    PreparedCorpus {
        file_data,
        totals: corpus.totals,
        test_totals: corpus.test_totals,
        stale_check,
        already_focus_filtered,
        exact,
    }
}

impl AuditDupeDeltaState {
    /// Run base duplication detection in memory by replacing only the files in
    /// `base_sources` inside the captured HEAD corpus.
    #[must_use]
    pub fn run_base_delta(
        mut self,
        root: &Path,
        files: &[DiscoveredFile],
        config: &DuplicationConfig,
        focus_files: Option<&FxHashSet<PathBuf>>,
        base_sources: &FxHashMap<PathBuf, String>,
    ) -> DuplicationAnalysis {
        let extra_ignores = build_ignore_set(config);
        let default_skip_counts = extra_ignores.as_ref().map_or_default(|ignores| {
            std::iter::repeat_with(|| AtomicUsize::new(0))
                .take(ignores.defaults.len())
                .collect::<Vec<_>>()
        });
        let symlinks = SymlinkMemo::new(root);
        // The exact comparison reads the same files, so it counts no skips.
        let exact_skip_counts: Vec<AtomicUsize> = default_skip_counts
            .iter()
            .map(|_| AtomicUsize::new(0))
            .collect();
        let scope = BaseFiles {
            root,
            files,
            base_sources,
            ignores: extra_ignores.as_ref(),
            skip_counts: &default_skip_counts,
            symlinks: &symlinks,
        };
        replace_base_files(&mut self.corpus, config, &scope);
        if let (Some(exact), Some(config)) = (
            self.corpus.exact.as_deref_mut(),
            exact_copies_config(config),
        ) {
            let scope = BaseFiles {
                skip_counts: &exact_skip_counts,
                ..scope
            };
            replace_base_files(exact, &config, &scope);
        }

        let problems = super::range_mask::collect_problems(&self.corpus, focus_files);
        let prepared = PreparedCorpus::new(self.corpus, focus_files, config);
        let (mut report, ignored_clone_groups) =
            detect_and_postprocess(root, config, prepared, focus_files, &symlinks);
        report.range_marker_problems = problems;
        let default_ignore_skips =
            build_default_ignore_skips(extra_ignores.as_ref(), &default_skip_counts);
        DuplicationAnalysis {
            report,
            default_ignore_skips,
            ignored_clone_groups,
            source_problems: crate::results::DuplicationSourceProblems::default(),
        }
    }
}

/// The base content of the files that a base delta pass replaces.
#[derive(Clone, Copy)]
struct BaseFiles<'a> {
    root: &'a Path,
    files: &'a [DiscoveredFile],
    base_sources: &'a FxHashMap<PathBuf, String>,
    ignores: Option<&'a IgnoreSet>,
    skip_counts: &'a [AtomicUsize],
    symlinks: &'a SymlinkMemo<'a>,
}

/// Replace the tokens of the changed files in `corpus` with those of their
/// base content.
fn replace_base_files(
    corpus: &mut TokenizedCorpus,
    config: &DuplicationConfig,
    scope: &BaseFiles<'_>,
) {
    let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
        config.mode,
        &config.normalization,
    ));
    let type_stripping = TypeStripping::for_config(config);
    let skip_imports = config.ignore_imports;
    // The delta reads each base source from memory. The report of the base
    // states no source problems.
    let problems = super::source_problems::ProblemCollector::default();
    let ctx = DuplicationTokenizeContext {
        root: scope.root,
        config,
        extra_ignores: scope.ignores,
        default_skip_counts: scope.skip_counts,
        token_cache_mode: TokenCacheMode::new(normalization, type_stripping, skip_imports),
        normalization,
        type_stripping,
        skip_imports,
        shared_parse: None,
        exact_store: None,
        symlinks: scope.symlinks,
        problems: &problems,
    };

    let file_order: FxHashMap<&Path, usize> = scope
        .files
        .iter()
        .enumerate()
        .map(|(idx, file)| (file.path.as_path(), idx))
        .collect();
    corpus
        .files
        .retain(|file| !scope.base_sources.contains_key(&file.path));
    corpus
        .small_files
        .retain(|file| !scope.base_sources.contains_key(&file.path));

    for file in scope.files {
        let Some(raw) = scope.base_sources.get(&file.path) else {
            continue;
        };
        match tokenize_in_memory_file(file, raw, &ctx) {
            Some(TokenizeOutcome::Tokenized(tokenized)) => {
                corpus.files.push(*tokenized);
            }
            Some(TokenizeOutcome::TooSmall(markers)) => {
                corpus.small_files.push(markers);
            }
            None => {}
        }
    }
    corpus.files.sort_by_key(|file| {
        file_order
            .get(file.path.as_path())
            .copied()
            .unwrap_or(usize::MAX)
    });
    corpus.small_files.sort_by_key(|file| {
        file_order
            .get(file.path.as_path())
            .copied()
            .unwrap_or(usize::MAX)
    });

    let detected = || corpus.files.iter().filter(|file| !file.file_suppressed);
    corpus.totals = crate::duplication::CorpusTotals {
        files: detected().count(),
        lines: detected().map(|file| file.file_tokens.line_count).sum(),
        tokens: detected().map(|file| file.hashed_tokens.len()).sum(),
    };
    corpus.test_totals = config
        .tests
        .is_report_only()
        .then(|| super::test_profile::measure_test_totals(&corpus.files, scope.root, config));
}

fn tokenize_in_memory_file(
    file: &DiscoveredFile,
    raw: &str,
    ctx: &DuplicationTokenizeContext<'_>,
) -> Option<TokenizeOutcome> {
    if should_skip_duplicate_file(file, ctx) {
        return None;
    }
    let source = without_byte_order_mark(raw);
    let file_tokens = tokenize_duplication_source(file, ctx, raw);
    let entry = token_cache_entry(source, file_tokens, ctx.normalization);
    super::shared_parse::tokenized_file_from_entry(&file.path, entry, None, ctx.config.min_tokens)
}

#[cfg(test)]
mod tests {
    use super::super::{
        SharedParseDuplicateInput, detect_duplication, detect_duplication_sharing_parse_with_delta,
    };
    use super::*;
    use fallow_config::{DetectionMode, DuplicationConfig};
    use fallow_types::discover::FileId;

    #[test]
    fn zero_copy_focused_capture_matches_full_detection_and_replays_base_delta() {
        for mode in [DetectionMode::Exact, DetectionMode::Structural] {
            assert_capture_matches_full_detection(mode);
        }
    }

    fn assert_capture_matches_full_detection(mode: DetectionMode) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let shared = r"
export function compute(input: number): number {
    const step1 = input * 2;
    const step2 = step1 + 10;
    const step3 = step2 / 3;
    return step3 - 1;
}
";
        let changed_head = format!("// fallow-ignore-start code-duplication\n{shared}");
        let changed_base = r"
export function computeBase(value: number): number {
    const a = value + 1;
    const b = a * 5;
    return b - 2;
}
";
        let suppressed_code = format!("// fallow-ignore-file code-duplication\n{shared}");
        let unrelated_code = r"
export function unrelated(text: string): string {
    const trimmed = text.trim();
    const upper = trimmed.toUpperCase();
    return upper.slice(0, 4);
}
";

        let changed_path = src_dir.join("changed.ts");
        let partner_path = src_dir.join("partner.ts");
        let suppressed_path = src_dir.join("suppressed.ts");
        let unrelated_path = src_dir.join("unrelated.ts");
        let entries = [
            (&changed_path, changed_head.as_str()),
            (&partner_path, shared),
            (&suppressed_path, suppressed_code.as_str()),
            (&unrelated_path, unrelated_code),
        ];
        let files: Vec<DiscoveredFile> = entries
            .iter()
            .enumerate()
            .map(|(index, (path, content))| {
                std::fs::write(path, content).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path: (*path).clone(),
                    size_bytes: content.len() as u64,
                }
            })
            .collect();

        let config = DuplicationConfig {
            mode,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicationConfig::default()
        };
        let focus = FxHashSet::from_iter([changed_path.clone(), suppressed_path.clone()]);
        let delta_slot = AuditDupeDeltaSlot::new(None);

        let delta_head = detect_duplication_sharing_parse_with_delta(&SharedParseDuplicateInput {
            root: dir.path(),
            files: &files,
            config: &config,
            focus_files: Some(&focus),
            cache_root: None,
            shared_parse: None,
            delta_slot: Some(&delta_slot),
            discovered_symlinks: None,
        });
        let plain_head = detect_duplication(dir.path(), &files, &config, Some(&focus), None);

        assert_eq!(
            serde_json::to_value(&delta_head.report).expect("serialize delta head"),
            serde_json::to_value(&plain_head.report).expect("serialize plain head"),
        );
        assert!(
            !delta_head.report.range_marker_problems.is_empty(),
            "unclosed range marker on focus file must be preserved"
        );

        let state = delta_slot
            .into_inner()
            .expect("delta mutex")
            .expect("captured delta state");
        let base_sources = FxHashMap::from_iter([(changed_path.clone(), changed_base.to_string())]);
        let delta_base =
            state.run_base_delta(dir.path(), &files, &config, Some(&focus), &base_sources);

        std::fs::write(&changed_path, changed_base).expect("write base source");
        let mut base_files = files;
        base_files[0].size_bytes = changed_base.len() as u64;
        let plain_base = detect_duplication(dir.path(), &base_files, &config, Some(&focus), None);

        assert_eq!(
            serde_json::to_value(&delta_base.report).expect("serialize delta base"),
            serde_json::to_value(&plain_base.report).expect("serialize plain base"),
        );
    }

    #[test]
    fn unchanged_partner_contributes_line_coverage_without_a_direct_focus_match() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let sum = "export const sum = aa + bb + cc + weight;";
        let entries = [
            ("changed.ts", sum),
            ("copy.ts", sum),
            (
                "left.ts",
                "export const total = aa + bb + cc; const result = Math.max(left, right) * scale;",
            ),
            (
                "right.ts",
                "export const limit = 0; const result = Math.max(left, right) * scale;",
            ),
        ];
        let files: Vec<_> = entries
            .iter()
            .enumerate()
            .map(|(index, (name, code))| {
                let path = dir.path().join(name);
                std::fs::write(&path, code).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: code.len() as u64,
                }
            })
            .collect();
        let focus = FxHashSet::from_iter([files[0].path.clone()]);
        let config = DuplicationConfig {
            mode: DetectionMode::Exact,
            min_tokens: 5,
            min_lines: 1,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicationConfig::default()
        };
        let mut full = detect_duplication(dir.path(), &files, &config, None, None).report;
        assert_eq!(full.clone_groups.len(), 2);
        crate::changed_files::filter_duplication_by_changed_files(&mut full, &focus, dir.path());
        assert_eq!(full.clone_groups.len(), 1);
        let slot = AuditDupeDeltaSlot::default();
        for delta_slot in [None, Some(&slot)] {
            let report = detect_duplication_sharing_parse_with_delta(&SharedParseDuplicateInput {
                root: dir.path(),
                files: &files,
                config: &config,
                focus_files: Some(&focus),
                cache_root: None,
                shared_parse: None,
                delta_slot,
                discovered_symlinks: None,
            })
            .report;
            assert_eq!(report.clone_groups.len(), 1);
            assert_eq!(
                serde_json::to_value(report).unwrap(),
                serde_json::to_value(&full).unwrap()
            );
        }
    }

    #[test]
    fn shingle_pruning_preserves_same_line_tie_break_fragment_and_columns() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        // Unrelated file appears first in discovery order and mentions `cc`
        // before `aa`, which would swap suffix-array ranks when pruned unless
        // subset tie-breaking is independent of rank assignment order.
        let noise_path = src_dir.join("00-noise.ts");
        let focus_path = src_dir.join("01-focus.ts");
        let partner_path = src_dir.join("02-partner.ts");
        let noise = "export const z = cc + zz;\n";
        let focus_code = "export const f = (aa + bb) + x1 + (cc + dd);\n";
        let partner_code = "export const p = (aa + bb) + y2 + (cc + dd);\n";

        let entries = [
            (&noise_path, noise),
            (&focus_path, focus_code),
            (&partner_path, partner_code),
        ];
        let files: Vec<DiscoveredFile> = entries
            .iter()
            .enumerate()
            .map(|(index, (path, content))| {
                std::fs::write(path, content).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path: (*path).clone(),
                    size_bytes: content.len() as u64,
                }
            })
            .collect();
        let focus = FxHashSet::from_iter([focus_path]);
        let config_for = |min_corpus_size_for_shingle_filter| DuplicationConfig {
            mode: DetectionMode::Exact,
            min_tokens: 3,
            min_lines: 1,
            min_corpus_size_for_shingle_filter,
            ..DuplicationConfig::default()
        };

        let filtered =
            detect_duplication(dir.path(), &files, &config_for(1), Some(&focus), None).report;
        let unfiltered = detect_duplication(
            dir.path(),
            &files,
            &config_for(usize::MAX),
            Some(&focus),
            None,
        )
        .report;

        assert!(!filtered.clone_groups.is_empty());
        assert_eq!(
            serde_json::to_value(&filtered).expect("serialize filtered"),
            serde_json::to_value(&unfiltered).expect("serialize unfiltered"),
        );
    }
}
