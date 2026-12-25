//! Advisory test selection carried by `fallow project info --affected-tests`.
//!
//! The selection comes from static import reachability. It is a fast local
//! subset of the test suite, not a replacement for the full suite in CI. A
//! test can depend on a changed file in a way that the import graph does not
//! show, for example through a file that it reads at run time.

use serde::Serialize;

/// `affected_tests` block of `fallow project info --affected-tests --base <REF> --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AffectedTestsListing {
    /// The git ref of `--base`. The changed files are the files that differ
    /// between the merge base of this ref and the working tree, untracked
    /// files included. With `--committed-only`, the changed files are the
    /// files that the commits from the merge base to `HEAD` change.
    pub base: String,
    /// The `--workspace` package. `null` without the flag. With a package,
    /// `tests` holds only the test files of that package, and the paths stay
    /// relative to the project root.
    pub workspace: Option<AffectedTestsWorkspace>,
    /// True when the diff touches a file that can change the result of any
    /// test: a lockfile, a `package.json`, a test runner config, a test setup
    /// file, a module that a runner config or a setup file imports, a `.env`
    /// file, a deleted source file, or a source file with an import that the
    /// graph cannot follow. Run the full suite when this is true.
    pub full_run_required: bool,
    /// One row for each changed file that sets `full_run_required`.
    pub full_run_reasons: Vec<FullRunReasonOutput>,
    /// Number of rows in `tests`.
    pub test_count: usize,
    /// The test files that a test runner runs and that reach a changed file
    /// through imports, sorted by path. With `--workspace`, only the test
    /// files of that workspace package.
    pub tests: Vec<AffectedTestOutput>,
    /// Changed files that no test of the project reaches, sorted by path.
    /// The `--workspace` filter does not change this list.
    pub untested_changes: Vec<UntestedChangeOutput>,
    /// Number of end-to-end spec files in the project: tests of a Playwright,
    /// Cypress, or WebdriverIO plugin that import that framework or sit below
    /// an `e2e`, `cypress`, or `playwright` directory. These specs test the
    /// app through a browser or a server, not through imports, so the
    /// selection never includes them.
    pub e2e_spec_count: usize,
}

/// The package of [`AffectedTestsListing::workspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AffectedTestsWorkspace {
    /// The package name, the value that `--workspace` accepts.
    pub name: String,
    /// Root-relative path of the package directory, with `/` separators.
    /// Strip this prefix and a `/` from a test path to get the path that a
    /// runner in the package directory reads.
    pub path: String,
}

/// One test file of [`AffectedTestsListing::tests`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AffectedTestOutput {
    /// Root-relative path of the test file.
    pub path: String,
    /// Name of the workspace package that holds the test file, the value
    /// that `--workspace` accepts. `null` when no workspace package holds
    /// the file, for example in a project without workspaces.
    pub workspace: Option<String>,
    /// The source that declared the test entry point, as
    /// `fallow project info --entry-points` reports it, for example `vitest`
    /// or `test file`.
    pub source: String,
    /// Every changed file that this test reaches, sorted by path.
    pub changed_files: Vec<String>,
    /// The shortest import chain from the test file to one of
    /// `changed_files`, both ends included. A changed test file has a chain
    /// of one element.
    pub chain: Vec<String>,
}

/// Why a changed file sets [`AffectedTestsListing::full_run_required`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum FullRunReason {
    /// A package manager lockfile changed, so installed dependencies can differ.
    Lockfile,
    /// A `package.json` changed: dependencies, scripts, or `exports`.
    PackageManifest,
    /// A test runner, bundler, or TypeScript config changed, or a module
    /// that a runner config imports.
    RunnerConfig,
    /// A setup or preload file of the test runner changed, or a module that
    /// one imports. Each test loads it.
    SetupFile,
    /// A source file that an alias of the test runner config names as its
    /// replacement changed, or a module that one imports. A test that imports
    /// the aliased name loads it, and the graph cannot always show which.
    TestAlias,
    /// A `.env` file changed. Tests can read it at run time.
    EnvFile,
    /// A source file was deleted. A test that imported it now fails to load.
    DeletedSource,
    /// A changed source file has an import that does not resolve, or an
    /// `import()` or `require()` with a computed specifier, so the graph
    /// cannot tell which tests reach its target.
    UnresolvedImport,
}

/// One row of [`AffectedTestsListing::full_run_reasons`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FullRunReasonOutput {
    /// Root-relative path of the changed file.
    pub path: String,
    /// Why this file requires the full suite.
    pub reason: FullRunReason,
}

/// Why no selected test covers a changed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum UntestedChangeReason {
    /// The file is in the module graph, but no test file imports it,
    /// directly or through other modules.
    NoTestReaches,
    /// The file is not a module of the graph, for example a JSON fixture, a
    /// stylesheet, or a file that the config ignores.
    NotInGraph,
}

/// One row of [`AffectedTestsListing::untested_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UntestedChangeOutput {
    /// Root-relative path of the changed file.
    pub path: String,
    /// Why no selected test covers the file.
    pub reason: UntestedChangeReason,
}
