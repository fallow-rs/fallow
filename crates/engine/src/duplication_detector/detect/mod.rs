//! Suffix Array + LCP based clone detection engine.
//!
//! Uses a linear-time SA-IS (suffix array by induced sorting) construction
//! followed by an O(N) LCP scan. This avoids quadratic pairwise comparisons
//! and naturally finds all maximal clones in a single linear pass.

mod boundary;
mod concatenation;
mod consistency;
mod extraction;
mod filtering;
mod lcp;
mod ranking;
mod rolling;
mod suffix_array;
mod trim;
mod utils;

#[cfg(test)]
mod tests;

pub use consistency::ConsistencyScope;

use std::path::PathBuf;

use oxc_span::Span;
use rustc_hash::FxHashSet;

use super::normalize::HashedToken;
use super::tokenize::{FileTokens, TokenKindRef};
use super::types::{DuplicationReport, DuplicationStats};
use crate::duplicates::CorpusTotals;

const ROLLING_DETECTOR_ENV: &str = "FALLOW_DUPES_ROLLING";
const ROLLING_BOUNDARY_FALLBACK_FILE_RATIO: f64 = 0.20;

/// Data for a single file being analyzed.
struct FileData {
    path: PathBuf,
    hashed_tokens: Vec<HashedToken>,
    file_tokens: FileTokens,
    atomic_invocation_spans: Vec<Span>,
}

/// Suffix Array + LCP based clone detection engine.
///
/// Concatenates all files' token sequences (separated by unique sentinels),
/// builds a suffix array and LCP array, then extracts maximal clone groups
/// from contiguous LCP intervals.
pub struct CloneDetector {
    /// Minimum clone size in tokens.
    min_tokens: usize,
    /// Minimum clone size in lines.
    min_lines: usize,
    /// Report only the clone groups with instances in two or more directories.
    skip_local: bool,
    /// Which identifier roles require a one-to-one mapping between clone instances.
    consistency_scope: ConsistencyScope,
}

impl CloneDetector {
    /// Create a new detector with the given thresholds.
    #[must_use]
    pub const fn new(min_tokens: usize, min_lines: usize, skip_local: bool) -> Self {
        Self {
            min_tokens,
            min_lines,
            skip_local,
            consistency_scope: ConsistencyScope::Disabled,
        }
    }

    /// Require a one-to-one mapping over the selected identifier roles.
    #[must_use]
    pub const fn with_identifier_consistency(mut self, scope: ConsistencyScope) -> Self {
        self.consistency_scope = scope;
        self
    }

    /// Run clone detection across all files.
    ///
    /// `file_data` is a list of `(path, hashed_tokens, file_tokens)` tuples,
    /// one per analyzed file.
    pub fn detect(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
    ) -> DuplicationReport {
        self.detect_inner(file_data, None, None)
    }

    pub(super) fn detect_with_totals(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
        totals: CorpusTotals,
    ) -> DuplicationReport {
        self.detect_inner(file_data, None, Some(totals))
    }

    /// Run clone detection while only materializing groups that touch one of the
    /// given files.
    ///
    /// All files still participate in matching, so focused files can be reported
    /// as duplicated against unchanged files. Groups that only involve
    /// non-focused files are dropped before expensive result building.
    ///
    /// The statistics count only the passed files. The pipeline calls
    /// `detect_touching_files_with_totals` to report against the corpus
    /// before a prefilter.
    pub fn detect_touching_files(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
        focus_files: &FxHashSet<PathBuf>,
    ) -> DuplicationReport {
        self.detect_inner(file_data, Some(focus_files), None)
    }

    /// Run [`Self::detect_touching_files`] and report the statistics against
    /// `totals`, the totals of the corpus before a prefilter.
    pub(super) fn detect_touching_files_with_totals(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
        focus_files: &FxHashSet<PathBuf>,
        totals: CorpusTotals,
    ) -> DuplicationReport {
        self.detect_inner(file_data, Some(focus_files), Some(totals))
    }

