//! The size and generated-file filters of source discovery, and the record of
//! the boundary zones and policy files that production mode empties.

use std::path::{Path, PathBuf};

use fallow_config::{
    BannedDependencyEntry, PathMatcher, ResolvedBoundaryConfig, ResolvedConfig, Severity,
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, compile_path_glob, try_compile_matcher,
};
use rustc_hash::FxHashSet;

use super::bin_scripts::BinScripts;
use super::walk::is_probably_minified_generated_js;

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
