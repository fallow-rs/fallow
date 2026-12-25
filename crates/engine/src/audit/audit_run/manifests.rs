//! The changed `package.json` manifests of one audit run, read at head and at
//! base one time, with the workspaces that classify their entries.
//!
//! The CLI audit, its review brief, the typed audit, the typed brief and the
//! typed decision surface all read the manifest deltas from
//! [`AuditManifestDeltas`], so the routes cannot disagree, and the advisories do
//! not depend on the dead-code result or on the base snapshot.

use std::path::{Path, PathBuf};

use crate::changed_files::RenamedFile;
use crate::module_graph::PackageImporters;
use crate::workspace_scope::WorkspaceScope;
use fallow_config::WorkspaceInfo;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{BaseFileReader, BaseRead};
use crate::programmatic::decision_surface::DependencyAnchor;
use crate::programmatic::dependency_deltas::{
    ManifestDependencyDeltas, ManifestPair, WorkspaceLookup, is_manifest_path,
    manifest_dependency_deltas_with_workspaces, push_manifest_anchors,
    workspace_package_deltas_from_manifests,
};

/// The dependency deltas of the changed manifests of an audit run, computed
/// one time from their base and head text.
#[derive(Debug, Clone, Default)]
pub struct AuditManifestDeltas {
    /// The dependency deltas of each readable changed manifest, keyed by the
    /// root-relative manifest path, sorted by that path.
    manifests: Vec<(String, ManifestDependencyDeltas)>,
    /// `<manifest>::<name>` keys of the workspace packages whose manifest did
    /// not exist at base.
    workspace_packages_added: Vec<String>,
}

/// The inputs of [`AuditManifestDeltas::read`].
pub struct ManifestReadInput<'a> {
    /// Head analysis root.
    pub root: &'a Path,
    /// The base ref of the run.
    pub base_ref: &'a str,
    /// The changed files of the run, absolute.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// The renames of the run.
    pub renames: &'a [RenamedFile],
    /// The opt-in shared diff of the run. Its rename records also mark a
    /// manifest as moved.
    pub shared_diff: Option<&'a fallow_output::DiffIndex>,
}

