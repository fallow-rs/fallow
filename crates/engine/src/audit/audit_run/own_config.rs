//! The evidence of a base pass under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, UsedClassMemberRule};
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::audit_keys::{clone_compared_findings, dead_code_keys};
use crate::changed_files::retain_findings_in_files;
use crate::resolved_run::{ResolvedRun, canonical_place, path_in_base};

/// Whether the base commit has another config than the head run `head`.
///
/// `own` is the run that the config of the base commit gives. The function
/// compares the place and the text of the config file, of each local file that
/// it extends, and of each file that a code config reads. The place counts,
/// because the globs of a config are relative to its folder. Thus the function
/// also finds a config file that the change deleted or moved, and one above
/// the analysis root.
///
/// A file that the base does not have and that git ignores is not a part of the
/// change, so it does not count. When the config file itself is such a file,
/// the base commit gives no evidence.
#[must_use]
pub fn change_touches_config(head: &ResolvedRun, own: &ResolvedRun, base_root: &Path) -> bool {
    let head_root = head.root().value().as_path();
    let ignored = |path: &Path| {
        path_in_base(path, head_root, base_root).is_some_and(|copy| !copy.exists())
            && is_git_ignored(head_root, path)
    };
    if head.config_file().value().as_deref().is_some_and(ignored) {
        return false;
    }
    let mut own_files: FxHashMap<PathBuf, Option<Vec<u8>>> = own
        .local_config_files()
        .map(|path| (canonical_place(path), std::fs::read(path).ok()))
        .collect();
    let mut seen = FxHashSet::default();
    for path in head.local_config_files() {
        let place = canonical_place(path);
        if !seen.insert(place.clone()) {
            continue;
        }
        let text = std::fs::read(path).ok();
        // A shared file outside the checkout has the same path on both sides.
        let own_text = own_files.remove(&place).or_else(|| {
            let copy = path_in_base(path, head_root, base_root)?;
            own_files.remove(&canonical_place(&copy))
        });
        if own_text != Some(text) && !ignored(path) {
            return true;
        }
    }
    own_files.values().any(Option::is_some)
}

fn is_git_ignored(root: &Path, path: &Path) -> bool {
    crate::changed_files::git_command_in(root)
        .args(["check-ignore", "--quiet", "--"])
        .arg(canonical_place(path))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// The keys for [`super::AuditKeySnapshot::own_config_unused_code`].
///
/// `own` holds the results of the base pass that
/// [`crate::resolved_run::resolve_base_own_config_run`] gives, and
/// `own_config` is its config. `candidates` holds the results of the base pass
/// under the head config. The set has each finding of `own`. It also has these
/// candidates:
///
/// - a finding in a file that `own_config` ignores (`ignorePatterns`,
///   `ignoreWorkspaces`, and `production.ignore` in production mode), or that `own` reports as an unused file;
/// - a member of an export that `own` reports as unused;
/// - a class member with a name that a removed `usedClassMembers` rule without
///   `extends` and `implements` covers.
///
/// The base config cannot prove that such code was in use, so a config change
/// that only shows old unused code does not make it introduced.
#[must_use]
pub fn own_config_unused_code_keys(
    own: &AnalysisResults,
    own_config: &ResolvedConfig,
    candidates: &AnalysisResults,
    base_used_class_members: &[UsedClassMemberRule],
    head_used_class_members: &[UsedClassMemberRule],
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
    let production_ignores = production_ignores(own_config);
    let mut unknown = clone_compared_findings(candidates);
    retain_findings_in_files(&mut unknown, root, |path| {
        let path = relative(path, root);
        unused_files.contains(path)
            || own_config.is_path_ignored(path)
            || production_ignores
                .as_ref()
                .is_some_and(|globs| globs.is_match(path))
    });
    let mut keys = dead_code_keys(own, root);
    keys.extend(dead_code_keys(&unknown, root));
    let unused_parents: FxHashSet<(&Path, &str)> = own
        .unused_exports
        .iter()
        .map(|finding| {
            (
                relative(&finding.export.path, root),
                finding.export.export_name.as_str(),
            )
        })
        .collect();
    let exempt = crate::core_backend::removed_member_exemptions(
        base_used_class_members,
        head_used_class_members,
    );
    let mut members = AnalysisResults::default();
    macro_rules! add_unproven_members {
        ($($field:ident: $is_class:expr),+) => {$(
            members.$field.extend(
                candidates
                    .$field
                    .iter()
                    .filter(|finding| {
                        let member = &finding.member;
                        unused_parents
                            .contains(&(relative(&member.path, root), member.parent_name.as_str()))
                            || ($is_class && exempt(&member.member_name))
                    })
                    .cloned(),
            );
        )+};
    }
    add_unproven_members!(
        unused_enum_members: false,
        unused_class_members: true,
        unused_protected_class_members: true,
        unused_namespace_members: false,
        unused_store_members: false
    );
    keys.extend(dead_code_keys(&members, root));
    keys
}

/// The `production.ignore` globs of a run in production mode. The built-in
/// production patterns are the same on both sides, so they hide no candidate.
fn production_ignores(config: &ResolvedConfig) -> Option<globset::GlobSet> {
    if !config.production() {
        return None;
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in &config.production_ignore {
        if let Ok(glob) = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
        {
            builder.add(glob);
        }
    }
    builder.build().ok()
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
            &[],
            &[],
            root,
        );
        assert_eq!(
            keys.len(),
            1,
            "file excluded by base ignoreWorkspaces must stay in own-config keys"
        );
    }
}
