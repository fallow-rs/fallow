//! Code duplication / clone detection module.
//!
//! This module implements suffix array + LCP based clone detection
//! for TypeScript and JavaScript. Exact mode compares names and literals.
//! Structural mode permits local renames. Loose mode also normalizes API
//! names and literal values.

mod cache;
#[cfg(test)]
mod clone_edge_tests;
pub mod deepdive;
mod delta;
pub mod detect;
mod exact_copies;
pub mod families;
mod focused_stream;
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
mod symlinks;
mod token_roles;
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

use cache::{TokenCache, TokenCacheEntry, TokenCacheFile, TokenCacheMode};
pub use deepdive::{
    CloneFingerprintKey, CloneFingerprintSet, FINGERPRINT_PREFIX, clone_fingerprint,
    clone_fingerprints, dominant_identifier, group_refactoring_suggestion,
    is_unparsed_collision_key,
};
pub use delta::{AuditDupeDeltaSlot, AuditDupeDeltaState};
use detect::{CloneDetector, ConsistencyScope};
use normalize::{IdentifierBlinding, NormalizationPlan, normalize_and_hash_plan};
pub use shared_parse::SharedParseTokens;
use symlinks::{SymlinkMemo, mark_symlinked_instances};
use tokenize::TypeStripping;
#[cfg(test)]
pub use types::DetectionMode;
pub use types::{DefaultIgnoreSkipCount, DefaultIgnoreSkips, DuplicationConfig, DuplicationReport};

use crate::discover::DiscoveredFile;
use crate::results::DuplicationAnalysis;
use crate::suppress::{self, Rule, Suppression};

/// Built-in duplication ignores for generated framework and tool output.
///
/// These are engine policy defaults, not config-file defaults: `duplication.ignore`
/// stays empty in round-tripped configs, while the analyzer merges these patterns
/// unless `duplication.ignoreDefaults` is set to `false`.
pub const DUPLICATION_DEFAULT_IGNORES: &[&str] = &[
    "**/.next/**",
    "**/.nuxt/**",
    "**/.svelte-kit/**",
    "**/.turbo/**",
    "**/.parcel-cache/**",
    "**/.vite/**",
    "**/.cache/**",
    "**/out/**",
    "**/storybook-static/**",
];

/// Content digest of a BOM-stripped source file whose text was omitted during
/// compact tokenization and must be verified on deferred reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceDigest {
    pub(super) len: usize,
    pub(super) hash: u64,
}

impl SourceDigest {
    pub(super) fn of(source: &str) -> Self {
        Self {
            len: source.len(),
            hash: xxhash_rust::xxh3::xxh3_64(source.as_bytes()),
        }
    }
}

#[derive(Clone)]
pub(super) struct TokenizedFile {
    path: PathBuf,
    hashed_tokens: Vec<normalize::HashedToken>,
    file_tokens: tokenize::FileTokens,
    metadata: Option<std::fs::Metadata>,
    suppressions: Vec<Suppression>,
    range_problems: Vec<fallow_types::suppress::RangeMarkerProblem>,
    /// A `fallow-ignore-file` marker hides the file from clone detection.
    /// The file stays in the token data for the stale-marker check.
    file_suppressed: bool,
    detail: TokenDetail,
    source_digest: Option<SourceDigest>,
}

#[derive(Clone)]
enum TokenDetail {
    Full,
    /// Only the hashes, until the shingle filter runs. The digest is that of
    /// the source that gave the hashes.
    Deferred(SourceDigest),
    /// The worker kept the source and only the token data for exact detection.
    Exact(token_stream::ExactTokens),
}

/// The result of tokenizing one file for clone detection.
enum TokenizeOutcome {
    Tokenized(Box<TokenizedFile>),
    /// A file too small to hold a clone, with its `code-duplication`
    /// markers. Each of those markers is stale.
    TooSmall(SmallFileMarkers),
}

#[derive(Clone)]
struct SmallFileMarkers {
    path: PathBuf,
    suppressions: Vec<Suppression>,
    range_problems: Vec<fallow_types::suppress::RangeMarkerProblem>,
}

/// The tokenized corpus of one run.
#[derive(Clone)]
struct TokenizedCorpus {
    files: Vec<TokenizedFile>,
    small_files: Vec<SmallFileMarkers>,
    totals: crate::duplication::CorpusTotals,
    /// The tokens for [`exact_copies`], when the mode needs them.
    exact: Option<Box<Self>>,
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
    config: &'a DuplicationConfig,
    extra_ignores: Option<&'a IgnoreSet>,
    default_skip_counts: &'a [AtomicUsize],
    token_cache_mode: TokenCacheMode,
    normalization: NormalizationPlan,
    type_stripping: TypeStripping,
    skip_imports: bool,
    shared_parse: Option<&'a SharedParseTokens>,
    /// The store for the tokens of the exact comparison.
    exact_store: Option<&'a SharedParseTokens>,
    symlinks: &'a SymlinkMemo<'a>,
}

