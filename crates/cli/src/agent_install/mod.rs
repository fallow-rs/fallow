//! `fallow setup agent`: one-shot onboarding of coding-agent harnesses.
//!
//! `fallow setup agent install` composes the pieces that previously lived behind
//! separate entry points (`init --agents`, `setup hooks install --target agent`,
//! the README's MCP snippet, and the skills shipped under
//! `node_modules/fallow/skills/`) into one idempotent pass per detected
//! harness. Every file or block it writes carries a versioned
//! `fallow:agent-install` marker so `status` can report it and `uninstall`
//! can remove exactly that content and nothing else.

mod guide;
mod hooks;
pub mod hosts;
mod mcp;
mod skill;
mod status;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::Serialize;

pub use crate::setup_hooks::Mode;

pub use mcp::git_tracks_any;
pub use status::run_agent_status;

/// Marker grammar version. Bump when the marker format changes so `status`
/// can tell an older install apart from a corrupt one.
pub const MARKER_VERSION: &str = "v1";
/// Common prefix of every marker this command writes.
pub const MARKER_PREFIX: &str = "fallow:agent-install";
/// JSON envelope version of `setup agent install|status|uninstall`.
pub const SCHEMA_VERSION: u32 = 3;

/// A coding-agent harness fallow knows how to wire up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Harness {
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

impl Harness {
    pub const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Grok,
        Self::Opencode,
        Self::Gemini,
        Self::Copilot,
    ];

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

/// `--harness` argument: explicit harnesses or automatic detection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum HarnessArg {
    /// Select every harness with evidence in the project, home directory, or environment.
    Auto,
    /// Claude Code.
    Claude,
    /// OpenAI Codex CLI.
    Codex,
    /// Grok Build.
    Grok,
    /// OpenCode.
    Opencode,
    /// Gemini CLI.
    Gemini,
    /// GitHub Copilot.
    Copilot,
}

/// One installable piece. `--without` skips it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// `AGENTS.md` scaffold or checks block, plus the `CLAUDE.md` import for Claude Code.
    Guide,
    /// The fallow skills under `.claude/skills/`, `.agents/skills/`, or project `.grok/skills/`.
    Skill,
    /// MCP server registration for the harness.
    Mcp,
    /// The commit and push gate (`fallow setup hooks install --target agent`).
    Hooks,
}

impl Step {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Guide => "guide",
            Self::Skill => "skill",
            Self::Mcp => "mcp",
            Self::Hooks => "hooks",
        }
    }
}

/// Why a step was skipped or refused. The set is part of the JSON contract
/// (`docs/backwards-compatibility.md`); add a variant there when adding one
/// here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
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
}

impl Reason {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by the documentation drift test")
    )]
    pub const ALL: [Self; 16] = [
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
    ];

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
        }
    }
}

/// What happened to one path during install or uninstall.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Shared,
    Local,
}

