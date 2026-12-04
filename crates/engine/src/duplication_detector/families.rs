//! Clone family grouping and refactoring suggestion generation.
//!
//! Groups clone groups by the set of files they span. When multiple clone groups
//! are duplicated across the same set of files, they form a "clone family",
//! indicating a deeper structural relationship that should be refactored together.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fallow_types::duplicates::sort_clone_groups_in_report_order;
use rustc_hash::FxHashMap;

use super::types::{
    CloneFamily, CloneGroup, MirroredDirectory, RefactoringKind, RefactoringSuggestion,
};

/// The line threshold above which we suggest extracting a module rather than a function.
const MODULE_EXTRACTION_THRESHOLD: usize = 50;

/// Group clone groups into families by file set, in the report order.
///
/// The families come out ordered by file set, as `DuplicationReport::sort`
/// orders them. So a caller that rebuilds the families and does not sort
/// the report again still emits the report order.
#[must_use]
pub fn group_into_families(clone_groups: &[CloneGroup], root: &Path) -> Vec<CloneFamily> {
    if clone_groups.is_empty() {
        return Vec::new();
    }

    let mut family_map: FxHashMap<BTreeSet<PathBuf>, Vec<CloneGroup>> = FxHashMap::default();

    for group in clone_groups {
        let file_set: BTreeSet<PathBuf> = group.instances.iter().map(|i| i.file.clone()).collect();

        family_map.entry(file_set).or_default().push(group.clone());
    }

    let mut families: Vec<CloneFamily> = family_map
        .into_iter()
        .map(|(file_set, mut groups)| {
            sort_clone_groups_in_report_order(&mut groups);
            let total_duplicated_lines: usize = groups.iter().map(|g| g.line_count).sum();
            let total_duplicated_tokens: usize = groups.iter().map(|g| g.token_count).sum();
            let suggestions =
                generate_suggestions(&file_set, &groups, total_duplicated_lines, root);

            CloneFamily {
                files: file_set.into_iter().collect(),
                groups,
                total_duplicated_lines,
                total_duplicated_tokens,
                suggestions,
            }
        })
        .collect();

    families.sort_by(|a, b| a.files.cmp(&b.files));

    families
}

/// Generate refactoring suggestions for a clone family.
fn generate_suggestions(
    file_set: &BTreeSet<PathBuf>,
    groups: &[CloneGroup],
    total_duplicated_lines: usize,
    root: &Path,
) -> Vec<RefactoringSuggestion> {
    let directories: BTreeSet<_> = file_set
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();

    if total_duplicated_lines >= MODULE_EXTRACTION_THRESHOLD {
        vec![extract_module_suggestion(
            file_set,
            groups,
            total_duplicated_lines,
            &directories,
            root,
        )]
    } else {
        groups.iter().map(extract_function_suggestion).collect()
    }
}

/// Build the family-level extract-module suggestion, computing the location
/// hint from the family's directory set.
fn extract_module_suggestion(
    file_set: &BTreeSet<PathBuf>,
    groups: &[CloneGroup],
    total_duplicated_lines: usize,
    directories: &BTreeSet<PathBuf>,
    root: &Path,
) -> RefactoringSuggestion {
    let file_names: Vec<_> = file_set
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();

    let location_hint = if directories.len() > 1 {
        "a shared directory".to_string()
    } else {
        directories.iter().next().map_or_else(
            || "the same directory".to_string(),
            |d| {
                let rel = d.strip_prefix(root).unwrap_or(d);
                if rel.as_os_str().is_empty() {
                    "the project root".to_string()
                } else {
                    format!("{}", rel.display())
                }
            },
        )
    };

    let estimated_savings: usize = groups
        .iter()
        .map(|g| g.line_count * (g.instances.len().saturating_sub(1)))
        .sum();

    RefactoringSuggestion {
        kind: RefactoringKind::ExtractModule,
        description: format!(
            "Extract {} shared clone group{} ({} lines) from {} into {}",
            groups.len(),
            if groups.len() == 1 { "" } else { "s" },
            total_duplicated_lines,
            file_names.join(", "),
            location_hint,
        ),
        estimated_savings,
    }
}

