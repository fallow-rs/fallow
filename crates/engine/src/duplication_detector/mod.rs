//! Code duplication / clone detection module.
//!
//! This module implements suffix array + LCP based clone detection
//! for TypeScript/JavaScript source files. It supports multiple detection
//! modes from strict (exact matches only) to semantic (structure-aware
//! matching that ignores identifier names and literal values).

mod cache;
#[cfg(test)]
mod clone_edge_tests;
pub mod deepdive;
pub mod detect;
pub mod families;
mod location;
mod near;
/// Token normalization and rolling-hash computation for detection modes that
/// ignore identifier names and literal values.
pub mod normalize;
mod range_mask;
#[cfg(test)]
mod range_tests;
mod shared_parse;
mod shingle_filter;
#[cfg(test)]
mod stale_marker_tests;
mod stale_markers;
pub mod token_stream;
pub mod token_types;
mod token_visitor;
/// AST-based tokenization of source files into normalized token streams.
pub mod tokenize;
pub mod types;
#[cfg(test)]
mod unicode_span_oracle;

use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use globset::{GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use cache::{TokenCache, TokenCacheEntry, TokenCacheMode};
pub use deepdive::{
    CloneFingerprintKey, CloneFingerprintSet, FINGERPRINT_PREFIX, clone_fingerprint,
    clone_fingerprints, dominant_identifier, group_refactoring_suggestion,
    is_unparsed_collision_key,
};
use detect::CloneDetector;
use normalize::normalize_and_hash_resolved;
pub use shared_parse::SharedParseTokens;
use tokenize::{tokenize_file, tokenize_file_cross_language};
#[cfg(test)]
pub use types::DetectionMode;
pub use types::{DefaultIgnoreSkipCount, DefaultIgnoreSkips, DuplicatesConfig, DuplicationReport};

use crate::discover::DiscoveredFile;
use crate::results::DuplicationAnalysis;
use crate::suppress::{self, IssueKind, Suppression};

/// Built-in duplicates ignores for generated framework, tool, and test output.
///
/// These are engine policy defaults, not config-file defaults: `duplicates.ignore`
/// stays empty in round-tripped configs, while the analyzer merges these patterns
/// unless `duplicates.ignoreDefaults` is set to `false`.
pub const DUPES_DEFAULT_IGNORES: &[&str] = &[
    "**/.next/**",
    "**/.nuxt/**",
    "**/.svelte-kit/**",
    "**/.turbo/**",
    "**/.parcel-cache/**",
    "**/.vite/**",
    "**/.cache/**",
    "**/out/**",
    "**/storybook-static/**",
    "**/*.test.*",
    "**/*.spec.*",
    "**/__tests__/**",
    "**/__mocks__/**",
];

#[derive(Clone)]
pub(super) struct TokenizedFile {
    path: PathBuf,
    hashed_tokens: Vec<normalize::HashedToken>,
    file_tokens: tokenize::FileTokens,
    metadata: Option<std::fs::Metadata>,
    cache_hit: bool,
    suppressions: Vec<Suppression>,
    range_problems: Vec<fallow_types::suppress::RangeMarkerProblem>,
    /// A `fallow-ignore-file` marker hides the file from clone detection.
    /// The file stays in the token data for the stale-marker check.
    file_suppressed: bool,
}

/// The result of tokenizing one file for clone detection.
enum TokenizeOutcome {
    Tokenized(Box<TokenizedFile>),
    /// A file too small to hold a clone, with its `code-duplication`
    /// markers. Each of those markers is stale.
    TooSmall(PathBuf, Vec<Suppression>),
}

/// The tokenized corpus of one run.
struct TokenizedCorpus {
    files: Vec<TokenizedFile>,
    small_files: Vec<(PathBuf, Vec<Suppression>)>,
    totals: crate::duplicates::CorpusTotals,
}

struct IgnoreSet {
    all: GlobSet,
    defaults: Vec<&'static str>,
}

enum IgnoreMatch {
    Default(usize),
    User,
}

impl IgnoreSet {
    fn match_path(&self, path: &Path, matches: &mut Vec<usize>) -> Option<IgnoreMatch> {
        self.all.matches_into(path, matches);
        let first = matches.first().copied()?;
        if first < self.defaults.len() {
            Some(IgnoreMatch::Default(first))
        } else {
            Some(IgnoreMatch::User)
        }
    }
}

struct DuplicationTokenizeContext<'a> {
    root: &'a Path,
    config: &'a DuplicatesConfig,
    extra_ignores: Option<&'a IgnoreSet>,
    default_skip_counts: &'a [AtomicUsize],
    token_cache: Option<&'a TokenCache>,
    token_cache_mode: TokenCacheMode,
    normalization: fallow_config::ResolvedNormalization,
    strip_types: bool,
    skip_imports: bool,
    shared_parse: Option<&'a SharedParseTokens>,
}

#[derive(Clone, Copy)]
struct TokenizeCorpusInput<'a> {
    root: &'a Path,
    files: &'a [DiscoveredFile],
    config: &'a DuplicatesConfig,
    extra_ignores: Option<&'a IgnoreSet>,
    default_skip_counts: &'a [AtomicUsize],
    cache_root: Option<&'a Path>,
    shared_parse: Option<&'a SharedParseTokens>,
}

/// Run duplication detection on the given files.
///
/// This is the main entry point for the duplication analysis. It:
/// 1. Reads and tokenizes all source files in parallel
/// 2. Normalizes tokens according to the detection mode
/// 3. Runs suffix array + LCP clone detection
/// 4. Groups clone instances into families with refactoring suggestions
/// 5. Applies inline suppression filters
pub fn find_duplicates(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicatesConfig,
) -> DuplicationReport {
    detect_duplicates(root, files, config, None, None).report
}

/// Tokenize the corpus for duplication detection: resolves normalization and
/// cache config, tokenizes files (writing the token cache when enabled), and
/// returns the per-file token data alongside the corpus totals.
///
/// The totals leave out the files that a `fallow-ignore-file` marker hides.
fn tokenize_corpus_for_duplicates(input: TokenizeCorpusInput<'_>) -> TokenizedCorpus {
    let (files, config) = (input.files, input.config);
    let normalization =
        fallow_config::ResolvedNormalization::resolve(config.mode, &config.normalization);

    let (strip_types, skip_imports) = (config.cross_language, config.ignore_imports);

    tracing::debug!(
        ignore_imports = skip_imports,
        "duplication tokenization config"
    );

    let token_cache_mode = TokenCacheMode::new(normalization, strip_types, skip_imports);
    let cache_root = input
        .cache_root
        .filter(|_| files.len() >= config.min_corpus_size_for_token_cache);
    let token_cache = cache_root.map(|cache_root| {
        TokenCache::load(
            cache_root,
            &fallow_types::path_guard::cache_write_base(input.root, cache_root),
        )
    });

    let shared_parse = input.shared_parse.filter(|shared| shared.serves(config));
    let read_started_ns = shared_parse.map_or_else(
        fallow_types::source_fingerprint::now_ns,
        SharedParseTokens::read_started_ns,
    );
    let (file_data, small_files) = tokenize_duplication_files(
        files,
        &DuplicationTokenizeContext {
            root: input.root,
            config,
            extra_ignores: input.extra_ignores,
            default_skip_counts: input.default_skip_counts,
            token_cache: token_cache.as_ref(),
            token_cache_mode,
            normalization,
            strip_types,
            skip_imports,
            shared_parse,
        },
    );

    if let (Some(cache_root), Some(cache)) = (cache_root, token_cache) {
        save_duplication_token_cache(
            cache_root,
            cache,
            files,
            &file_data,
            TokenCacheWrite {
                mode: token_cache_mode,
                read_started_ns,
            },
        );
    }

    tracing::info!(
        files = file_data.len(),
        "tokenized files for duplication analysis"
    );

    let detected = || file_data.iter().filter(|file| !file.file_suppressed);
    let totals = crate::duplicates::CorpusTotals {
        files: detected().count(),
        lines: detected().map(|file| file.file_tokens.line_count).sum(),
        tokens: detected().map(|file| file.hashed_tokens.len()).sum(),
    };
    TokenizedCorpus {
        files: file_data,
        small_files,
        totals,
    }
}

