//! Per-file pass over a parsed coverage map: canonical path, source index,
//! statement ownership, and per-function coverage.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oxc_coverage_types::{FileCoverage, Location};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    IstanbulCoverage, IstanbulFileCoverage, IstanbulSourceIndex, istanbul_function_coverage,
    resolve_relative_to_root,
};

/// How the file paths of a coverage map relate to the analyzed project.
#[derive(Clone, Copy)]
pub(super) struct CoverageMapSources<'a> {
    pub(super) coverage_root: Option<&'a Path>,
    pub(super) project_root: Option<&'a Path>,
    /// Canonical paths of the discovered regular files.
    pub(super) discovered_sources: Option<&'a FxHashSet<PathBuf>>,
    pub(super) relocated: bool,
}

pub(super) fn build_istanbul_coverage(
    raw: BTreeMap<String, FileCoverage>,
    sources: &CoverageMapSources<'_>,
    format: fallow_output::CoverageInputFormat,
) -> IstanbulCoverage {
    let entries: Vec<(PathBuf, IstanbulFileCoverage)> = raw
        .into_par_iter()
        .map(|(_, file_cov)| build_file_coverage(&file_cov, sources))
        .collect();
    // `entries` keeps the key order of the map. When two keys resolve to one
    // canonical path, the last key supplies the coverage.
    let files: FxHashMap<PathBuf, IstanbulFileCoverage> = entries.into_iter().collect();
    IstanbulCoverage { files, format }
}

fn build_file_coverage(
    file_cov: &FileCoverage,
    sources: &CoverageMapSources<'_>,
) -> (PathBuf, IstanbulFileCoverage) {
    let canonical = canonical_source_path(file_cov, sources);
    let source = read_discovered_source(&canonical, sources);
    let source_index = source
        .as_deref()
        .map(|source| IstanbulSourceIndex::new(source, &canonical));

    let functions = file_cov
        .fn_map
        .iter()
        .zip(tally_statements_by_owner(file_cov))
        .filter_map(|((fn_id, fn_entry), owned)| {
            let coverage_pct = compute_function_statement_coverage(file_cov, fn_id, owned);
            istanbul_function_coverage(fn_entry, coverage_pct, source_index.as_ref())
        })
        .collect();

    (
        canonical,
        IstanbulFileCoverage::new(functions, sources.relocated),
    )
}

fn canonical_source_path(file_cov: &FileCoverage, sources: &CoverageMapSources<'_>) -> PathBuf {
    // Project-relative keys resolve against the project, not the process
    // directory, or the whole map misses. A `..` applies by text, because
    // the file system applies it only when the directory before it exists.
    let joined = resolve_relative_to_root(Path::new(&file_cov.path), sources.project_root);
    let raw_path = fallow_io::path_guard::lexically_normalized(&joined);
    let file_path = if let (Some(coverage_root), Some(project_root)) =
        (sources.coverage_root, sources.project_root)
    {
        rebase_coverage_path(raw_path, coverage_root, project_root)
    } else {
        raw_path
    };
    // Discovery stores canonical paths, so a member needs no second lookup.
    if sources
        .discovered_sources
        .is_some_and(|discovered| discovered.contains(&file_path))
    {
        return file_path;
    }
    dunce::canonicalize(&file_path).unwrap_or(file_path)
}

/// Rebase one Istanbul file path from `coverage_root` onto `project_root`.
///
/// When the recorded path does not start with `coverage_root` verbatim, retry
/// with its canonicalized form: coverage generated inside a symlinked
/// directory (macOS `/var` vs `/private/var`) records the symlinked spelling
/// while the rebase prefix is typically canonical. Paths under neither
/// spelling are kept as-is.
fn rebase_coverage_path(raw_path: PathBuf, coverage_root: &Path, project_root: &Path) -> PathBuf {
    if let Ok(rel) = raw_path.strip_prefix(coverage_root) {
        return project_root.join(rel);
    }
    if let Ok(canonical) = dunce::canonicalize(&raw_path)
        && let Ok(rel) = canonical.strip_prefix(coverage_root)
    {
        return project_root.join(rel);
    }
    raw_path
}

#[expect(
    clippy::filetype_is_file,
    reason = "coverage provenance must admit regular files and reject every special file type"
)]
fn read_discovered_source(path: &Path, sources: &CoverageMapSources<'_>) -> Option<String> {
    if sources.relocated
        || !sources
            .discovered_sources
            .is_some_and(|discovered| discovered.contains(path))
    {
        return None;
    }
    if std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        std::fs::read_to_string(path).ok()
    } else {
        None
    }
}

/// Statements owned by a single `fnMap` record.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct StatementTally {
    covered: u32,
    total: u32,
}

