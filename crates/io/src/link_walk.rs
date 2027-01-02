//! Resolve a path below a base directory one component at a time.
//!
//! `canonicalize` reports only where a path ends. A symlink whose target
//! leaves the base and comes back through `..`, such as
//! `../outside/dir/../../project/file`, resolves only when `outside/dir`
//! exists, so a check of the end alone answers differently for the same
//! project on two machines. The walk here applies each component in turn and
//! stops at the first step that leaves the base. Below the base, its answer
//! depends only on entries inside the base. An absolute target first resolves
//! each of its prefixes above the base as a whole, so a host spelling such as
//! `/tmp` for `/private/tmp` reaches the base. A `..` before the base is
//! reached counts as a step outside it.
//!
//! The walked path keeps the letter case of the link targets. A caller that
//! compares it with a canonical path must canonicalize it first, because a
//! file system that ignores case finds `META` for `meta`.

use std::path::{Component, Path, PathBuf, Prefix};

/// How many symlinks one walk follows before it stops.
const MAX_LINK_HOPS: usize = 40;

/// Why a walk stopped before the end of the path.
#[derive(Debug)]
pub enum Stop {
    /// A step leaves the base, also when a later step would come back, or
    /// a path outside the base does not resolve into it.
    Outside,
    /// An entry on the path does not exist. `in_link` is true when the
    /// entry is part of the target of a symlink, so the link dangles.
    Missing { in_link: bool },
    /// An entry cannot be read, or the walk follows too many symlinks.
    Unreadable(std::io::Error),
}

/// The resolved form of `path`, an absolute path or a path relative to
/// `base`, when each step stays below `canonical_base`. `base` is the base as
/// the caller spells it, and `canonical_base` is its canonical form.
pub fn resolve_below(base: &Path, canonical_base: &Path, path: &Path) -> Result<PathBuf, Stop> {
    let joined = base.join(path);
    let rest = joined
        .strip_prefix(base)
        .or_else(|_| joined.strip_prefix(canonical_base));
    let mut walk = Walk {
        base: canonical_base,
        hops: 0,
    };
    match rest {
        Ok(rest) => walk.components(canonical_base.to_path_buf(), rest, false),
        Err(_) => walk.target(canonical_base, &joined, false),
    }
}

/// The resolved target of the symlink `link`, whose resolved parent
/// directory `parent` is below `canonical_base`, when each step of the target
/// stays below `canonical_base` and the target exists.
pub fn link_target_below(
    canonical_base: &Path,
    parent: &Path,
    link: &Path,
) -> Result<PathBuf, Stop> {
    let mut walk = Walk {
        base: canonical_base,
        hops: 0,
    };
    walk.follow(parent, link)
}

/// The volume of a path prefix, without the verbatim form.
enum Volume {
    Disk(u8),
    Share(std::ffi::OsString, std::ffi::OsString),
    Other,
}

fn volume(prefix: Prefix<'_>) -> Volume {
    match prefix {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            Volume::Disk(letter.to_ascii_uppercase())
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            Volume::Share(server.to_ascii_lowercase(), share.to_ascii_lowercase())
        }
        Prefix::DeviceNS(_) | Prefix::Verbatim(_) => Volume::Other,
    }
}

/// Whether the absolute path `candidate` can reach `base` by its volume.
///
/// On Windows, an access to a path such as `\\host\share` connects to that
/// host and sends the credentials of the user, and `\\.\pipe\name` opens a
/// device. So a caller asks this before the first system call on a path that
/// a project names. A drive letter reaches a base on a network share, because
/// only the user can map a drive. A path without a prefix stays on the volume
/// of the base. Other targets have no prefixes, so the answer is true.
pub fn prefix_compatible(base: &Path, candidate: &Path) -> bool {
    let prefix = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => Some(volume(prefix.kind())),
        _ => None,
    };
    match (prefix(base), prefix(candidate)) {
        (_, None) | (Some(Volume::Share(..)), Some(Volume::Disk(_))) => true,
        (Some(Volume::Disk(base)), Some(Volume::Disk(candidate))) => base == candidate,
        (Some(Volume::Share(server, share)), Some(Volume::Share(other, other_share))) => {
            server == other && share == other_share
        }
        _ => false,
    }
}

struct Walk<'a> {
    base: &'a Path,
    hops: usize,
}

