//! Two-phase streaming tokenization for focused uncached exact-clone runs.
//!
//! Focus files tokenize first to build the target rolling shingle set. Non-focus
//! files then tokenize in parallel, add their active file/line/token counts to
//! the corpus totals, and drop immediately when they share no rolling shingle
//! with any focus file.

use std::path::PathBuf;

use fallow_types::discover::DiscoveredFile;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::SmallFileMarkers;

use super::{
    DuplicationTokenizeContext, TokenCacheEntry, TokenizeOutcome, TokenizedCorpus, TokenizedFile,
    cache::{TokenCache, TokenCacheShard, TokenPayload, cache_keys},
    normalize::{NormalizationPlan, normalize_and_hash_plan},
    range_mask, shingle_filter, tokenize, tokenize_uncached_file,
};

const ZERO_TOTALS: crate::duplication::CorpusTotals = crate::duplication::CorpusTotals {
    files: 0,
    lines: 0,
    tokens: 0,
};

/// The result of the first pass over one file.
enum FileStep {
    /// The token cache holds the tokens of this file.
    Cached(std::fs::Metadata),
    Done(TokenizeOutcome),
}

/// Whether exact detection needs only the compact token data of a file
/// without markers.
fn can_compact(input: &super::TokenizeCorpusInput<'_>, normalization: NormalizationPlan) -> bool {
    input.focus_files.is_none()
        && !input.retain_full_corpus
        && !input.config.near
        && super::consistency_scope_for_plan(normalization) == super::ConsistencyScope::Disabled
}

fn compact(outcome: &mut TokenizeOutcome) {
    if let TokenizeOutcome::Tokenized(file) = outcome
        && file.suppressions.is_empty()
        && matches!(file.detail, super::TokenDetail::Full)
    {
        let tokens = std::mem::take(&mut file.file_tokens.tokens);
        file.detail = super::TokenDetail::Exact(tokens.to_exact());
        file.file_tokens.function_spans = Vec::new();
    }
}

/// Tokenize `files`, and keep the `code-duplication` markers of the files
/// too small to hold a clone.
///
/// A run with a token cache works on a fixed number of shards at a time. It
/// saves a shard first and then moves the cached tokens into the
/// result. So the run never holds two copies of all tokens, and the saved
/// shard has every entry. `cache` comes with the time before the run
/// took file metadata and read sources.
pub(super) fn tokenize_duplication_files(
    input: &super::TokenizeCorpusInput<'_>,
    files: &[&DiscoveredFile],
    ctx: &DuplicationTokenizeContext<'_>,
    cache: Option<(TokenCache, u64)>,
) -> (Vec<TokenizedFile>, Vec<SmallFileMarkers>) {
    let can_compact = can_compact(input, ctx.normalization);
    let outcomes: Vec<TokenizeOutcome> = match cache {
        Some((cache, read_started_ns)) => {
            let run = CachedRun {
                ctx,
                cache: &cache,
                read_started_ns,
                can_compact,
            };
            run.tokenize(input.files, files)
        }
        // Drop unused token data on the worker that allocated it. The next
        // file can reuse that memory before the corpus reaches the shingle
        // filter. Keep `file_tokens.source` here so standalone runs never
        // re-read surviving clone files from disk; only
        // `SharedParseTokens::new_compact` omits source text during parse.
        None => files
            .par_iter()
            .filter_map(|file| tokenize_uncached_file(file, ctx, None))
            .map(|mut outcome| {
                if can_compact {
                    compact(&mut outcome);
                }
                outcome
            })
            .collect(),
    };
    let mut tokenized = Vec::with_capacity(outcomes.len());
    let mut small = Vec::new();
    for outcome in outcomes {
        match outcome {
            TokenizeOutcome::Tokenized(file) => tokenized.push(*file),
            TokenizeOutcome::TooSmall(markers) => small.push(markers),
        }
    }
    (tokenized, small)
}

/// The outcome of each file of one shard, with the position of the file, and
/// the result of the save.
type ShardResult = (Vec<(usize, TokenizeOutcome)>, Result<(), String>);

/// A tokenization that reads and writes the token cache.
struct CachedRun<'a> {
    ctx: &'a DuplicationTokenizeContext<'a>,
    cache: &'a TokenCache,
    read_started_ns: u64,
    can_compact: bool,
}

