//! The evidence of a base pass under the config of the base commit.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::results::AnalysisResults;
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

pub(super) fn unused_code_keys(
    results: &AnalysisResults,
    root: &Path,
) -> impl Iterator<Item = String> {
    collection_keys(&results.unused_files, root)
        .into_iter()
        .chain(collection_keys(&results.unused_exports, root))
        .chain(collection_keys(&results.unused_types, root))
        .chain(collection_keys(&results.unused_enum_members, root))
        .chain(collection_keys(&results.unused_class_members, root))
        .chain(collection_keys(
            &results.unused_protected_class_members,
            root,
        ))
        .chain(collection_keys(&results.unused_namespace_members, root))
        .chain(collection_keys(&results.unused_store_members, root))
}

/// The keys for [`super::AuditKeySnapshot::own_config_unused_code`].
///
/// `own` holds the results of the base pass under the config of the base
/// commit, and `own_config` is that config. `candidates` holds the results of
/// the base pass under the head config. The set has the unused files and
/// unused declarations that `own` reports. It also has each candidate that
/// `own_config` keeps out of its report (an `ignorePatterns`,
/// `ignoreFindings` or `ignoreExports` entry, or an override that turns the
/// rule off), and each candidate export in a file that `own` reports as an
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
    let mut keys: FxHashSet<String> = unused_code_keys(own, root).collect();
    let files = collection_keys(&candidates.unused_files, root);
    for (finding, key) in candidates.unused_files.iter().zip(files) {
        if hides_unused_file(own_config, relative(&finding.file.path, root)) {
            keys.insert(key);
        }
    }
    let unused_files: FxHashSet<&Path> = own
        .unused_files
        .iter()
        .map(|finding| relative(&finding.file.path, root))
        .collect();
    let exports = collection_keys(&candidates.unused_exports, root);
    for (finding, key) in candidates.unused_exports.iter().zip(exports) {
        let export = &finding.export;
        let path = relative(&export.path, root);
        if unused_files.contains(path) || hides_unused_export(own_config, path, &export.export_name)
        {
            keys.insert(key);
        }
    }
    for (finding, key) in candidates
        .unused_types
        .iter()
        .zip(collection_keys(&candidates.unused_types, root))
    {
        let path = relative(&finding.export.path, root);
        if unused_files.contains(path)
            || hides_path(own_config, path)
            || own_config.resolve_rules_for_path(path).unused_types == Severity::Off
            || ignores_export(own_config, path, &finding.export.export_name)
        {
            keys.insert(key);
        }
    }
    let unused_parents: FxHashSet<_> = own
        .unused_exports
        .iter()
        .map(|finding| {
            (
                relative(&finding.export.path, root),
                finding.export.export_name.as_str(),
            )
        })
        .collect();
    let exempt = class_exemptions(own_config);
    macro_rules! keep_hidden_members {
        ($field:ident, $class:expr) => {
            for (finding, key) in candidates
                .$field
                .iter()
                .zip(collection_keys(&candidates.$field, root))
            {
                let member = &finding.member;
                let path = relative(&member.path, root);
                if unused_files.contains(path)
                    || hides_path(own_config, path)
                    || own_config.resolve_rules_for_path(path).$field == Severity::Off
                    || ignores_export(own_config, path, &member.parent_name)
                    || unused_parents.contains(&(path, member.parent_name.as_str()))
                    || ($class && exempt(&member.member_name))
                {
                    keys.insert(key);
                }
            }
        };
    }
    keep_hidden_members!(unused_enum_members, false);
    keep_hidden_members!(unused_class_members, true);
    keep_hidden_members!(unused_protected_class_members, true);
    keep_hidden_members!(unused_namespace_members, false);
    keep_hidden_members!(unused_store_members, false);
    keys
}

// A finding carries no class heritage. Conservatively keep a name that
// may have been exempt under a scoped rule of the base config.
fn class_exemptions(config: &ResolvedConfig) -> impl Fn(&str) -> bool {
    use fallow_config::UsedClassMemberRule;
    let patterns = config
        .used_class_members
        .iter()
        .flat_map(|rule| match rule {
            UsedClassMemberRule::Name(pattern) => std::slice::from_ref(pattern),
            UsedClassMemberRule::Scoped(rule) => rule.members.as_slice(),
        })
        .map(|name| {
            let matcher = if name.contains(['*', '?']) {
                fallow_config::glob_validation::compile_user_specifier_glob(
                    name,
                    "usedClassMembers",
                )
                .ok()
                .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
            } else {
                None
            };
            (name, matcher)
        })
        .collect::<Vec<_>>();
    move |name| {
        patterns.iter().any(|(literal, matcher)| {
            *literal == name || matcher.as_ref().is_some_and(|glob| glob.is_match(name))
        })
    }
}

fn relative<'a>(path: &'a Path, root: &Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

/// Whether `config` keeps every finding in the file at `relative` out of its
/// report.
fn hides_path(config: &ResolvedConfig, relative: &Path) -> bool {
    config.is_path_ignored(relative)
        || config
            .ignore_findings
            .is_ignored_path(&config.root, relative)
}

fn hides_unused_file(config: &ResolvedConfig, relative: &Path) -> bool {
    hides_path(config, relative)
        || config.resolve_rules_for_path(relative).unused_files == Severity::Off
}

fn hides_unused_export(config: &ResolvedConfig, relative: &Path, name: &str) -> bool {
    if hides_path(config, relative)
        || config.resolve_rules_for_path(relative).unused_exports == Severity::Off
    {
        return true;
    }
    ignores_export(config, relative, name)
}

fn ignores_export(config: &ResolvedConfig, relative: &Path, name: &str) -> bool {
    let file = relative.to_string_lossy();
    config.compiled_ignore_exports.iter().any(|rule| {
        rule.matcher.is_match(file.as_ref())
            && rule
                .exports
                .iter()
                .any(|export| export == "*" || export == name)
    })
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
