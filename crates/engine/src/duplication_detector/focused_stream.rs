//! Two-phase streaming tokenization for focused uncached exact-clone runs.
//!
//! Focus files tokenize first to build the target rolling shingle set. Non-focus
//! files that share no shingle with a focus file can still affect line
//! coverage. Keep their hashes until the detector selects all candidates.

use std::path::PathBuf;

use fallow_types::discover::DiscoveredFile;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use super::SmallFileMarkers;

use super::{
    DuplicationTokenizeContext, TokenCacheEntry, TokenizeOutcome, TokenizedCorpus, TokenizedFile,
    cache::{TokenCache, TokenPayload},
    normalize::{NormalizationPlan, normalize_and_hash_plan},
    range_mask, shingle_filter, tokenize, tokenize_uncached_file,
};

const ZERO_TOTALS: crate::duplication::CorpusTotals = crate::duplication::CorpusTotals {
    files: 0,
    lines: 0,
    tokens: 0,
};

#[derive(Clone, Copy)]
struct StreamingTotals {
    all: crate::duplication::CorpusTotals,
    test: crate::duplication::CorpusTotals,
}

impl StreamingTotals {
    const ZERO: Self = Self {
        all: ZERO_TOTALS,
        test: ZERO_TOTALS,
    };

    fn record(
        &mut self,
        file: &TokenizedFile,
        test_matcher: Option<&super::location::TestFileMatcher<'_>>,
    ) {
        if file.file_suppressed {
            return;
        }
        let lines = file.file_tokens.line_count;
        let tokens = file.hashed_tokens.len();
        self.all.files += 1;
        self.all.lines += lines;
        self.all.tokens += tokens;
        if test_matcher.is_some_and(|matcher| matcher.is_test(&file.path)) {
            self.test.files += 1;
            self.test.lines += lines;
            self.test.tokens += tokens;
        }
    }

    const fn merge(&mut self, other: Self) {
        self.all.files += other.all.files;
        self.all.lines += other.all.lines;
        self.all.tokens += other.all.tokens;
        self.test.files += other.test.files;
        self.test.lines += other.test.lines;
        self.test.tokens += other.test.tokens;
    }
}

/// The result of the first pass over one file.
enum FileStep<'a> {
    /// The token cache holds the tokens of this file.
    Cached(&'a DiscoveredFile, std::fs::Metadata),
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
    }
}

/// Tokenize `files`, and keep the `code-duplication` markers of the files
/// too small to hold a clone.
///
/// A run with a token cache saves the cache first and then moves the cached
/// tokens into the result. So the run never holds two copies of them, and the
/// saved cache has every entry. `cache` comes with the time before the run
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
            tokenize_with_cache(input, files, ctx, cache, read_started_ns, can_compact)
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

fn tokenize_with_cache(
    input: &super::TokenizeCorpusInput<'_>,
    files: &[&DiscoveredFile],
    ctx: &DuplicationTokenizeContext<'_>,
    mut cache: TokenCache,
    read_started_ns: u64,
    can_compact: bool,
) -> Vec<TokenizeOutcome> {
    let mut steps: Vec<FileStep<'_>> = files
        .par_iter()
        .filter_map(|&file| {
            let metadata = match std::fs::metadata(&file.path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    ctx.problems.read_failure(file, &error);
                    return None;
                }
            };
            if cache
                .get(
                    &file.path,
                    &metadata,
                    ctx.token_cache_mode
                        .for_source(ctx.config.markdown_sources.dialect(&file.path)),
                )
                .is_some()
            {
                return Some(FileStep::Cached(file, metadata));
            }
            tokenize_uncached_file(file, ctx, Some(metadata)).map(FileStep::Done)
        })
        .collect();

    for step in &mut steps {
        match step {
            FileStep::Cached(file, metadata) => {
                cache.refresh_fingerprint(&file.path, metadata, read_started_ns);
            }
            FileStep::Done(outcome) => {
                if let TokenizeOutcome::Tokenized(file) = outcome
                    && let Some(metadata) = &file.metadata
                {
                    cache.insert(
                        &file.path,
                        metadata,
                        read_started_ns,
                        ctx.token_cache_mode
                            .for_source(ctx.config.markdown_sources.dialect(&file.path)),
                        &TokenPayload {
                            hashed_tokens: &file.hashed_tokens,
                            kept_names: &file.kept_names,
                            file_tokens: &file.file_tokens,
                            suppressions: &file.suppressions,
                            range_problems: &file.range_problems,
                            parse_problem: file.parse_problem,
                        },
                    );
                }
                if can_compact {
                    compact(outcome);
                }
            }
        }
    }
    cache.retain_paths(input.files);
    match cache.save_if_dirty() {
        Ok(true) => tracing::debug!("saved duplication token cache"),
        Ok(false) => tracing::debug!("duplication token cache unchanged"),
        Err(err) => tracing::warn!("Failed to save duplication token cache: {err}"),
    }

    let mut entries = cache.into_entries();
    let cached: Vec<_> = steps
        .iter()
        .map(|step| match step {
            FileStep::Cached(file, _) => Some((*file, entries.take(&file.path))),
            FileStep::Done(_) => None,
        })
        .collect();
    drop(entries);
    let min_tokens = ctx.config.min_tokens;
    let reads_names =
        super::consistency_scope_for_plan(ctx.normalization) != super::ConsistencyScope::Disabled;
    let restored: Vec<Option<TokenizeOutcome>> = cached
        .into_par_iter()
        .map(|cached| {
            let (file, entry) = cached?;
            entry
                .filter(|entry| !entry.needs_source(min_tokens, reads_names))
                .and_then(|entry| {
                    let problem = entry.parse_problem();
                    let outcome = entry
                        .into_outcome(&file.path, min_tokens, reads_names)
                        .ok()?;
                    ctx.problems.parse(file, problem);
                    Some(outcome)
                })
                .unwrap_or_else(|| tokenize_uncached_file(file, ctx, None))
        })
        .collect();

    steps
        .into_par_iter()
        .zip(restored)
        .filter_map(|(step, restored)| match step {
            FileStep::Cached(..) => restored,
            FileStep::Done(outcome) => Some(outcome),
        })
        .collect()
}

