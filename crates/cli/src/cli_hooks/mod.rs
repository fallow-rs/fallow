use crate::setup_hooks::{
    AgentsBlockReport, AgentsOutcome, GateReport, Mode, ScriptOutcome, SettingsOutcome,
    SetupHooksFlags, describe_agents, describe_script, describe_settings, display_rel,
};
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_output::{
    HookActionEntry, HookActionKind, HookActionOutcome, HookActionSurface, HooksActionOutput,
    HooksTarget,
};

use crate::error::emit_input_error_with_style;
use crate::init::{self, GitHookOutcome, GitHookReport};
use crate::json_style::JsonStyle;
use crate::setup_hooks;

mod hook_runtime;

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum HooksTargetArg {
    /// Git pre-commit hook under `.git/hooks/` or `.husky/`.
    Git,
    /// Commit gate for Claude Code, Codex, and Grok Build (formerly Cursor).
    Agent,
}

#[derive(clap::Subcommand, Clone, Copy)]
pub enum GateCli {
    /// Internal JSON bridge used by generated commit gates.
    #[command(hide = true)]
    GateRuntime {
        #[arg(value_enum)]
        operation: hook_runtime::Operation,
    },
}

pub fn run_gate(command: GateCli) -> ExitCode {
    let GateCli::GateRuntime { operation } = command;
    hook_runtime::run(operation)
}

#[derive(clap::Subcommand)]
pub enum HooksCli {
    /// Show installed hook status for Git, Claude Code, Codex, and Grok Build (formerly Cursor).
    Status,

    /// Install a fallow-managed hook.
    Install {
        /// Hook target to install.
        #[arg(long, value_enum, help_heading = "Scope")]
        target: HooksTargetArg,

        /// With `--target agent`, install hooks only for the named coding agent.
        #[arg(long, value_enum, help_heading = "Scope")]
        agent: Option<setup_hooks::HookAgentArg>,

        /// Print planned changes without writing files.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,

        /// Overwrite an existing managed or user-edited hook.
        #[arg(long, help_heading = "Run")]
        force: bool,

        /// With `--target agent`, write hooks under `$HOME` instead of the project root.
        #[arg(long, help_heading = "Scope")]
        user: bool,

        /// With `--target agent`, append `.claude/` to the project's `.gitignore` for Claude Code hooks.
        #[arg(long, help_heading = "Scope")]
        gitignore_claude: bool,

        /// With `--target agent`, enable strict mode in the commit gate script so it blocks `git commit` and `git push` if the audit cannot run. Reinstalling without this flag keeps the script's current setting.
        #[arg(long, help_heading = "Gates", conflicts_with = "no_strict")]
        strict: bool,

        /// With `--target agent`, disable strict mode in the commit gate script.
        #[arg(long, help_heading = "Gates")]
        no_strict: bool,

        /// With `--target agent` (project scope), restrict the commit gate script to the project's own fallow install (`node_modules/.bin/fallow` or Yarn PnP) and block if it is missing instead of falling back to `PATH`. Reinstalling without this flag keeps the script's current setting.
        #[arg(long, help_heading = "Gates", conflicts_with = "no_local_only")]
        local_only: bool,

        /// With `--target agent`, allow the commit gate script to fall back to `fallow` on `PATH`.
        #[arg(long, help_heading = "Gates")]
        no_local_only: bool,

        /// With `--target git`, run `fallow config baselines prune` before the audit and stage any updated baseline files. A failed prune never blocks the commit, though pruning runs a full-project analysis on each commit.
        ///
        /// Skipped if the working tree has unstaged or untracked changes, or for partial commits with explicit paths.
        #[arg(long, help_heading = "Scope")]
        prune_baselines: bool,
    },

    /// Remove a fallow-managed hook.
    Uninstall {
        /// Hook target to remove.
        #[arg(long, value_enum)]
        target: HooksTargetArg,

        /// With `--target agent`, remove hooks only for the named coding agent.
        #[arg(long, value_enum)]
        agent: Option<setup_hooks::HookAgentArg>,

        /// Print what would be removed without deleting files.
        #[arg(long)]
        dry_run: bool,

        /// Remove user-edited hook scripts and Git hooks instead of keeping them.
        #[arg(long)]
        force: bool,

        /// With `--target agent`, remove hooks from `$HOME` instead of the project root.
        #[arg(long)]
        user: bool,
    },
}

