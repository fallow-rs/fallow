//! Skip records for the findings that the run leaves as they are.
//!
//! A finding whose mutating action is `auto_fixable` tells a consumer that
//! `fallow fix` acts on it. Each fixer drops a finding that it has no edit
//! for: a statement that the syntax index does not find, an enum member whose
//! removal can run or drop code, a file that does not parse. Without a record
//! the fix output says nothing about such a finding, so a consumer cannot
//! tell it from a finding that the run never saw (issue #6707). This pass
//! runs after every fixer and after the post-edit check, and adds one skip
//! entry for each such finding that has no entry yet.

use std::path::{Path, PathBuf};

use fallow_config::OutputFormat;
use fallow_types::output::FindingAction;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use super::plan::FixPlan;

/// The `skip_reason` of a finding that no fixer has an edit for.
pub(super) const NO_SAFE_EDIT: &str = "no_safe_edit";

/// The `skip_reason` of an edit that the post-edit check rejects.
pub(super) const POST_EDIT_CHECK: &str = "post_edit_check";

const NO_SAFE_EDIT_HELP: &str = "`fallow fix` has no safe edit for this finding, for example because the declaration has a form that fix does not rewrite, or because the removal can change what the kept code does. Remove it by hand, or suppress the finding.";

/// One finding that a fixer can act on: the entry type and the keys of its
/// fix entry.
struct Candidate<'a> {
    kind: &'static str,
    path: &'a Path,
    line: u32,
    name: &'a str,
    parent: Option<&'a str>,
}

/// The key of a fix entry: type, root-relative path, name and parent.
type EntryKey = (String, String, String, Option<String>);

fn entry_key(fix: &serde_json::Value) -> Option<EntryKey> {
    let text = |key: &str| fix.get(key).and_then(serde_json::Value::as_str);
    Some((
        text("type")?.to_owned(),
        text("path")?.to_owned(),
        text("name")?.to_owned(),
        text("parent").map(str::to_owned),
    ))
}

fn auto_fixable(actions: &[FindingAction]) -> bool {
    actions
        .iter()
        .any(|action| matches!(action, FindingAction::Fix(fix) if fix.auto_fixable))
}

/// The findings with an auto-fixable mutating action, in report order.
fn candidates(results: &AnalysisResults) -> Vec<Candidate<'_>> {
    let exports = results
        .unused_exports
        .iter()
        .filter(|finding| auto_fixable(&finding.actions))
        .map(|finding| &finding.export)
        .chain(
            results
                .unused_types
                .iter()
                .filter(|finding| auto_fixable(&finding.actions))
                .map(|finding| &finding.export),
        )
        .map(|export| Candidate {
            kind: "remove_export",
            path: &export.path,
            line: export.line,
            name: &export.export_name,
            parent: None,
        });
    let enum_members = results
        .unused_enum_members
        .iter()
        .filter(|finding| auto_fixable(&finding.actions))
        .map(|finding| (&finding.member, "remove_enum_member"));
    let class_members = results
        .unused_class_members
        .iter()
        .filter(|finding| auto_fixable(&finding.actions))
        .map(|finding| (&finding.member, "remove_class_member"));
    let members = enum_members
        .chain(class_members)
        .map(|(member, kind)| Candidate {
            kind,
            path: &member.path,
            line: member.line,
            name: &member.member_name,
            parent: Some(&member.parent_name),
        });
    exports.chain(members).collect()
}

/// Add a skip entry for each auto-fixable finding that has no fix entry and
/// whose file the plan did not skip as a whole. A skipped file has one entry
/// for all its findings.
pub(super) fn record_unplanned_findings(
    root: &Path,
    results: &AnalysisResults,
    output: OutputFormat,
    plan: &mut FixPlan<'_>,
    fixes: &mut Vec<serde_json::Value>,
) {
    let skipped_files: FxHashSet<PathBuf> = plan
        .skipped()
        .iter()
        .map(|skip| skip.path.clone())
        .collect();
    let recorded: FxHashSet<EntryKey> = fixes.iter().filter_map(entry_key).collect();
    // The removal of a whole enum is a `remove_export` entry that covers
    // each member of the enum.
    let removed_exports: FxHashSet<(String, String)> = fixes
        .iter()
        .filter(|fix| fix.get("skipped").is_none())
        .filter_map(entry_key)
        .filter(|(kind, ..)| kind == "remove_export")
        .map(|(_, path, name, _)| (path, name))
        .collect();
    let mut seen: FxHashSet<EntryKey> = FxHashSet::default();
    for candidate in candidates(results) {
        if skipped_files.contains(candidate.path) {
            continue;
        }
        let relative = candidate
            .path
            .strip_prefix(root)
            .unwrap_or(candidate.path)
            .to_string_lossy()
            .replace('\\', "/");
        let key: EntryKey = (
            candidate.kind.to_owned(),
            relative.clone(),
            candidate.name.to_owned(),
            candidate.parent.map(str::to_owned),
        );
        let covered_by_parent = candidate
            .parent
            .is_some_and(|parent| removed_exports.contains(&(relative.clone(), parent.to_owned())));
        if recorded.contains(&key) || covered_by_parent || !seen.insert(key) {
            continue;
        }
        let display = match candidate.parent {
            Some(parent) => format!("{parent}.{}", candidate.name),
            None => candidate.name.to_owned(),
        };
        if !matches!(output, OutputFormat::Json) {
            let text = format!(
                "Kept {relative}:{} `{display}` as it is: fix has no safe edit for it. Remove it by hand, or suppress the finding.",
                candidate.line,
            );
            plan.note(candidate.path, candidate.line as usize, text);
        }
        let mut entry = serde_json::json!({
            "type": candidate.kind,
            "path": relative,
            "line": candidate.line,
        });
        if let Some(parent) = candidate.parent {
            entry["parent"] = serde_json::json!(parent);
        }
        entry["name"] = serde_json::json!(candidate.name);
        entry["applied"] = serde_json::json!(false);
        entry["skipped"] = serde_json::json!(true);
        entry["skip_reason"] = serde_json::json!(NO_SAFE_EDIT);
        entry["help"] = serde_json::json!(NO_SAFE_EDIT_HELP);
        fixes.push(entry);
    }
}
