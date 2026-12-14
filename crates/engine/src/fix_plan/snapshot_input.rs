use super::*;
/// The analysed text of `path`. The first call reads the file and checks its
/// hash. Each later call returns the same text.
pub(super) fn read_source_snapshot(
    root: &Path,
    path: &Path,
    hashes: &CapturedHashes,
    plan: &mut FixPlan<'_>,
) -> Option<(String, EncodingMetadata)> {
    if let Some(snapshot) = plan.sources_mut().get(path) {
        return Some(snapshot);
    }
    let (content, meta) = plan::read_source_with_hash_check(root, path, hashes, plan)?;
    plan.sources_mut().insert(path, content.clone(), meta);
    Some((content, meta))
}
/// The fix entry types that a source edit group produces.
const SOURCE_FIX_TYPES: [&str; 3] = ["remove_export", "remove_enum_member", "remove_class_member"];

/// Remove the fix entries of each dropped group, so that the output lists
/// only the edits that the plan writes. For a human format, keep one stderr
/// line per dropped group on the plan.
pub(super) fn withdraw_dropped_fixes(
    (root, plan): (&Path, &mut FixPlan<'_>),
    fixes: &mut Vec<serde_json::Value>,
    dropped: &[DroppedEdit],
    output: fallow_config::OutputFormat,
) {
    for edit in dropped {
        let relative = edit
            .path
            .strip_prefix(root)
            .unwrap_or(&edit.path)
            .to_string_lossy()
            .replace('\\', "/");
        if !matches!(output, fallow_config::OutputFormat::Json) {
            let line = edit.lines.first().copied().unwrap_or(1);
            let text = format!(
                "Kept {relative}:{line} as it is: {}. Edit the file by hand, then run `fallow fix --dry-run` again.",
                edit.violation.describe(),
            );
            plan.note(&edit.path, line, text);
        }
        fixes.retain(|fix| {
            let source_fix = fix
                .get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|kind| SOURCE_FIX_TYPES.contains(&kind));
            let in_group = fix.get("path").and_then(serde_json::Value::as_str)
                == Some(relative.as_str())
                && fix
                    .get("line")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|line| usize::try_from(line).ok())
                    .is_some_and(|line| edit.lines.contains(&line));
            !(source_fix && in_group && fix.get("skipped").is_none())
        });
    }
}

#[cfg(test)]
#[path = "source_edits_tests.rs"]
mod tests;
