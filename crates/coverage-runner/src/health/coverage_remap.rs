//! Remap V8 scripts through their source maps to Istanbul functions of the
//! original files.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::source_map_cache::{
    SourceMapCacheEntry, file_url_to_path, parse_source_map_cache, resolve_original_source,
    source_map_base_dir,
};
use fallow_io::path_guard::lexically_normalized;
use fallow_io::read_guard::leaves_root;
use fallow_v8_coverage::V8CoverageDump;
use oxc_coverage_instrument::{FileCoverage, FnEntry, Location, Position};
use rustc_hash::FxHashMap;
use srcmap_sourcemap::{GeneratedLocation, GeneratedOffsetLookup, SourceMap};
use tempfile::TempDir;

use super::coverage::ensure_temp_dir;
use super::coverage_inputs;
use super::optimization_target::{FunctionStart, InnerIterationIndex, InnerIterations};

enum GeneratedPositionLookup<'a> {
    SourceText {
        offsets: Utf16OffsetIndex,
        lookup: GeneratedOffsetLookup<'a>,
    },
    V8LineOffsets(fallow_v8_coverage::LineOffsetTable),
}

impl GeneratedPositionLookup<'_> {
    fn generated_position_for_offset(&self, v8_source_offset: u32) -> Option<GeneratedLocation> {
        match self {
            Self::SourceText { offsets, lookup } => {
                let byte_offset = offsets.byte_offset(v8_source_offset)?;
                lookup.byte_offset_to_position(byte_offset)
            }
            Self::V8LineOffsets(line_offsets) => {
                let pos = line_offsets.position(v8_source_offset);
                Some(GeneratedLocation {
                    line: pos.line.saturating_sub(1),
                    column: pos.column,
                })
            }
        }
    }

    fn original_position_for_offset(
        &self,
        sourcemap: &SourceMap,
        v8_source_offset: u32,
    ) -> Option<srcmap_sourcemap::OriginalLocation> {
        let position = self.generated_position_for_offset(v8_source_offset)?;
        sourcemap.original_position_for(position.line, position.column)
    }
}

#[derive(Debug, Clone)]
struct RemappedFunction {
    path: PathBuf,
    name: String,
    decl: Location,
    loc: Location,
    /// Invocation count, saturated at `u32::MAX` (4,294,967,295).
    ///
    /// V8 reports a `u64` count, and the runtime report carries `u64`
    /// invocations. The remap writes an Istanbul file through
    /// `oxc_coverage_instrument::FileCoverage`, whose per-function `f` counts
    /// are `u32`, so a function called more often than the ceiling reports the
    /// ceiling. Only very hot helpers in long runs reach it. A wider count needs
    /// a coordinated release of the Istanbul type and `fallow-cov-protocol`.
    hits: u32,
    inner: Option<InnerIterations>,
}

struct RemappedScript {
    functions: Vec<RemappedFunction>,
    residual_script: Option<fallow_v8_coverage::ScriptCoverage>,
}

/// The result of the remap of one script.
#[derive(Default)]
struct RemapOutcome {
    /// `None` when no function of the script maps to an original file.
    remapped: Option<RemappedScript>,
    /// True when a function maps to a file outside the project root. The
    /// companion gets no V8 coverage of such a script.
    rejected_outside_root: bool,
}

#[derive(Debug, Clone)]
struct AccumulatedFunction {
    entry: FnEntry,
    /// Sum of the remapped hits across scripts. It saturates at the same
    /// `u32::MAX` ceiling as [`RemappedFunction::hits`].
    hits: u32,
}

/// Dedup key for merging V8-remapped functions across overlapping script
/// dumps. NOT the protocol's `fallow_cov_protocol::FunctionIdentity` (the
/// cross-surface join key); this is a purely local position-based key used to
/// coalesce the same physical function seen in multiple coverage scripts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RemappedFnKey {
    name: String,
    decl_start: (u32, u32),
    loc_start: (u32, u32),
    loc_end: (u32, u32),
}

impl RemappedFunction {
    fn key(&self) -> RemappedFnKey {
        RemappedFnKey {
            name: self.name.clone(),
            decl_start: (self.decl.start.line, self.decl.start.column),
            loc_start: (self.loc.start.line, self.loc.start.column),
            loc_end: (self.loc.end.line, self.loc.end.column),
        }
    }
}

