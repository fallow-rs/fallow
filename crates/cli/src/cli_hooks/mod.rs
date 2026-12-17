use crate::setup_hooks::SetupHooksFlags;
use std::path::Path;
use std::process::ExitCode;

use crate::error::emit_input_error;
use crate::init;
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

pub fn run_hooks_command(
    root: &Path,
    subcommand: HooksCli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    match subcommand {
        HooksCli::Status => setup_hooks::run_hooks_status(root, output, json_style),
        install @ HooksCli::Install { .. } => run_hooks_install(root, &install, output),
        uninstall @ HooksCli::Uninstall { .. } => run_hooks_uninstall(root, &uninstall, output),
    }
}

/// Handle `fallow setup hooks install` for both the git and agent targets.
fn run_hooks_install(
    root: &Path,
    install: &HooksCli,
    output: fallow_config::OutputFormat,
) -> ExitCode {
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
                return emit_input_error(
                    "--agent, --user, --gitignore-claude, --strict, and --no-strict are only valid with `fallow setup hooks install --target agent`",
                    output,
                );
            }
            init::run_git_hooks_install(&init::GitHooksInstallOptions {
                root,
                dry_run,
                force,
                prune_baselines,
            })
        }
        HooksTargetArg::Agent => {
            if prune_baselines {
                return emit_input_error(
                    "--prune-baselines is only valid with `fallow setup hooks install --target git`",
                    output,
                );
            }
            setup_hooks::run_setup_hooks_with_label(
                &setup_hooks::SetupHooksOptions {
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
                },
                "fallow setup hooks install --target agent",
            )
        }
    }
}

/// Handle `fallow setup hooks uninstall` for both the git and agent targets.
fn run_hooks_uninstall(
    root: &Path,
    uninstall: &HooksCli,
    output: fallow_config::OutputFormat,
) -> ExitCode {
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
                return emit_input_error(
                    "--agent and --user are only valid with `fallow setup hooks uninstall --target agent`",
                    output,
                );
            }
            init::run_git_hooks_uninstall(&init::GitHooksUninstallOptions {
                root,
                dry_run,
                force,
            })
        }
        HooksTargetArg::Agent => setup_hooks::run_setup_hooks_with_label(
            &setup_hooks::SetupHooksOptions {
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
            },
            "fallow setup hooks uninstall --target agent",
        ),
    }
}
