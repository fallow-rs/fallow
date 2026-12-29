//! Suffix Array + LCP based clone detection engine.
//!
//! Uses a linear-time SA-IS (suffix array by induced sorting) construction
//! followed by an O(N) LCP scan. This avoids quadratic pairwise comparisons
//! and naturally finds all maximal clones in a single linear pass.

mod boundary;
mod candidates;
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

use rustc_hash::FxHashSet;

use super::normalize::HashedToken;
use super::token_stream::{ExactKind, ExactTokens};
use super::tokenize::FileTokens;
use super::types::{DuplicationReport, DuplicationStats};
use super::{TokenDetail, TokenizedFile};
use crate::duplication::CorpusTotals;

const ROLLING_DETECTOR_ENV: &str = "FALLOW_DUPLICATION_ROLLING";
const ROLLING_BOUNDARY_FALLBACK_FILE_RATIO: f64 = 0.20;

/// Data for a single file being analyzed.
#[cfg_attr(test, derive(Clone))]
struct FileData {
    path: PathBuf,
    hashed_tokens: Vec<HashedToken>,
    file_tokens: FileTokens,
    exact: Option<ExactTokens>,
    source_digest: Option<super::SourceDigest>,
}

impl FileData {
    fn token_count(&self) -> usize {
        self.exact.as_ref().map_or_else(
            || self.file_tokens.tokens.len(),
            |tokens| tokens.kinds.len(),
        )
    }

    fn kind(&self, index: usize) -> Option<ExactKind> {
        match &self.exact {
            Some(tokens) => tokens.kinds.get(index).copied(),
            None => self.file_tokens.tokens.exact_kind(index),
        }
    }

    fn span(&self, index: usize) -> Option<oxc_span::Span> {
        match &self.exact {
            Some(tokens) => tokens.spans.get(index),
            None => self.file_tokens.tokens.span_at(index),
        }
    }
}