pub fn run_hooks_command(
    root: &Path,
    subcommand: HooksCli,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    match subcommand {
        HooksCli::Status => setup_hooks::run_hooks_status(root, output, json_style),
        install @ HooksCli::Install { .. } => run_hooks_install(root, &install, output, json_style),
        uninstall @ HooksCli::Uninstall { .. } => {
            run_hooks_uninstall(root, &uninstall, output, json_style)
        }
    }
}

fn ensure_hooks_output_format(
    verb: &str,
    output: OutputFormat,
    json_style: JsonStyle,
) -> Result<(), ExitCode> {
    if matches!(output, OutputFormat::Human | OutputFormat::Json) {
        return Ok(());
    }
    Err(emit_input_error_with_style(
        &format!("setup hooks {verb} supports human and json"),
        output,
        json_style,
    ))
}

fn emit_hooks_json(envelope: &HooksActionOutput, json_style: JsonStyle) -> ExitCode {
    let kind = match envelope.mode {
        Mode::Install => "hooks-install",
        Mode::Uninstall => "hooks-uninstall",
    };
    crate::report::emit_kind_json(envelope, kind, json_style, crate::exit_codes::EXIT_OK)
}

fn git_hook_envelope(mode: Mode, dry_run: bool, report: &GitHookReport) -> HooksActionOutput {
    let outcome_name = match report.outcome {
        GitHookOutcome::Created => HookActionOutcome::Created,
        GitHookOutcome::Updated => HookActionOutcome::Updated,
        GitHookOutcome::Unchanged => HookActionOutcome::Unchanged,
        GitHookOutcome::Removed => HookActionOutcome::Removed,
        GitHookOutcome::NotPresent => HookActionOutcome::NotPresent,
        GitHookOutcome::Manual => HookActionOutcome::Manual,
    };
    let detail = match (report.outcome, dry_run) {
        (GitHookOutcome::Created, true) => Some("would create".to_owned()),
        (GitHookOutcome::Created, false) => Some("created".to_owned()),
        (GitHookOutcome::Updated, true) => Some("would overwrite".to_owned()),
        (GitHookOutcome::Updated, false) => Some("updated".to_owned()),
        (GitHookOutcome::Unchanged, _) => Some("unchanged (already installed)".to_owned()),
        (GitHookOutcome::Removed, true) => Some("would remove".to_owned()),
        (GitHookOutcome::Removed, false) => Some("removed".to_owned()),
        (GitHookOutcome::NotPresent, _) => Some("not present".to_owned()),
        (GitHookOutcome::Manual, _) => Some("manual configuration required".to_owned()),
    };
    HooksActionOutput {
        mode,
        target: HooksTarget::Git,
        dry_run,
        manager: Some(report.manager),
        path: report.path.clone(),
        outcome: Some(report.outcome),
        hint: report.hint.clone(),
        entries: vec![HookActionEntry {
            surface: HookActionSurface::Git,
            kind: HookActionKind::Hook,
            path: report.path.clone(),
            outcome: outcome_name,
            detail,
        }],
    }
}

fn push_gate_entries(
    entries: &mut Vec<HookActionEntry>,
    surface: HookActionSurface,
    root: &Path,
    gate: &GateReport,
    dry_run: bool,
    mode: Mode,
) {
    let settings_outcome = match gate.settings_outcome {
        SettingsOutcome::Created => HookActionOutcome::Created,
        SettingsOutcome::Updated { .. } => HookActionOutcome::Updated,
        SettingsOutcome::Unchanged { .. } => HookActionOutcome::Unchanged,
        SettingsOutcome::NotPresent => HookActionOutcome::NotPresent,
    };
    entries.push(HookActionEntry {
        surface,
        kind: HookActionKind::Settings,
        path: Some(display_rel(root, &gate.settings_path)),
        outcome: settings_outcome,
        detail: Some(describe_settings(&gate.settings_outcome, dry_run)),
    });
    let script_outcome = match gate.script_outcome {
        ScriptOutcome::Created => HookActionOutcome::Created,
        ScriptOutcome::Updated => HookActionOutcome::Updated,
        ScriptOutcome::Unchanged => HookActionOutcome::Unchanged,
        ScriptOutcome::Removed => HookActionOutcome::Removed,
        ScriptOutcome::UserEditedPreserved => HookActionOutcome::UserEditedPreserved,
        ScriptOutcome::NotPresent => HookActionOutcome::NotPresent,
    };
    entries.push(HookActionEntry {
        surface,
        kind: HookActionKind::Script,
        path: Some(display_rel(root, &gate.script_path)),
        outcome: script_outcome,
        detail: Some(describe_script(&gate.script_outcome, dry_run, mode)),
    });
}