impl CachedRun<'_> {
    /// Tokenize `files`, in their order. The cache keeps the entries of
    /// `all_files`.
    fn tokenize(
        &self,
        all_files: &[DiscoveredFile],
        files: &[&DiscoveredFile],
    ) -> Vec<TokenizeOutcome> {
        let current = cache_keys(all_files);
        let mut by_shard: FxHashMap<usize, Vec<(usize, &DiscoveredFile)>> = FxHashMap::default();
        for (position, &file) in files.iter().enumerate() {
            by_shard
                .entry(TokenCache::shard_of(&file.path))
                .or_default()
                .push((position, file));
        }

        let prepared = self.cache.prepare_save();
        let shards: Vec<ShardResult> = TokenCache::shard_groups()
            .into_par_iter()
            .with_max_len(1)
            .flat_map_iter(|group| {
                let (by_shard, current) = (&by_shard, &current);
                let can_save = prepared.is_ok();
                group.map(move |index| {
                    let files = by_shard.get(&index).map_or(&[][..], Vec::as_slice);
                    self.tokenize_shard(index, files, current, can_save)
                })
            })
            .collect();

        let mut outcomes = Vec::with_capacity(files.len());
        let mut result = prepared;
        for (shard_outcomes, saved) in shards {
            outcomes.extend(shard_outcomes);
            result = result.and(saved);
        }
        if let Err(err) = result {
            tracing::warn!("Failed to save duplication token cache: {err}");
        }
        outcomes.sort_unstable_by_key(|(position, _)| *position);
        outcomes.into_iter().map(|(_, outcome)| outcome).collect()
    }

    /// Load one shard, bring it up to date, save it, and give its tokens.
    fn tokenize_shard(
        &self,
        index: usize,
        files: &[(usize, &DiscoveredFile)],
        current: &FxHashSet<&[u8]>,
        can_save: bool,
    ) -> ShardResult {
        let mut shard = self.cache.load_shard(index);
        let steps = self.update_shard(&mut shard, files);
        shard.retain_paths(current);
        let saved = if can_save {
            self.cache.save_shard(&shard)
        } else {
            Ok(())
        };
        (self.take_outcomes(shard, files, steps), saved)
    }

    /// Tokenize the files that `shard` does not hold, and store their tokens.
    fn update_shard(
        &self,
        shard: &mut TokenCacheShard,
        files: &[(usize, &DiscoveredFile)],
    ) -> Vec<Option<FileStep>> {
        let mode = self.ctx.token_cache_mode;
        let steps: Vec<Option<FileStep>> = files
            .par_iter()
            .map(|(_, file)| {
                let metadata = std::fs::metadata(&file.path).ok()?;
                if shard.get(&file.path, &metadata, mode).is_some() {
                    return Some(FileStep::Cached(metadata));
                }
                tokenize_uncached_file(file, self.ctx, Some(metadata)).map(FileStep::Done)
            })
            .collect();

        for ((_, file), step) in files.iter().zip(&steps) {
            match step {
                Some(FileStep::Cached(metadata)) => {
                    shard.refresh_fingerprint(&file.path, metadata, self.read_started_ns);
                }
                Some(FileStep::Done(TokenizeOutcome::Tokenized(file))) => {
                    if let Some(metadata) = &file.metadata {
                        shard.insert(
                            &file.path,
                            metadata,
                            self.read_started_ns,
                            mode,
                            &TokenPayload {
                                hashed_tokens: &file.hashed_tokens,
                                file_tokens: &file.file_tokens,
                                suppressions: &file.suppressions,
                                range_problems: &file.range_problems,
                            },
                        );
                    }
                }
                Some(FileStep::Done(TokenizeOutcome::TooSmall(_))) | None => {}
            }
        }
        steps
    }

    /// The result of each file, with the cached tokens moved out of `shard`.
    fn take_outcomes(
        &self,
        shard: TokenCacheShard,
        files: &[(usize, &DiscoveredFile)],
        steps: Vec<Option<FileStep>>,
    ) -> Vec<(usize, TokenizeOutcome)> {
        let mut entries = shard.into_entries();
        let min_tokens = self.ctx.config.min_tokens;
        let reads_names = super::consistency_scope_for_plan(self.ctx.normalization)
            != super::ConsistencyScope::Disabled;
        files
            .iter()
            .zip(steps)
            .filter_map(|(&(position, file), step)| {
                let outcome = match step? {
                    FileStep::Cached(_) => entries
                        .take(&file.path)
                        .filter(|entry| !entry.needs_source(min_tokens, reads_names))
                        .and_then(|entry| {
                            entry.into_outcome(&file.path, min_tokens, reads_names).ok()
                        })
                        .unwrap_or_else(|| tokenize_uncached_file(file, self.ctx, None))?,
                    FileStep::Done(mut outcome) => {
                        if self.can_compact {
                            compact(&mut outcome);
                        }
                        outcome
                    }
                };
                Some((position, outcome))
            })
            .collect()
    }
}