/// One row of the install, uninstall, or status report.
#[derive(Clone, Debug, Serialize)]
pub struct StepReport {
    /// `None` for harness-neutral files such as `AGENTS.md` or `.agents/skills/`.
    pub harness: Option<Harness>,
    pub step: Step,
    pub status: StepStatus,
    pub scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl StepReport {
    pub fn new(harness: Option<Harness>, step: Step, status: StepStatus, scope: Scope) -> Self {
        Self {
            harness,
            step,
            status,
            scope,
            path: None,
            reason: None,
            detail: None,
        }
    }

    pub fn path(mut self, ctx: &Ctx, path: &Path) -> Self {
        self.path = Some(display_path(&ctx.root, ctx.home.as_deref(), path));
        self
    }

    pub fn reason(mut self, reason: Reason) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Turn the row into a skip because its path goes through the symlink
    /// `link`, which resolves outside the project root. The row keeps its own
    /// path, and `detail` names the link.
    pub fn symlinked(mut self, ctx: &Ctx, link: &Path) -> Self {
        self.status = StepStatus::Skipped;
        self.reason = Some(Reason::SymlinkedPath);
        self.detail = Some(format!(
            "{} {}; {}",
            display_path(&ctx.root, ctx.home.as_deref(), link),
            crate::setup_hooks::symlink_guard::OUTSIDE_LINK,
            crate::setup_hooks::symlink_guard::OUTSIDE_LINK_REMEDY
        ));
        self
    }

    pub fn failed(
        harness: Option<Harness>,
        step: Step,
        scope: Scope,
        message: impl Into<String>,
    ) -> Self {
        Self::new(harness, step, StepStatus::Failed, scope).detail(message)
    }
}

/// A follow-up the user or agent may run after the install. Unlike the
/// read-only `next_steps[]` of analysis commands, these can mutate harness
/// config, which `mutating` states per entry.
#[derive(Clone, Debug, Serialize)]
pub struct NextAction {
    pub id: &'static str,
    pub command: String,
    pub reason: String,
    pub mutating: bool,
}

/// Whether `setup agent install` wrote the file and replaces it on the next
/// run. A file with local edits is not in this set, because install keeps it.
pub fn is_managed_file(root: &Path, path: &Path, text: &str) -> bool {
    let guide = path.parent() == Some(root) && guide::authored_unmodified(text);
    guide
        || crate::setup_hooks::is_generated_gate_script(text)
        || skill::is_managed_path(root, path)
}

/// Render a path relative to the project root, as `~/...` under the home
/// directory, and absolute only when it is under neither.
pub fn display_path(root: &Path, home: Option<&Path>, path: &Path) -> String {
    let root_rel = path.strip_prefix(root).ok();
    let home_rel = home.and_then(|home| path.strip_prefix(home).ok());
    let root_len = root.as_os_str().len();
    let home_len = home.map_or(0, |home| home.as_os_str().len());
    match (root_rel, home_rel) {
        (Some(rel), Some(_)) if root_len >= home_len => slashes(rel),
        (Some(rel), None) => slashes(rel),
        (_, Some(rel)) => format!("~/{}", slashes(rel)),
        (None, None) => slashes(path),
    }
}

fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fallow_types::flag_set! {
    /// Flags for [`AgentInstallOptions`].
    pub(crate) struct AgentInstallFlags {
        /// True when `--root` was passed explicitly; otherwise the git toplevel wins.
        ROOT_EXPLICIT,
        USER,
        DRY_RUN,
        FORCE,
        APPROVE,
        GITIGNORE_CLAUDE,
    }
}

/// Options for `fallow setup agent install`.
pub struct AgentInstallOptions<'a> {
    pub root: &'a Path,
    /// Flags for this request.
    pub(crate) flags: AgentInstallFlags,
    pub harnesses: &'a [HarnessArg],
    pub without: &'a [Step],
    /// See [`crate::setup_hooks::SetupHooksOptions::strict`].
    pub strict: Option<bool>,
}

fallow_types::flag_set! {
    /// Flags for [`AgentUninstallOptions`].
    pub(crate) struct AgentUninstallFlags {
        ROOT_EXPLICIT,
        USER,
        DRY_RUN,
        FORCE,
    }
}

/// Options for `fallow setup agent uninstall`.
pub struct AgentUninstallOptions<'a> {
    pub root: &'a Path,
    /// Flags for this request.
    pub(crate) flags: AgentUninstallFlags,
    pub harnesses: &'a [HarnessArg],
}

fallow_types::flag_set! {
    /// Flags for [`Ctx`].
    pub(crate) struct CtxFlags {
        USER,
        DRY_RUN,
        FORCE,
        APPROVE,
        GITIGNORE_CLAUDE,
    }
}

/// Shared execution context for every step.
pub struct Ctx {
    pub root: PathBuf,
    pub home: Option<PathBuf>,
    pub(crate) flags: CtxFlags,
    pub strict: Option<bool>,
    pub mode: Mode,
}

impl Ctx {
    /// Base directory for a harness-owned file: `$HOME` under `--user`,
    /// otherwise the project root.
    pub fn scope_base(&self) -> Result<&Path, String> {
        if self.flags.contains(CtxFlags::USER) {
            self.home.as_deref().ok_or_else(|| {
                "Cannot resolve the user home directory; unset --user or set $HOME (or %USERPROFILE% on Windows).".to_string()
            })
        } else {
            Ok(&self.root)
        }
    }

