//! The configs that compile a file, and the `strict` default of the
//! TypeScript version that compiles them.

use std::path::{Component, Path, PathBuf};

use fallow_config::{MergedTsconfig, TsconfigFileSet};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rustc_hash::FxHashSet;

use crate::plugins::package_major::package_major;

const TSCONFIG: &str = "tsconfig.json";

/// The deepest chain of solution-style configs that the walk follows.
const MAX_SOLUTION_DEPTH: usize = 16;

/// The first TypeScript major version in which `strict` defaults to `true`.
const STRICT_DEFAULT_MAJOR: u64 = 6;

/// The configs that compile the files under a solution-style config: the
/// leaves of its `references` tree inside the project root. A solution
/// config has `files: []` and compiles no file itself. Empty when
/// `tsconfig` is not a solution config.
pub(super) fn solution_leaves(tsconfig: &Path, root: &Path) -> Vec<PathBuf> {
    let mut leaves = Vec::new();
    let mut visited = FxHashSet::default();
    collect_leaves(tsconfig, root, 0, &mut visited, &mut leaves);
    if leaves.len() == 1 && leaves[0] == tsconfig {
        return Vec::new();
    }
    leaves.sort();
    leaves.dedup();
    leaves
}

fn collect_leaves(
    config: &Path,
    root: &Path,
    depth: usize,
    visited: &mut FxHashSet<PathBuf>,
    leaves: &mut Vec<PathBuf>,
) {
    if depth > MAX_SOLUTION_DEPTH || !visited.insert(fallow_config::tsconfig_dedup_key(config)) {
        return;
    }
    let Some(references) = solution_references(config, root) else {
        leaves.push(config.to_path_buf());
        return;
    };
    for reference in references {
        collect_leaves(&reference, root, depth + 1, visited, leaves);
    }
}

/// The referenced configs of a solution-style config, or `None` for any
/// other config.
fn solution_references(tsconfig: &Path, root: &Path) -> Option<Vec<PathBuf>> {
    let source = fallow_io::read_guard::read_to_string_bounded(
        tsconfig,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    let value: serde_json::Value =
        fallow_config::jsonc::parse_to_value(source.trim_start_matches('\u{FEFF}')).ok()?;
    let is_solution = value
        .get("files")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty);
    let dir = tsconfig.parent().filter(|_| is_solution)?;
    let references: Vec<PathBuf> = value
        .get("references")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.get("path")?.as_str())
        .map(|path| {
            let target = normalize(&dir.join(path));
            if target
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                target
            } else {
                target.join(TSCONFIG)
            }
        })
        .filter(|target| target.starts_with(root) && target.is_file())
        .collect();
    Some(references)
}

/// `path` with each `.` and `..` folded away, without a read of the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
}

/// The files that one config compiles: its `files` list, and its `include`
/// patterns without its `exclude` patterns.
pub(super) struct ConfigFiles {
    files: FxHashSet<PathBuf>,
    include: GlobSet,
    exclude: GlobSet,
}

impl ConfigFiles {
    /// `None` when a pattern does not compile, so the caller cannot tell
    /// which files the config compiles.
    pub(super) fn new(merged: &MergedTsconfig) -> Option<Self> {
        let files_value = merged.file_set(TsconfigFileSet::Files);
        let files = files_value
            .map(|value| {
                value
                    .strings()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|file| merged.resolve_path(file, value.origin()))
                    .collect()
            })
            .unwrap_or_default();
        let include = match merged.file_set_patterns(TsconfigFileSet::Include) {
            Some(patterns) => patterns
                .into_iter()
                .map(|pattern| (pattern.base, pattern.pattern))
                .collect(),
            None if files_value.is_some() => Vec::new(),
            None => vec![(merged.config_dir().to_path_buf(), "**/*".to_owned())],
        };
        let exclude: Vec<(PathBuf, String)> = merged
            .file_set_patterns(TsconfigFileSet::Exclude)
            .unwrap_or_default()
            .into_iter()
            .map(|pattern| (pattern.base, pattern.pattern))
            .collect();
        Some(Self {
            files,
            include: glob_set(&include)?,
            exclude: glob_set(&exclude)?,
        })
    }

    pub(super) fn compiles(&self, file: &Path) -> bool {
        if self.files.contains(file) {
            return true;
        }
        let path = file.to_string_lossy().replace('\\', "/");
        self.include.is_match(&path) && !self.exclude.is_match(&path)
    }
}

