//! Package `bin` scripts without a file extension.
//!
//! A Node.js CLI often ships its command as `bin/cli` with a
//! `#!/usr/bin/env node` line. Source discovery admits files by extension,
//! so it does not see such a file. Without this set, the file is an entry
//! point that the module graph does not hold, and each module that it
//! requires is reported as unused (issue #6475).

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use fallow_config::PackageJson;
use rustc_hash::FxHashSet;

/// The number of bytes that hold the shebang line of a script.
const SHEBANG_PROBE_BYTES: usize = 256;

/// The extensionless targets of the package `bin` fields of a project.
#[derive(Debug, Clone, Default)]
pub struct BinScripts {
    /// Targets that start with a Node.js shebang, relative to the project
    /// root. Source discovery admits them as JavaScript.
    node_scripts: FxHashSet<PathBuf>,
    /// Every declared extensionless target, relative to the project root,
    /// whether the file exists or not.
    declared: Vec<PathBuf>,
}

impl BinScripts {
    /// Add the extensionless `bin` targets of the package in `dir`, a
    /// directory under the project root `root`.
    pub fn add_package(&mut self, root: &Path, dir: &Path, pkg: &PackageJson) {
        let Some(bin) = &pkg.bin else {
            return;
        };
        let Some(package_dir) = relative_package_dir(root, dir) else {
            return;
        };
        let targets: Vec<&str> = match bin {
            serde_json::Value::String(target) => vec![target.as_str()],
            serde_json::Value::Object(map) => {
                map.values().filter_map(serde_json::Value::as_str).collect()
            }
            _ => Vec::new(),
        };
        for target in targets {
            let Some(relative) = plain_extensionless_path(&package_dir, target) else {
                continue;
            };
            if starts_with_node_shebang(root, &relative) {
                self.node_scripts.insert(relative.clone());
            }
            self.declared.push(relative);
        }
    }

    /// Every declared extensionless `bin` target, relative to the project
    /// root. A watcher reruns the analysis when one of these paths changes.
    #[must_use]
    pub fn declared_paths(&self) -> &[PathBuf] {
        &self.declared
    }

    /// Whether the walk admits `relative`, a path relative to the project root.
    pub(super) fn admits(&self, relative: &Path) -> bool {
        !self.node_scripts.is_empty()
            && relative.extension().is_none()
            && self.node_scripts.contains(relative)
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

/// Whether the file at `relative` starts with a shebang that runs Node.js,
/// for example `#!/usr/bin/env node` or `#!/usr/local/bin/node`.
///
/// The probe reads only a regular file inside the project. A FIFO or a
/// device is not opened, because an open of a FIFO blocks until a writer
/// appears. A symlink is not followed: Node.js resolves the imports of a
/// linked script from the directory of its target, and the module graph
/// resolves them from the directory of the link.
fn starts_with_node_shebang(root: &Path, relative: &Path) -> bool {
    if !fallow_config::may_probe_project_path(root, relative) {
        return false;
    }
    let path = root.join(relative);
    if !std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let Ok(file) = std::fs::File::open(&path) else {
        return false;
    };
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

/// Whether `head` starts with a shebang whose interpreter is `node` or
/// `nodejs`. For `env`, the interpreter is the first word that is not an
/// option (`-S`) or a variable (`NODE_ENV=production`).
fn is_node_shebang(head: &[u8]) -> bool {
    let Some(rest) = head.strip_prefix(b"#!") else {
        return false;
    };
    let line = rest.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let mut words = line
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let Some(program) = words.next().map(file_name) else {
        return false;
    };
    let interpreter = if program == b"env" {
        words
            .find(|word| !word.starts_with(b"-") && !word.contains(&b'='))
            .map(file_name)
    } else {
        Some(program)
    };
    interpreter.is_some_and(|name| name == b"node" || name == b"nodejs")
}

/// The last `/`-separated part of a shebang word.
fn file_name(word: &[u8]) -> &[u8] {
    word.rsplit(|byte| *byte == b'/').next().unwrap_or(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_shebangs_are_recognized() {
        assert!(is_node_shebang(b"#!/usr/bin/env node\nrequire('x');"));
        assert!(is_node_shebang(b"#! /usr/bin/env node\n"));
        assert!(is_node_shebang(b"#!/usr/local/bin/node"));
        assert!(is_node_shebang(b"#!/usr/bin/env -S node --no-warnings\n"));
        assert!(is_node_shebang(
            b"#!/usr/bin/env -S NODE_ENV=production node\n"
        ));
        assert!(is_node_shebang(b"#!/usr/bin/nodejs\r\n"));
        assert!(!is_node_shebang(b"#!/bin/sh\nexec node cli.js"));
        assert!(!is_node_shebang(b"#!/usr/bin/env nodemon"));
        assert!(!is_node_shebang(b"#!/usr/bin/env -S python3 -X node\n"));
        assert!(!is_node_shebang(b"#!/usr/bin/python3 node\n"));
        assert!(!is_node_shebang(b"#!\n"));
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
