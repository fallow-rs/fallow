//! Reports of the maintenance commands: the audit cache, saved baselines and
//! the v4 migration.

use std::path::PathBuf;

use serde::Serialize;

/// The report of `fallow config cache status`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config cache status --format json")
)]
pub struct CacheStatusOutput {
    /// The command: always `cache status`.
    pub command: &'static str,
    /// The project root.
    pub root: PathBuf,
    /// The number of reusable audit caches.
    pub found: usize,
}

/// The report of `fallow config cache clear`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config cache clear --format json")
)]
pub struct AuditCacheRemoveOutput {
    /// The command: always `cache clear`.
    pub command: &'static str,
    /// The project root.
    pub root: PathBuf,
    /// Whether the command only previews the removal.
    pub dry_run: bool,
    /// The number of reusable audit caches.
    pub found: usize,
    /// The number of caches that a run without `--dry-run` removes.
    pub would_remove: usize,
    /// The number of removed caches.
    pub removed: usize,
    /// The number of caches that the command could not remove.
    pub skipped: usize,
    /// Whether the command skipped no cache.
    pub complete: bool,
}

/// Which enumeration pass produced a sweep candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditCachePass {
    /// The requested root's own cache entry.
    Owned,
    /// Old SHA-suffixed entries under this repo's hash.
    Legacy,
    /// Entries under other repo hashes.
    Foreign,
    /// Base-snapshot payload files below the project cache directory
    /// (`<cache>/cache/audit-base-v*/<hash>.bin`).
    Snapshot,
}

impl AuditCachePass {
    /// The JSON value of the variant.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owned => "owned",
            Self::Legacy => "legacy",
            Self::Foreign => "foreign",
            Self::Snapshot => "snapshot",
        }
    }
}

/// The decision for one cache entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditCacheDisposition {
    /// The command removed the entry.
    Removed,
    /// The command kept the entry.
    Kept,
    /// Another run holds the lock of the entry.
    Skipped,
    /// The command could not remove the entry.
    Failed,
}

impl AuditCacheDisposition {
    /// The JSON value of the variant.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Removed => "removed",
            Self::Kept => "kept",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }
}

/// Which precedence level supplied an effective cache limit (the age
/// threshold or the size cap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditCacheLimitSource {
    /// A command-line flag.
    Flag,
    /// An environment variable.
    Env,
    /// The config file.
    Config,
    /// The built-in default.
    Default,
}

impl AuditCacheLimitSource {
    /// The JSON value of the variant.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Env => "env",
            Self::Config => "config",
            Self::Default => "default",
        }
    }
}

/// One cache entry that `fallow config cache prune` examined.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditCachePruneEntry {
    /// The path of the entry.
    pub path: PathBuf,
    /// The scan that found the entry.
    pub pass: AuditCachePass,
    /// The decision for the entry.
    pub disposition: AuditCacheDisposition,
    /// The stable code of the reason for the decision.
    pub reason: &'static str,
    /// The days since the last use, when known.
    pub age_days: Option<u64>,
    /// The size on disk, when measured.
    pub size_bytes: Option<u64>,
    /// The project that owns the entry, when known.
    pub owner_root: Option<String>,
}

/// The report of `fallow config cache prune`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config cache prune --format json")
)]
pub struct AuditCachePruneOutput {
    /// The command: always `cache prune`.
    pub command: &'static str,
    /// The project root.
    pub root: PathBuf,
    /// The directory that the command scanned.
    pub scan_root: PathBuf,
    /// Whether the command only previews the removal.
    pub dry_run: bool,
    /// The age limit in days. `0` turns the age limit off.
    pub max_age_days: u32,
    /// The input that set the age limit.
    pub max_age_source: AuditCacheLimitSource,
    /// The size limit in MiB. `0` turns the size limit off.
    pub max_size_mb: u32,
    /// The input that set the size limit.
    pub max_size_source: AuditCacheLimitSource,
    /// The examined entries.
    pub entries: Vec<AuditCachePruneEntry>,
    /// The number of examined entries.
    pub found: usize,
    /// The number of removed entries.
    pub removed: usize,
    /// The number of kept entries.
    pub kept: usize,
    /// The number of entries in use.
    pub skipped: usize,
    /// The number of entries that the command could not remove.
    pub failed: usize,
    /// The number of kept entries whose old Git registration was removed.
    pub deregistered: usize,
    /// Whether the command skipped no entry and failed on no entry.
    pub complete: bool,
    /// The size of the removed entries.
    pub reclaimed_bytes: u64,
}

