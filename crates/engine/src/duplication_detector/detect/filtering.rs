//! Step 6: Result filtering and deduplication.
//!
//! Converts raw clone groups into `CloneGroup` structs with line info,
//! applies token-level and line-level subset removal, min_lines filter,
//! and skip_local filter.

use std::path::PathBuf;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::FileData;
use super::candidates::Candidates;
use super::concatenation::SuffixIndex;
use super::extraction::RawGroup;
use super::utils::SourcePosition;
use crate::duplication::types::{CloneGroup, CloneInstance, CloneTokenEnd};

/// Sorted interval lists indexed by a numeric slot (file id or path index).
pub(super) struct IntervalIndex {
    slots: Vec<Vec<(usize, usize)>>,
}

impl IntervalIndex {
    pub(super) fn new(num_slots: usize) -> Self {
        Self {
            slots: vec![Vec::new(); num_slots],
        }
    }

    /// Return `true` if `[start, start+len)` is fully contained within an
    /// existing interval in `slot`.
    pub(super) fn is_covered(&self, slot: usize, start: usize, len: usize) -> bool {
        let intervals = &self.slots[slot];
        let idx = intervals.partition_point(|&(s, _)| s <= start);
        if idx == 0 {
            return false;
        }
        let (s, e) = intervals[idx - 1];
        start >= s && start + len <= e
    }

    /// Insert `[start, end)` into `slot`, coalescing every existing interval
    /// that touches or overlaps the new range into a single merged interval.
    ///
    /// Robust to out-of-order inserts. Both `remove_token_subsets` and
    /// `remove_line_subsets` process groups in length-/token-desc order, so
    /// per-slot inserts arrive in arbitrary offset order; coalescing on every
    /// insert keeps the slot's interval list non-overlapping and accurate so
    /// `is_covered` does not produce false negatives across fragmented gaps.
    pub(super) fn insert(&mut self, slot: usize, start: usize, end: usize) {
        let intervals = &mut self.slots[slot];
        let lo = intervals.partition_point(|&(_, e)| e < start);
        let hi = intervals.partition_point(|&(s, _)| s <= end);

        if lo == hi {
            intervals.insert(lo, (start, end));
        } else {
            let merged_start = intervals[lo].0.min(start);
            let merged_end = intervals[hi - 1].1.max(end);
            intervals.drain(lo..hi);
            intervals.insert(lo, (merged_start, merged_end));
        }
    }
}

/// Remove raw groups whose token spans are fully contained within a larger
/// group's spans. Groups are ordered by length descending, then instance count
/// descending, with a file-index/offset tie-break that stays independent of
/// suffix rank assignment order.
fn remove_token_subsets<I: SuffixIndex>(
    mut raw_groups: Candidates<I>,
    num_files: usize,
) -> Vec<RawGroup> {
    let raw_count = raw_groups.len();
    raw_groups.sort_for_coverage();
    let mut covered = IntervalIndex::new(num_files);
    let mut surviving = Vec::new();

    for group in raw_groups.iter() {
        let len = group.length;
        if group
            .instances()
            .all(|(file, offset)| covered.is_covered(file, offset, len))
        {
            continue;
        }
        for (file, offset) in group.instances() {
            covered.insert(file, offset, offset + len);
        }
        surviving.push(group.materialize());
    }

    tracing::trace!(
        raw = raw_count,
        surviving = surviving.len(),
        "token-level subset removal"
    );

    surviving
}

/// Source resolution state for a file referenced by surviving raw clone groups.
enum ReloadedSource {
    /// Source is already retained inline in `FileData::file_tokens.source`.
    Inline,
    /// Deferred source was reloaded from disk and matched its first-read digest.
    Loaded(String),
    /// Deferred source could not be read or changed after tokenization; instances
    /// referencing this file are dropped rather than reported with mismatched
    /// locations or fragments.
    Unavailable,
}

#[inline]
fn source_for<'a>(file: &'a FileData, loaded: &'a ReloadedSource) -> Option<&'a str> {
    match loaded {
        ReloadedSource::Inline => Some(file.file_tokens.source.as_str()),
        ReloadedSource::Loaded(text) => Some(text.as_str()),
        ReloadedSource::Unavailable => None,
    }
}

/// Load and verify source text from disk for surviving clone files whose
/// source was omitted during compact tokenization.
fn load_missing_sources(files: &[FileData], surviving: &[RawGroup]) -> Vec<ReloadedSource> {
    let mut needed = vec![false; files.len()];
    let mut missing_count = 0usize;
    for rg in surviving {
        for &(fid, _) in &rg.instances {
            if let Some(slot) = needed.get_mut(fid)
                && !*slot
                && files[fid].source_digest.is_some()
            {
                *slot = true;
                missing_count += 1;
            }
        }
    }
    if missing_count == 0 {
        return std::iter::repeat_with(|| ReloadedSource::Inline)
            .take(files.len())
            .collect();
    }
    files
        .par_iter()
        .zip(needed.par_iter())
        .map(|(file, &need)| {
            if !need {
                return ReloadedSource::Inline;
            }
            let Some(expected) = file.source_digest else {
                return ReloadedSource::Inline;
            };
            let Ok(raw) = std::fs::read_to_string(&file.path) else {
                return ReloadedSource::Unavailable;
            };
            let stripped = super::super::without_byte_order_mark(&raw);
            if super::super::SourceDigest::of(stripped) != expected {
                return ReloadedSource::Unavailable;
            }
            if stripped.len() == raw.len() {
                ReloadedSource::Loaded(raw)
            } else {
                ReloadedSource::Loaded(stripped.to_owned())
            }
        })
        .collect()
}