impl AuditManifestDeltas {
    /// Read every changed `package.json` at head and at the merge base of
    /// `base_ref` and `HEAD`, so a base branch that moved on does not read as
    /// a change of this branch. During a merge that has no commit yet, the
    /// work that it brings in from `base_ref` is no change of this branch
    /// either.
    ///
    /// A manifest that the renames or the shared diff report as moved from
    /// another manifest reads its base at the pre-rename path, so a moved
    /// package is not new. Git also pairs a new manifest with any file of
    /// similar text, such as a template JSON. Only a manifest source keeps the
    /// package old.
    ///
    /// `workspace_patterns` gives the `workspaces.patterns` of the config.
    /// `workspace_scope` gives the workspace selection of the run; a manifest
    /// outside it is not read.
    ///
    /// Best effort: an unreadable head manifest is skipped, and a base-reader
    /// error stops the scan. Spawns no process and discovers no workspace when
    /// no manifest changed.
    #[must_use]
    pub fn read(
        input: &ManifestReadInput<'_>,
        workspace_patterns: impl FnOnce() -> Vec<String>,
        ignore_workspaces: impl FnOnce() -> fallow_config::IgnoreWorkspacesMatcher,
        workspace_scope: impl FnOnce(
            &[WorkspaceInfo],
            &fallow_config::IgnoreWorkspacesMatcher,
        ) -> Option<WorkspaceScope>,
    ) -> Self {
        let root = input.root;
        let mut manifests: Vec<(String, &PathBuf)> = input
            .changed_files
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
        let ignore_workspaces = ignore_workspaces();
        let workspaces = crate::discover::discover_workspace_packages_with_ignores(
            root,
            &workspace_patterns(),
            &ignore_workspaces,
        );
        if !ignore_workspaces.is_empty() {
            manifests.retain(|(_, abs)| !ignore_workspaces.is_ignored_path(root, abs));
        }
        if let Some(scope) = workspace_scope(&workspaces, &ignore_workspaces) {
            manifests.retain(|(_, abs)| scope.contains(abs));
        }
        if manifests.is_empty() {
            return Self::default();
        }
        manifests.sort();
        let Ok(git_root) = crate::changed_files::resolve_git_toplevel(root) else {
            return Self::default();
        };
        let Some(mut reader) = BaseFileReader::spawn(root) else {
            return Self::default();
        };
        let base_commit = crate::resolved_audit_base::compare_commit(root, input.base_ref)
            .unwrap_or_else(|| input.base_ref.to_owned());

        let mut pairs = Vec::with_capacity(manifests.len());
        for (manifest, abs) in manifests {
            let ManifestText::Text(head) = read_manifest_text(root, abs) else {
                continue;
            };
            let base_path = BasePath {
                git_root: &git_root,
                abs,
                old: moved_from(input, &manifest, abs),
            };
            let base = match read_base(&mut reader, &base_commit, &base_path) {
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
        let lookup = WorkspaceLookup::new(&workspaces, root);
        let workspace_packages_added =
            workspace_package_deltas_from_manifests(&pairs, Some(&lookup));
        let manifests = pairs
            .into_iter()
            .map(|pair| {
                let deltas = manifest_dependency_deltas_with_workspaces(
                    pair.base.as_deref().unwrap_or(""),
                    &pair.head,
                    lookup.names_for(&pair.manifest),
                );
                (pair.manifest, deltas)
            })
            .collect();
        Self {
            manifests,
            workspace_packages_added,
        }
    }

    /// The dependency anchors of the changed manifests. Importer counts come
    /// from `package_importers`; without it every count is zero.
    #[must_use]
    pub fn dependency_anchors(
        &self,
        package_importers: Option<&FxHashMap<String, PackageImporters>>,
    ) -> Vec<DependencyAnchor> {
        let mut anchors = Vec::new();
        for (manifest, deltas) in &self.manifests {
            push_manifest_anchors(&mut anchors, manifest, deltas, package_importers);
        }
        anchors
    }

    /// `<manifest>::<name>` keys of the workspace packages whose manifest did
    /// not exist at base.
    #[must_use]
    pub fn workspace_packages_added(&self) -> Vec<String> {
        self.workspace_packages_added.clone()
    }

    /// The advisory workspace changes of the run.
    #[must_use]
    pub fn workspace_changes(&self) -> fallow_output::WorkspaceChangesReport {
        let mut workspace_dependency_added: Vec<String> = self
            .manifests
            .iter()
            .flat_map(|(manifest, deltas)| {
                deltas
                    .workspace_added
                    .iter()
                    .map(move |change| format!("{manifest}::{}", change.name))
            })
            .collect();
        workspace_dependency_added.sort();
        workspace_dependency_added.dedup();
        fallow_output::WorkspaceChangesReport {
            workspace_package_added: self.workspace_packages_added.clone(),
            workspace_dependency_added,
        }
    }
}

/// The result of a read of a manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ManifestText {
    Text(String),
    /// The manifest does not exist.
    Missing,
    /// The manifest exists, but its content is not known.
    Refused,
}

/// Read the manifest at `abs`. A manifest that resolves outside `root` (a
/// symlink), is not a regular file, is too large or is not UTF-8 is
/// [`ManifestText::Refused`] and gives a warning, because its dependencies
/// are not compared.
fn read_manifest_text(root: &Path, abs: &Path) -> ManifestText {
    match fallow_io::read_guard::read_to_string_inside(
        root,
        abs,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(text) => ManifestText::Text(text),
        Err(refusal) if refusal.is_not_found() => ManifestText::Missing,
        Err(refusal) => {
            tracing::warn!("{refusal}. Its dependency changes are not compared.");
            ManifestText::Refused
        }
    }
}

/// Where the base text of one changed manifest lives.
struct BasePath<'a> {
    git_root: &'a Path,
    /// The head path.
    abs: &'a Path,
    /// The pre-rename path of a manifest that moved from another manifest.
    old: Option<PathBuf>,
}

/// The pre-rename path of the manifest at `abs`. The opt-in shared diff is
/// the diff of the run, so it decides for a manifest that it touches.
/// Otherwise the renames of the run decide. Only a manifest source counts.
fn moved_from(input: &ManifestReadInput<'_>, manifest: &str, abs: &Path) -> Option<PathBuf> {
    let shared = input
        .shared_diff
        .filter(|diff| diff.touches_file(&diff.key_for_root_relative(manifest)));
    let old = match shared {
        Some(diff) => diff
            .old_path_for(&diff.key_for_root_relative(manifest))
            .and_then(|old| diff_key_path(input.root, diff, old)),
        None => input
            .renames
            .iter()
            .find(|rename| rename.to == abs)
            .map(|rename| rename.from.clone()),
    };
    old.filter(|old| is_manifest_path(&old.to_string_lossy().replace('\\', "/")))
}

/// The absolute path of a key of `diff`. The keys are relative to the diff
/// base, which is the analysis root without the root offset. A pre-rename
/// path can lie outside the analysis root.
fn diff_key_path(root: &Path, diff: &fallow_output::DiffIndex, key: &str) -> Option<PathBuf> {
    if let Some(base) = diff.base() {
        return Some(base.join(key));
    }
    let mut base = root.to_path_buf();
    for _ in diff
        .root_offset()
        .split('/')
        .filter(|part| !part.is_empty())
    {
        if !base.pop() {
            return None;
        }
    }
    Some(base.join(key))
}