    /// In project scope, the first symlink on the way from the root to one
    /// of `paths` that resolves outside the root. Always `None` under
    /// `--user`, because dotfile managers
    /// link the files in the home directory.
    pub fn symlink_on<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
        if self.flags.contains(CtxFlags::USER) {
            return None;
        }
        paths
            .into_iter()
            .find_map(|path| fallow_io::path_guard::outside_link(&self.root, path))
    }

    pub const fn scope(&self) -> Scope {
        if self.flags.contains(CtxFlags::USER) {
            Scope::Local
        } else {
            Scope::Shared
        }
    }
}

#[derive(Serialize)]
struct Report {
    kind: &'static str,
    schema_version: u32,
    fallow_version: &'static str,
    root: String,
    mode: Mode,
    dry_run: bool,
    harnesses: Vec<Harness>,
    /// True when the harness list came from detection rather than `--harness`.
    detected: bool,
    evidence: Vec<hosts::Detection>,
    steps: Vec<StepReport>,
    next_actions: Vec<NextAction>,
}

/// Pick the project root: an explicit `--root` is used as given; otherwise
/// the git toplevel of the resolved root, so running from a monorepo package
/// directory still writes `.mcp.json` and `AGENTS.md` where the harnesses
/// read them.
pub fn resolve_root(root: &Path, root_explicit: bool) -> PathBuf {
    let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if root_explicit {
        return canonical;
    }
    // The git top level must contain the directory itself. Any other answer
    // names a path that git did not mean, so the directory stays the root.
    crate::base_worktree::git_toplevel(root)
        .filter(|top| canonical.starts_with(top))
        .unwrap_or(canonical)
}

fn select_harnesses(
    requested: &[HarnessArg],
    root: &Path,
    home: Option<&Path>,
) -> (Vec<Harness>, bool, Vec<hosts::Detection>) {
    let auto = requested.is_empty() || requested.contains(&HarnessArg::Auto);
    let evidence = hosts::detect(root, home);
    if auto {
        let harnesses = evidence.iter().map(|d| d.harness).collect();
        return (harnesses, true, evidence);
    }
    let mut harnesses: Vec<Harness> = Harness::ALL
        .into_iter()
        .filter(|harness| {
            requested.iter().any(|arg| match arg {
                HarnessArg::Claude => *harness == Harness::Claude,
                HarnessArg::Codex => *harness == Harness::Codex,
                HarnessArg::Grok => *harness == Harness::Grok,
                HarnessArg::Opencode => *harness == Harness::Opencode,
                HarnessArg::Gemini => *harness == Harness::Gemini,
                HarnessArg::Copilot => *harness == Harness::Copilot,
                HarnessArg::Auto => false,
            })
        })
        .collect();
    harnesses.dedup();
    (harnesses, false, evidence)
}

/// True when the skill step for `harness` ran and every target covering it
/// succeeded (`Written` or `Unchanged`). Used to decide whether the MCP entry
/// should set `FALLOW_MCP_SKILLS=off`.
fn skills_ready_for_harness(skill_steps: &[StepReport], harness: Harness) -> bool {
    let want_harness = if skill::uses_neutral_skills_root(harness) {
        None
    } else {
        Some(harness)
    };
    let mut matched = false;
    for step in skill_steps {
        if step.step == Step::Skill && step.harness == want_harness {
            matched = true;
            if !matches!(step.status, StepStatus::Written | StepStatus::Unchanged) {
                return false;
            }
        }
    }
    matched
}

