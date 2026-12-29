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

/// Whether the change touched a config file of the head run `head`: the config
/// file, a local file that it extends, or a file that a code config reads.
/// `focus` holds the changed files, spelled under `base_root`.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn change_touches_config(
    head: &ResolvedRun,
    head_root: &Path,
    base_root: &Path,
    focus: &FxHashSet<PathBuf>,
) -> bool {
    head.local_config_files().any(|path| {
        config_path_under_root(path, head_root)
            .is_some_and(|relative| focus.contains(&base_root.join(relative)))
    })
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
/// unused file, and each candidate that `own` reports as unused under another
/// kind, for example an unused dependency that only a test uses now. The base config cannot prove that such code was in use, so a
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
    let mut test_only = clone_compared_findings(candidates);
    keep_unused_under_other_kind(&mut test_only, own);
    unused_code_keys(own, root)
        .chain(unused_code_keys(&unknown, root))
        .chain(unused_code_keys(&test_only, root))
        .collect()
}

/// Keep the exports and dependencies of `candidates` that only tests or types
/// use, when `own` reports the same export or package as unused.
fn keep_unused_under_other_kind(candidates: &mut AnalysisResults, own: &AnalysisResults) {
    let exports: FxHashSet<(&Path, &str)> = own
        .unused_exports
        .iter()
        .map(|finding| &finding.export)
        .chain(own.unused_types.iter().map(|finding| &finding.export))
        .map(|export| (export.path.as_path(), export.export_name.as_str()))
        .collect();
    let dependencies: FxHashSet<(&Path, &str)> = own
        .unused_dependencies
        .iter()
        .map(|finding| &finding.dep)
        .chain(
            own.unused_dev_dependencies
                .iter()
                .map(|finding| &finding.dep),
        )
        .chain(
            own.unused_optional_dependencies
                .iter()
                .map(|finding| &finding.dep),
        )
        .map(|dep| (dep.path.as_path(), dep.package_name.as_str()))
        .chain(own.type_only_dependencies.iter().map(|finding| {
            (
                finding.dep.path.as_path(),
                finding.dep.package_name.as_str(),
            )
        }))
        .chain(own.test_only_dependencies.iter().map(|finding| {
            (
                finding.dep.path.as_path(),
                finding.dep.package_name.as_str(),
            )
        }))
        .collect();
    *candidates = AnalysisResults {
        test_only_exports: std::mem::take(&mut candidates.test_only_exports),
        test_only_dependencies: std::mem::take(&mut candidates.test_only_dependencies),
        type_only_dependencies: std::mem::take(&mut candidates.type_only_dependencies),
        ..AnalysisResults::default()
    };
    candidates.test_only_exports.retain(|finding| {
        let export = &finding.export;
        exports.contains(&(export.path.as_path(), export.export_name.as_str()))
    });
    candidates.test_only_dependencies.retain(|finding| {
        dependencies.contains(&(
            finding.dep.path.as_path(),
            finding.dep.package_name.as_str(),
        ))
    });
    candidates.type_only_dependencies.retain(|finding| {
        dependencies.contains(&(
            finding.dep.path.as_path(),
            finding.dep.package_name.as_str(),
        ))
    });
}

/// The keys of the findings that a config change can introduce, because the
/// config decides which files are entry points: unused files, exports, types,
/// members and dependencies, and those that only tests or types use.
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