/// Read and tokenize `file`.
pub(super) fn read_token_cache_entry(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
) -> Option<TokenCacheEntry> {
    let raw = std::fs::read_to_string(&file.path).ok()?;
    let track_roles =
        ctx.normalization.identifiers == super::normalize::IdentifierBlinding::LocalsOnly;
    let file_tokens = tokenize::tokenize_owned_with_options(
        &file.path,
        raw,
        ctx.type_stripping,
        ctx.skip_imports,
        track_roles,
    );
    let mut parsed = fallow_extract::suppress::scan_suppressions_from_source(&file_tokens.source);
    range_mask::drop_markers_in_strings(&mut parsed, &file_tokens);
    let hashed_tokens = normalize_and_hash_plan(&file_tokens.tokens, ctx.normalization);
    Some(TokenCacheEntry {
        hashed_tokens,
        file_tokens,
        suppressions: parsed.suppressions,
        range_problems: parsed.range_problems,
    })
}

/// Stream-tokenize a focused uncached exact-clone run when eligible.
pub(super) fn maybe_tokenize_focused_streaming(
    input: &super::TokenizeCorpusInput<'_>,
    files: &[&DiscoveredFile],
    ctx: &DuplicationTokenizeContext<'_>,
    has_cache: bool,
    has_shared_parse: bool,
) -> Option<TokenizedCorpus> {
    let focus_files = input.focus_files?;
    if has_cache
        || has_shared_parse
        || input.retain_full_corpus
        || input.config.near
        || files.len() < input.config.min_corpus_size_for_shingle_filter
    {
        return None;
    }
    let corpus = tokenize_focused_streaming(files, focus_files, ctx);
    tracing::info!(
        files = corpus.totals.files,
        kept_candidates = corpus.files.len(),
        "tokenized files for focused duplication analysis"
    );
    Some(corpus)
}

