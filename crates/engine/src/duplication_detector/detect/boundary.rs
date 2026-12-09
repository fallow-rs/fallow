use super::FileData;
use super::concatenation::ConcatSymbol;
use crate::duplicates::tokenize::TokenKindRef;

pub(super) fn build_boundary_prefixes(files: &[FileData]) -> Vec<Option<Vec<u32>>> {
    files
        .iter()
        .map(|file| {
            if !(0..file.hashed_tokens.len()).any(|index| hashed_token_is_boundary(file, index)) {
                return None;
            }

            let mut prefix = Vec::with_capacity(file.hashed_tokens.len() + 1);
            let mut count = 0_u32;
            prefix.push(count);
            for index in 0..file.hashed_tokens.len() {
                if hashed_token_is_boundary(file, index) {
                    count += 1;
                }
                prefix.push(count);
            }
            Some(prefix)
        })
        .collect()
}

/// Replace each section boundary token in `text` with a unique negative
/// sentinel, below every value already in `text`.
///
/// A component file (Vue, Svelte, Astro) holds one boundary token before each
/// section. With equal boundary values, the suffix array finds repeats that
/// run through several sections. The extractor drops each instance that holds
/// a boundary, and a shorter repeat inside one section is not maximal, so it
/// gets no group. Unique values stop each repeat at the section border, so
/// each section of identical files forms its own maximal repeat.
pub(super) fn isolate_boundaries<S: ConcatSymbol>(
    text: &mut [S],
    files: &[FileData],
    file_offsets: &[usize],
) {
    let mut sentinel = text
        .iter()
        .copied()
        .min()
        .unwrap_or(S::ZERO)
        .min_zero()
        .sub_one();
    for (file, &start) in files.iter().zip(file_offsets) {
        for offset in 0..file.hashed_tokens.len() {
            if hashed_token_is_boundary(file, offset) {
                text[start + offset] = sentinel;
                sentinel.dec();
            }
        }
    }
}

/// Whether the token of the hashed token at `index` is a section boundary.
fn hashed_token_is_boundary(file: &FileData, index: usize) -> bool {
    file.file_tokens
        .tokens
        .get(index)
        .is_some_and(|source| matches!(source.kind, TokenKindRef::Boundary(_)))
}

pub(super) fn range_contains_boundary(
    prefix: Option<&Vec<u32>>,
    offset: usize,
    length: usize,
) -> bool {
    prefix.is_some_and(|prefix| prefix[offset] != prefix[offset + length])
}