/// Write the files that replace one V8 dump for the companion. `None` when the
/// companion can read the dump itself.
pub(super) fn preprocess_v8_coverage_file(
    root: &Path,
    dump: V8CoverageDump,
    temp_dir: &mut Option<TempDir>,
    inner_iterations: &mut InnerIterationIndex,
    index: usize,
) -> Result<Option<coverage_inputs::PreparedDump>, String> {
    let cache = dump
        .source_map_cache
        .as_ref()
        .map_or_default(parse_source_map_cache);

    let (scripts, dropped) = coverage_inputs::scripts_inside_root(root, dump.result);
    let RemappedDump {
        files: remapped_files,
        raw_scripts,
        mut residual_scripts,
        dropped: dropped_mapped,
    } = remap_dump_scripts(root, scripts, &cache, inner_iterations);
    record_raw_scripts(inner_iterations, &raw_scripts);
    if remapped_files.is_empty() && dropped + dropped_mapped == 0 {
        return Ok(None);
    }
    // Node internals, evaluated code and dependencies are not project code.
    // Without this filter, each mapped capture has a second file, and the
    // companion refuses a single capture without a license.
    let keep_all = remapped_files.is_empty();
    residual_scripts.extend(raw_scripts.into_iter().filter(|script| {
        keep_all
            || file_url_to_path(&script.url)
                .is_some_and(|path| !inner_iterations.is_dependency(&path))
    }));

    let temp_root = ensure_temp_dir(temp_dir)?;
    let remapped_path = (!remapped_files.is_empty())
        .then(|| temp_root.join(format!("coverage-remapped-{index}.json")));
    if let Some(remapped_path) = &remapped_path {
        write_istanbul_coverage_file(remapped_path, &remapped_files)?;
    }
    let residual_path = write_residual_coverage(temp_root, index, residual_scripts)?;
    Ok(Some((remapped_path, residual_path)))
}

/// Keep the block totals of scripts without a source map.
fn record_raw_scripts(
    inner_iterations: &mut InnerIterationIndex,
    scripts: &[fallow_v8_coverage::ScriptCoverage],
) {
    for script in scripts {
        if let Some(path) = file_url_to_path(&script.url) {
            inner_iterations.record_raw_script(&path, &script.functions);
        }
    }
}

/// The scripts of one V8 dump after the source-map remap.
#[derive(Default)]
struct RemappedDump {
    /// The functions of the mapped scripts, by original file.
    files: BTreeMap<PathBuf, BTreeMap<RemappedFnKey, AccumulatedFunction>>,
    /// The scripts without a source map. Their offsets describe the file that
    /// the script URL names.
    raw_scripts: Vec<fallow_v8_coverage::ScriptCoverage>,
    /// The scripts, or the functions of a script, that have a source map but
    /// did not map. Their offsets describe the executed text, which can differ
    /// from the file that the script URL names.
    residual_scripts: Vec<fallow_v8_coverage::ScriptCoverage>,
    /// The count of the scripts that the companion must not get: a function
    /// maps to a file outside the project root, or no text agrees with the
    /// offsets.
    dropped: usize,
}

/// Split V8 scripts into source-map-remapped Istanbul functions and the
/// scripts that stay V8 coverage.
fn remap_dump_scripts(
    root: &Path,
    scripts: Vec<fallow_v8_coverage::ScriptCoverage>,
    cache: &FxHashMap<String, SourceMapCacheEntry>,
    inner_iterations: &mut InnerIterationIndex,
) -> RemappedDump {
    let mut dump = RemappedDump::default();

    for script in scripts {
        let Some(entry) = cache.get(&script.url) else {
            dump.raw_scripts.push(script);
            continue;
        };
        let fallback_source = if entry.line_lengths.is_empty() {
            let Some(source) = validated_fallback_source(root, &script) else {
                // No text agrees with the offsets, so the companion must not
                // join them with the file on disk.
                dump.dropped += 1;
                continue;
            };
            Some(source)
        } else {
            None
        };
        let outcome =
            remap_script_with_source_map(root, &script, entry, fallback_source.as_deref());
        if outcome.rejected_outside_root {
            dump.dropped += 1;
        }
        let Some(mapped) = outcome.remapped else {
            if !outcome.rejected_outside_root {
                dump.residual_scripts.push(script);
            }
            continue;
        };
        inner_iterations.record_function_starts(
            mapped
                .functions
                .iter()
                .filter_map(|function| {
                    function.inner.map(|inner| FunctionStart {
                        path: function.path.clone(),
                        line: function.decl.start.line,
                        column: function.decl.start.column,
                        inner,
                    })
                })
                .collect(),
        );
        merge_remapped_functions(&mut dump.files, mapped.functions);
        dump.residual_scripts.extend(mapped.residual_script);
    }

    if dump.dropped > 0 {
        tracing::debug!(
            dropped = dump.dropped,
            "dropped V8 coverage that maps outside the project root or has no matching text"
        );
    }
    dump
}

/// The end offset of the module function. It is the UTF-16 length of the
/// executed text.
fn module_range_end(functions: &[fallow_v8_coverage::FunctionCoverage]) -> Option<u32> {
    let module = functions
        .iter()
        .find(|function| is_module_function(function))?;
    Some(module.ranges.first()?.end_offset)
}

/// The text of the generated script on disk, when it can be the executed text.
/// The file can be stale or not transpiled, so its length must agree with the
/// module function. Node removes a byte order mark before it compiles a module,
/// so the text without the mark can also agree. A script without a range at
/// module function has no length to compare.
fn validated_fallback_source(
    root: &Path,
    script: &fallow_v8_coverage::ScriptCoverage,
) -> Option<String> {
    let text = coverage_inputs::generated_source(root, script)?;
    let Some(executed_len) = module_range_end(&script.functions) else {
        return Some(text);
    };
    let agrees = |text: &str| {
        u32::try_from(text.encode_utf16().count()).is_ok_and(|len| len == executed_len)
    };
    if agrees(&text) {
        return Some(text);
    }
    text.strip_prefix('\u{FEFF}')
        .filter(|text| agrees(text))
        .map(str::to_owned)
}