/// Build a per-group extract-function suggestion.
fn extract_function_suggestion(group: &CloneGroup) -> RefactoringSuggestion {
    let estimated_savings = group.line_count * (group.instances.len().saturating_sub(1));
    let file_names: Vec<_> = group
        .instances
        .iter()
        .filter_map(|i| i.file.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();

    RefactoringSuggestion {
        kind: RefactoringKind::ExtractFunction,
        description: format!(
            "Extract shared function ({} lines) from {}",
            group.line_count,
            file_names.join(", "),
        ),
        estimated_savings,
    }
}

/// Split a path string into (directory, filename).
///
/// Returns `("", path)` if there is no directory separator.
fn split_dir_file(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(pos) => (&path[..=pos], &path[pos + 1..]),
        None => ("", path),
    }
}

/// The smallest share, in percent, of the code lines of a file that
/// duplicated code must cover before the file counts as a copy in a mirrored
/// directory pair.
const MIN_MIRROR_FILE_COVERAGE_PERCENT: usize = 80;

/// The smallest number of copied files that makes a directory pair mirrored.
const MIN_MIRROR_FILES: usize = 3;

/// Detect mirrored directory pairs in clone families.
///
/// A family with exactly 2 files that have the same name in two directories is
/// a candidate. The file counts as a copy only when clone instances cover at
/// least [`MIN_MIRROR_FILE_COVERAGE_PERCENT`] of the code lines of each of the
/// two files. Every family that holds both files adds its instances. A
/// directory pair with at least [`MIN_MIRROR_FILES`] copies is mirrored.
///
/// A code line is a line that clone detection can cover: blank lines,
/// comment-only lines and import lines do not count. The check reads each
/// candidate file from disk, so a file that it cannot read does not count.
#[must_use]
pub fn detect_mirrored_directories(
    families: &[CloneFamily],
    root: &Path,
) -> Vec<MirroredDirectory> {
    type MirrorEntry<'a> = (String, &'a CloneFamily);
    let mut pair_map: FxHashMap<(String, String), Vec<MirrorEntry<'_>>> = FxHashMap::default();

    for family in families {
        if family.files.len() != 2 {
            continue;
        }
        let rel_a = family.files[0]
            .strip_prefix(root)
            .unwrap_or(&family.files[0]);
        let rel_b = family.files[1]
            .strip_prefix(root)
            .unwrap_or(&family.files[1]);
        let path_a = rel_a.to_string_lossy().replace('\\', "/");
        let path_b = rel_b.to_string_lossy().replace('\\', "/");

        let (dir_a, file_a) = split_dir_file(&path_a);
        let (dir_b, file_b) = split_dir_file(&path_b);

        if file_a != file_b {
            continue;
        }

        let (da, db) = if dir_a <= dir_b {
            (dir_a.to_string(), dir_b.to_string())
        } else {
            (dir_b.to_string(), dir_a.to_string())
        };

        pair_map
            .entry((da, db))
            .or_default()
            .push((file_a.to_string(), family));
    }

    let mut mirrors: Vec<MirroredDirectory> = Vec::new();
    let mut wider_families: Option<WiderFamilies<'_>> = None;

    for ((dir_a, dir_b), entries) in pair_map {
        // The candidate count is an upper bound, so most pairs end here
        // before any file read.
        if entries.len() < MIN_MIRROR_FILES {
            continue;
        }
        let wider = wider_families.get_or_insert_with(|| WiderFamilies::new(families));
        let copies: Vec<(String, usize)> = entries
            .into_iter()
            .filter(|(_, family)| family_is_copy(family, wider, root))
            .map(|(file, family)| (file, family.total_duplicated_lines))
            .collect();
        if copies.len() < MIN_MIRROR_FILES {
            continue;
        }
        let total_lines: usize = copies.iter().map(|(_, lines)| lines).sum();
        let mut files: Vec<String> = copies.into_iter().map(|(f, _)| f).collect();
        files.sort();
        mirrors.push(MirroredDirectory {
            dir_a,
            dir_b,
            shared_files: files,
            total_lines,
        });
    }

    // The pairs come from a hash map, so ties need a key of their own.
    mirrors.sort_by(|a, b| {
        b.total_lines
            .cmp(&a.total_lines)
            .then_with(|| a.dir_a.cmp(&b.dir_a))
            .then_with(|| a.dir_b.cmp(&b.dir_b))
    });

    mirrors
}

