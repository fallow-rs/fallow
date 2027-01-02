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

use oxc_coverage_instrument::{FileCoverage, Location, Position, V8FunctionCoverage};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use srcmap_sourcemap::{Bias, SourceMap};

use super::source_map_cache::{SourceMapCacheEntry, resolve_original_source};
use super::{
    FileCounts, Files, Run, RunsByBase, V8ScriptScope, merge_file, project_path, read_source,
    shift_first_line_columns,
};

struct RangeSet<'a> {
    run: &'a Run,
    counts: RangeCounts,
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
    pub(super) fn source_paths(
        &self,
        base_dir: Option<&Path>,
        root: Option<&Path>,
    ) -> Vec<(u32, PathBuf)> {
        self.map
            .sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                let path = resolve_original_source(source, base_dir, root)?;
                Some((u32::try_from(index).ok()?, path))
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
            // Only the source text and offsets can cross worker boundaries.
            // Keep the map and its lazy reverse index on this worker.
            let contents = &self.map.sources_content;
            let originals: Vec<_> = self
                .source_paths(base.as_deref(), scope.project_root)
                .into_par_iter()
                .filter_map(|(index, source)| {
                    let path = project_path(&source, scope)?;
                    let embedded = contents.get(index as usize).and_then(Option::as_deref);
                    Original::read(path, index, embedded, &ranges)
                })
                .collect();
            for mut original in originals {
                let unmapped = self.apply(&mut original.coverage, original.index, &original.views);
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

    /// Fill the statement and function counts of `coverage`, built from the
    /// original source, from the ranges of the generated script. Returns the
    /// statement ids that have no generated code, such as a statement that a
    /// transpiler removed.
    fn apply(
        &self,
        coverage: &mut FileCoverage,
        source_index: u32,
        views: &[&RangeCounts],
    ) -> FxHashSet<String> {
        let source = self.map.source(source_index);
        let count_at = |position: &Position| -> Option<u32> {
            let offset = self.generated_offset(source, position)?;
            Some(views.iter().fold(0u32, |total, ranges| {
                total.saturating_add(ranges.at(offset))
            }))
        };

        let mut unmapped = FxHashSet::default();

        for (id, location) in &coverage.statement_map {
            match count_at(&location.start) {
                Some(count) => {
                    if let Some(slot) = coverage.s.get_mut(id) {
                        *slot = count;
                    }
                }
                None => {
                    unmapped.insert(id.clone());
                }
            }
        }
        // A function start without a mapping takes the count of its first
        // mapped statement, so a function that ran does not report zero.
        for (id, entry) in &coverage.fn_map {
            let count = count_at(&entry.loc.start).or_else(|| {
                coverage
                    .statement_map
                    .iter()
                    .filter(|(statement, location)| {
                        !unmapped.contains(*statement) && contains(&entry.loc, &location.start)
                    })
                    .min_by_key(|(_, location)| (location.start.line, location.start.column))
                    .and_then(|(statement, _)| coverage.s.get(statement).copied())
            });
            if let Some(slot) = coverage.f.get_mut(id) {
                *slot = count.unwrap_or(0);
            }
        }
        unmapped
    }

    /// The generated UTF-16 offset of an original Istanbul position (1-based
    /// line, 0-based UTF-16 column).
    fn generated_offset(&self, source: &str, position: &Position) -> Option<u32> {
        let line = position.line.checked_sub(1)?;
        let generated = self
            .map
            .generated_position_for(source, line, position.column)
            .or_else(|| {
                self.map.generated_position_for_with_bias(
                    source,
                    line,
                    position.column,
                    Bias::LeastUpperBound,
                )
            })?;
        let line_start = *self.line_starts.get(generated.line as usize)?;
        Some(line_start.saturating_add(generated.column))
    }
}

struct Original<'a> {
    path: PathBuf,
    index: u32,
    coverage: FileCoverage,
    views: Vec<&'a RangeCounts>,
    bom: bool,
}

impl<'a> Original<'a> {
    fn read(
        path: PathBuf,
        index: u32,
        embedded: Option<&str>,
        ranges: &'a [RangeSet<'_>],
    ) -> Option<Self> {
        let text = read_source(&path)?;
        let source = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        if embedded.is_some_and(|s| s.strip_prefix('\u{FEFF}').unwrap_or(s) != source) {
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
            index,
            coverage,
            views,
            bom,
        })
    }
}

fn contains(location: &Location, position: &Position) -> bool {
    let key = |p: &Position| (p.line, p.column);
    key(&location.start) <= key(position) && key(position) < key(&location.end)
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
        for (index, range) in functions.iter().flat_map(|f| &f.ranges).enumerate() {
            if range.start_offset >= range.end_offset {
                continue;
            }
            // The narrowest range wins. Equal widths keep the input order.
            let key = (range.end_offset - range.start_offset, index, range.count);
            events.push((range.start_offset, true, key));
            events.push((range.end_offset, false, key));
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
            let count = active.first().map_or(0, |key| key.2);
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
}