/// Tokenize a focused uncached exact-clone run in two phases so non-focus files
/// that share no rolling shingle with any focus file drop immediately after
/// contributing to corpus totals.
fn tokenize_focused_streaming(
    files: &[&DiscoveredFile],
    focus_files: &FxHashSet<PathBuf>,
    ctx: &DuplicationTokenizeContext<'_>,
) -> TokenizedCorpus {
    let normalized_focus = shingle_filter::normalized_focus_set(focus_files);
    let window = ctx.config.min_tokens.max(1);
    let mut focus_entries = Vec::new();
    let mut other_entries = Vec::with_capacity(files.len());
    for (idx, &file) in files.iter().enumerate() {
        if shingle_filter::is_focus_path(&file.path, focus_files, &normalized_focus) {
            focus_entries.push((idx, file));
        } else {
            other_entries.push((idx, file));
        }
    }

    let focus_outcomes: Vec<(usize, TokenizeOutcome)> = focus_entries
        .par_iter()
        .filter_map(|&(idx, file)| {
            tokenize_uncached_file(file, ctx, None).map(|outcome| (idx, outcome))
        })
        .collect();

    let mut kept = Vec::with_capacity(focus_outcomes.len());
    let mut small_files: Vec<SmallFileMarkers> = Vec::new();
    let mut focus_shingles = FxHashSet::default();
    let mut totals = ZERO_TOTALS;
    for (idx, outcome) in focus_outcomes {
        match outcome {
            TokenizeOutcome::Tokenized(file) => {
                // Include suppressed and unmasked focus files so stale-marker
                // check passes retain matching non-focus partners.
                shingle_filter::for_each_rolling_shingle_hash(&file.hashed_tokens, window, |h| {
                    focus_shingles.insert(h);
                });
                if !file.file_suppressed {
                    totals.files += 1;
                    totals.lines += file.file_tokens.line_count;
                    totals.tokens += file.hashed_tokens.len();
                }
                kept.push((idx, *file));
            }
            TokenizeOutcome::TooSmall(markers) => small_files.push(markers),
        }
    }

    let (other_kept, other_totals) = other_entries
        .par_iter()
        .fold(
            || (Vec::<(usize, TokenizedFile)>::new(), ZERO_TOTALS),
            |(mut local_kept, mut local_totals), &(idx, file)| {
                if let Some(TokenizeOutcome::Tokenized(tokenized)) =
                    tokenize_uncached_file(file, ctx, None)
                {
                    if !tokenized.file_suppressed {
                        local_totals.files += 1;
                        local_totals.lines += tokenized.file_tokens.line_count;
                        local_totals.tokens += tokenized.hashed_tokens.len();
                    }
                    if !focus_shingles.is_empty()
                        && shingle_filter::has_matching_rolling_shingle(
                            &tokenized.hashed_tokens,
                            window,
                            &focus_shingles,
                        )
                    {
                        local_kept.push((idx, *tokenized));
                    }
                }
                (local_kept, local_totals)
            },
        )
        .reduce(
            || (Vec::new(), ZERO_TOTALS),
            |(mut left_kept, mut left_totals), (mut right_kept, right_totals)| {
                left_totals.files += right_totals.files;
                left_totals.lines += right_totals.lines;
                left_totals.tokens += right_totals.tokens;
                if left_kept.len() < right_kept.len() {
                    std::mem::swap(&mut left_kept, &mut right_kept);
                }
                left_kept.extend(right_kept);
                (left_kept, left_totals)
            },
        );

    totals.files += other_totals.files;
    totals.lines += other_totals.lines;
    totals.tokens += other_totals.tokens;
    kept.extend(other_kept);
    kept.sort_unstable_by_key(|(idx, _)| *idx);

    TokenizedCorpus {
        files: kept.into_iter().map(|(_, file)| file).collect(),
        small_files,
        totals,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::discover::DiscoveredFile;
    use rustc_hash::FxHashSet;

    use super::super::detect_duplication;
    use super::super::types::DuplicationConfig;

    #[test]
    fn focused_streaming_matches_non_streaming_with_suppressed_focus_and_bom() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let shared_body = "\
export function computeSummary(items: number[], scale: number): number {
  let total = 0;
  for (let i = 0; i < items.length; i += 1) {
    const value = items[i] * scale;
    if (value > 0) {
      total += value;
    } else {
      total -= value;
    }
  }
  return total;
}
";
        let focus_active = dir.path().join("focus_active.ts");
        let focus_suppressed = dir.path().join("focus_suppressed.ts");
        let focus_small = dir.path().join("focus_small.ts");
        let partner = dir.path().join("partner.ts");

        // Leading UTF-8 BOM on focus_active verifies owned BOM stripping parity.
        let focus_active_src = format!("\u{feff}{shared_body}");
        let focus_suppressed_src =
            format!("// fallow-ignore-file code-duplication -- intentional copy\n{shared_body}");
        let focus_small_src =
            "// fallow-ignore-next-line code-duplication -- stale\nexport const x = 1;\n";
        std::fs::write(&focus_active, &focus_active_src).expect("write focus_active");
        std::fs::write(&focus_suppressed, &focus_suppressed_src).expect("write focus_suppressed");
        std::fs::write(&focus_small, focus_small_src).expect("write focus_small");
        std::fs::write(&partner, shared_body).expect("write partner");

        let mut files = vec![
            DiscoveredFile {
                id: crate::discover::FileId(0),
                path: focus_active.clone(),
                size_bytes: focus_active_src.len() as u64,
            },
            DiscoveredFile {
                id: crate::discover::FileId(1),
                path: focus_suppressed.clone(),
                size_bytes: focus_suppressed_src.len() as u64,
            },
            DiscoveredFile {
                id: crate::discover::FileId(2),
                path: focus_small.clone(),
                size_bytes: focus_small_src.len() as u64,
            },
            DiscoveredFile {
                id: crate::discover::FileId(3),
                path: partner,
                size_bytes: shared_body.len() as u64,
            },
        ];
        for i in 0..55_u32 {
            let path = dir.path().join(format!("filler_{i}.ts"));
            let src = format!(
                "export function filler{i}(v: number): number {{\n  const a{i} = v + {i};\n  const b{i} = a{i} * {};\n  const c{i} = b{i} - {};\n  const d{i} = c{i} + {};\n  const e{i} = d{i} * {};\n  return a{i} + b{i} + c{i} + d{i} + e{i};\n}}\n",
                i + 2,
                i + 3,
                i + 5,
                i + 7
            );
            std::fs::write(&path, &src).expect("write filler");
            files.push(DiscoveredFile {
                id: crate::discover::FileId(i + 4),
                path,
                size_bytes: src.len() as u64,
            });
        }

        let focus_set: FxHashSet<PathBuf> = [focus_active, focus_suppressed, focus_small]
            .into_iter()
            .collect();

        let streaming_config = DuplicationConfig {
            min_tokens: 25,
            min_lines: 4,
            min_corpus_size_for_shingle_filter: 10,
            check_stale_markers: true,
            ..DuplicationConfig::default()
        };
        let baseline_config = DuplicationConfig {
            min_corpus_size_for_shingle_filter: usize::MAX,
            ..streaming_config.clone()
        };

        let streamed = detect_duplication(
            dir.path(),
            &files,
            &streaming_config,
            Some(&focus_set),
            None,
        )
        .report;
        let baseline =
            detect_duplication(dir.path(), &files, &baseline_config, Some(&focus_set), None).report;

        assert_eq!(
            serde_json::to_string(&streamed).expect("serialize streamed"),
            serde_json::to_string(&baseline).expect("serialize baseline"),
        );
        assert_eq!(streamed.clone_groups.len(), 1);
        assert_eq!(streamed.stale_suppressions.len(), 1);
    }
}