/// The base text of a changed manifest: at its pre-rename path when it moved,
/// else at its head path. A package that moves onto the path of a retired
/// package keeps the manifest it moved from.
fn read_base(reader: &mut BaseFileReader, base_commit: &str, path: &BasePath<'_>) -> BaseRead {
    let mut read = |abs: &Path| match abs.strip_prefix(path.git_root) {
        Ok(relative) => reader.read(base_commit, relative),
        Err(_) => BaseRead::Missing,
    };
    if let Some(old) = path.old.as_deref() {
        match read(old) {
            BaseRead::Missing => {}
            found => return found,
        }
    }
    read(path.abs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_manifest_inside_root_is_read() {
        let root = tempfile::tempdir().expect("temp dir");
        let manifest = root.path().join("package.json");
        std::fs::write(&manifest, "{}").expect("write manifest");
        assert_eq!(
            read_manifest_text(root.path(), &manifest),
            ManifestText::Text("{}".to_owned())
        );
    }

    #[test]
    fn a_shared_diff_move_from_outside_a_nested_root_keeps_its_source() {
        let diff = fallow_output::DiffIndex::from_unified_diff(
            "diff --git a/outside/package.json b/nested/packages/web/package.json
similarity index 100%
rename from outside/package.json
rename to nested/packages/web/package.json
",
        )
        .with_root_offset("nested");
        let repo = Path::new("/repo");
        let root = repo.join("nested");
        let changed = FxHashSet::default();
        let input = ManifestReadInput {
            root: &root,
            base_ref: "main",
            changed_files: &changed,
            renames: &[],
            shared_diff: Some(&diff),
        };
        assert_eq!(
            moved_from(
                &input,
                "packages/web/package.json",
                &root.join("packages/web/package.json")
            ),
            Some(repo.join("outside/package.json"))
        );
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
        assert_eq!(
            read_manifest_text(root.path(), &manifest),
            ManifestText::Refused
        );
        std::fs::remove_file(&manifest).expect("remove symlink");
        assert_eq!(
            read_manifest_text(root.path(), &manifest),
            ManifestText::Missing
        );
    }

    #[test]
    fn ignored_workspace_manifest_is_excluded_and_dep_on_ignored_workspace_is_external() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root_buf = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let root = root_buf.as_path();
        let git = |args: &[&str]| {
            let status = crate::changed_files::git_command_in(root)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .expect("git");
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("apps/web")).expect("create apps/web");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"root","private":true,"workspaces":["apps/*","services/*"]}"#,
        )
        .expect("write root package.json");
        std::fs::write(
            root.join("apps/web/package.json"),
            r#"{"name":"@app/web","dependencies":{}}"#,
        )
        .expect("write web package.json");
        git(&["add", "."]);
        git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "base"]);

        // Add ignored services/api and add a semver dependency on it from apps/web.
        std::fs::create_dir_all(root.join("services/api")).expect("create services/api");
        std::fs::write(
            root.join("services/api/package.json"),
            r#"{"name":"@app/api","dependencies":{"lodash":"^4.17.21"}}"#,
        )
        .expect("write api package.json");
        std::fs::write(
            root.join("apps/web/package.json"),
            r#"{"name":"@app/web","dependencies":{"@app/api":"^1.0.0"}}"#,
        )
        .expect("update web package.json");

        let mut changed = FxHashSet::default();
        changed.insert(root.join("services/api/package.json"));
        changed.insert(root.join("apps/web/package.json"));
        let input = ManifestReadInput {
            root,
            base_ref: "main",
            changed_files: &changed,
            renames: &[],
            shared_diff: None,
        };
        let matcher = fallow_config::IgnoreWorkspacesMatcher::compile(&["services/*".to_owned()]);
        let deltas = AuditManifestDeltas::read(&input, Vec::new, || matcher.clone(), |_, _| None);
        assert!(
            deltas.workspace_packages_added().is_empty(),
            "new ignored workspace must not appear in workspace_packages_added: {:?}",
            deltas.workspace_packages_added()
        );
        let anchors = deltas.dependency_anchors(None);
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].manifest, "apps/web/package.json");
        assert_eq!(
            anchors[0].kind,
            crate::programmatic::decision_surface::DependencyChangeKind::Added,
            "semver dependency on ignored workspace must classify as external Added, matching diff_risk"
        );
        assert_eq!(anchors[0].entries.len(), 1);
        assert_eq!(anchors[0].entries[0].name, "@app/api");
    }
}