/// The path of a mapped source, when it is inside `root`. A missing file must
/// lie below the root, and no link on its path may leave the root. A `..`
/// applies by text, as in a URL. The check makes no system call for a path on
/// another Windows volume or network share.
fn mapped_source_inside_root(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = lexically_normalized(path);
    (path.is_absolute() && !leaves_root(root, &path))
        .then(|| dunce::canonicalize(&path).unwrap_or(path))
}

/// Whether `function` is the module function of V8, which has no static
/// counterpart.
fn is_module_function(function: &fallow_v8_coverage::FunctionCoverage) -> bool {
    function.function_name.is_empty()
        && function
            .ranges
            .first()
            .is_some_and(|range| range.start_offset == 0)
}

/// Whether the source map of the script at `url` names that same file as an
/// original file.
fn maps_to_itself(url: &str, remapped: &[RemappedFunction]) -> bool {
    file_url_to_path(url)
        .and_then(|path| dunce::canonicalize(path).ok())
        .is_some_and(|path| remapped.iter().any(|function| function.path == path))
}

/// Map the functions of one script. The line lengths of `entry` describe the
/// executed text. `fallback_source` is the text for an entry without them.
fn remap_script_with_source_map(
    root: &Path,
    script: &fallow_v8_coverage::ScriptCoverage,
    entry: &SourceMapCacheEntry,
    fallback_source: Option<&str>,
) -> RemapOutcome {
    let positions = match fallback_source {
        Some(source) => Some(GeneratedPositionLookup::SourceText {
            offsets: Utf16OffsetIndex::new(source),
            lookup: GeneratedOffsetLookup::new(source),
        }),
        None => fallow_v8_coverage::LineOffsetTable::from_v8_line_lengths(&entry.line_lengths)
            .map(GeneratedPositionLookup::V8LineOffsets),
    };
    let Some(positions) = positions else {
        return RemapOutcome::default();
    };
    let Some(sourcemap) = entry.parse_map(fallback_source) else {
        return RemapOutcome::default();
    };
    let mut rejected_outside_root = false;
    let mut remapped = Vec::new();
    let mut residual_functions = Vec::new();

    let base = source_map_base_dir(&script.url, entry.url.as_deref());
    let mut paths = FxHashMap::default();
    let mut resolve = |index| {
        paths
            .entry(index)
            .or_insert_with(|| {
                let path =
                    resolve_original_source(sourcemap.source(index), base.as_deref(), Some(root))?;
                let inside = mapped_source_inside_root(root, &path);
                rejected_outside_root |= inside.is_none();
                inside
            })
            .clone()
    };
    for function in &script.functions {
        match remap_function(function, &sourcemap, &positions, &mut resolve) {
            Some(mapped) => remapped.push(mapped),
            None if is_module_function(function) => {}
            None => residual_functions.push(function.clone()),
        }
    }

    // A residual script would hand the rejected functions to the companion. A
    // script that is its own original file (`tsx`) has offsets that do not
    // describe that file, and its other functions are helpers of the
    // transpiler.
    let keeps_residual = !residual_functions.is_empty()
        && !rejected_outside_root
        && !maps_to_itself(&script.url, &remapped);
    let residual_script = keeps_residual.then(|| fallow_v8_coverage::ScriptCoverage {
        script_id: script.script_id.clone(),
        url: script.url.clone(),
        functions: residual_functions,
    });

    RemapOutcome {
        remapped: (!remapped.is_empty()).then_some(RemappedScript {
            functions: remapped,
            residual_script,
        }),
        rejected_outside_root,
    }
}

/// Maps V8 UTF-16 source offsets to UTF-8 byte offsets for one script.
///
/// The index walks the source once. Each lookup is then a binary search over
/// the non-ASCII characters, so a remap of many functions costs the source
/// length plus a logarithm for each function, not the offset for each
/// function. An ASCII source keeps no table, because each UTF-16 offset is
/// equal to its byte offset.
struct Utf16OffsetIndex {
    /// The non-ASCII characters in source order. Between two entries, and
    /// before the first and after the last one, the text is ASCII.
    non_ascii: Vec<NonAsciiChar>,
    /// UTF-16 length of the whole source.
    utf16_len: u32,
}

#[derive(Clone, Copy)]
struct NonAsciiChar {
    utf16_start: u32,
    byte_start: u32,
    utf16_width: u8,
    byte_width: u8,
}