/// Build a sorted vec of newline byte positions per file referenced by
/// `surviving` using SIMD `memchr` scanning.
#[cfg(test)]
fn build_line_tables(files: &[FileData], surviving: &[RawGroup]) -> Vec<Vec<usize>> {
    let inline: Vec<ReloadedSource> = std::iter::repeat_with(|| ReloadedSource::Inline)
        .take(files.len())
        .collect();
    build_line_tables_with_sources(files, &inline, surviving)
}

fn build_line_tables_with_sources(
    files: &[FileData],
    loaded_sources: &[ReloadedSource],
    surviving: &[RawGroup],
) -> Vec<Vec<usize>> {
    let mut needed = vec![false; files.len()];
    for rg in surviving {
        for &(fid, _) in &rg.instances {
            if let Some(slot) = needed.get_mut(fid) {
                *slot = true;
            }
        }
    }
    files
        .iter()
        .zip(loaded_sources.iter())
        .zip(needed)
        .map(|((f, loaded), need)| {
            if !need {
                return Vec::new();
            }
            let Some(source) = source_for(f, loaded) else {
                return Vec::new();
            };
            memchr::memchr_iter(b'\n', source.as_bytes()).collect()
        })
        .collect()
}

fn token_span_for_raw_instance(
    file: &FileData,
    offset: usize,
    length: usize,
) -> Option<(u32, u32)> {
    let first = file.span(offset)?;
    let last = file.span(offset + length - 1)?;
    (first.start <= last.end).then_some((first.start, last.end))
}

fn span_is_atomic_invocation(file: &FileData, offset: usize, start: u32, end: u32) -> bool {
    let prev_start = offset
        .checked_sub(1)
        .and_then(|prev| file.span(prev))
        .map(|span| span.start);
    file.file_tokens.atomic_invocation_spans.iter().any(|span| {
        span.start <= start && end <= span.end && prev_start.is_none_or(|prev| prev < span.start)
    }) && !file
        .file_tokens
        .literal_argument_spans
        .iter()
        .any(|span| span.start <= start && start < span.end)
}

/// Compare two tokens by their source text and syntax kind, ignoring local vs
/// free identifier roles so two calls to the same callee match even when one
/// binding is local and the other is imported.
fn callee_tokens_equal(
    a: crate::duplication::tokenize::TokenKindRef<'_>,
    b: crate::duplication::tokenize::TokenKindRef<'_>,
) -> bool {
    use crate::duplication::tokenize::TokenKindRef;
    match (a, b) {
        (TokenKindRef::Identifier(left, _), TokenKindRef::Identifier(right, _)) => left == right,
        _ => a == b,
    }
}

/// Return true when two atomic-invocation clone instances share the same
/// callee prefix (every token from the invocation start up to the first `(`).
/// In `exact` mode `file.file_tokens.tokens` may be compacted into `file.exact`,
/// where matched tokens are already exact-text equal.
fn same_atomic_callee(
    first_file: &FileData,
    first_offset: usize,
    other_file: &FileData,
    other_offset: usize,
    length: usize,
) -> bool {
    use crate::duplication::tokenize::{PunctuationType, TokenKindRef};

    if first_file.file_tokens.tokens.is_empty() || other_file.file_tokens.tokens.is_empty() {
        return true;
    }

    for i in 0..length {
        let Some(left) = first_file.file_tokens.tokens.get(first_offset + i) else {
            return false;
        };
        let Some(right) = other_file.file_tokens.tokens.get(other_offset + i) else {
            return false;
        };
        if !callee_tokens_equal(left.kind, right.kind) {
            return false;
        }
        if left.kind == TokenKindRef::Punctuation(PunctuationType::OpenParen) {
            return true;
        }
    }
    true
}

/// Validate a single clone instance against the atomic invocation criteria and
/// confirm it shares the same callee as `first_instance` (if already recorded).
fn instance_matches_atomic_invocation<'a>(
    file_id: usize,
    offset: usize,
    length: usize,
    files: &'a [FileData],
    first_instance: &mut Option<(&'a FileData, usize)>,
) -> bool {
    let Some(file) = files.get(file_id) else {
        return false;
    };
    let Some((start, end)) = token_span_for_raw_instance(file, offset, length) else {
        return false;
    };
    if !span_is_atomic_invocation(file, offset, start, end) {
        return false;
    }
    match *first_instance {
        Some((first_file, first_offset)) => {
            same_atomic_callee(first_file, first_offset, file, offset, length)
        }
        None => {
            *first_instance = Some((file, offset));
            true
        }
    }
}

