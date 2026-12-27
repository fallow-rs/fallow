//! Step 4: Longest common prefixes in suffix order.

use super::concatenation::SuffixIndex;

/// Map each suffix to its lexicographic predecessor. In text order, replace
/// each predecessor with the length of the common prefix (permuted LCP).
/// The extractor reads these lengths in suffix order and still needs the symbols.
pub(super) fn build_plcp<I: SuffixIndex>(text: &[I], sa: &[I]) -> Vec<I> {
    let mut previous = vec![I::EMPTY; sa.len()];
    for pair in sa.windows(2) {
        previous[pair[1].as_usize()] = pair[0];
    }
    let mut matched = 0;
    for (pos, slot) in previous.iter_mut().enumerate() {
        if *slot == I::EMPTY {
            matched = 0;
        } else {
            let prev = slot.as_usize();
            // The suffixes start at distinct positions. At most one reaches
            // any unique separator or the terminal zero at a given offset.
            while text[pos + matched] == text[prev + matched] {
                matched += 1;
            }
        }
        *slot = I::from_usize(matched);
        matched = matched.saturating_sub(1);
    }
    previous
}

#[cfg(test)]
pub(super) fn build_lcp(text: &[i64], sa: &[usize]) -> Vec<usize> {
    let (symbols, _) = super::suffix_array::test_symbols::<usize>(text);
    let plcp = build_plcp(&symbols, sa);
    sa.iter().map(|&pos| plcp[pos]).collect()
}
