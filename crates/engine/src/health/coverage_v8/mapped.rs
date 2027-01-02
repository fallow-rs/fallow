//! Source-mapped V8 scripts: code that a loader or bundler transpiled
//! (`tsx`, `ts-node`, esbuild, webpack) before V8 compiled it.
//!
//! Node records the source map of such a script in the dump's
//! `source-map-cache`, together with the line lengths of the generated code,
//! but not the generated code itself. So the mapping runs in reverse: the
//! statements come from the original file on disk, each statement start maps
//! to a generated position through the source map, and the line lengths turn
//! that position into the offset that the V8 ranges use.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oxc_coverage_instrument::{FileCoverage, Position, V8FunctionCoverage};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use srcmap_sourcemap::{Bias, SourceMap};

use super::source_map_cache::{SourceMapCacheEntry, is_virtual_source, resolve_original_source};
use super::{
    FileCounts, Files, Run, RunsByBase, V8ScriptScope, merge_file, project_path, read_source,
    rebase_path, shift_first_line_columns,
};

struct RangeSet<'a> {
    run: &'a Run,
    counts: RangeCounts,
}

struct ResolvedSource {
    index: u32,
    path: PathBuf,
    already_rebased: bool,
}

/// The generated side of a source-mapped script.
pub(super) struct GeneratedScript {
    map: SourceMap,
    /// UTF-16 offset of every generated line start.
    line_starts: Vec<u32>,
    /// UTF-16 length of the generated code.
    generated_len: u32,
}

impl GeneratedScript {
    pub(super) fn parse(entry: &SourceMapCacheEntry) -> Option<Self> {
        if entry.line_lengths.is_empty() {
            return None;
        }
        let map = entry.parse_map(None)?;
        let mut line_starts = Vec::with_capacity(entry.line_lengths.len());
        let mut offset = 0u32;
        for length in &entry.line_lengths {
            line_starts.push(offset);
            // Node measures each line without its terminator and assumes one
            // unit per line break.
            offset = offset.saturating_add(*length).saturating_add(1);
        }
        let generated_len = offset.saturating_sub(1);
        Some(Self {
            map,
            line_starts,
            generated_len,
        })
    }

    /// The sources of the map as file paths. A relative source resolves
    /// against the directory of the external map, or of the generated script
    /// when the entry names no map. A virtual `webpack://` or `vite://`
    /// source resolves to the first existing file in that directory or one
    /// of its ancestors, up to the project root `root`. Remote sources are
    /// left out.
    #[cfg(test)]
    pub(super) fn source_paths(
        &self,
        base_dir: Option<&Path>,
        root: Option<&Path>,
    ) -> Vec<(u32, PathBuf)> {
        self.resolved_sources(base_dir, None, root)
            .into_iter()
            .map(|source| (source.index, source.path))
            .collect()
    }

