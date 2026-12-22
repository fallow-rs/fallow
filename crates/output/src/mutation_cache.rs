//! The cache facts of a `fallow mutation` run: the result cache, the
//! dry-run cache and the reach selection.

use serde::{Deserialize, Serialize};

/// The part of a source file that the cache keys of a run hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationSourceKey {
    /// The code of a JavaScript or TypeScript file, without plain comments
    /// and layout.
    Code,
}

/// The result cache facts of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationCacheOutput {
    /// The mutants whose status came from the cache. They did not run.
    pub hits: usize,
    /// The results that this run added to the cache.
    pub stored: usize,
    /// The test files whose dry-run facts came from the cache. The first dry
    /// run of the run did not run them. The key parts are in the "Dry-run
    /// cache" section of the mutation testing docs.
    pub dry_run_hits: usize,
    /// The test files with no valid dry-run facts in the cache. The first
    /// dry run of the run ran them.
    pub dry_run_misses: usize,
    /// The count of `dry_run_misses` for each reason: `no-entry` (no stored
    /// facts with the key of the run: a new or changed file, or a file whose
    /// last dry run had a failed test or an error), `unknown-mutant` (the
    /// facts name a mutant outside the plan) and `bound-file-changed` (a test
    /// file of the same earlier dry run that can give the static hits or
    /// loaded files of the facts changed its key, or is not in the dry run).
    /// Absent when no file missed.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub dry_run_miss_reasons: std::collections::BTreeMap<String, usize>,
    /// The test files whose dry-run facts this run added to the cache. A
    /// file with a failed test or an error is not stored.
    pub dry_run_stored: usize,
    /// The test inputs that the cache key does not cover: modules that a
    /// test loads through a dynamic import that the module graph does not
    /// resolve (`dynamic-imports`), and files that a test reads
    /// (`file-reads`). A change to them does not invalidate a cached result.
    pub not_keyed: Vec<String>,
    /// The value `code` when the run has the config key `mutation.cacheKey`
    /// with `code`: the keys then leave out plain comments and layout of the
    /// source files that a test reaches. Absent for the default, where the
    /// keys hash the content of each file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_key: Option<MutationSourceKey>,
    /// The selection of the dry-run test files by recorded function reach.
    /// Absent when the run does not select by reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach_selection: Option<MutationReachSelectionOutput>,
    /// The dry-run facts of a test run of the project that `fallow mutation
    /// test-run` started for the same plan. Absent when no such test run
    /// wrote facts. The files of `used` are not in `dry_run_hits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_run: Option<MutationTestRunFactsOutput>,
}

/// The use of the dry-run facts of a test run of the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationTestRunFactsOutput {
    /// The dry-run test files whose facts came from the test run. The dry
    /// run of the run did not run them.
    pub used: usize,
    /// The dry-run test files with no usable facts of the test run. They
    /// took their facts from the dry-run cache or the dry run.
    pub fell_back: usize,
    /// The count of `fell_back` for each reason. A refusal of a whole test
    /// run process counts each of its files under its reason, so this map
    /// can also hold each value of `refused`. The values and what to do for
    /// each are in the "Test run facts" section of the mutation testing
    /// docs. A new value can come in a minor release.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fallback_reasons: std::collections::BTreeMap<String, usize>,
    /// The reason why the run used no fact of the test run, when it used
    /// none: `no-facts` (the plan exists, but no facts file), `other-scope`
    /// (a test run of this commit used other scope flags), or the reason of
    /// the test run when each of its processes refused the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// The selection of the dry-run test files by recorded function reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationReachSelectionOutput {
    /// The mode of the run. In a `check` run, the dry run ran each test
    /// file, and `violations` compares the covering tests with the dropped
    /// files.
    pub mode: MutationReachSelectionMode,
    /// Where the mode comes from: `flag` (`--reach-selection` or a
    /// programmatic option), `config` (`mutation.reachSelection`) or
    /// `default` (neither is set).
    pub source: MutationReachSelectionSource,
    /// Why the run did not select by reach, when it did not:
    /// `kill-matrix-targets` (a target needs the dry run of its file) or
    /// `runner-shares-modules` (the workers of the runner keep the modules
    /// of one test file for the next one, for example Vitest with
    /// `isolate: false`, so no record is complete). With source `default`,
    /// only `runner-shares-modules` occurs, on the run that learns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<String>,
    /// The test files that the reach record left out of the dry run. In a
    /// check run, the files that it would leave out.
    pub dropped: usize,
    /// The paths of the dropped test files, relative to the project root,
    /// sorted.
    pub dropped_files: Vec<String>,
    /// The count of test files that stayed in the dry run, for each reason:
    /// `no-record`, `environment`, `runner-config-changed`, `new-reach-file`,
    /// `unknown-loaded-file`,
    /// `changed-file-without-probes`, `changed-skeleton`,
    /// `changed-entered-function`, `changed-binding`, `mutant-in-loaded-code`,
    /// `loads-mutated-declarator`,
    /// `mutant-in-entered-function` and `mutant-in-file-without-probes`.
    pub kept: std::collections::BTreeMap<String, usize>,
    /// The changed item that kept test files, for each first cause. The
    /// selection stops at the first check that fails for a test file, so a
    /// test file that two changes keep counts only under the first. The list
    /// is sorted by `count` from high to low, then by the order of the
    /// reasons of `kept` above (not by name), then by `file` and `name`. It
    /// holds at most 50 entries. A reason without a changed item
    /// (`no-record`, `environment`, `runner-config-changed`,
    /// `unknown-loaded-file`) has no entry, so an empty or a short list next
    /// to a large `kept` count means such a reason. Absent when no entry
    /// exists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_by: Vec<MutationKeptByOutput>,
    /// The count of test files (not of entries) of the causes after the
    /// first 50 of `kept_by`. The `count` values of `kept_by` plus this
    /// count equal the sum of `kept` over the reasons with a changed item.
    /// Absent when `kept_by` holds each cause.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kept_by_omitted: usize,
    /// The test files whose reach record this run wrote.
    pub recorded: usize,
    /// In a check run, each mutant that a dropped test file covers. A
    /// non-empty list is a defect of the selection.
    pub violations: Vec<MutationReachViolation>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde gives skip_serializing_if a reference"
)]
const fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// The keys of `kept` in the order of the report: the order that breaks a
/// tie of `count` in `kept_by`.
pub const MUTATION_KEEP_REASONS: [&str; 13] = [
    "no-record",
    "environment",
    "runner-config-changed",
    "new-reach-file",
    "unknown-loaded-file",
    "changed-file-without-probes",
    "changed-skeleton",
    "changed-entered-function",
    "changed-binding",
    "mutant-in-loaded-code",
    "loads-mutated-declarator",
    "mutant-in-entered-function",
    "mutant-in-file-without-probes",
];

