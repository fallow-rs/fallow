use std::collections::BTreeSet;

use super::boundary::{build_boundary_prefixes, range_contains_boundary};
use super::candidates::Candidates;
use super::concatenation::{FileIndex, SuffixIndex};
use super::{ExactKind, FileData};

/// A raw clone group before conversion to `CloneGroup`.
pub(super) struct RawGroup {
    /// List of (`file_id`, `token_offset`) instances.
    pub(super) instances: Vec<(usize, usize)>,
    /// Clone length in tokens.
    pub(super) length: usize,
}

/// Extract clone groups from the suffix array and LCP array.
///
/// Uses a stack-based approach to find all maximal LCP intervals where the
/// minimum LCP value is >= `min_tokens`, and the interval contains suffixes
/// from at least two different positions (cross-file or non-overlapping
/// same-file).
pub(super) struct CloneGroupExtractionInput<'a, I> {
    pub(super) sa: &'a [I],
    /// Common prefix lengths indexed by text position.
    pub(super) plcp: &'a [I],
    pub(super) text: &'a [I],
    pub(super) index: &'a FileIndex<I>,
    pub(super) min_tokens: usize,
    pub(super) files: &'a [FileData],
    pub(super) focus_file_ids: Option<&'a [bool]>,
    pub(super) may_have_boundaries: bool,
}

pub(super) fn extract_clone_groups<I: SuffixIndex>(
    input: &CloneGroupExtractionInput<'_, I>,
) -> Candidates<I> {
    let sa = input.sa;
    let n = sa.len();
    if n < 2 {
        return Candidates::new();
    }

    let context = CloneGroupScanContext::new(input);
    let mut stack: Vec<(usize, usize)> = Vec::new();
    // Closed large intervals that no closed large interval holds yet,
    // disjoint and in suffix array order.
    let mut large_intervals: Vec<LargeInterval<I>> = Vec::new();
    let mut scratch: Vec<(usize, usize)> = Vec::new();
    let mut groups = Candidates::new();

    let lengths = sa.iter().map(|pos| input.plcp[pos.as_usize()].as_usize());
    for (i, cur_lcp) in lengths.chain([0]).enumerate().skip(1) {
        let mut start = i;

        while let Some(&(top_lcp, top_start)) = stack.last() {
            if top_lcp <= cur_lcp {
                break;
            }
            stack.pop();
            start = top_start;

            // Only prefixes of at least min_tokens enter the stack.
            let interval = CloneInterval {
                begin: start - 1,
                end: i,
                length: top_lcp,
            };
            let length = if interval.end - interval.begin > LARGE_INTERVAL_MIN_POSITIONS {
                let children_from =
                    large_intervals.partition_point(|child| child.begin < interval.begin);
                let children = large_intervals.split_off(children_from);
                let large = LargeInterval::collect(sa, interval, children);
                let length = context.build_large_group(interval, &large.positions, &mut scratch);
                large_intervals.push(large);
                length
            } else {
                context.build_group(interval, &mut scratch)
            };
            if scratch.len() >= 2 && length >= input.min_tokens {
                groups.push(length, &scratch);
            }
        }

        if i < n
            && cur_lcp >= input.min_tokens
            && stack.last().is_none_or(|&(last_lcp, _)| last_lcp < cur_lcp)
        {
            stack.push((cur_lcp, start));
        }
        if stack.is_empty() && !large_intervals.is_empty() {
            large_intervals.clear();
        }
    }

    groups
}

/// Intervals with more suffix positions than this keep their positions in an
/// ordered set. Smaller intervals copy and sort their positions, which is
/// cheaper at that size.
///
/// A long run of one repeated token gives a chain of nested intervals, one
/// per repeat length. A copy and sort per interval is quadratic in the run
/// length. With the ordered set, a parent takes over the set of its largest
/// child, adds the other children (smaller set into larger set), and inserts
/// only the positions that no large child holds. The non-overlap walk then
/// jumps through the set, so the chain costs O(n log^2 n).
const LARGE_INTERVAL_MIN_POSITIONS: usize = 128;

