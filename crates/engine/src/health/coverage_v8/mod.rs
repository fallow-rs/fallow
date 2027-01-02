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

mod direct;
use direct::convert_file;
mod mapped;
pub use crate::source_map_cache;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fallow_types::path_util::looks_like_windows_absolute_path;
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
    #[serde(default, rename = "source-map-cache", deserialize_with = "read_cache")]
    source_map_cache: FxHashMap<String, source_map_cache::SourceMapCacheEntry>,
}

fn read_cache<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<FxHashMap<String, source_map_cache::SourceMapCacheEntry>, D::Error> {
    let raw = serde_json::Value::deserialize(deserializer)?;
    Ok(source_map_cache::parse_source_map_cache(&raw))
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
    // Bound the number of large JSON trees in memory. Indexed collection
    // preserves input order even if a later read fails first.
    let mut scripts = Scripts::default();
    let mut first_error = None;
    let mut parsed = false;
    for batch in dump_files.chunks(4) {
        let dumps: Vec<_> = batch
            .par_iter()
            .map(|path| read_dump(path, scope.project_root))
            .collect();
        for result in dumps {
            match result {
                Ok(dump) => {
                    parsed = true;
                    scripts.insert(dump, scope);
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
    }
    if !parsed && let Some(error) = first_error {
        return Err(error);
    }
    Ok(scripts.convert(scope))
}

/// A script may supply both direct and mapped evidence. Only a direct
/// match for the same file and record takes precedence over the map.
struct Run {
    url: String,
    functions: Vec<V8FunctionCoverage>,
    direct: Option<PathBuf>,
}

type Runs = Vec<Arc<Run>>;
type RunsByBase = FxHashMap<Option<PathBuf>, Runs>;

#[derive(Default)]
struct Scripts {
    direct: BTreeMap<PathBuf, Runs>,
    mapped: FxHashMap<source_map_cache::SourceMapCacheEntry, RunsByBase>,
}

impl Scripts {
    fn insert(&mut self, dump: V8Dump, scope: &V8ScriptScope<'_>) {
        let maps = dump.source_map_cache;
        let mut mapped = FxHashMap::<String, Runs>::default();
        for V8Script { url, functions } in dump.result {
            let direct = source_map_cache::file_url_to_path(&url)
                .and_then(|path| project_path(&path, false, scope));
            let has_map = maps.contains_key(&url);
            if direct.is_none() && !has_map {
                continue;
            }
            let run = Arc::new(Run {
                url,
                functions,
                direct,
            });
            if let Some(path) = &run.direct {
                self.direct
                    .entry(path.clone())
                    .or_default()
                    .push(Arc::clone(&run));
            }
            if has_map {
                mapped.entry(run.url.clone()).or_default().push(run);
            }
        }
        for (url, mut entry) in maps {
            let Some(runs) = mapped.remove(&url) else {
                continue;
            };
            // Only the data and line lengths identify the parsed map.
            // Each external URL still selects its own source directory.
            let base = source_map_cache::source_map_base_dir(&url, entry.url.take().as_deref());
            self.mapped
                .entry(entry)
                .or_default()
                .entry(base)
                .or_default()
                .extend(runs);
        }
    }

    fn convert(self, scope: &V8ScriptScope<'_>) -> BTreeMap<String, FileCoverage> {
        let files: BTreeMap<_, _> = self
            .direct
            .into_par_iter()
            .filter_map(|(path, runs)| {
                let coverage = convert_file(&path, &runs)?;
                Some((
                    path,
                    FileCounts {
                        coverage,
                        unmapped: FxHashSet::default(),
                    },
                ))
            })
            .collect();

        let mapped = self
            .mapped
            .into_par_iter()
            .fold(BTreeMap::new, |mut files, (entry, runs)| {
                if let Some(script) = mapped::GeneratedScript::parse(&entry) {
                    script.collect_counts(runs, scope, &mut files);
                }
                files
            })
            .reduce(BTreeMap::new, merge_files);
        merge_files(files, mapped)
            .into_values()
            .map(FileCounts::finish)
            .collect()
    }
}

struct FileCounts {
    coverage: FileCoverage,
    /// Statements with no code in any view of this file.
    unmapped: FxHashSet<String>,
}

impl FileCounts {
    fn finish(mut self) -> (String, FileCoverage) {
        for id in self.unmapped {
            self.coverage.statement_map.remove(&id);
            self.coverage.s.remove(&id);
        }
        (self.coverage.path.clone(), self.coverage)
    }
}

type Files = BTreeMap<PathBuf, FileCounts>;

fn merge_files(mut files: Files, other: Files) -> Files {
    for (path, counts) in other {
        merge_file(&mut files, path, counts);
    }
    files
}

fn merge_file(files: &mut Files, path: PathBuf, counts: FileCounts) {
    use std::collections::btree_map::Entry;
    match files.entry(path) {
        Entry::Vacant(slot) => {
            slot.insert(counts);
        }
        Entry::Occupied(mut slot) => {
            let total = slot.get_mut();
            add_counts(&mut total.coverage, &counts.coverage);
            total.unmapped.retain(|id| counts.unmapped.contains(id));
        }
    }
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

fn is_windows_path(path: &Path) -> bool {
    path.to_str().is_some_and(looks_like_windows_absolute_path)
}

fn normalize_for_rebase(path: &Path, cross_os_win: bool) -> PathBuf {
    if cross_os_win && let Some(raw) = path.to_str() {
        let mut normalized = if raw.contains('\\') {
            raw.replace('\\', "/")
        } else {
            raw.to_owned()
        };
        if looks_like_windows_absolute_path(&normalized)
            && let Some(first) = normalized.get_mut(..1)
        {
            first.make_ascii_uppercase();
        }
        return fallow_io::path_guard::lexically_normalized(&PathBuf::from(normalized));
    }
    fallow_io::path_guard::lexically_normalized(path)
}

pub(super) fn rebase_path(
    recorded: &Path,
    coverage_root: &Path,
    project_root: &Path,
) -> Option<PathBuf> {
    let cross_os_win = is_windows_path(recorded) || is_windows_path(coverage_root);
    let recorded = normalize_for_rebase(recorded, cross_os_win);
    let coverage_root = normalize_for_rebase(coverage_root, cross_os_win);
    recorded
        .strip_prefix(&coverage_root)
        .ok()
        .map(|rel| project_root.join(rel))
}

/// Map a recorded path onto a canonical project source, or `None` for
/// dependencies and files outside the project.
fn project_path(
    recorded: &Path,
    already_rebased: bool,
    scope: &V8ScriptScope<'_>,
) -> Option<PathBuf> {
    // A `..` applies by text. The file system applies it only when the
    // directory before it exists, so the match would depend on the host.
    let rebased = if already_rebased {
        fallow_io::path_guard::lexically_normalized(recorded)
    } else if let (Some(coverage_root), Some(project_root)) =
        (scope.coverage_root, scope.project_root)
    {
        rebase_path(recorded, coverage_root, project_root).unwrap_or_else(|| {
            let cross_os_win = is_windows_path(recorded) || is_windows_path(coverage_root);
            normalize_for_rebase(recorded, cross_os_win)
        })
    } else {
        fallow_io::path_guard::lexically_normalized(recorded)
    };
    let canonical = dunce::canonicalize(&rebased).ok()?;
    if let Some(sources) = scope.discovered_sources {
        return sources.contains(&canonical).then_some(canonical);
    }
    let root = dunce::canonicalize(scope.project_root?).ok()?;
    let in_project = canonical
        .strip_prefix(&root)
        .is_ok_and(|rel| !rel.components().any(|c| c.as_os_str() == "node_modules"));
    in_project.then_some(canonical)
}

#[expect(
    clippy::filetype_is_file,
    reason = "coverage provenance must admit regular files and reject every special file type"
)]
fn read_source(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > fallow_io::read_guard::DEFAULT_MAX_READ_BYTES {
        return None;
    }
    let bytes = fallow_io::read_guard::read_bytes_bounded_prechecked(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    String::from_utf8(bytes).ok()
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

    fn direct(url: &str, functions: Vec<V8FunctionCoverage>) -> Arc<Run> {
        Arc::new(Run {
            url: url.to_string(),
            functions,
            direct: None,
        })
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

        let one = convert_file(&path, &[direct(&url, first.clone())]).unwrap();
        let both = convert_file(&path, &[direct(&url, first), direct(&url, second)]).unwrap();
        let executed = |coverage: &FileCoverage| coverage.s.values().filter(|c| **c > 0).count();
        assert!(executed(&both) > executed(&one));
        assert_eq!(both.f["0"], 2);
        assert_eq!(both.path, path.to_string_lossy());
    }

    #[test]
    fn private_method_pragmas_match_single_dump_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        for (source, expects_private_fn) in [
            (
                "class A { y = 2; /* istanbul ignore next */ #read() { return this.y; } }",
                true,
            ),
            (
                "class A { y = 2; /* v8 ignore start */ #read() { return this.y; } /* v8 ignore stop */ }",
                false,
            ),
            (
                "export /* istanbul ignore next */ const { a = class { #read() { return this.y; } y = 2; } } = function () {};",
                false,
            ),
        ] {
            std::fs::write(&path, source).unwrap();
            let end = u32::try_from(source.len()).unwrap();
            let start = u32::try_from(source.find("#read").unwrap()).unwrap();
            let class = u32::try_from(source.find("class").unwrap()).unwrap();
            let class_end =
                u32::try_from(source.find(" } } =").map_or(source.len(), |i| i + 2)).unwrap();
            let run = direct(
                "file:///a.js",
                vec![
                    function("", vec![range(0, end, 1)]),
                    function(
                        "<instance_members_initializer>",
                        vec![range(class, class_end, 1)],
                    ),
                    function("#read", vec![range(start, start + 26, 3)]),
                ],
            );
            let mut expected = convert_file(&path, std::slice::from_ref(&run)).unwrap();
            if expects_private_fn {
                assert_eq!(expected.fn_map["0"].name, "#read", "{source}");
            } else {
                assert!(expected.fn_map.is_empty(), "{source}");
            }
            let single = expected.clone();
            add_counts(&mut expected, &single);
            let actual = convert_file(&path, &[Arc::clone(&run), run]).unwrap();
            assert_eq!(
                serde_json::json!(actual.fn_map),
                serde_json::json!(expected.fn_map),
                "{source}"
            );
            assert_eq!(actual.f, expected.f, "{source}");
            assert_eq!(actual.s, expected.s, "{source}");
        }
    }

    #[test]
    fn direct_dumps_keep_separate_class_initializers_and_private_methods() {
        let source = "class A {\n  static x = 1;\n  y = 2;\n  #read() { return this.y; }\n}\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, source).unwrap();
        let end = u32::try_from(source.len()).unwrap();
        let run = |instances| {
            direct(
                "file:///a.js",
                vec![
                    function("", vec![range(0, end, 1)]),
                    function("<static_initializer>", vec![range(8, end - 1, 1)]),
                    function(
                        "<instance_members_initializer>",
                        vec![range(8, end - 1, instances)],
                    ),
                    function("#read", vec![range(37, end - 3, instances)]),
                ],
            )
        };
        let counts = convert_file(&path, &[run(0), run(5)]).unwrap();
        let on_line = |line| {
            counts
                .statement_map
                .iter()
                .find(|(_, loc)| loc.start.line == line)
                .map(|(id, _)| counts.s[id])
        };
        assert_eq!(on_line(2), Some(2));
        assert_eq!(on_line(3), Some(5));
        assert_eq!(on_line(4), Some(5));
        assert_eq!(counts.fn_map["0"].name, "#read");
        assert_eq!(counts.f["0"], 5);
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
            convert_file(path, &[direct("file:///a.js", module)]).unwrap()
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
        let both = convert_file(
            &with_bom,
            &[
                direct("file:///a.js", vec![function("", vec![range(0, len, 2)])]),
                direct(
                    "file:///a.js",
                    vec![function("", vec![range(0, len + 1, 3)])],
                ),
            ],
        )
        .unwrap();
        assert_eq!(columns(&both), shifted);
        assert_eq!(both.s["0"], 5);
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
        let later = dir.path().join("coverage-3.json");
        std::fs::write(&later, "{}").unwrap();
        let error = load_v8_coverage_map(&[broken, later], &scope).unwrap_err();
        assert!(error.contains("coverage-2.json"), "{error}");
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

        let coverage = convert_file(&path, &[direct("file:///a.js", functions)]).unwrap();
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

    fn mapped_coverage(fixture: &MappedFixture) -> Option<FileCoverage> {
        let url = dist_script_url(fixture);
        let dump = serde_json::json!({
            "result": [{"url": url, "functions": fixture.functions}],
            "source-map-cache": {url: fixture.entry},
        });
        load_one_dump(fixture, "coverage.json", &dump, &[&fixture.path])
            .unwrap()
            .remove(&coverage_key(&fixture.path))
    }

    #[test]
    fn source_mapped_script_counts_the_original_statements() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let fixture = mapped_fixture(source, true);
        let coverage = mapped_coverage(&fixture).unwrap();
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
        let coverage = mapped_coverage(&fixture).unwrap();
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
    fn equal_maps_use_each_dump_base_and_range_counts() {
        let fixture = mapped_fixture(PICK_SOURCE, true);
        let script_url = dist_script_url(&fixture);
        let mut entry = fixture.entry.clone();
        entry["data"]["sources"] = serde_json::json!(["pick.ts"]);
        let copy = fixture.dir.path().join("other/pick.ts");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(&fixture.path, &copy).unwrap();
        let mut dumps = Vec::new();
        for (index, (base, count)) in [
            ("../index.map", 2),
            ("../other/index.map", 3),
            ("../index.map", 5),
        ]
        .into_iter()
        .enumerate()
        {
            entry["url"] = serde_json::json!(base);
            let mut functions = fixture.functions.clone();
            functions[1].ranges[0].count = count;
            let dump = serde_json::json!({
                "result": [{"url": script_url, "functions": functions}],
                "source-map-cache": {script_url.clone(): entry},
            });
            let path = fixture.dir.path().join(format!("{index}.json"));
            std::fs::write(&path, dump.to_string()).unwrap();
            dumps.push(path);
        }
        let sources = [
            dunce::canonicalize(&fixture.path).unwrap(),
            dunce::canonicalize(&copy).unwrap(),
        ]
        .into_iter()
        .collect();
        let map = load_v8_coverage_map(
            &dumps,
            &V8ScriptScope {
                coverage_root: None,
                project_root: Some(fixture.dir.path()),
                discovered_sources: Some(&sources),
            },
        )
        .unwrap();
        assert_eq!(map[&coverage_key(&fixture.path)].f["0"], 7);
        assert_eq!(map[&coverage_key(&copy)].f["0"], 3);
    }

    #[test]
    fn source_mapped_script_with_changed_source_is_skipped() {
        let fixture = mapped_fixture("export function pick(x) { return 3; }\n", true);
        assert!(mapped_coverage(&fixture).is_none());
    }

    #[test]
    fn source_mapped_script_must_span_the_generated_code() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let mut fixture = mapped_fixture(source, true);
        fixture.functions[0].ranges[0].end_offset += 7;
        assert!(mapped_coverage(&fixture).is_none());
    }

    #[test]
    fn stale_or_transpiled_scripts_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, "export const a = 1;\n").unwrap();
        let generated = vec![function("", vec![range(0, 500, 1)])];
        assert!(convert_file(&path, &[direct("file:///a.js", generated)]).is_none());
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
            convert_file(&path, &[direct("file:///huge.js", functions)]).is_none(),
            "convert_file must refuse files above DEFAULT_MAX_READ_BYTES"
        );
    }

    fn mapping(
        generated_line: u32,
        generated_column: u32,
        source: u32,
        original_line: u32,
        original_column: u32,
    ) -> srcmap_sourcemap::Mapping {
        srcmap_sourcemap::Mapping {
            generated_line,
            generated_column,
            source,
            original_line,
            original_column,
            name: u32::MAX,
            is_range_mapping: false,
        }
    }

    fn load_single_mapped_file(
        dump_path: &Path,
        target_path: &Path,
        generated: &str,
        map: &srcmap_sourcemap::SourceMap,
        functions: &[V8FunctionCoverage],
    ) -> FileCoverage {
        let dir = dump_path.parent().unwrap();
        let script_url = url::Url::from_file_path(dir.join("dist/index.js"))
            .unwrap()
            .to_string();
        let line_lengths: Vec<usize> = generated.split('\n').map(str::len).collect();
        let dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": functions }],
            "source-map-cache": {
                script_url: {
                    "lineLengths": line_lengths,
                    "data": serde_json::from_str::<serde_json::Value>(&map.to_json()).unwrap(),
                }
            },
        });
        std::fs::write(dump_path, dump.to_string()).unwrap();
        let canonical = dunce::canonicalize(target_path).unwrap();
        let sources: FxHashSet<PathBuf> = std::iter::once(canonical.clone()).collect();
        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(dir),
            discovered_sources: Some(&sources),
        };
        load_v8_coverage_map(&[dump_path.to_path_buf()], &scope)
            .unwrap()
            .remove(canonical.to_string_lossy().as_ref())
            .unwrap()
    }

    #[test]
    fn uncalled_function_with_sparse_header_mapping_reports_zero() {
        // Line 1 has only a col-0 mapping pointing at the module wrapper (count 1),
        // while line 2 (`return x * 2;`) maps into the uncalled function body (count 0).
        let source = "export function unused(x) {\n  return x * 2;\n}\n";
        let generated = "\"use strict\";\nexport function unused(x) {\n  return x * 2;\n}\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unused.ts");
        std::fs::write(&path, source).unwrap();

        let map = srcmap_sourcemap::SourceMap::builder()
            .sources([url::Url::from_file_path(&path).unwrap().to_string()])
            .sources_content([Some(source.to_string())])
            .mappings(vec![mapping(1, 0, 0, 0, 0), mapping(2, 2, 0, 1, 2)])
            .build();
        let body_start = u32::try_from(generated.find("{\n").unwrap()).unwrap();
        let body_end = u32::try_from(generated.rfind("}\n").unwrap()).unwrap() + 1;
        let functions = vec![
            function(
                "",
                vec![range(0, u32::try_from(generated.len()).unwrap(), 1)],
            ),
            function("unused", vec![range(body_start, body_end, 0)]),
        ];
        let cov = load_single_mapped_file(
            &dir.path().join("coverage.json"),
            &path,
            generated,
            &map,
            &functions,
        );
        assert_eq!(cov.f["0"], 0, "uncalled function must report 0 hits");
    }

    #[test]
    fn curried_arrow_function_attributes_outer_and_inner_separately() {
        let source = "export const make = (cfg) => (req) => handle(cfg, req);\n";
        let generated = "const make = (cfg) => (req) => handle(cfg, req);\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("curry.ts");
        std::fs::write(&path, source).unwrap();

        let orig_outer = u32::try_from(source.find("(cfg)").unwrap()).unwrap();
        let orig_inner = u32::try_from(source.find("(req)").unwrap()).unwrap();
        let orig_body = u32::try_from(source.find("handle").unwrap()).unwrap();
        let gen_outer = u32::try_from(generated.find("(cfg)").unwrap()).unwrap();
        let gen_inner = u32::try_from(generated.find("(req)").unwrap()).unwrap();
        let gen_body = u32::try_from(generated.find("handle").unwrap()).unwrap();
        let gen_len = u32::try_from(generated.len()).unwrap();
        let src_url = url::Url::from_file_path(&path).unwrap().to_string();

        let build_map = |mappings| {
            srcmap_sourcemap::SourceMap::builder()
                .sources([src_url.clone()])
                .sources_content([Some(source.to_string())])
                .mappings(mappings)
                .build()
        };

        // 1. Outer called twice, inner never called.
        let full_map = build_map(vec![
            mapping(0, 0, 0, 0, 0),
            mapping(0, gen_outer, 0, 0, orig_outer),
            mapping(0, gen_inner, 0, 0, orig_inner),
            mapping(0, gen_body, 0, 0, orig_body),
        ]);
        let cov = load_single_mapped_file(
            &dir.path().join("coverage.json"),
            &path,
            generated,
            &full_map,
            &[
                function("", vec![range(0, gen_len, 1)]),
                function("make", vec![range(gen_outer, gen_len - 2, 2)]),
                function("", vec![range(gen_inner, gen_len - 2, 0)]),
            ],
        );
        assert_eq!(cov.f["0"], 2, "outer curried arrow ran twice");
        assert_eq!(cov.f["1"], 0, "inner curried arrow never ran");

        // 2. Sparse col-0 header mapping on an uncalled curried arrow must not
        // GLB-snap `outer` backwards onto the module wrapper.
        let sparse_map = build_map(vec![
            mapping(0, 0, 0, 0, 0),
            mapping(0, gen_body, 0, 0, orig_body),
        ]);
        let sparse_cov = load_single_mapped_file(
            &dir.path().join("sparse-curry.json"),
            &path,
            generated,
            &sparse_map,
            &[
                function("", vec![range(0, gen_len, 1)]),
                function("make", vec![range(gen_outer, gen_len - 2, 0)]),
                function("", vec![range(gen_inner, gen_len - 2, 0)]),
            ],
        );
        assert_eq!(sparse_cov.f["0"], 0);
        assert_eq!(sparse_cov.f["1"], 0);

        // 3. Minified single-line curried arrow where outer and inner LUB-snap to one offset.
        let min_map = build_map(vec![mapping(0, gen_body, 0, 0, orig_body)]);
        let min_cov = load_single_mapped_file(
            &dir.path().join("min-curry.json"),
            &path,
            generated,
            &min_map,
            &[
                function("", vec![range(0, gen_len, 1)]),
                function("make", vec![range(gen_outer, gen_len - 2, 4)]),
                function("", vec![range(gen_inner, gen_len - 2, 4)]),
            ],
        );
        assert_eq!(min_cov.f["0"], 4);
        assert_eq!(min_cov.f["1"], 4);
    }

    #[test]
    fn multiline_curried_arrow_attributes_outer_when_opening_line_is_unmapped() {
        // Minifiers remove parens around single params so the `(` line has no
        // mapping; the parameter mapping sits on the next line.
        let source = "export const curried = (\n  cfg: { n: number },\n) => (req: number) => {\n  return cfg.n + req;\n};\n";
        let generated = "const curried=cfg=>req=>cfg.n+req;\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("multi-curry.ts");
        std::fs::write(&path, source).unwrap();

        let gen_cfg = u32::try_from(generated.find("cfg=>").unwrap()).unwrap();
        let gen_req = u32::try_from(generated.find("req=>").unwrap()).unwrap();
        let gen_body = u32::try_from(generated.find("cfg.n").unwrap()).unwrap();
        let gen_len = u32::try_from(generated.len()).unwrap();
        let map = srcmap_sourcemap::SourceMap::builder()
            .sources([url::Url::from_file_path(&path).unwrap().to_string()])
            .sources_content([Some(source.to_string())])
            .mappings(vec![
                mapping(0, 0, 0, 0, 0),
                mapping(0, gen_cfg, 0, 1, 2),
                mapping(0, gen_req, 0, 2, 6),
                mapping(0, gen_body, 0, 3, 2),
            ])
            .build();
        let cov = load_single_mapped_file(
            &dir.path().join("multi.json"),
            &path,
            generated,
            &map,
            &[
                function("", vec![range(0, gen_len, 1)]),
                function("curried", vec![range(gen_cfg, gen_len - 2, 1)]),
                function("", vec![range(gen_req, gen_len - 2, 0)]),
            ],
        );
        assert_eq!(cov.f["0"], 1, "executed outer curried arrow must report 1");
        assert_eq!(cov.f["1"], 0, "uncalled inner arrow must report 0");
    }

    #[test]
    fn empty_and_default_export_functions_preserve_fallback_counts() {
        let source = "export function empty() {}\nexport default function () {}\n";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.ts");
        std::fs::write(&path, source).unwrap();

        let mut mappings = Vec::new();
        for (line, text) in source.lines().enumerate() {
            for col in 0..text.len() {
                let l = u32::try_from(line).unwrap();
                let c = u32::try_from(col).unwrap();
                mappings.push(mapping(l, c, 0, l, c));
            }
        }
        let map = srcmap_sourcemap::SourceMap::builder()
            .sources([url::Url::from_file_path(&path).unwrap().to_string()])
            .sources_content([Some(source.to_string())])
            .mappings(mappings)
            .build();
        let first_body = u32::try_from(source.find("{}").unwrap()).unwrap();
        let second_body = u32::try_from(source.rfind("{}").unwrap()).unwrap();
        let functions = vec![
            function("", vec![range(0, u32::try_from(source.len()).unwrap(), 1)]),
            function("empty", vec![range(first_body, first_body + 2, 3)]),
            function("default", vec![range(second_body, second_body + 2, 0)]),
        ];
        let cov = load_single_mapped_file(
            &dir.path().join("coverage.json"),
            &path,
            source,
            &map,
            &functions,
        );
        assert_eq!(cov.f["0"], 3);
        assert_eq!(cov.f["1"], 0);
    }

    #[test]
    fn cross_os_coverage_root_and_relocated_virtual_source_do_not_double_rebase() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("work/repo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir_all(project.join("dist")).unwrap();
        let src_path = project.join("src/pick.ts");
        std::fs::write(&src_path, PICK_SOURCE).unwrap();
        let canonical = dunce::canonicalize(&src_path).unwrap();

        let banner = "\"use strict\";\n";
        let generated = format!("{banner}{PICK_SOURCE}");
        let mut mappings = Vec::new();
        for (line, text) in PICK_SOURCE.lines().enumerate() {
            for col in 0..text.len() {
                mappings.push(srcmap_sourcemap::Mapping {
                    generated_line: u32::try_from(line + 1).unwrap(),
                    generated_column: u32::try_from(col).unwrap(),
                    source: 0,
                    original_line: u32::try_from(line).unwrap(),
                    original_column: u32::try_from(col).unwrap(),
                    name: u32::MAX,
                    is_range_mapping: false,
                });
            }
        }
        let line_lengths: Vec<usize> = generated.split('\n').map(str::len).collect();
        let body_start = u32::try_from(generated.find("export").unwrap()).unwrap();
        let body_end = u32::try_from(generated.rfind("}\n").unwrap()).unwrap() + 1;
        let functions = vec![
            function(
                "",
                vec![range(0, u32::try_from(generated.len()).unwrap(), 1)],
            ),
            function("pick", vec![range(body_start, body_end, 1)]),
        ];
        let sources: FxHashSet<PathBuf> = std::iter::once(canonical.clone()).collect();

        // 1. Cross-OS Windows coverage_root with backslashes and file:///C:/... script URL.
        let win_map = srcmap_sourcemap::SourceMap::builder()
            .sources([r"..\src\pick.ts".to_string()])
            .sources_content([Some(PICK_SOURCE.to_string())])
            .mappings(mappings.clone())
            .build();
        let win_dump = serde_json::json!({
            "result": [{ "url": "file:///c:/ci/repo/dist/index.js", "functions": functions }],
            "source-map-cache": {
                "file:///c:/ci/repo/dist/index.js": {
                    "lineLengths": line_lengths,
                    "data": serde_json::from_str::<serde_json::Value>(&win_map.to_json()).unwrap(),
                }
            },
        });
        let win_dump_path = dir.path().join("win.json");
        std::fs::write(&win_dump_path, win_dump.to_string()).unwrap();
        let win_scope = V8ScriptScope {
            coverage_root: Some(Path::new(r"C:\ci\repo")),
            project_root: Some(&project),
            discovered_sources: Some(&sources),
        };
        let win_cov = load_v8_coverage_map(&[win_dump_path], &win_scope).unwrap();
        assert!(
            win_cov.contains_key(canonical.to_string_lossy().as_ref()),
            "cross-OS Windows coverage_root must map back to local project"
        );

        // 2. Relocated virtual webpack:// source where project_root lives INSIDE coverage_root.
        let virt_map = srcmap_sourcemap::SourceMap::builder()
            .sources(["webpack://app/./src/pick.ts".to_string()])
            .sources_content([Some(PICK_SOURCE.to_string())])
            .mappings(mappings)
            .build();
        let script_url = url::Url::from_file_path(dir.path().join("dist/index.js"))
            .unwrap()
            .to_string();
        let virt_dump = serde_json::json!({
            "result": [{ "url": script_url, "functions": functions }],
            "source-map-cache": {
                script_url: {
                    "lineLengths": line_lengths,
                    "data": serde_json::from_str::<serde_json::Value>(&virt_map.to_json()).unwrap(),
                }
            },
        });
        let virt_dump_path = dir.path().join("virt.json");
        std::fs::write(&virt_dump_path, virt_dump.to_string()).unwrap();
        let virt_scope = V8ScriptScope {
            coverage_root: Some(dir.path()),
            project_root: Some(&project),
            discovered_sources: Some(&sources),
        };
        let virt_cov = load_v8_coverage_map(&[virt_dump_path], &virt_scope).unwrap();
        assert!(
            virt_cov.contains_key(canonical.to_string_lossy().as_ref()),
            "virtual source inside project_root must not double-rebase"
        );
    }

    #[test]
    fn duplicate_sources_merge_mappings_without_double_counting() {
        let source = "export function pick(x) {\n  if (x) { return 1; }\n  return 2;\n}\n";
        let generated = format!("\"use strict\";\n{source}");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pick.ts");
        std::fs::write(&path, source).unwrap();

        let mut split_mappings = Vec::new();
        let mut idx1_mappings = Vec::new();
        for (line, text) in source.lines().enumerate() {
            let l = u32::try_from(line).unwrap();
            let source_idx = u32::from(line > 1);
            for col in 0..text.len() {
                let c = u32::try_from(col).unwrap();
                split_mappings.push(mapping(l + 1, c, source_idx, l, c));
                idx1_mappings.push(mapping(l + 1, c, 1, l, c));
            }
        }
        let body_start = u32::try_from(generated.find("export").unwrap()).unwrap();
        let body_end = u32::try_from(generated.rfind("}\n").unwrap()).unwrap() + 1;
        let tail_start = u32::try_from(generated.find("  return 2").unwrap()).unwrap();
        let functions = vec![
            function(
                "",
                vec![range(0, u32::try_from(generated.len()).unwrap(), 1)],
            ),
            function(
                "pick",
                vec![
                    range(body_start, body_end, 3),
                    range(tail_start, body_end - 1, 0),
                ],
            ),
        ];
        let map = srcmap_sourcemap::SourceMap::builder()
            .sources(["../pick.ts".to_string(), "../pick.ts".to_string()])
            .sources_content([Some(source.to_string()), Some(source.to_string())])
            .mappings(split_mappings)
            .build();
        let cov = load_single_mapped_file(
            &dir.path().join("coverage.json"),
            &path,
            &generated,
            &map,
            &functions,
        );
        assert_eq!(cov.f["0"], 3, "duplicate source must not double-count");
        let line3_counts: Vec<u32> = cov
            .statement_map
            .iter()
            .filter(|(_, loc)| loc.start.line == 3)
            .map(|(id, _)| cov.s[id])
            .collect();
        assert_eq!(
            line3_counts,
            vec![0],
            "second duplicate source index mapping must be preserved"
        );

        // When one duplicate source index has stale embedded content (with
        // conflicting mappings into the zero-count tail) and the other matches
        // disk, keep only the fresh index's mappings.
        let mut stale_and_fresh = idx1_mappings;
        for (line, text) in source.lines().enumerate() {
            let l = u32::try_from(line).unwrap();
            for col in 0..text.len() {
                let c = u32::try_from(col).unwrap();
                // Map every line of the stale index to line 3 (`return 2`, count 0)
                // so failing to drop stale index 0 would corrupt `f["0"]` to 0.
                stale_and_fresh.push(mapping(3, 2, 0, l, c));
            }
        }
        let mixed_map = srcmap_sourcemap::SourceMap::builder()
            .sources(["../pick.ts".to_string(), "../pick.ts".to_string()])
            .sources_content([
                Some("stale content\n".to_string()),
                Some(source.to_string()),
            ])
            .mappings(stale_and_fresh)
            .build();
        let mixed_cov = load_single_mapped_file(
            &dir.path().join("mixed.json"),
            &path,
            &generated,
            &mixed_map,
            &functions,
        );
        assert_eq!(mixed_cov.f["0"], 3);
    }

    #[test]
    fn project_under_ancestor_node_modules_accepts_own_files_and_rejects_deps() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("node_modules/my-app");
        let own = project.join("src/a.js");
        let dep = project.join("node_modules/pkg/b.js");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dep.parent().unwrap()).unwrap();
        std::fs::write(&own, "export const a = 1;\n").unwrap();
        std::fs::write(&dep, "export const b = 2;\n").unwrap();

        let scope = V8ScriptScope {
            coverage_root: None,
            project_root: Some(&project),
            discovered_sources: None,
        };
        assert_eq!(
            project_path(&own, false, &scope),
            Some(dunce::canonicalize(&own).unwrap())
        );
        assert_eq!(project_path(&dep, false, &scope), None);
    }
}