/// Entry point for `fallow setup agent install`.
pub fn run_agent_install(
    opts: &AgentInstallOptions<'_>,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let root = resolve_root(
        opts.root,
        opts.flags.contains(AgentInstallFlags::ROOT_EXPLICIT),
    );
    let home = fallow_process::HostPaths::from_env().home;
    let (harnesses, detected, evidence) = select_harnesses(opts.harnesses, &root, home.as_deref());
    let ctx = Ctx {
        root: root.clone(),
        home,
        flags: fallow_types::flag_set!(CtxFlags {
            USER: opts.flags.contains(AgentInstallFlags::USER),
            DRY_RUN: opts.flags.contains(AgentInstallFlags::DRY_RUN),
            FORCE: opts.flags.contains(AgentInstallFlags::FORCE),
            APPROVE: opts.flags.contains(AgentInstallFlags::APPROVE),
            GITIGNORE_CLAUDE: opts.flags.contains(AgentInstallFlags::GITIGNORE_CLAUDE),
        }),
        strict: opts.strict,
        mode: Mode::Install,
    };
    let skip = |step: Step| opts.without.contains(&step);

    if !skip(Step::Hooks) {
        let blockers = hooks::preflight(&ctx, &harnesses);
        if !blockers.is_empty() {
            let report = preflight_blocker_report(&ctx, harnesses, detected, evidence, blockers);
            return render(&report, output, json_style);
        }
    }

    let mut steps: Vec<StepReport> = Vec::new();
    if !skip(Step::Guide) {
        steps.extend(guide::install(&ctx, &harnesses));
    }
    let skill_steps = if skip(Step::Skill) {
        Vec::new()
    } else {
        let installed = skill::install(&ctx, &harnesses);
        steps.extend(installed.iter().cloned());
        installed
    };
    let mcp_command = if skip(Step::Mcp) {
        None
    } else {
        let command = mcp::resolve_command(&root, ctx.flags.contains(CtxFlags::USER));
        steps.extend(mcp::install_with_skills(
            &ctx,
            &harnesses,
            command.as_ref(),
            |harness| skills_ready_for_harness(&skill_steps, harness),
        ));
        command
    };
    if !skip(Step::Hooks) {
        steps.extend(hooks::install(&ctx, &harnesses));
        if !ctx.flags.contains(CtxFlags::USER)
            && harnesses.contains(&Harness::Codex)
            && mcp::is_nested_repository(&root, ctx.home.as_deref())
        {
            eprintln!("{}", mcp::NESTED_CODEX_GATE_WARNING);
        }
    }

    // `codex mcp add` writes a user-level entry, so the printed command uses
    // the user-level launcher, also in a project-scope install.
    let user_mcp_command = match &mcp_command {
        Some(_) if !ctx.flags.contains(CtxFlags::USER) && harnesses.contains(&Harness::Codex) => {
            mcp::resolve_user_command(&root)
        }
        _ => None,
    };
    let mut next_actions = next_actions(
        &ctx,
        FollowUp { opts, root: &root },
        &harnesses,
        detected,
        McpCommands {
            entry: mcp_command.as_ref(),
            user: if ctx.flags.contains(CtxFlags::USER) {
                mcp_command.as_ref()
            } else {
                user_mcp_command.as_ref()
            },
        },
        &steps,
    );
    if let Some(apply) = apply_dry_run_action(opts, &root, &harnesses, &steps) {
        next_actions.insert(0, apply);
    }
    let report = Report {
        kind: "agent-install",
        schema_version: SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION"),
        root: slashes(&root),
        mode: Mode::Install,
        dry_run: opts.flags.contains(AgentInstallFlags::DRY_RUN),
        harnesses,
        detected,
        evidence,
        steps,
        next_actions,
    };
    render(&report, output, json_style)
}

