//! The directories and links that import resolution crossed.
//!
//! The persisted graph cache reuses import resolutions. A resolution can go
//! through a directory symlink, and the link can later point to another
//! directory, or go away, while each discovered file stays the same (#6955).
//! An ignored directory or an installed package can also become a link.
//!
//! The cache key covers a directory that holds a discovered file: discovery
//! does not follow directory links, so a link in its place removes the file
//! from the key. This module records the other directories, and each link
//! with its target. A warm run compares each of them and refuses the cache
//! when one differs.
//!
//! Below `node_modules`, only the package directories count: the lockfiles and
//! install markers in the key cover the content of a package and of a package
//! store. A path outside the project root is not recorded.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use dashmap::DashMap;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::{FxBuildHasher, FxHashSet};

use crate::installed_versions::PARALLEL_MIN;
use crate::missed_probes::{is_plain_relative, portable};

/// What a path was when a resolution crossed it. No step follows a link.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Step {
    Dir,
    File,
    /// The text of the link.
    Link(String),
}

impl Step {
    /// The state of `path` now. `None` when the path does not exist or when
    /// the text of the link is not UTF-8.
    fn read(path: &Path) -> Option<Self> {
        let metadata = path.symlink_metadata().ok()?;
        if metadata.is_symlink() {
            let target = std::fs::read_link(path).ok()?;
            return Some(Self::Link(target.to_str()?.to_owned()));
        }
        Some(if metadata.is_dir() {
            Self::Dir
        } else {
            Self::File
        })
    }

    /// True when `path` has this state now.
    fn holds(&self, path: &Path) -> bool {
        match self {
            // One system call: `read_link` fails for a path that is no link.
            Self::Link(target) => {
                std::fs::read_link(path).is_ok_and(|now| now.to_str() == Some(target))
            }
            Self::Dir | Self::File => Self::read(path).as_ref() == Some(self),
        }
    }
}

/// The crossed paths of one resolution run, root-relative and sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CrossedPaths {
    steps: Vec<(String, Step)>,
    #[serde(skip)]
    uncacheable: bool,
}

impl CrossedPaths {
    /// Add the state of a resolved file that discovery does not list.
    pub(crate) fn add_target(&mut self, root: &Path, relative: &str) {
        match Step::read(&root.join(relative)) {
            Some(step) => self.steps.push((relative.to_owned(), step)),
            None => self.uncacheable = true,
        }
    }

    /// True when each stored path is a plain path below the root.
    pub(crate) fn has_plain_paths(&self) -> bool {
        !self.uncacheable && self.steps.iter().all(|(path, _)| is_plain_relative(path))
    }

    /// True when a crossed path has another state now.
    pub(crate) fn changed(&self, root: &Path) -> bool {
        let check = |(path, step): &(String, Step)| !step.holds(&root.join(path));
        if self.steps.len() < PARALLEL_MIN {
            return self.steps.iter().any(check);
        }
        use rayon::prelude::*;
        self.steps.par_iter().any(check)
    }
}

/// Collects the crossed paths of one resolution run.
#[derive(Default)]
pub struct CrossedRecorder {
    /// The root-relative directories that hold a discovered file.
    covered: FxHashSet<PathBuf>,
    /// A path enters this map after each of its parent directories.
    steps: DashMap<PathBuf, Step, FxBuildHasher>,
    uncacheable: AtomicBool,
}

impl CrossedRecorder {
    pub(crate) fn new(root: &Path, files: &[DiscoveredFile]) -> Self {
        let mut covered: FxHashSet<PathBuf> = FxHashSet::default();
        let mut last = None;
        for file in files {
            let parent = file.path.parent();
            if parent == last {
                continue;
            }
            last = parent;
            let Some(dir) = parent.and_then(|dir| dir.strip_prefix(root).ok()) else {
                continue;
            };
            for dir in dir.ancestors() {
                if covered.contains(dir) {
                    break;
                }
                covered.insert(dir.to_path_buf());
            }
        }
        Self {
            covered,
            ..Self::default()
        }
    }

    /// Record the directories above `path`, which a step found. Record
    /// `path` itself when it is a directory or a link.
    pub(crate) fn note(&self, scopes: &[PathBuf], path: &Path, is_dir_or_link: bool) {
        if path
            .components()
            .any(|component| component == Component::ParentDir)
        {
            self.note_with_parent_steps(scopes, path);
        } else if is_dir_or_link {
            self.cross(scopes, path);
        } else if let Some(parent) = path.parent() {
            self.cross(scopes, parent);
        }
    }

