//! The directories and links that import resolution crossed.
//!
//! The persisted graph cache reuses import resolutions. A resolution can go
//! through a directory symlink, and the link can later point to another
//! directory, or go away, while each discovered file stays the same (#6955).
//! An ignored directory or an installed package can also become a link.
//!
//! The cache key covers a directory that holds a discovered file: discovery
//! does not follow directory links, so a link in its place removes the file
//! from the key. This module records the other directories and files, and each
//! link with its target. A warm run compares each of them and refuses the
//! cache when one differs. A file counts because it can become a directory
//! link.
//!
//! A link counts in each directory, also in a package store. A plain directory
//! or file inside an installed package or a package store does not count: the
//! lockfiles and install markers in the key cover it. The exceptions are a
//! file in the place of a directory, and the end of a link, because only a
//! damaged or edited install has them and a repair can keep the lockfile. A
//! path outside the project root is not recorded.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use dashmap::{DashMap, DashSet};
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
    /// Nothing, for a path that a link names.
    Missing,
}

impl Step {
    /// The state of `path` now. `None` when the text of the link is not UTF-8.
    fn read(path: &Path) -> Option<Self> {
        let Ok(metadata) = path.symlink_metadata() else {
            return Some(Self::Missing);
        };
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
            Self::Dir | Self::File | Self::Missing => Self::read(path).as_ref() == Some(self),
        }
    }
}

/// A [`Step`] without the text of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
    Link,
    Missing,
}

impl From<&Step> for Kind {
    fn from(step: &Step) -> Self {
        match step {
            Step::Dir => Self::Dir,
            Step::File => Self::File,
            Step::Link(_) => Self::Link,
            Step::Missing => Self::Missing,
        }
    }
}

/// What a step learned about a path that it found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    File,
    Dir,
    /// The path can be a link.
    Unknown,
}

