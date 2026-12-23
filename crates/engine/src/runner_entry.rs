//! The test entry points that a test runner executes. A type test, a bench
//! file and a test helper module are test entry points of the module graph,
//! but no runner runs them.

use std::path::Path;

use fallow_types::discover::FileId;

use crate::graph::ModuleGraph;
use crate::module_graph::relative_key_path;

/// File-name markers of a Vitest benchmark file (`add.bench.ts`). `vitest
/// bench` runs these files, and `vitest run` never does.
const BENCH_FILE_MARKERS: &[&str] = &[".bench.", ".benchmark."];

/// The directory of Jest-style tests. A file below it without a test-file
/// marker is a test helper unless a runner test pattern selects it.
const JEST_TEST_DIR_NAME: &str = "__tests__";

/// File-name markers of a test file in the default patterns of Vitest,
/// `node --test` and `bun test`.
const TEST_FILE_MARKERS: &[&str] = &[".test.", ".spec.", "_test.", "-test.", "_spec."];

/// True when a lowercase file name holds a test-file marker such as
/// `.test.` or `_spec.`.
fn has_name_marker(name: &str) -> bool {
    TEST_FILE_MARKERS.iter().any(|marker| name.contains(marker))
}

/// File-name prefixes of a test file in the default patterns of
/// `node --test` (`test.js`, `test-name.js`).
const TEST_FILE_PREFIXES: &[&str] = &["test.", "test-"];

/// True when a test runner executes the test entry point `entry` of `graph`.
/// A type test, a bench file and a test helper module are entry points of
/// the module graph, but `vitest run`, `node --test` and `bun test` do not
/// run them.
pub fn runner_runs_test_entry(
    graph: &ModuleGraph,
    root: &Path,
    test_includes: Option<&crate::core_backend::BackendTestIncludes>,
    entry: FileId,
) -> bool {
    let Some(node) = graph.module(entry) else {
        return false;
    };
    let path = relative_key_path(&node.path, root);
    runs_as_test(&path) && !is_test_helper(graph, test_includes, entry, &path)
}

/// True for a path that is no type test and no bench file.
pub fn runs_as_test(path: &str) -> bool {
    !is_type_test_path(path) && !is_bench_path(path)
}

/// True for a bench file that is not also a test file. `perf.bench.test.ts`
/// matches the Vitest default include, so `vitest run` runs it.
fn is_bench_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    BENCH_FILE_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
        && !has_test_file_marker(name)
}

/// True when a lowercase file name matches a default test pattern of a
/// supported runner.
pub fn has_test_file_marker(name: &str) -> bool {
    has_name_marker(name)
        || TEST_FILE_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// True for a module below `__tests__` that has no test-file marker and that
/// no runner test pattern selects, for example `src/__tests__/utils.ts` or
/// `src/__tests__/support/test-gateway.ts`. The Vitest default include does
/// not select it. The `test-` and `test.` prefixes are `node --test` patterns,
/// so they do not count here: a file that a `node --test` script names is
/// selected by its script pattern. Without the runner patterns, a module that
/// another module imports is a helper.
fn is_test_helper(
    graph: &ModuleGraph,
    test_includes: Option<&crate::core_backend::BackendTestIncludes>,
    entry: FileId,
    path: &str,
) -> bool {
    let lower = path.to_ascii_lowercase();
    let mut segments = lower.split('/').rev();
    let name = segments.next().unwrap_or_default();
    if !segments.any(|segment| segment == JEST_TEST_DIR_NAME) {
        return false;
    }
    match test_includes {
        Some(includes) => !has_name_marker(name) && !includes.selects(path),
        None => !has_test_file_marker(name) && !graph.importers_of(entry).is_empty(),
    }
}

/// File-name markers of a type test (`index.test-d.ts`, `a.spec-d.ts`).
const TYPE_TEST_FILE_MARKERS: &[&str] = &[".test-d.", ".spec-d."];

/// The directory of `tsd` type tests.
const TYPE_TEST_DIR_NAME: &str = "test-d";

/// The extensions of a type test below [`TYPE_TEST_DIR_NAME`]. `tsd` reads
/// TypeScript files only.
const TYPE_TEST_DIR_EXTENSIONS: &[&str] = &[".ts", ".tsx", ".mts", ".cts"];

fn is_type_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let mut segments = lower.split('/').rev();
    let name = segments.next().unwrap_or_default();
    TYPE_TEST_FILE_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
        || (TYPE_TEST_DIR_EXTENSIONS
            .iter()
            .any(|extension| name.ends_with(extension))
            && segments.any(|segment| segment == TYPE_TEST_DIR_NAME))
}

/// Import sources of database clients, ORMs and query builders. A subpath
/// such as `drizzle-orm/libsql` matches its package.
pub const DATABASE_PACKAGES: [&str; 19] = [
    "@libsql/client",
    "@neondatabase/serverless",
    "@planetscale/database",
    "@prisma/client",
    "@vercel/postgres",
    "better-sqlite3",
    "drizzle-orm",
    "knex",
    "kysely",
    "libsql",
    "mongodb",
    "mongoose",
    "mysql",
    "mysql2",
    "pg",
    "postgres",
    "sequelize",
    "sqlite3",
    "typeorm",
];

#[cfg(test)]
mod tests {
    use super::{has_test_file_marker, is_bench_path, is_type_test_path};

    #[test]
    fn a_bench_file_with_a_test_marker_stays_a_test_file() {
        assert!(is_bench_path("benchmarks/add.bench.ts"));
        assert!(is_bench_path("src/Add.Benchmark.js"));
        assert!(!is_bench_path("src/perf.bench.test.ts"));
        assert!(!is_bench_path("src/add.test.ts"));
        for name in [
            "a.test.js",
            "a.spec.ts",
            "a_test.js",
            "a-test.mjs",
            "a_spec.ts",
            "test.js",
            "test-a.js",
        ] {
            assert!(has_test_file_marker(name), "{name}");
        }
        for name in ["utils.ts", "setup.js", "contest.ts", "latest.js"] {
            assert!(!has_test_file_marker(name), "{name}");
        }
    }

    #[test]
    fn type_tests_are_named_by_marker_or_test_d_directory() {
        for path in [
            "test/types/index.test-d.ts",
            "src/a.spec-d.tsx",
            "test-d/index.ts",
            "packages/x/Test-D/a.ts",
        ] {
            assert!(is_type_test_path(path), "{path}");
        }
        for path in [
            "test/a.test.ts",
            "src/test-data.ts",
            "test-d.ts",
            "src/a-test-d.ts",
            "test-d/helper.js",
        ] {
            assert!(!is_type_test_path(path), "{path}");
        }
    }
}