    fn resolved_sources(
        &self,
        base_dir: Option<&Path>,
        rebased_base: Option<&Path>,
        root: Option<&Path>,
    ) -> Vec<ResolvedSource> {
        self.map
            .sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                let virtual_source = is_virtual_source(source);
                let path = if virtual_source {
                    // Try the recorded base first when it is already inside
                    // `root` (e.g. a monorepo package below a shared ancestor
                    // `coverage_root`), then fall back to the rebased base.
                    resolve_original_source(source, base_dir, root)
                        .or_else(|| resolve_original_source(source, rebased_base, root))?
                } else {
                    resolve_original_source(source, base_dir, root)?
                };
                Some(ResolvedSource {
                    index: u32::try_from(index).ok()?,
                    path,
                    already_rebased: virtual_source,
                })
            })
            .collect()
    }

    /// Each worker owns the parsed map and its lazy reverse index.
    pub(super) fn collect_counts(
        &self,
        groups: RunsByBase,
        scope: &V8ScriptScope<'_>,
        files: &mut Files,
    ) {
        let mut source_name_counts = FxHashMap::<&str, usize>::default();
        for source in &self.map.sources {
            *source_name_counts.entry(source.as_str()).or_default() += 1;
        }
        for (base, mut runs) in groups {
            // A direct match can exclude a run for one original source only.
            // Combine only runs that make the same choice for every source.
            runs.dedup_by(|next, total| {
                next.direct == total.direct
                    && next.url == total.url
                    && Arc::get_mut(total)
                        .is_some_and(|run| add_matching_ranges(&mut run.functions, &next.functions))
            });
            let generated_len = self.generated_len;
            let ranges: Vec<_> = runs
                .par_iter()
                .filter(|run| super::module_range_end(&run.functions) == Some(generated_len))
                .map(|run| RangeSet {
                    run,
                    counts: RangeCounts::new(&run.functions),
                })
                .collect();
            if ranges.is_empty() {
                continue;
            }
            let rebased_base = base
                .as_deref()
                .and_then(|dir| rebase_path(dir, scope.coverage_root?, scope.project_root?));
            let mut by_path = FxHashMap::<PathBuf, Vec<u32>>::default();
            for resolved in
                self.resolved_sources(base.as_deref(), rebased_base.as_deref(), scope.project_root)
            {
                let Some(path) = project_path(&resolved.path, resolved.already_rebased, scope)
                else {
                    continue;
                };
                by_path.entry(path).or_default().push(resolved.index);
            }
            // Only the source text and offsets can cross worker boundaries.
            // Keep the map and its lazy reverse index on this worker.
            let contents = &self.map.sources_content;
            let originals: Vec<_> = by_path
                .into_par_iter()
                .filter_map(|(path, indices)| Original::read(path, indices, contents, &ranges))
                .collect();
            for mut original in originals {
                let lookup = SourceLookup::new(self, &original.indices, &source_name_counts);
                let unmapped = apply_counts(&mut original.coverage, &lookup, &original.views);
                if original.bom {
                    shift_first_line_columns(&mut original.coverage);
                }
                merge_file(
                    files,
                    original.path,
                    FileCounts {
                        coverage: original.coverage,
                        unmapped,
                    },
                );
            }
        }
    }
}

enum SourceLookup<'a> {
    Unique {
        script: &'a GeneratedScript,
        source: &'a str,
    },
    Indexed {
        line_starts: &'a [u32],
        /// Sorted `(original_line, original_column, generated_line, generated_column)`
        /// entries for the active source indices.
        entries: Vec<(u32, u32, u32, u32)>,
    },
}

impl<'a> SourceLookup<'a> {
    fn new(
        script: &'a GeneratedScript,
        indices: &[u32],
        source_name_counts: &FxHashMap<&str, usize>,
    ) -> Self {
        if let &[index] = indices {
            let source = script.map.source(index);
            if source_name_counts.get(source).copied() == Some(1) {
                return Self::Unique { script, source };
            }
        }
        let mut entries: Vec<(u32, u32, u32, u32)> = script
            .map
            .all_mappings()
            .iter()
            .filter(|m| m.source != u32::MAX && indices.binary_search(&m.source).is_ok())
            .map(|m| {
                (
                    m.original_line,
                    m.original_column,
                    m.generated_line,
                    m.generated_column,
                )
            })
            .collect();
        entries.sort_unstable();
        Self::Indexed {
            line_starts: &script.line_starts,
            entries,
        }
    }

    /// The generated UTF-16 offset of an original Istanbul position (1-based
    /// line, 0-based UTF-16 column), using GLB then LUB on the same line.
    fn generated_offset(&self, position: &Position) -> Option<u32> {
        let line = position.line.checked_sub(1)?;
        let (gen_line, gen_col) = match self {
            Self::Unique { script, source } => {
                let generated = script
                    .map
                    .generated_position_for(source, line, position.column)
                    .or_else(|| {
                        script.map.generated_position_for_with_bias(
                            source,
                            line,
                            position.column,
                            Bias::LeastUpperBound,
                        )
                    })?;
                (generated.line, generated.column)
            }
            Self::Indexed { entries, .. } => lookup_glb(entries, line, position.column)
                .or_else(|| lookup_lub(entries, line, position.column))?,
        };
        self.offset_of(gen_line, gen_col)
    }

