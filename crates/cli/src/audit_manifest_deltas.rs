//! Human lines of the manifest deltas of `fallow audit` and
//! `fallow audit --brief`. The shared audit runner reads the manifests
//! (`fallow_engine::audit::audit_run::AuditManifestDeltas`).

use std::path::PathBuf;

use fallow_config::WorkspaceInfo;
use fallow_engine::audit::audit_run::{AuditManifestDeltas, ManifestReadInput};
use fallow_engine::workspace_scope::WorkspaceScope;
use rustc_hash::FxHashSet;

use super::AuditOptions;
use crate::audit_brief::ReviewDeltas;
use crate::check::CheckResult;
use fallow_engine::programmatic::decision_surface::DependencyAnchor;

/// The workspace selection of the audit (`--workspace`,
/// `--changed-workspaces`). The head run already reported an invalid
/// selection, so an error selects every workspace.
pub(super) fn selected_workspaces(
    opts: &AuditOptions<'_>,
    workspaces: &[WorkspaceInfo],
    ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
) -> Option<WorkspaceScope> {
    fallow_engine::workspace_scope::resolve_workspace_scope(
        opts.root,
        opts.workspace,
        opts.changed_workspaces,
        workspaces,
        ignore_workspaces,
    )
    .ok()
    .flatten()
}

/// The dependency anchors and the new workspace packages of the review-brief
/// benchmark corpus, read outside the timed path. Queries renames only when a
/// manifest changed.
pub(super) fn preloaded_manifest_deltas(
    opts: &AuditOptions<'_>,
    check: Option<&CheckResult>,
    changed_files: &FxHashSet<PathBuf>,
    base_ref: &str,
) -> (Vec<DependencyAnchor>, Vec<String>) {
    let renames = if changed_files
        .iter()
        .any(|path| path.ends_with("package.json"))
    {
        fallow_engine::audit::audit_run::renamed_files(opts.root, base_ref)
    } else {
        Vec::new()
    };
    let ignore_workspaces = check.map_or_else(
        || super::audit_ignore_workspaces(opts),
        |check| check.config.ignore_workspaces.clone(),
    );
    let manifests = AuditManifestDeltas::read(
        &ManifestReadInput {
            root: opts.root,
            base_ref,
            changed_files,
            renames: &renames,
            shared_diff: None,
        },
        || super::audit_workspace_patterns(opts),
        || ignore_workspaces.clone(),
        |workspaces, bound_ignores| selected_workspaces(opts, workspaces, bound_ignores),
    );
    (
        manifests.dependency_anchors(check.and_then(|check| check.package_importers.as_ref())),
        manifests.workspace_packages_added(),
    )
}

/// Write the manifest keys onto the brief deltas. Git gives both manifest
/// versions, so the keys need no base snapshot: without one, a manifest
/// change still creates the deltas. Returns whether a base snapshot built the
/// deltas, because the graph deltas and the decisions on them need one.
pub(super) fn fill_review_deltas(
    review_deltas: &mut Option<ReviewDeltas>,
    dependency_anchors: &[DependencyAnchor],
    workspace_packages_added: Vec<String>,
) -> bool {
    let has_base_snapshot = review_deltas.is_some();
    if has_base_snapshot || !dependency_anchors.is_empty() || !workspace_packages_added.is_empty() {
        let deltas = review_deltas.get_or_insert_with(Default::default);
        fallow_engine::programmatic::dependency_deltas::fill_dependency_delta_keys(
            deltas,
            dependency_anchors,
        );
        fallow_engine::programmatic::dependency_deltas::fill_workspace_package_delta_keys(
            deltas,
            workspace_packages_added,
        );
    }
    has_base_snapshot
}

/// The human lines of the advisory workspace changes: new workspace packages
/// first, then new workspace dependency edges. Empty lists give no line.
pub fn workspace_change_lines(packages: &[String], dependencies: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    if !packages.is_empty() {
        lines.push(format!(
            "  new workspace package{}: {}",
            crate::report::plural(packages.len()),
            dependency_key_names(packages)
        ));
    }
    if !dependencies.is_empty() {
        lines.push(format!(
            "  new workspace dependenc{}: {}",
            if dependencies.len() == 1 { "y" } else { "ies" },
            dependency_key_names(dependencies)
        ));
    }
    lines
}

/// Render dependency delta keys (`<manifest>::<name>[@<from>-><to>]`) as the
/// names a human reads: `react ^18.0.0 to ^19.0.0 (package.json)`.
pub fn dependency_key_names(keys: &[String]) -> String {
    keys.iter()
        .map(|key| {
            let (manifest, rest) = key.split_once("::").unwrap_or(("", key));
            // A leading @ belongs to the scope; later @ signs may also occur
            // inside npm alias ranges, so only split at the first non-leading one.
            let (name, range) = rest
                .match_indices('@')
                .find(|(index, _)| *index > 0)
                .map_or((rest, None), |(index, _)| {
                    (&rest[..index], rest[index + 1..].split_once("->"))
                });
            let range_text = range
                .map(|(from, to)| format!(" {from} to {to}"))
                .unwrap_or_default();
            let manifest_text = if manifest.is_empty() || manifest == "package.json" {
                String::new()
            } else {
                format!(" ({manifest})")
            };
            format!("{name}{range_text}{manifest_text}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_names_preserve_scopes_and_manifest_labels() {
        let keys = [
            "package.json::@scope/one",
            "package.json::@scope/two",
            "package.json::other",
            "package.json::plain",
            "packages/app/package.json::@scope/workspace",
            "@scope/unqualified",
        ]
        .map(str::to_string);
        assert_eq!(
            dependency_key_names(&keys),
            "@scope/one, @scope/two, other, plain, @scope/workspace (packages/app/package.json), @scope/unqualified"
        );
    }

    #[test]
    fn dependency_names_preserve_scoped_bumps_and_alias_ranges() {
        let keys = [
            "package.json::@scope/bumped@^1.0.0->^2.0.0",
            "packages/app/package.json::plain@^1.0.0->^2.0.0",
            "package.json::@scope/alias@npm:@other/pkg@^1.0.0->npm:@other/pkg@^2.0.0",
        ]
        .map(str::to_string);
        assert_eq!(
            dependency_key_names(&keys),
            "@scope/bumped ^1.0.0 to ^2.0.0, plain ^1.0.0 to ^2.0.0 (packages/app/package.json), @scope/alias npm:@other/pkg@^1.0.0 to npm:@other/pkg@^2.0.0"
        );
    }
}