/// Return true when the entire clone group is just repeated invocation syntax
/// to the same callee, optionally wrapped by a return/await/expression
/// statement. Those findings tend to be non-actionable: the shared abstraction
/// is already the callee. Requiring the clone to start at the first token of
/// the invocation and share the same callee keeps duplicated argument
/// expressions (including whole object literals) passed to different callees,
/// as well as duplicated trailing arguments or member calls with differing
/// receivers.
fn is_atomic_invocation_group(rg: &RawGroup, files: &[FileData]) -> bool {
    if rg.instances.len() < 2 {
        return false;
    }

    let mut first_instance: Option<(&FileData, usize)> = None;

    // Fast path when instances are already strictly sorted (unique), avoiding
    // a per-group FxHashSet allocation.
    if rg.instances.windows(2).all(|pair| pair[0] < pair[1]) {
        return rg.instances.iter().all(|&(file_id, offset)| {
            instance_matches_atomic_invocation(
                file_id,
                offset,
                rg.length,
                files,
                &mut first_instance,
            )
        });
    }

    let mut seen: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut checked = 0;

    for &(file_id, offset) in &rg.instances {
        if !seen.insert((file_id, offset)) {
            continue;
        }
        if !instance_matches_atomic_invocation(
            file_id,
            offset,
            rg.length,
            files,
            &mut first_instance,
        ) {
            return false;
        }
        checked += 1;
    }

    checked >= 2
}

/// Convert a single `RawGroup` into a `CloneGroup`, returning `None` when
/// the group should be filtered out (too few instances, below min_lines,
/// or same-directory when skip_local is set).
#[cfg(test)]
fn build_clone_group(
    rg: &RawGroup,
    files: &[FileData],
    line_tables: &[Vec<usize>],
    min_lines: usize,
    skip_local: bool,
) -> Option<CloneGroup> {
    let inline: Vec<ReloadedSource> = std::iter::repeat_with(|| ReloadedSource::Inline)
        .take(files.len())
        .collect();
    build_clone_group_with_sources(rg, files, &inline, line_tables, min_lines, skip_local)
}

fn build_clone_group_with_sources(
    rg: &RawGroup,
    files: &[FileData],
    loaded_sources: &[ReloadedSource],
    line_tables: &[Vec<usize>],
    min_lines: usize,
    skip_local: bool,
) -> Option<CloneGroup> {
    let mut ranges: Vec<CloneRange<'_>> = Vec::with_capacity(rg.instances.len());
    for &(file_id, offset) in &rg.instances {
        let file = &files[file_id];
        if let Some((start, end)) = token_span_for_raw_instance(file, offset, rg.length) {
            let Some(source) = source_for(file, &loaded_sources[file_id]) else {
                continue;
            };
            let next_token_start = file.span(offset + rg.length).map(|span| span.start);
            let start_pos = SourcePosition::at(source, start as usize, &line_tables[file_id]);
            let end_pos = SourcePosition::at(source, end as usize, &line_tables[file_id]);
            ranges.push(CloneRange {
                file_id,
                file,
                source,
                start: start_pos,
                token_end: end_pos,
                end: end_pos,
                next_token_start,
            });
        }
    }

    // Merge overlapping token ranges before extending to closing function
    // braces so adjacent functions that share a `}, next() {` line stay
    // distinct instances instead of collapsing into one range.
    merge_overlapping_ranges(&mut ranges);
    if ranges.len() < 2 {
        return None;
    }
    if skip_local {
        let dirs: FxHashSet<_> = ranges.iter().filter_map(|r| r.file.path.parent()).collect();
        if dirs.len() < 2 {
            return None;
        }
    }

    extend_ranges_to_closing_function_braces(&mut ranges, line_tables);
    let line_count = ranges
        .iter()
        .map(|range| range.end.line - range.start.line + 1)
        .max()?;
    if line_count < min_lines {
        return None;
    }

    Some(CloneGroup {
        instances: ranges.into_iter().map(CloneRange::into_instance).collect(),
        token_count: rg.length,
        line_count,
        similarity: None,
        ..Default::default()
    })
}

/// Extend every instance to include closing `}` characters of functions that
/// started inside the clone and have no remaining tokens after the clone.
///
/// Function bodies do not emit brace tokens, so a clone covering a full
/// function otherwise stops at the last statement and misses the closing line.
fn extend_ranges_to_closing_function_braces(
    ranges: &mut [CloneRange<'_>],
    line_tables: &[Vec<usize>],
) {
    if ranges.is_empty() {
        return;
    }
    let mut next_ends = Vec::with_capacity(ranges.len());
    loop {
        next_ends.clear();
        for range in ranges.iter() {
            let Ok(start) = u32::try_from(range.start.offset) else {
                return;
            };
            let Ok(end) = u32::try_from(range.end.offset) else {
                return;
            };
            let Some(next_end) = next_closing_function_brace(
                range.file,
                range.source,
                start,
                end,
                range.next_token_start,
            ) else {
                return;
            };
            next_ends.push(next_end);
        }
        for (range, next_end) in ranges.iter_mut().zip(next_ends.iter().copied()) {
            range.end =
                SourcePosition::at(range.source, next_end as usize, &line_tables[range.file_id]);
        }
    }
}

fn next_closing_function_brace(
    file: &FileData,
    source: &str,
    start: u32,
    end: u32,
    next_token_start: Option<u32>,
) -> Option<u32> {
    let bytes = source.as_bytes();
    file.file_tokens
        .function_spans
        .iter()
        .filter(|span| {
            start <= span.start
                && span.start < end
                && end < span.end
                && next_token_start.is_none_or(|next_start| next_start >= span.end)
                && span
                    .end
                    .checked_sub(1)
                    .and_then(|idx| bytes.get(idx as usize))
                    == Some(&b'}')
        })
        .map(|span| span.end)
        .min()
}

struct CloneRange<'a> {
    file_id: usize,
    file: &'a FileData,
    source: &'a str,
    start: SourcePosition,
    token_end: SourcePosition,
    end: SourcePosition,
    next_token_start: Option<u32>,
}

