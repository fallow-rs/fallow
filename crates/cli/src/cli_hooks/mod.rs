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
    /// Commit gate for Claude Code and Codex.
    Agent,
}

#[derive(clap::Subcommand)]
pub enum HooksCli {
    /// Internal JSON bridge used by generated commit gates.
    #[command(hide = true)]
    GateRuntime {
        #[arg(value_enum)]
        operation: hook_runtime::Operation,
    },

    /// Show installed hook status for Git, Claude Code, and Codex.
    Status,

    /// Install a fallow-managed hook.
    Install {
        /// Hook target to install.
        #[arg(long, value_enum, help_heading = "Scope")]
        target: HooksTargetArg,

        /// No-op kept for existing install scripts. The Git pre-commit hook runs `fallow audit --staged`, comparing staged changes against `HEAD`.
        #[arg(long, hide = true, help_heading = "Scope")]
        branch: Option<String>,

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

        /// With `--target git`, run `fallow baselines prune` before the audit and stage any updated baseline files. A failed prune never blocks the commit, though pruning runs a full-project analysis on each commit.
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
        HooksCli::GateRuntime { operation } => hook_runtime::run(operation),
        HooksCli::Status => setup_hooks::run_hooks_status(root, output, json_style),
        install @ HooksCli::Install { .. } => run_hooks_install(root, install, output),
        uninstall @ HooksCli::Uninstall { .. } => run_hooks_uninstall(root, &uninstall, output),
    }
}

/// Handle `fallow hooks install` for both the git and agent targets.
fn run_hooks_install(
    root: &Path,
    install: HooksCli,
    output: fallow_config::OutputFormat,
) -> ExitCode {
    let HooksCli::Install {
        target,
        branch,
        agent,
        dry_run,
        force,
        user,
        gitignore_claude,
        strict,
        no_strict,
        prune_baselines,
    } = install
    else {
        unreachable!("hooks install handler only handles install commands");
    };

    match target {
        HooksTargetArg::Git => {
            if agent.is_some() || user || gitignore_claude || strict || no_strict {
                return emit_input_error(
                    "--agent, --user, --gitignore-claude, --strict, and --no-strict are only valid with `fallow hooks install --target agent`",
                    output,
                );
            }
            init::run_git_hooks_install(&init::GitHooksInstallOptions {
                root,
                branch: branch.as_deref(),
                dry_run,
                force,
                prune_baselines,
            })
        }
        HooksTargetArg::Agent => {
            if branch.is_some() || prune_baselines {
                return emit_input_error(
                    "--branch and --prune-baselines are only valid with `fallow hooks install --target git`",
                    output,
                );
            }
            setup_hooks::run_setup_hooks_with_label(
                &setup_hooks::SetupHooksOptions {
                    root,
                    agent,
                    dry_run,
                    force,
                    user,
                    home: None,
                    gitignore_claude,
                    strict: setup_hooks::strict_choice(strict, no_strict),
                    uninstall: false,
                },
                "fallow hooks install --target agent",
            )
        }
    }
}

/// Handle `fallow hooks uninstall` for both the git and agent targets.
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
        unreachable!("hooks uninstall handler only handles uninstall commands");
    };

    match target {
        HooksTargetArg::Git => {
            if agent.is_some() || user {
                return emit_input_error(
                    "--agent and --user are only valid with `fallow hooks uninstall --target agent`",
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
                dry_run,
                force,
                user,
                home: None,
                gitignore_claude: false,
                strict: None,
                uninstall: true,
            },
            "fallow hooks uninstall --target agent",
        ),
    }
}

/// Handle the deprecated `fallow setup-hooks` command.
pub fn run_setup_hooks_command(command: &crate::cli_args::Command, root: &Path) -> ExitCode {
    let crate::cli_args::Command::SetupHooks {
        agent,
        dry_run,
        force,
        user,
        gitignore_claude,
        uninstall,
    } = command
    else {
        unreachable!("setup-hooks dispatcher only handles setup-hooks commands");
    };

    eprintln!(
        "warning: `fallow setup-hooks` is deprecated and will be removed in the next major; use `fallow agent install` or `fallow hooks install --target agent`."
    );
    setup_hooks::run_setup_hooks(&setup_hooks::SetupHooksOptions {
        root,
        agent: *agent,
        dry_run: *dry_run,
        force: *force,
        user: *user,
        home: None,
        gitignore_claude: *gitignore_claude,
        strict: None,
        uninstall: *uninstall,
    })
}