/// The bounds of a coverage range as comparable `(line, column)` pairs.
#[derive(Clone, Copy)]
struct Bounds {
    start: (u32, u32),
    end: (u32, u32),
}

impl From<&Location> for Bounds {
    fn from(location: &Location) -> Self {
        Self {
            start: (location.start.line, location.start.column),
            end: (location.end.line, location.end.column),
        }
    }
}

/// Assign every statement to the innermost `fnMap` record that encloses it.
/// The result holds one tally per record, in `fnMap` key order.
///
/// A nested function body lies inside the enclosing function's `loc`, so a
/// bare containment test charges a closure's statements to the function that
/// returns it as well, and an outer function that ran every statement of its
/// own is scored down for code it does not own. Ownership here is exclusive:
/// a statement counts for exactly one record, or for none at all when no
/// record encloses it, which keeps module-scope statements out of every
/// function.
///
/// A record encloses a statement when both inclusive bounds hold. Innermost is
/// the record with the greatest `loc` start. A tie breaks on the smallest
/// `loc` end, and a remaining tie between two identical ranges keeps the first
/// record in `fnMap` key order. Ranges can overlap without nesting.
///
/// The sweep visits statements by ascending start and adds each record that
/// starts at or before the statement, from outermost to innermost rank. A new
/// record outranks every earlier one, so it hides each earlier record that
/// ends at or before its own end. The ends that remain strictly decrease, so
/// the owner is the last one that still reaches the statement end.
fn tally_statements_by_owner(file_cov: &FileCoverage) -> Vec<StatementTally> {
    let mut tallies = vec![StatementTally::default(); file_cov.fn_map.len()];
    if tallies.is_empty() {
        return tallies;
    }

    let mut functions: Vec<(Bounds, usize)> = file_cov
        .fn_map
        .values()
        .enumerate()
        .map(|(index, entry)| (Bounds::from(&entry.loc), index))
        .collect();
    functions.sort_unstable_by_key(|(bounds, index)| {
        (bounds.start, Reverse(bounds.end), Reverse(*index))
    });

    let mut statements: Vec<(Bounds, &str)> = file_cov
        .statement_map
        .iter()
        .map(|(id, location)| (Bounds::from(location), id.as_str()))
        .collect();
    statements.sort_unstable_by_key(|(bounds, _)| bounds.start);

    let mut pending = functions.into_iter().peekable();
    let mut candidates: Vec<((u32, u32), usize)> = Vec::new();
    for (statement, id) in statements {
        while let Some((function, index)) =
            pending.next_if(|(function, _)| function.start <= statement.start)
        {
            while candidates.pop_if(|(end, _)| *end <= function.end).is_some() {}
            candidates.push((function.end, index));
        }
        let reaching = candidates.partition_point(|(end, _)| *end >= statement.end);
        let Some(&(_, owner)) = candidates[..reaching].last() else {
            continue;
        };
        let tally = &mut tallies[owner];
        tally.total += 1;
        if file_cov.s.get(id).copied().unwrap_or(0) > 0 {
            tally.covered += 1;
        }
    }

    tallies
}