#[derive(Clone, Copy)]
struct TokenizeCorpusInput<'a> {
    root: &'a Path,
    files: &'a [DiscoveredFile],
    config: &'a DuplicationConfig,
    extra_ignores: Option<&'a IgnoreSet>,
    default_skip_counts: &'a [AtomicUsize],
    cache_root: Option<&'a Path>,
    cache_file: TokenCacheFile,
    shared_parse: Option<&'a SharedParseTokens>,
    focus_files: Option<&'a FxHashSet<PathBuf>>,
    retain_full_corpus: bool,
    symlinks: &'a SymlinkMemo<'a>,
}

/// Run duplication detection on the given files.
///
/// This is the main entry point for the duplication analysis. It:
/// 1. Reads and tokenizes all source files in parallel
/// 2. Normalizes tokens according to the detection mode
/// 3. Runs suffix array + LCP clone detection
/// 4. Groups clone instances into families with refactoring suggestions
/// 5. Applies inline suppression filters
pub fn find_duplication(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
) -> DuplicationReport {
    detect_duplication(root, files, config, None, None).report
}

/// Tokenize the corpus for duplication detection: resolves normalization and
/// cache config, tokenizes files (writing the token cache when enabled), and
/// returns the per-file token data alongside the corpus totals.
///
/// The totals leave out the files that a `fallow-ignore-file` marker hides.
fn tokenize_corpus_for_duplication(input: TokenizeCorpusInput<'_>) -> TokenizedCorpus {
    let Some(config) = exact_copies::exact_copies_config(input.config) else {
        return tokenize_corpus_in_mode(input, None);
    };
    // The first pass over the files counted the skips.
    let skip_counts: Vec<AtomicUsize> = input
        .default_skip_counts
        .iter()
        .map(|_| AtomicUsize::new(0))
        .collect();
    let exact_input = TokenizeCorpusInput {
        config: &config,
        default_skip_counts: &skip_counts,
        cache_file: TokenCacheFile::ExactCopies,
        ..input
    };
    // A file that the first pass parses gives its exact tokens to the store,
    // so the second pass does not read or parse that file.
    let own_store;
    let exact_store = match input.shared_parse.and_then(SharedParseTokens::exact) {
        Some(store) => store,
        None => {
            own_store = SharedParseTokens::for_input(&exact_input);
            &own_store
        }
    };
    let mut corpus = tokenize_corpus_in_mode(input, Some(exact_store));
    corpus.exact = Some(Box::new(tokenize_corpus_in_mode(
        TokenizeCorpusInput {
            shared_parse: Some(exact_store),
            ..exact_input
        },
        None,
    )));
    corpus
}

/// Tokenize the corpus for the mode of `input.config` only. `exact_store` gets
/// the parse of each JS/TS file that this pass parses.
fn tokenize_corpus_in_mode(
    input: TokenizeCorpusInput<'_>,
    exact_store: Option<&SharedParseTokens>,
) -> TokenizedCorpus {
    let (files, config) = (input.files, input.config);
    let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
        config.mode,
        &config.normalization,
    ));
    let type_stripping = TypeStripping::for_config(config);
    let skip_imports = config.ignore_imports;

    tracing::debug!(
        ignore_imports = skip_imports,
        "duplication tokenization config"
    );

    let mut ctx = DuplicationTokenizeContext {
        root: input.root,
        config,
        extra_ignores: input.extra_ignores,
        default_skip_counts: input.default_skip_counts,
        token_cache_mode: TokenCacheMode::new(normalization, type_stripping, skip_imports),
        normalization,
        type_stripping,
        skip_imports,
        shared_parse: None,
        exact_store,
        symlinks: input.symlinks,
    };
    let kept: Vec<&DiscoveredFile> = files
        .par_iter()
        .filter(|file| !should_skip_duplicate_file(file, &ctx))
        .collect();

    // Near detection reads the names, the literals and the function spans of
    // every file. The cache does not store them, so it saves no work there.
    let cache_root = input
        .cache_root
        .filter(|_| !config.near && kept.len() >= config.min_corpus_size_for_token_cache);
    let token_cache = cache_root.map(|cache_root| {
        TokenCache::load(
            cache_root,
            &fallow_io::path_guard::cache_write_base(input.root, cache_root),
            input.cache_file,
        )
    });

    let shared_parse = input
        .shared_parse
        .filter(|shared| shared.serves(config, cache_root.is_some(), input.focus_files.is_some()));
    let read_started_ns = shared_parse.map_or_else(
        fallow_types::source_fingerprint::now_ns,
        SharedParseTokens::read_started_ns,
    );
    ctx.shared_parse = shared_parse;

    if let Some(corpus) = focused_stream::maybe_tokenize_focused_streaming(
        &input,
        &kept,
        &ctx,
        cache_root.is_some(),
        shared_parse.is_some(),
    ) {
        return corpus;
    }

    let (file_data, small_files) = focused_stream::tokenize_duplication_files(
        &input,
        &kept,
        &ctx,
        token_cache.map(|cache| (cache, read_started_ns)),
    );

    tracing::info!(
        files = file_data.len(),
        "tokenized files for duplication analysis"
    );

    let detected = || file_data.iter().filter(|file| !file.file_suppressed);
    let totals = crate::duplication::CorpusTotals {
        files: detected().count(),
        lines: detected().map(|file| file.file_tokens.line_count).sum(),
        tokens: detected().map(|file| file.hashed_tokens.len()).sum(),
    };
    TokenizedCorpus {
        files: file_data,
        small_files,
        totals,
        exact: None,
    }
}

