//! Raw V8 coverage input for `health --coverage` (issue #2906).
//!
//! `NODE_V8_COVERAGE=<dir>` makes Node write one dump per process, and
//! `node --test` runs every test file in its own child process. Each dump
//! lists the scripts that process loaded, with nested `[start, end, count]`
//! block ranges per function.
//!
//! This module turns those dumps into Istanbul `FileCoverage` records, so the
//! existing function matcher consumes them unchanged. The statements come
//! from an AST pass over the file on disk, and the counts come from the V8
//! ranges. That is statement-level precision, where the line-based
//! `v8-to-istanbul` conversion that `c8` uses marks a line as covered when
//! any part of it ran.
//!
//! Three facts measured on real Node dumps shape the code:
//!
//! - Offsets are UTF-16 code units. `oxc_coverage_instrument` (0.11 and
//!   later) reads them as UTF-16 offsets, so the ranges go in unchanged.
//!   `non_ascii_source_counts_the_right_statement` fails when the offsets are
//!   translated to UTF-8 byte offsets first.
//! - CommonJS modules carry no wrapper offset (`vm.compileFunction`).
//! - The module-level function spans exactly the executed source. Node's
//!   type stripping appends `\n\n//# sourceURL=<url>` to a `.ts` module. Any
//!   other length means the executed source is not the file on disk
//!   (transpiled or stale), and the script is not read as that file.
//!
//! A transpiled script (`tsx`, a bundle) reaches its original files through
//! the source map that Node records in the dump; see the `mapped` module.

mod mapped;
pub use crate::source_map_cache;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oxc_coverage_instrument::{FileCoverage, Location, V8FunctionCoverage};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

/// The trailer Node's type stripping appends to a `.ts` module before V8
/// compiles it, followed by the module URL.
const TYPE_STRIP_SOURCE_URL_TRAILER: &str = "\n\n//# sourceURL=";

/// One `NODE_V8_COVERAGE` dump file.
#[derive(Deserialize)]
struct V8Dump {
    result: Vec<V8Script>,
    /// Source maps of transpiled scripts, keyed by script URL.
    #[serde(default, rename = "source-map-cache")]
    source_map_cache: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct V8Script {
    url: String,
    functions: Vec<V8FunctionCoverage>,
}

use super::scoring::coverage_error;

mod probe;
pub(super) use probe::{dump_files_in, is_v8_dump};

/// Where the V8 scripts of a run may map to.
pub(super) struct V8ScriptScope<'a> {
    pub(super) coverage_root: Option<&'a Path>,
    pub(super) project_root: Option<&'a Path>,
    /// Discovered project sources. `None` in the relocated audit pass, which
    /// then admits any regular file under the project root outside
    /// `node_modules`.
    pub(super) discovered_sources: Option<&'a FxHashSet<PathBuf>>,
}

/// Read V8 dumps and convert every project script into an Istanbul record,
/// keyed and pathed by the canonical file path. Counts of one file across
/// several dumps are summed.
///
/// A test process that was killed can leave a truncated dump, so a dump that
/// cannot be read or parsed is skipped. The load fails only when no dump
/// parses.
pub(super) fn load_v8_coverage_map(
    dump_files: &[PathBuf],
    scope: &V8ScriptScope<'_>,
) -> Result<BTreeMap<String, FileCoverage>, String> {
    let mut views_by_file: BTreeMap<PathBuf, Vec<ScriptView>> = BTreeMap::new();
    let mut first_error = None;
    let mut parsed_dumps = 0usize;
    for (dump_index, dump_file) in dump_files.iter().enumerate() {
        let dump = match read_dump(dump_file, scope.project_root) {
            Ok(dump) => dump,
            Err(error) => {
                first_error.get_or_insert(error);
                continue;
            }
        };
        parsed_dumps += 1;
        let source_maps: FxHashMap<String, Arc<source_map_cache::SourceMapCacheEntry>> = dump
            .source_map_cache
            .as_ref()
            .map(source_map_cache::parse_source_map_cache)
            .unwrap_or_default()
            .into_iter()
            .map(|(url, entry)| (url, Arc::new(entry)))
            .collect();
        for (script_index, script) in dump.result.into_iter().enumerate() {
            let id = (dump_index, script_index);
            let functions: Arc<[V8FunctionCoverage]> = Arc::from(script.functions);
            if let Some(path) = file_url_path(&script.url).and_then(|p| project_path(&p, scope)) {
                views_by_file
                    .entry(path)
                    .or_default()
                    .push(ScriptView::Direct {
                        id,
                        url: script.url.clone(),
                        functions: Arc::clone(&functions),
                    });
            }
            let Some(entry) = source_maps.get(&script.url) else {
                continue;
            };
            let Some(generated) = mapped::GeneratedScript::parse(entry) else {
                continue;
            };
            for (source_index, source) in
                generated.source_paths(&script.url, entry.url.as_deref(), scope.project_root)
            {
                if let Some(path) = project_path(&source, scope) {
                    views_by_file
                        .entry(path)
                        .or_default()
                        .push(ScriptView::Mapped {
                            id,
                            functions: Arc::clone(&functions),
                            entry: Arc::clone(entry),
                            source_index,
                        });
                }
            }
        }
    }

    if parsed_dumps == 0
        && let Some(error) = first_error
    {
        return Err(error);
    }

    Ok(views_by_file
        .into_par_iter()
        .filter_map(|(path, views)| {
            let coverage = convert_file(&path, &views)?;
            Some((coverage.path.clone(), coverage))
        })
        .collect())
}

