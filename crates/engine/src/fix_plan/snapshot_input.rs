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

use super::unplanned::POST_EDIT_CHECK;

/// The fix entry types that a source edit group produces.
const SOURCE_FIX_TYPES: [&str; 3] = ["remove_export", "remove_enum_member", "remove_class_member"];

/// Turn the fix entries of each dropped group into skip entries, so that the
/// output lists an edit as planned or applied only when the plan writes it,
/// and still names each finding that the run leaves (issue #6707). For a
/// human format, keep one stderr line per dropped group on the plan.
pub(super) fn withdraw_dropped_fixes(
    (root, plan): (&Path, &mut FixPlan<'_>),
    fixes: &mut [serde_json::Value],
    dropped: &[DroppedEdit],
    output: OutputFormat,
) {
    for edit in dropped {
        let relative = edit
            .path
            .strip_prefix(root)
            .unwrap_or(&edit.path)
            .to_string_lossy()
            .replace('\\', "/");
        let reason = edit.violation.describe();
        if !matches!(output, fallow_config::OutputFormat::Json) {
            let line = edit.lines.first().copied().unwrap_or(1);
            let text = format!(
                "Kept {relative}:{line} as it is: {reason}. Edit the file by hand, then run `fallow fix --dry-run` again.",
            );
            plan.note(&edit.path, line, text);
        }
        for fix in fixes.iter_mut() {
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
            if !(source_fix && in_group && fix.get("skipped").is_none()) {
                continue;
            }
            let Some(entry) = fix.as_object_mut() else {
                continue;
            };
            entry.remove("__target");
            entry.insert("applied".to_owned(), serde_json::json!(false));
            entry.insert("skipped".to_owned(), serde_json::json!(true));
            entry.insert("skip_reason".to_owned(), serde_json::json!(POST_EDIT_CHECK));
            entry.insert(
                "help".to_owned(),
                serde_json::json!(format!(
                    "The post-edit check kept this text: {reason}. Edit the file by hand, then run `fallow fix --dry-run` again."
                )),
            );
        }
    }
}

/// Mark the `remove_export` entries of each file that gets the statement
/// `export {};` at its end, and keep one stderr line per file on the plan.
///
/// The removals of such a file take away its last `import` or `export`
/// statement. Without the statement TypeScript reads the file as a global
/// script (issue #6706).
pub(super) fn mark_module_markers(
    opts: &PlanRequest<'_>,
    plan: &mut FixPlan<'_>,
    fixes: &mut [serde_json::Value],
) {
    let paths: Vec<PathBuf> = plan
        .sources_mut()
        .module_marker_paths()
        .map(Path::to_path_buf)
        .collect();
    for path in paths {
        let relative = path
            .strip_prefix(opts.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        for fix in fixes.iter_mut() {
            if fix.get("type").and_then(serde_json::Value::as_str) == Some("remove_export")
                && fix.get("path").and_then(serde_json::Value::as_str) == Some(relative.as_str())
                && fix.get("skipped").is_none()
            {
                fix["adds_module_marker"] = serde_json::json!(true);
            }
        }
        if !matches!(opts.output, fallow_config::OutputFormat::Json) {
            let verb = if opts.dry_run { "Would add" } else { "Added" };
            let text = format!(
                "{verb} `export {{}};` at the end of {relative}: the file has no other import or export, and stays a module with it",
            );
            plan.note(&path, usize::MAX, text);
        }
    }
}

#[cfg(test)]
#[path = "source_edits_tests.rs"]
mod tests;
