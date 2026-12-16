//! Read source snapshots and report edits that the engine rejects.

use std::path::Path;

pub(super) use fallow_engine::fix_plan::{
    PostEditInput, QueueOutcome, SourceEdit, SourceSnapshots, line_deletions, line_edit,
    unused_export_names,
};

use super::io::{EncodingError, EncodingMetadata, read_source};
use super::plan::{CapturedHashes, FixPlan, SkipReason};

/// The analysed text of `path`. The first call reads the file and checks its
/// hash. Each later call returns the same text.
pub(super) fn read_source_snapshot(
    root: &Path,
    path: &Path,
    hashes: &CapturedHashes,
    plan: &mut FixPlan,
) -> Option<(String, EncodingMetadata)> {
    if let Some(snapshot) = plan.sources_mut().get(path) {
        return Some(snapshot);
    }
    let read_result = match read_source(root, path) {
        Ok(opt) => opt,
        Err(EncodingError::MixedLineEndings { .. }) => {
            plan.skip(path.to_path_buf(), SkipReason::MixedLineEndings);
            return None;
        }
    };
    let (content, meta) = read_result?;
    if let Some(&expected) = hashes.get(path) {
        let actual = xxhash_rust::xxh3::xxh3_64(content.as_bytes());
        if actual != expected {
            plan.skip(path.to_path_buf(), SkipReason::ContentChanged);
            return None;
        }
    }
    plan.sources_mut().insert(path, content.clone(), meta);
    Some((content, meta))
}

#[path = "source_edits_post_edit.rs"]
mod post_edit;

pub(super) use fallow_engine::fix_plan::DroppedEdit;
pub(super) use post_edit::{mark_module_markers, withdraw_dropped_fixes};

#[cfg(test)]
#[path = "source_edits_tests.rs"]
mod tests;
