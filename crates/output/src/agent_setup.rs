//! Reports of `fallow setup agent install`, `uninstall` and `status`.

use serde::Serialize;

/// Whether a setup command installs or removes its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SetupMode {
    /// The command installs or updates.
    Install,
    /// The command removes.
    Uninstall,
}

impl SetupMode {
    /// The value of the mode in a report.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
        }
    }
}

/// A coding-agent harness that fallow can set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentHarness {
    /// Claude Code: `.mcp.json`, `.claude/skills/`, `.claude/settings.json` gate, `CLAUDE.md` import.
    Claude,
    /// OpenAI Codex CLI: `.codex/config.toml`, `.agents/skills/`, `.codex/hooks.json` gate, `AGENTS.md` block.
    Codex,
    /// Grok Build: `.cursor/mcp.json`, `.agents/skills/`, project `.grok/skills/`, `AGENTS.md`.
    Grok,
    /// OpenCode: `opencode.json` (`mcp.servers`), `.agents/skills/`, `AGENTS.md`.
    Opencode,
    /// Gemini CLI: `.gemini/settings.json`, `.agents/skills/`, `GEMINI.md` import.
    Gemini,
    /// GitHub Copilot: `.mcp.json` (or `~/.copilot/mcp-config.json`), `.agents/skills/`, `AGENTS.md`.
    Copilot,
}

impl AgentHarness {
    /// Every harness, in report order.
    pub const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Grok,
        Self::Opencode,
        Self::Gemini,
        Self::Copilot,
    ];

    /// The value of the harness in a report.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Opencode => "opencode",
            Self::Gemini => "gemini",
            Self::Copilot => "copilot",
        }
    }

    /// The product name of the harness.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Grok => "Grok Build",
            Self::Opencode => "OpenCode",
            Self::Gemini => "Gemini CLI",
            Self::Copilot => "GitHub Copilot",
        }
    }
}

/// One piece of the agent setup that `--without` can skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentStep {
    /// The `AGENTS.md` guide and the imports of it.
    Guide,
    /// The fallow skills.
    Skill,
    /// The MCP server registration.
    Mcp,
    /// The commit and push gate.
    Hooks,
    /// The baseline growth gate and the guardrail weakening gate in the
    /// project config.
    Guardrails,
}

impl AgentStep {
    /// The value of the step in a report.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Guide => "guide",
            Self::Skill => "skill",
            Self::Mcp => "mcp",
            Self::Hooks => "hooks",
            Self::Guardrails => "guardrails",
        }
    }
}

/// Why a step was skipped or refused. `docs/backwards-compatibility.md` lists
/// each value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentStepReason {
    /// A skill named `fallow` exists at the target without a fallow marker.
    SkillNameTaken,
    /// The shipped skill was not available at build time (crates.io builds).
    SkillNotEmbedded,
    /// No `fallow-mcp` launcher could be resolved.
    McpEntryUnavailable,
    /// A `fallow` MCP entry exists that fallow did not write.
    McpEntryForeign,
    /// The only launcher is an absolute path on this machine, unfit for a shared file.
    MachineLocalLauncher,
    /// `--approve` was not passed.
    ApprovalNotRequested,
    /// `.claude/settings.local.json` is tracked by git.
    SettingsLocalTracked,
    /// The harness stores this under a file fallow does not edit; a command is printed instead.
    ManualCommand,
    /// The harness has no supported surface for this step.
    UnsupportedHarness,
    /// The step is project-only and `--user` was passed.
    UserScopeUnsupported,
    /// A hook script has no fallow marker or a managed SKILL.md has local edits.
    UserEdited,
    /// The file is not valid JSON.
    InvalidJson,
    /// The file is not valid TOML.
    InvalidToml,
    /// The JSON document's top level is not an object.
    NotAnObject,
    /// Fallow markers exist but not as a start-then-end pair.
    ManagedBlockMalformed,
    /// In project scope, the path or a directory on the way to it is a
    /// symlink that resolves outside the project root, or a dangling link.
    SymlinkedPath,
    /// Fallow already set up an agent in this project, so the guardrail gates
    /// stay as the project has them. `--guardrails` turns them on.
    ExistingSetup,
    /// The fallow in `node_modules` rejects the config keys of the step.
    FallowTooOld,
    /// Fallow cannot edit the project config: it is code, it is above the
    /// root, or it does not load.
    ConfigNotEditable,
}

impl AgentStepReason {
    /// Every reason.
    pub const ALL: [Self; 19] = [
        Self::SkillNameTaken,
        Self::SkillNotEmbedded,
        Self::McpEntryUnavailable,
        Self::McpEntryForeign,
        Self::MachineLocalLauncher,
        Self::ApprovalNotRequested,
        Self::SettingsLocalTracked,
        Self::ManualCommand,
        Self::UnsupportedHarness,
        Self::UserScopeUnsupported,
        Self::UserEdited,
        Self::InvalidJson,
        Self::InvalidToml,
        Self::NotAnObject,
        Self::ManagedBlockMalformed,
        Self::SymlinkedPath,
        Self::ExistingSetup,
        Self::FallowTooOld,
        Self::ConfigNotEditable,
    ];

