//! In-memory base duplication delta detection reusing HEAD's tokenized corpus.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use fallow_config::DuplicatesConfig;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::{FxHashMap, FxHashSet};

use super::normalize::NormalizationPlan;
use super::symlinks::SymlinkMemo;
use super::tokenize::TypeStripping;
use super::{
    DuplicationTokenizeContext, TokenCacheMode, TokenizeOutcome, TokenizedCorpus, TokenizedFile,
    build_default_ignore_skips, build_ignore_set, detect_and_postprocess, shingle_filter,
    should_skip_duplicate_file, stale_markers, token_cache_entry, tokenize_duplication_source,
    without_byte_order_mark,
};
use crate::results::DuplicationAnalysis;
use crate::suppress::{self, IssueKind};

/// Slot capturing HEAD's pre-detection tokenized corpus for an in-memory base
/// duplication delta pass.
pub type AuditDupeDeltaSlot = Mutex<Option<AuditDupeDeltaState>>;

/// Pre-detection tokenized corpus captured during HEAD's duplication run.
pub struct AuditDupeDeltaState {
    pub(super) corpus: TokenizedCorpus,
}

pub(super) struct CapturedDeltaCorpus {
    pub(super) file_data: Vec<TokenizedFile>,
    pub(super) corpus_totals: crate::duplicates::CorpusTotals,
    pub(super) stale_check: stale_markers::StaleMarkerCheck,
    pub(super) already_focus_filtered: bool,
}

/// Capture `corpus` into `delta_slot` and return the active files, full corpus
/// totals, and stale-marker state for HEAD detection.
///
/// When focused exact detection meets the shingle-filter threshold, only the
/// focus files and their shingle-matching candidates are cloned while the
/// full corpus moves directly into `delta_slot`.
pub(super) fn capture_corpus_for_delta(
    mut corpus: TokenizedCorpus,
    delta_slot: &AuditDupeDeltaSlot,
    focus_files: Option<&FxHashSet<PathBuf>>,
    config: &DuplicatesConfig,
) -> CapturedDeltaCorpus {
    for file in &mut corpus.files {
        file.metadata = None;
    }
    let corpus_totals = corpus.totals;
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

    if let Ok(mut guard) = delta_slot.lock() {
        *guard = Some(AuditDupeDeltaState { corpus });
    }

    CapturedDeltaCorpus {
        file_data,
        corpus_totals,
        stale_check,
        already_focus_filtered,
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
        config: &DuplicatesConfig,
        focus_files: Option<&FxHashSet<PathBuf>>,
        base_sources: &FxHashMap<PathBuf, String>,
    ) -> DuplicationAnalysis {
        let extra_ignores = build_ignore_set(config);
        let default_skip_counts = extra_ignores
            .as_ref()
            .map(|ignores| {
                std::iter::repeat_with(|| AtomicUsize::new(0))
                    .take(ignores.defaults.len())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let symlinks = SymlinkMemo::new(root);
        let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
            config.mode,
            &config.normalization,
        ));
        let type_stripping = TypeStripping::from_cross_language(config.cross_language);
        let skip_imports = config.ignore_imports;
        let ctx = DuplicationTokenizeContext {
            root,
            config,
            extra_ignores: extra_ignores.as_ref(),
            default_skip_counts: &default_skip_counts,
            token_cache: None,
            token_cache_mode: TokenCacheMode::new(normalization, type_stripping, skip_imports),
            normalization,
            type_stripping,
            skip_imports,
            shared_parse: None,
            symlinks: &symlinks,
        };

        let file_order: FxHashMap<&Path, usize> = files
            .iter()
            .enumerate()
            .map(|(idx, file)| (file.path.as_path(), idx))
            .collect();
        self.corpus
            .files
            .retain(|file| !base_sources.contains_key(&file.path));
        self.corpus
            .small_files
            .retain(|(path, _)| !base_sources.contains_key(path));

        for file in files {
            let Some(raw) = base_sources.get(&file.path) else {
                continue;
            };
            match tokenize_in_memory_file(file, raw, &ctx) {
                Some(TokenizeOutcome::Tokenized(tokenized)) => {
                    self.corpus.files.push(*tokenized);
                }
                Some(TokenizeOutcome::TooSmall(path, markers)) => {
                    self.corpus.small_files.push((path, markers));
                }
                None => {}
            }
        }
        self.corpus.files.sort_by_key(|file| {
            file_order
                .get(file.path.as_path())
                .copied()
                .unwrap_or(usize::MAX)
        });
        self.corpus.small_files.sort_by_key(|(path, _)| {
            file_order
                .get(path.as_path())
                .copied()
                .unwrap_or(usize::MAX)
        });

        let detected = || {
            self.corpus
                .files
                .iter()
                .filter(|file| !file.file_suppressed)
        };
        self.corpus.totals = crate::duplicates::CorpusTotals {
            files: detected().count(),
            lines: detected().map(|file| file.file_tokens.line_count).sum(),
            tokens: detected().map(|file| file.hashed_tokens.len()).sum(),
        };

        let (report, ignored_clone_groups) =
            detect_and_postprocess(root, config, self.corpus, focus_files, &symlinks);
        let default_ignore_skips =
            build_default_ignore_skips(extra_ignores.as_ref(), &default_skip_counts);
        DuplicationAnalysis {
            report,
            default_ignore_skips,
            ignored_clone_groups,
        }
    }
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
    let file_tokens = tokenize_duplication_source(file, ctx, source);
    let mut entry = token_cache_entry(source, file_tokens, ctx.normalization);
    let suppressions = entry.suppressions.clone();
    let range_problems = std::mem::take(&mut entry.range_problems);
    if entry.file_tokens.tokens.is_empty() || entry.hashed_tokens.len() < ctx.config.min_tokens {
        let markers = stale_markers::stale_check_markers(&suppressions);
        return (!markers.is_empty())
            .then(|| TokenizeOutcome::TooSmall(file.path.clone(), markers));
    }
    let file_suppressed = suppress::is_file_suppressed(&suppressions, IssueKind::CodeDuplication);
    Some(TokenizeOutcome::Tokenized(Box::new(TokenizedFile {
        path: file.path.clone(),
        hashed_tokens: std::mem::take(&mut entry.hashed_tokens),
        file_tokens: entry.file_tokens,
        metadata: None,
        cache_hit: false,
        suppressions,
        range_problems,
        file_suppressed,
        detail: super::TokenDetail::Full,
    })))
}

