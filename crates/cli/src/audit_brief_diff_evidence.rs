//! The diff evidence of the review brief: change anchors and the diff index,
//! read from the diff source of the run.

use std::path::Path;

#[derive(Default)]
pub(super) struct BriefDiffEvidence {
    pub(super) change_anchors: Vec<crate::audit_walkthrough::ChangeAnchor>,
    pub(super) diff_index: Option<fallow_output::DiffIndex>,
}

/// Derive anchors and triage metrics from the SAME diff source the run used:
/// the opt-in shared diff when present, else the committed merge-base diff.
/// The normal git diff is fetched once and parsed into both representations.
pub(super) fn compute_brief_diff_evidence(
    root: &std::path::Path,
    base_ref: &str,
    walkthrough_file: Option<&std::path::Path>,
) -> BriefDiffEvidence {
    let excluded_file = walkthrough_file_relative_to_root(root, walkthrough_file);
    let shared = crate::report::ci::diff_filter::shared_diff_raw()
        .zip(crate::report::ci::diff_filter::shared_diff_index());
    let worktree;
    let (raw, diff_index) = if let Some((raw, index)) = shared {
        (raw, index.clone())
    } else {
        let Ok(diff) = fallow_engine::changed_files::try_get_changed_diff(root, base_ref) else {
            return BriefDiffEvidence::default();
        };
        worktree = diff;
        let index = fallow_output::DiffIndex::from_unified_diff(&worktree);
        (worktree.as_str(), index)
    };
    let mut change_anchors = crate::audit_walkthrough::parse_change_anchors(raw);
    if let Some(excluded) = excluded_file.as_deref() {
        change_anchors.retain(|anchor| anchor.file != excluded);
    }
    BriefDiffEvidence {
        change_anchors,
        diff_index: Some(diff_index),
    }
}

/// The pre-rename path of a head root-relative path in the diff of the run.
pub(super) fn diff_rename_old_path(
    index: Option<&fallow_output::DiffIndex>,
    rel: &str,
) -> Option<String> {
    index?
        .old_path_for_root_relative(rel)
        .map(std::borrow::Cow::into_owned)
}

fn walkthrough_file_relative_to_root(
    root: &Path,
    walkthrough_file: Option<&Path>,
) -> Option<String> {
    let root = dunce::canonicalize(root).ok()?;
    let file = dunce::canonicalize(walkthrough_file?).ok()?;
    let relative = file.strip_prefix(root).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}
