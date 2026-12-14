//! Identify V8 inputs before the engine selects a coverage reader.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Cheap shape probe: a V8 dump is an object whose `result` is an array.
#[derive(Deserialize)]
struct V8DumpProbe {
    result: Option<Vec<serde::de::IgnoredAny>>,
}

/// Whether `json` has the top-level shape of a V8 coverage dump.
pub(in crate::health) fn is_v8_dump(json: &str) -> bool {
    serde_json::from_str::<V8DumpProbe>(json).is_ok_and(|probe| probe.result.is_some())
}

/// The `*.json` files of a directory, sorted for a deterministic merge order.
/// An entry below `project_root` that resolves outside it, such as a
/// committed link, is skipped.
pub(in crate::health) fn dump_files_in(
    dir: &Path,
    project_root: Option<&Path>,
) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("failed to read coverage directory {}: {e}", dir.display()))?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json") && path.is_file())
        .filter(|path| !crate::health::coverage_input::leaves_the_root(project_root, path))
        .collect();
    files.sort();
    Ok(files)
}
