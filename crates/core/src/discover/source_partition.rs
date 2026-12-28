//! The size and generated-file filters of source discovery, and the record of
//! the boundary zones and policy files that production mode empties.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_config::{
    BannedDependencyEntry, PathMatcher, ResolvedBoundaryConfig, ResolvedConfig, Severity,
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, compile_path_glob, try_compile_matcher,
};
use fallow_types::discover::DiscoveredSymlinks;
use rustc_hash::FxHashSet;

use super::bin_scripts::BinScripts;

/// Source files, config candidates, and symlinks skipped only by production
/// exclude patterns during one walk.
#[derive(Debug, Clone, Default)]
pub struct ProductionExcludedSources {
    /// Excluded source files as `(path, size_bytes)` before size and
    /// minified-JS filtering.
    pub raw_files: Vec<(PathBuf, u64)>,
    /// Excluded non-source config candidates.
    pub config_candidates: Vec<PathBuf>,
    /// Symlinks recorded among `raw_files`.
    pub symlinks: DiscoveredSymlinks,
}

/// Shared collector for files skipped only by production exclude patterns.
pub(super) struct ExcludedWalkShared {
    files: Mutex<(Vec<SizedFile>, DiscoveredSymlinks)>,
    configs: Mutex<Vec<PathBuf>>,
}

impl ExcludedWalkShared {
    pub(super) fn new() -> Self {
        Self {
            files: Mutex::new((Vec::new(), DiscoveredSymlinks::empty_known())),
            configs: Mutex::new(Vec::new()),
        }
    }

    #[expect(clippy::expect_used, reason = "the collector lock must remain usable")]
    pub(super) fn into_sources(self) -> ProductionExcludedSources {
        let (raw_files, mut symlinks) = self.files.into_inner().expect("excluded walk lock");
        symlinks.sort();
        let config_candidates = self.configs.into_inner().expect("excluded config lock");
        ProductionExcludedSources {
            raw_files,
            config_candidates,
            symlinks,
        }
    }
}

/// Per-worker buffer for files skipped only by production exclude patterns.
pub(super) struct ExcludedWalkLocal {
    files: Vec<SizedFile>,
    symlinks: DiscoveredSymlinks,
    configs: Vec<PathBuf>,
}

impl ExcludedWalkLocal {
    pub(super) fn new() -> Self {
        Self {
            files: Vec::new(),
            symlinks: DiscoveredSymlinks::empty_known(),
            configs: Vec::new(),
        }
    }

    pub(super) fn record_entry(
        &mut self,
        entry: &ignore::DirEntry,
        is_source: bool,
        symlink_info: Option<(PathBuf, u64)>,
    ) {
        if is_source {
            let size_bytes = super::walk_types::record_source_entry_size(
                entry,
                symlink_info,
                &mut self.symlinks,
            );
            self.files.push((entry.path().to_path_buf(), size_bytes));
        } else {
            self.configs.push(entry.path().to_path_buf());
        }
    }

    #[expect(clippy::expect_used, reason = "the collector lock must remain usable")]
    pub(super) fn flush_into(&mut self, shared: &ExcludedWalkShared) {
        if !self.files.is_empty() || self.symlinks.has_symlinks() {
            let mut guard = shared.files.lock().expect("excluded walk lock");
            guard.0.append(&mut self.files);
            guard.1.merge(std::mem::take(&mut self.symlinks));
        }
        if !self.configs.is_empty() {
            shared
                .configs
                .lock()
                .expect("excluded config lock")
                .append(&mut self.configs);
        }
    }
}

/// Apply the source size and minified-JS discovery filters to `raw` without
/// recording diagnostics.
#[must_use]
pub fn filter_production_excluded_sources(
    config: &ResolvedConfig,
    raw: Vec<(PathBuf, u64)>,
) -> Vec<(PathBuf, u64)> {
    let (kept, _) = partition_by_size(raw, config.max_file_size_bytes);
    let (kept, _) = partition_minified_generated_js(kept, config.max_file_size_bytes);
    kept
}

/// A discovered file path paired with its on-disk size in bytes, as collected
/// by the parallel walker before file ids are assigned.
pub(super) type SizedFile = (PathBuf, u64);

