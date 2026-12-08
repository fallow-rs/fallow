//! Manifest deltas of an audit: dependency anchors, newly added workspace
//! packages, and the advisory workspace changes of `fallow audit`.

use std::path::{Path, PathBuf};

use crate::check::CheckResult;
use fallow_api::audit_run::{BaseFileReader, BaseRead};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::base_worktree::git_toplevel;

/// Read every changed `package.json` at head and at base (through the batch
/// git reader) and project the pairs onto dependency anchors and newly added
/// workspace packages through the shared builders in
/// `fallow_api::dependency_deltas`, so the CLI and the typed runtime cannot
/// drift. Manifest keys are root-relative like every other anchor; the git read
/// uses the repository-relative path. Best-effort like the weakening scan: an
/// unreadable manifest yields nothing, and a base-reader error stops the scan.
pub(super) fn compute_manifest_deltas(
    root: &Path,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    check: Option<&CheckResult>,
    rename_old_path: &dyn Fn(&str) -> Option<String>,
) -> (
    Vec<crate::audit_decision_surface::DependencyAnchor>,
    Vec<String>,
) {
    use fallow_api::dependency_deltas::{
        ManifestPair, dependency_anchors_from_manifests_with_workspaces, is_manifest_path,
        workspace_manifest_map, workspace_name_set, workspace_package_deltas_from_manifests,
    };

    let Some(git_root) = git_toplevel(root) else {
        return (Vec::new(), Vec::new());
    };
    let root_prefix = root
        .strip_prefix(&git_root)
        .unwrap_or_else(|_| Path::new(""));
    let mut manifests: Vec<(String, PathBuf, &PathBuf)> = Vec::new();
    for abs in changed_files {
        let (Ok(root_relative), Ok(git_relative)) =
            (abs.strip_prefix(root), abs.strip_prefix(&git_root))
        else {
            continue;
        };
        let manifest = root_relative.to_string_lossy().replace('\\', "/");
        if is_manifest_path(&manifest) {
            manifests.push((manifest, git_relative.to_path_buf(), abs));
        }
    }
    if manifests.is_empty() {
        return (Vec::new(), Vec::new());
    }
    manifests.sort();
    let Some(mut reader) = BaseFileReader::spawn(root) else {
        return (Vec::new(), Vec::new());
    };

    let mut pairs = Vec::new();
    for (manifest, git_relative, abs) in manifests {
        let Ok(head) = std::fs::read_to_string(abs) else {
            continue;
        };
        let mut base = match reader.read(base_ref, &git_relative) {
            BaseRead::Content(base) => Some(base),
            BaseRead::Missing => None,
            BaseRead::Error => break,
        };
        // A manifest that moved with its package (`git mv packages/a
        // packages/b`) is not new: read it at its pre-rename path so its
        // dependency list is diffed, not reported wholesale as added.
        if base.is_none()
            && let Some(old) = rename_old_path(&manifest)
        {
            base = match reader.read(base_ref, &root_prefix.join(old)) {
                BaseRead::Content(base) => Some(base),
                BaseRead::Missing => None,
                BaseRead::Error => break,
            };
        }
        pairs.push(ManifestPair {
            manifest,
            base,
            head,
        });
    }
    let package_importers = check.and_then(|c| c.package_importers.as_ref());
    let workspace_names = check.map(|c| workspace_name_set(&c.workspaces));
    let workspace_manifests = check.map(|c| workspace_manifest_map(&c.workspaces, root));
    let anchors = dependency_anchors_from_manifests_with_workspaces(
        &pairs,
        package_importers,
        workspace_names.as_ref(),
    );
    let workspace_packages =
        workspace_package_deltas_from_manifests(&pairs, workspace_manifests.as_ref());
    (anchors, workspace_packages)
}

/// Compute advisory workspace changes on the non-brief `fallow audit` path.
/// Returns immediately with zero git calls when no `package.json` changed.
pub(super) fn compute_audit_workspace_changes(
    root: &Path,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    check: Option<&CheckResult>,
) -> fallow_output::WorkspaceChangesReport {
    let has_manifest = changed_files.iter().any(|abs| {
        abs.strip_prefix(root).is_ok_and(|rel| {
            fallow_api::dependency_deltas::is_manifest_path(
                &rel.to_string_lossy().replace('\\', "/"),
            )
        })
    });
    if !has_manifest {
        return fallow_output::WorkspaceChangesReport::default();
    }
    let renames: FxHashMap<String, String> =
        fallow_engine::changed_files::try_get_renamed_files(root, base_ref)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|rename| {
                let to = rename
                    .to
                    .strip_prefix(root)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/");
                let from = rename
                    .from
                    .strip_prefix(root)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/");
                Some((to, from))
            })
            .collect();
    let (anchors, workspace_packages) =
        compute_manifest_deltas(root, base_ref, changed_files, check, &|rel| {
            renames.get(rel).cloned()
        });
    let mut deltas = crate::audit_brief::ReviewDeltas::default();
    fallow_api::dependency_deltas::fill_dependency_delta_keys(&mut deltas, &anchors);
    fallow_api::dependency_deltas::fill_workspace_package_delta_keys(
        &mut deltas,
        workspace_packages,
    );
    fallow_output::WorkspaceChangesReport {
        workspace_package_added: deltas.workspace_package_added,
        workspace_dependency_added: deltas.workspace_dependency_added,
    }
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
