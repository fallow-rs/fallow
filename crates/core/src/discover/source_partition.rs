//! The size and generated-file filters of source discovery, and the record of
//! the boundary zones that production mode empties.

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedBoundaryConfig, ResolvedConfig};
use rustc_hash::FxHashSet;

use super::walk::is_probably_minified_generated_js;

/// A discovered file path paired with its on-disk size in bytes, as collected
/// by the parallel walker before file ids are assigned.
pub(super) type SizedFile = (PathBuf, u64);

/// Whether a path is a TypeScript declaration file (`.d.ts`/`.d.mts`/`.d.cts`).
/// Declaration files are exempt from the per-file size skip because they are
/// reachability roots for global types: skipping a large `auto-imports.d.ts`
/// would false-flag the files whose types it provides.
pub(super) fn is_declaration_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

/// Split discovered `(path, size)` pairs into the kept set and the set skipped
/// for exceeding `max_file_size_bytes`. Declaration files are never skipped.
pub(super) fn partition_by_size(
    raw: Vec<SizedFile>,
    max_file_size_bytes: Option<u64>,
) -> (Vec<SizedFile>, Vec<SizedFile>) {
    let Some(limit) = max_file_size_bytes else {
        return (raw, Vec::new());
    };
    raw.into_iter()
        .partition(|(path, size)| *size <= limit || is_declaration_file(path))
}

/// Split discovered `(path, size)` pairs into files kept for parsing and files
/// skipped because they look like generated minified JavaScript.
pub(super) fn partition_minified_generated_js(
    raw: Vec<SizedFile>,
    max_file_size_bytes: Option<u64>,
) -> (Vec<SizedFile>, Vec<SizedFile>) {
    if max_file_size_bytes.is_none() {
        return (raw, Vec::new());
    }
    raw.into_iter()
        .partition(|(path, size)| !is_probably_minified_generated_js(path, *size))
}

/// The boundaries to record excluded zone files for: only in production mode
/// and only when the config has zones, so other runs pay nothing.
pub(super) fn excluded_zone_probe(config: &ResolvedConfig) -> Option<&ResolvedBoundaryConfig> {
    (config.production() && !config.boundaries.zones.is_empty()).then_some(&config.boundaries)
}

/// The path and size of a production-excluded source file that a zone of
/// `boundaries` holds. The walk passes it the size of a symlink target that it
/// checked, so a dangling or outside link never reaches this function.
pub(super) fn excluded_zone_file(
    boundaries: Option<&ResolvedBoundaryConfig>,
    entry: &ignore::DirEntry,
    relative: &Path,
    symlink_size: Option<u64>,
) -> Option<SizedFile> {
    let boundaries = boundaries?;
    let path = entry.path();
    let is_source = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| super::SOURCE_EXTENSIONS.contains(&ext));
    if !is_source {
        return None;
    }
    let relative = relative.to_string_lossy().replace('\\', "/");
    boundaries.classify_zone(&relative)?;
    let size = symlink_size.unwrap_or_else(|| entry.metadata().map_or(0, |meta| meta.len()));
    Some((path.to_path_buf(), size))
}

/// Record the zones of `candidates`, the source files that the walk dropped
/// only because of a production pattern. A candidate counts only when it
/// passes the size and generated-file filters that a kept file passes.
pub(super) fn record_excluded_zones(
    config: &ResolvedConfig,
    boundaries: &ResolvedBoundaryConfig,
    candidates: Vec<SizedFile>,
) {
    let (kept, _) = partition_by_size(candidates, config.max_file_size_bytes);
    let (kept, _) = partition_minified_generated_js(kept, config.max_file_size_bytes);
    let zones: FxHashSet<String> = kept
        .iter()
        .filter_map(|(path, _)| {
            let relative = path.strip_prefix(&config.root).ok()?;
            let relative = relative.to_string_lossy().replace('\\', "/");
            boundaries.classify_zone(&relative).map(str::to_owned)
        })
        .collect();
    boundaries.production_excluded_zones.replace(zones);
}
