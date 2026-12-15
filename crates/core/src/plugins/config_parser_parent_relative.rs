//! Paths of a config value that climb out of the plugin root.

use std::path::Path;

use super::{lexical_normalize, path_to_config_string};

/// A relative config path that climbs out of the plugin root, as a path
/// relative to that root with its leading `../` segments. The path is read
/// relative to the directory of `config_path`.
///
/// A workspace package is read with its own directory as the root, so a path
/// into a sibling workspace climbs out of it while it stays inside the project.
/// The caller registers the result as a parent-relative entry pattern, so the
/// workspace prefix resolves the `../` segments later. A path that climbs out
/// of the project keeps them and matches no project file.
pub fn parent_relative_config_path(
    target: &str,
    config_path: &Path,
    root: &Path,
) -> Option<String> {
    if !target.contains("..") || target.starts_with('/') || Path::new(target).is_absolute() {
        return None;
    }
    let directory = if config_path.is_absolute() {
        config_path.parent().unwrap_or(root).to_path_buf()
    } else {
        match config_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => root.join(parent),
            _ => root.to_path_buf(),
        }
    };
    parent_relative_path(&directory.join(target), root)
}

/// An absolute `candidate` outside `root`, as a path relative to `root` with
/// leading `../` segments. Returns `None` for a candidate inside `root`.
pub fn parent_relative_path(candidate: &Path, root: &Path) -> Option<String> {
    let candidate = lexical_normalize(candidate);
    let root = lexical_normalize(root);
    let mut ancestor = root.as_path();
    let mut climbs = 0;
    while !candidate.starts_with(ancestor) {
        ancestor = ancestor.parent()?;
        climbs += 1;
    }
    let rest = candidate.strip_prefix(ancestor).ok()?;
    (climbs > 0 && !rest.as_os_str().is_empty())
        .then(|| format!("{}{}", "../".repeat(climbs), path_to_config_string(rest)))
}