    /// The value of the reason in a report.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SkillNameTaken => "skill_name_taken",
            Self::SkillNotEmbedded => "skill_not_embedded",
            Self::McpEntryUnavailable => "mcp_entry_unavailable",
            Self::McpEntryForeign => "mcp_entry_foreign",
            Self::MachineLocalLauncher => "machine_local_launcher",
            Self::ApprovalNotRequested => "approval_not_requested",
            Self::SettingsLocalTracked => "settings_local_tracked",
            Self::ManualCommand => "manual_command",
            Self::UnsupportedHarness => "unsupported_harness",
            Self::UserScopeUnsupported => "user_scope_unsupported",
            Self::UserEdited => "user_edited",
            Self::InvalidJson => "invalid_json",
            Self::InvalidToml => "invalid_toml",
            Self::NotAnObject => "not_an_object",
            Self::ManagedBlockMalformed => "managed_block_malformed",
            Self::SymlinkedPath => "symlinked_path",
            Self::ExistingSetup => "existing_setup",
            Self::FallowTooOld => "fallow_too_old",
            Self::ConfigNotEditable => "config_not_editable",
        }
    }
}

/// What happened to one path during install or uninstall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentStepStatus {
    /// File or block created or updated (or would be, under `--dry-run`).
    Written,
    /// Managed content removed (or would be, under `--dry-run`).
    Removed,
    /// Already in the desired state.
    Unchanged,
    /// Nothing to do for this harness or scope; `reason` says why.
    Skipped,
    /// Existing content is not fallow-managed; left untouched without `--force`.
    Refused,
    /// I/O or parse error; `detail` carries the message.
    Failed,
}

/// Whether a path is normally committed with the project or stays with the
/// person who ran the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentStepScope {
    /// Committed with the project.
    Shared,
    /// Local to the person who ran the command.
    Local,
}

/// One row of the install or uninstall report.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AgentStepReport {
    /// `null` for harness-neutral files such as `AGENTS.md` or `.agents/skills/`.
    pub harness: Option<AgentHarness>,
    /// The piece of the setup.
    pub step: AgentStep,
    /// What happened to the path.
    pub status: AgentStepStatus,
    /// Whether the path is shared with the project.
    pub scope: AgentStepScope,
    /// The path, relative to the project root, or `~/...` below the home directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Why the step was skipped or refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentStepReason>,
    /// More information for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A command to run after the setup. Unlike the read-only `next_steps[]` of
/// the analysis commands, it can change harness config.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AgentNextAction {
    /// A stable id of the action.
    pub id: &'static str,
    /// The command to run.
    pub command: String,
    /// Why the command helps.
    pub reason: String,
    /// Whether the command changes files.
    pub mutating: bool,
}

/// Why a harness was selected.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AgentDetection {
    /// The detected harness.
    pub harness: AgentHarness,
    /// The paths and environment variables that show the harness.
    pub evidence: Vec<String>,
}

/// The report of `fallow setup agent install` and `fallow setup agent uninstall`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow setup agent install|uninstall --format json")
)]
pub struct AgentSetupOutput {
    /// Version of the agent report. The report header replaces it.
    pub schema_version: u32,
    /// Fallow CLI version that produced this output.
    pub fallow_version: &'static str,
    /// The project root.
    pub root: String,
    /// Whether the command installs or removes.
    pub mode: SetupMode,
    /// Whether the command only previews the changes.
    pub dry_run: bool,
    /// The harnesses that the command selected.
    pub harnesses: Vec<AgentHarness>,
    /// Whether the harness list came from detection instead of `--harness`.
    pub detected: bool,
    /// The evidence for each detected harness.
    pub evidence: Vec<AgentDetection>,
    /// The result for each path.
    pub steps: Vec<AgentStepReport>,
    /// The commands to run next.
    pub next_actions: Vec<AgentNextAction>,
}

/// The state of one surface that fallow manages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentSurfaceState {
    /// Installed and current.
    Installed,
    /// Installed by an older fallow or missing a required runtime launcher; rerun `setup agent install` or install the missing launcher.
    Stale,
    /// A managed skill with local edits. Replacement requires `--force`.
    Edited,
    /// Not present.
    Absent,
    /// Present but not written by fallow.
    Foreign,
}

/// One row of the status report.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AgentSurfaceStatus {
    /// The harness that reads the surface. Absent for a harness-neutral file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<AgentHarness>,
    /// The piece of the setup.
    pub step: AgentStep,
    /// The state of the surface.
    pub state: AgentSurfaceState,
    /// The path, relative to the project root, or `~/...` below the home directory.
    pub path: String,
    /// More information for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// A gate of `fallow audit` that protects the checks of the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentGuardrailGate {
    /// A change that adds a finding to a baseline fails.
    BaselineGrowth,
    /// A change that weakens a check fails.
    GuardrailWeakening,
}

/// Whether the project config turns a gate on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentGateState {
    /// The gate is on.
    On,
    /// The gate is off.
    Off,
    /// The config does not load, or it is code that status does not run.
    Unknown,
}

/// One guardrail gate of the status report.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AgentGateStatus {
    /// The gate.
    pub gate: AgentGuardrailGate,
    /// Whether the project config turns the gate on.
    pub state: AgentGateState,
    /// The config key of the gate.
    pub config_key: String,
    /// The weakening kinds that fail the run, or why the state is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The report of `fallow setup agent status`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow setup agent status --format json")
)]
pub struct AgentStatusOutput {
    /// Version of the agent report. The report header replaces it.
    pub schema_version: u32,
    /// Fallow CLI version that produced this output.
    pub fallow_version: &'static str,
    /// The project root.
    pub root: String,
    /// The evidence for each detected harness.
    pub evidence: Vec<AgentDetection>,
    /// The state of each surface.
    pub surfaces: Vec<AgentSurfaceStatus>,
    /// The guardrail gates that the project config sets.
    pub gates: Vec<AgentGateStatus>,
    /// The commands to run next.
    pub next_actions: Vec<AgentNextAction>,
}