    /// A parent step after a link leads to the parent of the link target. No
    /// recorded path describes that directory, so the run stays uncached.
    fn note_with_parent_steps(&self, scopes: &[PathBuf], path: &Path) {
        let mut current = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    if current.is_symlink() {
                        self.uncacheable.store(true, Ordering::Relaxed);
                        return;
                    }
                    current.pop();
                }
                Component::CurDir => {}
                _ => {
                    current.push(component);
                    self.cross(scopes, &current);
                }
            }
        }
    }

    fn cross(&self, scopes: &[PathBuf], path: &Path) {
        if let Some(relative) = scopes
            .iter()
            .find_map(|scope| path.strip_prefix(scope).ok())
        {
            self.cross_relative(scopes, relative);
        }
    }

    fn cross_relative(&self, scopes: &[PathBuf], relative: &Path) {
        if relative.as_os_str().is_empty()
            || self.covered.contains(relative)
            || self.steps.contains_key(relative)
        {
            return;
        }
        if let Some(parent) = relative.parent() {
            self.cross_relative(scopes, parent);
        }
        if is_install_content(relative) {
            return;
        }
        let path = scopes[0].join(relative);
        match Step::read(&path) {
            Some(Step::File) => {}
            Some(step) => {
                let target = match &step {
                    Step::Link(target) => link_target(&path, Path::new(target)),
                    Step::Dir | Step::File => None,
                };
                self.steps.insert(relative.to_path_buf(), step);
                if let Some(target) = target {
                    self.note(scopes, &target, true);
                }
            }
            None => self.uncacheable.store(true, Ordering::Relaxed),
        }
    }

    pub(crate) fn finish(&self) -> CrossedPaths {
        let mut uncacheable = self.uncacheable.load(Ordering::Relaxed);
        let mut steps = Vec::with_capacity(self.steps.len());
        for entry in &self.steps {
            match portable(entry.key()) {
                Some(path) => steps.push((path, entry.value().clone())),
                None => uncacheable = true,
            }
        }
        steps.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        CrossedPaths { steps, uncacheable }
    }
}

/// The path that the link at `path` names, which can cross other links.
/// `None` for a target in a package store. A relative target starts at the
/// real directory of the link.
fn link_target(path: &Path, target: &Path) -> Option<PathBuf> {
    if target.components().any(is_package_store) {
        return None;
    }
    if target.is_absolute() {
        return Some(target.to_path_buf());
    }
    let dir = dunce::canonicalize(path.parent()?).ok()?;
    Some(dir.join(target))
}

/// The directories where pnpm and Yarn keep the packages of a project.
fn is_package_store(component: Component<'_>) -> bool {
    matches!(component, Component::Normal(name) if name == ".pnpm" || name == ".yarn")
}

/// True when `relative` is in a package store, or below the directory of a
/// package in `node_modules`.
fn is_install_content(relative: &Path) -> bool {
    let mut below = None;
    for component in relative.components() {
        if is_package_store(component) {
            return true;
        }
        below = match (component, below) {
            (Component::Normal(name), _) if name == "node_modules" => Some(1),
            (_, Some(0)) => return true,
            (Component::Normal(name), Some(1)) if name.as_encoded_bytes().starts_with(b"@") => {
                Some(1)
            }
            (_, Some(_)) => Some(0),
            (_, None) => None,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_package_directories_count_below_node_modules() {
        for path in [
            "dist/types",
            "node_modules",
            "node_modules/a",
            "node_modules/@s",
            "node_modules/@s/a",
            "node_modules/a/node_modules/b",
        ] {
            assert!(!is_install_content(Path::new(path)), "{path}");
        }
        for path in [
            "node_modules/a/dist",
            "node_modules/@s/a/dist",
            "node_modules/.pnpm/a@1/node_modules/a",
            ".yarn/cache/a.zip/node_modules/a",
        ] {
            assert!(is_install_content(Path::new(path)), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn each_link_of_a_chain_is_compared() {
        let temp = tempfile::tempdir().expect("temp");
        let root = dunce::canonicalize(temp.path()).expect("root");
        let link = |target: &str, name: &str| {
            let path = root.join(name);
            let _ = std::fs::remove_file(&path);
            std::os::unix::fs::symlink(target, path).expect("link");
        };
        for dir in ["src", "other", "ignored/deep"] {
            std::fs::create_dir_all(root.join(dir)).expect("directory");
        }
        std::fs::write(root.join("src/a.ts"), "").expect("file");
        link("../second", "ignored/first");
        link("src", "second");
        let recorder = CrossedRecorder::default();
        let scopes = [root.clone()];
        recorder.note(&scopes, &root.join("ignored/first/a.ts"), false);
        recorder.note(&scopes, &root.join("ignored/deep/x.ts"), false);
        let crossed = recorder.finish();
        let paths: Vec<&str> = crossed.steps.iter().map(|step| step.0.as_str()).collect();
        assert_eq!(
            paths,
            ["ignored", "ignored/deep", "ignored/first", "second", "src"]
        );
        assert!(!crossed.changed(&root));

        link("other", "second");
        assert!(crossed.changed(&root), "the second link has another target");
        link("src", "second");
        assert!(!crossed.changed(&root));

        std::fs::remove_dir(root.join("ignored/deep")).expect("remove");
        link("../src", "ignored/deep");
        assert!(crossed.changed(&root), "a directory became a link");
    }
}