/// Entry point for `fallow setup agent uninstall`.
pub fn run_agent_uninstall(
    opts: &AgentUninstallOptions<'_>,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let root = resolve_root(
        opts.root,
        opts.flags.contains(AgentUninstallFlags::ROOT_EXPLICIT),
    );
    let home = fallow_process::HostPaths::from_env().home;
    let (harnesses, detected, evidence) = select_harnesses(opts.harnesses, &root, home.as_deref());
    let ctx = Ctx {
        root: root.clone(),
        home,
        flags: fallow_types::flag_set!(CtxFlags {
            USER: opts.flags.contains(AgentUninstallFlags::USER),
            DRY_RUN: opts.flags.contains(AgentUninstallFlags::DRY_RUN),
            FORCE: opts.flags.contains(AgentUninstallFlags::FORCE),
        }),
        strict: None,
        mode: Mode::Uninstall,
    };

    // When `--harness` selects a subset of harnesses in the active scope, keep
    // shared surfaces (`AGENTS.md`, `.agents/skills/`, `.mcp.json`) that a
    // remaining harness in that same scope still relies on. Project uninstall
    // inspects only project markers; `--user` uninstall inspects only `$HOME`.
    let scope_detected = if ctx.flags.contains(CtxFlags::USER) {
        hosts::detect_home_only(ctx.home.as_deref())
    } else {
        hosts::detect_project_only(&root)
    };
    let remaining_in_scope: Vec<Harness> = if detected {
        Vec::new()
    } else {
        scope_detected
            .into_iter()
            .filter(|harness| !harnesses.contains(harness))
            .collect()
    };
    let remaining_neutral: Vec<Harness> = remaining_in_scope
        .iter()
        .copied()
        .filter(|harness| skill::uses_neutral_skills_root(*harness))
        .collect();
    let keep_shared_mcp_for_claude = !ctx.flags.contains(CtxFlags::USER)
        && !harnesses.contains(&Harness::Claude)
        && hosts::has_claude_project_marker(&root);
    let keep_shared_mcp_for_copilot = !ctx.flags.contains(CtxFlags::USER)
        && !harnesses.contains(&Harness::Copilot)
        && hosts::has_copilot_project_marker(&root);

    let blockers = hooks::preflight(&ctx, &harnesses);
    if !blockers.is_empty() {
        let report = preflight_blocker_report(&ctx, harnesses, detected, evidence, blockers);
        return render(&report, output, json_style);
    }

    let mut steps: Vec<StepReport> = Vec::new();
    steps.extend(hooks::uninstall(&ctx, &harnesses));
    steps.extend(mcp::uninstall_with_remaining(
        &ctx,
        &harnesses,
        keep_shared_mcp_for_claude,
        keep_shared_mcp_for_copilot,
    ));
    steps.extend(skill::uninstall_with_remaining(
        &ctx,
        &harnesses,
        &remaining_neutral,
    ));
    steps.extend(guide::uninstall_with_remaining(
        &ctx,
        &harnesses,
        &remaining_in_scope,
    ));

    let report = Report {
        kind: "agent-uninstall",
        schema_version: SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION"),
        root: slashes(&root),
        mode: Mode::Uninstall,
        dry_run: opts.flags.contains(AgentUninstallFlags::DRY_RUN),
        harnesses,
        detected,
        evidence,
        steps,
        next_actions: Vec::new(),
    };
    render(&report, output, json_style)
}

/// After a dry run that plans writes, name the command that applies the plan.
///
/// The command repeats every flag that changes the plan, also the harness set
/// that detection found, so it writes the same steps that the dry run lists.
/// An empty detected set stays implicit, because no flag selects "no harness".
/// A dry run with nothing to write gets no action.
fn apply_dry_run_action(
    opts: &AgentInstallOptions<'_>,
    root: &Path,
    harnesses: &[Harness],
    steps: &[StepReport],
) -> Option<NextAction> {
    if !opts.flags.contains(AgentInstallFlags::DRY_RUN)
        || !steps.iter().any(|step| step.status == StepStatus::Written)
    {
        return None;
    }
    Some(NextAction {
        id: "agent-install-apply",
        command: apply_command(opts, root, harnesses),
        reason: "This was a dry run. The command writes the steps marked \"would write\"."
            .to_string(),
        mutating: true,
    })
}