fn read_dump(dump_file: &Path, project_root: Option<&Path>) -> Result<V8Dump, String> {
    let json = fallow_io::read_guard::read_to_string_bounded(
        dump_file,
        super::coverage_input::MAX_COVERAGE_FILE_BYTES,
    )
    .map_err(|e| {
        format!(
            "failed to read V8 coverage file {}: {e}",
            dump_file.display()
        )
    })?;
    serde_json::from_str(&json)
        .map_err(|e| coverage_error::parse_error("V8 coverage file", dump_file, project_root, &e))
}

/// Identifies one script of one dump.
type ScriptId = (usize, usize);

/// One dump's view of one project file.
enum ScriptView {
    /// The script is the file itself.
    Direct {
        id: ScriptId,
        url: String,
        functions: Arc<[V8FunctionCoverage]>,
    },
    /// The file is one source of a source-mapped script.
    Mapped {
        id: ScriptId,
        functions: Arc<[V8FunctionCoverage]>,
        entry: Arc<source_map_cache::SourceMapCacheEntry>,
        source_index: u32,
    },
}

/// The path of a `file://` script URL, or `None` for Node internals and
/// remote URLs.
fn file_url_path(url: &str) -> Option<PathBuf> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    parsed.to_file_path().ok()
}

/// Map a recorded path onto a canonical project source, or `None` for
/// dependencies and files outside the project.
fn project_path(recorded: &Path, scope: &V8ScriptScope<'_>) -> Option<PathBuf> {
    // A `..` applies by text. The file system applies it only when the
    // directory before it exists, so the match would depend on the host.
    let recorded = fallow_io::path_guard::lexically_normalized(recorded);
    let rebased = match (scope.coverage_root, scope.project_root) {
        (Some(coverage_root), Some(project_root)) => recorded
            .strip_prefix(coverage_root)
            .map_or_else(|_| recorded.clone(), |rel| project_root.join(rel)),
        _ => recorded,
    };
    let canonical = dunce::canonicalize(&rebased).ok()?;
    if let Some(sources) = scope.discovered_sources {
        return sources.contains(&canonical).then_some(canonical);
    }
    let root = dunce::canonicalize(scope.project_root?).ok()?;
    let in_project = canonical.starts_with(&root)
        && !canonical
            .components()
            .any(|component| component.as_os_str() == "node_modules");
    in_project.then_some(canonical)
}