/// The tokens of one comparison, ready for clone detection.
struct PreparedCorpus {
    file_data: Vec<TokenizedFile>,
    totals: crate::duplication::CorpusTotals,
    stale_check: stale_markers::StaleMarkerCheck,
    already_focus_filtered: bool,
    /// The tokens for [`exact_copies`], when the mode needs them.
    exact: Option<Box<Self>>,
}

impl PreparedCorpus {
    fn new(
        corpus: TokenizedCorpus,
        focus_files: Option<&FxHashSet<PathBuf>>,
        config: &DuplicationConfig,
    ) -> Self {
        let TokenizedCorpus {
            files: mut file_data,
            small_files,
            totals,
            exact,
        } = corpus;
        // Before the range mask and the drop of the files that a file marker hides.
        let stale_check =
            stale_markers::StaleMarkerCheck::prepare(&file_data, &small_files, focus_files, config);
        file_data.retain(|file| !file.file_suppressed);
        Self {
            file_data,
            totals,
            stale_check,
            already_focus_filtered: false,
            exact: exact
                .zip(exact_copies::exact_copies_config(config))
                .map(|(exact, config)| Box::new(Self::new(*exact, focus_files, &config))),
        }
    }
}

fn detect_near_matches(
    files: &mut Vec<TokenizedFile>,
    config: &DuplicationConfig,
    normalization: NormalizationPlan,
    focus_files: Option<&FxHashSet<PathBuf>>,
) -> Option<near::NearDetectionResult> {
    if !config.near {
        return None;
    }
    shared_parse::hydrate_deferred_files(
        files,
        TypeStripping::for_config(config),
        config.ignore_imports,
        normalization,
    );
    Some(near::detect_near_clones(&near::NearDetectionInput {
        files,
        min_tokens: config.min_tokens,
        min_lines: config.min_lines,
        skip_local: config.skip_local,
        focus_files,
    }))
}

/// The clones of one comparison, before the filters of the report.
struct DetectedClones {
    /// The counted groups, the statistics and the stale markers.
    report: DuplicationReport,
    near_groups: Vec<types::CloneGroup>,
    suppressions_by_file: FxHashMap<PathBuf, Vec<Suppression>>,
    ranges_by_file: FxHashMap<PathBuf, Vec<(usize, usize)>>,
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

    /// Complete a structural comparison with the clones of the exact one.
    /// Both went through [`Self::apply_markers`].
    fn add_exact_copies(&mut self, exact: Self, config: &DuplicationConfig) {
        let groups = &mut self.report.clone_groups;
        exact_copies::add_uncovered_groups(groups, exact.report.clone_groups, |group| {
            group.instances.len() >= config.min_occurrences
                && location::meets_test_minimums(group, config)
        });
        exact_copies::remove_covered_groups(&mut self.near_groups, groups, |_, _| true);
        // The exact comparison reads each token and each file that the
        // structural one reads, so its totals are the size of the corpus.
        let near_candidates_skipped = self.report.stats.near_candidates_skipped;
        self.report.stats = exact.report.stats;
        self.report.stats.near_candidates_skipped = near_candidates_skipped;
        self.report.stats = crate::duplication::recompute_stats(&self.report);
        // One comparison that uses a marker proves it.
        self.report.stale_suppressions.retain(|stale| {
            exact
                .report
                .stale_suppressions
                .iter()
                .any(|other| other.path == stale.path && other.line == stale.line)
        });
        self.suppressions_by_file.extend(exact.suppressions_by_file);
        self.ranges_by_file.extend(exact.ranges_by_file);
    }
}