/// The result for one baseline file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum BaselinePruneStatus {
    /// The command wrote the smaller file.
    Pruned,
    /// A run without `--check` writes a smaller file.
    WouldPrune,
    /// The file has no stale entry.
    Unchanged,
    /// The run cannot judge the file; `reason_code` says why.
    Refused,
    /// The command could not read or write the file.
    Error,
}

/// One baseline entry that matches no current finding.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselineRemovedEntry {
    /// The finding category of the entry.
    pub category: String,
    /// The baseline key.
    pub key: String,
    /// The number of removed occurrences.
    pub count: usize,
}

/// One baseline entry that moved to a lower severity.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselineTightenedEntry {
    /// The baseline key.
    pub key: String,
    /// The saved severity.
    pub from: String,
    /// The current severity.
    pub to: String,
    /// The number of changed occurrences.
    pub count: usize,
}

/// The report for one baseline file.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselinePruneFile {
    /// The baseline format: `dead-code`, `health` or `duplication`.
    pub kind: &'static str,
    /// The path, relative to the project root when it is below the root.
    pub path: String,
    /// The result for the file.
    pub status: BaselinePruneStatus,
    /// The number of entries before the prune.
    pub entries_before: usize,
    /// The number of entries after the prune.
    pub entries_after: usize,
    /// The removed entries.
    pub removed: Vec<BaselineRemovedEntry>,
    /// The entries with a lower severity.
    pub tightened: Vec<BaselineTightenedEntry>,
    /// The stable code of a refusal.
    pub reason_code: Option<&'static str>,
    /// The text of a refusal or an error.
    pub reason: Option<String>,
}

/// The type of a baseline action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum BaselinePruneActionType {
    /// Stage the pruned files.
    StageBaselines,
    /// Run the prune command.
    PruneBaselines,
    /// Save the baseline again after a review.
    ResaveBaseline,
}

/// A command to run after the prune.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BaselinePruneAction {
    /// The type of the action.
    #[serde(rename = "type")]
    pub action_type: BaselinePruneActionType,
    /// Whether a tool can run the command without a review.
    pub auto_fixable: bool,
    /// What the action does.
    pub description: String,
    /// The baseline file of the action. Absent when the action covers more files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The files to stage. Present only for `stage-baselines`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
    /// The command to run.
    pub command: String,
}

/// The report of `fallow config baselines prune`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow config baselines prune --format json")
)]
pub struct BaselinesPruneOutput {
    /// Whether the command only checks the files (`--check`).
    pub check: bool,
    /// The report for each baseline file.
    pub files: Vec<BaselinePruneFile>,
    /// The commands to run next.
    pub actions: Vec<BaselinePruneAction>,
}

/// One file that the v4 migration changes.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MigrateV4Change {
    /// The path of the file.
    pub path: String,
    /// The change as a unified diff.
    pub diff: String,
}

/// The report of `fallow migrate v4`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow migrate v4 --format json")
)]
pub struct MigrateV4Output {
    /// Whether the command only previews the changes. `--write` applies them.
    pub dry_run: bool,
    /// The change of each file.
    pub changes: Vec<MigrateV4Change>,
    /// The manual steps. The required steps come last.
    pub notes: Vec<String>,
}
