//! The packages that a project declares, and where they are installed.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The dependency names of the `package.json` in `package_dir`.
pub(super) fn declared_dependencies(package_dir: &Path, root: &Path) -> Vec<String> {
    let Some(manifest) = read_json(root, &package_dir.join("package.json")) else {
        return Vec::new();
    };
    ["dependencies", "devDependencies", "optionalDependencies"]
        .iter()
        .filter_map(|section| manifest.get(section).and_then(Value::as_object))
        .flat_map(|section| section.keys().cloned())
        .collect()
}

/// The folder of `package` in the nearest `node_modules` at or above
/// `package_dir`, up to the project root.
pub(super) fn installed_package_dir(
    package_dir: &Path,
    root: &Path,
    package: &str,
) -> Option<PathBuf> {
    let mut current = Some(package_dir);
    while let Some(dir) = current {
        let candidate = dir.join("node_modules").join(package);
        if crate::discover::project_read::is_probed_file_if_cached(&candidate.join("package.json"))
        {
            return Some(candidate);
        }
        if dir == root || !dir.starts_with(root) {
            return None;
        }
        current = dir.parent();
    }
    None
}

/// The JSON of the project file `path`, or `None` when it is missing, does
/// not parse, or resolves outside the read scope of `root`.
pub(super) fn read_json(root: &Path, path: &Path) -> Option<Value> {
    serde_json::from_str(&crate::discover::project_read::read_project_file(
        root, path,
    )?)
    .ok()
}