/// Drop the clones that a suppression marker hides, and give each group that
/// is left its location.
fn apply_markers(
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
fn detect_clones(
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
    let Some((exact, exact_config)) = corpus
        .exact
        .take()
        .zip(exact_copies::exact_copies_config(config))
    else {
        return detect(config, corpus);
    };
    let (mut clones, exact) =
        rayon::join(|| detect(config, corpus), || detect(&exact_config, *exact));
    clones.add_exact_copies(exact, config);
    clones
}

fn detect_clones_in_mode(
    config: &DuplicationConfig,
    corpus: PreparedCorpus,
    focus_files: Option<&FxHashSet<PathBuf>>,
) -> DetectedClones {
    let PreparedCorpus {
        mut file_data,
        totals,
        stale_check,
        already_focus_filtered,
        exact: _,
    } = corpus;
    let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
        config.mode,
        &config.normalization,
    ));
    let suppressions_by_file: FxHashMap<PathBuf, Vec<Suppression>> = file_data
        .iter()
        .filter(|file| !file.suppressions.is_empty())
        .map(|file| (file.path.clone(), file.suppressions.clone()))
        .collect();
    let ranges_by_file = range_mask::ranges_by_file(&file_data);
    range_mask::mask_range_tokens(&mut file_data);
    let near_result = detect_near_matches(&mut file_data, config, normalization, focus_files);

    if file_data.len() >= config.min_corpus_size_for_shingle_filter {
        if let Some(focus_files) = focus_files {
            if !already_focus_filtered || !ranges_by_file.is_empty() {
                shingle_filter::filter_to_focus_candidates(
                    &mut file_data,
                    focus_files,
                    config.min_tokens,
                );
            }
        } else {
            shingle_filter::filter_to_duplicate_candidates(&mut file_data, config.min_tokens);
        }
    }

    shared_parse::hydrate_deferred_files(
        &mut file_data,
        TypeStripping::for_config(config),
        config.ignore_imports,
        normalization,
    );
    let detector = CloneDetector::new(config.min_tokens, config.min_lines, config.skip_local)
        .with_identifier_consistency(consistency_scope_for_plan(normalization));
    let mut report = detector.detect_tokenized(file_data, focus_files, Some(totals));

    let counted = report.clone_groups.len();
    if let Some(mut result) = near_result {
        near::suppress_exact_covered_near_groups(&mut result.clone_groups, &report.clone_groups);
        report.clone_groups.extend(
            result
                .clone_groups
                .into_iter()
                .map(near::NearCloneGroup::into_clone_group),
        );
        report.stats.near_candidates_skipped = result.skipped_candidates;
    }

    report.stale_suppressions = stale_check.finish(&report.clone_groups, &detector, config);
    DetectedClones {
        near_groups: report.clone_groups.split_off(counted),
        report,
        suppressions_by_file,
        ranges_by_file,
    }
}

/// Run clone detection over a prepared corpus, then apply suppression and
/// min-occurrence filters, family grouping, mirrored-directory detection, and
/// final sorting.
fn detect_and_postprocess(
    root: &Path,
    config: &DuplicationConfig,
    corpus: PreparedCorpus,
    focus_files: Option<&FxHashSet<PathBuf>>,
    symlinks: &SymlinkMemo<'_>,
) -> (
    DuplicationReport,
    Vec<crate::duplication::IgnoredCloneGroup>,
) {
    let DetectedClones {
        mut report,
        near_groups,
        suppressions_by_file,
        ranges_by_file,
    } = detect_clones(root, config, corpus, focus_files);

    // A suppression can cover either kind of match. Only counted groups
    // contribute to the report statistics and audit attribution.
    let filter = |report: &mut DuplicationReport| {
        let ignored = apply_ignored_clones_filter(report, &config.ignored_clones);
        if location::apply_test_minimums(report, config)
            || !ranges_by_file.is_empty()
            || !suppressions_by_file.is_empty()
        {
            report.stats = crate::duplication::recompute_stats(report);
        }
        apply_min_occurrences_filter(report, config.min_occurrences);
        if !config.ignore_symlinks {
            mark_symlinked_instances(report, symlinks);
        }
        ignored
    };
    if !near_groups.is_empty() {
        let mut advisory = DuplicationReport {
            clone_groups: near_groups,
            ..DuplicationReport::default()
        };
        apply_markers(
            &mut advisory,
            &ranges_by_file,
            &suppressions_by_file,
            root,
            config,
        );
        filter(&mut advisory);
        report.near_clone_groups = advisory.clone_groups;
    }
    let ignored = filter(&mut report);
    report.clone_families = families::group_into_families(&report.clone_groups, root);
    report.mirrored_directories =
        families::detect_mirrored_directories(&report.clone_families, root);
    report.stats.clone_families = report.clone_families.len();
    report.sort();
    (report, ignored)
}

