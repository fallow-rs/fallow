//! Step 4: LCP array construction using Kasai's algorithm.

use super::concatenation::{ConcatSymbol, SuffixIndex};

/// Build a typed LCP (Longest Common Prefix) array using Kasai's algorithm.
///
/// `lcp[i]` is the length of the longest common prefix between suffixes
/// `sa[i]` and `sa[i-1]`. `lcp[0]` is always 0.
///
/// The LCP computation stops at sentinel boundaries (negative values in
/// `text`) to prevent matches from crossing file boundaries.
pub(super) fn build_lcp_typed<S: ConcatSymbol, I: SuffixIndex>(text: &[S], sa: &[I]) -> Vec<I> {
    let len = sa.len();
    if len == 0 {
        return Vec::new();
    }

    let mut rank = vec![I::ZERO; len];
    for (suffix_rank, &pos) in sa.iter().enumerate() {
        rank[pos.as_usize()] = I::from_usize(suffix_rank);
    }

    let mut lcp = vec![I::ZERO; len];
    let mut matched: usize = 0;

    for pos in 0..len {
        let suffix_rank = rank[pos].as_usize();
        if suffix_rank == 0 {
            matched = 0;
            continue;
        }
        let prev = sa[suffix_rank - 1].as_usize();
        while pos + matched < len && prev + matched < len {
            let symbol = text[pos + matched];
            if symbol.is_sentinel() || symbol != text[prev + matched] {
                break;
            }
            matched += 1;
        }
        lcp[suffix_rank] = I::from_usize(matched);
        matched = matched.saturating_sub(1);
    }

    lcp
}

/// Test-only `i64`/`usize` wrapper delegating directly to [`build_lcp_typed`].
#[cfg(test)]
pub(super) fn build_lcp(text: &[i64], sa: &[usize]) -> Vec<usize> {
    if text.iter().all(|&v| i32::try_from(v).is_ok())
        && sa.iter().all(|&v| u32::try_from(v).is_ok())
    {
        let text_i32: Vec<i32> = text
            .iter()
            .map(|&v| i32::try_from(v).unwrap_or_default())
            .collect();
        let sa_u32: Vec<u32> = sa
            .iter()
            .map(|&v| u32::try_from(v).unwrap_or_default())
            .collect();
        return build_lcp_typed::<i32, u32>(&text_i32, &sa_u32)
            .into_iter()
            .map(SuffixIndex::as_usize)
            .collect();
    }
    build_lcp_typed::<i64, usize>(text, sa)
}
