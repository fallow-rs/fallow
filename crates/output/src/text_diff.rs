//! Line edits and unified diffs for file previews.

use crate::FixReplacement;
use similar::TextDiff;

/// Render a unified diff with the supplied file labels and three lines of context.
pub fn unified_diff(before: &str, after: &str, old_label: &str, new_label: &str) -> String {
    TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string()
}

/// Keep unchanged lines out of the approval document.
pub fn replacements(before: &str, after: &str) -> Vec<FixReplacement> {
    let diff = TextDiff::from_lines(before, after);
    let mut offset = 0;
    let mut edits = Vec::new();
    for op in diff.ops() {
        let start = offset;
        offset += op
            .old_range()
            .map(|index| diff.old_lookup()[index].len())
            .sum::<usize>();
        if op.tag() != similar::DiffTag::Equal {
            edits.push(FixReplacement {
                start,
                end: offset,
                text: op
                    .new_range()
                    .map(|index| &diff.new_lookup()[index])
                    .collect(),
            });
        }
    }
    edits
}