/// Remove the groups that `ignored` names, and return them with the key that
/// hid each one.
fn apply_ignored_clones_filter(
    report: &mut DuplicationReport,
    ignored: &[String],
) -> Vec<crate::duplication::IgnoredCloneGroup> {
    if ignored.is_empty() || report.clone_groups.is_empty() {
        return Vec::new();
    }

    let ignored = ignored.iter().map(String::as_str).collect::<FxHashSet<_>>();
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let mut hidden = Vec::new();
    for group in std::mem::take(&mut report.clone_groups) {
        let key = fingerprints.ignored_clone_key_for_group(&group);
        if ignored.contains(key.as_str()) {
            hidden.push(crate::duplication::IgnoredCloneGroup { key, group });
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
    report.stats = crate::duplication::recompute_stats(report);
    hidden
}

/// Run duplication detection with optional focus files and token cache.
///
/// With `focus_files`, all files stay in the matching corpus, but the report
/// keeps only clone groups that touch a focus file. This keeps changed-file
/// versus unchanged-file matches for diff-scoped audit runs. With
/// `cache_root`, the persistent token cache is used.
pub fn detect_duplication(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
    focus_files: Option<&FxHashSet<PathBuf>>,
    cache_root: Option<&Path>,
) -> DuplicationAnalysis {
    detect_duplication_sharing_parse(root, files, config, focus_files, cache_root, None)
}

/// [`detect_duplication`] that takes the tokens of a file from `shared_parse`
/// when the token cache has no entry for it.
pub fn detect_duplication_sharing_parse(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
    focus_files: Option<&FxHashSet<PathBuf>>,
    cache_root: Option<&Path>,
    shared_parse: Option<&SharedParseTokens>,
) -> DuplicationAnalysis {
    detect_duplication_sharing_parse_with_delta(&SharedParseDuplicateInput {
        root,
        files,
        config,
        focus_files,
        cache_root,
        shared_parse,
        delta_slot: None,
        discovered_symlinks: None,
    })
}

/// Inputs for [`detect_duplication_sharing_parse_with_delta`].
pub struct SharedParseDuplicateInput<'a> {
    /// Project root directory.
    pub root: &'a Path,
    /// Discovered files to analyze.
    pub files: &'a [DiscoveredFile],
    /// Duplication configuration.
    pub config: &'a DuplicationConfig,
    /// Optional changed-file focus set.
    pub focus_files: Option<&'a FxHashSet<PathBuf>>,
    /// Optional cache root directory.
    pub cache_root: Option<&'a Path>,
    /// Optional shared parse tokens from the dead-code pass.
    pub shared_parse: Option<&'a SharedParseTokens>,
    /// Optional slot capturing HEAD's pre-detection corpus for an in-memory
    /// base delta pass.
    pub delta_slot: Option<&'a AuditDupeDeltaSlot>,
    /// Optional symlink facts recorded during file discovery.
    pub discovered_symlinks: Option<&'a fallow_types::discover::DiscoveredSymlinks>,
}

/// Like [`detect_duplication_sharing_parse`], also capturing the pre-detection
/// tokenized corpus into `delta_slot` when provided.
pub fn detect_duplication_sharing_parse_with_delta(
    input: &SharedParseDuplicateInput<'_>,
) -> DuplicationAnalysis {
    let &SharedParseDuplicateInput {
        root,
        files,
        config,
        focus_files,
        cache_root,
        shared_parse,
        delta_slot,
        discovered_symlinks,
    } = input;
    let _span = tracing::info_span!("find_duplication").entered();

    let local = std::sync::OnceLock::new();
    let extra_ignores = shared_parse::detection_ignores(config, shared_parse, &local);
    let default_count = extra_ignores.map_or(0, |ignores| ignores.defaults.len());
    let default_skip_counts = std::iter::repeat_with(|| AtomicUsize::new(0))
        .take(default_count)
        .collect::<Vec<_>>();

    let symlinks = discovered_symlinks.map_or_else(
        || SymlinkMemo::new(root),
        |known| SymlinkMemo::from_discovered(root, known),
    );

    let corpus = tokenize_corpus_for_duplication(TokenizeCorpusInput {
        root,
        files,
        config,
        extra_ignores,
        default_skip_counts: &default_skip_counts,
        cache_root,
        cache_file: TokenCacheFile::Main,
        shared_parse,
        focus_files,
        retain_full_corpus: delta_slot.is_some(),
        symlinks: &symlinks,
    });
    let problems = range_mask::collect_problems(&corpus, focus_files);
    let prepared = match delta_slot {
        Some(slot) => delta::capture_corpus_for_delta(corpus, slot, focus_files, config),
        None => PreparedCorpus::new(corpus, focus_files, config),
    };
    let (mut report, ignored_clone_groups) =
        detect_and_postprocess(root, config, prepared, focus_files, &symlinks);
    report.range_marker_problems = problems;

    let default_ignore_skips = build_default_ignore_skips(extra_ignores, &default_skip_counts);

    DuplicationAnalysis {
        report,
        default_ignore_skips,
        ignored_clone_groups,
    }
}

/// Tokenize a file that the token cache does not hold.
fn tokenize_uncached_file(
    file: &DiscoveredFile,
    ctx: &DuplicationTokenizeContext<'_>,
    metadata: Option<std::fs::Metadata>,
) -> Option<TokenizeOutcome> {
    if let Some(shared) = ctx.shared_parse.and_then(|s| s.take(&file.path)) {
        return shared_parse::tokenized_file_from_shared(
            &file.path,
            shared,
            metadata,
            ctx.config.min_tokens,
        );
    }
    let entry = focused_stream::read_token_cache_entry(file, ctx)?;
    shared_parse::tokenized_file_from_entry(&file.path, entry, metadata, ctx.config.min_tokens)
}

/// The number of files that count for `minCorpusSizeForTokenCache`. The count
/// can include symlinks that the run then skips. A project below the minimum
/// gives its file count without a check of the ignore patterns.
pub fn token_cache_corpus_size(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
) -> usize {
    if files.len() < config.min_corpus_size_for_token_cache {
        return files.len();
    }
    let local = std::sync::OnceLock::new();
    let Some(ignores) = shared_parse::detection_ignores(config, None, &local) else {
        return files.len();
    };
    files
        .par_iter()
        .filter(|file| {
            let relative = file.path.strip_prefix(root).unwrap_or(&file.path);
            ignores.match_path(relative, &mut Vec::new()).is_none()
        })
        .count()
}

fn should_skip_duplicate_file(file: &DiscoveredFile, ctx: &DuplicationTokenizeContext<'_>) -> bool {
    if ctx.config.ignore_symlinks && ctx.symlinks.is_symlinked(&file.path) {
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

/// The token cache entry of `source`: the tokens, their hashes, and the
/// suppression markers outside string literals.
fn token_cache_entry(
    source: &str,
    file_tokens: tokenize::FileTokens,
    normalization: NormalizationPlan,
) -> TokenCacheEntry {
    let mut parsed = fallow_extract::suppress::scan_suppressions_from_source(source);
    range_mask::drop_markers_in_strings(&mut parsed, &file_tokens);
    let hashed_tokens = normalize_and_hash_plan(&file_tokens.tokens, normalization);
    TokenCacheEntry {
        hashed_tokens,
        file_tokens,
        suppressions: parsed.suppressions,
        range_problems: parsed.range_problems,
    }
}

const fn consistency_scope_for_plan(plan: NormalizationPlan) -> ConsistencyScope {
    if !plan.consistent_identifiers {
        return ConsistencyScope::Disabled;
    }
    match plan.identifiers {
        IdentifierBlinding::None => ConsistencyScope::Disabled,
        IdentifierBlinding::LocalsOnly => ConsistencyScope::LocalsOnly,
        IdentifierBlinding::All => ConsistencyScope::AllRoles,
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
    let track_roles = ctx.normalization.identifiers == IdentifierBlinding::LocalsOnly;
    tokenize::tokenize_file_with_role_tracking(
        &file.path,
        source,
        ctx.type_stripping,
        ctx.skip_imports,
        track_roles,
    )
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
                    if suppress::is_suppressed(supps, line as u32, Rule::CodeDuplication) {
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

/// Build a merged ignore set from built-in and user-provided duplication ignores.
#[expect(
    clippy::expect_used,
    reason = "duplicate ignore globs are validated before clone detection"
)]
fn build_ignore_set(config: &DuplicationConfig) -> Option<IgnoreSet> {
    #[cfg(test)]
    shared_parse::IGNORE_BUILDS.set(shared_parse::IGNORE_BUILDS.get() + 1);
    if !config.ignore_defaults && !config.tests.ignore && config.ignore.is_empty() {
        return None;
    }

    let mut builder = GlobSetBuilder::new();
    let mut defaults = Vec::new();

    if config.ignore_defaults {
        for pattern in DUPLICATION_DEFAULT_IGNORES {
            let glob = fallow_config::compile_path_glob(pattern)
                .expect("default duplication ignore pattern is valid");
            defaults.push(*pattern);
            builder.add(glob);
        }
    }

    if config.tests.ignore {
        location::add_test_patterns(&mut builder, config);
    }
    for pattern in &config.ignore {
        builder.add(
            fallow_config::compile_path_glob(pattern)
                .expect("duplication.ignore pattern was validated at config load time"),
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
            schema["$defs"]["DuplicationConfig"]["properties"]["ignoreDefaults"]["description"]
                .as_str()
                .expect("ignoreDefaults has a description");
        for pattern in DUPLICATION_DEFAULT_IGNORES {
            assert!(
                doc.contains(&format!("`{pattern}`")),
                "the ignoreDefaults doc does not name {pattern}"
            );
        }
    }

    #[test]
    fn find_duplication_empty_files() {
        let config = DuplicationConfig::default();
        let report = find_duplication(Path::new("/tmp"), &[], &config);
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
        let base_config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicationConfig::default()
        };
        let first = find_duplication(dir.path(), &files, &base_config);
        let group = first.clone_groups.first().expect("clone group");
        let fingerprints = CloneFingerprintSet::from_groups(&first.clone_groups);
        let ignored_key = fingerprints.ignored_clone_key_for_group(group);

        let ignored_config = DuplicationConfig {
            ignored_clones: vec![ignored_key],
            ..base_config
        };
        let ignored = find_duplication(dir.path(), &files, &ignored_config);
        assert!(ignored.clone_groups.is_empty());
        assert_eq!(ignored.stats.clone_groups_ignored, 1);

        let third_path = dir.path().join("c.ts");
        std::fs::write(&third_path, source).expect("write added clone");
        files.push(DiscoveredFile {
            id: FileId(2),
            path: third_path,
            size_bytes: source.len() as u64,
        });
        let resurfaced = find_duplication(dir.path(), &files, &ignored_config);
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
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicationConfig::default()
        };

        let report = find_duplication(dir.path(), &files, &config);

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
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicationConfig::default()
        };

        let report = find_duplication(dir.path(), &files, &config);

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
        let config = DuplicationConfig {
            ignore_defaults: false,
            tests: fallow_config::DuplicationTestsConfig {
                ignore: false,
                ..Default::default()
            },
            ..DuplicationConfig::default()
        };
        assert!(build_ignore_set(&config).is_none());
    }

    #[test]
    fn build_ignore_set_single_star_stays_within_one_segment() {
        let config = DuplicationConfig {
            ignore_defaults: false,
            tests: fallow_config::DuplicationTestsConfig {
                ignore: false,
                ..Default::default()
            },
            ignore: vec!["src/gen/*.ts".to_string()],
            ..DuplicationConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(ignore_set_matches(&set, "src/gen/a.ts"));
        assert!(!ignore_set_matches(&set, "src/gen/deep/a.ts"));
    }

    #[test]
    fn build_ignore_set_merges_defaults_with_user_patterns() {
        let config = DuplicationConfig {
            ignore: vec!["**/foo/**".to_string()],
            ..DuplicationConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(ignore_set_matches(&set, ".next/static/chunks/app.js"));
        assert!(ignore_set_matches(&set, "src/foo.test.ts"));
        assert!(ignore_set_matches(&set, "src/foo.spec.tsx"));
        assert!(ignore_set_matches(&set, "src/__tests__/foo.ts"));
        assert!(ignore_set_matches(&set, "src/__mocks__/foo.ts"));
        assert!(ignore_set_matches(&set, "tests/helper.ts"));
        assert!(ignore_set_matches(&set, "src/foo/generated.js"));
    }

    #[test]
    fn build_ignore_set_ignore_defaults_false_uses_only_user_patterns() {
        let config = DuplicationConfig {
            ignore_defaults: false,
            tests: fallow_config::DuplicationTestsConfig {
                ignore: false,
                ..Default::default()
            },
            ignore: vec!["**/foo/**".to_string()],
            ..DuplicationConfig::default()
        };
        let set = build_ignore_set(&config).expect("ignore set");
        assert!(!ignore_set_matches(&set, ".next/static/chunks/app.js"));
        assert!(!ignore_set_matches(&set, "src/foo.test.ts"));
        assert!(!ignore_set_matches(&set, "src/foo.spec.tsx"));
        assert!(!ignore_set_matches(&set, "src/__tests__/foo.ts"));
        assert!(!ignore_set_matches(&set, "src/__mocks__/foo.ts"));
        assert!(ignore_set_matches(&set, "src/foo/generated.js"));
    }

    fn duplicate_test_fixture() -> (tempfile::TempDir, Vec<DiscoveredFile>) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let tests_dir = dir.path().join("src").join("__tests__");
        std::fs::create_dir_all(&tests_dir).expect("create tests dir");
        let code = "\nexport function repeatedTestHelper(input: string): string {\n    const trimmed = input.trim();\n    const lowered = trimmed.toLowerCase();\n    const compact = lowered.replaceAll(\" \", \"-\");\n    return compact;\n}\n";
        let files = ["first.test.ts", "second.test.ts"]
            .into_iter()
            .enumerate()
            .map(|(idx, name)| {
                let path = tests_dir.join(name);
                std::fs::write(&path, code).expect("write test fixture");
                DiscoveredFile {
                    id: FileId(idx as u32),
                    path,
                    size_bytes: code.len() as u64,
                }
            })
            .collect();
        (dir, files)
    }

    #[test]
    fn test_exclusion_skips_duplicate_test_files() {
        let (dir, files) = duplicate_test_fixture();
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicationConfig::default()
        };
        let run = detect_duplication(dir.path(), &files, &config, None, None);
        assert!(run.report.clone_groups.is_empty());
        assert_eq!(run.default_ignore_skips.total, 0);
    }

    #[test]
    fn tests_ignore_false_restores_duplicate_test_files() {
        let (dir, files) = duplicate_test_fixture();
        let ignore_defaults_off = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ignore_defaults: false,
            ..DuplicationConfig::default()
        };
        assert!(
            find_duplication(dir.path(), &files, &ignore_defaults_off)
                .clone_groups
                .is_empty()
        );
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            tests: fallow_config::DuplicationTestsConfig {
                ignore: false,
                ..Default::default()
            },
            ..DuplicationConfig::default()
        };
        assert!(
            !find_duplication(dir.path(), &files, &config)
                .clone_groups
                .is_empty()
        );
    }

    #[test]
    fn find_duplication_with_real_files() {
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

        let config = DuplicationConfig {
            min_tokens: 10,
            min_lines: 2,
            ..DuplicationConfig::default()
        };

        let report = find_duplication(dir.path(), &files, &config);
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
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicationConfig::default()
        };

        let report = find_duplication(dir.path(), &files, &config);

        assert!(!report.clone_groups.is_empty());
        assert_eq!(report.stats.total_files, 3);
        assert!(report.stats.total_tokens > report.stats.duplicated_tokens);
    }

    #[test]
    fn find_duplication_cached_skips_token_cache_for_small_corpus() {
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
        let config = DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ..DuplicationConfig::default()
        };
        let cache_root = dir.path().join(".fallow");

        let report =
            detect_duplication(dir.path(), &files, &config, None, Some(&cache_root)).report;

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

        let config_for = |min_corpus_size_for_shingle_filter| DuplicationConfig {
            mode: DetectionMode::Exact,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(changed_path);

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
    fn find_duplication_touching_files_keeps_cross_corpus_matches_only_for_focus() {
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

        let config = DuplicationConfig {
            mode: DetectionMode::Exact,
            min_tokens: 5,
            min_lines: 2,
            min_corpus_size_for_shingle_filter: 1,
            ..DuplicationConfig::default()
        };
        let mut focus = FxHashSet::default();
        focus.insert(changed_path.clone());

        let full_report = find_duplication(dir.path(), &files, &config);
        let report = detect_duplication(dir.path(), &files, &config, Some(&focus), None).report;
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

            let config = DuplicationConfig {
                min_tokens: 10,
                min_lines: 2,
                ..DuplicationConfig::default()
            };

            let report = find_duplication(dir.path(), &files, &config);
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

        let default_config = DuplicationConfig {
            min_tokens: 10,
            min_lines: 2,
            ..DuplicationConfig::default()
        };
        let baseline = find_duplication(dir.path(), &files, &default_config);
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

        let raised_config = DuplicationConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 3,
            ..DuplicationConfig::default()
        };
        let report = find_duplication(dir.path(), &files, &raised_config);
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

        let config = DuplicationConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 3,
            ..DuplicationConfig::default()
        };
        let report = find_duplication(dir.path(), &files, &config);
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
        let mut config = DuplicationConfig {
            min_tokens: 10,
            min_lines: 2,
            min_occurrences: 2,
            ..DuplicationConfig::default()
        };

        let original = find_duplication(dir.path(), &files, &config);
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

        let marked = find_duplication(dir.path(), &files, &config);
        let [group] = marked.clone_groups.as_slice() else {
            panic!("expected one clone group after suppression");
        };
        assert_eq!(group.instances.len(), 2);

        config.min_occurrences = 3;
        let report = find_duplication(dir.path(), &files, &config);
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

    #[test]
    fn structural_mode_matches_renamed_locals_and_strips_body_types() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a_src = "import { formatDate } from './fmt';
