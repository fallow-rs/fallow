//! Stable ordering for report rows.

use std::cmp::Ordering;

/// Sort report rows by `compare`, preserving input order for equal rows.
///
/// Sort indices so all row types share one sort implementation. Only the
/// comparisons and swaps depend on the row type. Use the standard slice
/// methods for hot loops that need an inline comparator.
pub fn sort_rows<T>(rows: &mut [T], mut compare: impl FnMut(&T, &T) -> Ordering) {
    if rows.len() < 2 {
        return;
    }
    let mut order = sorted_indices(rows.len(), &mut |a, b| compare(&rows[a], &rows[b]));
    apply_order(&mut order, &mut |a, b| rows.swap(a, b));
}

#[inline(never)]
fn sorted_indices(len: usize, compare: &mut dyn FnMut(usize, usize) -> Ordering) -> Vec<usize> {
    if (1..len).all(|i| compare(i - 1, i).is_le()) {
        return Vec::new();
    }
    let mut order: Vec<_> = (0..len).collect();
    order.sort_by(|&a, &b| compare(a, b));
    order
}

#[inline(never)]
fn apply_order(order: &mut [usize], swap: &mut dyn FnMut(usize, usize)) {
    // Each destination points to its source. Follow a cycle until its
    // last row is in place, marking each completed position as fixed.
    for start in 0..order.len() {
        let mut dest = start;
        while order[dest] != start {
            let source = order[dest];
            swap(dest, source);
            order[dest] = dest;
            dest = source;
        }
        order[dest] = dest;
    }
}

#[cfg(test)]
mod tests {
    use super::sort_rows;

    #[test]
    fn stable_across_permutation_cycles() {
        for len in [0, 1, 2, 5, 17, 100, 1024] {
            for keys in [1, 3, 11, 257] {
                let mut rows: Vec<_> = (0..len).map(|i| ((i * 37 + 1) % keys, i)).collect();
                let mut expected = rows.clone();
                expected.sort_by_key(|row| row.0);
                sort_rows(&mut rows, |a, b| a.0.cmp(&b.0));
                assert_eq!(rows, expected);
            }
        }
    }
}
