use super::ExactKind;
use super::FileData;

pub(super) fn build_boundary_prefixes(files: &[FileData]) -> Vec<Option<Vec<u32>>> {
    files
        .iter()
        .map(|file| {
            if !(0..file.token_count()).any(|index| hashed_token_is_boundary(file, index)) {
                return None;
            }

            let mut prefix = Vec::with_capacity(file.token_count() + 1);
            let mut count = 0_u32;
            prefix.push(count);
            for index in 0..file.token_count() {
                if hashed_token_is_boundary(file, index) {
                    count += 1;
                }
                prefix.push(count);
            }
            Some(prefix)
        })
        .collect()
}

/// Section separators need distinct symbols so that the suffix array
/// finds maximal repeats within each section of a component file.
pub(super) fn positions(files: &[FileData]) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut start = 0;
    for file in files {
        let len = file.token_count();
        positions.extend(
            (0..len)
                .filter(|&i| hashed_token_is_boundary(file, i))
                .map(|i| start + i),
        );
        start += len + 1;
    }
    positions
}

/// Whether the token of the hashed token at `index` is a section boundary.
fn hashed_token_is_boundary(file: &FileData, index: usize) -> bool {
    file.kind(index) == Some(ExactKind::Boundary)
}

pub(super) fn range_contains_boundary(
    prefix: Option<&Vec<u32>>,
    offset: usize,
    length: usize,
) -> bool {
    prefix.is_some_and(|prefix| prefix[offset] != prefix[offset + length])
}