/// Run clone detection over tokenized files, then apply suppression and
/// min-occurrence filters, family grouping, mirrored-directory detection, and
/// final sorting.
fn detect_and_postprocess(
    root: &Path,
    config: &DuplicatesConfig,
    corpus: TokenizedCorpus,
    focus_files: Option<&FxHashSet<PathBuf>>,
) -> (DuplicationReport, Vec<crate::duplicates::IgnoredCloneGroup>) {
    let TokenizedCorpus {
        files: mut file_data,
        small_files,
        totals: corpus_totals,
    } = corpus;
    // Before the range mask and the drop of the files that a file marker hides.
    let stale_check =
        stale_markers::StaleMarkerCheck::prepare(&file_data, &small_files, focus_files, config);
    file_data.retain(|file| !file.file_suppressed);
    let suppressions_by_file: FxHashMap<PathBuf, Vec<Suppression>> = file_data
        .iter()
        .filter(|file| !file.suppressions.is_empty())
        .map(|file| (file.path.clone(), file.suppressions.clone()))
        .collect();
    let ranges_by_file = range_mask::ranges_by_file(&file_data);
    range_mask::mask_range_tokens(&mut file_data);
    let mut range_report = DuplicationReport::default();
    range_mask::collect_problems(&mut range_report, &file_data);
    if let Some(focus_files) = focus_files {
        range_report
            .range_marker_problems
            .retain(|finding| focus_files.contains(&finding.path));
    }
    let mut near_result = config.near.then(|| {
        near::detect_near_clones(&near::NearDetectionInput {
            files: &file_data,
            min_tokens: config.min_tokens,
            min_lines: config.min_lines,
            skip_local: config.skip_local,
            focus_files,
        })
    });

    if file_data.len() >= config.min_corpus_size_for_shingle_filter {
        if let Some(focus_files) = focus_files {
            shingle_filter::filter_to_focus_candidates(
                &mut file_data,
                focus_files,
                config.min_tokens,
            );
        } else {
            shingle_filter::filter_to_duplicate_candidates(&mut file_data, config.min_tokens);
        }
    }

    let detector_data: Vec<(PathBuf, Vec<normalize::HashedToken>, tokenize::FileTokens)> =
        file_data
            .into_iter()
            .map(|file| (file.path, file.hashed_tokens, file.file_tokens))
            .collect();

    let normalization =
        fallow_config::ResolvedNormalization::resolve(config.mode, &config.normalization);
    let detector = CloneDetector::new(config.min_tokens, config.min_lines, config.skip_local)
        .with_consistent_identifiers(normalization.consistent_identifiers);
    let mut report = if let Some(focus_files) = focus_files {
        detector.detect_touching_files_with_totals(detector_data, focus_files, corpus_totals)
    } else {
        detector.detect_with_totals(detector_data, corpus_totals)
    };

    if let Some(result) = near_result.as_mut() {
        near::suppress_exact_covered_near_groups(&mut result.clone_groups, &report.clone_groups);
        report.clone_groups.extend(
            result
                .clone_groups
                .drain(..)
                .map(near::NearCloneGroup::into_clone_group),
        );
        report.stats.near_candidates_skipped = result.skipped_candidates;
        report.stats = crate::duplicates::recompute_stats(&report);
    }

    report.stale_suppressions = stale_check.finish(&report.clone_groups, &detector, config);

    if !ranges_by_file.is_empty() {
        range_mask::drop_instances_in_ranges(&mut report, &ranges_by_file);
        report.stats = crate::duplicates::recompute_stats(&report);
    }
    report.range_marker_problems = range_report.range_marker_problems;

    if !suppressions_by_file.is_empty() {
        apply_line_suppressions(&mut report, &suppressions_by_file);
        report.stats = crate::duplicates::recompute_stats(&report);
    }

    // Before the `ignoredClones` filter, so a hidden group keeps its tag.
    location::tag_locations(&mut report, root, config);
    let ignored = apply_ignored_clones_filter(&mut report, &config.ignored_clones);
    if location::apply_test_minimums(&mut report, config) {
        report.stats = crate::duplicates::recompute_stats(&report);
    }
    apply_min_occurrences_filter(&mut report, config.min_occurrences);
    // Families copy their groups, so mark the instances before the copy.
    mark_symlinked_instances(&mut report, root);

    report.clone_families = families::group_into_families(&report.clone_groups, root);
    report.mirrored_directories =
        families::detect_mirrored_directories(&report.clone_families, root);
    report.stats.clone_families = report.clone_families.len();
    report.sort();
    (report, ignored)
}

/// Whether `path` is a symlink, or lies under a symlinked directory, below
/// `root`. Components of `root` itself are not checked, so a project that is
/// opened through a symlinked path (for example `/tmp` on macOS) is not
/// affected.
fn is_symlinked_path(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    relative.components().any(|component| {
        current.push(component);
        std::fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink())
    })
}

/// Set `is_symlink` on each clone instance, as [`is_symlinked_path`] decides.
///
/// The instances of a report share most of their directories, so each path
/// below the root gets one `lstat` call, not one call for each file under it.
fn mark_symlinked_instances(report: &mut DuplicationReport, root: &Path) {
    let mut symlinked_files: FxHashMap<PathBuf, bool> = FxHashMap::default();
    let mut symlinked_components: FxHashMap<PathBuf, bool> = FxHashMap::default();
    for instance in report
        .clone_groups
        .iter_mut()
        .flat_map(|group| group.instances.iter_mut())
    {
        instance.is_symlink = *symlinked_files
            .entry(instance.file.clone())
            .or_insert_with(|| {
                is_symlinked_path_cached(root, &instance.file, &mut symlinked_components)
            });
    }
}

/// [`is_symlinked_path`] with a memo of the symlink state of each path below
/// the root.
fn is_symlinked_path_cached(
    root: &Path,
    path: &Path,
    symlinked_components: &mut FxHashMap<PathBuf, bool>,
) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    let mut current = root.to_path_buf();
    relative.components().any(|component| {
        current.push(component);
        if let Some(&is_symlink) = symlinked_components.get(&current) {
            return is_symlink;
        }
        let is_symlink = std::fs::symlink_metadata(&current)
            .is_ok_and(|metadata| metadata.file_type().is_symlink());
        symlinked_components.insert(current.clone(), is_symlink);
        is_symlink
    })
}

