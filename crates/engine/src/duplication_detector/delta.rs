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
    build_default_ignore_skips, build_ignore_set, detect_and_postprocess,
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
    })))
}
