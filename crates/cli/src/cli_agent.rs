use crate::agent_install::AgentInstallFlags;
use crate::agent_install::AgentUninstallFlags;
use std::path::Path;
use std::process::ExitCode;

use crate::agent_install::{
    AgentInstallOptions, AgentUninstallOptions, HarnessArg, StepArg, run_agent_install,
    run_agent_status, run_agent_uninstall,
};

#[derive(clap::Subcommand)]
pub enum AgentCli {
    /// Set up fallow for the coding agents used in this project: the `AGENTS.md` guide (plus `CLAUDE.md` and `GEMINI.md` imports), fallow skills, MCP server registration, and the commit gate.
    ///
    /// Fallow marks each managed file or block so `status` can report it, `uninstall` removes only managed content, and re-running produces identical output. Without `--harness`, fallow detects coding agents from the project, home directory, and session environment, and writes only shared files if none are detected.
    Install {
        /// Coding agent to set up (repeatable). Defaults to `auto`.
        #[arg(long, value_enum, value_delimiter = ',', help_heading = "Scope")]
        harness: Vec<HarnessArg>,

        /// Write user-scoped skill and MCP files under `$HOME` instead of project files. Skips the project-only `AGENTS.md` guide.
        #[arg(long, help_heading = "Scope")]
        user: bool,

        /// Skip a setup step (repeatable).
        #[arg(long, value_enum, value_delimiter = ',', help_heading = "Scope")]
        without: Vec<StepArg>,

        /// Print planned changes without writing files.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,

        /// Overwrite skills, hook scripts, or config files that fallow did not write.
        #[arg(long, help_heading = "Run")]
        force: bool,

        /// Pre-approve the project MCP server in `.claude/settings.local.json` so Claude Code does not prompt.
        #[arg(long, help_heading = "Scope")]
        approve: bool,

        /// Append `.claude/` to the project's `.gitignore`.
        #[arg(long, help_heading = "Scope")]
        gitignore_claude: bool,

        /// Enable strict mode in the commit gate script so it blocks `git commit` and `git push` if the audit cannot run. Reinstalling without this flag keeps the script's current setting.
        ///
        /// Commit the script to enable strict mode for everyone in the repository. With `--user`, strict mode applies to every repository audited by the user hook.
        #[arg(long, help_heading = "Gates", conflicts_with = "no_strict")]
        strict: bool,

        /// Disable strict mode in the commit gate script.
        #[arg(long, help_heading = "Gates")]
        no_strict: bool,

        /// Restrict a project-scope commit gate script to the project's own fallow install (`node_modules/.bin/fallow` or Yarn PnP) and block if it is missing instead of falling back to `PATH`. Reinstalling without this flag keeps the script's current setting.
        #[arg(long, help_heading = "Gates", conflicts_with = "no_local_only")]
        local_only: bool,

        /// Allow the project-scope commit gate script to fall back to `fallow` on `PATH`.
        #[arg(long, help_heading = "Gates")]
        no_local_only: bool,

        /// Turn on `audit.failOnBaselineGrowth` and `audit.failOnWeakening` in the project config, so `fallow audit` fails when a change adds a finding to a baseline or weakens a check. A new setup does this without the flag. An existing setup needs the flag.
        ///
        /// The commit gate and CI read the same keys. The command creates `.fallowrc.json` when the project has no config, and sets `minimumVersion`. It keeps a kinds list that the config already has.
        #[arg(long, help_heading = "Gates", conflicts_with = "no_guardrails")]
        guardrails: bool,

        /// Do not turn on the baseline growth gate and the guardrail weakening gate in a new setup. This flag does not turn off a gate that the config already has.
        #[arg(long, help_heading = "Gates")]
        no_guardrails: bool,
    },

    /// Show whether coding-agent files and hooks are installed, stale, edited, absent, or foreign.
    Status,

    /// Remove fallow-managed coding-agent files, skills, MCP entries, and hooks. Deletes fallow-created files only if unmodified, and removes only managed blocks from shared files.
    Uninstall {
        /// Coding agent to remove (repeatable). Defaults to `auto`.
        #[arg(long, value_enum, value_delimiter = ',')]
        harness: Vec<HarnessArg>,

        /// Remove user-scoped files under `$HOME` instead of project files.
        #[arg(long)]
        user: bool,

        /// Print what would be removed without deleting files.
        #[arg(long)]
        dry_run: bool,

        /// Also remove skills and hook scripts that fallow did not write.
        #[arg(long)]
        force: bool,
    },
}

/// The message for gate flags that the rest of an `install` command line makes
/// useless.
fn gate_flag_conflict(subcommand: &AgentCli) -> Option<&'static str> {
    let AgentCli::Install {
        user,
        without,
        strict,
        no_strict,
        local_only,
        no_local_only,
        guardrails,
        no_guardrails,
        ..
    } = subcommand
    else {
        return None;
    };
    let without_hooks = without.contains(&StepArg::Hooks);
    if (*strict || *no_strict) && without_hooks {
        return Some(
            "--strict and --no-strict set the gate script, so they need the hooks step; remove --without hooks",
        );
    }
    if (*local_only || *no_local_only) && without_hooks {
        return Some(
            "--local-only and --no-local-only set the gate script, so they need the hooks step; remove --without hooks",
        );
    }
    if (*guardrails || *no_guardrails) && (*user || without_hooks) {
        return Some(
            "--guardrails and --no-guardrails set the gates of the project config for the commit gate; remove --user and --without hooks",
        );
    }
    if (*local_only || *no_local_only) && *user {
        return Some(
            "--local-only and --no-local-only only apply to project-scope gates; remove --user",
        );
    }
    None
}

pub fn run_agent_command(
    root: &Path,
    root_explicit: bool,
    subcommand: AgentCli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Some(message) = gate_flag_conflict(&subcommand) {
        return crate::error::emit_input_error(message, output);
    }
    match subcommand {
        AgentCli::Install {
            harness,
            user,
            without,
            dry_run,
            force,
            approve,
            gitignore_claude,
            strict,
            no_strict,
            local_only,
            no_local_only,
            guardrails,
            no_guardrails,
        } => run_agent_install(
            &AgentInstallOptions {
                root,
                flags: fallow_types::flag_set!(AgentInstallFlags {
                    ROOT_EXPLICIT: root_explicit,
                    USER: user,
                    DRY_RUN: dry_run,
                    FORCE: force,
                    APPROVE: approve,
                    GITIGNORE_CLAUDE: gitignore_claude,
                }),
                harnesses: &harness,
                without: &without,
                strict: crate::setup_hooks::strict_choice(strict, no_strict),
                local_only: crate::setup_hooks::local_only_choice(local_only, no_local_only),
                guardrails: crate::agent_install::guardrails::Request::from_flags(
                    guardrails,
                    no_guardrails,
                ),
            },
            output,
            json_style,
        ),
        AgentCli::Status => run_agent_status(root, root_explicit, output, json_style),
        AgentCli::Uninstall {
            harness,
            user,
            dry_run,
            force,
        } => run_agent_uninstall(
            &AgentUninstallOptions {
                root,
                flags: fallow_types::flag_set!(AgentUninstallFlags {
                    ROOT_EXPLICIT: root_explicit,
                    USER: user,
                    DRY_RUN: dry_run,
                    FORCE: force,
                }),
                harnesses: &harness,
            },
            output,
            json_style,
        ),
    }
}
