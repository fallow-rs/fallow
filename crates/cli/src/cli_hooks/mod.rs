use crate::setup_hooks::{
    AgentsBlockReport, AgentsOutcome, GateReport, Mode, ScriptOutcome, SettingsOutcome,
    SetupHooksFlags, describe_agents, describe_script, describe_settings, display_rel,
};
use std::path::Path;
use std::process::ExitCode;

use fallow_config::OutputFormat;
use serde::Serialize;

use crate::error::emit_input_error_with_style;
use crate::init::{self, GitHookManager, GitHookOutcome, GitHookReport};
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

#[derive(Serialize)]
struct HookActionEntry {
    surface: &'static str,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

#[derive(Serialize)]
struct HooksActionEnvelope {
    kind: &'static str,
    mode: Mode,
    target: &'static str,
    dry_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    manager: Option<GitHookManager>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<GitHookOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    entries: Vec<HookActionEntry>,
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

fn emit_hooks_json(
    envelope: &HooksActionEnvelope,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    match json_style.serialize(envelope) {
        Ok(json) => {
            crate::report::sink::outln!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => emit_input_error_with_style(
            &format!("failed to serialize hooks output: {error}"),
            output,
            json_style,
        ),
    }
}

fn git_hook_envelope(mode: Mode, dry_run: bool, report: &GitHookReport) -> HooksActionEnvelope {
    let outcome_name = match report.outcome {
        GitHookOutcome::Created => "created",
        GitHookOutcome::Updated => "updated",
        GitHookOutcome::Unchanged => "unchanged",
        GitHookOutcome::Removed => "removed",
        GitHookOutcome::NotPresent => "not_present",
        GitHookOutcome::Manual => "manual",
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
    HooksActionEnvelope {
        kind: match mode {
            Mode::Install => "hooks-install",
            Mode::Uninstall => "hooks-uninstall",
        },
        mode,
        target: "git",
        dry_run,
        manager: Some(report.manager),
        path: report.path.clone(),
        outcome: Some(report.outcome),
        hint: report.hint.clone(),
        entries: vec![HookActionEntry {
            surface: "git",
            kind: "hook",
            path: report.path.clone(),
            outcome: outcome_name,
            detail,
        }],
    }
}

fn push_gate_entries(
    entries: &mut Vec<HookActionEntry>,
    surface: &'static str,
    root: &Path,
    gate: &GateReport,
    dry_run: bool,
    mode: Mode,
) {
    let settings_outcome = match gate.settings_outcome {
        SettingsOutcome::Created => "created",
        SettingsOutcome::Updated { .. } => "updated",
        SettingsOutcome::Unchanged { .. } => "unchanged",
        SettingsOutcome::NotPresent => "not_present",
    };
    entries.push(HookActionEntry {
        surface,
        kind: "settings",
        path: Some(display_rel(root, &gate.settings_path)),
        outcome: settings_outcome,
        detail: Some(describe_settings(&gate.settings_outcome, dry_run)),
    });
    let script_outcome = match gate.script_outcome {
        ScriptOutcome::Created => "created",
        ScriptOutcome::Updated => "updated",
        ScriptOutcome::Unchanged => "unchanged",
        ScriptOutcome::Removed => "removed",
        ScriptOutcome::UserEditedPreserved => "user_edited_preserved",
        ScriptOutcome::NotPresent => "not_present",
    };
    entries.push(HookActionEntry {
        surface,
        kind: "script",
        path: Some(display_rel(root, &gate.script_path)),
        outcome: script_outcome,
        detail: Some(describe_script(&gate.script_outcome, dry_run, mode)),
    });
}

fn push_agents_block_entry(
    entries: &mut Vec<HookActionEntry>,
    surface: &'static str,
    root: &Path,
    block: &AgentsBlockReport,
    dry_run: bool,
    mode: Mode,
) {
    let outcome = match block.outcome {
        AgentsOutcome::Inserted => "inserted",
        AgentsOutcome::Replaced => "replaced",
        AgentsOutcome::Unchanged => "unchanged",
        AgentsOutcome::Removed => "removed",
        AgentsOutcome::MalformedPreserved => "malformed_preserved",
        AgentsOutcome::NotPresent => "not_present",
    };
    entries.push(HookActionEntry {
        surface,
        kind: "agents_block",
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
) -> HooksActionEnvelope {
    let mut entries = Vec::new();
    if let Some(claude) = &report.claude {
        push_gate_entries(&mut entries, "claude", root, claude, dry_run, mode);
    }
    if let Some(grok) = &report.grok {
        push_gate_entries(&mut entries, "grok", root, grok, dry_run, mode);
    }
    if let Some(codex) = &report.codex {
        push_gate_entries(&mut entries, "codex", root, &codex.gate, dry_run, mode);
        if let Some(block) = &codex.agents_block {
            push_agents_block_entry(&mut entries, "codex", root, block, dry_run, mode);
        }
    }
    if let Some(block) = &report.agents_block {
        push_agents_block_entry(&mut entries, "agents", root, block, dry_run, mode);
    }
    if let Some(added) = report.gitignore_claude_added {
        let (outcome, detail) = match (added, dry_run) {
            (true, false) => ("updated", ".claude/ added"),
            (true, true) => ("updated", "would add .claude/"),
            (false, _) => ("unchanged", "unchanged (.claude/ already listed)"),
        };
        entries.push(HookActionEntry {
            surface: "claude",
            kind: "gitignore",
            path: Some(".gitignore".to_owned()),
            outcome,
            detail: Some(detail.to_owned()),
        });
    }
    HooksActionEnvelope {
        kind: match mode {
            Mode::Install => "hooks-install",
            Mode::Uninstall => "hooks-uninstall",
        },
        mode,
        target: "agent",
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
        return emit_hooks_json(&envelope, output, json_style);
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
        prune_baselines,
    } = *install
    else {
        unreachable!("setup hooks install handler only handles install commands");
    };

    match target {
        HooksTargetArg::Git => {
            if agent.is_some() || user || gitignore_claude || strict || no_strict {
                return emit_input_error_with_style(
                    "--agent, --user, --gitignore-claude, --strict, and --no-strict are only valid with `fallow setup hooks install --target agent`",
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
                    emit_hooks_json(&envelope, output, json_style)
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
                    emit_hooks_json(&envelope, output, json_style)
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