    fn detect_inner(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
        focus_files: Option<&FxHashSet<PathBuf>>,
        corpus_totals: Option<CorpusTotals>,
    ) -> DuplicationReport {
        let _span = tracing::info_span!("clone_detect").entered();

        if file_data.is_empty() || self.min_tokens == 0 {
            return empty_report(corpus_totals.unwrap_or(CorpusTotals {
                files: 0,
                lines: 0,
                tokens: 0,
            }));
        }

        let (files, totals, focus_file_ids) =
            build_detection_inputs(file_data, focus_files, corpus_totals);
        self.run_clone_pipeline(&files, totals, focus_file_ids.as_deref())
    }

    /// Run the timed clone-detection pipeline (rank, concatenate, suffix array,
    /// LCP, extract, build, stats) over prepared inputs and assemble the report.
    fn run_clone_pipeline(
        &self,
        files: &[FileData],
        totals: CorpusTotals,
        focus_file_ids: Option<&[bool]>,
    ) -> DuplicationReport {
        if std::env::var_os(ROLLING_DETECTOR_ENV).is_some() {
            let boundary_summary = summarize_boundaries(files);
            if !boundary_summary.is_component_heavy {
                return rolling::detect(rolling::RollingDetectInput {
                    files,
                    min_tokens: self.min_tokens,
                    min_lines: self.min_lines,
                    skip_local: self.skip_local,
                    totals,
                    may_have_boundaries: boundary_summary.has_any_boundary,
                    consistency_scope: self.consistency_scope,
                });
            }
        }

        let Some((raw_groups, rank_time, concat_time, sa_time, lcp_time, extract_time)) =
            (if concatenation::can_use_compact_indices(files) {
                self.extract_raw_groups_typed::<i32, u32>(files, focus_file_ids)
            } else {
                self.extract_raw_groups_typed::<i64, usize>(files, focus_file_ids)
            })
        else {
            return empty_report(totals);
        };
        let raw_groups = if self.consistency_scope == ConsistencyScope::Disabled {
            raw_groups
        } else {
            consistency::refine_groups(raw_groups, files, self.min_tokens, self.consistency_scope)
        };
        let raw_groups = trim::trim_leading_semicolons(raw_groups, files, self.min_tokens);

        let t0 = std::time::Instant::now();
        let clone_groups =
            filtering::build_groups(raw_groups, files, self.min_lines, self.skip_local);
        let build_time = t0.elapsed();
        tracing::debug!(
            elapsed_us = build_time.as_micros(),
            final_groups = clone_groups.len(),
            "step6_build_groups"
        );

        let t0 = std::time::Instant::now();
        // The pipeline sets the family count after it groups the families.
        let stats = crate::duplicates::duplication_stats(
            &clone_groups,
            totals,
            crate::duplicates::CarriedCounters::default(),
        );
        let stats_time = t0.elapsed();
        tracing::debug!(elapsed_us = stats_time.as_micros(), "step7_compute_stats");

        trace_clone_detection_complete(
            &CloneDetectionTimings {
                rank: rank_time,
                concat: concat_time,
                suffix_array: sa_time,
                lcp: lcp_time,
                extract: extract_time,
                build: build_time,
                stats: stats_time,
            },
            totals.tokens,
            clone_groups.len(),
        );

        DuplicationReport {
            clone_groups,
            clone_families: vec![], // Populated by the caller after suppression filtering
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats,
        }
    }