/// Remove the groups that `ignored` names, and return them with the key that
/// hid each one.
fn apply_ignored_clones_filter(
    report: &mut DuplicationReport,
    ignored: &[String],
) -> Vec<crate::duplicates::IgnoredCloneGroup> {
    if ignored.is_empty() || report.clone_groups.is_empty() {
        return Vec::new();
    }

    let ignored = ignored.iter().map(String::as_str).collect::<FxHashSet<_>>();
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let mut hidden = Vec::new();
    for group in std::mem::take(&mut report.clone_groups) {
        let key = fingerprints.ignored_clone_key_for_group(&group);
        if ignored.contains(key.as_str()) {
            hidden.push(crate::duplicates::IgnoredCloneGroup { key, group });
        } else {
            report.clone_groups.push(group);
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

/// Run duplication detection with optional focus files and token cache.
///
/// With `focus_files`, all files stay in the matching corpus, but the report
/// keeps only clone groups that touch a focus file. This keeps changed-file
/// versus unchanged-file matches for diff-scoped audit runs. With
/// `cache_root`, the persistent token cache is used.
pub fn detect_duplicates(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicatesConfig,
    focus_files: Option<&FxHashSet<PathBuf>>,
    cache_root: Option<&Path>,
) -> DuplicationAnalysis {
    detect_duplicates_sharing_parse(root, files, config, focus_files, cache_root, None)
}

/// [`detect_duplicates`] that takes the tokens of a file from `shared_parse`
/// when the token cache has no entry for it.
pub fn detect_duplicates_sharing_parse(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicatesConfig,
    focus_files: Option<&FxHashSet<PathBuf>>,
    cache_root: Option<&Path>,
    shared_parse: Option<&SharedParseTokens>,
) -> DuplicationAnalysis {
    let _span = tracing::info_span!("find_duplicates").entered();

    let extra_ignores = build_ignore_set(config);
    let default_skip_counts = extra_ignores
        .as_ref()
        .map(|ignores| {
            std::iter::repeat_with(|| AtomicUsize::new(0))
                .take(ignores.defaults.len())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let corpus = tokenize_corpus_for_duplicates(TokenizeCorpusInput {
        root,
        files,
        config,
        extra_ignores: extra_ignores.as_ref(),
        default_skip_counts: &default_skip_counts,
        cache_root,
        shared_parse,
    });

    let (report, ignored_clone_groups) = detect_and_postprocess(root, config, corpus, focus_files);

    let default_ignore_skips =
        build_default_ignore_skips(extra_ignores.as_ref(), &default_skip_counts);

    DuplicationAnalysis {
        report,
        default_ignore_skips,
        ignored_clone_groups,
    }
}

/// Tokenize the files, and keep the `code-duplication` markers of the files
/// too small to hold a clone.
fn tokenize_duplication_files(
    files: &[DiscoveredFile],
    ctx: &DuplicationTokenizeContext<'_>,
) -> (Vec<TokenizedFile>, Vec<(PathBuf, Vec<Suppression>)>) {
    let outcomes: Vec<TokenizeOutcome> = files
        .par_iter()
        .filter_map(|file| tokenize_duplication_file(file, ctx))
        .collect();
    let mut tokenized = Vec::with_capacity(outcomes.len());
    let mut small = Vec::new();
    for outcome in outcomes {
        match outcome {
            TokenizeOutcome::Tokenized(file) => tokenized.push(*file),
            TokenizeOutcome::TooSmall(path, markers) => small.push((path, markers)),
        }
    }
    (tokenized, small)
}

fn tokenize_duplication_file(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
) -> Option<TokenizeOutcome> {
    if should_skip_duplicate_file(file, ctx) {
        return None;
    }

    let metadata = std::fs::metadata(&file.path).ok()?;
    let cached_entry = ctx
        .token_cache
        .and_then(|cache| cache.get(&file.path, &metadata, ctx.token_cache_mode));
    let cache_hit = cached_entry.is_some();
    let cached_entry = cached_entry.or_else(|| ctx.shared_parse?.take(&file.path));
    let (mut entry, suppressions) = duplication_token_cache_entry(file, ctx, cached_entry)?;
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
        metadata: Some(metadata),
        cache_hit,
        suppressions,
        range_problems,
        file_suppressed,
    })))
}

fn should_skip_duplicate_file(file: &DiscoveredFile, ctx: &DuplicationTokenizeContext<'_>) -> bool {
    if ctx.config.ignore_symlinks && is_symlinked_path(ctx.root, &file.path) {
        return true;
    }
    let relative = file.path.strip_prefix(ctx.root).unwrap_or(&file.path);
    let Some(ignores) = ctx.extra_ignores else {
        return false;
    };
    let mut matches = Vec::new();
    match ignores.match_path(relative, &mut matches) {
        Some(IgnoreMatch::Default(index)) => {
            ctx.default_skip_counts[index].fetch_add(1, Ordering::Relaxed);
            true
        }
        Some(IgnoreMatch::User) => true,
        None => false,
    }
}

fn duplication_token_cache_entry(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
    cached_entry: Option<TokenCacheEntry>,
) -> Option<(TokenCacheEntry, Vec<Suppression>)> {
    if let Some(entry) = cached_entry {
        let suppressions = entry.suppressions.clone();
        return Some((entry, suppressions));
    }

    let raw = std::fs::read_to_string(&file.path).ok()?;
    let source = without_byte_order_mark(&raw);
    let file_tokens = tokenize_duplication_source(file, ctx, source);
    let entry = token_cache_entry(source, file_tokens, ctx.normalization);
    let suppressions = entry.suppressions.clone();
    Some((entry, suppressions))
}

/// The token cache entry of `source`: the tokens, their hashes, and the
/// suppression markers outside string literals.
fn token_cache_entry(
    source: &str,
    file_tokens: tokenize::FileTokens,
    normalization: fallow_config::ResolvedNormalization,
) -> TokenCacheEntry {
    let mut parsed = fallow_extract::suppress::scan_suppressions_from_source(source);
    range_mask::drop_markers_in_strings(&mut parsed, &file_tokens);
    let hashed_tokens = normalize_and_hash_resolved(&file_tokens.tokens, normalization);
    TokenCacheEntry {
        hashed_tokens,
        file_tokens,
        suppressions: parsed.suppressions,
        range_problems: parsed.range_problems,
    }
}

/// The source without its leading UTF-8 byte order mark.
///
/// Clone lines and columns count from the end of the mark, as the extraction
/// spans and the editor buffer do. Only the first U+FEFF is the mark: a
/// second U+FEFF is source text.
fn without_byte_order_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

fn tokenize_duplication_source(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
    source: &str,
) -> tokenize::FileTokens {
    if ctx.strip_types {
        tokenize_file_cross_language(&file.path, source, true, ctx.skip_imports)
    } else {
        tokenize_file(&file.path, source, ctx.skip_imports)
    }
}

/// How the token cache stores the tokens of one run.
#[derive(Clone, Copy)]
struct TokenCacheWrite {
    mode: TokenCacheMode,
    /// The time before the run took file metadata and read sources.
    read_started_ns: u64,
}

fn save_duplication_token_cache(
    cache_root: &Path,
    mut cache: TokenCache,
    files: &[DiscoveredFile],
    file_data: &[TokenizedFile],
    write: TokenCacheWrite,
) {
    for file in file_data {
        let Some(metadata) = &file.metadata else {
            continue;
        };
        if file.cache_hit {
            cache.refresh_fingerprint(&file.path, metadata, write.read_started_ns);
        } else {
            cache.insert(
                &file.path,
                metadata,
                write.read_started_ns,
                write.mode,
                &cache::TokenPayload {
                    hashed_tokens: &file.hashed_tokens,
                    file_tokens: &file.file_tokens,
                    suppressions: &file.suppressions,
                    range_problems: &file.range_problems,
                },
            );
        }
    }
    cache.retain_paths(files);
    match cache.save_if_dirty() {
        Ok(true) => {
            tracing::debug!(cache_root = %cache_root.display(), "saved duplication token cache");
        }
        Ok(false) => {
            tracing::debug!(cache_root = %cache_root.display(), "duplication token cache unchanged");
        }
        Err(err) => tracing::warn!("Failed to save duplication token cache: {err}"),
    }
}

/// Drop clone groups with fewer than `min` instances and record the count on
/// the stats block. The detector already guarantees `>= 2`, so this is a
/// no-op when `min <= 2`.
///
/// Stats split: `clone_groups` and `clone_instances` are recomputed
/// post-filter so they match the serialized array length (a CI consumer
/// reading `stats.clone_groups` and iterating `clone_groups[]` sees the same
/// count). `duplication_percentage`, `duplicated_lines`, `duplicated_tokens`,
/// and `files_with_clones` stay pre-filter so the percentage math (lines /
/// total) stays consistent and `threshold` gates / trend lines don't shift
/// when the filter changes. The hidden count is disclosed in
/// `clone_groups_below_min_occurrences`. The surviving groups feed every
/// downstream step (families, mirrored dirs, --top, baseline, changed-since,
/// workspace scoping) so there's a single source of truth.
fn apply_min_occurrences_filter(report: &mut DuplicationReport, min: usize) {
    if min <= 2 {
        return;
    }
    let before = report.clone_groups.len();
    report
        .clone_groups
        .retain(|group| group.instances.len() >= min);
    let hidden = before - report.clone_groups.len();
    if hidden == 0 {
        return;
    }
    report.stats.clone_groups_below_min_occurrences = hidden;
    report.stats.clone_groups = report.clone_groups.len();
    report.stats.clone_instances = report.clone_groups.iter().map(|g| g.instances.len()).sum();
}

/// Filter out clone instances that are suppressed by line-level comments.
#[expect(
    clippy::cast_possible_truncation,
    reason = "line numbers are bounded by source size"
)]
fn apply_line_suppressions(
    report: &mut DuplicationReport,
    suppressions_by_file: &FxHashMap<PathBuf, Vec<Suppression>>,
) {
    report.clone_groups.retain_mut(|group| {
        let before = group.instances.len();
        group.instances.retain(|instance| {
            if let Some(supps) = suppressions_by_file.get(&instance.file) {
                for line in instance.start_line..=instance.end_line {
                    if suppress::is_suppressed(supps, line as u32, IssueKind::CodeDuplication) {
                        return false;
                    }
                }
            }
            true
        });
        if group.instances.len() < 2 {
            return false;
        }
        if group.instances.len() != before {
            near::refresh_near_group_metrics(group);
        }
        true
    });
}

