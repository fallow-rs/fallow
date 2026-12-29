//! Action builders for dependency and duplicate-export findings.

use super::*;

/// Build the `FindingAction` vec for the three `unused_dependencies`,
/// `unused_dev_dependencies`, `unused_optional_dependencies` views over the
/// same bare [`UnusedDependency`] struct. Each wrapper differs only in the
/// `package_json_location` string (`"dependencies"` / `"devDependencies"` /
/// `"optionalDependencies"`) in the fix-action description. All three
/// share the cross-workspace swap (when `dep.used_in_workspaces` is
/// non-empty the primary fix flips from `remove-dependency` to
/// `move-dependency` because the dep is imported by ANOTHER workspace and
/// `fallow fix` cannot safely remove it).
pub(super) fn build_unused_dependency_actions(
    dep: &UnusedDependency,
    package_json_location: &str,
) -> Vec<FindingAction> {
    let mut actions = Vec::with_capacity(2);
    let cross_workspace = !dep.used_in_workspaces.is_empty();
    actions.push(if cross_workspace {
        FindingAction::Fix(FixAction {
            kind: FixActionType::MoveDependency,
            auto_fixable: false,
            description: "Move this dependency to the workspace package.json that imports it"
                .to_string(),
            note: Some(
                "fallow fix will not remove dependencies that are imported by another workspace"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        })
    } else {
        FindingAction::Fix(FixAction {
            kind: FixActionType::RemoveDependency,
            auto_fixable: true,
            description: format!("Remove from {package_json_location} in package.json"),
            note: None,
            available_in_catalogs: None,
            suggested_target: None,
        })
    });
    actions.push(build_ignore_dependencies_suppress_action(&dep.package_name));
    actions
}

/// Choose the action note for a mutating finding withheld by `caveats`.
///
/// Peer-only caveats explain that installed manifests are missing so peer
/// dependencies could not be verified, matching the withholding guard in
/// `fallow_engine::fix_plan::deps`. Source caveats keep the source-analysis
/// explanation, and a finding carrying both states both gaps.
pub(super) fn caveat_withhold_note(caveats: &[ReachabilityCaveat]) -> String {
    let has_peer = caveats.contains(&ReachabilityCaveat::IncompletePeerDependencies);
    let has_source = caveats.iter().any(|caveat| {
        matches!(
            caveat,
            ReachabilityCaveat::IncompleteFileAnalysis | ReachabilityCaveat::IncompleteImportGraph
        )
    });
    match (has_source, has_peer) {
        (false, true) => INCOMPLETE_PEER_EVIDENCE_NOTE.to_string(),
        (true, true) => format!("{INCOMPLETE_EVIDENCE_NOTE} {INCOMPLETE_PEER_EVIDENCE_NOTE}"),
        _ => INCOMPLETE_EVIDENCE_NOTE.to_string(),
    }
}

/// Build a paste-ready `ignoreExports` config value from a duplicate-export
/// finding's locations. Returns one `{ file, exports: [<name>] }` entry
/// per distinct file in insertion order. `None` when no locations carry a path,
/// or when the literal export name is the `ignoreExports` wildcard.
pub(super) fn build_duplicate_exports_ignore_rules(
    export: &DuplicateExport,
) -> Option<Vec<IgnoreExportsRule>> {
    if export.export_name == IGNORE_EXPORTS_WILDCARD {
        return None;
    }
    let mut entries: Vec<IgnoreExportsRule> = Vec::with_capacity(export.locations.len());
    for loc in &export.locations {
        // Normalize separators to forward slashes so pasting the action value
        // into `.fallowrc.json` produces a portable rule. On Windows
        // `to_string_lossy` preserves backslashes, and the typed wrapper
        // builds the value before `strip_root_prefix` runs.
        let path = loc.path.to_string_lossy().replace('\\', "/");
        if path.is_empty() {
            continue;
        }
        if entries.iter().any(|existing| existing.file == path) {
            continue;
        }
        entries.push(IgnoreExportsRule {
            file: path,
            exports: vec![export.export_name.clone()],
        });
    }
    if entries.is_empty() {
        None
    } else {
        Some(entries)
    }
}