    /// Run steps 1-5 (rank-reduce, concatenate, suffix array, LCP, extract)
    /// using the selected `(Symbol, Index)` width, dropping large detection
    /// buffers before group building and serialization.
    fn extract_raw_groups_typed<S: concatenation::ConcatSymbol, I: concatenation::SuffixIndex>(
        &self,
        files: &[FileData],
        focus_file_ids: Option<&[bool]>,
    ) -> Option<(
        Vec<extraction::RawGroup>,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
    )> {
        let (text, file_of, file_offsets, rank_time, concat_time) =
            rank_and_concatenate::<S, I>(files);
        if text.is_empty() {
            return None;
        }

        let t0 = std::time::Instant::now();
        let sa = suffix_array::build_suffix_array_typed::<S, I>(&text);
        let sa_time = t0.elapsed();
        tracing::debug!(
            elapsed_us = sa_time.as_micros(),
            n = text.len(),
            "step3_suffix_array"
        );

        let t0 = std::time::Instant::now();
        let lcp_arr = lcp::build_lcp_typed::<S, I>(&text, &sa);
        drop(text);
        let lcp_time = t0.elapsed();
        tracing::debug!(elapsed_us = lcp_time.as_micros(), "step4_lcp_array");

        let t0 = std::time::Instant::now();
        let raw_groups = extraction::extract_clone_groups(&extraction::CloneGroupExtractionInput {
            sa: &sa,
            lcp: &lcp_arr,
            file_of: &file_of,
            file_offsets: &file_offsets,
            min_tokens: self.min_tokens,
            files,
            focus_file_ids,
            may_have_boundaries: files_may_have_boundaries(files),
        });
        let extract_time = t0.elapsed();
        tracing::debug!(
            elapsed_us = extract_time.as_micros(),
            raw_groups = raw_groups.len(),
            "step5_extract_groups"
        );

        Some((
            raw_groups,
            rank_time,
            concat_time,
            sa_time,
            lcp_time,
            extract_time,
        ))
    }
}

/// Build the prepared clone-detection inputs (`FileData` vec, corpus totals,
/// optional focus-file id mask) from raw file data and emit the input trace.
fn build_detection_inputs(
    file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
    focus_files: Option<&FxHashSet<PathBuf>>,
    corpus_totals: Option<CorpusTotals>,
) -> (Vec<FileData>, CorpusTotals, Option<Vec<bool>>) {
    let files: Vec<FileData> = file_data
        .into_iter()
        .map(|(path, hashed_tokens, file_tokens)| {
            debug_assert_eq!(
                hashed_tokens.len(),
                file_tokens.tokens.len(),
                "one hash per token: the readers take the token at the index of its hash"
            );
            FileData {
                atomic_invocation_spans: file_tokens.atomic_invocation_spans.clone(),
                path,
                hashed_tokens,
                file_tokens,
            }
        })
        .collect();

    let totals = corpus_totals.unwrap_or_else(|| CorpusTotals {
        files: files.len(),
        lines: files.iter().map(|f| f.file_tokens.line_count).sum(),
        tokens: files.iter().map(|f| f.hashed_tokens.len()).sum(),
    });
    let focus_file_ids = focus_files.map(|focus| build_focus_file_ids(&files, focus));
    trace_clone_detection_input(
        totals.files,
        totals.tokens,
        totals.lines,
        focus_file_ids.as_deref(),
    );
    (files, totals, focus_file_ids)
}

/// Run the clone-detection front half (fused rank-reduction and sentinel
/// concatenation), returning the compact 32-bit text, file index maps, and
/// elapsed durations for the completion trace.
fn rank_and_concatenate<S: concatenation::ConcatSymbol, I: concatenation::SuffixIndex>(
    files: &[FileData],
) -> (
    Vec<S>,
    Vec<I>,
    Vec<usize>,
    std::time::Duration,
    std::time::Duration,
) {
    let t0 = std::time::Instant::now();
    let (mut text, file_of, file_offsets, unique_ranks) =
        concatenation::rank_and_concatenate_typed::<S, I>(files);
    let rank_time = t0.elapsed();
    tracing::debug!(
        elapsed_us = rank_time.as_micros(),
        unique_ranks,
        "step1_rank_reduce"
    );

    let t0 = std::time::Instant::now();
    if files_may_have_boundaries(files) {
        boundary::isolate_boundaries(&mut text, files, &file_offsets);
    }
    let concat_time = t0.elapsed();
    tracing::debug!(
        elapsed_us = concat_time.as_micros(),
        concat_len = text.len(),
        "step2_concatenate"
    );

    (text, file_of, file_offsets, rank_time, concat_time)
}