    /// The generated UTF-16 offset of the first mapping in `[start, end_exclusive)`,
    /// searching across lines so multi-line parameter lists without a trailing
    /// mapping on the opening line still resolve without snapping backwards.
    fn generated_offset_lub_in_range(
        &self,
        start: &Position,
        end_exclusive: &Position,
    ) -> Option<u32> {
        let start_line = start.line.checked_sub(1)?;
        let end_line = end_exclusive.line.checked_sub(1)?;
        if (start_line, start.column) >= (end_line, end_exclusive.column) {
            return None;
        }
        let (gen_line, gen_col) = match self {
            Self::Unique { script, source } => {
                let mut found = None;
                for line in start_line..=end_line {
                    if line == end_line && end_exclusive.column == 0 && line > start_line {
                        break;
                    }
                    let col = if line == start_line { start.column } else { 0 };
                    if let Some(generated) = script.map.generated_position_for_with_bias(
                        source,
                        line,
                        col,
                        Bias::LeastUpperBound,
                    ) {
                        found = Some((generated.line, generated.column));
                        break;
                    }
                }
                found?
            }
            Self::Indexed { entries, .. } => lookup_lub_in_range(
                entries,
                (start_line, start.column),
                (end_line, end_exclusive.column),
            )?,
        };
        self.offset_of(gen_line, gen_col)
    }

    fn offset_of(&self, gen_line: u32, gen_col: u32) -> Option<u32> {
        let line_starts = match self {
            Self::Unique { script, .. } => script.line_starts.as_slice(),
            Self::Indexed { line_starts, .. } => line_starts,
        };
        let line_start = *line_starts.get(gen_line as usize)?;
        Some(line_start.saturating_add(gen_col))
    }
}

fn lookup_glb(entries: &[(u32, u32, u32, u32)], line: u32, column: u32) -> Option<(u32, u32)> {
    let idx = entries
        .partition_point(|&(orig_line, orig_col, _, _)| (orig_line, orig_col) < (line, column));
    if let Some(&(orig_line, orig_col, gen_line, gen_col)) = entries.get(idx)
        && orig_line == line
        && orig_col == column
    {
        return Some((gen_line, gen_col));
    }
    let &(orig_line, _, gen_line, gen_col) = entries.get(idx.checked_sub(1)?)?;
    (orig_line == line).then_some((gen_line, gen_col))
}

fn lookup_lub(entries: &[(u32, u32, u32, u32)], line: u32, column: u32) -> Option<(u32, u32)> {
    let idx = entries
        .partition_point(|&(orig_line, orig_col, _, _)| (orig_line, orig_col) < (line, column));
    let &(orig_line, orig_col, gen_line, gen_col) = entries.get(idx)?;
    if orig_line != line {
        return None;
    }
    if orig_col == column {
        let mut last = idx;
        while let Some(&(next_line, next_col, _, _)) = entries.get(last + 1) {
            if next_line != line || next_col != column {
                break;
            }
            last += 1;
        }
        let &(_, _, last_gen_line, last_gen_col) = &entries[last];
        return Some((last_gen_line, last_gen_col));
    }
    Some((gen_line, gen_col))
}

fn lookup_lub_in_range(
    entries: &[(u32, u32, u32, u32)],
    start: (u32, u32),
    end_exclusive: (u32, u32),
) -> Option<(u32, u32)> {
    let idx = entries.partition_point(|&(orig_line, orig_col, _, _)| (orig_line, orig_col) < start);
    let &(orig_line, orig_col, gen_line, gen_col) = entries.get(idx)?;
    if (orig_line, orig_col) >= end_exclusive {
        return None;
    }
    if (orig_line, orig_col) == start {
        let mut last = idx;
        while let Some(&(next_line, next_col, _, _)) = entries.get(last + 1) {
            if (next_line, next_col) != start {
                break;
            }
            last += 1;
        }
        let &(_, _, last_gen_line, last_gen_col) = &entries[last];
        return Some((last_gen_line, last_gen_col));
    }
    Some((gen_line, gen_col))
}

