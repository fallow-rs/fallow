//! The changed `package.json` manifests of one audit run, read at head and at
//! base one time, with the workspaces that classify their entries.
//!
//! The CLI audit, its review brief and the typed audit all read the manifest
//! deltas from [`AuditManifestDeltas`], so the routes cannot disagree, and the
//! advisories do not depend on the dead-code result or on the base snapshot.

use std::path::{Path, PathBuf};

use fallow_engine::changed_files::RenamedFile;
use fallow_engine::module_graph::PackageImporters;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{BaseFileReader, BaseRead};
use crate::decision_surface::{DependencyAnchor, DependencyChangeKind, dependency_delta_key};
use crate::dependency_deltas::{
    ManifestPair, WorkspaceLookup, dependency_anchors_from_manifests_with_workspaces,
    is_manifest_path, workspace_package_deltas_from_manifests,
};

/// The changed manifests of an audit run with their base and head text.
#[derive(Debug, Clone, Default)]
pub struct AuditManifestDeltas {
    /// One pair per readable changed manifest, sorted by manifest path.
    pub pairs: Vec<ManifestPair>,
    /// The discovered workspaces of the head tree. Empty when no manifest
    /// changed.
    pub workspaces: WorkspaceLookup,
}

impl AuditManifestDeltas {
    /// Read every changed `package.json` at head and at `base_ref`. A manifest
    /// that git reports as moved from another manifest reads its base at the
    /// pre-rename path, so a moved package is not new. Git also pairs a new
    /// manifest with any file of similar text, such as a template JSON. Only a
    /// manifest source keeps the package old.
    ///
    /// Best effort: an unreadable head manifest is skipped, and a base-reader
    /// error stops the scan. Spawns no process and discovers no workspace when
    /// no manifest changed.
    #[must_use]
    pub fn read(
        root: &Path,
        base_ref: &str,
        changed_files: &FxHashSet<PathBuf>,
        renames: &[RenamedFile],
        workspace_patterns: impl FnOnce() -> Vec<String>,
    ) -> Self {
        let mut manifests: Vec<(String, &PathBuf)> = changed_files
            .iter()
            .filter_map(|abs| {
                let rel = abs.strip_prefix(root).ok()?;
                let manifest = rel.to_string_lossy().replace('\\', "/");
                is_manifest_path(&manifest).then_some((manifest, abs))
            })
            .collect();
        if manifests.is_empty() {
            return Self::default();
        }
        manifests.sort();
        let Ok(git_root) = fallow_engine::changed_files::resolve_git_toplevel(root) else {
            return Self::default();
        };
        let Some(mut reader) = BaseFileReader::spawn(root) else {
            return Self::default();
        };

        let mut pairs = Vec::with_capacity(manifests.len());
        for (manifest, abs) in manifests {
            let Some(head) = read_head(root, abs) else {
                continue;
            };
            let base = match read_base(&mut reader, base_ref, &git_root, abs, renames) {
                BaseRead::Content(base) => Some(base),
                BaseRead::Missing => None,
                BaseRead::Error => break,
            };
            pairs.push(ManifestPair {
                manifest,
                base,
                head,
            });
        }
        let workspaces = fallow_engine::discover::discover_workspace_packages_with_patterns(
            root,
            &workspace_patterns(),
        );
        Self {
            pairs,
            workspaces: WorkspaceLookup::new(&workspaces, root),
        }
    }

    /// The dependency anchors of the changed manifests. Importer counts come
    /// from `package_importers`; without it every count is zero.
    #[must_use]
    pub fn dependency_anchors(
        &self,
        package_importers: Option<&FxHashMap<String, PackageImporters>>,
    ) -> Vec<DependencyAnchor> {
        dependency_anchors_from_manifests_with_workspaces(
            &self.pairs,
            package_importers,
            Some(&self.workspaces),
        )
    }

    /// `<manifest>::<name>` keys of the workspace packages whose manifest did
    /// not exist at base.
    #[must_use]
    pub fn workspace_packages_added(&self) -> Vec<String> {
        workspace_package_deltas_from_manifests(&self.pairs, Some(&self.workspaces))
    }

    /// The advisory workspace changes of the run.
    #[must_use]
    pub fn workspace_changes(&self) -> fallow_output::WorkspaceChangesReport {
        if self.pairs.is_empty() {
            return fallow_output::WorkspaceChangesReport::default();
        }
        let mut workspace_dependency_added: Vec<String> = self
            .dependency_anchors(None)
            .iter()
            .filter(|anchor| anchor.kind == DependencyChangeKind::WorkspaceAdded)
            .flat_map(|anchor| {
                anchor
                    .entries
                    .iter()
                    .map(|entry| dependency_delta_key(&anchor.manifest, anchor.kind, entry))
            })
            .collect();
        workspace_dependency_added.sort();
        workspace_dependency_added.dedup();
        fallow_output::WorkspaceChangesReport {
            workspace_package_added: self.workspace_packages_added(),
            workspace_dependency_added,
        }
    }
}

/// The head text of the manifest at `abs`. A manifest that resolves outside
/// `root` (a symlink), is not a regular file, is too large or is not UTF-8
/// gives `None`.
fn read_head(root: &Path, abs: &Path) -> Option<String> {
    let bytes = fallow_types::read_guard::read_bytes_inside(
        root,
        abs,
        fallow_types::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    String::from_utf8(bytes).ok()
}

/// The base text of the manifest at `abs`, read at its pre-rename path when
/// git reports it as moved from another manifest.
fn read_base(
    reader: &mut BaseFileReader,
    base_ref: &str,
    git_root: &Path,
    abs: &Path,
    renames: &[RenamedFile],
) -> BaseRead {
    let mut read = |path: &Path| match path.strip_prefix(git_root) {
        Ok(relative) => reader.read(base_ref, relative),
        Err(_) => BaseRead::Missing,
    };
    match read(abs) {
        BaseRead::Missing => {}
        found => return found,
    }
    let old = renames
        .iter()
        .find(|rename| rename.to == abs)
        .map(|rename| rename.from.as_path())
        .filter(|old| is_manifest_path(&old.to_string_lossy().replace('\\', "/")));
    old.map_or(BaseRead::Missing, read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_manifest_inside_root_is_read() {
        let root = tempfile::tempdir().expect("temp dir");
        let manifest = root.path().join("package.json");
        std::fs::write(&manifest, "{}").expect("write manifest");
        assert_eq!(read_head(root.path(), &manifest).as_deref(), Some("{}"));
    }

    #[cfg(unix)]
    #[test]
    fn head_manifest_linked_outside_root_is_not_read() {
        let root = tempfile::tempdir().expect("temp dir");
        let outside = tempfile::tempdir().expect("temp dir");
        let target = outside.path().join("secret.json");
        std::fs::write(&target, r#"{"dependencies":{"x":"1"}}"#).expect("write target");
        let manifest = root.path().join("package.json");
        std::os::unix::fs::symlink(&target, &manifest).expect("symlink");
        assert_eq!(read_head(root.path(), &manifest), None);
    }
}