fn push_agents_block_entry(
    entries: &mut Vec<HookActionEntry>,
    surface: HookActionSurface,
    root: &Path,
    block: &AgentsBlockReport,
    dry_run: bool,
    mode: Mode,
) {
    let outcome = match block.outcome {
        AgentsOutcome::Inserted => HookActionOutcome::Inserted,
        AgentsOutcome::Replaced => HookActionOutcome::Replaced,
        AgentsOutcome::Unchanged => HookActionOutcome::Unchanged,
        AgentsOutcome::Removed => HookActionOutcome::Removed,
        AgentsOutcome::MalformedPreserved => HookActionOutcome::MalformedPreserved,
        AgentsOutcome::NotPresent => HookActionOutcome::NotPresent,
    };
    entries.push(HookActionEntry {
        surface,
        kind: HookActionKind::AgentsBlock,
        path: Some(display_rel(root, &block.path)),
        outcome,
        detail: Some(describe_agents(&block.outcome, dry_run, mode)),
    });
}

fn agent_hooks_envelope(
    root: &Path,
    mode: Mode,
    dry_run: bool,
    report: &setup_hooks::Report,
) -> HooksActionOutput {
    let mut entries = Vec::new();
    if let Some(claude) = &report.claude {
        push_gate_entries(
            &mut entries,
            HookActionSurface::Claude,
            root,
            claude,
            dry_run,
            mode,
        );
    }
    if let Some(grok) = &report.grok {
        push_gate_entries(
            &mut entries,
            HookActionSurface::Grok,
            root,
            grok,
            dry_run,
            mode,
        );
    }
    if let Some(codex) = &report.codex {
        push_gate_entries(
            &mut entries,
            HookActionSurface::Codex,
            root,
            &codex.gate,
            dry_run,
            mode,
        );
        if let Some(block) = &codex.agents_block {
            push_agents_block_entry(
                &mut entries,
                HookActionSurface::Codex,
                root,
                block,
                dry_run,
                mode,
            );
        }
    }
    if let Some(block) = &report.agents_block {
        push_agents_block_entry(
            &mut entries,
            HookActionSurface::Agents,
            root,
            block,
            dry_run,
            mode,
        );
    }
    if let Some(added) = report.gitignore_claude_added {
        let (outcome, detail) = match (added, dry_run) {
            (true, false) => (HookActionOutcome::Updated, ".claude/ added"),
            (true, true) => (HookActionOutcome::Updated, "would add .claude/"),
            (false, _) => (
                HookActionOutcome::Unchanged,
                "unchanged (.claude/ already listed)",
            ),
        };
        entries.push(HookActionEntry {
            surface: HookActionSurface::Claude,
            kind: HookActionKind::Gitignore,
            path: Some(".gitignore".to_owned()),
            outcome,
            detail: Some(detail.to_owned()),
        });
    }
    HooksActionOutput {
        mode,
        target: HooksTarget::Agent,
        dry_run,
        manager: None,
        path: None,
        outcome: None,
        hint: None,
        entries,
    }
}

fn run_agent_hooks(
    opts: &setup_hooks::SetupHooksOptions<'_>,
    mode: Mode,
    command_label: &str,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    let report = match setup_hooks::execute_agent_hooks(opts, mode) {
        Ok(Some(report)) => report,
        Ok(None) => {
            return emit_input_error_with_style(
                "No agent hooks found. Pass --agent claude, --agent codex, or --agent grok.",
                output,
                json_style,
            );
        }
        Err(msg) => return emit_input_error_with_style(&msg, output, json_style),
    };
    if matches!(output, OutputFormat::Json) {
        let dry_run = opts.flags.contains(SetupHooksFlags::DRY_RUN);
        let envelope = agent_hooks_envelope(opts.root, mode, dry_run, &report);
        return emit_hooks_json(&envelope, json_style);
    }
    setup_hooks::print_summary(&report, opts, mode, command_label);
    ExitCode::SUCCESS
}