type PosKey = (u32, u32);

#[derive(Clone, Copy)]
struct FnSpan {
    idx: usize,
    start: PosKey,
    end: PosKey,
}

fn pos_key(position: &Position) -> PosKey {
    (position.line, position.column)
}

fn sum_views(views: &[&RangeCounts], offset: u32) -> u32 {
    views
        .iter()
        .fold(0u32, |acc, view| acc.saturating_add(view.at(offset)))
}

/// Assign each mapped statement (sorted by start position) to its innermost
/// enclosing function in a single sweep, recording the first mapped statement
/// count for each function.
fn assign_first_statements(
    fn_order: &[FnSpan],
    mapped_statements: &[(PosKey, u32)],
    fn_count: usize,
) -> Vec<Option<u32>> {
    let mut first_stmt = vec![None; fn_count];
    if fn_count == 0 || mapped_statements.is_empty() {
        return first_stmt;
    }
    let mut pending = fn_order.iter().copied().peekable();
    let mut active: Vec<FnSpan> = Vec::new();
    for &(stmt_pos, stmt_count) in mapped_statements {
        while active.last().is_some_and(|span| span.end <= stmt_pos) {
            active.pop();
        }
        while let Some(&span) = pending.peek() {
            if span.start > stmt_pos {
                break;
            }
            pending.next();
            if span.end <= stmt_pos {
                continue;
            }
            active.push(span);
        }
        let Some(&top) = active.last() else {
            continue;
        };
        for &span in active.iter().rev() {
            if span.start != top.start || span.end != top.end {
                break;
            }
            first_stmt[span.idx].get_or_insert(stmt_count);
        }
    }
    first_stmt
}

/// Fill the statement and function counts of `coverage`, built from the
/// original source, from the ranges of the generated script. Returns the
/// statement ids that have no generated code, such as a statement that a
/// transpiler removed.
fn apply_counts(
    coverage: &mut FileCoverage,
    lookup: &SourceLookup<'_>,
    views: &[&RangeCounts],
) -> FxHashSet<String> {
    let count_at = |position: &Position| -> Option<u32> {
        Some(sum_views(views, lookup.generated_offset(position)?))
    };

    let mut unmapped = FxHashSet::default();
    let mut mapped_statements = Vec::with_capacity(coverage.statement_map.len());

    for (id, location) in &coverage.statement_map {
        match count_at(&location.start) {
            Some(count) => {
                if let Some(slot) = coverage.s.get_mut(id) {
                    *slot = count;
                }
                mapped_statements.push((pos_key(&location.start), count));
            }
            None => {
                unmapped.insert(id.clone());
            }
        }
    }
    mapped_statements.sort_unstable_by_key(|&(pos, _)| pos);

    let fn_entries: Vec<_> = coverage
        .fn_map
        .iter()
        .map(|(id, entry)| (id.as_str(), entry))
        .collect();
    let mut fn_order: Vec<FnSpan> = fn_entries
        .iter()
        .enumerate()
        .map(|(idx, (_, entry))| FnSpan {
            idx,
            start: pos_key(&entry.loc.start),
            end: pos_key(&entry.loc.end),
        })
        .collect();
    fn_order.sort_unstable_by_key(|span| (span.start, std::cmp::Reverse(span.end), span.idx));

    let first_stmt = assign_first_statements(&fn_order, &mapped_statements, fn_entries.len());

    let mut by_decl_start: FxHashMap<PosKey, Vec<usize>> = FxHashMap::default();
    for (idx, (_, entry)) in fn_entries.iter().enumerate() {
        by_decl_start
            .entry(pos_key(&entry.decl.start))
            .or_default()
            .push(idx);
    }

    // Visit functions innermost-first so a curried outer arrow can fall back
    // to its nested expression-body child's attributed hit count.
    let mut fn_counts = vec![0u32; fn_entries.len()];
    for &span in fn_order.iter().rev() {
        let (_, entry) = fn_entries[span.idx];
        let nested_body_child = by_decl_start
            .get(&span.start)
            .and_then(|ids| ids.iter().copied().find(|&other| other != span.idx));
        let count = if let Some(child_idx) = nested_body_child {
            let (_, child) = fn_entries[child_idx];
            let outer_offset =
                lookup.generated_offset_lub_in_range(&entry.decl.start, &child.decl.start);
            let inner_offset =
                lookup.generated_offset_lub_in_range(&child.decl.start, &child.loc.end);
            let child_hits = fn_counts[child_idx];
            match (outer_offset, inner_offset) {
                (Some(outer), None) => Some(sum_views(views, outer)),
                (Some(outer), Some(inner)) if outer < inner => Some(sum_views(views, outer)),
                _ => (child_hits > 0).then_some(child_hits),
            }
        } else {
            first_stmt[span.idx].or_else(|| count_at(&entry.loc.start))
        };
        fn_counts[span.idx] = count.unwrap_or(0);
    }

    for ((id, _), hits) in fn_entries.into_iter().zip(fn_counts) {
        if let Some(slot) = coverage.f.get_mut(id) {
            *slot = hits;
        }
    }
    unmapped
}