/// Compute statement-level coverage percentage for a single function.
///
/// Takes the fraction of the statements the function owns that have non-zero
/// hit counts, where ownership comes from [`tally_statements_by_owner`] and a
/// statement belongs only to the innermost function that encloses it. When the
/// function owns no statements (a one-liner arrow, a getter, an outer function
/// whose whole body is a nested declaration, or a producer that emits an empty
/// `statementMap`), falls back to the function hit count as a binary signal.
fn compute_function_statement_coverage(
    file_cov: &FileCoverage,
    fn_id: &str,
    owned: StatementTally,
) -> f64 {
    if owned.total > 0 {
        return f64::from(owned.covered) / f64::from(owned.total) * 100.0;
    }
    let hit = file_cov.f.get(fn_id).copied().unwrap_or(0);
    if hit > 0 { 100.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    type Range = ((u32, u32), (u32, u32));

    fn file_coverage(functions: &[Range], statements: &[(Range, u32)]) -> FileCoverage {
        let location = |((start_line, start_column), (end_line, end_column)): Range| {
            serde_json::json!({
                "start": { "line": start_line, "column": start_column },
                "end": { "line": end_line, "column": end_column }
            })
        };
        let keyed = |values: Vec<serde_json::Value>| -> serde_json::Value {
            values
                .into_iter()
                .enumerate()
                .map(|(index, value)| (index.to_string(), value))
                .collect::<serde_json::Map<_, _>>()
                .into()
        };
        serde_json::from_value(serde_json::json!({
            "path": "/project/src/a.ts",
            "statementMap": keyed(statements.iter().map(|(range, _)| location(*range)).collect()),
            "fnMap": keyed(functions.iter().map(|range| serde_json::json!({
                "name": "unit",
                "line": range.0.0,
                "decl": location(*range),
                "loc": location(*range)
            })).collect()),
            "branchMap": {},
            "s": keyed(statements.iter().map(|(_, hits)| (*hits).into()).collect()),
            "f": {},
            "b": {}
        }))
        .expect("valid file coverage")
    }

    /// The ownership rule written as a scan of every record per statement.
    fn tally_by_scan(file_cov: &FileCoverage) -> Vec<StatementTally> {
        let functions: Vec<Bounds> = file_cov
            .fn_map
            .values()
            .map(|entry| Bounds::from(&entry.loc))
            .collect();
        let mut tallies = vec![StatementTally::default(); functions.len()];
        for (id, location) in &file_cov.statement_map {
            let statement = Bounds::from(location);
            let owner = functions
                .iter()
                .enumerate()
                .filter(|(_, function)| {
                    function.start <= statement.start && function.end >= statement.end
                })
                .max_by_key(|(index, function)| {
                    (function.start, Reverse(function.end), Reverse(*index))
                });
            if let Some((owner, _)) = owner {
                tallies[owner].total += 1;
                tallies[owner].covered += u32::from(file_cov.s[id] > 0);
            }
        }
        tallies
    }

    fn totals(functions: &[Range], statements: &[Range]) -> Vec<u32> {
        let statements: Vec<_> = statements.iter().map(|range| (*range, 1)).collect();
        let file_cov = file_coverage(functions, &statements);
        let tallies = tally_statements_by_owner(&file_cov);
        assert_eq!(tallies, tally_by_scan(&file_cov));
        tallies.iter().map(|tally| tally.total).collect()
    }

    #[test]
    fn overlapping_ranges_that_do_not_nest_fall_back_to_the_reaching_record() {
        let functions = [((1, 0), (6, 0)), ((3, 0), (9, 0)), ((4, 0), (5, 0))];
        assert_eq!(
            totals(
                &functions,
                &[
                    ((2, 0), (2, 5)),
                    ((2, 0), (7, 0)),
                    ((4, 0), (5, 0)),
                    ((4, 0), (5, 1)),
                    ((4, 0), (9, 1)),
                ],
            ),
            [1, 1, 1],
        );
    }

    #[test]
    fn ties_break_on_smallest_end_then_first_key() {
        let statement = [((2, 0), (3, 0))];
        assert_eq!(
            totals(&[((1, 0), (9, 0)), ((1, 0), (4, 0))], &statement),
            [0, 1]
        );
        assert_eq!(
            totals(&[((1, 0), (9, 0)), ((2, 0), (9, 0))], &statement),
            [0, 1]
        );
        assert_eq!(
            totals(&[((1, 0), (4, 0)), ((1, 0), (4, 0))], &statement),
            [1, 0]
        );
        // `fnMap` keys order as strings, so key "10" precedes key "2".
        let mut identical = vec![((5, 0), (6, 0)); 2];
        identical.extend([((1, 0), (4, 0)); 9]);
        let mut expected = vec![0; 11];
        expected[2] = 1;
        assert_eq!(totals(&identical, &statement), expected);
    }

    fn range() -> impl Strategy<Value = Range> {
        // Small coordinates force shared bounds. The bounds are independent,
        // so inverted ranges occur as well.
        let position = || (0u32..6, 0u32..3);
        (position(), position())
    }

    proptest! {
        #[test]
        fn sweep_matches_the_scan(
            functions in prop::collection::vec(range(), 0..16),
            statements in prop::collection::vec((range(), 0u32..2), 0..40),
        ) {
            let file_cov = file_coverage(&functions, &statements);
            prop_assert_eq!(tally_statements_by_owner(&file_cov), tally_by_scan(&file_cov));
        }
    }

    #[test]
    fn last_map_key_wins_for_one_canonical_path() {
        let entry = |hits| {
            let mut entry = file_coverage(&[((1, 0), (4, 0))], &[(((2, 0), (3, 0)), hits)]);
            entry.path = "/project/src/./a.ts".to_owned();
            entry
        };
        let sources = CoverageMapSources {
            coverage_root: None,
            project_root: None,
            discovered_sources: None,
            relocated: false,
        };
        for (first, last, expected) in [(0, 1, 100.0), (1, 0, 0.0)] {
            let raw = BTreeMap::from([
                ("a".to_owned(), entry(first)),
                ("b".to_owned(), entry(last)),
            ]);
            let coverage = build_istanbul_coverage(
                raw,
                &sources,
                fallow_output::CoverageInputFormat::Istanbul,
            );
            assert_eq!(coverage.file_count(), 1);
            let (_, file) = coverage.files.iter().next().expect("one file");
            assert!((file.functions[0].coverage_pct - expected).abs() < f64::EPSILON);
        }
    }
}