/// The families with 3 or more files, by file. A group that spans a third
/// file also duplicates code between the two files of a candidate pair.
struct WiderFamilies<'a> {
    by_file: FxHashMap<&'a Path, Vec<&'a CloneFamily>>,
}

impl<'a> WiderFamilies<'a> {
    fn new(families: &'a [CloneFamily]) -> Self {
        let mut by_file: FxHashMap<&'a Path, Vec<&'a CloneFamily>> = FxHashMap::default();
        for family in families.iter().filter(|family| family.files.len() > 2) {
            for file in &family.files {
                by_file.entry(file.as_path()).or_default().push(family);
            }
        }
        Self { by_file }
    }

    /// The wider families that hold both `file_a` and `file_b`.
    fn holding_both(&self, file_a: &Path, file_b: &Path) -> impl Iterator<Item = &'a CloneFamily> {
        self.by_file
            .get(file_a)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |family| family.files.iter().any(|file| file == file_b))
    }
}

/// Whether clone instances cover enough of the code lines of each file of a
/// two-file family to make the files copies of each other.
fn family_is_copy(family: &CloneFamily, wider: &WiderFamilies<'_>, root: &Path) -> bool {
    let [file_a, file_b] = family.files.as_slice() else {
        return false;
    };
    let sources: Vec<&CloneFamily> = std::iter::once(family)
        .chain(wider.holding_both(file_a, file_b))
        .collect();
    [file_a, file_b].into_iter().all(|file| {
        let Ok(source) = std::fs::read_to_string(root.join(file)) else {
            return false;
        };
        let ranges = covered_ranges(&sources, file);
        let (code, covered) = code_line_coverage(&source, &ranges);
        code > 0 && covered * 100 >= code * MIN_MIRROR_FILE_COVERAGE_PERCENT
    })
}

/// The line ranges of `file` that the instances of `families` cover, sorted
/// and merged, as 1-based inclusive `(start, end)` pairs.
fn covered_ranges(families: &[&CloneFamily], file: &Path) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = families
        .iter()
        .flat_map(|family| &family.groups)
        .flat_map(|group| &group.instances)
        .filter(|instance| instance.file == file)
        .map(|instance| (instance.start_line, instance.end_line))
        .collect();
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1.saturating_add(1) => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Count the code lines of `source`, and the code lines that `ranges` cover.
///
/// Clone detection never covers a blank line, a comment-only line or, with the
/// default `duplicates.ignoreImports`, an import line. Such lines count on
/// neither side, so a license header or a long import list does not hide a
/// copy.
fn code_line_coverage(source: &str, ranges: &[(usize, usize)]) -> (usize, usize) {
    let mut code = 0;
    let mut covered = 0;
    let mut in_import = false;
    let mut range_index = 0;
    for (index, line) in source.lines().enumerate() {
        let line_number = index + 1;
        let kind = classify_line(line.trim(), in_import);
        in_import = kind == LineKind::OpenImport;
        if kind != LineKind::Code {
            continue;
        }
        code += 1;
        while ranges
            .get(range_index)
            .is_some_and(|&(_, end)| end < line_number)
        {
            range_index += 1;
        }
        if ranges
            .get(range_index)
            .is_some_and(|&(start, _)| start <= line_number)
        {
            covered += 1;
        }
    }
    (code, covered)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Code,
    Skipped,
    /// A line of an import or re-export statement that a later line closes.
    OpenImport,
}