impl Walk<'_> {
    /// Follow the symlink `link` in the resolved directory `dir`.
    fn follow(&mut self, dir: &Path, link: &Path) -> Result<PathBuf, Stop> {
        self.hops += 1;
        if self.hops > MAX_LINK_HOPS {
            return Err(Stop::Unreadable(std::io::Error::other(
                "the path goes through too many symlinks",
            )));
        }
        let target = std::fs::read_link(link).map_err(Stop::Unreadable)?;
        self.target(dir, &target, true)
    }

    /// Walk `path` from the resolved directory `dir`. An absolute `path`
    /// first has to reach the base, see [`Self::enter`].
    fn target(&mut self, dir: &Path, path: &Path, in_link: bool) -> Result<PathBuf, Stop> {
        if path.has_root() {
            // On Windows a path such as `\\dir` has a root and no volume. The
            // join gives it the volume of `dir`, not the one of the process.
            let path = dir.join(path);
            let (start, rest) = self.enter(&path)?;
            self.components(start, rest, in_link)
        } else {
            self.components(dir.to_path_buf(), path, in_link)
        }
    }

    /// The first resolved prefix of the absolute `path` that is below the
    /// base, and the rest of `path`. The prefixes above the base belong to
    /// the host, not to the project, so each one resolves as a whole. A
    /// `..` before the base is reached counts as a step outside the base.
    ///
    /// A path on another volume stops before any system call, see
    /// [`prefix_compatible`].
    fn enter<'p>(&self, path: &'p Path) -> Result<(PathBuf, &'p Path), Stop> {
        if !prefix_compatible(self.base, path) {
            return Err(Stop::Outside);
        }
        if let Ok(rest) = path.strip_prefix(self.base) {
            return Ok((self.base.to_path_buf(), rest));
        }
        let mut prefix = PathBuf::new();
        let mut components = path.components();
        while let Some(component) = components.next() {
            match component {
                Component::Prefix(_) | Component::RootDir => prefix.push(component),
                Component::CurDir => {}
                Component::ParentDir => return Err(Stop::Outside),
                Component::Normal(name) => {
                    prefix.push(name);
                    let resolved = std::fs::canonicalize(&prefix).map_err(|_| Stop::Outside)?;
                    if resolved.starts_with(self.base) {
                        return Ok((resolved, components.as_path()));
                    }
                }
            }
        }
        Err(Stop::Outside)
    }

    /// Apply the components of the relative `rest` to the resolved
    /// directory `current`, which is below the base.
    fn components(
        &mut self,
        mut current: PathBuf,
        rest: &Path,
        in_link: bool,
    ) -> Result<PathBuf, Stop> {
        for component in rest.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    current.pop();
                    if !current.starts_with(self.base) {
                        return Err(Stop::Outside);
                    }
                }
                Component::Normal(name) => {
                    let candidate = current.join(name);
                    current = match candidate.symlink_metadata() {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            self.follow(&current, &candidate)?
                        }
                        Ok(_) => candidate,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Err(Stop::Missing { in_link });
                        }
                        Err(error) => return Err(Stop::Unreadable(error)),
                    };
                }
                Component::Prefix(_) | Component::RootDir => return Err(Stop::Outside),
            }
        }
        Ok(current)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn only_a_path_on_the_volume_of_the_base_is_compatible() {
        let disk = Path::new(r"\\?\C:\repo");
        let share = Path::new(r"\\?\UNC\Server\Share\repo");
        for (base, candidate, expected) in [
            (disk, r"c:\other", true),
            (disk, r"\\?\C:\other", true),
            (disk, r"D:\other", false),
            (disk, r"\\host\share\a", false),
            (disk, r"\\.\pipe\name", false),
            (disk, r"\\?\GLOBALROOT\x", false),
            (disk, r"\other", true),
            (share, r"\\server\share\a", true),
            (share, r"\\server\other\a", false),
            (share, r"Z:\repo", true),
        ] {
            assert_eq!(
                prefix_compatible(base, Path::new(candidate)),
                expected,
                "{candidate}"
            );
        }
    }

    /// The walk refuses a share before it connects to the host.
    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn a_path_on_a_network_share_stops_outside() {
        let base = std::env::temp_dir();
        let canonical = std::fs::canonicalize(&base).unwrap();
        let path = Path::new(r"\\fallow.invalid\share\file.json");
        assert!(matches!(
            resolve_below(&base, &canonical, path),
            Err(Stop::Outside)
        ));
    }
}