/// What source discovery probes on production-excluded source files.
pub(super) struct ProductionExcludeProbe<'a> {
    boundaries: Option<&'a ResolvedBoundaryConfig>,
    policy_files: Vec<PathMatcher>,
    markdown: &'a fallow_config::MarkdownSources,
}

impl<'a> ProductionExcludeProbe<'a> {
    /// Build the production-excluded probe: active only in production mode and
    /// only when boundary zones or policy `files` globs exist, so other runs
    /// pay nothing.
    pub(super) fn new(config: &'a ResolvedConfig) -> Option<Self> {
        if !config.production() {
            return None;
        }
        let boundaries = (!config.boundaries.zones.is_empty()).then_some(&config.boundaries);
        let policy_files = compile_policy_file_matchers(config);
        if boundaries.is_none() && policy_files.is_empty() {
            return None;
        }
        Some(Self {
            boundaries,
            policy_files,
            markdown: &config.markdown_sources,
        })
    }

    fn matches(&self, relative: &str) -> bool {
        self.boundaries
            .is_some_and(|boundaries| boundaries.classify_zone(relative).is_some())
            || self
                .policy_files
                .iter()
                .any(|matcher| matcher.is_match(relative))
    }

    /// Return the path and size of a production-excluded source file that
    /// matches a boundary zone or policy `files` glob. The walk passes the
    /// size of a symlink target that it checked, so a dangling or outside link
    /// never reaches this method.
    pub(super) fn collect(
        &self,
        entry: &ignore::DirEntry,
        relative: &Path,
        bin_scripts: &BinScripts,
        symlink_size: Option<u64>,
    ) -> Option<SizedFile> {
        let path = entry.path();
        let is_source = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| super::SOURCE_EXTENSIONS.contains(&ext))
            || bin_scripts.admits(relative)
            || self.markdown.rule(path).is_some();
        if !is_source {
            return None;
        }
        let relative = relative.to_string_lossy().replace('\\', "/");
        if !self.matches(&relative) {
            return None;
        }
        let size = symlink_size.unwrap_or_else(|| entry.metadata().map_or(0, |meta| meta.len()));
        Some((path.to_path_buf(), size))
    }

    /// Record the zones and policy-matched paths of `candidates`, the source
    /// files that the walk dropped only because of a production pattern. A
    /// candidate counts only when it passes the size and generated-file
    /// filters that a kept file passes.
    pub(super) fn record(&self, config: &ResolvedConfig, candidates: Vec<SizedFile>) {
        let (kept, _) = partition_by_size(candidates, config.max_file_size_bytes);
        let (kept, _) = partition_minified_generated_js(kept, config.max_file_size_bytes);
        if let Some(boundaries) = self.boundaries {
            let mut zones = FxHashSet::default();
            let mut public_file_zones = FxHashSet::default();
            for (path, _) in &kept {
                let Ok(relative) = path.strip_prefix(&config.root) else {
                    continue;
                };
                let relative = relative.to_string_lossy().replace('\\', "/");
                let Some(zone) = boundaries.classify_zone(&relative) else {
                    continue;
                };
                zones.insert(zone.to_owned());
                if boundaries.is_public_file(zone, &relative) {
                    public_file_zones.insert(zone.to_owned());
                }
            }
            boundaries
                .production_excluded_zones
                .replace(zones, public_file_zones);
        }
        if !self.policy_files.is_empty() {
            let policy_paths: Vec<PathBuf> = kept
                .into_iter()
                .filter_map(|(path, _)| {
                    let relative = path.strip_prefix(&config.root).ok()?;
                    let relative = relative.to_string_lossy().replace('\\', "/");
                    self.policy_files
                        .iter()
                        .any(|matcher| matcher.is_match(&relative))
                        .then_some(path)
                })
                .collect();
            config.production_excluded_files.replace(policy_paths);
        }
    }
}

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
    raw.into_iter().partition(|(path, size)| {
        !exceeds_markdown_limit(path, *size)
            && (max_file_size_bytes.is_none_or(|limit| *size <= limit) || is_declaration_file(path))
    })
}

fn exceeds_markdown_limit(path: &Path, size: u64) -> bool {
    size > fallow_types::discover::MAX_MARKDOWN_BYTES
        && path.extension().is_some_and(|ext| ext == "md")
}