struct Original<'a> {
    path: PathBuf,
    indices: Vec<u32>,
    coverage: FileCoverage,
    views: Vec<&'a RangeCounts>,
    bom: bool,
}

impl<'a> Original<'a> {
    fn read(
        path: PathBuf,
        indices: Vec<u32>,
        contents: &[Option<String>],
        ranges: &'a [RangeSet<'_>],
    ) -> Option<Self> {
        let text = read_source(&path)?;
        let source = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        let indices: Vec<u32> = indices
            .into_iter()
            .filter(|&index| {
                let embedded = contents.get(index as usize).and_then(Option::as_deref);
                embedded.is_none_or(|s| s.strip_prefix('\u{FEFF}').unwrap_or(s) == source)
            })
            .collect();
        if indices.is_empty() {
            return None;
        }
        let bom = source.len() != text.len();
        let len = std::cell::LazyCell::new(|| {
            u32::try_from(source.encode_utf16().count()).unwrap_or(u32::MAX)
        });
        let views: Vec<_> = ranges
            .iter()
            .filter(|set| {
                set.run.direct.as_ref() != Some(&path)
                    || super::direct::offset(set.run, *len, bom).is_none()
            })
            .map(|set| &set.counts)
            .collect();
        if views.is_empty() {
            return None;
        }
        let coverage =
            oxc_coverage_instrument::v8_to_istanbul(source, &path.to_string_lossy(), &[], 0)
                .ok()?;
        Some(Self {
            path,
            indices,
            coverage,
            views,
            bom,
        })
    }
}

/// Equal ranges in the same order select the same winner at every offset,
/// including ties. Check the whole layout before updating any counts.
fn add_matching_ranges(total: &mut [V8FunctionCoverage], next: &[V8FunctionCoverage]) -> bool {
    let bounds =
        |range: &oxc_coverage_instrument::V8CoverageRange| (range.start_offset, range.end_offset);
    if total.len() != next.len()
        || total
            .iter()
            .zip(next)
            .any(|(a, b)| a.ranges.iter().map(bounds).ne(b.ranges.iter().map(bounds)))
    {
        return false;
    }
    for (a, b) in total.iter_mut().zip(next) {
        for (x, y) in a.ranges.iter_mut().zip(&b.ranges) {
            x.count = x.count.saturating_add(y.count);
        }
    }
    true
}