/// The changed item that kept test files in the dry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationKeptByOutput {
    /// The keep reason, a key of `kept`. Read `name` together with it: the
    /// meaning of `name` depends on the reason.
    pub reason: String,
    /// The changed file, or the file of the mutant, relative to the project
    /// root.
    pub file: String,
    /// The changed name: a binding or an export for `changed-binding`, the
    /// function key for `changed-entered-function` and
    /// `mutant-in-entered-function`, the variable for
    /// `mutant-in-loaded-code`. Absent for a cause of the whole file, such as
    /// `changed-skeleton`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// For `changed-binding`: the file whose code reads `name`. For the
    /// rule `export-star-clash`: the file with two or more `export * from`
    /// statements. A file without an outline (a component file, a file that
    /// does not parse) counts as a reader of each name and as a file with
    /// such statements.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The rule that keeps the test files when no code reads `name`:
    /// `then-export` (a module runner awaits each module object, so it reads
    /// an export named `then`) or `export-star-clash` (a new or a removed
    /// export can clash through two `export *` statements). A new value can
    /// come in a minor release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// For `loads-mutated-declarator`: the mutant in the variable declarator.
    /// When more than one mutant has the same span, the first mutant of the
    /// plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutant_id: Option<String>,
    /// The test files with this first cause.
    pub count: usize,
}

/// The mode of the reach selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationReachSelectionMode {
    /// Leave out the dropped test files.
    On,
    /// Dry-run each test file and compare.
    Check,
}

/// Where the mode of the reach selection comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MutationReachSelectionSource {
    /// `--reach-selection`, or the option of a programmatic caller.
    Flag,
    /// The `mutation.reachSelection` config key.
    Config,
    /// Neither the flag nor the config key is set.
    Default,
}

/// A mutant that a test file covers although the reach record drops the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MutationReachViolation {
    /// The dropped test file, relative to the project root.
    pub test_file: String,
    /// The mutant that a test of the file covers.
    pub mutant_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the JSON shape of the reach selection object, with its required
    /// `source` field.
    #[test]
    fn the_reach_selection_object_gives_its_source() {
        let reach = MutationReachSelectionOutput {
            mode: MutationReachSelectionMode::On,
            source: MutationReachSelectionSource::Default,
            disabled: Some("runner-shares-modules".to_owned()),
            dropped: 0,
            dropped_files: Vec::new(),
            kept: std::collections::BTreeMap::new(),
            kept_by: Vec::new(),
            kept_by_omitted: 0,
            recorded: 0,
            violations: Vec::new(),
        };
        let json = serde_json::to_value(&reach).expect("the object serializes");
        assert_eq!(
            json,
            serde_json::json!({
                "mode": "on",
                "source": "default",
                "disabled": "runner-shares-modules",
                "dropped": 0,
                "dropped_files": [],
                "kept": {},
                "recorded": 0,
                "violations": []
            })
        );
        for (source, text) in [
            (MutationReachSelectionSource::Flag, "flag"),
            (MutationReachSelectionSource::Config, "config"),
        ] {
            let json = serde_json::to_value(MutationReachSelectionOutput {
                source,
                ..reach.clone()
            })
            .expect("the object serializes");
            assert_eq!(json["source"], text);
        }
    }
}
