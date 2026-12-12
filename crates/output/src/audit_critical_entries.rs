//! Changes of the eager closure of each selected entry module.
//!
//! `fallow audit --brief --critical-entry <path>` compares the eager closure
//! of each selected entry on the base revision with the eager closure on the
//! head revision. The eager closure holds the project modules that load
//! through static, value-carrying imports. Type-only imports, `import()`,
//! worker loads and package code are not in it. The section reports static
//! reachability only. It makes no claim about execution time, and it never
//! changes the verdict or the exit code.

use serde::Serialize;

/// Most modules listed in each module list of one entry. The count field of
/// the list keeps the full number.
pub const CRITICAL_ENTRY_LIST_CAP: usize = 25;

/// The brief section of `--critical-entry`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CriticalEntriesReport {
    /// One row for each selector, in the order of the flags.
    pub entries: Vec<CriticalEntry>,
}

/// The result of one selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CriticalEntry {
    /// The selector as the run normalized it: a path relative to the project
    /// root, with forward slashes.
    pub selector: String,
    /// How the selector matched the two revisions.
    pub status: CriticalEntryStatus,
    /// Why the run did not compare the entry. Present only when `status` is
    /// `not_measured`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CriticalEntryNotMeasuredReason>,
    /// The module that the selector matched on the base revision, after the
    /// rename map of the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_path: Option<String>,
    /// The module that the selector matched on the head revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_path: Option<String>,
    /// Modules in the eager closure on the base revision, the entry included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_eager_modules: Option<usize>,
    /// Modules in the eager closure on the head revision, the entry included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_eager_modules: Option<usize>,
    /// The modules that match the selector without an extension. Present
    /// only when `status` is `ambiguous`. Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    /// Number of modules that are eager on head and not eager on base.
    /// Present only when `status` is `measured`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_eager_count: Option<usize>,
    /// The first `CRITICAL_ENTRY_LIST_CAP` added modules, sorted by path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_eager: Option<Vec<AddedEagerModule>>,
    /// Number of modules that are eager on base and not eager on head.
    /// Present only when `status` is `measured`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_eager_count: Option<usize>,
    /// The first `CRITICAL_ENTRY_LIST_CAP` removed modules, sorted by path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_eager: Option<Vec<EagerModule>>,
    /// Number of changed files that are eager on both revisions. Present
    /// only when `status` is `measured`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_eager_count: Option<usize>,
    /// The first `CRITICAL_ENTRY_LIST_CAP` changed eager modules, sorted by
    /// path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_eager: Option<Vec<EagerModule>>,
}

/// How one selector matched the two revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CriticalEntryStatus {
    /// One module matches on each revision, and a runtime entry point
    /// loads it at runtime on head. The module lists compare the two closures.
    Measured,
    /// The module matches on head only.
    AddedEntry,
    /// The module matches on base only.
    RemovedEntry,
    /// No module matches on either revision.
    Unresolved,
    /// One module matches on head, but no runtime entry point loads it. A
    /// route over type-only imports loads nothing.
    Unreachable,
    /// More than one module matches the selector without an extension.
    Ambiguous,
    /// The run has no module graph for one revision.
    NotMeasured,
}

/// Why the run did not compare an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CriticalEntryNotMeasuredReason {
    /// The change has no changed file, so the audit ran no analysis.
    NoAnalysis,
    /// The audit has no base snapshot, for example because the base pass was
    /// skipped or failed.
    NoBase,
}

/// A module that is eager on one revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EagerModule {
    /// Root-relative path.
    pub path: String,
}

/// A module that is eager on head and was not eager on base.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AddedEagerModule {
    /// Root-relative path.
    pub path: String,
    /// One shortest eager import chain on head, from the entry to the module.
    /// Each item is a root-relative path. The first item is the entry.
    pub witness: Vec<String>,
    /// The import after the last module on the witness that a base loads
    /// eagerly. Its importer was eager on base and its target was not, so
    /// this import brought the target into the closure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_edge: Option<NewEagerEdge>,
}

/// One import that brought a module into the eager closure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NewEagerEdge {
    /// Root-relative path of the importing module.
    pub importer: String,
    /// 1-based line of the import in `importer`. Absent for an import without
    /// a binding span, such as `export * from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Root-relative path of the imported module.
    pub target: String,
}
