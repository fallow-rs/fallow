//! The evidence of a base pass under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, UsedClassMemberRule};
use fallow_types::results::AnalysisResults;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::audit_keys::{
    clone_compared_findings, collection_keys, dead_code_keys, escape_key_part,
};
use crate::changed_files::retain_findings_in_files;
use crate::module_graph::relative_key_path;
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

/// The evidence of a base side under the config of the base commit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnConfigKeys {
    /// The keys of the findings that are old under that config, with the
    /// report options of the head run.
    pub findings: FxHashSet<String>,
    /// The keys of the unused files and the unused exports that a report option,
    /// a suppression comment or an `@expected-unused` tag hides. The analysis
    /// skips the declarations in such code, so they show that a type or a member
    /// is old.
    pub hidden_unused_code: FxHashSet<String>,
}

impl OwnConfigKeys {
    pub(super) fn remap(&mut self, remap: impl Fn(&FxHashSet<String>) -> FxHashSet<String>) {
        self.findings = remap(&self.findings);
        self.hidden_unused_code = remap(&self.hidden_unused_code);
    }

    /// Whether `key` is a type or a member in code that the base config leaves
    /// unused: an unused file, or for a member an unused parent export.
    pub(super) fn has_unused_owner(&self, key: &str) -> bool {
        let mut parts = key.split(':');
        let rule = parts.next().unwrap_or_default();
        let is_member = matches!(
            rule,
            "unused-enum-member"
                | "unused-class-member"
                | "unused-protected-class-member"
                | "unused-namespace-member"
                | "unused-store-member"
        );
        if !is_member && rule != "unused-type" {
            return false;
        }
        let (Some(path), Some(name)) = (parts.next(), parts.next()) else {
            return false;
        };
        let is_unused =
            |key: String| self.findings.contains(&key) || self.hidden_unused_code.contains(&key);
        is_unused(format!("unused-file:{path}"))
            || (is_member && is_unused(format!("unused-export:{path}:{name}")))
    }
}

/// The base passes that [`crate::resolved_run::resolve_base_own_config_run`]
/// gives.
pub struct OwnConfigPasses<'a> {
    /// The results of the pass with the report options of the head run.
    pub findings: &'a AnalysisResults,
    /// The results of the pass that reports all unused files and exports.
    pub unused_code: &'a AnalysisResults,
    /// The config of the passes.
    pub config: &'a ResolvedConfig,
    /// The `usedClassMembers` rules of the config of the base commit.
    pub used_class_members: &'a [UsedClassMemberRule],
}