#[cfg(test)]
thread_local! {
    /// Source characters that the UTF-16 offset lookups walked on this thread,
    /// so a test can pin one walk for each remapped script.
    static UTF16_CHARS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_utf16_chars_walked(chars: usize) {
    UTF16_CHARS_WALKED.with(|walked| walked.set(walked.get() + chars));
}

impl Utf16OffsetIndex {
    fn new(source: &str) -> Self {
        #[cfg(test)]
        note_utf16_chars_walked(source.chars().count());
        if source.is_ascii() {
            return Self {
                non_ascii: Vec::new(),
                utf16_len: u32::try_from(source.len()).unwrap_or(u32::MAX),
            };
        }
        let mut non_ascii = Vec::new();
        let mut utf16_offset = 0u32;
        for (byte_offset, ch) in source.char_indices() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a char is at most 2 UTF-16 units and 4 UTF-8 bytes"
            )]
            let (utf16_width, byte_width) = (ch.len_utf16() as u8, ch.len_utf8() as u8);
            if !ch.is_ascii() {
                non_ascii.push(NonAsciiChar {
                    utf16_start: utf16_offset,
                    byte_start: u32::try_from(byte_offset).unwrap_or(u32::MAX),
                    utf16_width,
                    byte_width,
                });
            }
            utf16_offset = utf16_offset.saturating_add(u32::from(utf16_width));
        }
        Self {
            non_ascii,
            utf16_len: utf16_offset,
        }
    }

    /// The byte offset of a UTF-16 offset, or `None` for an offset past the
    /// end or inside a surrogate pair.
    fn byte_offset(&self, target: u32) -> Option<u32> {
        if target > self.utf16_len {
            return None;
        }
        let preceding = self
            .non_ascii
            .partition_point(|ch| ch.utf16_start <= target);
        let Some(ch) = preceding.checked_sub(1).map(|index| self.non_ascii[index]) else {
            return Some(target);
        };
        if target == ch.utf16_start {
            return Some(ch.byte_start);
        }
        let past_char = ch.utf16_start + u32::from(ch.utf16_width);
        if target < past_char {
            return None;
        }
        Some(ch.byte_start + u32::from(ch.byte_width) + (target - past_char))
    }
}

#[cfg(test)]
fn utf16_source_offset_to_byte_offset(source: &str, target_offset: u32) -> Option<u32> {
    let mut utf16_offset = 0u32;
    for (byte_offset, ch) in source.char_indices() {
        note_utf16_chars_walked(1);
        if utf16_offset == target_offset {
            return u32::try_from(byte_offset).ok();
        }
        utf16_offset = utf16_offset.checked_add(ch.len_utf16() as u32)?;
        if utf16_offset > target_offset {
            return None;
        }
    }
    if utf16_offset == target_offset {
        return u32::try_from(source.len()).ok();
    }
    None
}

fn remap_function(
    function: &fallow_v8_coverage::FunctionCoverage,
    sourcemap: &SourceMap,
    positions: &GeneratedPositionLookup<'_>,
    resolve_source: &mut impl FnMut(u32) -> Option<PathBuf>,
) -> Option<RemappedFunction> {
    let outer = function.ranges.first().copied()?;
    let start_lookup = positions.original_position_for_offset(sourcemap, outer.start_offset)?;
    let path = resolve_source(start_lookup.source)?;
    let end_lookup = positions
        .original_position_for_offset(sourcemap, outer.end_offset)
        .filter(|lookup| lookup.source == start_lookup.source);
    let end_line = end_lookup
        .as_ref()
        .map_or(start_lookup.line, |lookup| lookup.line)
        .saturating_add(1);
    let end_column = end_lookup
        .as_ref()
        .map_or(start_lookup.column, |lookup| lookup.column);
    let name = start_lookup
        .name
        .map(|index| sourcemap.name(index).to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| (!function.function_name.is_empty()).then_some(function.function_name.clone()))
        .unwrap_or_else(|| "(anonymous)".to_owned());

    Some(RemappedFunction {
        path,
        name,
        decl: Location {
            start: Position {
                line: start_lookup.line.saturating_add(1),
                column: start_lookup.column,
            },
            end: Position {
                line: start_lookup.line.saturating_add(1),
                column: start_lookup.column,
            },
        },
        loc: Location {
            start: Position {
                line: start_lookup.line.saturating_add(1),
                column: start_lookup.column,
            },
            end: Position {
                line: end_line,
                column: end_column,
            },
        },
        // Saturate at the u32 ceiling of the Istanbul `f` map. See
        // `RemappedFunction::hits`.
        hits: outer.count.min(u64::from(u32::MAX)) as u32,
        inner: InnerIterations::from_v8_function(function),
    })
}

fn merge_remapped_functions(
    target: &mut BTreeMap<PathBuf, BTreeMap<RemappedFnKey, AccumulatedFunction>>,
    functions: Vec<RemappedFunction>,
) {
    for function in functions {
        let key = function.key();
        let file = target.entry(function.path).or_default();
        let entry = file.entry(key).or_insert_with(|| AccumulatedFunction {
            entry: FnEntry {
                name: function.name.clone(),
                line: function.decl.start.line,
                decl: function.decl.clone(),
                loc: function.loc.clone(),
            },
            hits: 0,
        });
        entry.hits = entry.hits.saturating_add(function.hits);
        if location_precedes(&function.loc.start, &entry.entry.loc.start) {
            entry.entry.loc.start = function.loc.start.clone();
        }
        if location_precedes(&entry.entry.loc.end, &function.loc.end) {
            entry.entry.loc.end = function.loc.end.clone();
        }
    }
}

