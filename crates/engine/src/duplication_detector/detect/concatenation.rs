//! Step 2: Text preparation, rank-reduce and concatenate token sequences with sentinels.

use rustc_hash::FxHashMap;

use super::FileData;

/// Maximum combined token and separator count supported by compact 32-bit
/// suffix-array buffers (`i32` symbols and `u32` indices).
///
/// Above this threshold, the detector falls back to wide `(i64, usize)` buffers
/// so large corpora never panic or truncate.
pub(super) const COMPACT_MAX_LEN: usize = (i32::MAX / 2) as usize;

/// Index integer used across suffix-array, LCP, and clone-extraction buffers.
///
/// Compact runs instantiate `u32` to halve working-set memory; corpora larger
/// than [`COMPACT_MAX_LEN`] instantiate `usize` with identical logic.
pub(super) trait SuffixIndex: Copy + Eq + Ord {
    const ZERO: Self;
    const EMPTY: Self;

    fn from_usize(value: usize) -> Self;
    fn as_usize(self) -> usize;
    fn checked_add_one(self) -> Option<Self>;
    fn sub_one(self) -> Self;
    fn add_assign(self, rhs: Self) -> Self;
    fn sub_assign(self, rhs: Self) -> Self;
    fn inc(&mut self);
    fn dec(&mut self);
}

impl SuffixIndex for u32 {
    const ZERO: Self = 0;
    const EMPTY: Self = Self::MAX;

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "compact callers verify length fits below u32::MAX"
    )]
    fn from_usize(value: usize) -> Self {
        value as Self
    }

    #[inline]
    fn as_usize(self) -> usize {
        self as usize
    }

    #[inline]
    fn checked_add_one(self) -> Option<Self> {
        self.checked_add(1)
    }

    #[inline]
    fn sub_one(self) -> Self {
        self - 1
    }

    #[inline]
    fn add_assign(self, rhs: Self) -> Self {
        self + rhs
    }

    #[inline]
    fn sub_assign(self, rhs: Self) -> Self {
        self - rhs
    }

    #[inline]
    fn inc(&mut self) {
        *self += 1;
    }

    #[inline]
    fn dec(&mut self) {
        *self -= 1;
    }
}

impl SuffixIndex for usize {
    const ZERO: Self = 0;
    const EMPTY: Self = Self::MAX;

    #[inline]
    fn from_usize(value: usize) -> Self {
        value
    }

    #[inline]
    fn as_usize(self) -> usize {
        self
    }

    #[inline]
    fn checked_add_one(self) -> Option<Self> {
        self.checked_add(1)
    }

    #[inline]
    fn sub_one(self) -> Self {
        self - 1
    }

    #[inline]
    fn add_assign(self, rhs: Self) -> Self {
        self + rhs
    }

    #[inline]
    fn sub_assign(self, rhs: Self) -> Self {
        self - rhs
    }

    #[inline]
    fn inc(&mut self) {
        *self += 1;
    }

    #[inline]
    fn dec(&mut self) {
        *self -= 1;
    }
}

/// Signed symbol integer stored in the concatenated token stream.
pub(super) trait ConcatSymbol: Copy + Eq + Ord {
    const ZERO: Self;
    const NEG_ONE: Self;

    fn is_sentinel(self) -> bool;
    fn min_zero(self) -> Self;
    fn inc(&mut self);
    fn dec(&mut self);
    fn sub_one(self) -> Self;
    fn as_i128(self) -> i128;
    fn as_non_negative_usize(self) -> usize;
}

impl ConcatSymbol for i32 {
    const ZERO: Self = 0;
    const NEG_ONE: Self = -1;

    #[inline]
    fn is_sentinel(self) -> bool {
        self < 0
    }

    #[inline]
    fn min_zero(self) -> Self {
        self.min(0)
    }

    #[inline]
    fn inc(&mut self) {
        *self += 1;
    }

    #[inline]
    fn dec(&mut self) {
        *self -= 1;
    }

    #[inline]
    fn sub_one(self) -> Self {
        self - 1
    }

    #[inline]
    fn as_i128(self) -> i128 {
        i128::from(self)
    }

    #[inline]
    #[expect(
        clippy::cast_sign_loss,
        reason = "next_rank starts at 0 and only increments"
    )]
    fn as_non_negative_usize(self) -> usize {
        self as usize
    }
}

impl ConcatSymbol for i64 {
    const ZERO: Self = 0;
    const NEG_ONE: Self = -1;

    #[inline]
    fn is_sentinel(self) -> bool {
        self < 0
    }

    #[inline]
    fn min_zero(self) -> Self {
        self.min(0)
    }