/// One glob set of absolute patterns. A pattern without a wildcard that
/// names a folder matches each file below it, as in TypeScript.
fn glob_set(patterns: &[(PathBuf, String)]) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for (base, pattern) in patterns {
        let mut full = normalize(&base.join(pattern));
        if !pattern.contains('*') && full.is_dir() {
            full = full.join("**/*");
        }
        let text = full.to_string_lossy().replace('\\', "/");
        let glob = GlobBuilder::new(&text)
            .literal_separator(true)
            .build()
            .ok()?;
        builder.add(glob);
    }
    builder.build().ok()
}

/// Whether an option that a config leaves unset is on, because `strict` is
/// unset too. TypeScript 6 and later default `strict` to `true`. The
/// installed `typescript` package of the nearest folder decides, then the
/// `typescript` version range of the nearest `package.json`. When neither
/// names a version, the default counts as on, so the check never reports
/// a config that the compiler checks strictly.
pub(super) fn unset_strict_is_on(config_dir: &Path, root: &Path) -> bool {
    package_major("typescript", config_dir, root).is_none_or(|major| major >= STRICT_DEFAULT_MAJOR)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::solution_leaves;

    /// Directory symlinks pointing to `.` in solution-style `references` must
    /// collapse by canonical parent directory instead of expanding exponentially.
    #[test]
    fn solution_leaves_terminates_on_directory_symlink_cycle() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        symlink(".", root.join("a")).expect("symlink a");
        symlink(".", root.join("b")).expect("symlink b");
        symlink(".", root.join("c")).expect("symlink c");
        let tsconfig = root.join("tsconfig.json");
        fs::write(
            &tsconfig,
            r#"{"files":[],"references":[{"path":"./a"},{"path":"./b"},{"path":"./c"}]}"#,
        )
        .expect("write tsconfig");

        let leaves = solution_leaves(&tsconfig, root);
        assert!(leaves.is_empty(), "got {leaves:?}");
    }

    /// Two package directories sharing one symlinked `tsconfig.json` must stay
    /// distinct leaves in `solution_leaves`.
    #[test]
    fn solution_leaves_keeps_distinct_dirs_sharing_symlinked_tsconfig() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        fs::create_dir_all(root.join("shared")).expect("shared dir");
        fs::create_dir_all(root.join("pkg-a")).expect("pkg-a dir");
        fs::create_dir_all(root.join("pkg-b")).expect("pkg-b dir");
        fs::write(root.join("shared/tsconfig.base.json"), r"{}").expect("write base");
        symlink(
            "../shared/tsconfig.base.json",
            root.join("pkg-a/tsconfig.json"),
        )
        .expect("symlink pkg-a");
        symlink(
            "../shared/tsconfig.base.json",
            root.join("pkg-b/tsconfig.json"),
        )
        .expect("symlink pkg-b");
        let tsconfig = root.join("tsconfig.json");
        fs::write(
            &tsconfig,
            r#"{"files":[],"references":[{"path":"./pkg-a"},{"path":"./pkg-b"}]}"#,
        )
        .expect("write root tsconfig");

        let leaves = solution_leaves(&tsconfig, root);
        assert_eq!(
            leaves,
            vec![
                root.join("pkg-a/tsconfig.json"),
                root.join("pkg-b/tsconfig.json"),
            ]
        );
    }
}