/// A closed interval with more than `LARGE_INTERVAL_MIN_POSITIONS` positions.
struct LargeInterval<I> {
    begin: usize,
    end: usize,
    /// All suffix positions `sa[begin..end]`, in ascending text order.
    positions: BTreeSet<I>,
}

impl<I: SuffixIndex> LargeInterval<I> {
    /// Collect the positions of `interval`. `children` are the closed large
    /// intervals inside it, disjoint and in suffix array order.
    fn collect(sa: &[I], interval: CloneInterval, mut children: Vec<Self>) -> Self {
        let largest = children
            .iter()
            .enumerate()
            .max_by_key(|(_, child)| child.positions.len())
            .map(|(index, _)| index);
        let mut positions = largest
            .map(|index| std::mem::take(&mut children[index].positions))
            .unwrap_or_default();

        let mut cursor = interval.begin;
        for child in children {
            positions.extend(&sa[cursor..child.begin]);
            positions.extend(child.positions);
            cursor = child.end;
        }
        positions.extend(&sa[cursor..interval.end]);

        Self {
            begin: interval.begin,
            end: interval.end,
            positions,
        }
    }
}

struct CloneGroupScanContext<'a, I> {
    sa: &'a [I],
    text: &'a [I],
    index: &'a FileIndex<I>,
    files: &'a [FileData],
    focus_prefix: Option<Vec<I>>,
    boundary_prefixes: Vec<Option<Vec<u32>>>,
    has_boundaries: bool,
}

impl<'a, I: SuffixIndex> CloneGroupScanContext<'a, I> {
    fn new(input: &CloneGroupExtractionInput<'a, I>) -> Self {
        let boundary_prefixes = if input.may_have_boundaries {
            build_boundary_prefixes(input.files)
        } else {
            Vec::new()
        };
        let has_boundaries =
            input.may_have_boundaries && boundary_prefixes.iter().any(Option::is_some);

        Self {
            sa: input.sa,
            text: input.text,
            index: input.index,
            files: input.files,
            focus_prefix: input
                .focus_file_ids
                .map(|ids| build_focus_prefix(input.sa, input.index, ids)),
            boundary_prefixes,
            has_boundaries,
        }
    }

    #[inline]
    fn resolve_instance(&self, pos: usize, length: usize) -> Option<(usize, usize)> {
        let (fid, offset) = self.index.resolve(pos)?;
        if offset + length > self.files[fid].token_count() {
            return None;
        }
        if self.has_boundaries
            && range_contains_boundary(self.boundary_prefixes[fid].as_ref(), offset, length)
        {
            return None;
        }
        Some((fid, offset))
    }

    fn build_group(&self, interval: CloneInterval, scratch: &mut Vec<(usize, usize)>) -> usize {
        scratch.clear();
        if let Some(prefix) = self.focus_prefix.as_deref()
            && !interval_has_focus(prefix, interval.begin, interval.end)
        {
            return interval.length;
        }

        for &pos in &self.sa[interval.begin..interval.end] {
            if let Some(inst) = self.resolve_instance(pos.as_usize(), interval.length) {
                scratch.push(inst);
            }
        }
        scratch.sort_unstable();
        self.separate_instances(scratch, interval.length)
    }

    /// Build the group of a large interval from its ordered position set.
    ///
    /// This keeps the result of `build_group`: the instances in ascending
    /// (`file_id`, offset) order, without an instance that overlaps the
    /// previous kept instance in the same file. Text order equals
    /// (`file_id`, offset) order, because files are concatenated in `file_id`
    /// order. After a kept instance at `pos`, the next candidate is at
    /// `pos + length` or at the start of the next file, whichever comes first.
    /// The walk jumps there, so it does not visit the overlapped positions.
    fn build_large_group(
        &self,
        interval: CloneInterval,
        positions: &BTreeSet<I>,
        instances: &mut Vec<(usize, usize)>,
    ) -> usize {
        instances.clear();
        if let Some(prefix) = self.focus_prefix.as_deref()
            && !interval_has_focus(prefix, interval.begin, interval.end)
        {
            return interval.length;
        }

        let length = interval.length;
        let mut from = I::ZERO;
        while let Some(&pos_raw) = positions.range(from..).next() {
            let pos = pos_raw.as_usize();
            let Some(next_from) = pos_raw.checked_add_one() else {
                if let Some((fid, offset)) = self.resolve_instance(pos, length) {
                    instances.push((fid, offset));
                }
                break;
            };
            from = next_from;
            let Some((fid, offset)) = self.resolve_instance(pos, length) else {
                continue;
            };

            instances.push((fid, offset));
            // The instance fits in this file, so the jump cannot skip the next file.
            let jump = pos + length;
            if jump >= I::EMPTY.as_usize() {
                break;
            }
            from = I::from_usize(jump);
        }

        // The jump can skip the last valid start when all copies overlap.
        if instances.len() == 1
            && let Some(last) = positions
                .iter()
                .rev()
                .find_map(|pos| self.resolve_instance(pos.as_usize(), length))
        {
            return self.separate_pair(instances, last, length);
        }
        length
    }