/// `fallow setup agent install` with the plan-changing flags of `opts`, without
/// `--dry-run`.
fn apply_command(opts: &AgentInstallOptions<'_>, root: &Path, harnesses: &[Harness]) -> String {
    let mut words: Vec<String> = vec![
        "fallow".into(),
        "setup".into(),
        "agent".into(),
        "install".into(),
    ];
    // Repeat a detected set too. Detection reads the session environment and
    // `$HOME`, so a run from another shell can detect a different set and
    // write a different plan.
    for harness in harnesses {
        words.push("--harness".into());
        words.push(harness.as_str().into());
    }
    if opts.flags.contains(AgentInstallFlags::USER) {
        words.push("--user".into());
    }
    for step in opts.without {
        words.push("--without".into());
        words.push(step.as_str().into());
    }
    for (set, flag) in [
        (opts.flags.contains(AgentInstallFlags::FORCE), "--force"),
        (opts.flags.contains(AgentInstallFlags::APPROVE), "--approve"),
        (
            opts.flags.contains(AgentInstallFlags::GITIGNORE_CLAUDE),
            "--gitignore-claude",
        ),
    ] {
        if set {
            words.push(flag.into());
        }
    }
    match opts.strict {
        Some(true) => words.push("--strict".into()),
        Some(false) => words.push("--no-strict".into()),
        None => {}
    }
    let mut command = words.join(" ");
    if opts.flags.contains(AgentInstallFlags::ROOT_EXPLICIT) {
        command.push_str(&root_arg(root));
    }
    command
}

/// The ` --root <path>` suffix that keeps a follow-up command on `root` when
/// it runs from another directory.
pub fn root_arg(root: &Path) -> String {
    format!(
        " --root {}",
        fallow_engine::shell_quote::shell_quote(&root.to_string_lossy())
    )
}

/// The options of an install run that its follow-up commands repeat, so a
/// command that runs from another shell acts on the same project and steps.
#[derive(Clone, Copy)]
struct FollowUp<'a> {
    opts: &'a AgentInstallOptions<'a>,
    root: &'a Path,
}

impl FollowUp<'_> {
    /// `fallow setup agent install --harness claude` with the scope of the run.
    fn claude_install(self, approve: bool) -> String {
        let opts = AgentInstallOptions {
            flags: self
                .opts
                .flags
                .with_value(
                    AgentInstallFlags::APPROVE,
                    approve || self.opts.flags.contains(AgentInstallFlags::APPROVE),
                )
                .with_value(
                    AgentInstallFlags::FORCE,
                    !approve && self.opts.flags.contains(AgentInstallFlags::FORCE),
                )
                .without(AgentInstallFlags::DRY_RUN),
            ..*self.opts
        };
        apply_command(&opts, self.root, &[Harness::Claude])
    }

    /// The ` --root <path>` suffix when the run named its root.
    fn root_arg(self) -> String {
        if self.opts.flags.contains(AgentInstallFlags::ROOT_EXPLICIT) {
            root_arg(self.root)
        } else {
            String::new()
        }
    }
}

/// The MCP launchers of one install: the launcher of the written entries, and
/// the user-level launcher for the printed user-scope commands.
#[derive(Clone, Copy)]
struct McpCommands<'a> {
    entry: Option<&'a mcp::McpCommand>,
    user: Option<&'a mcp::McpCommand>,
}