struct CloneDetectionTimings {
    rank: std::time::Duration,
    concat: std::time::Duration,
    suffix_array: std::time::Duration,
    lcp: std::time::Duration,
    extract: std::time::Duration,
    build: std::time::Duration,
    stats: std::time::Duration,
}

fn build_focus_file_ids(files: &[FileData], focus_files: &FxHashSet<PathBuf>) -> Vec<bool> {
    let normalized: rustc_hash::FxHashSet<std::path::PathBuf> = focus_files
        .iter()
        .map(|p| dunce::simplified(p).to_path_buf())
        .collect();
    files
        .iter()
        .map(|file| normalized.contains(dunce::simplified(&file.path)))
        .collect()
}

#[derive(Clone, Copy)]
struct BoundarySummary {
    is_component_heavy: bool,
    has_any_boundary: bool,
}

fn summarize_boundaries(files: &[FileData]) -> BoundarySummary {
    let mut files_with_tokens = 0_usize;
    let mut files_with_boundaries = 0_usize;

    for file in files {
        if file.hashed_tokens.is_empty() {
            continue;
        }

        files_with_tokens += 1;
        if file_has_boundary(file) {
            files_with_boundaries += 1;
        }
    }

    BoundarySummary {
        is_component_heavy: files_with_tokens > 0
            && (files_with_boundaries as f64 / files_with_tokens as f64)
                >= ROLLING_BOUNDARY_FALLBACK_FILE_RATIO,
        has_any_boundary: files_with_boundaries > 0,
    }
}

fn file_has_boundary(file: &FileData) -> bool {
    (0..file.hashed_tokens.len()).any(|index| {
        file.file_tokens
            .tokens
            .get(index)
            .is_some_and(|source| matches!(source.kind, TokenKindRef::Boundary(_)))
    })
}

fn files_may_have_boundaries(files: &[FileData]) -> bool {
    files.iter().any(file_may_have_boundaries)
}

fn file_may_have_boundaries(file: &FileData) -> bool {
    matches!(
        file.path
            .extension()
            .and_then(|extension| extension.to_str()),
        Some("astro" | "css" | "less" | "sass" | "scss" | "svelte" | "vue")
    )
}

fn trace_clone_detection_input(
    total_files: usize,
    total_tokens: usize,
    total_lines: usize,
    focus_file_ids: Option<&[bool]>,
) {
    tracing::debug!(
        total_files,
        total_tokens,
        total_lines,
        focused_files =
            focus_file_ids.map_or(0, |ids| ids.iter().filter(|&&is_focus| is_focus).count()),
        "clone detection input"
    );
}

fn trace_clone_detection_complete(
    timings: &CloneDetectionTimings,
    total_tokens: usize,
    clone_groups: usize,
) {
    tracing::info!(
        total_us = (timings.rank
            + timings.concat
            + timings.suffix_array
            + timings.lcp
            + timings.extract
            + timings.build
            + timings.stats)
            .as_micros(),
        rank_us = timings.rank.as_micros(),
        sa_us = timings.suffix_array.as_micros(),
        lcp_us = timings.lcp.as_micros(),
        extract_us = timings.extract.as_micros(),
        build_us = timings.build.as_micros(),
        stats_us = timings.stats.as_micros(),
        total_tokens,
        clone_groups,
        "clone detection complete"
    );
}

/// Create an empty report when there are no files to analyze.
const fn empty_report(totals: CorpusTotals) -> DuplicationReport {
    DuplicationReport {
        clone_groups: Vec::new(),
        clone_families: Vec::new(),
        mirrored_directories: Vec::new(),
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: totals.files,
            files_with_clones: 0,
            total_lines: totals.lines,
            duplicated_lines: 0,
            total_tokens: totals.tokens,
            duplicated_tokens: 0,
            clone_groups: 0,
            clone_families: 0,
            clone_instances: 0,
            duplication_percentage: 0.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    }
}