impl From<&std::fs::Metadata> for Found {
    fn from(metadata: &std::fs::Metadata) -> Self {
        if metadata.is_symlink() {
            Self::Unknown
        } else if metadata.is_dir() {
            Self::Dir
        } else {
            Self::File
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
        let Err(index) = self
            .steps
            .binary_search_by(|(path, _)| path.as_str().cmp(relative))
        else {
            return;
        };
        match Step::read(&root.join(relative)) {
            None | Some(Step::Missing) => self.uncacheable = true,
            Some(step) => self.steps.insert(index, (relative.to_owned(), step)),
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
    /// The files and missing paths that end a link, the files that a lookup
    /// needed as a directory, and the paths of [`Self::keep`].
    blockers: DashSet<PathBuf, FxBuildHasher>,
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
            let Some(dir) = parent.and_then(|dir| fallow_types::strip_path_prefix(dir, root))
            else {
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

    /// Record `path`, which a step found, and the directories above it.
    pub(crate) fn note(&self, scopes: &[PathBuf], path: &Path, found: Found) {
        // Another process removed the path after the step found it.
        if self.walk(scopes, path, found) == Kind::Missing {
            self.uncacheable.store(true, Ordering::Relaxed);
        }
    }

    /// Like [`Self::note`], and keep the state of a `path` inside a package. A
    /// build step or a manual edit can replace a file with a directory, or a
    /// directory with a file.
    pub(crate) fn keep(&self, scopes: &[PathBuf], path: &Path) {
        self.note(scopes, path, Found::Unknown);
        self.block(scopes, path);
    }

    /// Record why nothing is at `path`: a link or a file above it. The missed
    /// probes do not hold a path below `node_modules`.
    pub(crate) fn note_lost(&self, scopes: &[PathBuf], path: &Path) {
        if let Some(parent) = path.parent()
            && self.walk(scopes, parent, Found::Unknown) == Kind::File
        {
            self.block(scopes, parent);
        }
    }

    fn walk(&self, scopes: &[PathBuf], path: &Path, found: Found) -> Kind {
        if path
            .components()
            .any(|component| component == Component::ParentDir)
        {
            self.walk_with_parent_steps(scopes, path)
        } else {
            self.cross(scopes, path, found)
        }
    }

    /// A parent step after a link leads to the parent of the link target. No
    /// recorded path describes that directory, so the run stays uncached.
    fn walk_with_parent_steps(&self, scopes: &[PathBuf], path: &Path) -> Kind {
        let mut current = PathBuf::new();
        let mut last = Kind::Dir;
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    if current.is_symlink() {
                        self.uncacheable.store(true, Ordering::Relaxed);
                        return Kind::Link;
                    }
                    current.pop();
                    last = Kind::Dir;
                }
                Component::CurDir => {}
                _ => {
                    current.push(component);
                    last = self.cross(scopes, &current, Found::Unknown);
                }
            }
        }
        last
    }

    /// A path outside the project root counts as a directory.
    fn cross(&self, scopes: &[PathBuf], path: &Path, found: Found) -> Kind {
        scopes
            .iter()
            .find_map(|scope| fallow_types::strip_path_prefix(path, scope))
            .map_or(Kind::Dir, |relative| {
                self.cross_relative(scopes, relative, found)
            })
    }

    /// Keep the state of `path`, also inside a package. A parent step in
    /// `path` follows no link, because [`Self::walk`] refuses such a path.
    fn block(&self, scopes: &[PathBuf], path: &Path) {
        let mut plain = PathBuf::new();
        for component in path.components() {
            if component == Component::ParentDir {
                plain.pop();
            } else {
                plain.push(component);
            }
        }
        if let Some(relative) = scopes
            .iter()
            .find_map(|scope| fallow_types::strip_path_prefix(&plain, scope))
        {
            self.blockers.insert(relative.to_path_buf());
        }
    }

    fn cross_relative(&self, scopes: &[PathBuf], relative: &Path, found: Found) -> Kind {
        if relative.as_os_str().is_empty() || self.covered.contains(relative) {
            return Kind::Dir;
        }
        if let Some(step) = self.steps.get(relative) {
            return step.value().into();
        }
        if let Some(parent) = relative.parent()
            && self.cross_relative(scopes, parent, Found::Unknown) == Kind::File
        {
            self.blockers.insert(parent.to_path_buf());
        }
        let path = scopes[0].join(relative);
        let step = match found {
            Found::File if is_package_file(relative) => return Kind::File,
            Found::File => Some(Step::File),
            Found::Dir => Some(Step::Dir),
            Found::Unknown => Step::read(&path),
        };
        let Some(step) = step else {
            self.uncacheable.store(true, Ordering::Relaxed);
            return Kind::Link;
        };
        let kind = Kind::from(&step);
        let target = match &step {
            Step::Link(target) => link_target(&path, Path::new(target)),
            Step::Dir | Step::File | Step::Missing => None,
        };
        self.steps.insert(relative.to_path_buf(), step);
        if let Some(target) = target
            && matches!(
                self.walk(scopes, &target, Found::Unknown),
                Kind::File | Kind::Missing
            )
        {
            self.block(scopes, &target);
        }
        kind
    }

    /// The recorded paths that the cache key does not cover. `discovered` are
    /// the root-relative discovered files.
    pub(crate) fn finish(&self, discovered: &FxHashSet<&Path>) -> CrossedPaths {
        let mut uncacheable = self.uncacheable.load(Ordering::Relaxed);
        let mut steps = Vec::new();
        for entry in &self.steps {
            let in_key = match entry.value() {
                Step::Link(_) => false,
                Step::Dir => {
                    is_install_content(entry.key()) && !self.blockers.contains(entry.key())
                }
                Step::File => {
                    discovered.contains(entry.key().as_path())
                        || (is_package_file(entry.key()) && !self.blockers.contains(entry.key()))
                }
                Step::Missing => !self.blockers.contains(entry.key()),
            };
            if in_key {
                continue;
            }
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
/// A relative target starts at the real directory of the link, so its first
/// parent steps cross no link.
fn link_target(path: &Path, target: &Path) -> Option<PathBuf> {
    if target.is_absolute() {
        return Some(target.to_path_buf());
    }
    let mut dir = dunce::canonicalize(path.parent()?).ok()?;
    let mut rest = target.components();
    while let Some(Component::ParentDir | Component::CurDir) = rest.clone().next() {
        if rest.next() == Some(Component::ParentDir) {
            dir.pop();
        }
    }
    Some(dir.join(rest.as_path()))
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

/// True for a file that a package installs. A file without an extension is
/// not one, because it can be in the place of a directory.
fn is_package_file(relative: &Path) -> bool {
    relative.extension().is_some() && is_install_content(relative)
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
        recorder.note(&scopes, &root.join("ignored/first/a.ts"), Found::File);
        recorder.note(&scopes, &root.join("ignored/deep"), Found::Dir);
        let crossed = recorder.finish(&FxHashSet::default());
        let paths: Vec<&str> = crossed.steps.iter().map(|step| step.0.as_str()).collect();
        assert_eq!(
            paths,
            [
                "ignored",
                "ignored/deep",
                "ignored/first",
                "ignored/first/a.ts",
                "second",
                "src"
            ]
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
