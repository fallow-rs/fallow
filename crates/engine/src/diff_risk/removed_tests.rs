//! The `removed-tests` and `assertion-drop` kinds of the `weakened-test` rule.

use std::path::Path;

use fallow_output::{DiffRiskRule, WeakenedTestKind};
use rustc_hash::FxHashSet;

use super::{FileTexts, RawFinding, is_js_test_code, is_source_file, text};

/// The names that the change removed from the project.
///
/// - Identifiers that a changed non-test source file held in base and no
///   longer holds in head, such as a deleted function or a dropped call.
///   Identifiers of a deleted file count only when no changed non-test source
///   file still holds them in head, and names that the deleted file imports
///   never count.
/// - The file stem of each deleted file without test cases, and each of its
///   directories that is gone at head, such as a deleted fixture directory.
///
/// Reserved words and common globals never count.
struct RemovedNames {
    identifiers: FxHashSet<String>,
    segments: FxHashSet<String>,
}

/// The shortest name that can explain a test removal. Shorter names, such as
/// `id` or `get`, are too common to tie a test to the removed code.
const MIN_REMOVED_NAME_LEN: usize = 4;

/// JS and TS reserved words and common globals. Each source file holds them,
/// so they do not tie a test to the removed code.
const NOT_REMOVED_NAMES: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "console",
    "const",
    "continue",
    "default",
    "delete",
    "else",
    "enum",
    "export",
    "exports",
    "extends",
    "false",
    "finally",
    "from",
    "function",
    "import",
    "instanceof",
    "interface",
    "module",
    "null",
    "require",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "type",
    "typeof",
    "undefined",
    "void",
    "while",
    "with",
    "yield",
];

/// Whether a token can name removed code.
fn is_removed_name_candidate(name: &str) -> bool {
    name.len() >= MIN_REMOVED_NAME_LEN && !NOT_REMOVED_NAMES.contains(&name)
}

/// The names that the import statements of a file bind. An imported name is
/// declared in another file, so its use in a deleted file does not show that
/// the name left the project.
fn imported_names(src: &str) -> FxHashSet<String> {
    let mut statements = String::new();
    let mut in_import = false;
    for line in src.lines() {
        let trimmed = line.trim_start();
        if !in_import && trimmed.starts_with("import ") {
            in_import = true;
        }
        if !in_import {
            continue;
        }
        statements.push_str(line);
        statements.push('\n');
        if trimmed.ends_with(';') || trimmed.contains("from ") || trimmed.ends_with("from") {
            in_import = false;
        }
    }
    text::code_identifiers(&statements)
}

impl RemovedNames {
    fn collect(root: &Path, files: &[FileTexts]) -> Self {
        let mut identifiers = FxHashSet::default();
        let mut deleted_identifiers = FxHashSet::default();
        let mut segments = FxHashSet::default();
        let mut head_union = FxHashSet::default();
        for file in files {
            // The path of a SQL migration names a date or a change of the
            // database, not a unit under test.
            if super::dropped_columns::is_migration_path(&file.rel) {
                continue;
            }
            // A deleted file with test cases does not explain its own removal.
            if file.head.is_none()
                && file
                    .base
                    .as_deref()
                    .is_some_and(|base| text::test_case_count(base) == 0)
            {
                segments.extend(deleted_path_segments(root, &file.rel));
            }
            if !is_source_file(&file.rel) || crate::test_paths::is_test_path_str(root, &file.rel) {
                continue;
            }
            if let Some(head) = file.head.as_deref() {
                head_union.extend(text::code_identifiers(head));
            }
            let Some(base) = file.base.as_deref() else {
                continue;
            };
            match file.head.as_deref() {
                Some(head) => {
                    let head = text::code_identifiers(head);
                    identifiers.extend(
                        text::code_identifiers(base)
                            .into_iter()
                            .filter(|name| is_removed_name_candidate(name) && !head.contains(name)),
                    );
                }
                None => {
                    let imported = imported_names(base);
                    deleted_identifiers.extend(text::code_identifiers(base).into_iter().filter(
                        |name| is_removed_name_candidate(name) && !imported.contains(name),
                    ));
                }
            }
        }
        // A name of a deleted file that a changed source file still holds did
        // not leave the project, for example a function that moved from the
        // deleted file.
        identifiers.extend(
            deleted_identifiers
                .into_iter()
                .filter(|name| !head_union.contains(name)),
        );
        Self {
            identifiers,
            segments,
        }
    }