/// Build a merged ignore set from built-in and user-provided duplicates ignores.
#[expect(
    clippy::expect_used,
    reason = "duplicate ignore globs are validated before clone detection"
)]
fn build_ignore_set(config: &DuplicatesConfig) -> Option<IgnoreSet> {
    if !config.ignore_defaults && config.ignore.is_empty() {
        return None;
    }

    let mut builder = GlobSetBuilder::new();
    let mut defaults = Vec::new();

    if config.ignore_defaults {
        for pattern in DUPES_DEFAULT_IGNORES {
            let glob = fallow_config::compile_path_glob(pattern)
                .expect("default duplication ignore pattern is valid");
            defaults.push(*pattern);
            builder.add(glob);
        }
    }

    for pattern in &config.ignore {
        builder.add(
            fallow_config::compile_path_glob(pattern)
                .expect("duplicates.ignore pattern was validated at config load time"),
        );
    }

    builder.build().ok().map(|all| IgnoreSet { all, defaults })
}

fn build_default_ignore_skips(
    ignores: Option<&IgnoreSet>,
    counts: &[AtomicUsize],
) -> DefaultIgnoreSkips {
    let Some(ignores) = ignores else {
        return DefaultIgnoreSkips::default();
    };

    let by_pattern = ignores
        .defaults
        .iter()
        .zip(counts)
        .filter_map(|(pattern, count)| {
            let count = count.load(Ordering::Relaxed);
            (count > 0).then_some(DefaultIgnoreSkipCount { pattern, count })
        })
        .collect::<Vec<_>>();
    let total = by_pattern.iter().map(|entry| entry.count).sum();

    DefaultIgnoreSkips { total, by_pattern }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::FileId;

    fn ignore_set_matches(set: &IgnoreSet, path: &str) -> bool {
        let mut matches = Vec::new();
        set.match_path(Path::new(path), &mut matches).is_some()
    }

    #[test]
    fn ignore_defaults_config_doc_names_every_default_pattern() {
        let schema = fallow_config::FallowConfig::json_schema();
        let doc =
            schema["$defs"]["DuplicatesConfig"]["properties"]["ignoreDefaults"]["description"]
                .as_str()
                .expect("ignoreDefaults has a description");
        for pattern in DUPES_DEFAULT_IGNORES {
            assert!(
                doc.contains(&format!("`{pattern}`")),
                "the ignoreDefaults doc does not name {pattern}"
            );
        }
    }

    #[test]
    fn find_duplicates_empty_files() {
        let config = DuplicatesConfig::default();
        let report = find_duplicates(Path::new("/tmp"), &[], &config);
        assert!(report.clone_groups.is_empty());
        assert!(report.clone_families.is_empty());
        assert_eq!(report.stats.total_files, 0);
    }

    #[test]
    fn ignored_clone_resurfaces_when_an_instance_is_added() {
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
        let fingerprints = CloneFingerprintSet::from_groups(&first.clone_groups);
        let ignored_key = fingerprints.ignored_clone_key_for_group(group);

        let ignored_config = DuplicatesConfig {
            ignored_clones: vec![ignored_key],
            ..base_config
        };
        let ignored = find_duplicates(dir.path(), &files, &ignored_config);
        assert!(ignored.clone_groups.is_empty());
        assert_eq!(ignored.stats.clone_groups_ignored, 1);

        let third_path = dir.path().join("c.ts");
        std::fs::write(&third_path, source).expect("write added clone");
        files.push(DiscoveredFile {
            id: FileId(2),
            path: third_path,
            size_bytes: source.len() as u64,
        });
        let resurfaced = find_duplicates(dir.path(), &files, &ignored_config);
        assert!(!resurfaced.clone_groups.is_empty());
        assert_eq!(resurfaced.stats.clone_groups_ignored, 0);
    }

    #[test]
    fn byte_order_mark_is_not_a_column_of_a_clone() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let source = "export function shared(value: number): number {\n  const doubled = value * 2;\n  const shifted = doubled + 3;\n  return shifted * 4;\n}\n";
        let mut files = Vec::new();
        for (index, (name, prefix)) in [("a.ts", "\u{feff}"), ("b.ts", "")].into_iter().enumerate()
        {
            let path = dir.path().join(name);
            let content = format!("{prefix}{source}");
            std::fs::write(&path, &content).expect("write clone");
            files.push(DiscoveredFile {
                id: FileId(index as u32),
                path,
                size_bytes: content.len() as u64,
            });
        }
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };

        let report = find_duplicates(dir.path(), &files, &config);

        let group = report.clone_groups.first().expect("clone group");
        assert_eq!(group.instances.len(), 2);
        for instance in &group.instances {
            assert_eq!((instance.start_line, instance.start_col), (1, 0));
            assert!(instance.fragment.starts_with("export function shared"));
        }
    }

    /// Issue #4378: the LSP and SARIF read clone columns as byte columns.
    #[test]
    fn clone_columns_are_byte_columns() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let body = "export function shared(value: number): number {\n  const doubled = value * 2;\n  const shifted = doubled + 3;\n  const tripled = shifted * 3;\n";
        let mut files = Vec::new();
        let mut contents = Vec::new();
        for (index, (name, marker)) in [("a.ts", "é \u{1F600}"), ("b.ts", "e")]
            .into_iter()
            .enumerate()
        {
            let path = dir.path().join(name);
            let content =
                format!("/* {marker} */ {body}  /* {marker} */ return tripled * 4;\n}}\n");
            std::fs::write(&path, &content).expect("write clone");
            files.push(DiscoveredFile {
                id: FileId(index as u32),
                path: path.clone(),
                size_bytes: content.len() as u64,
            });
            contents.push((path, content));
        }
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };

        let report = find_duplicates(dir.path(), &files, &config);

        let group = report.clone_groups.first().expect("clone group");
        assert_eq!(group.instances.len(), 2);
        for instance in &group.instances {
            let (_, content) = contents
                .iter()
                .find(|(path, _)| *path == instance.file)
                .expect("instance file");
            let lines: Vec<&str> = content.lines().collect();
            let start_line = lines[instance.start_line - 1];
            let end_line = lines[instance.end_line - 1];
            assert!(
                start_line
                    .get(instance.start_col..)
                    .is_some_and(|rest| rest.starts_with("export function shared")),
                "start_col {} is not the byte column of the clone start in {start_line:?}",
                instance.start_col,
            );
            assert!(
                end_line
                    .get(..instance.end_col)
                    .is_some_and(|head| head.ends_with("tripled * 4")),
                "end_col {} is not the byte column of the clone end in {end_line:?}",
                instance.end_col,
            );
        }
    }

    #[test]
    fn build_ignore_set_empty() {
        let config = DuplicatesConfig {
            ignore_defaults: false,
            ..DuplicatesConfig::default()
        };
        assert!(build_ignore_set(&config).is_none());
    }

    #[test]
    fn build_ignore_set_valid_patterns() {
        let config = DuplicatesConfig {
            ignore_defaults: false,
            ignore: vec!["**/*.test.ts".to_string(), "**/*.spec.ts".to_string()],
            ..DuplicatesConfig::default()
        };
        let set = build_ignore_set(&config);
        assert!(set.is_some());
        let set = set.unwrap();
        assert!(ignore_set_matches(&set, "src/foo.test.ts"));
        assert!(ignore_set_matches(&set, "src/bar.spec.ts"));
        assert!(!ignore_set_matches(&set, "src/baz.ts"));
    }

    #[test]
    fn build_ignore_set_single_star_stays_within_one_segment() {
        let config = DuplicatesConfig {
            ignore_defaults: false,
            ignore: vec!["src/gen/*.ts".to_string()],
            ..DuplicatesConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(ignore_set_matches(&set, "src/gen/a.ts"));
        assert!(!ignore_set_matches(&set, "src/gen/deep/a.ts"));
    }

    #[test]
    fn build_ignore_set_merges_defaults_with_user_patterns() {
        let config = DuplicatesConfig {
            ignore: vec!["**/foo/**".to_string()],
            ..DuplicatesConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(ignore_set_matches(&set, ".next/static/chunks/app.js"));
        assert!(ignore_set_matches(&set, "src/foo.test.ts"));
        assert!(ignore_set_matches(&set, "src/foo.spec.tsx"));
        assert!(ignore_set_matches(&set, "src/__tests__/foo.ts"));
        assert!(ignore_set_matches(&set, "src/__mocks__/foo.ts"));
        assert!(ignore_set_matches(&set, "src/foo/generated.js"));
    }

    #[test]
    fn build_ignore_set_ignore_defaults_false_uses_only_user_patterns() {
        let config = DuplicatesConfig {
            ignore_defaults: false,
            ignore: vec!["**/foo/**".to_string()],
            ..DuplicatesConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(!ignore_set_matches(&set, ".next/static/chunks/app.js"));
        assert!(!ignore_set_matches(&set, "src/foo.test.ts"));
        assert!(!ignore_set_matches(&set, "src/foo.spec.tsx"));
        assert!(!ignore_set_matches(&set, "src/__tests__/foo.ts"));
        assert!(!ignore_set_matches(&set, "src/__mocks__/foo.ts"));
        assert!(ignore_set_matches(&set, "src/foo/generated.js"));
    }

    #[test]
    fn default_ignores_skip_duplicate_test_files() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let tests_dir = dir.path().join("src").join("__tests__");
        std::fs::create_dir_all(&tests_dir).expect("create tests dir");

        let code = r#"
export function repeatedTestHelper(input: string): string {
    const trimmed = input.trim();
    const lowered = trimmed.toLowerCase();
    const compact = lowered.replaceAll(" ", "-");
    return compact;
}
"#;
        let first = tests_dir.join("first.test.ts");
        let second = tests_dir.join("second.test.ts");
        std::fs::write(&first, code).expect("write first");
        std::fs::write(&second, code).expect("write second");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: first,
                size_bytes: code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: second,
                size_bytes: code.len() as u64,
            },
        ];
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };

        let run = detect_duplicates(dir.path(), &files, &config, None, None);

        assert!(run.report.clone_groups.is_empty());
        assert_eq!(run.default_ignore_skips.total, 2);
    }

    #[test]
    fn ignore_defaults_false_restores_duplicate_test_files() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let tests_dir = dir.path().join("src").join("__tests__");
        std::fs::create_dir_all(&tests_dir).expect("create tests dir");

        let code = r#"