fn next_actions(
    ctx: &Ctx,
    follow_up: FollowUp<'_>,
    harnesses: &[Harness],
    detected: bool,
    mcp: McpCommands<'_>,
    steps: &[StepReport],
) -> Vec<NextAction> {
    let mut next: Vec<NextAction> = Vec::new();
    if detected && harnesses.is_empty() {
        next.push(NextAction {
            id: "choose-harness",
            command: follow_up.claude_install(false),
            reason: "No harness was detected; pass --harness claude, codex, grok, opencode, gemini, or copilot to wire one explicitly."
                .to_string(),
            mutating: true,
        });
    }
    if mcp.entry.is_some() {
        if let Some(command) = mcp.user
            && harnesses.contains(&Harness::Codex)
            && !ctx.flags.contains(CtxFlags::USER)
        {
            next.push(NextAction {
                id: "codex-mcp-add",
                command: format!("codex mcp add fallow -- {}", command.shell_words()),
                reason: "A project-level .codex/config.toml only applies once Codex trusts the project; the user-level entry works immediately."
                    .to_string(),
                mutating: true,
            });
        }
        if let Some(command) = mcp.user
            && harnesses.contains(&Harness::Claude)
            && ctx.flags.contains(CtxFlags::USER)
        {
            next.push(NextAction {
                id: "claude-mcp-add-user",
                command: format!("claude mcp add --scope user fallow -- {}", command.shell_words()),
                reason: "fallow does not edit ~/.claude.json; register the user-scope server through the Claude CLI."
                    .to_string(),
                mutating: true,
            });
        }
        let approval_skipped = steps.iter().any(|step| {
            step.harness == Some(Harness::Claude)
                && step.step == Step::Mcp
                && step.reason == Some(Reason::ApprovalNotRequested)
        });
        if approval_skipped {
            next.push(NextAction {
                id: "claude-approve-mcp",
                command: follow_up.claude_install(true),
                reason: "Claude Code asks before starting a project-scoped MCP server; --approve records that approval for you in .claude/settings.local.json."
                    .to_string(),
                mutating: true,
            });
        }
    }
    // The guide is a project file, so a user-scope install leaves it alone.
    let guide_ran = steps
        .iter()
        .any(|step| step.step == Step::Guide && step.reason != Some(Reason::UserScopeUnsupported));
    let stale = if guide_ran {
        guide::stale_lines(ctx)
    } else {
        Vec::new()
    };
    if !stale.is_empty() {
        let lines: Vec<String> = stale.iter().map(ToString::to_string).collect();
        next.push(NextAction {
            id: "update-agents-guide",
            command: format!("fallow migrate v4{}", follow_up.root_arg()),
            reason: format!(
                "AGENTS.md has your own text, so agent install did not rewrite it. These lines name commands that v4 removed: {}. The preview shows each replacement.",
                lines.join(", ")
            ),
            mutating: false,
        });
    }
    if !has_config_file(&ctx.root) {
        next.push(NextAction {
            id: "recommend-config",
            command: format!("fallow setup recommend --format json{}", follow_up.root_arg()),
            reason: "No fallow config was found; recommend proposes one from the detected stack without writing anything."
                .to_string(),
            mutating: false,
        });
    }
    next
}

fn has_config_file(root: &Path) -> bool {
    [
        ".fallowrc.json",
        ".fallowrc.jsonc",
        "fallow.toml",
        ".fallow.toml",
    ]
    .iter()
    .any(|name| root.join(name).is_file())
}

fn preflight_blocker_report(
    ctx: &Ctx,
    harnesses: Vec<Harness>,
    detected: bool,
    evidence: Vec<hosts::Detection>,
    steps: Vec<StepReport>,
) -> Report {
    Report {
        kind: match ctx.mode {
            Mode::Install => "agent-install",
            Mode::Uninstall => "agent-uninstall",
        },
        schema_version: SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION"),
        root: slashes(&ctx.root),
        mode: ctx.mode,
        dry_run: ctx.flags.contains(CtxFlags::DRY_RUN),
        harnesses,
        detected,
        evidence,
        steps,
        next_actions: Vec::new(),
    }
}

fn render(
    report: &Report,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let blocked = report
        .steps
        .iter()
        .any(|step| matches!(step.status, StepStatus::Refused | StepStatus::Failed));
    let code = if blocked {
        crate::exit_codes::EXIT_INVALID_INPUT
    } else {
        crate::exit_codes::EXIT_OK
    };
    match output {
        fallow_config::OutputFormat::Json => match serde_json::to_value(report) {
            Ok(value) => {
                crate::report::emit_report_json_with_exit(value, "agent report", json_style, code)
            }
            Err(error) => crate::error::emit_input_error_with_style(
                &format!("failed to serialize agent report: {error}"),
                output,
                json_style,
            ),
        },
        fallow_config::OutputFormat::Human => {
            print_human(report);
            ExitCode::from(code)
        }
        _ => crate::error::emit_input_error("agent commands support human and json output", output),
    }
}

fn print_human(report: &Report) {
    eprint!("{}", render_human(report));
}