export function renderInvoice(order: Order, locale: string): string {
  const total: number = order.items.reduce((sum: number, item: LineItem) => sum + item.price, 0);
  const label: string = formatDate(order.createdAt, locale);
  if (total <= 0) {
    return `${label}:empty`;
  }
  return `${label}:${total.toFixed(2)}`;
}
";
        let b_src = "import { formatDate } from './fmt';
export function renderReceipt(cart, lang) {
  const amount = cart.items.reduce((acc, entry) => acc + entry.price, 0);
  const stamp = formatDate(cart.createdAt, lang);
  if (amount <= 0) {
    return `${stamp}:empty`;
  }
  return `${stamp}:${amount.toFixed(2)}`;
}
";
        let a_path = dir.path().join("invoice.ts");
        let b_path = dir.path().join("receipt.js");
        std::fs::write(&a_path, a_src).expect("write a");
        std::fs::write(&b_path, b_src).expect("write b");

        let files = vec![
            DiscoveredFile {
                id: crate::discover::FileId(0),
                path: a_path,
                size_bytes: a_src.len() as u64,
            },
            DiscoveredFile {
                id: crate::discover::FileId(1),
                path: b_path,
                size_bytes: b_src.len() as u64,
            },
        ];
        let config = DuplicationConfig {
            mode: fallow_config::DetectionMode::Structural,
            min_tokens: 30,
            min_lines: 4,
            ..DuplicationConfig::default()
        };
        let report = find_duplication(dir.path(), &files, &config);
        assert_eq!(
            report.clone_groups.len(),
            1,
            "expected TS and JS copies with renamed locals to match under structural plan"
        );
    }
}