/// The keys for [`super::AuditKeySnapshot::own_config_unused_code`].
///
/// `candidates` holds the results of the base pass under the head config. The
/// findings are those of the first pass of `own` and these candidates:
///
/// - a finding in a file that the base config ignores (`ignorePatterns`,
///   `ignoreWorkspaces`, and `production.ignore` in production mode), or that
///   it leaves unused, also when a suppression comment hides the unused file.
///   A stale suppression in a file that only such a comment hides is not old;
/// - a member of an export that the base config leaves unused, also when a
///   suppression comment or an `@expected-unused` tag hides the export;
/// - a class member with a name that a removed `usedClassMembers` rule without
///   `extends` and `implements` covers.
///
/// The base config cannot prove that such code was in use, so a config change
/// that only shows old unused code does not make it introduced.
#[must_use]
pub fn own_config_unused_code_keys(
    own: &OwnConfigPasses<'_>,
    candidates: &AnalysisResults,
    head_used_class_members: &[UsedClassMemberRule],
    root: &Path,
) -> OwnConfigKeys {
    let config = own.config;
    if !config.ignore_workspaces.is_empty() && !config.ignore_workspaces.is_bound_for(&config.root)
    {
        let _ = fallow_config::refresh_ignore_workspaces_snapshot(config);
    }
    let reported_unused_files: FxHashSet<&Path> = own
        .unused_code
        .unused_files
        .iter()
        .map(|finding| relative(&finding.file.path, root))
        .collect();
    let suppressed_unused_files: FxHashSet<&Path> = own
        .unused_code
        .cascade
        .suppressed_unused_files
        .iter()
        .map(|path| relative(path, root))
        .collect();
    let production_ignores = production_ignores(config);
    let is_config_ignored = |path: &Path| {
        config.is_path_ignored(path)
            || production_ignores
                .as_ref()
                .is_some_and(|globs| globs.is_match(path))
    };
    let mut unknown = clone_compared_findings(candidates);
    retain_findings_in_files(&mut unknown, root, |path| {
        let path = relative(path, root);
        reported_unused_files.contains(path)
            || suppressed_unused_files.contains(path)
            || is_config_ignored(path)
    });
    // A suppression comment on an unreachable file is active on base and only
    // becomes stale once the file is reachable; keep those stale findings out
    // of `unknown` so newly stale suppressions still report as introduced.
    unknown.stale_suppressions.retain(|finding| {
        let path = relative(&finding.path, root);
        reported_unused_files.contains(path)
            || is_config_ignored(path)
            || !suppressed_unused_files.contains(path)
    });
    let mut findings = dead_code_keys(own.findings, root);
    findings.extend(dead_code_keys(&unknown, root));
    let unused_parents: FxHashSet<(&Path, &str)> = own
        .unused_code
        .unused_exports
        .iter()
        .map(|finding| {
            (
                relative(&finding.export.path, root),
                finding.export.export_name.as_str(),
            )
        })
        .chain(
            own.unused_code
                .cascade
                .suppressed_unused_exports
                .iter()
                .map(|(path, name)| (relative(path, root), name.as_str())),
        )
        .collect();
    let exempt = crate::core_backend::removed_member_exemptions(
        own.used_class_members,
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
    findings.extend(dead_code_keys(&members, root));
    let hidden_unused_code = hidden_unused_code_keys(own.unused_code, &findings, root);
    OwnConfigKeys {
        findings,
        hidden_unused_code,
    }
}

fn hidden_unused_code_keys(
    unused_code: &AnalysisResults,
    findings: &FxHashSet<String>,
    root: &Path,
) -> FxHashSet<String> {
    collection_keys(&unused_code.unused_files, root)
        .into_iter()
        .chain(
            unused_code
                .cascade
                .suppressed_unused_files
                .iter()
                .map(|path| {
                    format!(
                        "unused-file:{}",
                        escape_key_part(&relative_key_path(path, root))
                    )
                }),
        )
        .chain(collection_keys(&unused_code.unused_exports, root))
        .chain(
            unused_code
                .cascade
                .suppressed_unused_exports
                .iter()
                .map(|(path, name)| {
                    format!(
                        "unused-export:{}:{}",
                        escape_key_part(&relative_key_path(path, root)),
                        escape_key_part(name)
                    )
                }),
        )
        .filter(|key| !findings.contains(key))
        .collect()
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
            &OwnConfigPasses {
                findings: &AnalysisResults::default(),
                unused_code: &AnalysisResults::default(),
                config: &own_config,
                used_class_members: &[],
            },
            &candidates,
            &[],
            root,
        );
        assert_eq!(
            keys.findings.len(),
            1,
            "file excluded by base ignoreWorkspaces must stay in own-config keys"
        );
    }

    #[test]
    fn own_config_escapes_suppressed_owner_keys() {
        let root = Path::new("/repo");
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let mut unused_code = AnalysisResults::default();
        unused_code
            .cascade
            .suppressed_unused_files
            .push(root.join("src/100%.ts"));
        unused_code
            .cascade
            .suppressed_unused_exports
            .push((root.join("src/a:b.ts"), "Color".to_owned()));

        let keys = own_config_unused_code_keys(
            &OwnConfigPasses {
                findings: &AnalysisResults::default(),
                unused_code: &unused_code,
                config: &config,
                used_class_members: &[],
            },
            &AnalysisResults::default(),
            &[],
            root,
        );
        assert!(
            keys.hidden_unused_code
                .contains("unused-file:src/100%25.ts")
        );
        assert!(
            keys.hidden_unused_code
                .contains("unused-export:src/a%3Ab.ts:Color")
        );
        assert!(keys.has_unused_owner("unused-type:src/100%25.ts:Extra"));
        assert!(keys.has_unused_owner("unused-enum-member:src/a%3Ab.ts:Color:Blue"));
        assert!(!keys.has_unused_owner("unused-enum-member:src/other.ts:Color:Blue"));
    }
}