export function repeatedTestHelper(input: string): string {
    const trimmed = input.trim();
    const lowered = trimmed.toLowerCase();
    const compact = lowered.replaceAll(" ", "-");
    return compact;
}
"#;
        let first = tests_dir.join("first.test.ts");
        let second = tests_dir.join("second.test.ts");
        std::fs::write(&first, code).expect("write first");
        std::fs::write(&second, code).expect("write second");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: first,
                size_bytes: code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: second,
                size_bytes: code.len() as u64,
            },
        ];
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ignore_defaults: false,
            ..DuplicatesConfig::default()
        };

        let report = find_duplicates(dir.path(), &files, &config);

        assert!(!report.clone_groups.is_empty());
    }

    #[test]
    fn find_duplicates_with_real_files() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let code = r#"
export function processData(input: string): string {
    const trimmed = input.trim();
    if (trimmed.length === 0) {
        return "";
    }
    const parts = trimmed.split(",");
    const filtered = parts.filter(p => p.length > 0);
    const mapped = filtered.map(p => p.toUpperCase());
    return mapped.join(", ");
}

export function validateInput(data: string): boolean {
    if (data === null || data === undefined) {
        return false;
    }
    const cleaned = data.trim();
    if (cleaned.length < 3) {
        return false;
    }
    return true;
}
"#;

        std::fs::write(src_dir.join("original.ts"), code).expect("write original");
        std::fs::write(src_dir.join("copy.ts"), code).expect("write copy");
        std::fs::write(dir.path().join("package.json"), r#"{"name": "test"}"#)
            .expect("write package.json");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: src_dir.join("original.ts"),
                size_bytes: code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: src_dir.join("copy.ts"),
                size_bytes: code.len() as u64,
            },
        ];

        let config = DuplicatesConfig {
            min_tokens: 10,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };

        let report = find_duplicates(dir.path(), &files, &config);
        assert!(
            !report.clone_groups.is_empty(),
            "Should detect clones in identical files"
        );
        assert!(report.stats.files_with_clones >= 2);

        assert!(
            !report.clone_families.is_empty(),
            "Should group clones into families"
        );
    }

    #[test]
    fn global_shingle_prefilter_preserves_corpus_totals() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let duplicated = r#"