    /// Whether the lines that a test file lost name removed code that the
    /// head test no longer names. Then the tests left together with the code
    /// they covered. A path segment matches only a whole token of a line, so
    /// a deleted `core` directory does not match `score`.
    fn explain(&self, base: &str, head: &str) -> bool {
        let removed: Vec<&str> = text::added_lines(head, base)
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        if removed.is_empty() {
            return false;
        }
        let head_identifiers = text::code_identifiers(head);
        let names_removed_identifier = removed.iter().any(|line| {
            text::code_identifiers(line)
                .iter()
                .any(|name| self.identifiers.contains(name) && !head_identifiers.contains(name))
        });
        names_removed_identifier
            || self.segments.iter().any(|segment| {
                !head.contains(segment.as_str())
                    && removed
                        .iter()
                        .any(|line| path_tokens(line).any(|token| token == segment))
            })
    }
}

/// The path segments that a deleted file takes out of the project: its file
/// stem, and each directory that is gone at head. A directory that still
/// exists, such as `src/components`, did not leave the project, so a test that
/// imports another file from it is not explained.
fn deleted_path_segments(root: &Path, rel: &str) -> Vec<String> {
    let stem_path = rel.rsplit_once('.').map_or(rel, |(stem, _)| stem);
    let mut found = Vec::new();
    let mut prefix_len = 0;
    let parts: Vec<&str> = stem_path.split('/').collect();
    let last = parts.len().saturating_sub(1);
    for (index, part) in parts.iter().enumerate() {
        prefix_len += part.len();
        let is_stem = index == last;
        let gone = is_stem || !root.join(&rel[..prefix_len]).exists();
        if gone && part.len() >= MIN_REMOVED_NAME_LEN {
            found.push((*part).to_owned());
        }
        prefix_len += 1;
    }
    found
}

/// The tokens of a line split on path and string delimiters.
fn path_tokens(line: &str) -> impl Iterator<Item = &str> {
    line.split(['/', '.', '\'', '"', '`'])
}