/// Handle `fallow setup hooks install` for both the git and agent targets.
fn run_hooks_install(
    root: &Path,
    install: &HooksCli,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if let Err(code) = ensure_hooks_output_format("install", output, json_style) {
        return code;
    }
    let HooksCli::Install {
        target,
        agent,
        dry_run,
        force,
        user,
        gitignore_claude,
        strict,
        no_strict,
        local_only,
        no_local_only,
        prune_baselines,
    } = *install
    else {
        unreachable!("setup hooks install handler only handles install commands");
    };

    match target {
        HooksTargetArg::Git => {
            if agent.is_some()
                || user
                || gitignore_claude
                || strict
                || no_strict
                || local_only
                || no_local_only
            {
                return emit_input_error_with_style(
                    "--agent, --user, --gitignore-claude, --strict, --no-strict, --local-only, and --no-local-only are only valid with `fallow setup hooks install --target agent`",
                    output,
                    json_style,
                );
            }
            let opts = init::GitHooksInstallOptions {
                root,
                dry_run,
                force,
                prune_baselines,
            };
            match init::execute_git_hooks_install(&opts) {
                Ok(report) if matches!(output, OutputFormat::Json) => {
                    let envelope = git_hook_envelope(Mode::Install, dry_run, &report);
                    emit_hooks_json(&envelope, json_style)
                }
                Ok(report) => {
                    init::print_git_hooks_install_summary(&report, &opts);
                    ExitCode::SUCCESS
                }
                Err(msg) => emit_input_error_with_style(&msg, output, json_style),
            }
        }
        HooksTargetArg::Agent => {
            if prune_baselines {
                return emit_input_error_with_style(
                    "--prune-baselines is only valid with `fallow setup hooks install --target git`",
                    output,
                    json_style,
                );
            }
            if user && (local_only || no_local_only) {
                return emit_input_error_with_style(
                    "--local-only and --no-local-only only apply to project-scope gates; remove --user",
                    output,
                    json_style,
                );
            }
            let opts = setup_hooks::SetupHooksOptions {
                root,
                agent,
                flags: fallow_types::flag_set!(SetupHooksFlags {
                    DRY_RUN: dry_run,
                    FORCE: force,
                    USER: user,
                    GITIGNORE_CLAUDE: gitignore_claude,
                }),
                home: None,
                strict: setup_hooks::strict_choice(strict, no_strict),
                local_only: setup_hooks::local_only_choice(local_only, no_local_only),
            };
            run_agent_hooks(
                &opts,
                Mode::Install,
                "fallow setup hooks install --target agent",
                output,
                json_style,
            )
        }
    }
}

/// Handle `fallow setup hooks uninstall` for both the git and agent targets.
fn run_hooks_uninstall(
    root: &Path,
    uninstall: &HooksCli,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if let Err(code) = ensure_hooks_output_format("uninstall", output, json_style) {
        return code;
    }
    let HooksCli::Uninstall {
        target,
        agent,
        dry_run,
        force,
        user,
    } = *uninstall
    else {
        unreachable!("setup hooks uninstall handler only handles uninstall commands");
    };

    match target {
        HooksTargetArg::Git => {
            if agent.is_some() || user {
                return emit_input_error_with_style(
                    "--agent and --user are only valid with `fallow setup hooks uninstall --target agent`",
                    output,
                    json_style,
                );
            }
            let opts = init::GitHooksUninstallOptions {
                root,
                dry_run,
                force,
            };
            match init::execute_git_hooks_uninstall(&opts) {
                Ok(report) if matches!(output, OutputFormat::Json) => {
                    let envelope = git_hook_envelope(Mode::Uninstall, dry_run, &report);
                    emit_hooks_json(&envelope, json_style)
                }
                Ok(report) => {
                    init::print_git_hooks_uninstall_summary(&report, &opts);
                    ExitCode::SUCCESS
                }
                Err(msg) => emit_input_error_with_style(&msg, output, json_style),
            }
        }
        HooksTargetArg::Agent => {
            let opts = setup_hooks::SetupHooksOptions {
                root,
                agent,
                flags: fallow_types::flag_set!(SetupHooksFlags {
                    DRY_RUN: dry_run,
                    FORCE: force,
                    USER: user,
                    UNINSTALL: true,
                }),
                home: None,
                strict: None,
                local_only: None,
            };
            run_agent_hooks(
                &opts,
                Mode::Uninstall,
                "fallow setup hooks uninstall --target agent",
                output,
                json_style,
            )
        }
    }
}