/// Read and tokenize `file`.
pub(super) fn read_token_cache_entry(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
) -> Option<TokenCacheEntry> {
    let raw = match std::fs::read_to_string(&file.path) {
        Ok(raw) => raw,
        Err(error) => {
            ctx.problems.read_failure(file, &error);
            return None;
        }
    };
    let file_tokens = tokenize::tokenize_owned_with_options(&file.path, raw, ctx, |parsed| {
        if let Some(exact_store) = ctx.exact_store {
            exact_store.record(&file.path, parsed);
        }
    });
    let mut parsed = fallow_extract::suppress::scan_suppressions_from_source(&file_tokens.source);
    range_mask::drop_markers_in_strings(&mut parsed, &file_tokens);
    let hashed_tokens = normalize_and_hash_plan(&file_tokens.tokens, ctx.normalization);
    let parse_problem = super::source_problems::ParseProblem::of(
        file,
        &file_tokens.source,
        file_tokens.parse_status,
    );
    Some(TokenCacheEntry {
        kept_names: super::kept_names::kept_names(
            &file_tokens.tokens,
            &hashed_tokens,
            ctx.normalization,
        ),
        hashed_tokens,
        file_tokens,
        suppressions: parsed.suppressions,
        range_problems: parsed.range_problems,
        parse_problem,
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

/// Keep the hashes for indirect matches. The range mask needs the source of
/// a file with markers. The deferred reader cannot apply a Markdown dialect.
fn defer_unmatched_file(
    file: &mut TokenizedFile,
    ctx: &DuplicationTokenizeContext<'_>,
    focus_shingles: &FxHashSet<u64>,
    window: usize,
) {
    if !file.suppressions.is_empty()
        || ctx.config.markdown_sources.dialect(&file.path).is_some()
        || shingle_filter::has_matching_rolling_shingle(&file.hashed_tokens, window, focus_shingles)
    {
        return;
    }
    let tokens = &mut file.file_tokens;
    file.detail = super::TokenDetail::Deferred(super::SourceDigest::of(&tokens.source));
    tokens.source = String::new();
    tokens.tokens = super::token_stream::TokenStream::default();
}

/// Keep the tokens of direct matches and defer other files until the coverage check.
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

    let test_matcher = ctx
        .config
        .tests
        .is_report_only()
        .then(|| super::location::TestFileMatcher::new(ctx.root, ctx.config));
    let mut kept = Vec::with_capacity(focus_outcomes.len());
    let mut small_files: Vec<SmallFileMarkers> = Vec::new();
    let mut focus_shingles = FxHashSet::default();
    let mut totals = StreamingTotals::ZERO;
    for (idx, outcome) in focus_outcomes {
        match outcome {
            TokenizeOutcome::Tokenized(file) => {
                // Include suppressed and unmasked focus files so stale-marker
                // check passes retain matching non-focus partners.
                shingle_filter::for_each_rolling_shingle_hash(&file.hashed_tokens, window, |h| {
                    focus_shingles.insert(h);
                });
                totals.record(&file, test_matcher.as_ref());
                kept.push((idx, *file));
            }
            TokenizeOutcome::TooSmall(markers) => small_files.push(markers),
        }
    }

    let (other_kept, other_totals) = other_entries
        .par_iter()
        .fold(
            || (Vec::<(usize, TokenizedFile)>::new(), StreamingTotals::ZERO),
            |(mut local_kept, mut local_totals), &(idx, file)| {
                if let Some(TokenizeOutcome::Tokenized(mut tokenized)) =
                    tokenize_uncached_file(file, ctx, None)
                {
                    local_totals.record(&tokenized, test_matcher.as_ref());
                    if !focus_shingles.is_empty() {
                        defer_unmatched_file(&mut tokenized, ctx, &focus_shingles, window);
                        local_kept.push((idx, *tokenized));
                    }
                }
                (local_kept, local_totals)
            },
        )
        .reduce(
            || (Vec::new(), StreamingTotals::ZERO),
            |(mut left_kept, mut left_totals), (mut right_kept, right_totals)| {
                left_totals.merge(right_totals);
                if left_kept.len() < right_kept.len() {
                    std::mem::swap(&mut left_kept, &mut right_kept);
                }
                left_kept.extend(right_kept);
                (left_kept, left_totals)
            },
        );

    totals.merge(other_totals);
    kept.extend(other_kept);
    kept.sort_unstable_by_key(|(idx, _)| *idx);

    TokenizedCorpus {
        files: kept.into_iter().map(|(_, file)| file).collect(),
        small_files,
        totals: totals.all,
        test_totals: test_matcher.map(|_| totals.test),
        exact: None,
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