export function normalizeUser(input: string): string {
    const trimmed = input.trim();
    const lowered = trimmed.toLowerCase();
    const compact = lowered.replaceAll(" ", "-");
    return compact;
}
"#;
        let unique = r#"
export function renderInvoice(id: string): string {
    const prefix = "invoice";
    const suffix = id.padStart(6, "0");
    return `${prefix}:${suffix}`;
}
"#;

        let original_path = src_dir.join("original.ts");
        let copy_path = src_dir.join("copy.ts");
        let unique_path = src_dir.join("unique.ts");
        std::fs::write(&original_path, duplicated).expect("write original");
        std::fs::write(&copy_path, duplicated).expect("write copy");
        std::fs::write(&unique_path, unique).expect("write unique");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: original_path,
                size_bytes: duplicated.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: copy_path,
                size_bytes: duplicated.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: unique_path,
                size_bytes: unique.len() as u64,
            },
        ];
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicatesConfig::default()
        };

        let report = find_duplicates(dir.path(), &files, &config);

        assert!(!report.clone_groups.is_empty());
        assert_eq!(report.stats.total_files, 3);
        assert!(report.stats.total_tokens > report.stats.duplicated_tokens);
    }

    #[test]
    fn find_duplicates_cached_skips_token_cache_for_small_corpus() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let code = "export function same(input: number): number {\n  const doubled = input * 2;\n  return doubled + 1;\n}\n";
        let first = src_dir.join("first.ts");
        let second = src_dir.join("second.ts");
        std::fs::write(&first, code).expect("write first");
        std::fs::write(&second, code).expect("write second");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: first,
                size_bytes: code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: second,
                size_bytes: code.len() as u64,
            },
        ];
        let config = DuplicatesConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };
        let cache_root = dir.path().join(".fallow");

        let report = detect_duplicates(dir.path(), &files, &config, None, Some(&cache_root)).report;

        assert!(!report.clone_groups.is_empty());
        assert!(
            !cache_root.exists(),
            "small projects should avoid token-cache IO overhead"
        );
    }

    #[test]
    fn focused_shingle_prefilter_preserves_corpus_totals() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let focused_code = r"
export function focused(input: number): number {
    const doubled = input * 2;
    const shifted = doubled + 10;
    return shifted / 2;
}
";
        let untouched_code = r#"
export function untouched(input: string): string {
    const lowered = input.toLowerCase();
    const padded = lowered.padStart(10, "x");
    return padded.slice(0, 8);
}
"#;
        let table_code =
            "export const primes = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43];\n";

        let changed_path = src_dir.join("changed.ts");
        let sources = [
            (changed_path.clone(), focused_code),
            (src_dir.join("focused-copy.ts"), focused_code),
            (src_dir.join("untouched-a.ts"), untouched_code),
            (src_dir.join("untouched-b.ts"), untouched_code),
            (src_dir.join("table.ts"), table_code),
        ];
        let files: Vec<DiscoveredFile> = sources
            .iter()
            .enumerate()
            .map(|(index, (path, code))| {
                std::fs::write(path, code).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path: path.clone(),
                    size_bytes: code.len() as u64,
                }
            })
            .collect();

        let config_for = |min_corpus_size_for_shingle_filter| DuplicatesConfig {
            mode: DetectionMode::Strict,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter,
            ..DuplicatesConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(changed_path);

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

        assert_eq!(filtered.stats.total_files, files.len());
        assert_eq!(filtered.stats.total_files, unfiltered.stats.total_files);
        assert_eq!(filtered.stats.total_lines, unfiltered.stats.total_lines);
        assert_eq!(filtered.stats.total_tokens, unfiltered.stats.total_tokens);
        assert!(
            (filtered.stats.duplication_percentage - unfiltered.stats.duplication_percentage).abs()
                < f64::EPSILON
        );
    }

    #[test]
    fn find_duplicates_touching_files_keeps_cross_corpus_matches_only_for_focus() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let focused_code = r"
export function focused(input: number): number {
    const doubled = input * 2;
    const shifted = doubled + 10;
    return shifted / 2;
}
";
        let untouched_code = r#"