/// Classify one trimmed line. `in_import` is true when an earlier line opened
/// an import statement that has not closed yet.
fn classify_line(line: &str, in_import: bool) -> LineKind {
    if in_import {
        return if closes_import(line) || line.ends_with(';') {
            LineKind::Skipped
        } else {
            LineKind::OpenImport
        };
    }
    if line.is_empty() || line.starts_with("//") || line.starts_with("/*") || line.starts_with('*')
    {
        return LineKind::Skipped;
    }
    let is_import = (line.starts_with("import ") || line.starts_with("import{"))
        && !line.starts_with("import(");
    let is_re_export = line.starts_with("export * from")
        || line.starts_with("export type * from")
        || ((line.starts_with("export {") || line.starts_with("export type {"))
            && line.contains(" from "));
    if !(is_import || is_re_export) {
        return LineKind::Code;
    }
    // Only an open brace or a trailing comma continues the statement on the
    // next line. A line such as `import x = require('y');` ends here.
    let continues =
        is_import && !closes_import(line) && (line.ends_with('{') || line.ends_with(','));
    if continues {
        LineKind::OpenImport
    } else {
        LineKind::Skipped
    }
}

/// Whether a line ends an import statement with its `from` clause.
fn closes_import(line: &str) -> bool {
    line.contains("from '") || line.contains("from \"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplicates::types::CloneInstance;

    fn instance(file: &str, start: usize, end: usize) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(file),
            start_line: start,
            end_line: end,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
        }
    }

    fn root() -> PathBuf {
        PathBuf::from("")
    }

    #[test]
    fn empty_groups_produce_no_families() {
        assert!(group_into_families(&[], &root()).is_empty());
    }

    /// The suggestions follow the group order, and neither depends on the
    /// input order. The programmatic route builds families before the report
    /// sort, and the changed-file scope builds them after it.
    #[test]
    fn suggestions_follow_the_group_order_for_every_input_order() {
        let small = CloneGroup {
            instances: vec![instance("src/a.ts", 1, 5), instance("src/b.ts", 1, 5)],
            token_count: 15,
            line_count: 5,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        };
        let large = CloneGroup {
            instances: vec![instance("src/b.ts", 20, 31), instance("src/a.ts", 20, 31)],
            token_count: 40,
            line_count: 12,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        };
        let shape = |groups: &[CloneGroup]| {
            let family = group_into_families(groups, &root()).remove(0);
            let lines: Vec<usize> = family.groups.iter().map(|g| g.line_count).collect();
            let suggestions: Vec<String> = family
                .suggestions
                .iter()
                .map(|s| s.description.clone())
                .collect();
            (lines, suggestions)
        };

        let forward = shape(&[small.clone(), large.clone()]);
        let reverse = shape(&[large, small]);

        assert_eq!(forward, reverse);
        assert!(forward.1[0].contains(&format!("({} lines)", forward.0[0])));
    }

    #[test]
    fn single_group_produces_one_family() {
        let groups = vec![CloneGroup {
            instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
            token_count: 30,
            line_count: 10,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].groups.len(), 1);
        assert_eq!(families[0].files.len(), 2);
        assert_eq!(families[0].total_duplicated_lines, 10);
    }

    #[test]
    fn groups_sharing_same_files_form_one_family() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 20, 30), instance("src/b.ts", 20, 30)],
                token_count: 30,
                line_count: 11,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].groups.len(), 2);
        assert_eq!(families[0].total_duplicated_lines, 21);
    }

    #[test]
    fn groups_with_different_files_form_separate_families() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/c.ts", 1, 10), instance("src/d.ts", 1, 10)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 2);
    }

    /// The larger family has the later file set, so an order by duplicated
    /// lines puts it first.
    #[test]
    fn families_are_ordered_by_file_set() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 5), instance("src/b.ts", 1, 5)],
                token_count: 15,
                line_count: 5,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/c.ts", 1, 20), instance("src/d.ts", 1, 20)],
                token_count: 60,
                line_count: 20,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 2);
        assert_eq!(families[0].files[0], PathBuf::from("src/a.ts"));
        assert_eq!(families[1].files[0], PathBuf::from("src/c.ts"));
    }

    /// Two mirrors with the same line count are ordered by directory pair,
    /// whatever the order of the families.
    #[test]
    fn mirrors_with_equal_lines_are_ordered_by_directory_pair() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut families: Vec<CloneFamily> = ["x.ts", "y.ts", "z.ts"]
            .into_iter()
            .flat_map(|file| {
                [
                    mirror_family(dir.path(), "q/a", "q/b", file, 10, 10),
                    mirror_family(dir.path(), "p/a", "p/b", file, 10, 10),
                ]
            })
            .collect();
        let dirs = |mirrors: Vec<MirroredDirectory>| -> Vec<String> {
            mirrors.into_iter().map(|m| m.dir_a).collect()
        };

        let forward = dirs(detect_mirrored_directories(&families, dir.path()));
        families.reverse();
        let reverse = dirs(detect_mirrored_directories(&families, dir.path()));

        assert_eq!(forward, ["p/a/", "q/a/"]);
        assert_eq!(reverse, ["p/a/", "q/a/"]);
    }

    /// Writes `file` with `lines` lines into `dir_a` and `dir_b` below `root`,
    /// and returns a family whose one group covers lines `1..=covered`.
    fn mirror_family(
        root: &Path,
        dir_a: &str,
        dir_b: &str,
        file: &str,
        lines: usize,
        covered: usize,
    ) -> CloneFamily {
        let text = "const x = 1;\n".repeat(lines);
        let paths = [root.join(dir_a).join(file), root.join(dir_b).join(file)];
        for path in &paths {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, &text).expect("write file");
        }
        let group = CloneGroup {
            instances: paths
                .iter()
                .map(|path| instance(&path.to_string_lossy(), 1, covered))
                .collect(),
            token_count: covered * 5,
            line_count: covered,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        };
        CloneFamily {
            files: paths.to_vec(),
            groups: vec![group],
            total_duplicated_lines: covered,
            total_duplicated_tokens: covered * 5,
            suggestions: Vec::new(),
        }
    }

    /// Three same-named files that share a small part of their lines are
    /// related code, not copies, so the directories are not mirrored.
    #[test]
    fn partly_duplicated_files_do_not_mirror_directories() {
        let dir = tempfile::tempdir().expect("temp dir");
        let families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts"]
            .into_iter()
            .map(|file| mirror_family(dir.path(), "column", "row", file, 150, 20))
            .collect();

        assert!(detect_mirrored_directories(&families, dir.path()).is_empty());
    }

    /// A file counts only when the duplicated lines cover most of the lines
    /// on both sides. The pair needs 3 such files.
    #[test]
    fn mostly_duplicated_files_mirror_directories() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts"]
            .into_iter()
            .map(|file| mirror_family(dir.path(), "deno/lib", "src", file, 50, 45))
            .collect();
        families.push(mirror_family(dir.path(), "deno/lib", "src", "d.ts", 50, 20));

        let mirrors = detect_mirrored_directories(&families, dir.path());

        assert_eq!(mirrors.len(), 1);
        assert_eq!(mirrors[0].dir_a, "deno/lib/");
        assert_eq!(mirrors[0].shared_files, ["a.ts", "b.ts", "c.ts"]);
        assert_eq!(mirrors[0].total_lines, 135);

        families.remove(0);
        assert!(detect_mirrored_directories(&families, dir.path()).is_empty());
    }

    /// Imports, a license header and blank lines are never inside a clone
    /// range, so they do not count against an exact copy.
    #[test]
    fn imports_and_comments_do_not_hide_a_copy() {
        let dir = tempfile::tempdir().expect("temp dir");
        let header = "/**\n * License text.\n */\nimport {\n  a,\n  b,\n} from './a';\nimport c from './c';\nimport d = require('d');\n\n";
        let body = "const x = 1;\n".repeat(20);
        let families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts"]
            .into_iter()
            .map(|file| {
                let mut family = mirror_family(dir.path(), "deno/lib", "src", file, 1, 1);
                for path in &family.files {
                    std::fs::write(path, format!("{header}{body}")).expect("write file");
                }
                for instance in &mut family.groups[0].instances {
                    instance.start_line = 11;
                    instance.end_line = 30;
                }
                family
            })
            .collect();

        let mirrors = detect_mirrored_directories(&families, dir.path());

        assert_eq!(mirrors.len(), 1);
        assert_eq!(mirrors[0].shared_files, ["a.ts", "b.ts", "c.ts"]);
    }

    /// A group that also spans a third file still duplicates code between the
    /// two files of the pair.
    #[test]
    fn wider_families_add_coverage() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts"]
            .into_iter()
            .map(|file| mirror_family(dir.path(), "deno/lib", "src", file, 50, 20))
            .collect();
        let third = dir.path().join("other/a.ts");
        std::fs::create_dir_all(third.parent().expect("parent")).expect("create dir");
        std::fs::write(&third, "const x = 1;\n".repeat(50)).expect("write file");
        let pair = families[0].files.clone();
        families.push(CloneFamily {
            files: vec![pair[0].clone(), pair[1].clone(), third.clone()],
            groups: vec![CloneGroup {
                instances: [&pair[0], &pair[1], &third]
                    .into_iter()
                    .map(|path| instance(&path.to_string_lossy(), 21, 50))
                    .collect(),
                token_count: 150,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            }],
            total_duplicated_lines: 30,
            total_duplicated_tokens: 150,
            suggestions: Vec::new(),
        });
        for family in &mut families[1..3] {
            family.groups[0]
                .instances
                .iter_mut()
                .for_each(|i| i.end_line = 50);
        }

        let mirrors = detect_mirrored_directories(&families, dir.path());

        assert_eq!(mirrors.len(), 1);
        assert_eq!(mirrors[0].shared_files, ["a.ts", "b.ts", "c.ts"]);
    }

    /// 80% of the code lines is enough, one line less is not.
    #[test]
    fn coverage_threshold_is_inclusive() {
        let ranges_of = |end| vec![(1, end)];
        let source = "const x = 1;\n".repeat(10);
        let (code, covered) = code_line_coverage(&source, &ranges_of(8));
        assert_eq!((code, covered), (10, 8));
        assert!(covered * 100 >= code * MIN_MIRROR_FILE_COVERAGE_PERCENT);
        let (code, covered) = code_line_coverage(&source, &ranges_of(7));
        assert!(covered * 100 < code * MIN_MIRROR_FILE_COVERAGE_PERCENT);
    }

    /// Overlapping and adjacent ranges count each line once, and a last line
    /// without a line break counts.
    #[test]
    fn covered_lines_count_once() {
        let source = "a;\nb;\nc;\nd;\ne;";
        let (code, covered) = code_line_coverage(source, &[(1, 3), (4, 4)]);
        assert_eq!((code, covered), (5, 4));
        let family = CloneFamily {
            files: vec![PathBuf::from("f.ts"), PathBuf::from("g.ts")],
            groups: vec![CloneGroup {
                instances: vec![
                    instance("f.ts", 1, 3),
                    instance("f.ts", 2, 4),
                    instance("f.ts", 5, 5),
                    instance("f.ts", 8, 9),
                ],
                token_count: 0,
                line_count: 0,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            }],
            total_duplicated_lines: 0,
            total_duplicated_tokens: 0,
            suggestions: Vec::new(),
        };
        assert_eq!(
            covered_ranges(&[&family], Path::new("f.ts")),
            [(1, 5), (8, 9)]
        );
    }

    /// An import without a `from` clause or a brace ends on its own line, so
    /// the code after it still counts.
    #[test]
    fn import_equals_line_does_not_open_an_import() {
        let source = "import d = require('d');\nconst x = 1;\nconst y = 2;";
        assert_eq!(code_line_coverage(source, &[]), (2, 0));
    }

    #[test]
    fn large_family_gets_extract_module_suggestion() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 30), instance("lib/b.ts", 1, 30)],
                token_count: 100,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 40, 65), instance("lib/b.ts", 40, 65)],
                token_count: 80,
                line_count: 26,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert!(!families[0].suggestions.is_empty());
        assert_eq!(
            families[0].suggestions[0].kind,
            RefactoringKind::ExtractModule
        );
    }

    #[test]
    fn small_family_gets_extract_function_suggestion() {
        let groups = vec![CloneGroup {
            instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
            token_count: 30,
            line_count: 10,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert!(!families[0].suggestions.is_empty());
        assert_eq!(
            families[0].suggestions[0].kind,
            RefactoringKind::ExtractFunction
        );
    }

    #[test]
    fn estimated_savings_for_extract_function() {
        let groups = vec![CloneGroup {
            instances: vec![
                instance("src/a.ts", 1, 10),
                instance("src/b.ts", 1, 10),
                instance("src/c.ts", 1, 10),
            ],
            token_count: 30,
            line_count: 10,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].suggestions[0].estimated_savings, 20);
    }

    #[test]
    fn estimated_savings_for_extract_module() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 30), instance("lib/b.ts", 1, 30)],
                token_count: 100,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 40, 65), instance("lib/b.ts", 40, 65)],
                token_count: 80,
                line_count: 26,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].suggestions[0].estimated_savings, 56);
    }

    #[test]
    fn same_directory_files_get_specific_location_hint() {
        let groups = vec![
            CloneGroup {
                instances: vec![
                    instance("src/utils/a.ts", 1, 30),
                    instance("src/utils/b.ts", 1, 30),
                ],
                token_count: 100,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![
                    instance("src/utils/a.ts", 40, 65),
                    instance("src/utils/b.ts", 40, 65),
                ],
                token_count: 80,
                line_count: 26,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(
            families[0].suggestions[0].kind,
            RefactoringKind::ExtractModule
        );
        assert!(
            !families[0].suggestions[0]
                .description
                .contains("a shared directory"),
            "Same-directory clones should mention the specific directory"
        );
    }

    #[test]
    fn cross_directory_files_get_shared_directory_hint() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 30), instance("lib/b.ts", 1, 30)],
                token_count: 100,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 40, 65), instance("lib/b.ts", 40, 65)],
                token_count: 80,
                line_count: 26,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert!(
            families[0].suggestions[0]
                .description
                .contains("a shared directory"),
            "Cross-directory clones should suggest a shared directory"
        );
    }

    #[test]
    fn total_duplicated_tokens_is_sum() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 20, 30), instance("src/b.ts", 20, 30)],
                token_count: 45,
                line_count: 11,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].total_duplicated_tokens, 75);
    }

    #[test]
    fn multiple_small_groups_each_get_function_suggestion() {
        let groups = vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 1, 10)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 20, 30), instance("src/b.ts", 20, 30)],
                token_count: 30,
                line_count: 11,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].suggestions.len(), 2);
        assert!(
            families[0]
                .suggestions
                .iter()
                .all(|s| s.kind == RefactoringKind::ExtractFunction)
        );
    }

    #[test]
    fn single_instance_group_zero_savings() {
        let groups = vec![CloneGroup {
            instances: vec![instance("src/a.ts", 1, 10)],
            token_count: 30,
            line_count: 10,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }];

        let families = group_into_families(&groups, &root());
        assert_eq!(families.len(), 1);
        assert_eq!(families[0].suggestions[0].estimated_savings, 0);
    }

    #[test]
    fn absolute_paths_get_relativized_in_location_hint() {
        let groups = vec![
            CloneGroup {
                instances: vec![
                    instance("/home/user/project/src/utils/a.ts", 1, 30),
                    instance("/home/user/project/src/utils/b.ts", 1, 30),
                ],
                token_count: 100,
                line_count: 30,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
            CloneGroup {
                instances: vec![
                    instance("/home/user/project/src/utils/a.ts", 40, 65),
                    instance("/home/user/project/src/utils/b.ts", 40, 65),
                ],
                token_count: 80,
                line_count: 26,
                similarity: None,
                location: fallow_types::duplicates::CloneLocation::Source,
            },
        ];

        let root = PathBuf::from("/home/user/project");
        let families = group_into_families(&groups, &root);
        assert_eq!(families.len(), 1);
        let desc = &families[0].suggestions[0].description;
        assert!(
            desc.contains("src/utils"),
            "Should contain relative path, got: {desc}"
        );
        assert!(
            !desc.contains("/home/user/project"),
            "Should not contain absolute root path, got: {desc}"
        );
    }
}