#[cfg(test)]
mod tests {
    use super::super::{
        SharedParseDuplicateInput, detect_duplicates, detect_duplicates_sharing_parse_with_delta,
    };
    use super::*;
    use fallow_config::{DetectionMode, DuplicatesConfig};
    use fallow_types::discover::FileId;

    #[test]
    fn zero_copy_focused_capture_matches_full_detection_and_replays_base_delta() {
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

        let config = DuplicatesConfig {
            mode: DetectionMode::Strict,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicatesConfig::default()
        };
        let focus = FxHashSet::from_iter([changed_path.clone(), suppressed_path.clone()]);
        let delta_slot = AuditDupeDeltaSlot::new(None);

        let delta_head = detect_duplicates_sharing_parse_with_delta(&SharedParseDuplicateInput {
            root: dir.path(),
            files: &files,
            config: &config,
            focus_files: Some(&focus),
            cache_root: None,
            shared_parse: None,
            delta_slot: Some(&delta_slot),
        });
        let plain_head = detect_duplicates(dir.path(), &files, &config, Some(&focus), None);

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
        let plain_base = detect_duplicates(dir.path(), &base_files, &config, Some(&focus), None);

        assert_eq!(
            serde_json::to_value(&delta_base.report).expect("serialize delta base"),
            serde_json::to_value(&plain_base.report).expect("serialize plain base"),
        );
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
        let config_for = |min_corpus_size_for_shingle_filter| DuplicatesConfig {
            mode: DetectionMode::Strict,
            min_tokens: 3,
            min_lines: 1,
            min_corpus_size_for_shingle_filter,
            ..DuplicatesConfig::default()
        };

        let filtered =
            detect_duplicates(dir.path(), &files, &config_for(1), Some(&focus), None).report;
        let unfiltered = detect_duplicates(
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