impl CloneRange<'_> {
    fn into_instance(self) -> CloneInstance {
        let token_end = (self.end.offset > self.token_end.offset).then_some(CloneTokenEnd {
            end_line: self.token_end.line,
            fragment_len: self.token_end.offset - self.start.offset,
        });
        CloneInstance {
            file: self.file.path.clone(),
            start_line: self.start.line,
            start_col: self.start.column,
            end_line: self.end.line,
            end_col: self.end.column,
            fragment: self.source[self.start.offset..self.end.offset].to_owned(),
            is_symlink: false,
            added: None,
            token_end,
        }
    }
}

/// Merge occurrences that share a source line, including exact duplicates.
fn merge_overlapping_ranges(ranges: &mut Vec<CloneRange<'_>>) {
    ranges.sort_unstable_by_key(|range| (&range.file.path, range.start.offset));
    ranges.dedup_by(|next, current| {
        let shares_line = next.start.line <= current.end.line;
        if current.file.path != next.file.path || !shares_line {
            return false;
        }
        if next.end.offset > current.end.offset {
            current.end = next.end;
            current.token_end = next.token_end;
            current.next_token_start = next.next_token_start;
        }
        true
    });
}

/// Remove groups whose line ranges are fully contained within a larger
/// group's line ranges. Groups must arrive sorted by token count descending.
///
/// Uses a per-file interval index to avoid O(g^2 x m x n): iterate from
/// largest to smallest, registering kept groups' spans and checking smaller
/// groups against the index in O(instances x log(intervals)).
fn remove_line_subsets(clone_groups: Vec<CloneGroup>) -> Vec<CloneGroup> {
    let mut path_to_idx: FxHashMap<PathBuf, usize> = FxHashMap::default();
    for group in &clone_groups {
        for inst in &group.instances {
            let next = path_to_idx.len();
            path_to_idx.entry(inst.file.clone()).or_insert(next);
        }
    }

    let mut index = IntervalIndex::new(path_to_idx.len());
    let mut kept = Vec::new();

    for group in clone_groups {
        let all_contained = group.instances.iter().all(|inst| {
            let Some(&fidx) = path_to_idx.get(&inst.file) else {
                tracing::error!(
                    file = %inst.file.display(),
                    "remove_line_subsets: instance file missing from path_to_idx; please report"
                );
                return false;
            };
            let intervals = &index.slots[fidx];
            let idx = intervals.partition_point(|&(s, _)| s <= inst.start_line);
            idx > 0 && {
                let (s, e) = intervals[idx - 1];
                inst.start_line >= s && inst.end_line <= e
            }
        });

        if all_contained {
            continue;
        }

        for inst in &group.instances {
            let Some(&fidx) = path_to_idx.get(&inst.file) else {
                continue;
            };
            index.insert(fidx, inst.start_line, inst.end_line);
        }
        kept.push(group);
    }

    kept
}