/// Expand the first Grok Build label once per human report.
fn human_harness_names() -> impl FnMut(Harness) -> &'static str {
    let mut seen_grok = false;
    move |harness| {
        if harness == Harness::Grok && !seen_grok {
            seen_grok = true;
            "grok (Grok Build, formerly Cursor)"
        } else {
            harness.as_str()
        }
    }
}

fn render_human(report: &Report) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let suffix = if report.dry_run { " (dry run)" } else { "" };
    let _ = writeln!(out, "fallow setup agent {}{suffix}", report.mode.as_str());
    let _ = writeln!(out, "  root: {}", report.root);
    let names: Vec<&str> = report
        .harnesses
        .iter()
        .copied()
        .map(human_harness_names())
        .collect();
    let origin = if report.detected {
        "detected"
    } else {
        "from --harness"
    };
    if names.is_empty() {
        let _ = writeln!(
            out,
            "  harnesses: none {origin}; harness-neutral files only"
        );
    } else {
        let _ = writeln!(out, "  harnesses: {} ({origin})", names.join(", "));
    }

    let shared_header = if report.mode == Mode::Install {
        "Shared with your team (commit these):"
    } else {
        "Shared with your team:"
    };
    for (header, scope) in [
        (shared_header, Scope::Shared),
        ("Local to you:", Scope::Local),
    ] {
        let rows: Vec<&StepReport> = report
            .steps
            .iter()
            .filter(|step| step.scope == scope)
            .collect();
        if rows.is_empty() {
            continue;
        }
        out.push('\n');
        let _ = writeln!(out, "{header}");
        for step in rows {
            out.push_str(&render_step(step, report.dry_run));
        }
    }

    let refused = report
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Refused)
        .count();
    let failed = report
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Failed)
        .count();
    if refused + failed > 0 {
        out.push('\n');
        let mut parts: Vec<String> = Vec::new();
        if refused > 0 {
            parts.push(format!(
                "{refused} step{} refused (existing content is not fallow-managed; pass --force to replace it)",
                if refused == 1 { "" } else { "s" }
            ));
        }
        if failed > 0 {
            parts.push(format!(
                "{failed} step{} failed",
                if failed == 1 { "" } else { "s" }
            ));
        }
        let _ = writeln!(
            out,
            "{}; every other step still ran. Exit code 2.",
            parts.join(", ")
        );
    } else if report.mode == Mode::Uninstall
        && report
            .steps
            .iter()
            .all(|step| matches!(step.status, StepStatus::Unchanged | StepStatus::Skipped))
    {
        out.push('\n');
        let _ = writeln!(out, "Nothing to remove.");
    }

    if !report.next_actions.is_empty() {
        out.push('\n');
        let _ = writeln!(out, "Next:");
        for next in &report.next_actions {
            let _ = writeln!(out, "  {}", next.command);
            let _ = writeln!(out, "    {}", next.reason);
        }
    }
    out
}

fn render_step(step: &StepReport, dry_run: bool) -> String {
    let status = match (step.status, dry_run) {
        (StepStatus::Written, true) => "would write",
        (StepStatus::Written, false) => "written",
        (StepStatus::Removed, true) => "would remove",
        (StepStatus::Removed, false) => "removed",
        (StepStatus::Unchanged, _) => "unchanged",
        (StepStatus::Skipped, _) => "skipped",
        (StepStatus::Refused, _) => "refused",
        (StepStatus::Failed, _) => "failed",
    };
    let label = match step.harness {
        Some(harness) => format!("{} ({})", step.step.as_str(), harness.as_str()),
        None => step.step.as_str().to_string(),
    };
    let path = step.path.as_deref().unwrap_or("-");
    let mut note = String::new();
    if let Some(reason) = step.reason {
        note.push_str(reason.as_str());
    }
    if let Some(detail) = &step.detail {
        if !note.is_empty() {
            note.push_str(": ");
        }
        note.push_str(detail);
    }
    if note.is_empty() {
        format!("  {path:<40}  {status:<13}  {label}\n")
    } else {
        format!("  {path:<40}  {status:<13}  {label:<16}  {note}\n")
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod symlink_tests;