    #[inline]
    fn inc(&mut self) {
        *self += 1;
    }

    #[inline]
    fn dec(&mut self) {
        *self -= 1;
    }

    #[inline]
    fn sub_one(self) -> Self {
        self - 1
    }

    #[inline]
    fn as_i128(self) -> i128 {
        i128::from(self)
    }

    #[inline]
    #[expect(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "next_rank starts at 0 and fits in usize"
    )]
    fn as_non_negative_usize(self) -> usize {
        self as usize
    }
}

/// Return true when the combined token and separator count fits safely inside
/// compact `(i32, u32)` buffers without overflowing symbols, sentinels, or
/// suffix-array alphabets.
pub(super) fn can_use_compact_indices(files: &[FileData]) -> bool {
    let sentinel_count = files.len().saturating_sub(1);
    let Some(token_count) = files.iter().try_fold(0_usize, |acc, file| {
        acc.checked_add(file.hashed_tokens.len())
    }) else {
        return false;
    };
    total_len_fits_compact(token_count, sentinel_count)
}

#[inline]
pub(super) const fn total_len_fits_compact(token_count: usize, sentinel_count: usize) -> bool {
    matches!(token_count.checked_add(sentinel_count), Some(total) if total <= COMPACT_MAX_LEN)
}

/// Fused rank-reduction and concatenation into typed buffers.
///
/// Maps each distinct token hash to a non-negative rank (`0, 1, ...`), inserts
/// unique negative sentinels (`-1, -2, ...`) between files, and returns
/// `(text, file_of, file_offsets, unique_ranks)` without allocating
/// intermediate per-file rank vectors.
pub(super) fn rank_and_concatenate_typed<S: ConcatSymbol, I: SuffixIndex>(
    files: &[FileData],
) -> (Vec<S>, Vec<I>, Vec<usize>, usize) {
    let sentinel_count = files.len().saturating_sub(1);
    let token_count: usize = files.iter().map(|f| f.hashed_tokens.len()).sum();
    let total_len = token_count + sentinel_count;

    let mut text = Vec::with_capacity(total_len);
    let mut file_of = Vec::with_capacity(total_len);
    let mut file_offsets = Vec::with_capacity(files.len());

    let mut hash_to_rank: FxHashMap<u64, S> = FxHashMap::with_capacity_and_hasher(
        (token_count / 16).min(65_536),
        rustc_hash::FxBuildHasher,
    );
    let mut next_rank = S::ZERO;
    let mut sentinel = S::NEG_ONE;

    for (file_id, file) in files.iter().enumerate() {
        file_offsets.push(text.len());
        let fid = I::from_usize(file_id);

        for ht in &file.hashed_tokens {
            let rank = *hash_to_rank.entry(ht.hash).or_insert_with(|| {
                let current = next_rank;
                next_rank.inc();
                current
            });
            text.push(rank);
            file_of.push(fid);
        }

        if file_id + 1 < files.len() {
            text.push(sentinel);
            file_of.push(I::EMPTY);
            sentinel.dec();
        }
    }

    (
        text,
        file_of,
        file_offsets,
        next_rank.as_non_negative_usize(),
    )
}

/// Concatenate all ranked token sequences into a single `Vec<i64>`,
/// inserting unique negative sentinel values between files.
///
/// Returns `(text, file_of, file_offsets)` where:
/// - `text` is the concatenated sequence
/// - `file_of[pos]` maps a position in `text` to a file index
///   (`usize::MAX` for sentinel positions)
/// - `file_offsets[file_id]` is the starting position of file `file_id`
///   in `text`
#[cfg(test)]
pub(super) fn concatenate_with_sentinels(
    ranked_files: &[Vec<u32>],
) -> (Vec<i64>, Vec<usize>, Vec<usize>) {
    let sentinel_count = ranked_files.len().saturating_sub(1);
    let total_len: usize = ranked_files.iter().map(Vec::len).sum::<usize>() + sentinel_count;

    let mut text = Vec::with_capacity(total_len);
    let mut file_of = Vec::with_capacity(total_len);
    let mut file_offsets = Vec::with_capacity(ranked_files.len());

    let mut sentinel: i64 = -1;

    for (file_id, ranks) in ranked_files.iter().enumerate() {
        file_offsets.push(text.len());

        for &r in ranks {
            text.push(i64::from(r));
            file_of.push(file_id);
        }

        if file_id + 1 < ranked_files.len() {
            text.push(sentinel);
            file_of.push(usize::MAX);
            sentinel -= 1;
        }
    }

    (text, file_of, file_offsets)
}