/// Return diagnostics for skipped large files and emit at most one warning for the batch.
pub(super) fn report_skipped_large_files(
    config: &ResolvedConfig,
    skipped: &[SizedFile],
) -> Vec<WorkspaceDiagnostic> {
    if skipped.is_empty() {
        return Vec::new();
    }
    let diagnostics: Vec<WorkspaceDiagnostic> = skipped
        .iter()
        .map(|(path, size_bytes)| {
            WorkspaceDiagnostic::new(
                &config.root,
                path.clone(),
                WorkspaceDiagnosticKind::SkippedLargeFile {
                    size_bytes: *size_bytes,
                },
            )
        })
        .collect();

    let mut sorted: Vec<SizedFile> = skipped.to_vec();
    sorted.sort_unstable_by_key(|f| std::cmp::Reverse(f.1));
    let count = skipped.len();
    if !config.quiet()
        && super::should_emit_note_once(format!(
            "skip::{}::{count}::{}",
            config.root.display(),
            sorted.first().map_or(0, |f| f.1)
        ))
    {
        let examples = super::walk::summarize_examples(&config.root, &sorted);
        let noun = if count == 1 { "file" } else { "files" };
        if skipped
            .iter()
            .any(|(path, size)| exceeds_markdown_limit(path, *size))
        {
            tracing::warn!(
                "fallow: skipped {count} large {noun} ({examples}). Markdown pages must be at most 1 MiB. See the workspace diagnostics for details."
            );
        } else {
            tracing::warn!(
                "fallow: skipped {count} {noun} over the max file size limit ({examples}). \
             Raise the limit with --max-file-size <MB> (or FALLOW_MAX_FILE_SIZE), or add them to ignorePatterns."
            );
        }
    }
    diagnostics
}

/// Minimum size for content-shape based minified-bundle skipping. Smaller
/// one-line files can be hand-written utilities, while multi-MB one-line JS is
/// generated output in practice.
pub(super) const MINIFIED_FILE_SKIP_BYTES: u64 = 1024 * 1024;

/// Number of bytes inspected when deciding whether a large JS file is minified.
const MINIFIED_SAMPLE_BYTES: usize = 256 * 1024;

/// A single line this long in a multi-MB JS file is treated as generated
/// minified output. This avoids parsing assets that can expand to huge ASTs.
const MINIFIED_LONG_LINE_BYTES: usize = 128 * 1024;

fn is_plain_js_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "mjs" | "cjs")
    )
}

fn has_minified_line_shape(path: &Path) -> bool {
    use std::io::Read;

    let Ok((mut file, _)) = fallow_io::read_guard::open_regular_file(path) else {
        return false;
    };
    let mut sample = vec![0; MINIFIED_SAMPLE_BYTES];
    let Ok(len) = file.read(&mut sample) else {
        return false;
    };
    sample.truncate(len);
    if sample.is_empty() {
        return false;
    }

    let mut current_line = 0usize;
    for byte in sample {
        if byte == b'\n' || byte == b'\r' {
            current_line = 0;
            continue;
        }
        current_line += 1;
        if current_line >= MINIFIED_LONG_LINE_BYTES {
            return true;
        }
    }
    false
}

pub(super) fn is_probably_minified_generated_js(path: &Path, size_bytes: u64) -> bool {
    size_bytes >= MINIFIED_FILE_SKIP_BYTES
        && is_plain_js_file(path)
        && !is_declaration_file(path)
        && has_minified_line_shape(path)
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

fn compile_policy_file_matchers(config: &ResolvedConfig) -> Vec<PathMatcher> {
    let mut seen: FxHashSet<&str> = FxHashSet::default();
    let rule_pack_globs = config
        .rule_packs
        .iter()
        .flat_map(|pack| &pack.rules)
        .filter(|rule| rule.severity != Some(Severity::Off))
        .flat_map(|rule| rule.files.iter().map(String::as_str));
    let banned_dep_globs = config
        .banned_dependencies
        .entries
        .values()
        .flat_map(|entry| match entry {
            BannedDependencyEntry::Detailed(rule) => rule.files.as_slice(),
            BannedDependencyEntry::Reason(_) => &[],
        })
        .map(String::as_str);

    rule_pack_globs
        .chain(banned_dep_globs)
        .filter(|pattern| seen.insert(pattern))
        .filter_map(|pattern| compile_path_glob(pattern).ok())
        .filter_map(|glob| try_compile_matcher(&glob).ok())
        .collect()
}
