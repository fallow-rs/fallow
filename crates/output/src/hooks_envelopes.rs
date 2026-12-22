//! Reports of `fallow setup hooks status`, `install` and `uninstall`.

use serde::Serialize;

use crate::agent_setup::SetupMode;

/// The state of one hook surface.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HookSurfaceStatus {
    /// Whether the hook is installed.
    pub installed: bool,
    /// Whether the file has a block or script that fallow manages.
    pub managed_block_present: bool,
    /// Whether the managed content has local edits.
    pub user_edited: bool,
    /// The path of the surface.
    pub path: String,
    /// The fallow version that wrote the script, when the script records it.
    pub script_version: Option<String>,
    /// The minimum fallow version that the script accepts.
    pub min_version_floor: Option<String>,
}

/// The state of each hook surface of a project.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HooksStatusReport {
    /// The Git pre-commit hook.
    pub git: HookSurfaceStatus,
    /// The Claude Code gate.
    pub claude: HookSurfaceStatus,
    /// The `AGENTS.md` routing block.
    pub codex: HookSurfaceStatus,
    /// The `.codex/hooks.json` PreToolUse gate and its script.
    pub codex_gate: HookSurfaceStatus,
    /// The Grok Build gate.
    pub grok: HookSurfaceStatus,
}

/// The report of `fallow setup hooks status`. It has no `protocol_version` and
/// no `schema_version`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow setup hooks status --format json")
)]
pub struct HooksStatusOutput {
    /// The hook surfaces.
    pub hooks: HooksStatusReport,
    /// The exit code of the command.
    pub exit_code: u8,
}

/// The Git hook manager of a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHookManager {
    /// The hooks directory of Git.
    Git,
    /// Husky.
    Husky,
    /// Lefthook.
    Lefthook,
}

/// Result of installing or removing a Git hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GitHookOutcome {
    /// The hook did not exist.
    Created,
    /// The hook replaced an earlier one.
    Updated,
    /// The hook was already current.
    Unchanged,
    /// The hook was removed.
    Removed,
    /// There was no hook to remove.
    NotPresent,
    /// The hook manager needs a manual change; `hint` describes it.
    Manual,
}

/// The hooks that a command changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HooksTarget {
    /// Git hooks.
    Git,
    /// Coding-agent gates.
    Agent,
}

/// The owner of one changed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HookActionSurface {
    /// The Git pre-commit hook.
    Git,
    /// Claude Code.
    Claude,
    /// Grok Build.
    Grok,
    /// OpenAI Codex CLI.
    Codex,
    /// The shared `AGENTS.md` block.
    Agents,
}

/// The type of one changed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HookActionKind {
    /// A Git hook file.
    Hook,
    /// A harness settings file.
    Settings,
    /// A gate script.
    Script,
    /// The managed block in `AGENTS.md`.
    AgentsBlock,
    /// The `.gitignore` entry.
    Gitignore,
}

/// What happened to one file. Under `--dry-run`, what would happen to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HookActionOutcome {
    /// The file or handler did not exist.
    Created,
    /// The file or handler changed.
    Updated,
    /// The content was already current.
    Unchanged,
    /// The content was removed.
    Removed,
    /// There was nothing to remove.
    NotPresent,
    /// The hook manager needs a manual change.
    Manual,
    /// The managed block was added.
    Inserted,
    /// The managed block was replaced.
    Replaced,
    /// The script has local edits, so the command kept it.
    UserEditedPreserved,
    /// The managed block has broken markers, so the command kept it.
    MalformedPreserved,
}

/// The result for one file.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct HookActionEntry {
    /// The owner of the file.
    pub surface: HookActionSurface,
    /// The type of the file.
    pub kind: HookActionKind,
    /// The path, relative to the project root when it is below the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What happened to the file.
    pub outcome: HookActionOutcome,
    /// The outcome as text for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The report of `fallow setup hooks install` and `fallow setup hooks uninstall`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow setup hooks install|uninstall --format json")
)]
pub struct HooksActionOutput {
    /// Whether the command installs or removes.
    pub mode: SetupMode,
    /// The hooks that the command changes.
    pub target: HooksTarget,
    /// Whether the command only previews the changes.
    pub dry_run: bool,
    /// The Git hook manager. Present only for the `git` target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<GitHookManager>,
    /// The Git hook path. Present only for the `git` target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The result of the Git hook. Present only for the `git` target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<GitHookOutcome>,
    /// The manual step, when the hook manager needs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// The result for each file.
    pub entries: Vec<HookActionEntry>,
}