impl From<(PathBuf, Vec<HashedToken>, FileTokens)> for FileData {
    fn from((path, hashed_tokens, file_tokens): (PathBuf, Vec<HashedToken>, FileTokens)) -> Self {
        Self {
            path,
            hashed_tokens,
            file_tokens,
            exact: None,
            source_digest: None,
        }
    }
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
        self.detect_inner(
            file_data.into_iter().map(FileData::from).collect(),
            None,
            None,
        )
    }

    /// Report each clone group that touches a focus file.
    ///
    /// The detector first selects groups across all files. A longer group in
    /// unchanged files can cover some instances of a shorter group.
    ///
    /// The statistics count only the supplied files. The pipeline passes
    /// the totals before the shingle filter to `detect_tokenized`.
    pub fn detect_touching_files(
        &self,
        file_data: Vec<(PathBuf, Vec<HashedToken>, FileTokens)>,
        focus_files: &FxHashSet<PathBuf>,
    ) -> DuplicationReport {
        let mut report = self.detect(file_data);
        retain_touching_files(&mut report, focus_files);
        report
    }

    /// Only the separate check for stale markers can limit the suffix scan.
    /// A report needs all groups for the token and line coverage checks.
    pub(super) fn detect_tokenized(
        &self,
        file_data: Vec<TokenizedFile>,
        marker_files: Option<&FxHashSet<PathBuf>>,
        corpus_totals: Option<CorpusTotals>,
    ) -> DuplicationReport {
        let files = file_data
            .into_iter()
            .map(|file| {
                let exact = match file.detail {
                    TokenDetail::Exact(tokens) => {
                        debug_assert_eq!(self.consistency_scope, ConsistencyScope::Disabled);
                        Some(tokens)
                    }
                    TokenDetail::Full => None,
                    TokenDetail::Deferred(_) => {
                        unreachable!("hydrate deferred files before detection")
                    }
                };
                FileData {
                    path: file.path,
                    hashed_tokens: file.hashed_tokens,
                    file_tokens: file.file_tokens,
                    exact,
                    source_digest: file.source_digest,
                }
            })
            .collect();
        self.detect_inner(files, marker_files, corpus_totals)
    }

    fn detect_inner(
        &self,
        mut files: Vec<FileData>,
        focus_files: Option<&FxHashSet<PathBuf>>,
        corpus_totals: Option<CorpusTotals>,
    ) -> DuplicationReport {
        let _span = tracing::info_span!("clone_detect").entered();

        if files.is_empty() || self.min_tokens == 0 {
            return empty_report(corpus_totals.unwrap_or(CorpusTotals {
                files: 0,
                lines: 0,
                tokens: 0,
            }));
        }

        debug_assert!(
            files
                .iter()
                .all(|file| file.hashed_tokens.len() == file.token_count()),
            "each token needs exactly one hash"
        );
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
        self.run_clone_pipeline(&mut files, totals, focus_file_ids.as_deref())
    }

    /// Run the timed clone-detection pipeline (rank, concatenate, suffix array,
    /// LCP, extract, build, stats) over prepared inputs and assemble the report.
    fn run_clone_pipeline(
        &self,
        files: &mut [FileData],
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

        if concatenation::can_use_compact_indices(files) {
            self.run_suffix_pipeline::<u32>(files, totals, focus_file_ids)
        } else {
            self.run_suffix_pipeline::<usize>(files, totals, focus_file_ids)
        }
    }

    fn run_suffix_pipeline<I: concatenation::SuffixIndex>(
        &self,
        files: &mut [FileData],
        totals: CorpusTotals,
        focus_file_ids: Option<&[bool]>,
    ) -> DuplicationReport {
        let Some((raw_groups, rank_time, concat_time, sa_time, lcp_time, extract_time)) =
            self.extract_raw_groups_typed::<I>(files, focus_file_ids)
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
        let stats = crate::duplication::duplication_stats(
            &clone_groups,
            totals,
            crate::duplication::CarriedCounters::default(),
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
            near_clone_groups: Vec::new(),
            clone_families: vec![], // Populated by the caller after suppression filtering
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats,
            test_harness_profile: None,
        }
    }

    /// Run steps 1-5 (rank-reduce, concatenate, suffix array, LCP, extract)
    /// with the selected index width, dropping large detection
    /// buffers before group building and serialization.
    fn extract_raw_groups_typed<I: concatenation::SuffixIndex>(
        &self,
        files: &mut [FileData],
        focus_file_ids: Option<&[bool]>,
    ) -> Option<(
        candidates::Candidates<I>,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
        std::time::Duration,
    )> {
        let t0 = std::time::Instant::now();
        let boundaries = if files_may_have_boundaries(files) {
            boundary::positions(files)
        } else {
            Vec::new()
        };
        let concat_time = t0.elapsed();

        let t0 = std::time::Instant::now();
        let (text, index, alphabet) =
            concatenation::rank_and_concatenate_typed::<I>(files, &boundaries);
        let rank_time = t0.elapsed();
        let n = text.len() - 1;
        if n == 0 {
            return None;
        }
        let unique_ranks = alphabet - files.len() - boundaries.len();
        let has_boundaries = !boundaries.is_empty();
        drop(boundaries);
        tracing::debug!(
            elapsed_us = rank_time.as_micros(),
            unique_ranks,
            "step1_rank_reduce"
        );
        tracing::debug!(
            elapsed_us = concat_time.as_micros(),
            concat_len = n,
            "step2_concatenate"
        );

        let t0 = std::time::Instant::now();
        let suffixes = suffix_array::build_suffix_array_typed(&text, alphabet);
        let sa = &suffixes[1..];
        let sa_time = t0.elapsed();
        tracing::debug!(elapsed_us = sa_time.as_micros(), n, "step3_suffix_array");

        let t0 = std::time::Instant::now();
        let plcp = lcp::build_plcp(&text, sa);
        let lcp_time = t0.elapsed();
        tracing::debug!(elapsed_us = lcp_time.as_micros(), "step4_lcp_array");

        let t0 = std::time::Instant::now();
        let raw_groups = extraction::extract_clone_groups(&extraction::CloneGroupExtractionInput {
            sa,
            plcp: &plcp,
            text: &text,
            index: &index,
            min_tokens: self.min_tokens,
            files,
            focus_file_ids,
            may_have_boundaries: has_boundaries,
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

pub(super) fn retain_touching_files(
    report: &mut DuplicationReport,
    focus_files: &FxHashSet<PathBuf>,
) {
    use crate::changed_files::{ChangedPathScope, NormalizedChangedFiles};

    let focus = NormalizedChangedFiles::new(focus_files);
    let before = report.clone_groups.len();
    report.retain_groups(|group| {
        group
            .instances
            .iter()
            .any(|instance| focus.contains(&instance.file))
    });
    if report.clone_groups.len() != before {
        report.stats = crate::duplication::recompute_stats(report);
    }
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
    (0..file.token_count()).any(|index| file.kind(index) == Some(ExactKind::Boundary))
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
        near_clone_groups: Vec::new(),
        clone_families: Vec::new(),
        mirrored_directories: Vec::new(),
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        test_harness_profile: None,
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
