//! Trim the leading `;` tokens of each raw clone group.
//!
//! A `;` ends the statement or declaration before it. When that statement
//! differs between the instances, a clone that starts on the `;` reports the
//! line of the different statement as its first line.

use super::ExactKind;
use super::FileData;
use super::candidates::Candidates;
use super::concatenation::SuffixIndex;

/// Drop the leading `;` tokens of each group, and each group that then has
/// fewer than `min_tokens` tokens.
pub(super) fn trim_leading_semicolons<I: SuffixIndex>(
    mut raw_groups: Candidates<I>,
    files: &[FileData],
    min_tokens: usize,
) -> Candidates<I> {
    raw_groups.trim(min_tokens, |file, offset, length| {
        (0..length)
            .take_while(|&index| is_semicolon(&files[file], offset + index))
            .count()
    });
    raw_groups
}

/// Whether the hashed token at `index` of `file` is a `;`.
fn is_semicolon(file: &FileData, index: usize) -> bool {
    file.kind(index) == Some(ExactKind::Semicolon)
}
