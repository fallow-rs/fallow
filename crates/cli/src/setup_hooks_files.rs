//! Shared lifecycle of a hook configuration and its executable script.
use super::{
    CLAUDE_HOOK_MATCHER, CODEX_HOOK_MATCHER, GateReport, HookAgentArg, Mode, ScriptOutcome,
    SetupHooksFlags, SetupHooksOptions, desired_claude_settings, desired_codex_hooks, grok,
    is_generated_gate_script, merge_hook_settings, read_optional_text,
    render::user_fallow_bin,
    render_event_script,
    script::{existing_gate_is_strict, remove_gate_script, write_executable_script},
    uninstall_hook_settings,
};
use std::path::PathBuf;

#[derive(Debug)]
pub(super) struct GateTargets {
    pub(super) settings_path: PathBuf,
    pub(super) script_path: PathBuf,
    agent: HookAgentArg,
}

impl GateTargets {
    pub(super) fn resolve(
        opts: &SetupHooksOptions<'_>,
        agent: HookAgentArg,
    ) -> Result<Self, String> {
        let (dir, config) = match agent {
            HookAgentArg::Claude => (super::CLAUDE_GATE_DIR, "settings.json"),
            HookAgentArg::Codex => (super::CODEX_GATE_DIR, "hooks.json"),
            HookAgentArg::Grok => (super::GROK_GATE_DIR, "hooks.json"),
        };
        let base = opts.scope_base()?.join(dir);
        Ok(Self {
            settings_path: base.join(config),
            script_path: base.join("hooks/fallow-gate.sh"),
            agent,
        })
    }

    pub(super) fn execute(
        &self,
        opts: &SetupHooksOptions<'_>,
        mode: Mode,
    ) -> Result<GateReport, String> {
        let dry_run = opts.flags.contains(SetupHooksFlags::DRY_RUN);
        let force = opts.flags.contains(SetupHooksFlags::FORCE);
        let user = opts.flags.contains(SetupHooksFlags::USER);
        if mode == Mode::Install {
            if !dry_run && let Some(parent) = self.script_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
            }
            // Refuse a foreign script before registering a command that runs it.
            if self.agent == HookAgentArg::Grok
                && !force
                && let Some(script) = read_optional_text(&self.script_path)
                    .map_err(|e| format!("Failed to read {}: {e}", self.script_path.display()))?
                && !is_generated_gate_script(&script)
            {
                return Err(format!(
                    "{} is not a fallow-generated script. Pass --force to replace it.",
                    self.script_path.display()
                ));
            }
        }
        let path = &self.settings_path;
        let settings_outcome = match (self.agent, mode) {
            (HookAgentArg::Grok, _) => grok::update(path, user, mode, dry_run, force)?,
            (HookAgentArg::Claude, Mode::Install) => merge_hook_settings(
                path,
                &desired_claude_settings(user)?,
                CLAUDE_HOOK_MATCHER,
                force,
                dry_run,
            )?,
            (HookAgentArg::Codex, Mode::Install) => merge_hook_settings(
                path,
                &desired_codex_hooks(user, opts.root),
                CODEX_HOOK_MATCHER,
                force,
                dry_run,
            )?,
            (HookAgentArg::Claude, Mode::Uninstall) => {
                uninstall_hook_settings(path, CLAUDE_HOOK_MATCHER, false, dry_run)?
            }
            (HookAgentArg::Codex, Mode::Uninstall) => {
                uninstall_hook_settings(path, CODEX_HOOK_MATCHER, true, dry_run)?
            }
        };
        let script_outcome = match mode {
            Mode::Install => {
                let bin = if user {
                    user_fallow_bin(opts.root)
                } else {
                    None
                };
                let strict = opts
                    .strict
                    .unwrap_or_else(|| existing_gate_is_strict(&self.script_path));
                let script = render_event_script(
                    user,
                    bin.as_deref(),
                    strict,
                    self.agent == HookAgentArg::Grok,
                );
                write_executable_script(&self.script_path, &script, force, dry_run)?
            }
            Mode::Uninstall => remove_gate_script(&self.script_path, force, dry_run)?,
        };
        if self.agent != HookAgentArg::Claude
            && matches!(script_outcome, ScriptOutcome::Removed)
            && !dry_run
            && let Some(dir) = self.script_path.parent()
        {
            // The directory stays when it holds another tool's script.
            let _ = std::fs::remove_dir(dir);
        }
        Ok(GateReport {
            settings_path: path.clone(),
            script_path: self.script_path.clone(),
            settings_outcome,
            script_outcome,
        })
    }
}
