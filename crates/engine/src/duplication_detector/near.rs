//! Bounded function-scoped near-miss clone detection.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use fallow_config::{DetectionMode, NormalizationConfig, ResolvedNormalization};
use oxc_span::Span;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::TokenizedFile;
use super::normalize::{HashedToken, normalize_and_hash_resolved};
use super::tokenize::{FragmentTokenizationStrategy, TokenStream, tokenize_fragment};
use super::types::{CloneGroup, CloneGroupKind, CloneInstance};

const SHINGLE_TOKENS: usize = 7;
const SHINGLE_BASE: u64 = 1_000_003;
const MINHASH_VALUES: usize = 64;
const MINHASH_BANDS: usize = 16;
const MINHASH_ROWS: usize = MINHASH_VALUES / MINHASH_BANDS;
const MAX_BUCKET_MEMBERS: usize = 256;
const MAX_CANDIDATES_PER_FUNCTION: usize = 256;
const MAX_CANDIDATE_CHECKS: usize = 1_000_000;
const MAX_CLUSTER_MEMBERS: usize = 64;
const MIN_SIMILARITY: f64 = 0.80;
const MINHASH_SEED_BASE: u64 = 0x243f_6a88_85a3_08d3;
const MINHASH_SEED_STEP: u64 = 0x9e37_79b9_7f4a_7c15;
const MINHASH_SEEDS: [u64; MINHASH_VALUES] = {
    let mut seeds = [0_u64; MINHASH_VALUES];
    let mut i = 0;
    while i < MINHASH_VALUES {
        seeds[i] = MINHASH_SEED_BASE.wrapping_add((i as u64).wrapping_mul(MINHASH_SEED_STEP));
        i += 1;
    }
    seeds
};

/// Inputs for one near-miss detection run.
pub(super) struct NearDetectionInput<'a> {
    pub(super) files: &'a [TokenizedFile],
    pub(super) min_tokens: usize,
    pub(super) min_lines: usize,
    pub(super) skip_local: bool,
    /// When present, every emitted group must contain at least one focused file.
    pub(super) focus_files: Option<&'a FxHashSet<PathBuf>>,
}

/// Bounded near-miss results plus visible truncation metadata.
pub(super) struct NearDetectionResult {
    pub(super) clone_groups: Vec<NearCloneGroup>,
    pub(super) skipped_candidates: usize,
}

/// Internal near-clone representation with a required similarity invariant.
pub(super) struct NearCloneGroup {
    instances: Vec<CloneInstance>,
    token_count: usize,
    line_count: usize,
    similarity: f64,
}

impl NearCloneGroup {
    pub(super) fn into_clone_group(self) -> CloneGroup {
        CloneGroup {
            instances: self.instances,
            token_count: self.token_count,
            line_count: self.line_count,
            similarity: Some(self.similarity),
            ..Default::default()
        }
    }
}

#[derive(Debug)]
struct FunctionCandidate<'a> {
    file: &'a Path,
    source: &'a str,
    span: Span,
    token_count: usize,
    shingles: Vec<u64>,
    signature: [u64; MINHASH_VALUES],
    start_line: usize,
    end_line: usize,
    start_col: usize,
    end_col: usize,
    focused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BandKey([u64; MINHASH_ROWS]);

#[derive(Default)]
struct BandBucket {
    members: Vec<usize>,
    omitted: usize,
}

#[derive(Default)]
struct CheckBudget {
    used: usize,
    skipped: usize,
}

impl CheckBudget {
    fn charge(&mut self) -> bool {
        if self.used >= MAX_CANDIDATE_CHECKS {
            self.skipped = self.skipped.saturating_add(1);
            return false;
        }
        self.used += 1;
        true
    }

    fn skip(&mut self, count: usize) {
        self.skipped = self.skipped.saturating_add(count);
    }
}

struct UnionFind {
    parent: Vec<usize>,
    size: Vec<usize>,
}

impl UnionFind {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            size: vec![1; len],
        }
    }

    fn find(&mut self, value: usize) -> usize {
        if self.parent[value] != value {
            self.parent[value] = self.find(self.parent[value]);
        }
        self.parent[value]
    }

    fn union(&mut self, left: usize, right: usize) {
        let mut left_root = self.find(left);
        let mut right_root = self.find(right);
        if left_root == right_root {
            return;
        }
        if self.size[left_root] < self.size[right_root] {
            std::mem::swap(&mut left_root, &mut right_root);
        }
        self.parent[right_root] = left_root;
        self.size[left_root] += self.size[right_root];
    }
}

