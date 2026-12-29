//! The evidence of a base pass under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::ResolvedConfig;
use fallow_types::results::AnalysisResults;
use rustc_hash::FxHashSet;

use crate::audit::audit_keys::{clone_compared_findings, collection_keys};
use crate::changed_files::retain_findings_in_files;
use crate::resolved_run::ResolvedRun;

/// The path of the config file `config_path`, relative to `root`.
///
/// The function canonicalizes both paths. Thus a relative `-c` path, or a
/// path through a symlink such as the macOS `/tmp`, also resolves. `None` when
/// the config file does not exist or is not below `root`.
#[must_use]
fn config_path_under_root(config_path: &Path, root: &Path) -> Option<PathBuf> {
    let config_path = dunce::canonicalize(config_path).ok()?;
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    config_path.strip_prefix(&root).ok().map(Path::to_path_buf)
}

/// Whether the base commit has another config than the head run `head`.
///
/// `own` is the run that the config of the base commit gives. The function
/// compares the text of the config file, of each local file that it extends,
/// and of each file that a code config reads. Thus it also finds a config
/// file that the change deleted or renamed, and one above the analysis root.
///
/// `focus` holds the changed files, spelled under `base_root`. A head config
/// file that the base does not have and that is not in `focus` is untracked,
/// for example in `.gitignore`. Then the base commit gives no evidence.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn change_touches_config(
    head: &ResolvedRun,
    own: &ResolvedRun,
    base_root: &Path,
    focus: Option<&FxHashSet<PathBuf>>,
) -> bool {
    let untracked = head
        .config_file()
        .value()
        .as_deref()
        .and_then(|path| config_path_under_root(path, head.root().value()))
        .map(|relative| base_root.join(relative))
        .is_some_and(|copy| !copy.exists() && !focus.is_some_and(|focus| focus.contains(&copy)));
    let text = |run: &ResolvedRun| -> Vec<Option<Vec<u8>>> {
        run.local_config_files()
            .map(|path| std::fs::read(path).ok())
            .collect()
    };
    !untracked && text(head) != text(own)
}

/// The keys for [`super::AuditKeySnapshot::own_config_unused_code`].
///
/// `own` holds the results of the base pass under the config of the base
/// commit, as [`crate::resolved_run::BaseConfig::BaseUsage`] gives it, and
/// `own_config` is that config. `candidates` holds the results of the base
/// pass under the head config. The set has the unused code that `own`
/// reports, for each kind of [`unused_code_keys`]. It also has each candidate
/// in a file that `own_config` ignores (`ignorePatterns`,
/// `ignoreWorkspaces`), and each candidate in a file that `own` reports as an
/// unused file. The base config cannot prove that such code was in use, so a
/// config change that only shows old unused code does not make it introduced.
#[must_use]
pub fn own_config_unused_code_keys(
    own: &AnalysisResults,
    own_config: &ResolvedConfig,
    candidates: &AnalysisResults,
    root: &Path,
) -> FxHashSet<String> {
    if !own_config.ignore_workspaces.is_empty()
        && !own_config.ignore_workspaces.is_bound_for(&own_config.root)
    {
        let _ = fallow_config::refresh_ignore_workspaces_snapshot(own_config);
    }
    let unused_files: FxHashSet<&Path> = own
        .unused_files
        .iter()
        .map(|finding| relative(&finding.file.path, root))
        .collect();
    let mut unknown = clone_compared_findings(candidates);
    retain_findings_in_files(&mut unknown, root, |path| {
        let path = relative(path, root);
        unused_files.contains(path) || own_config.is_path_ignored(path)
    });
    unused_code_keys(own, root)
        .chain(unused_code_keys(&unknown, root))
        .collect()
}

/// The keys of the findings that a config change can introduce, because the
/// config decides which files are entry points: unused files, exports, types,
/// members, dependencies and package imports, those that only tests or types
/// use, and the suppressions that no longer hide such a finding.
pub(super) fn unused_code_keys(
    results: &AnalysisResults,
    root: &Path,
) -> impl Iterator<Item = String> {
    [
        collection_keys(&results.unused_files, root),
        collection_keys(&results.unused_exports, root),
        collection_keys(&results.unused_types, root),
        collection_keys(&results.unused_enum_members, root),
        collection_keys(&results.unused_namespace_members, root),
        collection_keys(&results.unused_store_members, root),
        collection_keys(&results.unused_class_members, root),
        collection_keys(&results.unused_protected_class_members, root),
        collection_keys(&results.unused_dependencies, root),
        collection_keys(&results.unused_dev_dependencies, root),
        collection_keys(&results.unused_optional_dependencies, root),
        collection_keys(&results.unused_package_imports, root),
        collection_keys(&results.stale_suppressions, root),
        collection_keys(&results.test_only_files, root),
        collection_keys(&results.test_only_exports, root),
        collection_keys(&results.test_only_dependencies, root),
        collection_keys(&results.type_only_dependencies, root),
    ]
    .into_iter()
    .flatten()
}

fn relative<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::output_dead_code::UnusedFileFinding;
    use fallow_types::results::UnusedFile;

    #[test]
    fn own_config_hides_candidates_in_ignored_workspaces() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/legacy/src")).expect("create legacy/src");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
        )
        .expect("write root package.json");
        std::fs::write(
            root.join("packages/legacy/package.json"),
            r#"{"name":"@app/legacy"}"#,
        )
        .expect("write legacy package.json");

        let own_config = fallow_config::FallowConfig {
            ignore_workspaces: vec!["@app/legacy".to_owned()],
            ..Default::default()
        }
        .resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let mut candidates = AnalysisResults::default();
        candidates
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: root.join("packages/legacy/src/old.ts"),
            }));

        let keys = own_config_unused_code_keys(
            &AnalysisResults::default(),
            &own_config,
            &candidates,
            root,
        );
        assert_eq!(
            keys.len(),
            1,
            "file excluded by base ignoreWorkspaces must stay in own-config keys"
        );
    }
}