/// `removed-tests` and `assertion-drop`. Both compare per file, and both
/// report only when the total over every changed test file also dropped, so
/// tests or assertions that moved to another changed file do not report. A
/// drop does not report when the lost test lines name code that the change
/// removed: the tests went together with that code. An assertion drop reports
/// only when assertions are at least half of the code lines that the file
/// lost. Otherwise the change rewrote the test, for example it moved setup
/// checks into a shared helper.
pub(super) fn detect_removed_tests(root: &Path, files: &[FileTexts], raw: &mut Vec<RawFinding>) {
    struct Counts<'a> {
        rel: &'a str,
        base_cases: usize,
        head_cases: usize,
        base_asserts: usize,
        head_asserts: usize,
        base_ordinary_asserts: usize,
        head_ordinary_asserts: usize,
        explained: bool,
        assertions_led: bool,
    }
    let removed_names = RemovedNames::collect(root, files);
    let test_files: Vec<(&str, &str, &str)> = files
        .iter()
        .filter(|file| is_js_test_code(root, &file.rel))
        .map(|file| {
            (
                file.rel.as_str(),
                file.base.as_deref().unwrap_or(""),
                file.head.as_deref().unwrap_or(""),
            )
        })
        .collect();
    let file_counts = text::diff_file_test_counts(&test_files);
    let counts: Vec<Counts<'_>> = test_files
        .into_iter()
        .zip(file_counts)
        .map(|((rel, base, head), file_counts)| Counts {
            rel,
            base_cases: file_counts.base_cases,
            head_cases: file_counts.head_cases,
            base_asserts: file_counts.base_asserts,
            head_asserts: file_counts.head_asserts,
            base_ordinary_asserts: file_counts.base_ordinary_asserts,
            head_ordinary_asserts: file_counts.head_ordinary_asserts,
            explained: removed_names.explain(base, head),
            assertions_led: {
                let (asserts, code) = text::removed_assertion_lines(base, head);
                asserts * 2 >= code
            },
        })
        .collect();
    let total =
        |pick: fn(&Counts<'_>) -> usize| counts.iter().map(pick).fold(0, usize::saturating_add);
    let cases_dropped = total(|c| c.head_cases) < total(|c| c.base_cases);
    let asserts_dropped = total(|c| c.head_asserts) < total(|c| c.base_asserts)
        && total(|c| c.head_ordinary_asserts) < total(|c| c.base_ordinary_asserts);
    for count in counts.iter().filter(|count| !count.explained) {
        if cases_dropped && count.head_cases < count.base_cases {
            let evidence = format!("test cases: {} -> {}", count.base_cases, count.head_cases);
            raw.push(RawFinding {
                rule: DiffRiskRule::WeakenedTest,
                kind: Some(WeakenedTestKind::RemovedTests),
                path: count.rel.to_owned(),
                line: None,
                message: format!("The change removes test cases ({evidence})"),
                evidence,
                related: Vec::new(),
                min_severity: None,
            });
        } else if asserts_dropped
            && count.assertions_led
            && count.head_cases >= count.base_cases
            && count.head_asserts < count.base_asserts
            && count.head_ordinary_asserts < count.base_ordinary_asserts
        {
            let evidence = format!(
                "assertions: {} -> {}",
                count.base_asserts, count.head_asserts
            );
            raw.push(RawFinding {
                rule: DiffRiskRule::WeakenedTest,
                kind: Some(WeakenedTestKind::AssertionDrop),
                path: count.rel.to_owned(),
                line: None,
                message: format!("The change removes assertions ({evidence})"),
                evidence,
                related: Vec::new(),
                min_severity: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn file(rel: &str, base: &str, head: &str) -> FileTexts {
        FileTexts {
            rel: rel.to_owned(),
            abs: PathBuf::from("/project").join(rel),
            base: Some(base.to_owned()),
            head: Some(head.to_owned()),
        }
    }

    fn removed_test_findings(files: &[FileTexts]) -> Vec<(String, String)> {
        removed_test_findings_in(Path::new("/project"), files)
    }

    fn removed_test_findings_in(root: &Path, files: &[FileTexts]) -> Vec<(String, String)> {
        let mut raw = Vec::new();
        detect_removed_tests(root, files, &mut raw);
        let mut found: Vec<(String, String)> = raw
            .into_iter()
            .map(|finding| (finding.path, finding.evidence))
            .collect();
        found.sort_unstable();
        found
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    const ERRORS_BASE: &str = "export const ERR_A = 'a';\nexport const ERR_GONE = 'gone';\n";
    const ERRORS_HEAD: &str = "export const ERR_A = 'a';\n";
    const ERRORS_TEST_BASE: &str = "test('ERR_A', () => {\n  expect(ERR_A).toBe('a');\n});\ntest('ERR_GONE', () => {\n  expect(ERR_GONE).toBe('gone');\n});\n";
    const ERRORS_TEST_HEAD: &str = "test('ERR_A', () => {\n  expect(ERR_A).toBe('a');\n});\n";

    #[test]
    fn removing_a_describe_each_row_removes_every_test_in_that_row() {
        let path = "src/numbers.test.ts";
        let base = r"
            describe.each([1, 2])('suite %i', x => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            });
        ";
        let head = base.replace("[1, 2]", "[1]");
        assert_eq!(
            removed_test_findings(&[file(path, base, &head)]),
            pairs(&[(path, "test cases: 4 -> 2")])
        );
    }

    #[test]
    fn tests_removed_with_the_source_name_they_cover_are_not_reported() {
        let files = [
            file("src/errors.ts", ERRORS_BASE, ERRORS_HEAD),
            file("src/errors.test.ts", ERRORS_TEST_BASE, ERRORS_TEST_HEAD),
        ];
        assert!(removed_test_findings(&files).is_empty());
    }

    #[test]
    fn tests_removed_while_their_source_name_stays_are_reported() {
        let files = [
            file("src/errors.ts", ERRORS_BASE, ERRORS_BASE),
            file("src/errors.test.ts", ERRORS_TEST_BASE, ERRORS_TEST_HEAD),
        ];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/errors.test.ts", "test cases: 2 -> 1")])
        );
    }

    #[test]
    fn assertions_removed_with_the_source_name_they_cover_are_not_reported() {
        let base = "test('errors', () => {\n  expect(ERR_A).toBe('a');\n  expect(ERR_GONE).toBe('gone');\n});\n";
        let head = "test('errors', () => {\n  expect(ERR_A).toBe('a');\n});\n";
        let files = [
            file("src/errors.ts", ERRORS_BASE, ERRORS_HEAD),
            file("src/errors.test.ts", base, head),
        ];
        assert!(removed_test_findings(&files).is_empty());
        let files = [
            file("src/errors.ts", ERRORS_BASE, ERRORS_BASE),
            file("src/errors.test.ts", base, head),
        ];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/errors.test.ts", "assertions: 2 -> 1")])
        );
    }

    #[test]
    fn tests_removed_with_a_deleted_fixture_directory_are_not_reported() {
        let base = "test('a', () => run('basic'));\ntest('legacy', () => run('legacy-types'));\n";
        let head = "test('a', () => run('basic'));\n";
        let files = [
            file("test/package.spec.js", base, head),
            FileTexts {
                rel: "test/fixtures/legacy-types/src/index.ts".to_owned(),
                abs: PathBuf::from("/project/test/fixtures/legacy-types/src/index.ts"),
                base: Some("export const a = 1;\n".to_owned()),
                head: None,
            },
        ];
        assert!(removed_test_findings(&files).is_empty());
    }

    #[test]
    fn assertions_that_leave_with_rewritten_setup_code_are_not_reported() {
        let base = "test('creates', async () => {\n  const response = await client.post('/api').send({ query: CREATE });\n  expect(response.body.errors).toBeUndefined();\n  const id = response.body.data.create.id;\n  expect(await read(id)).toEqual({ id });\n});\n";
        let head = "test('creates', async () => {\n  const { id } = await createRecord();\n  expect(await read(id)).toEqual({ id });\n});\n";
        let files = [file("test/create.spec.ts", base, head)];
        assert!(removed_test_findings(&files).is_empty());
        let head = "test('creates', async () => {\n  const response = await client.post('/api').send({ query: CREATE });\n  const id = response.body.data.create.id;\n});\n";
        let files = [file("test/create.spec.ts", base, head)];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("test/create.spec.ts", "assertions: 2 -> 0")])
        );
    }

    #[test]
    fn tests_of_a_call_that_one_source_file_dropped_are_not_reported() {
        let hook_base = "export const useCommands = () => {\n  const enabled = useIsFeatureEnabled('CORE');\n  return enabled ? commands : [];\n};\n";
        let hook_head = "export const useCommands = () => commands;\n";
        let other = "export const usePage = () => useIsFeatureEnabled('PAGE');\n";
        let test_base = "jest.mock('./flags', () => ({ useIsFeatureEnabled: () => flag() }));\nit('shows commands', () => {\n  expect(useCommands()).toEqual(commands);\n});\nit('hides commands with the flag off', () => {\n  flag.mockReturnValue(false);\n  expect(useCommands()).toEqual([]);\n});\n";
        let test_head =
            "it('shows commands', () => {\n  expect(useCommands()).toEqual(commands);\n});\n";
        let files = [
            file("src/useCommands.ts", hook_base, hook_head),
            file("src/usePage.ts", other, other),
            file("src/useCommands.test.ts", test_base, test_head),
        ];
        assert!(removed_test_findings(&files).is_empty());
    }

    #[test]
    fn words_in_comments_and_test_titles_do_not_explain_a_removal() {
        let source_base =
            "// Hide the items when the page is disabled.\nexport const items = (all) => all;\n";
        let source_head = "export const items = (all) => all;\n";
        let test_base = "it('keeps items', () => {\n  expect(items([1])).toEqual([1]);\n});\nit('keeps items when the page is disabled', () => {\n  expect(items([])).toEqual([]);\n});\n";
        let test_head = "it('keeps items', () => {\n  expect(items([1])).toEqual([1]);\n});\n";
        let files = [
            file("src/items.ts", source_base, source_head),
            file("src/items.test.ts", test_base, test_head),
        ];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/items.test.ts", "test cases: 2 -> 1")])
        );
    }

    #[test]
    fn a_deleted_test_file_does_not_explain_its_own_removal() {
        let files = [FileTexts {
            rel: "src/zero.test.ts".to_owned(),
            abs: PathBuf::from("/project/src/zero.test.ts"),
            base: Some("import { price } from './zero';\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n".to_owned()),
            head: None,
        }];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/zero.test.ts", "test cases: 1 -> 0")])
        );
    }

    fn deleted(rel: &str, base: &str) -> FileTexts {
        FileTexts {
            rel: rel.to_owned(),
            abs: PathBuf::from("/project").join(rel),
            base: Some(base.to_owned()),
            head: None,
        }
    }

    #[test]
    fn an_unrelated_deleted_source_file_does_not_explain_a_deleted_test_file() {
        let files = [
            deleted(
                "src/legacy.ts",
                "import { a } from './a';\nimport { price } from './price';\nexport const legacy = price(a);\n",
            ),
            deleted(
                "src/price.test.ts",
                "import { price } from './price';\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n",
            ),
        ];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/price.test.ts", "test cases: 1 -> 0")])
        );
    }

    #[test]
    fn a_name_that_a_changed_file_still_holds_does_not_explain_a_removal() {
        let files = [
            deleted("src/legacy.ts", "export const formatPrice = (n) => n;\n"),
            file(
                "src/format.ts",
                "export const format = (n) => n;\n",
                "export const formatPrice = (n) => n;\n",
            ),
            file(
                "src/format.test.ts",
                "it('formats', () => {\n  expect(formatPrice(1)).toBe(1);\n});\n",
                "",
            ),
        ];
        assert_eq!(
            removed_test_findings(&files),
            pairs(&[("src/format.test.ts", "test cases: 1 -> 0")])
        );
    }

    #[test]
    fn a_deleted_directory_name_matches_whole_path_segments_only() {
        let root = tempfile::tempdir().expect("tempdir");
        let base =
            "it('a', () => run());\nit('scores', () => {\n  expect(score(1)).toBe(1);\n});\n";
        let head = "it('a', () => run());\n";
        let files = [
            file("src/score.test.ts", base, head),
            deleted("src/core/x.ts", "export const x = 1;\n"),
        ];
        assert_eq!(
            removed_test_findings_in(root.path(), &files),
            pairs(&[("src/score.test.ts", "test cases: 2 -> 1")])
        );
        let base =
            "import { a } from '../core/a';\nit('a', () => run(a));\nit('b', () => run(b));\n";
        let head = "it('a', () => run(a));\n";
        let files = [
            file("src/run.test.ts", base, head),
            deleted("src/core/x.ts", "export const x = 1;\n"),
        ];
        assert!(removed_test_findings_in(root.path(), &files).is_empty());
    }

    #[test]
    fn a_directory_that_still_exists_does_not_explain_a_removal() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("src/components")).expect("components dir");
        let files = [
            deleted(
                "src/components/Legacy.tsx",
                "export const Legacy = () => null;\n",
            ),
            deleted(
                "src/__tests__/button.test.tsx",
                "import { Button } from '../components/Button';\nit('renders', () => {\n  expect(Button()).toBeTruthy();\n});\n",
            ),
        ];
        assert_eq!(
            removed_test_findings_in(root.path(), &files),
            pairs(&[("src/__tests__/button.test.tsx", "test cases: 1 -> 0")])
        );
    }

    #[test]
    fn converting_tests_to_literal_each_table_and_removing_rows() {
        let separate = "it('one', () => expect(double(1)).toBe(2));\nit('two', () => expect(double(2)).toBe(4));\n";
        let two_rows =
            "it.each([[1, 2], [2, 4]])('double %i', (x, y) => expect(double(x)).toBe(y));\n";
        let three_rows = "it.each([[1, 2], [2, 4], [3, 6]])('double %i', (x, y) => expect(double(x)).toBe(y));\n";
        assert!(
            removed_test_findings(&[file("src/double.test.ts", separate, two_rows)]).is_empty()
        );
        assert_eq!(
            removed_test_findings(&[file("src/double.test.ts", three_rows, two_rows)]),
            pairs(&[("src/double.test.ts", "test cases: 3 -> 2")])
        );
    }

    #[test]
    fn refactoring_literal_each_table_to_uncountable_form_does_not_report_weakening() {
        let literal = "it.each([1, 2, 3])('case %i', (n) => expect(n).toBeGreaterThan(0));\n";
        let extracted_const = "const rows = [1, 2, 3];\nit.each(rows)('case %i', (n) => expect(n).toBeGreaterThan(0));\n";
        let spread =
            "it.each([1, 2, 3, ...more])('case %i', (n) => expect(n).toBeGreaterThan(0));\n";
        let tagged_template = "it.each`\n  n\n  ${1}\n  ${2}\n  ${3}\n`('case $n', ({ n }) => expect(n).toBeGreaterThan(0));\n";
        let skip_if =
            "it.skipIf(skip).each([1, 2, 3])('case %i', (n) => expect(n).toBeGreaterThan(0));\n";
        let named_callback = "const check = (n: number) => expect(n).toBeGreaterThan(0);\nit.each([1, 2, 3])('case %i', check);\n";
        let local_helper = "const check = (n: number) => expect(n).toBeGreaterThan(0);\nit.each([1, 2, 3])('case %i', (n) => check(n));\n";
        let describe_each = "describe.each([1, 2, 3])('suite %i', (n) => {\n  it('case', () => expect(n).toBeGreaterThan(0));\n});\n";
        let for_of_loop =
            "for (const n of [1, 2, 3]) {\n  it('case', () => expect(n).toBeGreaterThan(0));\n}\n";
        let for_each_loop =
            "[1, 2, 3].forEach((n) => {\n  it('case', () => expect(n).toBeGreaterThan(0));\n});\n";
        let stored_table = "const cases = it.each([1, 2, 3]);\ncases('case %i', (n) => expect(n).toBeGreaterThan(0));\n";

        for head in [
            extracted_const,
            spread,
            tagged_template,
            skip_if,
            named_callback,
            local_helper,
            describe_each,
            for_of_loop,
            for_each_loop,
            stored_table,
        ] {
            assert!(
                removed_test_findings(&[file("src/cases.test.ts", literal, head)]).is_empty(),
                "expected no weakening for:\n{head}"
            );
        }
    }

    #[test]
    fn moving_literal_each_table_across_files_with_unknown_table_does_not_report_weakening() {
        let literal = "it.each([1, 2, 3])('case %i', (n) => expect(n).toBeGreaterThan(0));\n";
        let dynamic = "it.each(rows)('other %i', (n) => expect(n).toBeDefined());\n";
        let extracted = "const rows = [1, 2, 3];\nit.each(rows)('case %i', (n) => expect(n).toBeGreaterThan(0));\n";

        let move_to_dynamic_file = [
            file("src/a.test.ts", literal, ""),
            file("src/b.test.ts", dynamic, &format!("{dynamic}{literal}")),
        ];
        assert!(removed_test_findings(&move_to_dynamic_file).is_empty());

        let move_and_extract = [
            file("src/a.test.ts", literal, ""),
            file("src/b.test.ts", "", extracted),
        ];
        assert!(removed_test_findings(&move_and_extract).is_empty());
    }

    #[test]
    fn parameterized_suite_row_removal_and_uncountable_refactors() {
        let path = "src/suite.test.ts";
        let three_rows = r"
            describe.each([1, 2, 3])('suite %i', (x) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            });
        ";
        let two_rows = three_rows.replace("[1, 2, 3]", "[1, 2]");
        assert_eq!(
            removed_test_findings(&[file(path, three_rows, &two_rows)]),
            pairs(&[(path, "test cases: 6 -> 4")])
        );

        let extracted_const = r"
            const rows = [1, 2, 3];
            describe.each(rows)('suite %i', (x) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            });
        ";
        let named_callback = r"
            const registerSuite = (x: number) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            };
            describe.each([1, 2, 3])('suite %i', registerSuite);
        ";
        let helper_callback = r"
            const registerSuite = (x: number) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            };
            describe.each([1, 2, 3])('suite %i', (x) => registerSuite(x));
        ";
        let partial_helper = r"
            const more = (x: number) => {
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            };
            describe.each([1, 2, 3])('suite %i', (x) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                more(x);
            });
        ";
        let nested_describe_helper = r"
            const more = (x: number) => {
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            };
            describe.each([1, 2, 3])('suite %i', (x) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                describe('nested', () => more(x));
            });
        ";
        let named_nested_describe = r"
            const more = () => {
                it('integer', () => expect(Number.isInteger(1)).toBe(true));
            };
            describe.each([1, 2, 3])('suite %i', (x) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                describe('nested', more);
            });
        ";
        let plain_describes_with_helper = r"
            const registerSuite = (x: number) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            };
            describe('suite 1', () => registerSuite(1));
            describe('suite 2', () => registerSuite(2));
            describe('suite 3', () => registerSuite(3));
        ";
        let spread = three_rows.replace("[1, 2, 3]", "[1, 2, 3, ...more]");
        let skip_if = three_rows.replace("describe.each", "describe.skipIf(skip).each");
        let tagged_template = r"
            describe.each`
                x
                ${1}
                ${2}
                ${3}
            `('suite $x', ({ x }) => {
                it('positive', () => expect(x).toBeGreaterThan(0));
                it('integer', () => expect(Number.isInteger(x)).toBe(true));
            });
        ";

        for head in [
            extracted_const,
            named_callback,
            helper_callback,
            partial_helper,
            nested_describe_helper,
            named_nested_describe,
            plain_describes_with_helper,
            &spread,
            &skip_if,
            tagged_template,
        ] {
            assert!(
                removed_test_findings(&[file(path, three_rows, head)]).is_empty(),
                "expected no weakening for:\n{head}"
            );
        }
    }
}