fn location_precedes(left: &Position, right: &Position) -> bool {
    left.line < right.line || (left.line == right.line && left.column < right.column)
}

fn write_istanbul_coverage_file(
    output_path: &Path,
    files: &BTreeMap<PathBuf, BTreeMap<RemappedFnKey, AccumulatedFunction>>,
) -> Result<(), String> {
    let mut root = BTreeMap::new();
    for (path, functions) in files {
        let mut fn_map = BTreeMap::new();
        let mut f = BTreeMap::new();
        for (index, function) in functions.values().enumerate() {
            let id = index.to_string();
            fn_map.insert(id.clone(), function.entry.clone());
            f.insert(id, function.hits);
        }
        root.insert(
            path.to_string_lossy().into_owned(),
            FileCoverage {
                path: path.to_string_lossy().into_owned(),
                statement_map: BTreeMap::new(),
                fn_map,
                branch_map: BTreeMap::new(),
                s: BTreeMap::new(),
                f,
                b: BTreeMap::new(),
                b_t: None,
                input_source_map: None,
            },
        );
    }

    let bytes = serde_json::to_vec(&root).map_err(|err| {
        format!(
            "failed to serialize remapped istanbul coverage {}: {err}",
            output_path.display()
        )
    })?;
    fs::write(output_path, bytes).map_err(|err| {
        format!(
            "failed to write remapped istanbul coverage {}: {err}",
            output_path.display()
        )
    })
}

/// Write the residual (non-remapped) V8 scripts to a temp file, if any.
fn write_residual_coverage(
    temp_root: &Path,
    index: usize,
    residual_scripts: Vec<fallow_v8_coverage::ScriptCoverage>,
) -> Result<Option<PathBuf>, String> {
    if residual_scripts.is_empty() {
        return Ok(None);
    }
    let residual_path = temp_root.join(format!("coverage-residual-{index}.json"));
    let residual_dump = V8CoverageDump {
        result: residual_scripts,
        source_map_cache: None,
    };
    fs::write(
        &residual_path,
        serde_json::to_vec(&residual_dump).map_err(|err| {
            format!(
                "failed to serialize residual v8 coverage {}: {err}",
                residual_path.display()
            )
        })?,
    )
    .map_err(|err| {
        format!(
            "failed to write residual v8 coverage {}: {err}",
            residual_path.display()
        )
    })?;
    Ok(Some(residual_path))
}

#[cfg(test)]
mod tests {
    use super::super::coverage::prepare_coverage_sources;
    use super::*;
    use fallow_cov_protocol::CoverageSource;
    use url::Url;

    fn file_url(path: &Path) -> String {
        Url::from_file_path(path)
            .unwrap_or_else(|()| panic!("failed to convert {} to file url", path.display()))
            .to_string()
    }

    #[test]
    fn keeps_same_line_functions_separate_when_columns_differ() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let output = root.join("coverage-final.json");
        let file = dunce::canonicalize(&root)
            .unwrap_or_else(|_| root.clone())
            .join("app.ts");

        let mut files: BTreeMap<PathBuf, BTreeMap<RemappedFnKey, AccumulatedFunction>> =
            BTreeMap::new();
        merge_remapped_functions(
            &mut files,
            vec![
                RemappedFunction {
                    path: file.clone(),
                    name: "alpha".to_owned(),
                    decl: location(1, 0, 1, 0),
                    loc: location(1, 0, 1, 4),
                    hits: 1,
                    inner: None,
                },
                RemappedFunction {
                    path: file.clone(),
                    name: "alpha".to_owned(),
                    decl: location(1, 8, 1, 8),
                    loc: location(1, 8, 1, 12),
                    hits: 2,
                    inner: None,
                },
            ],
        );
        write_istanbul_coverage_file(&output, &files)
            .unwrap_or_else(|err| panic!("failed to write remapped coverage: {err}"));