/// Deterministic tie-break for equal-size clone groups before line-subset
/// removal so candidate pruning cannot flip which same-line group survives.
fn compare_clone_group_tie_break(a: &CloneGroup, b: &CloneGroup) -> std::cmp::Ordering {
    for (ai, bi) in a.instances.iter().zip(b.instances.iter()) {
        let ord = (
            &ai.file,
            ai.start_line,
            ai.start_col,
            ai.end_line,
            ai.end_col,
        )
            .cmp(&(
                &bi.file,
                bi.start_line,
                bi.start_col,
                bi.end_line,
                bi.end_col,
            ))
            .then_with(|| ai.fragment.cmp(&bi.fragment));
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.instances.len().cmp(&b.instances.len())
}

/// Convert raw groups into `CloneGroup` structs, applying `min_lines` and
/// `skip_local` filters, deduplication, and subset removal.
pub(super) fn build_groups<I: SuffixIndex>(
    raw_groups: Candidates<I>,
    files: &[FileData],
    min_lines: usize,
    skip_local: bool,
) -> Vec<CloneGroup> {
    if raw_groups.len() == 0 {
        return Vec::new();
    }

    let raw_count = raw_groups.len();

    let t0 = std::time::Instant::now();
    let mut surviving = remove_token_subsets(raw_groups, files.len());
    surviving.retain(|rg| !is_atomic_invocation_group(rg, files));
    let token_subset_us = t0.elapsed().as_micros();

    let t0 = std::time::Instant::now();
    let loaded_sources = load_missing_sources(files, &surviving);
    let line_tables = build_line_tables_with_sources(files, &loaded_sources, &surviving);
    let line_tables_us = t0.elapsed().as_micros();

    let t0 = std::time::Instant::now();
    let mut previous_pair = None;
    let mut clone_groups: Vec<CloneGroup> = surviving
        .iter()
        .filter_map(|rg| {
            let group = build_clone_group_with_sources(
                rg,
                files,
                &loaded_sources,
                &line_tables,
                min_lines,
                skip_local,
            )?;
            // Pairs of the same length arrive in file and offset order.
            // A pair that starts inside the first copy repeats the same tokens in a different order.
            if let [(file, first), (other, second)] = rg.instances[..]
                && file == other
                && first + rg.length == second
            {
                if previous_pair.is_some_and(|(fid, length, end)| {
                    file == fid && rg.length == length && first < end
                }) {
                    return None;
                }
                previous_pair = Some((file, rg.length, second));
            }
            Some(group)
        })
        .collect();
    drop(loaded_sources);
    let build_clone_us = t0.elapsed().as_micros();

    let t0 = std::time::Instant::now();
    clone_groups.sort_by(|a, b| {
        b.token_count
            .cmp(&a.token_count)
            .then(b.instances.len().cmp(&a.instances.len()))
            .then_with(|| compare_clone_group_tie_break(a, b))
    });
    let sort_us = t0.elapsed().as_micros();

    let t0 = std::time::Instant::now();
    let kept = remove_line_subsets(clone_groups);
    let line_subset_us = t0.elapsed().as_micros();

    tracing::debug!(
        raw_count,
        surviving_count = surviving.len(),
        kept_count = kept.len(),
        token_subset_us,
        line_tables_us,
        build_clone_us,
        sort_us,
        line_subset_us,
        "build_groups breakdown"
    );

    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_covered_empty_index_returns_false() {
        let index = IntervalIndex::new(1);
        assert!(!index.is_covered(0, 5, 3));
    }

    #[test]
    fn is_covered_single_interval_contained() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 10);
        assert!(index.is_covered(0, 2, 3));
    }

    #[test]
    fn is_covered_single_interval_not_contained() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        assert!(!index.is_covered(0, 3, 5));
    }

    #[test]
    fn is_covered_exact_boundary() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 10);
        assert!(index.is_covered(0, 0, 10));
    }

    #[test]
    fn is_covered_gap_between_intervals() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 10, 20);
        assert!(!index.is_covered(0, 6, 3));
    }

    #[test]
    fn is_covered_adjacent_intervals_not_merged() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 6, 10);
        assert!(!index.is_covered(0, 4, 3));
    }

    #[test]
    fn is_covered_before_any_interval() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 10, 20);
        assert!(!index.is_covered(0, 0, 5));
    }

    #[test]
    fn is_covered_different_slots_independent() {
        let mut index = IntervalIndex::new(2);
        index.insert(0, 0, 10);
        assert!(!index.is_covered(1, 0, 5));
        assert!(index.is_covered(0, 0, 5));
    }

    #[test]
    fn insert_non_overlapping() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 10, 15);
        assert_eq!(index.slots[0], vec![(0, 5), (10, 15)]);
    }

    #[test]
    fn insert_overlapping_extends_end() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 10);
        index.insert(0, 5, 15); // overlaps [0, 10), should extend to 15
        assert_eq!(index.slots[0], vec![(0, 15)]);
    }

    #[test]
    fn insert_fully_contained_no_change() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 20);
        index.insert(0, 5, 10); // fully within [0, 20), no change
        assert_eq!(index.slots[0], vec![(0, 20)]);
    }

    #[test]
    fn insert_adjacent_merges() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 5, 10); // adjacent at boundary, prev.1 (5) >= start (5)
        assert_eq!(index.slots[0], vec![(0, 10)]);
    }

    #[test]
    fn insert_maintains_sorted_order() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 10, 20);
        index.insert(0, 0, 5); // inserted before existing
        assert_eq!(index.slots[0], vec![(0, 5), (10, 20)]);
    }

    #[test]
    fn insert_overlap_with_left_neighbor_only() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 10, 15);
        index.insert(0, 3, 8); // overlaps [0,5), does not reach [10,15)
        assert_eq!(index.slots[0], vec![(0, 8), (10, 15)]);
    }

    #[test]
    fn insert_out_of_order_overlapping_merges() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 100, 150);
        index.insert(0, 50, 110); // overlaps [100, 150) on the right
        assert_eq!(index.slots[0], vec![(50, 150)]);
        assert!(index.is_covered(0, 90, 40));
    }

    #[test]
    fn insert_spans_three_existing_intervals() {
        let mut index = IntervalIndex::new(1);
        index.insert(0, 0, 5);
        index.insert(0, 10, 15);
        index.insert(0, 20, 25);
        index.insert(0, 3, 22);
        assert_eq!(index.slots[0], vec![(0, 25)]);
    }

    #[test]
    fn remove_token_subsets_empty_input() {
        let result = remove_token_subsets(Candidates::<u32>::new(), 0);
        assert!(result.is_empty());
    }

    #[test]
    fn remove_token_subsets_single_group_survives() {
        let groups = vec![RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 10,
        }];
        let result = remove_token_subsets(Candidates::<u32>::from(groups), 2);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].length, 10);
    }

    #[test]
    fn remove_token_subsets_no_subsets_both_survive() {
        let groups = vec![
            RawGroup {
                instances: vec![(0, 0), (1, 0)],
                length: 5,
            },
            RawGroup {
                instances: vec![(0, 20), (1, 20)],
                length: 5,
            },
        ];
        let result = remove_token_subsets(Candidates::<u32>::from(groups), 2);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn remove_token_subsets_strict_subset_removed() {
        let groups = vec![
            RawGroup {
                instances: vec![(0, 0), (1, 0)],
                length: 10,
            },
            RawGroup {
                instances: vec![(0, 2), (1, 2)],
                length: 3,
            },
        ];
        let result = remove_token_subsets(Candidates::<u32>::from(groups), 2);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].length, 10);
    }

    #[test]
    fn remove_token_subsets_partial_overlap_survives() {
        let groups = vec![
            RawGroup {
                instances: vec![(0, 0), (1, 0)],
                length: 10,
            },
            RawGroup {
                instances: vec![(0, 5), (1, 5)],
                length: 7,
            },
        ];
        let result = remove_token_subsets(Candidates::<u32>::from(groups), 2);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn remove_token_subsets_subset_in_one_file_but_not_other() {
        let groups = vec![
            RawGroup {
                instances: vec![(0, 0), (1, 0)],
                length: 10,
            },
            RawGroup {
                instances: vec![(0, 2), (1, 50)],
                length: 3,
            },
        ];
        let result = remove_token_subsets(Candidates::<u32>::from(groups), 2);
        assert_eq!(result.len(), 2);
    }

    fn make_file_data(source: &str) -> FileData {
        use crate::duplication::tokenize::{FileTokens, ParseStatus};
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("test.ts"),
            hashed_tokens: vec![],
            file_tokens: FileTokens {
                tokens: crate::duplication::tokenize::TokenStream::default(),
                function_spans: Vec::new(),
                atomic_invocation_spans: Vec::new(),
                literal_argument_spans: Vec::new(),
                source: source.to_string(),
                line_count: source.lines().count().max(1),
                parse_status: ParseStatus::default(),
            },
        }
    }

    fn build_all_line_tables(files: &[FileData]) -> Vec<Vec<usize>> {
        let all_referenced = [RawGroup {
            instances: (0..files.len()).map(|fid| (fid, 0)).collect(),
            length: 1,
        }];
        build_line_tables(files, &all_referenced)
    }

    #[test]
    fn build_line_tables_empty_file() {
        let files = vec![make_file_data("")];
        let tables = build_all_line_tables(&files);
        assert_eq!(tables.len(), 1);
        assert!(tables[0].is_empty()); // No newlines in empty string
    }

    #[test]
    fn build_line_tables_multiple_lines() {
        let files = vec![make_file_data("abc\ndef\nghi")];
        let tables = build_all_line_tables(&files);
        assert_eq!(tables[0], vec![3, 7]);
    }

    #[test]
    fn build_line_tables_multiple_files() {
        let files = vec![make_file_data("a\nb"), make_file_data("x\ny\nz")];
        let tables = build_all_line_tables(&files);
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0], vec![1]);
        assert_eq!(tables[1], vec![1, 3]);
    }

    #[test]
    fn build_line_tables_skips_unreferenced_files() {
        let files = vec![make_file_data("a\nb\nc"), make_file_data("x\ny\nz")];
        let surviving = [RawGroup {
            instances: vec![(1, 0)],
            length: 1,
        }];
        let tables = build_line_tables(&files, &surviving);
        assert!(tables[0].is_empty());
        assert_eq!(tables[1], vec![1, 3]);
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "test span values are trivially small"
    )]
    fn make_test_file_data(path: &str, source: &str, num_tokens: usize) -> FileData {
        use crate::duplication::normalize::HashedToken;
        use crate::duplication::tokenize::{FileTokens, ParseStatus, SourceToken, TokenKind};
        use oxc_span::Span;

        let tokens: Vec<SourceToken> = (0..num_tokens)
            .map(|i| SourceToken {
                kind: TokenKind::Identifier(
                    format!("t{i}"),
                    crate::duplication::tokenize::IdentifierRole::Local,
                ),
                span: Span::new((i * 3) as u32, (i * 3 + 2) as u32),
            })
            .collect();

        let hashed: Vec<HashedToken> = (0..num_tokens)
            .map(|i| HashedToken { hash: i as u64 })
            .collect();

        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from(path),
            hashed_tokens: hashed,
            file_tokens: FileTokens {
                tokens: tokens.into(),
                function_spans: Vec::new(),
                atomic_invocation_spans: Vec::new(),
                literal_argument_spans: Vec::new(),
                source: source.to_string(),
                line_count: source.lines().count().max(1),
                parse_status: ParseStatus::default(),
            },
        }
    }

    #[test]
    fn coalesced_clone_fragment_covers_the_full_source_range() {
        let files = vec![
            make_test_file_data("a.ts", "aa aa\naa aa", 4),
            make_test_file_data("b.ts", "aa aa aa", 3),
        ];
        let rg = RawGroup {
            instances: vec![(0, 1), (0, 0), (1, 0)],
            length: 3,
        };
        let group = build_clone_group(&rg, &files, &build_all_line_tables(&files), 1, false)
            .expect("a clone in both files");
        let merged = &group.instances[0];
        assert_eq!(
            (
                merged.start_line,
                merged.start_col,
                merged.end_line,
                merged.end_col,
                merged.fragment.as_str(),
            ),
            (1, 0, 2, 5, "aa aa\naa aa")
        );
    }

    #[test]
    fn build_clone_group_returns_none_for_single_instance() {
        let files = vec![
            make_test_file_data("a.ts", "aa\nbb\ncc\ndd\nee", 5),
            make_test_file_data("b.ts", "aa\nbb\ncc\ndd\nee", 5),
        ];
        let line_tables = build_all_line_tables(&files);
        let rg = RawGroup {
            instances: vec![(0, 0)], // only one instance
            length: 3,
        };
        let result = build_clone_group(&rg, &files, &line_tables, 1, false);
        assert!(result.is_none());
    }

    #[test]
    fn build_clone_group_returns_none_below_min_lines() {
        let files = vec![
            make_test_file_data("a.ts", "aabbccddeeff", 5), // single line, no newlines
            make_test_file_data("b.ts", "aabbccddeeff", 5),
        ];
        let line_tables = build_all_line_tables(&files);
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let result = build_clone_group(&rg, &files, &line_tables, 5, false);
        assert!(result.is_none());
    }

    #[test]
    fn build_clone_group_skip_local_filters_same_dir() {
        let files = vec![
            make_test_file_data("src/a.ts", "aa\nbb\ncc\ndd\nee", 5),
            make_test_file_data("src/b.ts", "aa\nbb\ncc\ndd\nee", 5),
        ];
        let line_tables = build_all_line_tables(&files);
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let result = build_clone_group(&rg, &files, &line_tables, 1, true);
        assert!(result.is_none());
    }

    #[test]
    fn build_clone_group_valid_group_construction() {
        let files = vec![
            make_test_file_data("a.ts", "aa\nbb\ncc\ndd\nee", 5),
            make_test_file_data("b.ts", "aa\nbb\ncc\ndd\nee", 5),
        ];
        let line_tables = build_all_line_tables(&files);
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let result = build_clone_group(&rg, &files, &line_tables, 1, false);
        assert!(result.is_some());
        let group = result.unwrap();
        assert_eq!(group.instances.len(), 2);
        assert_eq!(group.token_count, 3);
        assert!(group.instances[0].file <= group.instances[1].file);
    }

    #[test]
    fn build_clone_group_deduplicates_same_offset() {
        let files = vec![
            make_test_file_data("a.ts", "aa\nbb\ncc\ndd\nee", 5),
            make_test_file_data("b.ts", "aa\nbb\ncc\ndd\nee", 5),
        ];
        let line_tables = build_all_line_tables(&files);
        let rg = RawGroup {
            instances: vec![(0, 0), (0, 0), (1, 0)],
            length: 3,
        };
        let result = build_clone_group(&rg, &files, &line_tables, 1, false);
        assert!(result.is_some());
        let group = result.unwrap();
        assert_eq!(group.instances.len(), 2);
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn deferred_source_reload_matches_inline_when_unchanged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = "aa\nbb\ncc\ndd\nee";
        let path_a = dir.path().join("a.ts");
        let path_b = dir.path().join("b.ts");
        std::fs::write(&path_a, source).expect("write a");
        std::fs::write(&path_b, source).expect("write b");

        let mut file_a = make_test_file_data(&path_a.to_string_lossy(), source, 5);
        let mut file_b = make_test_file_data(&path_b.to_string_lossy(), source, 5);
        let digest = super::super::super::SourceDigest::of(source);
        file_a.file_tokens.source.clear();
        file_a.source_digest = Some(digest);
        file_b.file_tokens.source.clear();
        file_b.source_digest = Some(digest);

        let files = vec![file_a, file_b];
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let loaded = load_missing_sources(&files, std::slice::from_ref(&rg));
        let line_tables =
            build_line_tables_with_sources(&files, &loaded, std::slice::from_ref(&rg));
        let group = build_clone_group_with_sources(&rg, &files, &loaded, &line_tables, 1, false)
            .expect("unchanged deferred files should build a clone group");
        assert_eq!(group.instances.len(), 2);
        assert_eq!(group.instances[0].fragment, "aa\nbb\ncc");
        assert_eq!(group.instances[0].start_line, 1);
        assert_eq!(group.instances[0].end_line, 3);
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn deferred_source_reload_drops_instance_when_file_modified() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = "aa\nbb\ncc\ndd\nee";
        let path_a = dir.path().join("a.ts");
        let path_b = dir.path().join("b.ts");
        std::fs::write(&path_a, source).expect("write a");
        std::fs::write(&path_b, source).expect("write b");

        let mut file_a = make_test_file_data(&path_a.to_string_lossy(), source, 5);
        let mut file_b = make_test_file_data(&path_b.to_string_lossy(), source, 5);
        let digest = super::super::super::SourceDigest::of(source);
        file_a.file_tokens.source.clear();
        file_a.source_digest = Some(digest);
        file_b.file_tokens.source.clear();
        file_b.source_digest = Some(digest);

        // Modify file_b after tokenization so its bytes no longer match the tokens.
        std::fs::write(&path_b, "changed content\n").expect("rewrite b");

        let files = vec![file_a, file_b];
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let loaded = load_missing_sources(&files, std::slice::from_ref(&rg));
        let line_tables =
            build_line_tables_with_sources(&files, &loaded, std::slice::from_ref(&rg));
        let group = build_clone_group_with_sources(&rg, &files, &loaded, &line_tables, 1, false);
        assert!(
            group.is_none(),
            "modified deferred file must be dropped rather than reported with wrong locations"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn deferred_source_reload_drops_instance_when_file_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = "aa\nbb\ncc\ndd\nee";
        let path_a = dir.path().join("a.ts");
        let path_b = dir.path().join("missing.ts");
        std::fs::write(&path_a, source).expect("write a");

        let mut file_a = make_test_file_data(&path_a.to_string_lossy(), source, 5);
        let mut file_b = make_test_file_data(&path_b.to_string_lossy(), source, 5);
        let digest = super::super::super::SourceDigest::of(source);
        file_a.file_tokens.source.clear();
        file_a.source_digest = Some(digest);
        file_b.file_tokens.source.clear();
        file_b.source_digest = Some(digest);

        let files = vec![file_a, file_b];
        let rg = RawGroup {
            instances: vec![(0, 0), (1, 0)],
            length: 3,
        };
        let loaded = load_missing_sources(&files, std::slice::from_ref(&rg));
        let line_tables =
            build_line_tables_with_sources(&files, &loaded, std::slice::from_ref(&rg));
        let group = build_clone_group_with_sources(&rg, &files, &loaded, &line_tables, 1, false);
        assert!(
            group.is_none(),
            "missing deferred file must be dropped rather than reported at line 1 col 0"
        );
    }

    fn make_clone_group(instances: Vec<(&str, usize, usize)>, token_count: usize) -> CloneGroup {
        CloneGroup {
            instances: instances
                .into_iter()
                .map(|(file, start, end)| CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from(file),
                    start_line: start,
                    end_line: end,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                })
                .collect(),
            token_count,
            line_count: 0, // not used by remove_line_subsets
            similarity: None,
            ..Default::default()
        }
    }

    #[test]
    fn remove_line_subsets_empty_input() {
        let result = remove_line_subsets(vec![]);
        assert!(result.is_empty());
    }

    #[test]
    fn remove_line_subsets_single_group_survives() {
        let groups = vec![make_clone_group(vec![("a.ts", 1, 10), ("b.ts", 1, 10)], 20)];
        let result = remove_line_subsets(groups);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn remove_line_subsets_no_subsets_all_survive() {
        let groups = vec![
            make_clone_group(vec![("a.ts", 1, 10), ("b.ts", 1, 10)], 20),
            make_clone_group(vec![("a.ts", 50, 60), ("b.ts", 50, 60)], 15),
        ];
        let result = remove_line_subsets(groups);
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn remove_line_subsets_nested_clone_removed() {
        let groups = vec![
            make_clone_group(vec![("a.ts", 1, 20), ("b.ts", 1, 20)], 50),
            make_clone_group(vec![("a.ts", 5, 10), ("b.ts", 5, 10)], 15),
        ];
        let result = remove_line_subsets(groups);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].token_count, 50); // Only the larger group survives
    }

    #[test]
    fn remove_line_subsets_partial_overlap_survives() {
        let groups = vec![
            make_clone_group(vec![("a.ts", 1, 20), ("b.ts", 1, 20)], 50),
            make_clone_group(vec![("a.ts", 5, 10), ("b.ts", 50, 60)], 15),
        ];
        let result = remove_line_subsets(groups);
        assert_eq!(result.len(), 2); // B survives because b.ts instance is not contained
    }

    #[test]
    fn span_is_atomic_invocation_requires_clone_to_start_at_invocation() {
        use crate::duplication::tokenize::{
            IdentifierRole, PunctuationType, SourceToken, TokenKind,
        };
        use oxc_span::Span;

        let source = "(charge)(compute(order.total) + order.tax);";
        let mut file = make_file_data(source);
        // Tokens: 0=`charge` (1..7), 1=`(` (8..9), 2=`compute` (9..16), 3=`(` (16..17), ...
        file.file_tokens.tokens = vec![
            SourceToken {
                kind: TokenKind::Identifier("charge".to_string(), IdentifierRole::Free),
                span: Span::new(1, 7),
            },
            SourceToken {
                kind: TokenKind::Punctuation(PunctuationType::OpenParen),
                span: Span::new(8, 9),
            },
            SourceToken {
                kind: TokenKind::Identifier("compute".to_string(), IdentifierRole::Free),
                span: Span::new(9, 16),
            },
        ]
        .into();
        file.file_tokens.atomic_invocation_spans = vec![
            Span::new(0, 43), // (charge)(...);
            Span::new(0, 42), // (charge)(...)
            Span::new(9, 29), // compute(order.total)
        ];

        // Clone starts at the first token inside `(charge)(...)` even when leading `(` has no token.
        assert!(span_is_atomic_invocation(&file, 0, 1, 42));
        assert!(span_is_atomic_invocation(&file, 0, 1, 43));

        // Clone starts at `(` after callee: previous token (`charge`) is inside the call span.
        assert!(!span_is_atomic_invocation(&file, 1, 8, 42));
        assert!(!span_is_atomic_invocation(&file, 1, 8, 43));

        // Clone starts at inner call `compute` but extends into the outer call: not filtered.
        assert!(!span_is_atomic_invocation(&file, 2, 9, 42));

        // Clone covers only the inner call itself: previous token `(` starts before `compute`'s span.
        assert!(span_is_atomic_invocation(&file, 2, 9, 29));
    }
}