/// Convert every dump's view of one file and sum the counts. Returns `None`
/// when the file cannot be read or parsed, or when no dump ran the source
/// that is on disk now.
#[expect(
    clippy::filetype_is_file,
    reason = "coverage provenance must admit regular files and reject every special file type"
)]
fn convert_file(path: &Path, views: &[ScriptView]) -> Option<FileCoverage> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > fallow_io::read_guard::DEFAULT_MAX_READ_BYTES {
        return None;
    }
    let bytes = fallow_io::read_guard::read_bytes_bounded_prechecked(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let filename = path.to_string_lossy();
    let full = ExecutedSource::new(&text, false);
    // With a byte order mark, V8 compiles a CommonJS module with the mark
    // and an ES module without it. The module range tells which one ran.
    let without_bom = text
        .strip_prefix('\u{FEFF}')
        .map(|stripped| ExecutedSource::new(stripped, true));

    let mut merged: Option<FileCoverage> = None;
    let mut merge = |coverage: FileCoverage| match merged.as_mut() {
        Some(total) => add_counts(total, &coverage),
        None => merged = Some(coverage),
    };
    let mut direct_ids = FxHashSet::default();
    for view in views {
        let ScriptView::Direct { id, url, functions } = view else {
            continue;
        };
        let executed = if executed_source_matches(functions, full.utf16_len, url) {
            &full
        } else if let Some(stripped) = without_bom
            .as_ref()
            .filter(|candidate| executed_source_matches(functions, candidate.utf16_len, url))
        {
            stripped
        } else {
            continue;
        };
        let Ok(mut coverage) =
            oxc_coverage_instrument::v8_to_istanbul(executed.source, &filename, functions, 0)
        else {
            return None;
        };
        if executed.bom_stripped {
            shift_first_line_columns(&mut coverage);
        }
        direct_ids.insert(*id);
        merge(coverage);
    }

    // A statement without generated code in every mapped view (a
    // transpiler removed it) does not count. A direct view knows every
    // statement, so it empties the set.
    let mut unmapped: Option<FxHashSet<String>> = (!direct_ids.is_empty()).then(FxHashSet::default);
    let original = without_bom.as_ref().unwrap_or(&full);
    let mut original_map: Option<FileCoverage> = None;
    for view in views {
        let ScriptView::Mapped {
            id,
            functions,
            entry,
            source_index,
        } = view
        else {
            continue;
        };
        if direct_ids.contains(id) {
            continue;
        }
        let Some(generated) = mapped::GeneratedScript::parse(entry) else {
            continue;
        };
        if !generated.matches(functions) || !generated.content_matches(*source_index, &text) {
            continue;
        }
        if original_map.is_none() {
            original_map =
                oxc_coverage_instrument::v8_to_istanbul(original.source, &filename, &[], 0).ok();
        }
        let mut coverage = original_map.clone()?;
        let missing = generated.apply(&mut coverage, *source_index, functions);
        if original.bom_stripped {
            shift_first_line_columns(&mut coverage);
        }
        unmapped = Some(match unmapped {
            Some(previous) => previous.intersection(&missing).cloned().collect(),
            None => missing,
        });
        merge(coverage);
    }

    let mut merged = merged?;
    for id in unmapped.unwrap_or_default() {
        merged.statement_map.remove(&id);
        merged.s.remove(&id);
    }
    merged.path = filename.into_owned();
    Some(merged)
}

/// One candidate for the source text that V8 compiled.
struct ExecutedSource<'a> {
    source: &'a str,
    /// Length of `source` in UTF-16 code units, the unit of V8 offsets.
    utf16_len: u32,
    bom_stripped: bool,
}

impl<'a> ExecutedSource<'a> {
    fn new(source: &'a str, bom_stripped: bool) -> Self {
        Self {
            source,
            utf16_len: u32::try_from(source.encode_utf16().count()).unwrap_or(u32::MAX),
            bom_stripped,
        }
    }
}

/// Move every position on line 1 one column right, back into the coordinates
/// of the file on disk, where the byte order mark is one UTF-16 unit.
fn shift_first_line_columns(coverage: &mut FileCoverage) {
    let shift = |location: &mut Location| {
        for position in [&mut location.start, &mut location.end] {
            if position.line == 1 {
                position.column = position.column.saturating_add(1);
            }
        }
    };
    coverage.statement_map.values_mut().for_each(shift);
    for entry in coverage.fn_map.values_mut() {
        shift(&mut entry.decl);
        shift(&mut entry.loc);
    }
    for entry in coverage.branch_map.values_mut() {
        shift(&mut entry.loc);
        entry.locations.iter_mut().for_each(shift);
    }
}

/// The end of the module-level range: the length of the executed source.
fn module_range_end(functions: &[V8FunctionCoverage]) -> Option<u32> {
    functions
        .iter()
        .filter_map(|function| function.ranges.first())
        .filter(|range| range.start_offset == 0)
        .map(|range| range.end_offset)
        .max()
}