export function untouched(input: string): string {
    const lowered = input.toLowerCase();
    const padded = lowered.padStart(10, "x");
    return padded.slice(0, 8);
}
"#;

        let changed_path = src_dir.join("changed.ts");
        let focused_copy_path = src_dir.join("focused-copy.ts");
        let untouched_a_path = src_dir.join("untouched-a.ts");
        let untouched_b_path = src_dir.join("untouched-b.ts");
        std::fs::write(&changed_path, focused_code).expect("write changed");
        std::fs::write(&focused_copy_path, focused_code).expect("write focused copy");
        std::fs::write(&untouched_a_path, untouched_code).expect("write untouched a");
        std::fs::write(&untouched_b_path, untouched_code).expect("write untouched b");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: changed_path.clone(),
                size_bytes: focused_code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: focused_copy_path,
                size_bytes: focused_code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: untouched_a_path,
                size_bytes: untouched_code.len() as u64,
            },
            DiscoveredFile {
                id: FileId(3),
                path: untouched_b_path,
                size_bytes: untouched_code.len() as u64,
            },
        ];

        let config = DuplicatesConfig {
            mode: DetectionMode::Strict,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicatesConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(changed_path.clone());

        let full_report = find_duplicates(dir.path(), &files, &config);
        let report = detect_duplicates(dir.path(), &files, &config, Some(&focus), None).report;
        let expected_touching = full_report
            .clone_groups
            .iter()
            .filter(|group| {
                group
                    .instances
                    .iter()
                    .any(|instance| instance.file == changed_path)
            })
            .count();

        assert!(
            !report.clone_groups.is_empty(),
            "focused file should still match an unchanged duplicate"
        );
        assert_eq!(
            report.clone_groups.len(),
            expected_touching,
            "focused shingle filtering must not drop clone groups touching the focused file"
        );
        assert!(report.clone_groups.iter().all(|group| {
            group
                .instances
                .iter()
                .any(|instance| instance.file == changed_path)
        }));
    }

    #[test]
    fn file_wide_suppression_excludes_file() {
        let code = r#"
export function processData(input: string): string {
    const trimmed = input.trim();
    if (trimmed.length === 0) {
        return "";
    }
    const parts = trimmed.split(",");
    const filtered = parts.filter(p => p.length > 0);
    const mapped = filtered.map(p => p.toUpperCase());
    return mapped.join(", ");
}
"#;
        for header in [
            "// fallow-ignore-file code-duplication\n",
            "/**\n * fallow-ignore-file code-duplication\n */\n",
        ] {
            let dir = tempfile::tempdir().expect("create temp dir");
            let src_dir = dir.path().join("src");
            std::fs::create_dir_all(&src_dir).expect("create src dir");
            let suppressed_code = format!("{header}{code}");

            std::fs::write(src_dir.join("original.ts"), code).expect("write original");
            std::fs::write(src_dir.join("suppressed.ts"), &suppressed_code)
                .expect("write suppressed");
            std::fs::write(dir.path().join("package.json"), r#"{"name": "test"}"#)
                .expect("write package.json");

            let files = vec![
                DiscoveredFile {
                    id: FileId(0),
                    path: src_dir.join("original.ts"),
                    size_bytes: code.len() as u64,
                },
                DiscoveredFile {
                    id: FileId(1),
                    path: src_dir.join("suppressed.ts"),
                    size_bytes: suppressed_code.len() as u64,
                },
            ];

            let config = DuplicatesConfig {
                min_tokens: 10,
                min_lines: 2,
                ..DuplicatesConfig::default()
            };

            let report = find_duplicates(dir.path(), &files, &config);
            assert!(
                report.clone_groups.is_empty(),
                "file-wide suppression {header:?} should exclude the file from duplication analysis"
            );
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test fixture; linear setup/assert, length is not a maintainability concern"
    )]
    fn min_occurrences_hides_pairs_and_records_count() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let block_a = r#"
export function blockA(input: string): string {
    const trimmed = input.trim();
    if (trimmed.length === 0) {
        return "";
    }
    const parts = trimmed.split(",");
    const filtered = parts.filter(p => p.length > 0);
    const mapped = filtered.map(p => p.toUpperCase());
    return mapped.join(", ");
}
"#;
        let block_b = r"
export function blockB(value: number): number {
    if (value <= 0) {
        return 0;
    }
    let total = 0;
    for (let i = 1; i <= value; i += 1) {
        total += i * 2;
        total -= 1;
    }
    return total + 7;
}
";

        let pair_a1 = src_dir.join("pair-a1.ts");
        let pair_a2 = src_dir.join("pair-a2.ts");
        let triple_b1 = src_dir.join("triple-b1.ts");
        let triple_b2 = src_dir.join("triple-b2.ts");
        let triple_b3 = src_dir.join("triple-b3.ts");
        std::fs::write(&pair_a1, block_a).expect("write");
        std::fs::write(&pair_a2, block_a).expect("write");
        std::fs::write(&triple_b1, block_b).expect("write");
        std::fs::write(&triple_b2, block_b).expect("write");
        std::fs::write(&triple_b3, block_b).expect("write");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: pair_a1,
                size_bytes: block_a.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: pair_a2,
                size_bytes: block_a.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: triple_b1,
                size_bytes: block_b.len() as u64,
            },
            DiscoveredFile {
                id: FileId(3),
                path: triple_b2,
                size_bytes: block_b.len() as u64,
            },
            DiscoveredFile {
                id: FileId(4),
                path: triple_b3,
                size_bytes: block_b.len() as u64,
            },
        ];

        let default_config = DuplicatesConfig {
            min_tokens: 10,
            min_lines: 2,
            ..DuplicatesConfig::default()
        };
        let baseline = find_duplicates(dir.path(), &files, &default_config);
        assert_eq!(
            baseline.clone_groups.len(),
            2,
            "default minOccurrences should report both the pair and the triple"
        );
        assert_eq!(
            baseline.stats.clone_groups_below_min_occurrences, 0,
            "default minOccurrences hides nothing"
        );
        let baseline_pct = baseline.stats.duplication_percentage;

        let raised_config = DuplicatesConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 3,
            ..DuplicatesConfig::default()
        };
        let report = find_duplicates(dir.path(), &files, &raised_config);
        assert_eq!(
            report.clone_groups.len(),
            1,
            "minOccurrences=3 should hide the 2-instance group"
        );
        assert_eq!(
            report.clone_groups[0].instances.len(),
            3,
            "surviving group must be the 3-instance group"
        );
        assert_eq!(
            report.stats.clone_groups_below_min_occurrences, 1,
            "the hidden 2-instance group must be counted"
        );
        assert_eq!(
            report.stats.clone_groups, 1,
            "stats.clone_groups must match the post-filter array length"
        );
        assert_eq!(
            report.stats.clone_instances, 3,
            "stats.clone_instances must match the surviving instance total"
        );
        assert!(
            (report.stats.duplication_percentage - baseline_pct).abs() < f64::EPSILON,
            "duplication_percentage should not shift when minOccurrences changes"
        );
    }

    #[test]
    fn min_occurrences_evaluates_after_file_suppressions() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let block = r#"
export function shared(input: string): string {
    const trimmed = input.trim();
    if (trimmed.length === 0) {
        return "";
    }
    const parts = trimmed.split(",");
    const filtered = parts.filter(p => p.length > 0);
    const mapped = filtered.map(p => p.toUpperCase());
    return mapped.join(", ");
}
"#;
        let suppressed = format!("// fallow-ignore-file code-duplication\n{block}");

        let a = src_dir.join("a.ts");
        let b = src_dir.join("b.ts");
        let c = src_dir.join("c.ts");
        std::fs::write(&a, block).expect("write a");
        std::fs::write(&b, block).expect("write b");
        std::fs::write(&c, &suppressed).expect("write c");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: a,
                size_bytes: block.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: b,
                size_bytes: block.len() as u64,
            },
            DiscoveredFile {
                id: FileId(2),
                path: c,
                size_bytes: suppressed.len() as u64,
            },
        ];

        let config = DuplicatesConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 3,
            ..DuplicatesConfig::default()
        };
        let report = find_duplicates(dir.path(), &files, &config);
        assert!(
            report.clone_groups.is_empty(),
            "post-suppression 2-instance group must be hidden by minOccurrences=3, \
             got groups: {:?}",
            report
                .clone_groups
                .iter()
                .map(|g| g.instances.len())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            report.stats.clone_groups, 0,
            "stats.clone_groups must match the empty post-filter array"
        );
        assert_eq!(
            report.stats.clone_instances, 0,
            "stats.clone_instances must match the empty post-filter array"
        );
    }

    #[test]
    fn min_occurrences_evaluates_after_line_suppressions() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src_dir = dir.path().join("src");
        std::fs::create_dir_all(&src_dir).expect("create src dir");

        let block = r#"