/// Detect near-miss function clones with bounded deterministic candidate work.
pub(super) fn detect_near_clones(input: &NearDetectionInput<'_>) -> NearDetectionResult {
    if input.min_tokens == 0 || input.files.is_empty() {
        return NearDetectionResult {
            clone_groups: Vec::new(),
            skipped_candidates: 0,
        };
    }

    let candidates = build_candidates(input);
    if candidates.len() < 2 {
        return NearDetectionResult {
            clone_groups: Vec::new(),
            skipped_candidates: 0,
        };
    }

    let mut similarities = FxHashMap::default();
    let mut budget = CheckBudget::default();
    let mut union_find = candidate_components(&candidates, &mut similarities, &mut budget);
    let components = collect_components(&mut union_find, candidates.len());
    let clusters = complete_link_clusters(components, &candidates, &mut similarities, &mut budget);
    let mut clone_groups = clusters
        .into_iter()
        .filter(|cluster| cluster.len() >= 2)
        .filter(|cluster| {
            input.focus_files.is_none() || cluster.iter().any(|&id| candidates[id].focused)
        })
        .filter_map(|cluster| {
            build_clone_group(&cluster, &candidates, &similarities, input.skip_local)
        })
        .collect::<Vec<_>>();
    sort_groups(&mut clone_groups);

    tracing::debug!(
        functions = candidates.len(),
        near_groups = clone_groups.len(),
        candidate_checks = budget.used,
        skipped_candidates = budget.skipped,
        "bounded near-miss clone detection"
    );

    NearDetectionResult {
        clone_groups,
        skipped_candidates: budget.skipped,
    }
}

/// Span-order classification for a file's token stream during near-clone extraction.
enum TokenSpanOrder {
    /// Every token has `start <= end` and `start` is non-decreasing.
    Sorted,
    /// Every token has `start <= end`, but `start` is not monotonic.
    /// Entries hold `(start, end, original_index, hash)` sorted by `(start, original_index)`.
    Reordered(Vec<(u32, u32, usize, u64)>),
    /// At least one token has `start > end`; fall back to a linear span check.
    Unsorted,
}

fn classify_token_spans(tokens: &TokenStream, hashes: &[HashedToken]) -> TokenSpanOrder {
    let len = tokens.len().min(hashes.len());
    let mut all_valid = true;
    let mut non_decreasing = true;
    let mut prev_start = 0_u32;
    for (i, span) in tokens.spans().take(len).enumerate() {
        if span.start > span.end {
            all_valid = false;
            break;
        }
        if i > 0 && span.start < prev_start {
            non_decreasing = false;
        }
        prev_start = span.start;
    }
    if !all_valid {
        return TokenSpanOrder::Unsorted;
    }
    if non_decreasing {
        return TokenSpanOrder::Sorted;
    }
    let mut entries: Vec<(u32, u32, usize, u64)> = tokens
        .spans()
        .take(len)
        .zip(&hashes[..len])
        .enumerate()
        .map(|(index, (span, token))| (span.start, span.end, index, token.hash))
        .collect();
    entries.sort_unstable_by_key(|&(start, _, index, _)| (start, index));
    TokenSpanOrder::Reordered(entries)
}

fn collect_hashes_in_span(
    order: &TokenSpanOrder,
    tokens: &TokenStream,
    semantic_hashes: &[HashedToken],
    span: Span,
    out: &mut Vec<u64>,
    reordered_scratch: &mut Vec<(usize, u64)>,
) {
    out.clear();
    let len = tokens.len().min(semantic_hashes.len());
    match order {
        TokenSpanOrder::Sorted => {
            collect_sorted_hashes(tokens, &semantic_hashes[..len], span, out);
        }
        TokenSpanOrder::Reordered(entries) => {
            collect_reordered_hashes(entries, span, out, reordered_scratch);
        }
        TokenSpanOrder::Unsorted => {
            collect_unsorted_hashes(tokens, &semantic_hashes[..len], span, out);
        }
    }
}

fn collect_sorted_hashes(
    tokens: &TokenStream,
    semantic_hashes: &[HashedToken],
    span: Span,
    out: &mut Vec<u64>,
) {
    let start_idx = tokens.partition_point_start_in(semantic_hashes.len(), span.start);
    for (index, token) in semantic_hashes.iter().enumerate().skip(start_idx) {
        let Some(t) = tokens.span_at(index) else {
            break;
        };
        if t.start > span.end {
            break;
        }
        if t.end <= span.end {
            out.push(token.hash);
        }
    }
}

fn collect_reordered_hashes(
    entries: &[(u32, u32, usize, u64)],
    span: Span,
    out: &mut Vec<u64>,
    reordered_scratch: &mut Vec<(usize, u64)>,
) {
    reordered_scratch.clear();
    let start_idx = entries.partition_point(|&(start, _, _, _)| start < span.start);
    for &(start, end, orig_idx, hash) in &entries[start_idx..] {
        if start > span.end {
            break;
        }
        if end <= span.end {
            reordered_scratch.push((orig_idx, hash));
        }
    }
    reordered_scratch.sort_unstable_by_key(|&(orig_idx, _)| orig_idx);
    out.extend(reordered_scratch.iter().map(|&(_, hash)| hash));
}

fn collect_unsorted_hashes(
    tokens: &TokenStream,
    semantic_hashes: &[HashedToken],
    span: Span,
    out: &mut Vec<u64>,
) {
    for (t, token) in tokens
        .spans()
        .take(semantic_hashes.len())
        .zip(semantic_hashes)
    {
        if span.start <= t.start && t.end <= span.end {
            out.push(token.hash);
        }
    }
}

#[derive(Default)]
struct FileCandidateScratch {
    spans: Vec<Span>,
    hashes: Vec<u64>,
    reordered: Vec<(usize, u64)>,
}

struct CandidateBuildConfig<'a> {
    semantic: ResolvedNormalization,
    min_tokens: usize,
    min_lines: usize,
    normalized_focus: Option<&'a FxHashSet<PathBuf>>,
}