        let parsed: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&output)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", output.display())),
        )
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", output.display()));
        let key = file.to_string_lossy().into_owned();

        assert_eq!(parsed[&key]["fnMap"].as_object().unwrap().len(), 2);
        assert_eq!(parsed[&key]["f"]["0"], 1);
        assert_eq!(parsed[&key]["f"]["1"], 2);
    }

    fn location(start_line: u32, start_column: u32, end_line: u32, end_column: u32) -> Location {
        Location {
            start: Position {
                line: start_line,
                column: start_column,
            },
            end: Position {
                line: end_line,
                column: end_column,
            },
        }
    }

    #[test]
    fn utf16_offset_maps_surrogate_pairs_to_byte_offsets() {
        // "a😀b": 'a'=1 byte/1 utf16, '😀'=4 bytes/2 utf16, 'b'=1 byte/1 utf16.
        let s = "a😀b";
        assert_eq!(utf16_source_offset_to_byte_offset(s, 0), Some(0));
        assert_eq!(utf16_source_offset_to_byte_offset(s, 1), Some(1)); // start of emoji
        assert_eq!(utf16_source_offset_to_byte_offset(s, 3), Some(5)); // start of 'b'
        assert_eq!(utf16_source_offset_to_byte_offset(s, 4), Some(6)); // end of string
        // An offset landing inside the surrogate pair is unmappable.
        assert_eq!(utf16_source_offset_to_byte_offset(s, 2), None);
        // Past the end is unmappable.
        assert_eq!(utf16_source_offset_to_byte_offset(s, 5), None);

        let ascii = "alpha\nbeta";
        for (utf16_offset, byte_offset) in [(0, 0), (5, 5), (6, 6), (10, 10)] {
            assert_eq!(
                utf16_source_offset_to_byte_offset(ascii, utf16_offset),
                Some(byte_offset)
            );
        }
        assert_eq!(utf16_source_offset_to_byte_offset(ascii, 11), None);

        assert_eq!(utf16_source_offset_to_byte_offset("", 0), Some(0));
        assert_eq!(utf16_source_offset_to_byte_offset("", 1), None);
        assert_eq!(utf16_source_offset_to_byte_offset("å", 0), Some(0));
        assert_eq!(utf16_source_offset_to_byte_offset("å", 1), Some(2));
        assert_eq!(utf16_source_offset_to_byte_offset("å", 2), None);
        assert_eq!(utf16_source_offset_to_byte_offset("a😀b\nc", 4), Some(6));
        assert_eq!(utf16_source_offset_to_byte_offset("a😀b\nc", 5), Some(7));
        assert_eq!(utf16_source_offset_to_byte_offset("a😀b\nc", 6), Some(8));
    }

    /// Every offset of a string maps through the index exactly as through
    /// the char walk, including offsets inside a surrogate pair and past the
    /// end.
    fn assert_index_matches_char_walk(source: &str) {
        let index = Utf16OffsetIndex::new(source);
        let utf16_len = u32::try_from(source.encode_utf16().count()).unwrap_or(u32::MAX);
        for offset in 0..=utf16_len.saturating_add(2) {
            assert_eq!(
                index.byte_offset(offset),
                utf16_source_offset_to_byte_offset(source, offset),
                "offset {offset} in {source:?}"
            );
        }
    }

    /// Remaps one generated script with `functions` functions and one
    /// non-ASCII character, and returns the remapped function count and the
    /// source characters that the UTF-16 offset lookups walked.
    fn remap_chars_walked(root: &Path, functions: usize) -> (usize, usize, usize) {
        let mut generated = String::from("const smile = \"é\";\n");
        let sources = ["even.ts", "odd.ts"];
        let mut mappings = String::new();
        let mut starts = Vec::with_capacity(functions);
        let mut utf16_len = generated.encode_utf16().count();
        for i in 0..functions {
            // Alternate between the two sources and advance a line after each pair.
            mappings.push_str(match i {
                0 => ";AAAA",
                _ if i.is_multiple_of(2) => ";ADCA",
                _ => ";ACAA",
            });
            starts.push(utf16_len);
            let line = format!("function f{i}() {{}}\n");
            utf16_len += line.len();
            generated.push_str(&line);
        }
        let generated_path = root.join(format!("bundle-{functions}.js"));
        std::fs::write(&generated_path, &generated)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", generated_path.display()));
        let ranges: Vec<serde_json::Value> = starts
            .iter()
            .enumerate()
            .map(|(i, start)| {
                serde_json::json!({
                    "functionName": format!("f{i}"),
                    "ranges": [{"startOffset": start, "endOffset": start + 10, "count": 1}],
                    "isBlockCoverage": false
                })
            })
            .collect();
        let script: fallow_v8_coverage::ScriptCoverage =
            serde_json::from_value(serde_json::json!({
                "scriptId": "1",
                "url": file_url(&generated_path),
                "functions": ranges,
            }))
            .unwrap_or_else(|err| panic!("failed to build script coverage: {err}"));
        let entry: SourceMapCacheEntry = serde_json::from_value(serde_json::json!({
            "url": "bundle.js.map",
            "data": {
                "version": 3,
                "sources": sources,
                "names": [],
                "mappings": mappings
            }
        }))
        .unwrap_or_else(|err| panic!("failed to build source map entry: {err}"));

        UTF16_CHARS_WALKED.with(|walked| walked.set(0));
        let remapped = remap_script_with_source_map(root, &script, &entry, Some(&generated))
            .remapped
            .expect("remap both sources");
        for (index, function) in remapped.functions.iter().enumerate() {
            assert!(function.path.ends_with(sources[index % 2]));
        }
        let walked = UTF16_CHARS_WALKED.with(std::cell::Cell::get);
        (remapped.functions.len(), walked, generated.chars().count())
    }

    #[test]
    fn source_map_remap_walks_each_script_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        for functions in [1000, 2000] {
            let (remapped, walked, chars) = remap_chars_walked(&root, functions);
            assert_eq!(remapped, functions);
            // A char walk for each lookup reads about functions * chars / 2
            // characters.
            assert_eq!(walked, chars, "{functions} functions");
        }
    }

    /// Runs one V8 dump with one mapped script through the preprocessing step
    /// and returns the prepared sources, each with its parsed JSON.
    fn prepare(
        root: &Path,
        script: &Path,
        function: &serde_json::Value,
        entry: &serde_json::Value,
    ) -> Vec<(CoverageSource, serde_json::Value)> {
        let url = file_url(script);
        let dump = serde_json::json!({
            "result": [{ "scriptId": "1", "url": url, "functions": [function] }],
            "source-map-cache": { url: entry }
        });
        let dump_path = root.join("coverage-v8.json");
        std::fs::write(&dump_path, dump.to_string()).expect("write dump");
        let prepared = prepare_coverage_sources(root, &dump_path).expect("prepare");
        prepared
            .sources
            .iter()
            .map(|source| {
                let (CoverageSource::Istanbul { path } | CoverageSource::V8 { path }) = source
                else {
                    panic!("expected a coverage file: {source:?}");
                };
                let text = std::fs::read_to_string(path).expect("read source");
                (
                    source.clone(),
                    serde_json::from_str(&text).expect("parse source"),
                )
            })
            .collect()
    }

    /// A project root with a `src` and a `dist` folder, next to a folder
    /// `elsewhere` that holds `secret.ts`.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(dir.path()).expect("canonical");
        for folder in ["project/src", "project/dist", "elsewhere"] {
            std::fs::create_dir_all(base.join(folder)).expect("mkdir");
        }
        std::fs::write(base.join("elsewhere/secret.ts"), "export {};\n").expect("write");
        (dir, base.join("project"))
    }

    /// `tsx` and the Node type transform run JavaScript that differs from the
    /// file that the script URL names. Only the line lengths of the cache
    /// describe the executed text.
    #[test]
    fn line_lengths_win_over_a_file_that_differs_from_the_executed_script() {
        let (_dir, root) = project();
        let app = root.join("src").join("app.ts");
        std::fs::write(&app, "interface A {\n  x: string;\n}\nfunction beta() {}\n")
            .expect("write");

        // Executed text: "'use strict'\nfunction beta() {}".
        let sources = prepare(
            &root,
            &app,
            &serde_json::json!({
                "functionName": "beta",
                "ranges": [{"startOffset": 13, "endOffset": 31, "count": 3}],
                "isBlockCoverage": false
            }),
            &serde_json::json!({
                "url": null,
                "data": {"version": 3, "sources": [file_url(&app)], "names": [], "mappings": ";AAGA"},
                "lineLengths": [12, 18]
            }),
        );

        let [(CoverageSource::Istanbul { .. }, json)] = sources.as_slice() else {
            panic!("expected only remapped coverage: {sources:?}");
        };
        let file = &json[app.to_string_lossy().as_ref()];
        assert_eq!(file["fnMap"]["0"]["line"], 4, "{json}");
        assert_eq!(file["f"]["0"], 3);
    }

    /// The companion counts the coverage files to find a single capture, which
    /// needs no license. So parts without project functions give no second file.
    #[test]
    fn a_mapped_capture_without_other_project_functions_gives_one_source() {
        let (_dir, root) = project();
        let app = root.join("src").join("app.ts");
        std::fs::write(&app, "function beta() {}\n").expect("write");
        let range = |name: &str, start: u32, end: u32| {
            serde_json::json!({
                "functionName": name,
                "ranges": [{"startOffset": start, "endOffset": end, "count": 1}],
                "isBlockCoverage": false
            })
        };
        let dependency = file_url(&root.join("node_modules").join("pkg").join("index.js"));
        let kinds = |script: &Path, unmapped: serde_json::Value| {
            let url = file_url(script);
            let dump = serde_json::json!({
                "result": [
                    { "scriptId": "1", "url": "node:fs", "functions": [range("open", 5, 9)] },
                    { "scriptId": "3", "url": "", "functions": [range("evaluated", 5, 9)] },
                    { "scriptId": "4", "url": dependency, "functions": [range("dep", 5, 9)] },
                    { "scriptId": "2", "url": url, "functions": [unmapped, range("beta", 13, 31)] }
                ],
                "source-map-cache": { url: {
                    "url": null,
                    "data": {"version": 3, "sources": [file_url(&app)], "names": [], "mappings": ";AAAA"},
                    "lineLengths": [12, 18]
                }}
            });
            let dump_path = root.join("coverage-v8.json");
            std::fs::write(&dump_path, dump.to_string()).expect("write dump");
            let prepared = prepare_coverage_sources(&root, &dump_path).expect("prepare");
            prepared
                .sources
                .iter()
                .map(|source| matches!(source, CoverageSource::Istanbul { .. }))
                .collect::<Vec<_>>()
        };

        let bundle = root.join("dist/bundle.js");
        assert_eq!(kinds(&bundle, range("", 0, 31)), [true]);
        assert_eq!(kinds(&app, range("__helper", 2, 9)), [true]);
        assert_eq!(
            kinds(&bundle, range("unmapped", 2, 9)),
            [true, false],
            "a function of the bundle without an original file stays V8 coverage"
        );
    }

    /// A script without line lengths maps through the file on disk only when
    /// that file has the length of the executed module.
    #[test]
    fn a_stale_generated_file_does_not_supply_positions() {
        let (_dir, root) = project();
        let bundle = root.join("dist/bundle.js");
        let map = |text: &str| {
            std::fs::write(&bundle, text).expect("write");
            prepare(
                &root,
                &bundle,
                &serde_json::json!({
                    "functionName": "",
                    "ranges": [{"startOffset": 0, "endOffset": 18, "count": 1}],
                    "isBlockCoverage": false
                }),
                &serde_json::json!({
                    "url": "bundle.js.map",
                    "data": {"version": 3, "sources": ["../src/app.ts"], "names": [], "mappings": "AAAA"}
                }),
            )
        };
        let is_remapped = |sources: &[(CoverageSource, serde_json::Value)]| {
            matches!(sources, [(CoverageSource::Istanbul { .. }, _)])
        };

        assert!(is_remapped(&map("function beta() {}")));
        assert!(
            is_remapped(&map("\u{FEFF}function beta() {}")),
            "Node removes the byte order mark before it compiles the module"
        );
        assert!(
            map("/* new */ function beta() {}").is_empty(),
            "the companion joins the offsets of a residual script with the stale file"
        );
    }

    /// A source map of the project cannot name a file outside the root, and
    /// the companion then does not get the unfiltered dump either.
    #[test]
    fn mapped_sources_outside_the_root_are_dropped() {
        let (dir, root) = project();
        let base = dunce::canonicalize(dir.path()).expect("canonical");
        let map = |source: &str| {
            prepare(
                &root,
                &root.join("dist/bundle.js"),
                &serde_json::json!({
                    "functionName": "alpha",
                    "ranges": [{"startOffset": 0, "endOffset": 18, "count": 3}],
                    "isBlockCoverage": false
                }),
                &serde_json::json!({
                    "url": "bundle.js.map",
                    "data": {"version": 3, "sources": [source], "names": [], "mappings": "AAAA"},
                    "lineLengths": [18]
                }),
            )
        };
        let secret = base.join("elsewhere/secret.ts");
        let outside = vec![
            "../../elsewhere/secret.ts".to_owned(),
            "../../elsewhere/missing.ts".to_owned(),
            "../../../../../../../../../../../../etc/passwd".to_owned(),
            secret.to_string_lossy().into_owned(),
            file_url(&secret),
        ];
        #[cfg(unix)]
        let outside = {
            std::os::unix::fs::symlink(base.join("elsewhere"), root.join("linked")).expect("link");
            let unix_only = [
                "../linked/secret.ts",
                "../linked/missing.ts",
                "C:/elsewhere/secret.ts",
            ];
            [outside, unix_only.map(str::to_owned).to_vec()].concat()
        };
        for source in outside {
            let sources = map(&source);
            assert!(sources.is_empty(), "{source}: {sources:?}");
        }

        let sources = map("../src/missing.ts");
        let [(CoverageSource::Istanbul { .. }, json)] = sources.as_slice() else {
            panic!("a missing file inside the root stays mapped: {sources:?}");
        };
        let missing = root.join("src").join("missing.ts");
        assert_eq!(json[missing.to_string_lossy().as_ref()]["f"]["0"], 3);
    }

    /// The offsets of a mapped script belong to the executed text, so they
    /// give no block totals for the lines of the file that its URL names.
    #[test]
    fn an_unmappable_script_gives_no_raw_block_totals() {
        let (_dir, root) = project();
        let app = root.join("src").join("app.ts");
        std::fs::write(&app, "function alpha() {}\n").expect("write");
        let url = file_url(&app);
        let totals = |cache: serde_json::Value| {
            let dump = serde_json::json!({
                "result": [{ "scriptId": "1", "url": url, "functions": [{
                    "functionName": "alpha",
                    "ranges": [{"startOffset": 0, "endOffset": 19, "count": 3}],
                    "isBlockCoverage": true
                }]}],
                "source-map-cache": cache
            });
            let dump_path = root.join("coverage-v8.json");
            std::fs::write(&dump_path, dump.to_string()).expect("write dump");
            let mut prepared = prepare_coverage_sources(&root, &dump_path).expect("prepare");
            prepared
                .inner_iterations
                .lookup(&app, 1, "alpha")
                .map(|inner| inner.calls)
        };

        let entry = serde_json::json!({
            "url": null,
            "data": {"version": 3, "sources": ["parcel://src/app.ts"], "names": [], "mappings": "AAAA"},
            "lineLengths": [19]
        });
        assert_eq!(totals(serde_json::json!({ url.clone(): entry })), None);
        assert_eq!(totals(serde_json::json!({})), Some(3));
    }

    proptest::proptest! {
        #[test]
        fn utf16_offset_index_matches_the_char_walk_on_any_text(source in "\\PC{0,40}") {
            assert_index_matches_char_walk(&source);
        }
    }
}