    fn separate_instances(&self, instances: &mut Vec<(usize, usize)>, length: usize) -> usize {
        let Some(&last) = instances.last() else {
            return length;
        };
        instances.dedup_by(|(file, offset), (prev_file, prev)| {
            file == prev_file && *offset < *prev + length
        });
        if instances.len() == 1 {
            return self.separate_pair(instances, last, length);
        }
        length
    }

    /// A shared prefix of the next block can extend the match past the first copy.
    /// Keep adjacent copies only at the left edge or after a statement terminator.
    fn separate_pair(
        &self,
        instances: &mut Vec<(usize, usize)>,
        last: (usize, usize),
        length: usize,
    ) -> usize {
        let (file, first) = instances[0];
        if first == last.1 {
            return length;
        }
        let start = self.index.start(file);
        if first > 0
            && self.text[start + first - 1] == self.text[start + last.1 - 1]
            && self.files[file].kind(first - 1) != Some(ExactKind::Semicolon)
        {
            return length;
        }
        instances.push(last);
        last.1 - first
    }
}

#[derive(Clone, Copy)]
struct CloneInterval {
    begin: usize,
    end: usize,
    length: usize,
}

fn build_focus_prefix<I: SuffixIndex>(
    sa: &[I],
    index: &FileIndex<I>,
    focus_file_ids: &[bool],
) -> Vec<I> {
    let mut prefix = Vec::with_capacity(sa.len() + 1);
    let mut running = I::ZERO;
    prefix.push(running);
    for &pos in sa {
        let focused = index
            .resolve(pos.as_usize())
            .is_some_and(|(file, _)| focus_file_ids[file]);
        if focused {
            running.inc();
        }
        prefix.push(running);
    }
    prefix
}

