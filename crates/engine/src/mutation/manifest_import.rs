//! The check for a module that imports the root `package.json`.
//!
//! The result cache key hashes only the fields of the root manifest that a
//! test run can read. A module that imports the manifest can read each
//! field, for example the `version` that a CLI prints, so the key then
//! hashes the full file. The module graph has no node for a JSON file, so
//! the reach of a test file does not hold the manifest.

use rustc_hash::FxHashSet;

use super::MutationPlanInputs;
use crate::module_graph::relative_key_path;

/// The name of the manifest at the root.
const MANIFEST: &str = "package.json";

/// True when a module of `files` (lists of root-relative paths) imports, re-exports,
/// requires or dynamically imports the root manifest. A relative specifier
/// counts when it resolves to the root manifest. A bare or aliased specifier
/// counts when its last segment is `package.json`, because an alias or a
/// self-reference can point at the root manifest.
pub(super) fn imports_root_manifest(
    inputs: &MutationPlanInputs<'_>,
    files: [&[String]; 3],
) -> bool {
    let files: FxHashSet<&str> = files.into_iter().flatten().map(String::as_str).collect();
    let root = inputs.root;
    let nodes = inputs.graph.as_graph().modules();
    inputs.modules.iter().any(|module| {
        let Some(node) = nodes.get(module.file_id.0 as usize) else {
            return false;
        };
        let path = relative_key_path(&node.path, root);
        if !files.contains(path.as_str()) {
            return false;
        }
        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        module
            .imports
            .iter()
            .map(|import| import.source.as_str())
            .chain(module.re_exports.iter().map(|re| re.source.as_str()))
            .chain(
                module
                    .dynamic_imports
                    .iter()
                    .map(|dynamic| dynamic.source.as_str()),
            )
            .chain(
                module
                    .require_calls
                    .iter()
                    .map(|require| require.source.as_str()),
            )
            .any(|source| names_root_manifest(dir, source))
    })
}

/// True when `source`, imported from the root-relative folder `dir`, can
/// name the root manifest.
fn names_root_manifest(dir: &str, source: &str) -> bool {
    let source = source.split(['?', '#']).next().unwrap_or(source);
    if !(source.starts_with("./") || source.starts_with("../")) {
        return source.rsplit('/').next() == Some(MANIFEST);
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return false;
                }
            }
            part => parts.push(part),
        }
    }
    parts == [MANIFEST]
}

#[cfg(test)]
mod tests {
    use super::names_root_manifest;

    #[test]
    fn a_relative_specifier_counts_only_for_the_root_manifest() {
        assert!(names_root_manifest("src", "../package.json"));
        assert!(names_root_manifest("", "./package.json"));
        assert!(names_root_manifest("src/cli", "../../package.json"));
        assert!(names_root_manifest("src", "./../package.json?raw"));
        assert!(!names_root_manifest("packages/a/src", "../package.json"));
        assert!(!names_root_manifest("src", "../../package.json"));
        assert!(!names_root_manifest("src", "../data.json"));
    }

    #[test]
    fn a_bare_specifier_of_a_manifest_counts() {
        assert!(names_root_manifest("src", "my-cli/package.json"));
        assert!(names_root_manifest("src", "@/package.json"));
        assert!(!names_root_manifest("src", "my-cli"));
        assert!(!names_root_manifest("src", "#version"));
    }
}