/// The hit count changes only at a range boundary. Record the count at
/// each boundary once, even when the dumps have different ranges.
struct RangeCounts(Vec<(u32, u32)>);

impl RangeCounts {
    fn new(functions: &[V8FunctionCoverage]) -> Self {
        let mut events = Vec::new();
        for (func_index, function) in functions.iter().enumerate() {
            for (range_index, range) in function.ranges.iter().enumerate() {
                if range.start_offset >= range.end_offset {
                    continue;
                }
                // Narrowest range wins; on equal width, a later (more specific)
                // function beats an earlier module wrapper, while within one
                // function input order wins.
                let key = (
                    range.end_offset - range.start_offset,
                    std::cmp::Reverse(func_index),
                    range_index,
                    range.count,
                );
                events.push((range.start_offset, true, key));
                events.push((range.end_offset, false, key));
            }
        }
        events.sort_unstable_by_key(|event| event.0);
        let mut active = BTreeSet::new();
        let mut counts = Vec::new();
        for boundary in events.chunk_by(|a, b| a.0 == b.0) {
            for &(_, start, key) in boundary {
                if start {
                    active.insert(key);
                } else {
                    active.remove(&key);
                }
            }
            let count = active.first().map_or(0, |key| key.3);
            counts.push((boundary[0].0, count));
        }
        Self(counts)
    }

