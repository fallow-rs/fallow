//! Step 2: Text preparation, rank-reduce and concatenate token sequences with sentinels.

use rustc_hash::FxHashMap;

use super::FileData;

/// Maximum combined token and separator count supported by compact 32-bit
/// suffix-array buffers (`u32` symbols and indices).
///
/// Above this threshold, the detector falls back to wide `usize` buffers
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

/// Return true when the combined token and separator count fits safely inside
/// compact `u32` buffers without overflowing symbols, sentinels, or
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

/// Start of each file and the file that contains the start of each block.
/// Each separator belongs to the file before it, even for an empty file.
pub(super) struct FileIndex<I> {
    starts: Vec<I>,
    blocks: Vec<I>,
}

const BLOCK_SIZE: usize = 256;

impl<I: SuffixIndex> FileIndex<I> {
    pub(super) fn new(starts: Vec<I>, len: usize) -> Self {
        let mut blocks = Vec::with_capacity(len.div_ceil(BLOCK_SIZE));
        let mut file = 0;
        for pos in (0..len).step_by(BLOCK_SIZE) {
            while starts
                .get(file + 1)
                .is_some_and(|next| next.as_usize() <= pos)
            {
                file += 1;
            }
            blocks.push(I::from_usize(file));
        }
        Self { starts, blocks }
    }

    pub(super) fn start(&self, file: usize) -> usize {
        self.starts[file].as_usize()
    }

    /// The block limits the search to at most 255 more file starts.
    #[inline]
    pub(super) fn resolve(&self, pos: usize) -> Option<(usize, usize)> {
        let mut file = self.blocks[pos / BLOCK_SIZE].as_usize();
        while let Some(next) = self.starts.get(file + 1) {
            let start = next.as_usize();
            if pos < start {
                if pos + 1 == start {
                    return None;
                }
                break;
            }
            file += 1;
        }
        Some((file, pos - self.start(file)))
    }
}

/// Reserve zero for the terminator. Section separators sort below file
/// separators. Both sets descend in source order. Token ranks increase
/// in order of first use, including hashes at section boundaries.
pub(super) fn rank_and_concatenate_typed<I: SuffixIndex>(
    files: &mut [FileData],
    boundaries: &[usize],
) -> (Vec<I>, FileIndex<I>, usize) {
    let sentinel_count = files.len().saturating_sub(1);
    let token_count: usize = files.iter().map(|f| f.hashed_tokens.len()).sum();
    let total_len = token_count + sentinel_count;
    let mut text = Vec::with_capacity(total_len + 1);
    let mut starts = Vec::with_capacity(files.len());
    let mut hash_to_rank: FxHashMap<u64, I> = FxHashMap::with_capacity_and_hasher(
        (token_count / 16).min(65_536),
        rustc_hash::FxBuildHasher,
    );
    let first_rank = sentinel_count + boundaries.len() + 1;
    let mut next_rank = I::from_usize(first_rank);

    for (file_id, file) in files.iter_mut().enumerate() {
        starts.push(I::from_usize(text.len()));
        for ht in std::mem::take(&mut file.hashed_tokens) {
            let rank = *hash_to_rank.entry(ht.hash).or_insert_with(|| {
                let current = next_rank;
                next_rank.inc();
                current
            });
            text.push(rank);
        }
        if file_id < sentinel_count {
            text.push(I::from_usize(first_rank - 1 - file_id));
        }
    }
    for (i, &pos) in boundaries.iter().enumerate() {
        text[pos] = I::from_usize(boundaries.len() - i);
    }
    text.push(I::ZERO);
    (
        text,
        FileIndex::new(starts, total_len),
        next_rank.as_usize(),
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