fn build_candidates<'a>(input: &'a NearDetectionInput<'a>) -> Vec<FunctionCandidate<'a>> {
    let normalized_focus = input.focus_files.map(|files| {
        files
            .iter()
            .map(|path| dunce::simplified(path).to_path_buf())
            .collect::<FxHashSet<_>>()
    });
    let build_config = CandidateBuildConfig {
        semantic: ResolvedNormalization::resolve(
            DetectionMode::Loose,
            &NormalizationConfig::default(),
        ),
        min_tokens: input.min_tokens,
        min_lines: input.min_lines,
        normalized_focus: normalized_focus.as_ref(),
    };

    let mut indexed_candidates: Vec<(usize, FunctionCandidate<'a>)> = input
        .files
        .par_iter()
        .enumerate()
        .fold(
            || (Vec::new(), FileCandidateScratch::default()),
            |(mut out, mut scratch), (file_index, file)| {
                append_file_candidates(file_index, file, &build_config, &mut scratch, &mut out);
                (out, scratch)
            },
        )
        .map(|(out, _)| out)
        .reduce(Vec::new, |mut left, mut right| {
            if left.len() < right.len() {
                std::mem::swap(&mut left, &mut right);
            }
            left.append(&mut right);
            left
        });

    indexed_candidates.sort_unstable_by(|(left_idx, left), (right_idx, right)| {
        left.file
            .cmp(right.file)
            .then(left.span.start.cmp(&right.span.start))
            .then(left.span.end.cmp(&right.span.end))
            .then(left_idx.cmp(right_idx))
    });
    indexed_candidates
        .into_iter()
        .map(|(_, candidate)| candidate)
        .collect()
}

fn append_file_candidates<'a>(
    file_index: usize,
    file: &'a TokenizedFile,
    cfg: &CandidateBuildConfig<'_>,
    scratch: &mut FileCandidateScratch,
    out: &mut Vec<(usize, FunctionCandidate<'a>)>,
) {
    if file.file_tokens.function_spans.is_empty() || file.file_tokens.tokens.len() < cfg.min_tokens
    {
        return;
    }

    let semantic_hashes = normalize_and_hash_resolved(&file.file_tokens.tokens, cfg.semantic);
    let order = classify_token_spans(&file.file_tokens.tokens, &semantic_hashes);

    scratch.spans.clear();
    scratch
        .spans
        .extend_from_slice(&file.file_tokens.function_spans);
    scratch
        .spans
        .sort_unstable_by_key(|span| (span.start, span.end));
    scratch.spans.dedup();

    let focused = cfg
        .normalized_focus
        .is_some_and(|focus| focus.contains(dunce::simplified(&file.path)));
    let mut lines: Option<Vec<usize>> = None;

    for i in 0..scratch.spans.len() {
        let span = scratch.spans[i];
        collect_hashes_in_span(
            &order,
            &file.file_tokens.tokens,
            &semantic_hashes,
            span,
            &mut scratch.hashes,
            &mut scratch.reordered,
        );
        if scratch.hashes.len() < cfg.min_tokens {
            continue;
        }
        let line_offsets = lines.get_or_insert_with(|| line_table(&file.file_tokens.source));
        let Some(location) = function_location(&file.file_tokens.source, span, line_offsets) else {
            continue;
        };
        if location.end_line.saturating_sub(location.start_line) + 1 < cfg.min_lines {
            continue;
        }
        let shingles = rolling_shingles(&scratch.hashes);
        if shingles.is_empty() {
            continue;
        }
        out.push((
            file_index,
            FunctionCandidate {
                file: file.path.as_path(),
                source: file.file_tokens.source.as_str(),
                span,
                token_count: scratch.hashes.len(),
                signature: minhash_signature(&shingles),
                shingles,
                start_line: location.start_line,
                end_line: location.end_line,
                start_col: location.start_col,
                end_col: location.end_col,
                focused,
            },
        ));
    }
}

struct FunctionLocation {
    start_line: usize,
    end_line: usize,
    start_col: usize,
    end_col: usize,
}

fn function_location(source: &str, span: Span, lines: &[usize]) -> Option<FunctionLocation> {
    let start = span.start as usize;
    let end = span.end as usize;
    if start >= end
        || end > source.len()
        || !source.is_char_boundary(start)
        || !source.is_char_boundary(end)
    {
        return None;
    }
    let (start_line, start_col) = byte_offset_to_line_col(start, lines);
    let (end_line, end_col) = byte_offset_to_line_col(end, lines);
    Some(FunctionLocation {
        start_line,
        end_line,
        start_col,
        end_col,
    })
}

fn line_table(source: &str) -> Vec<usize> {
    memchr::memchr_iter(b'\n', source.as_bytes()).collect()
}

fn byte_offset_to_line_col(offset: usize, lines: &[usize]) -> (usize, usize) {
    let line_index = lines.partition_point(|&newline| newline < offset);
    let line_start = line_index
        .checked_sub(1)
        .map_or(0, |previous| lines[previous] + 1);
    (line_index + 1, offset - line_start)
}

fn rolling_shingles(tokens: &[u64]) -> Vec<u64> {
    if tokens.is_empty() {
        return Vec::new();
    }
    let window = SHINGLE_TOKENS.min(tokens.len());
    let mut power = 1_u64;
    for _ in 1..window {
        power = power.wrapping_mul(SHINGLE_BASE);
    }
    let mut hash = 0_u64;
    for token in &tokens[..window] {
        hash = hash.wrapping_mul(SHINGLE_BASE).wrapping_add(*token);
    }
    let mut shingles = Vec::with_capacity(tokens.len() - window + 1);
    shingles.push(hash);
    for index in window..tokens.len() {
        let outgoing = tokens[index - window].wrapping_mul(power);
        hash = hash
            .wrapping_sub(outgoing)
            .wrapping_mul(SHINGLE_BASE)
            .wrapping_add(tokens[index]);
        shingles.push(hash);
    }
    shingles.sort_unstable();
    shingles.dedup();
    shingles
}

fn minhash_signature(shingles: &[u64]) -> [u64; MINHASH_VALUES] {
    let mut signature = [u64::MAX; MINHASH_VALUES];
    for &shingle in shingles {
        for (slot, &seed) in signature.iter_mut().zip(&MINHASH_SEEDS) {
            let mixed = mix64(shingle ^ seed);
            if mixed < *slot {
                *slot = mixed;
            }
        }
    }
    signature
}

fn mix64(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn candidate_components(
    candidates: &[FunctionCandidate<'_>],
    similarities: &mut FxHashMap<(usize, usize), f64>,
    budget: &mut CheckBudget,
) -> UnionFind {
    let mut buckets: FxHashMap<BandKey, BandBucket> = FxHashMap::default();
    let mut union_find = UnionFind::new(candidates.len());
    let mut collisions: FxHashMap<usize, usize> = FxHashMap::default();
    let mut ranked: Vec<(usize, usize)> = Vec::new();

    for candidate_id in 0..candidates.len() {
        let candidate = &candidates[candidate_id];
        collisions.clear();
        let keys = band_keys(&candidate.signature);
        for key in &keys {
            if let Some(bucket) = buckets.get(key) {
                budget.skip(bucket.omitted);
                for &other_id in &bucket.members {
                    *collisions.entry(other_id).or_insert(0) += 1;
                }
            }
        }
        ranked.clear();
        ranked.extend(
            collisions
                .iter()
                .map(|(&other_id, &bands)| (other_id, bands)),
        );
        ranked.sort_unstable_by_key(|&(other_id, bands)| (Reverse(bands), other_id));
        if ranked.len() > MAX_CANDIDATES_PER_FUNCTION {
            budget.skip(ranked.len() - MAX_CANDIDATES_PER_FUNCTION);
            ranked.truncate(MAX_CANDIDATES_PER_FUNCTION);
        }

        for &(other_id, _) in &ranked {
            if spans_overlap(candidate, &candidates[other_id]) {
                continue;
            }
            let Some(similarity) =
                checked_similarity(candidate_id, other_id, candidates, similarities, budget)
            else {
                continue;
            };
            if similarity >= MIN_SIMILARITY {
                union_find.union(candidate_id, other_id);
            }
        }

        for key in keys {
            let bucket = buckets.entry(key).or_default();
            if bucket.members.len() < MAX_BUCKET_MEMBERS {
                bucket.members.push(candidate_id);
            } else {
                bucket.omitted = bucket.omitted.saturating_add(1);
            }
        }
    }
    union_find
}

fn band_keys(signature: &[u64; MINHASH_VALUES]) -> [BandKey; MINHASH_BANDS] {
    std::array::from_fn(|band| {
        let start = band * MINHASH_ROWS;
        BandKey([
            signature[start],
            signature[start + 1],
            signature[start + 2],
            signature[start + 3],
        ])
    })
}

fn spans_overlap(left: &FunctionCandidate<'_>, right: &FunctionCandidate<'_>) -> bool {
    left.file == right.file
        && left.span.start.max(right.span.start) < left.span.end.min(right.span.end)
}

fn checked_similarity(
    left: usize,
    right: usize,
    candidates: &[FunctionCandidate<'_>],
    similarities: &mut FxHashMap<(usize, usize), f64>,
    budget: &mut CheckBudget,
) -> Option<f64> {
    let key = ordered_pair(left, right);
    if let Some(similarity) = similarities.get(&key) {
        return Some(*similarity);
    }
    if !budget.charge() {
        return None;
    }
    let similarity = jaccard(&candidates[left].shingles, &candidates[right].shingles);
    similarities.insert(key, similarity);
    Some(similarity)
}

const fn ordered_pair(left: usize, right: usize) -> (usize, usize) {
    if left < right {
        (left, right)
    } else {
        (right, left)
    }
}

fn jaccard(left: &[u64], right: &[u64]) -> f64 {
    let mut left_index = 0;
    let mut right_index = 0;
    let mut intersection = 0_usize;
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(&right[right_index]) {
            std::cmp::Ordering::Less => left_index += 1,
            std::cmp::Ordering::Greater => right_index += 1,
            std::cmp::Ordering::Equal => {
                intersection += 1;
                left_index += 1;
                right_index += 1;
            }
        }
    }
    let union = left.len() + right.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

fn collect_components(union_find: &mut UnionFind, len: usize) -> Vec<Vec<usize>> {
    let mut by_root: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for member in 0..len {
        by_root
            .entry(union_find.find(member))
            .or_default()
            .push(member);
    }
    let mut components = by_root
        .into_values()
        .filter(|component| component.len() >= 2)
        .collect::<Vec<_>>();
    components.sort_by_key(|component| component[0]);
    components
}

fn complete_link_clusters(
    components: Vec<Vec<usize>>,
    candidates: &[FunctionCandidate<'_>],
    similarities: &mut FxHashMap<(usize, usize), f64>,
    budget: &mut CheckBudget,
) -> Vec<Vec<usize>> {
    let mut result = Vec::new();
    for component in components {
        let members = remove_nested_members(component, candidates);
        let mut clusters: Vec<Vec<usize>> = Vec::new();
        for member in members {
            let mut target = None;
            for (index, cluster) in clusters.iter().enumerate() {
                if cluster.len() >= MAX_CLUSTER_MEMBERS {
                    budget.skip(cluster.len());
                    continue;
                }
                if cluster.iter().all(|&other| {
                    checked_similarity(member, other, candidates, similarities, budget)
                        .is_some_and(|similarity| similarity >= MIN_SIMILARITY)
                }) {
                    target = Some(index);
                    break;
                }
            }
            if let Some(index) = target {
                clusters[index].push(member);
            } else {
                clusters.push(vec![member]);
            }
        }
        result.extend(clusters.into_iter().filter(|cluster| cluster.len() >= 2));
    }
    result
}

/// Recompute the derived metrics of a near group after instance filtering.
pub(super) fn refresh_near_group_metrics(group: &mut CloneGroup) {
    if !matches!(group.kind(), CloneGroupKind::Near { .. }) || group.instances.len() < 2 {
        return;
    }

    let semantic =
        ResolvedNormalization::resolve(DetectionMode::Loose, &NormalizationConfig::default());
    let token_sequences = group
        .instances
        .iter()
        .map(|instance| {
            let tokens = tokenize_fragment(
                &instance.file,
                &instance.fragment,
                FragmentTokenizationStrategy::Function,
            );
            normalize_and_hash_resolved(&tokens.tokens, semantic)
                .into_iter()
                .map(|token| token.hash)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let shingles = token_sequences
        .iter()
        .map(|tokens| rolling_shingles(tokens))
        .collect::<Vec<_>>();

    group.token_count = token_sequences.iter().map(Vec::len).min().unwrap_or(0);
    group.line_count = group
        .instances
        .iter()
        .map(|instance| {
            instance
                .end_line
                .saturating_sub(instance.start_line)
                .saturating_add(1)
        })
        .max()
        .unwrap_or(0);
    group.similarity = shingles
        .iter()
        .enumerate()
        .flat_map(|(index, left)| {
            shingles[index + 1..]
                .iter()
                .map(move |right| jaccard(left, right))
        })
        .reduce(f64::min);
}

fn remove_nested_members(
    mut members: Vec<usize>,
    candidates: &[FunctionCandidate<'_>],
) -> Vec<usize> {
    members.sort_by_key(|&id| (Reverse(candidates[id].token_count), id));
    let mut kept = Vec::new();
    for member in members {
        if kept
            .iter()
            .all(|&other| !spans_overlap(&candidates[member], &candidates[other]))
        {
            kept.push(member);
        }
    }
    kept.sort_unstable();
    kept
}

fn build_clone_group(
    cluster: &[usize],
    candidates: &[FunctionCandidate<'_>],
    similarities: &FxHashMap<(usize, usize), f64>,
    skip_local: bool,
) -> Option<NearCloneGroup> {
    if skip_local {
        let directories = cluster
            .iter()
            .filter_map(|&id| candidates[id].file.parent())
            .collect::<FxHashSet<_>>();
        if directories.len() < 2 {
            return None;
        }
    }
    let similarity = cluster
        .iter()
        .enumerate()
        .flat_map(|(index, &left)| {
            cluster[index + 1..]
                .iter()
                .map(move |&right| *similarities.get(&ordered_pair(left, right)).unwrap_or(&0.0))
        })
        .reduce(f64::min)?;
    if similarity < MIN_SIMILARITY {
        return None;
    }
    let token_count = cluster.iter().map(|&id| candidates[id].token_count).min()?;
    let line_count = cluster
        .iter()
        .map(|&id| {
            candidates[id]
                .end_line
                .saturating_sub(candidates[id].start_line)
                + 1
        })
        .max()?;
    let instances = cluster
        .iter()
        .map(|&id| {
            let candidate = &candidates[id];
            let start = candidate.span.start as usize;
            let end = candidate.span.end as usize;
            CloneInstance {
                is_symlink: false,
                file: candidate.file.to_path_buf(),
                start_line: candidate.start_line,
                end_line: candidate.end_line,
                start_col: candidate.start_col,
                end_col: candidate.end_col,
                fragment: candidate
                    .source
                    .get(start..end)
                    .unwrap_or_default()
                    .to_owned(),
                added: None,
                token_end: None,
            }
        })
        .collect();
    Some(NearCloneGroup {
        instances,
        token_count,
        line_count,
        similarity,
    })
}

fn sort_groups(groups: &mut [NearCloneGroup]) {
    groups.sort_by(
        |left, right| match (left.instances.first(), right.instances.first()) {
            (Some(left), Some(right)) => left
                .file
                .cmp(&right.file)
                .then(left.start_line.cmp(&right.start_line))
                .then(left.start_col.cmp(&right.start_col)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        },
    );
}

/// Remove near groups already represented by one exact group covering every
/// near instance. Partial exact sub-clones do not suppress a gapped function.
pub(super) fn suppress_exact_covered_near_groups(
    near_groups: &mut Vec<NearCloneGroup>,
    exact_groups: &[CloneGroup],
) {
    if near_groups.is_empty() || exact_groups.is_empty() {
        return;
    }
    let by_file = super::exact_copies::groups_by_file(exact_groups);
    near_groups.retain(|near| {
        // A group that covers every instance must include the first file.
        let file = near.instances[0].file.as_path();
        !by_file.get(file).is_some_and(|candidates| {
            candidates
                .iter()
                .any(|exact| instances_cover(&exact.instances, &near.instances))
        })
    });
}

/// Whether each instance of `inner` lies in an instance of `outer`.
pub(super) fn instances_cover(outer: &[CloneInstance], inner: &[CloneInstance]) -> bool {
    inner.iter().all(|inner| {
        outer.iter().any(|outer| {
            outer.file == inner.file
                && location_starts_before(outer, inner)
                && location_ends_after(outer, inner)
        })
    })
}

fn location_starts_before(left: &CloneInstance, right: &CloneInstance) -> bool {
    (left.start_line, left.start_col) <= (right.start_line, right.start_col)
}

fn location_ends_after(left: &CloneInstance, right: &CloneInstance) -> bool {
    (left.end_line, left.end_col) >= (right.end_line, right.end_col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplication::normalize::normalize_and_hash_resolved;
    use crate::duplication::tokenize::tokenize_file;

    fn tokenized(path: &str, source: &str, exact_semantic: bool) -> TokenizedFile {
        let file_tokens = tokenize_file(Path::new(path), source, false);
        let mode = if exact_semantic {
            DetectionMode::Loose
        } else {
            DetectionMode::Exact
        };
        let normalization = ResolvedNormalization::resolve(mode, &NormalizationConfig::default());
        let hashed_tokens = normalize_and_hash_resolved(&file_tokens.tokens, normalization);
        TokenizedFile {
            path: PathBuf::from(path),
            hashed_tokens,
            kept_names: Vec::new(),
            file_tokens,
            metadata: None,
            suppressions: Vec::new(),
            range_problems: Vec::new(),
            file_suppressed: false,
            detail: super::super::TokenDetail::Full,
            source_digest: None,
            parse_problem: None,
        }
    }

    fn run(files: &[TokenizedFile], min_tokens: usize) -> NearDetectionResult {
        detect_near_clones(&NearDetectionInput {
            files,
            min_tokens,
            min_lines: 3,
            skip_local: false,
            focus_files: None,
        })
    }

    fn function(name: &str, changed: bool) -> String {
        let middle = if changed {
            "const offset = normalized > 10 ? 3 : 2;\n  const adjusted = normalized + offset;"
        } else {
            "const adjusted = normalized + 2;"
        };
        format!(
            "export function {name}(input: number): number {{\n  const doubled = input * 2;\n  const normalized = doubled + input;\n  {middle}\n  const bounded = Math.max(adjusted, 0);\n  const rounded = Math.round(bounded);\n  const weighted = rounded * normalized;\n  const clamped = Math.min(weighted, 1000);\n  const staged = clamped + doubled;\n  const balanced = staged - input;\n  const projected = balanced * 2;\n  const limited = Math.min(projected, 2000);\n  const restored = limited + normalized;\n  const checked = Math.max(restored, doubled);\n  const combined = checked + bounded;\n  const smoothed = Math.round(combined / 2);\n  const finalized = smoothed + staged;\n  return finalized + normalized;\n}}\n"
        )
    }

    #[test]
    fn near_clone_columns_are_byte_columns() {
        let source = "/* \u{e9} \u{1F600} */ function f() {}\nlet x = 1;";
        let lines = line_table(source);
        let start = source.find("function").expect("function keyword");
        assert_eq!(byte_offset_to_line_col(start, &lines), (1, start));
        let second = source.find("let").expect("second line");
        assert_eq!(byte_offset_to_line_col(second, &lines), (2, 0));
    }

    #[test]
    fn detects_semantic_gapped_functions_under_mild_exact_mode() {
        let files = vec![
            tokenized("src/a.ts", &function("calculate", false), false),
            tokenized("src/b.ts", &function("compute", true), false),
        ];
        let result = run(&files, 20);

        assert_eq!(result.clone_groups.len(), 1);
        let group = &result.clone_groups[0];
        assert_eq!(group.instances.len(), 2);
        assert!(group.similarity >= MIN_SIMILARITY);
    }

    #[test]
    fn rejects_functions_below_exact_jaccard_threshold() {
        let left = function("calculate", false);
        let right = "export function unrelated(value: string): string {\n  const pieces = value.split(',');\n  pieces.reverse();\n  const joined = pieces.join(':');\n  console.log(joined);\n  return joined.toUpperCase();\n}\n";
        let files = vec![
            tokenized("src/a.ts", &left, false),
            tokenized("src/b.ts", right, false),
        ];

        assert!(run(&files, 20).clone_groups.is_empty());
    }

    #[test]
    fn requires_a_focus_anchor_without_dropping_siblings() {
        let files = vec![
            tokenized("src/a.ts", &function("a", false), false),
            tokenized("src/b.ts", &function("b", true), false),
        ];
        let unrelated = FxHashSet::from_iter([PathBuf::from("src/unrelated.ts")]);
        let no_anchor = detect_near_clones(&NearDetectionInput {
            files: &files,
            min_tokens: 20,
            min_lines: 3,
            skip_local: false,
            focus_files: Some(&unrelated),
        });
        assert!(no_anchor.clone_groups.is_empty());

        let focus = FxHashSet::from_iter([PathBuf::from("src/a.ts")]);
        let anchored = detect_near_clones(&NearDetectionInput {
            files: &files,
            min_tokens: 20,
            min_lines: 3,
            skip_local: false,
            focus_files: Some(&focus),
        });
        assert_eq!(anchored.clone_groups[0].instances.len(), 2);
    }

    #[test]
    fn complete_link_splits_transitive_similarity() {
        let candidate = |file: &'static str, values: &[u64]| FunctionCandidate {
            file: Path::new(file),
            source: "",
            span: Span::new(0, 10),
            token_count: values.len(),
            shingles: values.to_vec(),
            signature: minhash_signature(values),
            start_line: 1,
            end_line: 5,
            start_col: 0,
            end_col: 1,
            focused: false,
        };
        let candidates = vec![
            candidate("a.ts", &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            candidate("b.ts", &[1, 2, 3, 4, 5, 6, 7, 8, 9, 11]),
            candidate("c.ts", &[1, 2, 3, 4, 5, 6, 7, 8, 11, 12]),
        ];
        let mut similarities = FxHashMap::default();
        similarities.insert((0, 1), 0.8);
        similarities.insert((1, 2), 0.8);
        let mut budget = CheckBudget::default();
        let clusters = complete_link_clusters(
            vec![vec![0, 1, 2]],
            &candidates,
            &mut similarities,
            &mut budget,
        );

        assert_eq!(clusters, vec![vec![0, 1]]);
        assert!(similarities[&(0, 2)] < MIN_SIMILARITY);
    }

    #[test]
    fn cluster_member_cap_reports_skipped_pair_work() {
        let paths: Vec<PathBuf> = (0..=MAX_CLUSTER_MEMBERS)
            .map(|index| PathBuf::from(format!("src/{index}.ts")))
            .collect();
        let candidates = paths
            .iter()
            .map(|path| {
                let shingles = vec![1, 2, 3, 4, 5, 6, 7];
                FunctionCandidate {
                    file: path.as_path(),
                    source: "",
                    span: Span::new(0, 10),
                    token_count: shingles.len(),
                    signature: minhash_signature(&shingles),
                    shingles,
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 1,
                    focused: false,
                }
            })
            .collect::<Vec<_>>();
        let mut similarities = FxHashMap::default();
        let mut budget = CheckBudget::default();
        let clusters = complete_link_clusters(
            vec![(0..candidates.len()).collect()],
            &candidates,
            &mut similarities,
            &mut budget,
        );

        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].len(), MAX_CLUSTER_MEMBERS);
        assert_eq!(budget.skipped, MAX_CLUSTER_MEMBERS);
    }

    #[test]
    fn refresh_near_metrics_uses_surviving_instances() {
        let source = function("same", false);
        let mut group = CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("src/a.ts"),
                    start_line: 1,
                    end_line: 20,
                    start_col: 0,
                    end_col: 1,
                    fragment: source.clone(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("src/b.ts"),
                    start_line: 3,
                    end_line: 18,
                    start_col: 0,
                    end_col: 1,
                    fragment: source,
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 0,
            line_count: 0,
            similarity: Some(MIN_SIMILARITY),
            ..Default::default()
        };

        refresh_near_group_metrics(&mut group);

        assert!(group.token_count > 0);
        assert_eq!(group.line_count, 20);
        assert_eq!(group.similarity, Some(1.0));
    }

    #[test]
    fn refresh_near_metrics_parses_embedded_language_fragments() {
        let source = function("same", false);
        for extension in ["vue", "svelte", "astro"] {
            let mut group = CloneGroup {
                instances: ["a", "b"]
                    .into_iter()
                    .map(|name| CloneInstance {
                        is_symlink: false,
                        file: PathBuf::from(format!("src/{name}.{extension}")),
                        start_line: 1,
                        end_line: 20,
                        start_col: 0,
                        end_col: 1,
                        fragment: source.clone(),
                        added: None,
                        token_end: None,
                    })
                    .collect(),
                token_count: 0,
                line_count: 0,
                similarity: Some(MIN_SIMILARITY),
                ..Default::default()
            };

            refresh_near_group_metrics(&mut group);

            assert!(group.token_count > 0, "{extension} fragment must tokenize");
            assert_eq!(group.similarity, Some(1.0));
        }
    }

    #[test]
    fn exact_group_must_cover_every_near_instance() {
        let instance = |file: &str, start_line, end_line| CloneInstance {
            is_symlink: false,
            file: PathBuf::from(file),
            start_line,
            end_line,
            start_col: 0,
            end_col: 20,
            fragment: String::new(),
            added: None,
            token_end: None,
        };
        let near = NearCloneGroup {
            instances: vec![instance("a.ts", 2, 8), instance("b.ts", 12, 18)],
            token_count: 30,
            line_count: 7,
            similarity: 0.9,
        };
        let partial = CloneGroup {
            instances: vec![instance("a.ts", 2, 8), instance("b.ts", 13, 18)],
            token_count: 20,
            line_count: 6,
            similarity: None,
            ..Default::default()
        };
        let covering = CloneGroup {
            instances: vec![
                instance("0.ts", 1, 9),
                instance("a.ts", 1, 9),
                instance("b.ts", 11, 19),
            ],
            token_count: 40,
            line_count: 9,
            similarity: None,
            ..Default::default()
        };

        let mut groups = vec![near];
        suppress_exact_covered_near_groups(&mut groups, std::slice::from_ref(&partial));
        assert_eq!(groups.len(), 1);
        suppress_exact_covered_near_groups(&mut groups, &[partial, covering]);
        assert!(groups.is_empty());
    }

    #[test]
    fn candidate_work_is_bounded_for_common_buckets() {
        let source = function("same", false);
        let files = (0..300)
            .map(|index| tokenized(&format!("src/{index}.ts"), &source, false))
            .collect::<Vec<_>>();
        let result = run(&files, 20);

        assert!(result.skipped_candidates > 0);
        assert!(
            result
                .clone_groups
                .iter()
                .all(|group| group.instances.len() <= MAX_CLUSTER_MEMBERS)
        );
    }

    #[test]
    fn token_span_index_matches_linear_scan_across_span_orders() {
        use crate::duplication::tokenize::{PunctuationType, TokenKindRef};

        let cases: &[(&str, Vec<Span>)] = &[
            (
                "sorted",
                vec![
                    Span::new(0, 4),
                    Span::new(5, 9),
                    Span::new(10, 15),
                    Span::new(16, 20),
                    Span::new(25, 30),
                ],
            ),
            (
                "reordered",
                vec![
                    Span::new(10, 15),
                    Span::new(5, 9),
                    Span::new(10, 12),
                    Span::new(0, 4),
                    Span::new(16, 20),
                    Span::new(12, 18),
                ],
            ),
            (
                "inverted",
                vec![Span::new(0, 4), Span::new(18, 12), Span::new(10, 15)],
            ),
        ];

        for (label, spans) in cases {
            let mut stream = TokenStream::with_capacity(spans.len());
            for &span in spans {
                stream.push_kind(TokenKindRef::Punctuation(PunctuationType::Semicolon), span);
            }
            let hashes: Vec<HashedToken> = (100..100 + spans.len() as u64)
                .map(|hash| HashedToken { hash })
                .collect();
            let order = classify_token_spans(&stream, &hashes);
            let mut out = Vec::new();
            let mut scratch = Vec::new();
            for query in [
                Span::new(0, 20),
                Span::new(5, 15),
                Span::new(10, 18),
                Span::new(11, 14),
                Span::new(21, 24),
            ] {
                let expected: Vec<u64> = spans
                    .iter()
                    .zip(&hashes)
                    .filter_map(|(&t, token)| {
                        (query.start <= t.start && t.end <= query.end).then_some(token.hash)
                    })
                    .collect();
                collect_hashes_in_span(&order, &stream, &hashes, query, &mut out, &mut scratch);
                assert_eq!(out, expected, "{label} query {query:?}");
            }
        }

        // Prefix classification must also bound the binary search when the
        // stream holds extra trailing spans beyond `hashes.len()`.
        let mut prefix_stream = TokenStream::with_capacity(3);
        for span in [Span::new(10, 10), Span::new(0, 0), Span::new(0, 0)] {
            prefix_stream.push_kind(TokenKindRef::Punctuation(PunctuationType::Semicolon), span);
        }
        let short_hashes = vec![HashedToken { hash: 42 }];
        let order = classify_token_spans(&prefix_stream, &short_hashes);
        let mut out = Vec::new();
        let mut scratch = Vec::new();
        collect_hashes_in_span(
            &order,
            &prefix_stream,
            &short_hashes,
            Span::new(10, 10),
            &mut out,
            &mut scratch,
        );
        assert_eq!(out, vec![42]);
    }

    #[test]
    fn parallel_candidate_sort_preserves_input_order_for_equal_paths() {
        let source = function("same", false);
        let files = vec![
            tokenized("src/a.ts", &source, false),
            tokenized("src/./a.ts", &source, false),
            tokenized("src/z.ts", &source, false),
        ];
        let input = NearDetectionInput {
            files: &files,
            min_tokens: 20,
            min_lines: 3,
            skip_local: false,
            focus_files: None,
        };
        let candidates = build_candidates(&input);
        let paths: Vec<&Path> = candidates.iter().map(|c| c.file).collect();
        assert_eq!(
            paths,
            vec![
                Path::new("src/a.ts"),
                Path::new("src/./a.ts"),
                Path::new("src/z.ts"),
            ]
        );
    }
}
