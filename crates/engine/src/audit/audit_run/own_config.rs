//! The evidence of a base pass under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, RulesConfig, Severity};
use fallow_types::identity::IdentifiedFinding;
use fallow_types::results::{AnalysisResults, UnusedDependency, UnusedExport};
use rustc_hash::FxHashSet;

use crate::audit::audit_keys::collection_keys;

/// The path of the config file `config_path`, relative to `root`.
///
/// The function canonicalizes both paths. Thus a relative `-c` path, or a
/// path through a symlink such as the macOS `/tmp`, also resolves. `None` when
/// the config file does not exist or is not below `root`.
#[must_use]
pub fn config_path_under_root(config_path: &Path, root: &Path) -> Option<PathBuf> {
    let config_path = dunce::canonicalize(config_path).ok()?;
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    config_path.strip_prefix(&root).ok().map(Path::to_path_buf)
}

/// The keys for [`super::AuditKeySnapshot::own_config_unused_code`].
///
/// `own` holds the results of the base pass under the config of the base
/// commit, and `own_config` is that config. `candidates` holds the results of
/// the base pass under `head_config`. The set has the unused code that `own`
/// reports, for each kind of [`unused_code_keys`]. It also has each candidate
/// that `own_config` keeps out of its report (an `ignorePatterns`,
/// `ignoreFindings`, `ignoreExports` or `ignoreDependencies` entry, a rule
/// that is off, or a stricter option of the head config), and each candidate
/// in a file that `own` reports as an unused file. The base config cannot
/// prove that such code was in use, so a config change that only shows old
/// unused code does not make it introduced.
#[must_use]
pub fn own_config_unused_code_keys(
    own: &AnalysisResults,
    own_config: &ResolvedConfig,
    candidates: &AnalysisResults,
    head_config: &ResolvedConfig,
    root: &Path,
) -> FxHashSet<String> {
    if !own_config.ignore_workspaces.is_empty()
        && !own_config.ignore_workspaces.is_bound_for(&own_config.root)
    {
        let _ = fallow_config::refresh_ignore_workspaces_snapshot(own_config);
    }
    let mut keys: FxHashSet<String> = unused_code_keys(own, root).collect();
    let base = OwnConfig {
        config: own_config,
        head: head_config,
        root,
        unused_files: own
            .unused_files
            .iter()
            .map(|finding| relative(&finding.file.path, root))
            .collect(),
    };
    base.add_hidden(&mut keys, &candidates.unused_files, |finding| {
        base.hides(&finding.file.path, |rules| rules.unused_files)
    });
    base.add_hidden(&mut keys, &candidates.unused_exports, |finding| {
        base.hides_export(&finding.export, |rules| rules.unused_exports)
    });
    base.add_hidden(&mut keys, &candidates.unused_types, |finding| {
        base.hides_export(&finding.export, |rules| rules.unused_types)
    });
    base.add_hidden(&mut keys, &candidates.unused_enum_members, |finding| {
        base.hides_symbol(&finding.member.path, |rules| rules.unused_enum_members)
    });
    base.add_hidden(&mut keys, &candidates.unused_namespace_members, |finding| {
        base.hides_symbol(&finding.member.path, |rules| rules.unused_namespace_members)
    });
    base.add_hidden(&mut keys, &candidates.unused_store_members, |finding| {
        base.hides_symbol(&finding.member.path, |rules| rules.unused_store_members)
    });
    let same_member_options = own_config.used_class_members == head_config.used_class_members
        && own_config.ignore_decorators == head_config.ignore_decorators;
    base.add_hidden(&mut keys, &candidates.unused_class_members, |finding| {
        !same_member_options
            || base.hides_symbol(&finding.member.path, |rules| rules.unused_class_members)
    });
    base.add_hidden(
        &mut keys,
        &candidates.unused_protected_class_members,
        |finding| {
            !same_member_options
                || base.hides_symbol(&finding.member.path, |rules| {
                    rules.unused_protected_class_members
                })
        },
    );
    base.add_hidden(&mut keys, &candidates.unused_dependencies, |finding| {
        base.hides_dependency(&finding.dep, |rules| rules.unused_dependencies)
    });
    base.add_hidden(&mut keys, &candidates.unused_dev_dependencies, |finding| {
        base.hides_dependency(&finding.dep, |rules| rules.unused_dev_dependencies)
    });
    base.add_hidden(
        &mut keys,
        &candidates.unused_optional_dependencies,
        |finding| base.hides_dependency(&finding.dep, |rules| rules.unused_optional_dependencies),
    );
    keys
}

/// The keys of the findings that a config change can introduce, because the
/// config decides which files are entry points: unused files, exports, types,
/// members and dependencies.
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
    ]
    .into_iter()
    .flatten()
}

/// The config of the base commit, as a filter of the candidates.
struct OwnConfig<'a> {
    config: &'a ResolvedConfig,
    head: &'a ResolvedConfig,
    root: &'a Path,
    /// The files that the base pass under this config reports as unused.
    unused_files: FxHashSet<&'a Path>,
}

impl OwnConfig<'_> {
    /// Add the key of each candidate that `hides` accepts.
    fn add_hidden<T: IdentifiedFinding>(
        &self,
        keys: &mut FxHashSet<String>,
        candidates: &[T],
        hides: impl Fn(&T) -> bool,
    ) {
        keys.extend(
            candidates
                .iter()
                .zip(collection_keys(candidates, self.root))
                .filter(|(finding, _)| hides(finding))
                .map(|(_, key)| key),
        );
    }

    /// Whether the config keeps the findings of `rule` in the file at `path`
    /// out of its report.
    fn hides(&self, path: &Path, rule: impl Fn(&RulesConfig) -> Severity) -> bool {
        let relative = relative(path, self.root);
        self.config.is_path_ignored(relative)
            || self
                .config
                .ignore_findings
                .is_ignored_path(&self.config.root, relative)
            || rule(&self.config.resolve_rules_for_path(relative)) == Severity::Off
    }

    /// Whether the config cannot tell that a symbol of the file at `path` was
    /// in use. Without `includeEntryExports`, it reports no entry export.
    fn hides_symbol(&self, path: &Path, rule: impl Fn(&RulesConfig) -> Severity) -> bool {
        self.unused_files.contains(relative(path, self.root))
            || self.hides(path, rule)
            || (self.head.include_entry_exports_for(path)
                && !self.config.include_entry_exports_for(path))
    }

    fn hides_export(&self, export: &UnusedExport, rule: impl Fn(&RulesConfig) -> Severity) -> bool {
        let used_in_file = |config: &ResolvedConfig| {
            config
                .ignore_exports_used_in_file
                .suppresses(export.is_type_only)
        };
        if self.hides_symbol(&export.path, rule)
            || (used_in_file(self.config) && !used_in_file(self.head))
        {
            return true;
        }
        let file = relative(&export.path, self.root).to_string_lossy();
        self.config.compiled_ignore_exports.iter().any(|ignore| {
            ignore.matcher.is_match(file.as_ref())
                && ignore
                    .exports
                    .iter()
                    .any(|name| name == "*" || *name == export.export_name)
        })
    }

    fn hides_dependency(
        &self,
        dependency: &UnusedDependency,
        rule: impl Fn(&RulesConfig) -> Severity,
    ) -> bool {
        self.hides(&dependency.path, rule)
            || self
                .config
                .suppresses_dependency_at(&dependency.path, &dependency.package_name)
    }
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
            &own_config,
            root,
        );
        assert_eq!(
            keys.len(),
            1,
            "file excluded by base ignoreWorkspaces must stay in own-config keys"
        );
    }
}