export function shared(input: string): string {
    const trimmed = input.trim();
    if (trimmed.length === 0) {
        return "";
    }
    const parts = trimmed.split(",");
    const filtered = parts.filter(p => p.length > 0);
    const mapped = filtered.map(p => p.toUpperCase());
    return mapped.join(", ");
}
"#;
        let mut files = [(0, "a.ts"), (1, "b.ts"), (2, "c.ts")].map(|(id, name)| {
            let path = src_dir.join(name);
            std::fs::write(&path, block).expect("write clone");
            DiscoveredFile {
                id: FileId(id),
                path,
                size_bytes: block.len() as u64,
            }
        });
        let mut config = DuplicatesConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 2,
            ..DuplicatesConfig::default()
        };

        let original = find_duplicates(dir.path(), &files, &config);
        let [group] = original.clone_groups.as_slice() else {
            panic!("expected one clone group before suppression");
        };
        assert_eq!(group.instances.len(), 3);

        let suppressed = block.replace(
            "    return mapped.join",
            "    // fallow-ignore-next-line code-duplication\n    return mapped.join",
        );
        std::fs::write(&files[2].path, &suppressed).expect("write suppressed clone");
        files[2].size_bytes = suppressed.len() as u64;

        let marked = find_duplicates(dir.path(), &files, &config);
        let [group] = marked.clone_groups.as_slice() else {
            panic!("expected one clone group after suppression");
        };
        assert_eq!(group.instances.len(), 2);

        config.min_occurrences = 3;
        let report = find_duplicates(dir.path(), &files, &config);
        assert!(
            report.clone_groups.is_empty(),
            "post-suppression 2-instance group must be hidden by minOccurrences=3, \
             got groups: {:?}",
            report
                .clone_groups
                .iter()
                .map(|g| g.instances.len())
                .collect::<Vec<_>>()
        );
        assert_eq!(report.stats.clone_groups_below_min_occurrences, 1);
        assert_eq!(
            report.stats.clone_groups, 0,
            "stats.clone_groups must match the empty post-filter array"
        );
        assert_eq!(
            report.stats.clone_instances, 0,
            "stats.clone_instances must match the empty post-filter array"
        );
    }

    #[cfg(unix)]
    mod symlinks {
        use super::*;

        const CODE: &str = r#"
export function repeatedHelper(input: string): string {
    const trimmed = input.trim();
    const lowered = trimmed.toLowerCase();
    const compact = lowered.replaceAll(" ", "-");
    return compact;
}
"#;
        const OTHER: &str = r"
export function otherHelper(value: number): number {
    const doubled = value * 2;
    const shifted = doubled + 7;
    const clamped = Math.min(shifted, 100);
    return clamped;
}
";

        /// `src/real.ts` with a file symlink `src/link.ts` to it, a directory
        /// symlink `src/linked-dir` to `shared/`, and two real copies of
        /// `OTHER` (`shared/other.ts` and `src/other-copy.ts`).
        fn fixture() -> (tempfile::TempDir, Vec<DiscoveredFile>) {
            let dir = tempfile::tempdir().expect("create temp dir");
            let src = dir.path().join("src");
            let shared = dir.path().join("shared");
            std::fs::create_dir_all(&src).expect("create src");
            std::fs::create_dir_all(&shared).expect("create shared");
            std::fs::write(src.join("real.ts"), CODE).expect("write real");
            std::os::unix::fs::symlink("real.ts", src.join("link.ts")).expect("file symlink");
            std::fs::write(shared.join("other.ts"), OTHER).expect("write other");
            std::fs::write(src.join("other-copy.ts"), OTHER).expect("write copy");
            std::os::unix::fs::symlink("../shared", src.join("linked-dir"))
                .expect("directory symlink");
            let paths = [
                src.join("real.ts"),
                src.join("link.ts"),
                shared.join("other.ts"),
                src.join("other-copy.ts"),
                src.join("linked-dir").join("other.ts"),
            ];
            let files = paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: 0,
                })
                .collect();
            (dir, files)
        }

        fn config(ignore_symlinks: bool) -> DuplicatesConfig {
            DuplicatesConfig {
                min_tokens: 5,
                min_lines: 2,
                ignore_symlinks,
                ..DuplicatesConfig::default()
            }
        }

        fn instances(report: &DuplicationReport, root: &Path) -> Vec<Vec<(String, bool)>> {
            report
                .clone_groups
                .iter()
                .map(|group| {
                    let mut instances: Vec<(String, bool)> = group
                        .instances
                        .iter()
                        .map(|instance| {
                            let relative = instance.file.strip_prefix(root).expect("under root");
                            (
                                relative.to_string_lossy().replace('\\', "/"),
                                instance.is_symlink,
                            )
                        })
                        .collect();
                    instances.sort();
                    instances
                })
                .collect()
        }

        #[test]
        fn symlinked_instances_are_reported_and_marked_by_default() {
            let (dir, files) = fixture();
            let report = detect_duplicates(dir.path(), &files, &config(false), None, None).report;
            let mut groups = instances(&report, dir.path());
            groups.sort();
            assert_eq!(
                groups,
                vec![
                    vec![
                        ("shared/other.ts".to_owned(), false),
                        ("src/linked-dir/other.ts".to_owned(), true),
                        ("src/other-copy.ts".to_owned(), false),
                    ],
                    vec![
                        ("src/link.ts".to_owned(), true),
                        ("src/real.ts".to_owned(), false),
                    ],
                ]
            );
            let json = serde_json::to_value(&report.clone_groups[0].instances).expect("json");
            for instance in json.as_array().expect("array") {
                assert_ne!(
                    instance.get("is_symlink"),
                    Some(&serde_json::Value::Bool(false)),
                    "is_symlink is omitted when false"
                );
            }
            let mut family_marks: Vec<(String, bool)> = report
                .clone_families
                .iter()
                .flat_map(|family| family.groups.iter())
                .flat_map(|group| group.instances.iter())
                .filter(|instance| instance.is_symlink)
                .map(|instance| {
                    let relative = instance.file.strip_prefix(dir.path()).expect("under root");
                    (relative.to_string_lossy().replace('\\', "/"), true)
                })
                .collect();
            family_marks.sort();
            assert_eq!(
                family_marks,
                vec![
                    ("src/link.ts".to_owned(), true),
                    ("src/linked-dir/other.ts".to_owned(), true),
                ],
                "clone families carry the same symlink marks as clone groups"
            );
        }

        #[test]
        fn cached_symlink_check_matches_the_direct_check() {
            let (dir, files) = fixture();
            let mut memo = FxHashMap::default();
            let mut paths: Vec<PathBuf> = files.into_iter().map(|file| file.path).collect();
            paths.push(dir.path().join("src"));
            paths.push(PathBuf::from("/outside/the/root.ts"));
            for _ in 0..2 {
                for path in &paths {
                    assert_eq!(
                        is_symlinked_path_cached(dir.path(), path, &mut memo),
                        is_symlinked_path(dir.path(), path),
                        "{}",
                        path.display()
                    );
                }
            }
        }

        #[test]
        fn ignore_symlinks_drops_symlinked_instances_and_keeps_real_duplication() {
            let (dir, files) = fixture();
            let report = detect_duplicates(dir.path(), &files, &config(true), None, None).report;
            assert_eq!(
                instances(&report, dir.path()),
                vec![vec![
                    ("shared/other.ts".to_owned(), false),
                    ("src/other-copy.ts".to_owned(), false),
                ]],
                "the file-symlink group has one instance left and disappears"
            );
            assert_eq!(report.stats.total_files, 3);
        }
    }
}