    fn at(&self, offset: u32) -> u32 {
        let end = self.0.partition_point(|(start, _)| *start <= offset);
        self.0[..end].last().map_or(0, |&(_, count)| count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_coverage_instrument::V8CoverageRange;

    #[test]
    fn line_lengths_give_line_starts_and_length() {
        let entry = SourceMapCacheEntry {
            url: None,
            line_lengths: vec![10, 0, 5],
            data: serde_json::json!({ "version": 3, "sources": [], "mappings": "" }),
        };
        let script = GeneratedScript::parse(&entry).unwrap();
        assert_eq!(script.line_starts, vec![0, 11, 12]);
        assert_eq!(script.generated_len, 17);
    }

    fn indexed_entry(offset_line: u32, line_lengths: Vec<u32>) -> SourceMapCacheEntry {
        SourceMapCacheEntry {
            url: None,
            line_lengths,
            data: serde_json::json!({
                "version": 3,
                "sections": [{
                    "offset": { "line": offset_line, "column": 0 },
                    "map": { "version": 3, "sources": ["a.js"], "names": [], "mappings": "AAAA" }
                }]
            }),
        }
    }

    #[test]
    fn a_section_past_the_generated_lines_is_not_parsed() {
        // The map parser sizes its line table from the largest generated
        // line, so this one-line script would cost a table of 2^24 lines.
        assert!(GeneratedScript::parse(&indexed_entry((1 << 24) - 1, vec![1])).is_none());
        assert!(GeneratedScript::parse(&indexed_entry(2, vec![1, 1])).is_none());
        assert!(GeneratedScript::parse(&indexed_entry(1, vec![1, 1])).is_some());

        // With no line lengths, the lines of the generated text count.
        let entry = indexed_entry(2, Vec::new());
        assert!(entry.parse_map(None).is_none());
        assert!(entry.parse_map(Some("a\r\nb\u{2028}c")).is_some());
        assert!(entry.parse_map(Some("a\nb")).is_none());
    }

    #[test]
    fn virtual_webpack_sources_resolve_from_an_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("dist")).unwrap();
        std::fs::write(dir.path().join("src/a.ts"), "export const a = 1;\n").unwrap();
        let entry = SourceMapCacheEntry {
            url: None,
            line_lengths: vec![1],
            data: serde_json::json!({
                "version": 3,
                "sources": ["webpack://app/./src/a.ts", "webpack://app/./src/missing.ts"],
                "mappings": ""
            }),
        };
        let script = GeneratedScript::parse(&entry).unwrap();
        let bundle = url::Url::from_file_path(dir.path().join("dist/bundle.js")).unwrap();
        let base = crate::source_map_cache::source_map_base_dir(bundle.as_str(), None);
        let paths = script.source_paths(base.as_deref(), Some(dir.path()));
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].0, 0);
        assert!(paths[0].1.ends_with(Path::new("src/a.ts")));
    }

    #[test]
    fn sources_resolve_against_the_script_directory() {
        let dir = if cfg!(windows) {
            "file:///C:/p/dist/"
        } else {
            "file:///p/dist/"
        };
        let entry = SourceMapCacheEntry {
            url: None,
            line_lengths: vec![1],
            data: serde_json::json!({
                "version": 3,
                "sources": ["../src/a.ts", "webpack://app/./b.ts"],
                "mappings": ""
            }),
        };
        let script = GeneratedScript::parse(&entry).unwrap();
        let base = crate::source_map_cache::source_map_base_dir(&format!("{dir}bundle.js"), None);
        let paths = script.source_paths(base.as_deref(), None);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].0, 0);
        assert!(paths[0].1.ends_with(Path::new("dist/../src/a.ts")));
    }

    #[test]
    fn matching_ranges_add_counts_only_after_the_last_boundary_agrees() {
        let mut total = [V8FunctionCoverage {
            function_name: String::new(),
            is_block_coverage: true,
            ranges: vec![
                V8CoverageRange {
                    start_offset: 0,
                    end_offset: 100,
                    count: 2,
                },
                V8CoverageRange {
                    start_offset: 40,
                    end_offset: 60,
                    count: 0,
                },
            ],
        }];
        let mut next = total.clone();
        next[0].ranges[0].count = u32::MAX;
        next[0].ranges[1].count = 3;
        next[0].ranges[1].end_offset = 61;
        assert!(!add_matching_ranges(&mut total, &next));
        assert_eq!(total[0].ranges[0].count, 2);
        next[0].ranges[1].end_offset = 60;
        assert!(add_matching_ranges(&mut total, &next));
        let counts = RangeCounts::new(&total);
        assert_eq!(counts.at(39), u32::MAX);
        assert_eq!(counts.at(40), 3);
        assert_eq!(counts.at(60), u32::MAX);
    }

    #[test]
    fn smallest_range_wins() {
        let ranges = RangeCounts::new(&[V8FunctionCoverage {
            function_name: String::new(),
            is_block_coverage: true,
            ranges: vec![
                V8CoverageRange {
                    start_offset: 0,
                    end_offset: 100,
                    count: 1,
                },
                V8CoverageRange {
                    start_offset: 40,
                    end_offset: 60,
                    count: 0,
                },
                V8CoverageRange {
                    start_offset: 40,
                    end_offset: 60,
                    count: 7,
                },
            ],
        }]);
        assert_eq!(ranges.at(10), 1);
        assert_eq!(ranges.at(50), 0);
        assert_eq!(ranges.at(60), 1);
        assert_eq!(ranges.at(100), 0);
    }

    #[test]
    fn empty_line_lengths_entry_is_rejected() {
        let entry = SourceMapCacheEntry {
            url: None,
            line_lengths: Vec::new(),
            data: serde_json::json!({ "version": 3, "sources": ["a.ts"], "mappings": "AAAA" }),
        };
        assert!(GeneratedScript::parse(&entry).is_none());
    }

    #[test]
    fn equal_width_later_function_beats_earlier_module_wrapper() {
        let ranges = RangeCounts::new(&[
            V8FunctionCoverage {
                function_name: String::new(),
                is_block_coverage: true,
                ranges: vec![V8CoverageRange {
                    start_offset: 0,
                    end_offset: 100,
                    count: 1,
                }],
            },
            V8FunctionCoverage {
                function_name: "unused".to_string(),
                is_block_coverage: true,
                ranges: vec![V8CoverageRange {
                    start_offset: 0,
                    end_offset: 100,
                    count: 0,
                }],
            },
        ]);
        assert_eq!(ranges.at(0), 0);
        assert_eq!(ranges.at(50), 0);
    }
}