/// Whether the module-level range of a script spans exactly the file on
/// disk, with or without the type-stripping `sourceURL` trailer.
fn executed_source_matches(functions: &[V8FunctionCoverage], source_len: u32, url: &str) -> bool {
    let Some(module_end) = module_range_end(functions) else {
        return false;
    };
    let trailer_len = TYPE_STRIP_SOURCE_URL_TRAILER
        .encode_utf16()
        .chain(url.encode_utf16())
        .count();
    module_end == source_len
        || u32::try_from(trailer_len)
            .ok()
            .and_then(|len| source_len.checked_add(len))
            == Some(module_end)
}

/// Add the hit counts of `other` into `total`. Both records come from the
/// same source text, so their statement, function and branch ids agree.
fn add_counts(total: &mut FileCoverage, other: &FileCoverage) {
    for (id, count) in &other.s {
        if let Some(slot) = total.s.get_mut(id) {
            *slot = slot.saturating_add(*count);
        }
    }
    for (id, count) in &other.f {
        if let Some(slot) = total.f.get_mut(id) {
            *slot = slot.saturating_add(*count);
        }
    }
    for (id, arms) in &other.b {
        if let Some(slots) = total.b.get_mut(id) {
            for (slot, count) in slots.iter_mut().zip(arms) {
                *slot = slot.saturating_add(*count);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_coverage_instrument::V8CoverageRange;

    fn range(start: u32, end: u32, count: u32) -> V8CoverageRange {
        V8CoverageRange {
            start_offset: start,
            end_offset: end,
            count,
        }
    }

    fn direct(index: usize, url: &str, functions: Vec<V8FunctionCoverage>) -> ScriptView {
        ScriptView::Direct {
            id: (index, 0),
            url: url.to_string(),
            functions: Arc::from(functions),
        }
    }

    fn function(name: &str, ranges: Vec<V8CoverageRange>) -> V8FunctionCoverage {
        V8FunctionCoverage {
            function_name: name.to_string(),
            ranges,
            is_block_coverage: true,
        }
    }

    #[test]
    fn probe_tells_v8_dumps_from_istanbul_maps() {
        assert!(is_v8_dump(r#"{"result":[]}"#));
        assert!(is_v8_dump(
            r#"{"result":[{"url":"file:///a.js","functions":[]}]}"#
        ));
        assert!(!is_v8_dump(r#"{"/a.js":{"path":"/a.js"}}"#));
        assert!(!is_v8_dump(r#"{"result":{"path":"result"}}"#));
        assert!(!is_v8_dump("not json"));
    }

    #[test]
    fn module_range_must_span_the_file_on_disk() {
        let url = "file:///p/src/a.ts";
        let module = |end| vec![function("", vec![range(0, end, 1)])];
        assert!(executed_source_matches(&module(88), 88, url));
        let stripped_end = 88 + 16 + u32::try_from(url.len()).unwrap();
        assert!(executed_source_matches(&module(stripped_end), 88, url));
        assert!(!executed_source_matches(&module(120), 88, url));
        assert!(!executed_source_matches(&[], 88, url));
    }

    #[test]
    fn counts_from_two_processes_are_summed() {
        let source = "function f(x) {\n  if (x) { return 1; }\n  return 2;\n}\nf(1);\n";
        let len = u32::try_from(source.len()).unwrap();
        let body_start = u32::try_from(source.find("function").unwrap()).unwrap();
        let body_end = u32::try_from(source.find("}\nf(1)").unwrap() + 1).unwrap();
        let tail_start = u32::try_from(source.find("  return 2").unwrap()).unwrap();
        // Process one takes the early return, so `return 2` did not run.
        let first = vec![
            function("", vec![range(0, len, 1)]),
            function(
                "f",
                vec![
                    range(body_start, body_end, 1),
                    range(tail_start, body_end - 1, 0),
                ],
            ),
        ];
        // Process two takes the other path.
        let second = vec![
            function("", vec![range(0, len, 1)]),
            function("f", vec![range(body_start, body_end, 1)]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, source).unwrap();
        let url = "file:///a.js".to_string();

        let one = convert_file(&path, &[direct(0, &url, first.clone())]).unwrap();
        let both = convert_file(&path, &[direct(0, &url, first), direct(1, &url, second)]).unwrap();
        let executed = |coverage: &FileCoverage| coverage.s.values().filter(|c| **c > 0).count();
        assert!(executed(&both) > executed(&one));
        assert_eq!(both.path, path.to_string_lossy());
    }

    #[test]
    fn byte_order_mark_follows_the_module_range() {
        let dir = tempfile::tempdir().unwrap();
        let source = "export const a = 1;\n";
        let with_bom = dir.path().join("a.js");
        std::fs::write(&with_bom, format!("\u{FEFF}{source}")).unwrap();
        let plain_path = dir.path().join("b.js");
        std::fs::write(&plain_path, source).unwrap();
        let len = u32::try_from(source.len()).unwrap();
        let convert = |path: &Path, end| {
            let module = vec![function("", vec![range(0, end, 1)])];
            convert_file(path, &[direct(0, "file:///a.js", module)]).unwrap()
        };
        let columns = |coverage: &FileCoverage| -> Vec<u32> {
            coverage
                .statement_map
                .values()
                .map(|loc| loc.start.column)
                .collect()
        };
        let plain = columns(&convert(&plain_path, len));
        let shifted: Vec<u32> = plain.iter().map(|column| column + 1).collect();
        assert!(!plain.is_empty());
        // An ES module ran without the mark; positions move back to disk columns.
        assert_eq!(columns(&convert(&with_bom, len)), shifted);
        // A CommonJS module ran with the mark as one UTF-16 unit.
        assert_eq!(columns(&convert(&with_bom, len + 1)), shifted);
    }

    #[test]
    fn a_broken_dump_is_skipped_while_another_parses() {
        let dir = tempfile::tempdir().unwrap();
        let source_path = dir.path().join("a.js");
        let source = "export const a = 1;\n";
        std::fs::write(&source_path, source).unwrap();
        let canonical = dunce::canonicalize(&source_path).unwrap();
        let url = url::Url::from_file_path(&canonical).unwrap().to_string();
        let good = dir.path().join("coverage-1.json");
        let broken = dir.path().join("coverage-2.json");
        let dump = serde_json::json!({ "result": [{
            "url": url,
            "functions": [{
                "functionName": "",
                "isBlockCoverage": false,
                "ranges": [{ "startOffset": 0, "endOffset": source.len(), "count": 1 }]
            }]
        }]});
        std::fs::write(&good, dump.to_string()).unwrap();
        std::fs::write(&broken, "{\"result\": [").unwrap();
        let sources: FxHashSet<PathBuf> = std::iter::once(canonical.clone()).collect();
        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(dir.path()),
            discovered_sources: Some(&sources),
        };

        let map = load_v8_coverage_map(&[good, broken.clone()], &scope).unwrap();
        assert!(map.contains_key(canonical.to_string_lossy().as_ref()));
        let error = load_v8_coverage_map(&[broken], &scope).unwrap_err();
        assert!(
            error.contains("failed to parse V8 coverage file"),
            "{error}"
        );
    }

    #[test]
    fn a_dump_outside_the_project_shows_the_position_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let dump = dir.path().join("secret.json");
        std::fs::write(&dump, r#"{"result": ["HUNTER2SECRET"]}"#).unwrap();
        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(&root),
            discovered_sources: None,
        };
        let error = load_v8_coverage_map(&[dump], &scope).unwrap_err();
        assert!(!error.contains("HUNTER2SECRET"), "{error}");
        assert!(error.contains("secret.json"), "{error}");
        assert!(error.contains("line 1 column"), "{error}");
    }

    #[test]
    fn non_ascii_source_counts_the_right_statement() {
        let source = "const s = \"\u{e9}\u{1F600}\u{1F600}\";\nfunction f(x) {\n  if (x) { return 1; }\n  return 2;\n}\nf(1);\n";
        let utf16 = |byte: usize| u32::try_from(source[..byte].encode_utf16().count()).unwrap();
        let body_start = utf16(source.find("function").unwrap());
        let body_end = utf16(source.find("}\nf(1)").unwrap() + 1);
        let tail_start = utf16(source.find("  return 2").unwrap());
        let functions = vec![
            function("", vec![range(0, utf16(source.len()), 1)]),
            function(
                "f",
                vec![
                    range(body_start, body_end, 1),
                    range(tail_start, body_end - 1, 0),
                ],
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, source).unwrap();

        let coverage = convert_file(&path, &[direct(0, "file:///a.js", functions)]).unwrap();
        let count_on_line = |line: u32| -> Vec<u32> {
            coverage
                .statement_map
                .iter()
                .filter(|(_, loc)| loc.start.line == line)
                .map(|(id, _)| coverage.s[id])
                .collect()
        };
        assert_eq!(count_on_line(4), vec![0], "`return 2` did not run");
        assert!(
            count_on_line(3).iter().all(|count| *count > 0),
            "the early return ran"
        );
    }

    /// A generated script that is the original source one line lower, with
    /// a mapping for every column, plus V8 ranges where `return 2` did not run.
    struct MappedFixture {
        dir: tempfile::TempDir,
        path: PathBuf,
        functions: Vec<V8FunctionCoverage>,
        entry: serde_json::Value,
    }

    fn mapped_fixture(embedded_content: &str, map_first_line: bool) -> MappedFixture {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let banner = "\"use strict\";\n";
        let generated = format!("{banner}{source}");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pick.ts");
        std::fs::write(&path, source).unwrap();

        let mut mappings = Vec::new();
        for (line, text) in source.lines().enumerate() {
            if line == 0 && !map_first_line {
                continue;
            }
            for column in 0..text.len() {
                mappings.push(srcmap_sourcemap::Mapping {
                    generated_line: u32::try_from(line + 1).unwrap(),
                    generated_column: u32::try_from(column).unwrap(),
                    source: 0,
                    original_line: u32::try_from(line).unwrap(),
                    original_column: u32::try_from(column).unwrap(),
                    name: u32::MAX,
                    is_range_mapping: false,
                });
            }
        }
        let map = srcmap_sourcemap::SourceMap::builder()
            .sources([url::Url::from_file_path(&path).unwrap().to_string()])
            .sources_content([Some(embedded_content.to_string())])
            .mappings(mappings)
            .build();
        let line_lengths: Vec<usize> = generated.split('\n').map(str::len).collect();
        let offset = |needle: &str| u32::try_from(generated.find(needle).unwrap()).unwrap();
        let body_end = u32::try_from(generated.rfind("}\n").unwrap()).unwrap() + 1;
        let functions = vec![
            function(
                "",
                vec![range(0, u32::try_from(generated.len()).unwrap(), 1)],
            ),
            function(
                "pick",
                vec![
                    range(offset("export"), body_end, 1),
                    range(offset("  return 2"), body_end - 1, 0),
                ],
            ),
        ];
        let entry = serde_json::json!({
            "lineLengths": line_lengths,
            "data": serde_json::from_str::<serde_json::Value>(&map.to_json()).unwrap(),
        });
        MappedFixture {
            dir,
            path,
            functions,
            entry,
        }
    }

    fn mapped_view(fixture: &MappedFixture, index: usize) -> ScriptView {
        ScriptView::Mapped {
            id: (index, 0),
            functions: Arc::from(fixture.functions.clone()),
            entry: Arc::new(serde_json::from_value(fixture.entry.clone()).unwrap()),
            source_index: 0,
        }
    }

    #[test]
    fn source_mapped_script_counts_the_original_statements() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let fixture = mapped_fixture(source, true);
        let coverage = convert_file(&fixture.path, &[mapped_view(&fixture, 0)]).unwrap();
        let count_on_line = |line: u32| -> Vec<u32> {
            coverage
                .statement_map
                .iter()
                .filter(|(_, loc)| loc.start.line == line)
                .map(|(id, _)| coverage.s[id])
                .collect()
        };
        assert_eq!(count_on_line(3), vec![0], "`return 2` did not run");
        assert!(!count_on_line(2).is_empty());
        assert!(count_on_line(2).iter().all(|count| *count > 0));
        assert!(fixture.dir.path().exists());
    }

    #[test]
    fn unmapped_function_start_takes_its_first_statement_count() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let fixture = mapped_fixture(source, false);
        let coverage = convert_file(&fixture.path, &[mapped_view(&fixture, 0)]).unwrap();
        assert!(!coverage.f.is_empty());
        assert!(
            coverage.f.values().all(|count| *count > 0),
            "{:?}",
            coverage.f
        );
    }

    #[test]
    fn workspace_package_under_node_modules_maps_to_its_sources() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let fixture = mapped_fixture(source, true);
        let package_dir = fixture.dir.path().join("node_modules/pkg/dist");
        std::fs::create_dir_all(&package_dir).unwrap();
        let script_url = url::Url::from_file_path(package_dir.join("index.js"))
            .unwrap()
            .to_string();
        let dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": fixture.functions }],
            "source-map-cache": { script_url: fixture.entry },
        });
        let dump_path = fixture.dir.path().join("coverage-1.json");
        std::fs::write(&dump_path, dump.to_string()).unwrap();
        let canonical = dunce::canonicalize(&fixture.path).unwrap();
        let sources: FxHashSet<PathBuf> = std::iter::once(canonical.clone()).collect();
        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(fixture.dir.path()),
            discovered_sources: Some(&sources),
        };

        let map = load_v8_coverage_map(&[dump_path], &scope).unwrap();
        assert!(map.contains_key(canonical.to_string_lossy().as_ref()));
    }

    /// Writes `dump` to the fixture directory as `name` and loads it, with
    /// `sources` as the discovered project sources.
    fn load_one_dump(
        fixture: &MappedFixture,
        name: &str,
        dump: &serde_json::Value,
        sources: &[&Path],
    ) -> Result<BTreeMap<String, FileCoverage>, String> {
        let dump_path = fixture.dir.path().join(name);
        std::fs::write(&dump_path, dump.to_string()).map_err(|e| e.to_string())?;
        let sources: FxHashSet<PathBuf> = sources
            .iter()
            .map(|path| dunce::canonicalize(path).unwrap())
            .collect();
        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(fixture.dir.path()),
            discovered_sources: Some(&sources),
        };
        load_v8_coverage_map(&[dump_path], &scope)
    }

    fn dist_script_url(fixture: &MappedFixture) -> String {
        url::Url::from_file_path(fixture.dir.path().join("dist/index.js"))
            .unwrap()
            .to_string()
    }

    fn coverage_key(path: &Path) -> String {
        dunce::canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    const PICK_SOURCE: &str = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";

    #[test]
    fn a_source_relative_to_an_external_map_gets_coverage() {
        let mut fixture = mapped_fixture(PICK_SOURCE, true);
        std::fs::create_dir_all(fixture.dir.path().join("dist/maps")).unwrap();
        fixture.entry["url"] = serde_json::json!("maps/index.js.map");
        fixture.entry["data"]["sources"] = serde_json::json!(["../../pick.ts"]);
        let script_url = dist_script_url(&fixture);
        let dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": fixture.functions }],
            "source-map-cache": { script_url: fixture.entry },
        });
        let map = load_one_dump(&fixture, "coverage-1.json", &dump, &[&fixture.path]).unwrap();
        assert!(map.contains_key(&coverage_key(&fixture.path)));
    }

    /// A source path with `..` gets its coverage whether or not the
    /// directory before the `..` exists.
    #[test]
    fn a_source_with_a_parent_step_through_a_missing_dir_gets_coverage() {
        let mut fixture = mapped_fixture(PICK_SOURCE, true);
        fixture.entry["data"]["sources"] = serde_json::json!(["../missing-dir/../pick.ts"]);
        let script_url = dist_script_url(&fixture);
        let dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": fixture.functions }],
            "source-map-cache": { script_url: fixture.entry },
        });
        let map = load_one_dump(&fixture, "coverage-1.json", &dump, &[&fixture.path]).unwrap();
        assert!(map.contains_key(&coverage_key(&fixture.path)));
    }

    #[test]
    fn a_virtual_source_with_a_space_gets_coverage() {
        let mut fixture = mapped_fixture(PICK_SOURCE, true);
        let copy = fixture.dir.path().join("src dir/pick file.ts");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(&fixture.path, &copy).unwrap();
        fixture.entry["data"]["sources"] =
            serde_json::json!(["webpack://app/./src dir/pick file.ts"]);
        let script_url = dist_script_url(&fixture);
        let dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": fixture.functions }],
            "source-map-cache": { script_url: fixture.entry },
        });
        let map = load_one_dump(&fixture, "coverage-1.json", &dump, &[&copy]).unwrap();
        assert!(map.contains_key(&coverage_key(&copy)));
    }

    #[test]
    fn a_malformed_map_entry_keeps_the_other_evidence() {
        let fixture = mapped_fixture(PICK_SOURCE, true);
        let direct_path = fixture.dir.path().join("a.js");
        let direct_source = "export const a = 1;\n";
        std::fs::write(&direct_path, direct_source).unwrap();
        let direct_url = url::Url::from_file_path(dunce::canonicalize(&direct_path).unwrap())
            .unwrap()
            .to_string();
        let script_url = dist_script_url(&fixture);
        let dump = serde_json::json!({
            "result": [
                { "url": direct_url, "functions": [{
                    "functionName": "",
                    "isBlockCoverage": false,
                    "ranges": [{ "startOffset": 0, "endOffset": direct_source.len(), "count": 1 }]
                }]},
                { "url": script_url, "functions": fixture.functions },
            ],
            "source-map-cache": {
                script_url: fixture.entry,
                "file:///x1.js": { "data": {} },
                "file:///x2.js": { "lineLengths": [1], "data": "x" },
                "file:///x3.js": { "lineLengths": "x", "data": {} },
            },
        });
        let sources = [direct_path.as_path(), fixture.path.as_path()];
        let map = load_one_dump(&fixture, "coverage-1.json", &dump, &sources).unwrap();
        assert!(map.contains_key(&coverage_key(&direct_path)));
        assert!(map.contains_key(&coverage_key(&fixture.path)));
    }

    #[test]
    fn two_script_records_with_one_url_both_use_the_map() {
        let fixture = mapped_fixture(PICK_SOURCE, true);
        let script_url = dist_script_url(&fixture);
        let mut longer = fixture.functions.clone();
        longer[0].ranges[0].end_offset += 7;
        let statement_counts = |name: &str, records: &[&[V8FunctionCoverage]]| {
            let result: Vec<serde_json::Value> = records
                .iter()
                .map(|functions| serde_json::json!({ "url": script_url, "functions": functions }))
                .collect();
            let dump = serde_json::json!({
                "result": result,
                "source-map-cache": { script_url.clone(): fixture.entry },
            });
            let map = load_one_dump(&fixture, name, &dump, &[&fixture.path]).unwrap();
            map[&coverage_key(&fixture.path)].s.clone()
        };
        let one = statement_counts("coverage-1.json", &[&fixture.functions]);
        let two = statement_counts("coverage-2.json", &[&fixture.functions, &fixture.functions]);
        let mismatch = statement_counts("coverage-3.json", &[&fixture.functions, &longer]);
        assert!(one.values().any(|count| *count > 0));
        for (id, count) in &one {
            assert_eq!(two[id], count * 2, "statement {id}");
        }
        assert_eq!(mismatch, one);
    }

    #[test]
    fn source_mapped_script_with_changed_source_is_skipped() {
        let fixture = mapped_fixture("export function pick(x) { return 3; }\n", true);
        assert!(convert_file(&fixture.path, &[mapped_view(&fixture, 0)]).is_none());
    }

    #[test]
    fn source_mapped_script_must_span_the_generated_code() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let mut fixture = mapped_fixture(source, true);
        fixture.functions[0].ranges[0].end_offset += 7;
        assert!(convert_file(&fixture.path, &[mapped_view(&fixture, 0)]).is_none());
    }

    #[test]
    fn stale_or_transpiled_scripts_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, "export const a = 1;\n").unwrap();
        let generated = vec![function("", vec![range(0, 500, 1)])];
        assert!(convert_file(&path, &[direct(0, "file:///a.js", generated)]).is_none());
    }

    #[test]
    fn convert_file_rejects_oversized_source_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.js");
        let prefix = b"export const a = 1;\n";
        let total = usize::try_from(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES).unwrap() + 1;
        let mut content = vec![b' '; total];
        content[..prefix.len()].copy_from_slice(prefix);
        std::fs::write(&path, &content).unwrap();
        let functions = vec![function(
            "",
            vec![range(0, u32::try_from(total).unwrap(), 1)],
        )];
        assert!(
            convert_file(&path, &[direct(0, "file:///huge.js", functions)]).is_none(),
            "convert_file must refuse files above DEFAULT_MAX_READ_BYTES"
        );
    }
}
