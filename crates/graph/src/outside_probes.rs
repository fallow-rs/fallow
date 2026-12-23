//! What the lookup of a preset package learned outside the project root, each
//! link that it crossed in a `node_modules` directory, and each manifest that
//! it read.
//!
//! [`crate::missed_probes`] holds the paths below the root. A graph cache file
//! from a clone can hold any path. So a path here is relative to the root or an
//! ancestor of it, and it must be a `package.json` or have a `node_modules`
//! component. A run that missed another path outside the root stores no graph.

use std::path::{Path, PathBuf};

use xxhash_rust::xxh3::xxh3_64;

use crate::missed_probes::{is_below_node_modules, is_plain_relative, portable};

/// The missed paths, the found paths and the manifests of the preset lookups.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutsideProbes {
    /// The number of ancestors of the root. A root at another depth has other
    /// directories to look in. This counts only when a lookup left the root.
    root_depth: usize,
    /// Sorted.
    missed: Vec<OutsidePath>,
    /// Sorted by path.
    found: Vec<(OutsidePath, FoundState)>,
    /// Sorted by path, each with the hash of its content. These can also be
    /// below the root. The hash is `None` for an unreadable manifest.
    manifests: Vec<(OutsidePath, Option<u64>)>,
    #[serde(skip)]
    uncacheable: bool,
}

/// The number of steps up from the project root, and the path from there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
struct OutsidePath(usize, String);

impl OutsidePath {
    fn new(root: &Path, path: &Path) -> Option<Self> {
        root.ancestors().enumerate().find_map(|(up, base)| {
            let key = Self(up, portable(path.strip_prefix(base).ok()?)?);
            key.is_allowed().then_some(key)
        })
    }

    fn is_allowed(&self) -> bool {
        let relative = Path::new(&self.1);
        is_plain_relative(&self.1) && (is_below_node_modules(relative) || self.is_manifest())
    }

    fn is_manifest(&self) -> bool {
        Path::new(&self.1).ends_with("package.json")
    }

    fn below(&self, root: &Path) -> Option<PathBuf> {
        Some(root.ancestors().nth(self.0)?.join(&self.1))
    }
}

/// What is at a found path.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum FoundState {
    Dir,
    File,
    /// The aliases of a config start at its real directory. So a link counts
    /// with the end of its chain, which another link can change.
    Link {
        real: String,
        is_dir: bool,
    },
}

impl FoundState {
    /// The state of `path` now. `None` when nothing is there, or when the real
    /// path is not UTF-8.
    fn read(real_root: &Path, path: &Path) -> Option<Self> {
        let metadata = path.symlink_metadata().ok()?;
        if !metadata.is_symlink() {
            return Some(if metadata.is_dir() {
                Self::Dir
            } else {
                Self::File
            });
        }
        let real = dunce::canonicalize(path).ok()?;
        // Relative to the root where possible, so a moved project keeps it.
        let (up, rest) = real_root
            .ancestors()
            .enumerate()
            .find_map(|(up, base)| Some((up, real.strip_prefix(base).ok()?)))
            .unwrap_or((0, &real));
        Some(Self::Link {
            real: format!("{}{}", "../".repeat(up), portable(rest)?),
            is_dir: real.is_dir(),
        })
    }
}

impl OutsideProbes {
    pub(crate) fn new(
        root: &Path,
        missed: impl Iterator<Item = PathBuf>,
        found: impl Iterator<Item = PathBuf>,
        manifests: impl Iterator<Item = PathBuf>,
    ) -> Self {
        let mut probes = Self {
            root_depth: root.ancestors().count(),
            ..Self::default()
        };
        for path in missed {
            if let Some(key) = OutsidePath::new(root, &path) {
                probes.missed.push(key);
            } else {
                probes.refuse(&path);
            }
        }
        let real_root = real_root(root);
        for path in found {
            if let (Some(key), Some(state)) = (
                OutsidePath::new(root, &path),
                FoundState::read(&real_root, &path),
            ) {
                probes.found.push((key, state));
            } else {
                probes.refuse(&path);
            }
        }
        for path in manifests {
            if let Some(key) = OutsidePath::new(root, &path).filter(OutsidePath::is_manifest) {
                probes.manifests.push((key, content_hash(&path)));
            } else {
                probes.refuse(&path);
            }
        }
        probes.manifests.sort_unstable();
        probes.missed.sort_unstable();
        probes.found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        probes
    }

    fn refuse(&mut self, path: &Path) {
        tracing::debug!(path = %path.display(), "Cannot represent this path in the graph cache");
        self.uncacheable = true;
    }

    /// True when a missed path exists now, a found path has another state, or a
    /// manifest has other content.
    pub(crate) fn changed(&self, root: &Path) -> bool {
        if self.missed.is_empty() && self.found.is_empty() && self.manifests.is_empty() {
            return false;
        }
        let real_root = real_root(root);
        (self.left_root() && self.root_depth != root.ancestors().count())
            || self
                .missed
                .iter()
                .any(|key| key.below(root).is_none_or(|path| path.metadata().is_ok()))
            || self.found.iter().any(|(key, state)| {
                key.below(root)
                    .and_then(|path| FoundState::read(&real_root, &path))
                    .as_ref()
                    != Some(state)
            })
            || self.manifests.iter().any(|(key, hash)| {
                key.below(root)
                    .is_none_or(|path| content_hash(&path) != *hash)
            })
    }

    fn left_root(&self) -> bool {
        let found = self.found.iter().map(|(key, _)| key);
        let manifests = self.manifests.iter().map(|(key, _)| key);
        self.missed
            .iter()
            .chain(found)
            .chain(manifests)
            .any(|OutsidePath(up, _)| *up > 0)
    }

    pub(crate) fn has_plain_paths(&self) -> bool {
        !self.uncacheable
            && self.missed.iter().all(OutsidePath::is_allowed)
            && self.found.iter().all(|(key, _)| key.is_allowed())
            && self
                .manifests
                .iter()
                .all(|(key, _)| key.is_allowed() && key.is_manifest())
    }
}

fn content_hash(path: &Path) -> Option<u64> {
    // The path can come from the cache file of a clone, and a link can lead to
    // a device that never ends.
    if !path.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    std::fs::read(path).ok().map(|content| xxh3_64(&content))
}

fn real_root(root: &Path) -> PathBuf {
    dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}
