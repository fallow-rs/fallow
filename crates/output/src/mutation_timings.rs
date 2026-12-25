//! Mutation run timings and type-check skip metadata.

use serde::{Deserialize, Serialize};

/// The wall time of each phase, and the summed worker time of the wide
/// survivor retries, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTimings {
    /// The analysis and the plan.
    pub plan_ms: u64,
    /// The companion install, the run directory, and the first `init`.
    pub setup_ms: u64,
    /// The first dry run: the test files without dry-run facts in the
    /// cache. Near zero when each file had stored facts.
    pub dry_run_ms: u64,
    /// The mutant runs. The type check before the tests
    /// (`--typecheck=all`) counts in `typecheck_ms` only.
    pub mutants_ms: u64,
    /// The second runs of survived and timed-out mutants.
    pub retry_ms: u64,
    /// Summed worker time, not wall time. It covers the survivor retries
    /// that ran each passing test of their test files, not only the
    /// covering tests. It can be larger than `retry_ms` when more than one
    /// worker runs retries. A retry that ran as parts on more workers
    /// counts its wall time. Zero when no such retry ran.
    pub retry_wide_worker_ms: u64,
    /// The overlay pass for authored edits without a switch host. Zero when
    /// no overlay run happened.
    #[serde(default)]
    pub overlay_ms: u64,
    /// The type check of the mutants, before and after their tests. Zero
    /// when the run did not check them.
    pub typecheck_ms: u64,
}

/// Why the type check did not check a survivor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationTypecheckSkipReason {
    /// No TypeScript project includes the file.
    NoProject,
    /// The checker does not check the file: a `// @ts-nocheck` comment, or a
    /// JavaScript file without `checkJs`.
    NotTypeChecked,
    /// The file changed after the plan.
    SourceChanged,
    /// The file does not exist.
    FileMissing,
    /// The checker cannot read the file type: a Vue, Svelte or Astro
    /// component file.
    UnsupportedFile,
}

/// The number of survivors with one skip reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTypecheckSkip {
    /// Why the type check did not check these survivors.
    pub reason: MutationTypecheckSkipReason,
    /// The number of survivors.
    pub count: usize,
}
