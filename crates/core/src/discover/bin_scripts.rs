//! Package `bin` scripts without a file extension.
//!
//! A Node.js CLI often ships its command as `bin/cli` with a
//! `#!/usr/bin/env node` line. Source discovery admits files by extension,
//! so it does not see such a file. Without this set, the file is an entry
//! point that the module graph does not hold, and each module that it
//! requires is reported as unused (issue #6475).

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use fallow_config::{PackageEntryField, PackageJson};
use rustc_hash::FxHashSet;

/// The number of bytes that hold the shebang line of a script.
const SHEBANG_PROBE_BYTES: usize = 256;

/// Files without an extension that a package `bin` field names and that
/// start with a Node.js shebang. Source discovery admits them as JavaScript.
#[derive(Debug, Clone, Default)]
pub struct BinScripts {
    /// Paths relative to the project root.
    relative_paths: FxHashSet<PathBuf>,
}

impl BinScripts {
    /// Collect the extensionless `bin` scripts of the packages under `root`.
    /// Each package is its directory and its parsed `package.json`.
    #[must_use]
    pub fn collect<'a>(
        root: &Path,
        packages: impl IntoIterator<Item = (&'a Path, &'a PackageJson)>,
    ) -> Self {
        let mut relative_paths = FxHashSet::default();
        for (dir, pkg) in packages {
            let Some(package_dir) = relative_package_dir(root, dir) else {
                continue;
            };
            for (field, entry) in pkg.entry_points_by_field() {
                if field != PackageEntryField::Bin {
                    continue;
                }
                let Some(relative) = plain_extensionless_path(&package_dir, &entry) else {
                    continue;
                };
                if starts_with_node_shebang(&root.join(&relative)) {
                    relative_paths.insert(relative);
                }
            }
        }
        Self { relative_paths }
    }

    /// Whether the walk admits `relative`, a path relative to the project root.
    pub(super) fn admits(&self, relative: &Path) -> bool {
        !self.relative_paths.is_empty()
            && relative.extension().is_none()
            && self.relative_paths.contains(relative)
    }
}

/// The package directory relative to `root`. A workspace path can be the
/// canonical form of a path under a root that is not canonical.
fn relative_package_dir(root: &Path, dir: &Path) -> Option<PathBuf> {
    if let Ok(relative) = dir.strip_prefix(root) {
        return Some(relative.to_path_buf());
    }
    let canonical_root = dunce::canonicalize(root).ok()?;
    let canonical_dir = dunce::canonicalize(dir).ok()?;
    canonical_dir
        .strip_prefix(&canonical_root)
        .ok()
        .map(Path::to_path_buf)
}

/// The project-relative path of a `bin` entry that has no extension. An
/// entry with a root, a prefix or a `..` segment gives `None`.
fn plain_extensionless_path(package_dir: &Path, entry: &str) -> Option<PathBuf> {
    let mut relative = package_dir.to_path_buf();
    for component in Path::new(entry).components() {
        match component {
            Component::Normal(name) => relative.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (relative.extension().is_none() && relative != package_dir).then_some(relative)
}

/// Whether the file at `path` starts with a shebang that runs Node.js, for
/// example `#!/usr/bin/env node` or `#!/usr/local/bin/node`.
fn starts_with_node_shebang(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let mut head = Vec::with_capacity(SHEBANG_PROBE_BYTES);
    if file
        .take(SHEBANG_PROBE_BYTES as u64)
        .read_to_end(&mut head)
        .is_err()
    {
        return false;
    }
    is_node_shebang(&head)
}

fn is_node_shebang(head: &[u8]) -> bool {
    let Some(rest) = head.strip_prefix(b"#!") else {
        return false;
    };
    let line = rest.split(|byte| *byte == b'\n').next().unwrap_or_default();
    line.split(|byte| byte.is_ascii_whitespace() || *byte == b'/')
        .any(|word| word == b"node" || word == b"nodejs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_shebangs_are_recognized() {
        assert!(is_node_shebang(b"#!/usr/bin/env node\nrequire('x');"));
        assert!(is_node_shebang(b"#!/usr/local/bin/node"));
        assert!(is_node_shebang(b"#!/usr/bin/env -S node --no-warnings\n"));
        assert!(is_node_shebang(b"#!/usr/bin/nodejs\r\n"));
        assert!(!is_node_shebang(b"#!/bin/sh\nexec node cli.js"));
        assert!(!is_node_shebang(b"#!/usr/bin/env nodemon"));
        assert!(!is_node_shebang(b"require('./main.js');"));
    }

    #[test]
    fn bin_entries_outside_the_package_or_with_an_extension_are_refused() {
        let dir = Path::new("packages/cli");
        assert_eq!(
            plain_extensionless_path(dir, "./bin/cli"),
            Some(PathBuf::from("packages/cli/bin/cli"))
        );
        assert_eq!(plain_extensionless_path(dir, "bin/cli.js"), None);
        assert_eq!(plain_extensionless_path(dir, "../other/cli"), None);
        assert_eq!(plain_extensionless_path(dir, "/usr/bin/cli"), None);
        assert_eq!(plain_extensionless_path(dir, "."), None);
    }
}