fn interval_has_focus<I: SuffixIndex>(focus_prefix: &[I], begin: usize, end: usize) -> bool {
    focus_prefix[end] > focus_prefix[begin]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use oxc_span::Span;
    use proptest::prelude::*;

    use super::super::concatenation::concatenate_with_sentinels;
    use super::super::lcp::build_plcp;
    use super::super::suffix_array::{build_suffix_array, test_symbols};
    use super::*;
    use crate::duplication::normalize::HashedToken;
    use crate::duplication::tokenize::{
        FileTokens, ParseStatus, PunctuationType, SourceToken, TokenKind,
    };

    /// Token value that the test files mark as a boundary token.
    const BOUNDARY_TOKEN: u32 = 0;
    const SEMICOLON: u32 = 8;

    fn make_file(tokens: &[u32]) -> FileData {
        let source_tokens = tokens
            .iter()
            .map(|&token| SourceToken {
                kind: if token == BOUNDARY_TOKEN {
                    TokenKind::Boundary("section".to_string())
                } else if token == SEMICOLON {
                    TokenKind::Punctuation(PunctuationType::Semicolon)
                } else {
                    TokenKind::Identifier(
                        format!("t{token}"),
                        crate::duplication::tokenize::IdentifierRole::Local,
                    )
                },
                span: Span::new(0, 1),
            })
            .collect();
        FileData {
            exact: None,
            source_digest: None,
            path: PathBuf::from("file.ts"),
            hashed_tokens: tokens
                .iter()
                .map(|&token| HashedToken {
                    hash: u64::from(token),
                })
                .collect(),
            file_tokens: FileTokens {
                tokens: source_tokens,
                function_spans: Vec::new(),
                atomic_invocation_spans: Vec::new(),
                literal_argument_spans: Vec::new(),
                source: String::new(),
                line_count: 1,
                parse_status: ParseStatus::default(),
            },
        }
    }

    /// The test oracle uses a dense file map and sorts each interval independently.
    fn reference_extract<I: SuffixIndex>(
        input: &CloneGroupExtractionInput<'_, I>,
        file_of: &[usize],
        file_offsets: &[usize],
    ) -> Vec<RawGroup> {
        let (sa, n) = (input.sa, input.sa.len());
        let boundary_prefixes = build_boundary_prefixes(input.files);
        let mut stack: Vec<(usize, usize)> = Vec::new();
        let mut groups = Vec::new();
        for i in 1..=n {
            let cur_lcp = if i < n {
                input.plcp[sa[i].as_usize()].as_usize()
            } else {
                0
            };
            let mut start = i;
            while let Some(&(top_lcp, top_start)) = stack.last() {
                if top_lcp <= cur_lcp {
                    break;
                }
                stack.pop();
                start = top_start;
                let (begin, end, length) = (start - 1, i, top_lcp);
                if input.focus_file_ids.is_some_and(|ids| {
                    !sa[begin..end]
                        .iter()
                        .any(|&p| ids.get(file_of[p.as_usize()]) == Some(&true))
                }) {
                    continue;
                }
                let mut instances: Vec<(usize, usize)> = sa[begin..end]
                    .iter()
                    .filter_map(|&pos_raw| {
                        let pos = pos_raw.as_usize();
                        let fid = file_of[pos];
                        let offset = pos - file_offsets.get(fid)?;
                        let fits = offset + length <= input.files[fid].hashed_tokens.len();
                        (fits
                            && !range_contains_boundary(
                                boundary_prefixes[fid].as_ref(),
                                offset,
                                length,
                            ))
                        .then_some((fid, offset))
                    })
                    .collect();
                instances.sort_unstable();
                if let Some(group) = reference_group(input.files, &instances, length)
                    && group.length >= input.min_tokens
                {
                    groups.push(group);
                }
            }
            if i < n
                && cur_lcp >= input.min_tokens
                && stack.last().is_none_or(|&(last_lcp, _)| last_lcp < cur_lcp)
            {
                stack.push((cur_lcp, start));
            }
        }
        groups
    }

    fn reference_group(
        files: &[FileData],
        sorted: &[(usize, usize)],
        length: usize,
    ) -> Option<RawGroup> {
        let (&(file, first), &(last_file, last)) = (sorted.first()?, sorted.last()?);
        if file == last_file && last < first + length {
            let data = &files[file];
            let at_start = first == 0
                || data.kind(first - 1) == Some(ExactKind::Semicolon)
                || data.hashed_tokens[first - 1].hash != data.hashed_tokens[last - 1].hash;
            return (first < last && at_start).then(|| RawGroup {
                instances: vec![(file, first), (file, last)],
                length: last - first,
            });
        }

        let mut kept = Vec::new();
        for &(fid, offset) in sorted {
            if kept
                .last()
                .is_some_and(|&(last_fid, prev)| last_fid == fid && offset < prev + length)
            {
                continue;
            }
            kept.push((fid, offset));
        }
        Some(RawGroup {
            instances: kept,
            length,
        })
    }

    /// Each raw group as (`length`, `instances`).
    type GroupTuples = Vec<(usize, Vec<(usize, usize)>)>;

    fn as_tuples(groups: &[RawGroup]) -> GroupTuples {
        groups
            .iter()
            .map(|group| (group.length, group.instances.clone()))
            .collect()
    }

    /// Run the production extractor and the oracle on the same corpus and
    /// return both results.
    fn extract_both(
        corpus: &[Vec<u32>],
        min_tokens: usize,
        focus: Option<&[bool]>,
    ) -> (GroupTuples, GroupTuples) {
        let files: Vec<FileData> = corpus.iter().map(|tokens| make_file(tokens)).collect();
        let (text, file_of, file_offsets) = concatenate_with_sentinels(corpus);
        let sa: Vec<u32> = build_suffix_array(&text)
            .into_iter()
            .map(|v| u32::try_from(v).expect("test index fits u32"))
            .collect();
        let (symbols, _) = test_symbols(&text);
        let plcp = build_plcp(&symbols, &sa);
        let index = FileIndex::new(
            file_offsets.iter().copied().map(u32::from_usize).collect(),
            sa.len(),
        );
        let input = CloneGroupExtractionInput {
            sa: &sa,
            plcp: &plcp,
            text: &symbols,
            index: &index,
            min_tokens,
            files: &files,
            focus_file_ids: focus,
            may_have_boundaries: true,
        };
        (
            as_tuples(&extract_clone_groups(&input).to_groups()),
            as_tuples(&reference_extract(&input, &file_of, &file_offsets)),
        )
    }

    #[test]
    fn two_equal_blocks_in_a_row_keep_both_copies() {
        let corpus = [vec![1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 1, 9]];
        let (mut actual, _) = extract_both(&corpus, 5, None);
        actual.sort_unstable();
        assert_eq!(
            actual,
            [(5, vec![(0, 0), (0, 5)]), (5, vec![(0, 1), (0, 6)])]
        );
        assert!(extract_both(&corpus, 6, None).0.is_empty());
    }

    #[test]
    fn a_shifted_repeat_keeps_one_instance() {
        let corpus = [vec![9, 1, 2, 3, 4, 5, 1, 2, 3, 4, 5, 1, 2, 7]];
        let (actual, _) = extract_both(&corpus, 5, None);
        assert!(actual.contains(&(5, vec![(0, 1), (0, 6)])));
        assert!(!actual.iter().any(|(_, group)| group[0] == (0, 2)));
    }

    #[test]
    fn equal_semicolons_allow_a_repeat_after_the_statement() {
        let corpus = [vec![
            SEMICOLON, 1, 2, 3, 4, SEMICOLON, 1, 2, 3, 4, SEMICOLON, 1, 9,
        ]];
        let (actual, expected) = extract_both(&corpus, 5, None);
        assert!(actual.contains(&(5, vec![(0, 1), (0, 6)])));
        assert_eq!(actual, expected);
    }

    #[test]
    fn one_long_run_matches_reference() {
        let mut tokens = vec![7; 400];
        tokens.push(9);
        let (actual, expected) = extract_both(&[tokens], 50, None);
        // The 270-token repeat has 131 starts. The full 130-token group has three copies.
        assert!(actual.contains(&(130, vec![(0, 0), (0, 130)])));
        assert!(actual.contains(&(130, vec![(0, 0), (0, 130), (0, 260)])));
        assert!(actual.iter().all(|(length, _)| *length >= 50));
        assert_eq!(actual, expected);
    }

    #[test]
    fn long_repeated_token_runs_match_reference() {
        let run: Vec<u32> = std::iter::repeat_n(7, 400).collect();
        let corpus: Vec<Vec<u32>> = (0..5)
            .map(|file| {
                let mut tokens = run.clone();
                tokens.push(100 + file);
                tokens
            })
            .collect();

        let (actual, expected) = extract_both(&corpus, 50, None);

        assert!(!expected.is_empty());
        assert_eq!(actual, expected);
    }

    #[test]
    fn periodic_runs_with_boundaries_match_reference() {
        let corpus: Vec<Vec<u32>> = (0..3_u32)
            .map(|file| {
                (0..900_u32)
                    .map(|index| match index % 97 {
                        0 if file == 1 => BOUNDARY_TOKEN,
                        _ => 1 + index % 3,
                    })
                    .collect()
            })
            .collect();

        let (actual, expected) = extract_both(&corpus, 5, None);

        assert!(!expected.is_empty());
        assert_eq!(actual, expected);
    }

    proptest! {
        #[test]
        fn extraction_matches_reference(
            corpus in prop::collection::vec(prop::collection::vec(0_u32..4, 0..250), 1..6),
            min_tokens in 1_usize..8,
            focus in prop::option::of(prop::collection::vec(any::<bool>(), 6)),
        ) {
            let focus = focus.map(|mask| mask[..corpus.len()].to_vec());
            let (actual, expected) = extract_both(&corpus, min_tokens, focus.as_deref());
            prop_assert_eq!(actual, expected);
        }
    }
}
