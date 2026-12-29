//! The path filter check carried by `fallow project info --workflow-paths`.
//!
//! A GitHub Actions workflow with an `on.<event>.paths` filter does not run
//! for a change of a file that the filter does not select. The check compares
//! each filter with the runtime imports of the files that it selects. It is
//! advisory and never changes the exit code.

use serde::Serialize;

/// `workflow_paths` block of `fallow project info --workflow-paths --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowPathsListing {
    /// Number of path filters in the workflow files. Events of one workflow
    /// with equal patterns count as one filter. A file that is not valid YAML
    /// adds a row to `skipped`, but no filter to this count.
    pub filter_count: usize,
    /// The filters that select most of the dependencies of their code and
    /// miss some, sorted by workflow and line.
    pub gaps: Vec<WorkflowPathGapOutput>,
    /// The filters without a verdict, and the reason, sorted by workflow and
    /// line. A filter that misses no import is in neither list.
    pub skipped: Vec<SkippedWorkflowFilterOutput>,
}

/// One filter of [`WorkflowPathsListing::gaps`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkflowPathGapOutput {
    /// Root-relative path of the workflow file.
    pub workflow: String,
    /// The events that use this filter: `push`, `pull_request` or
    /// `pull_request_target`.
    pub events: Vec<String>,
    /// 1-based line of the `paths` key of the first event.
    pub line: u32,
    /// Number of dependencies that the filter selects: files that selected
    /// code imports directly and that another pattern of the filter selects.
    pub covered_count: usize,
    /// Number of rows in `missed_files`.
    pub missed_count: usize,
    /// The files that selected code imports directly at runtime and that the
    /// filter does not select, sorted by path. For `events`, a change of only
    /// these files starts no run.
    pub missed_files: Vec<MissedWorkflowFileOutput>,
    /// Number of files that the filter does not select and that load only
    /// through `missed_files`.
    pub transitive_missed_count: usize,
}

/// One row of [`WorkflowPathGapOutput::missed_files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MissedWorkflowFileOutput {
    /// Root-relative path of the file that the filter does not select.
    pub path: String,
    /// Root-relative path of the first file, by path, that the filter
    /// selects and that imports `path`.
    pub imported_by: String,
}

/// Why [`WorkflowPathsListing::skipped`] has a filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowFilterSkipReason {
    /// A `# fallow-ignore-next-line workflow-path-gap` comment is on the line
    /// before the filter of one of its events.
    Suppressed,
    /// The filter misses at least as many dependencies as it selects, so it
    /// is narrow on purpose. A filter that selects only the folder of a
    /// package is the usual case.
    Narrow,
    /// Each missed import matches a `paths-ignore` pattern or a `!` pattern,
    /// so the workflow excludes it on purpose.
    ExcludedByPattern,
    /// A pattern has a form that the GitHub documentation does not define,
    /// for example `!` in `paths-ignore`.
    UnsupportedPattern,
    /// GitHub does not accept the filter: `paths` and `paths-ignore` for one
    /// event, a list with only `!` patterns, or a value that is not a list of
    /// strings.
    InvalidFilter,
    /// The `push` event has a tag filter and no branch filter. GitHub does
    /// not read path filters for a push of a tag, so the filter has no effect.
    TagsOnly,
    /// The workflow file is not valid YAML in UTF-8.
    InvalidYaml,
}

/// One row of [`WorkflowPathsListing::skipped`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SkippedWorkflowFilterOutput {
    /// Root-relative path of the workflow file.
    pub workflow: String,
    /// The events that use this filter. Empty for `invalid-yaml`.
    pub events: Vec<String>,
    /// 1-based line of the filter key of the first event. `null` for
    /// `invalid-yaml`.
    pub line: Option<u32>,
    /// Why the filter has no verdict.
    pub reason: WorkflowFilterSkipReason,
    /// Number of dependencies that the filter selects, as in
    /// [`WorkflowPathGapOutput::covered_count`]. `null` when `missed_count`
    /// is `null`.
    pub covered_count: Option<usize>,
    /// Number of files that selected code imports directly at runtime and
    /// that the filter does not select. `null` when fallow did not compare
    /// the filter with the imports.
    pub missed_count: Option<usize>,
}
