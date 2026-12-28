//! Shared lifecycle of a hook configuration and its executable script.
use super::{
    CLAUDE_HOOK_MATCHER, CODEX_HOOK_MATCHER, GateReport, GateScope, HookAgentArg, Mode, Plan,
    ScriptOutcome, SettingsOutcome, SetupHooksFlags, SetupHooksOptions, desired_claude_settings,
    desired_codex_hooks, grok, is_generated_gate_script, is_unmodified_gate_script,
    read_optional_text,
    render::user_fallow_bin,
    render_event_script,
    script::{
        existing_gate_is_local_only, existing_gate_is_strict, remove_gate_script,
        write_executable_script,
    },
    serialize_settings,
    settings::merge_settings_value,
    uninstall_hook_settings,
};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Check whether the gate script for `opts` is user-edited or foreign and would
/// be refused without `--force`. Returns `Ok(Some((script_path, message)))` on
/// refusal so callers can report a structured `user_edited` step before mutating
/// any harness.
pub fn gate_script_refusal(
    opts: &SetupHooksOptions<'_>,
    mode: Mode,
) -> Result<Option<(PathBuf, String)>, String> {
    let plan = Plan::resolve(opts, mode)?;
    for gate in [
        plan.claude.as_ref(),
        plan.grok.as_ref(),
        plan.codex.as_ref().map(|codex| &codex.gate),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(message) = gate.check_script_ownership(opts, mode)? {
            return Ok(Some((gate.script_path.clone(), message)));
        }
    }
    Ok(None)
}

const SETTINGS_BACKUP_SUFFIX: &str = ".fallow-bak";

pub(super) fn settings_backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(SETTINGS_BACKUP_SUFFIX);
    path.with_file_name(name)
}

/// Read an existing hook settings file for a merge. Distinguishes `NotFound`
/// from other I/O errors so unreadable files are never overwritten without a
/// backup, even under `--force`.
pub(super) fn read_settings_for_merge(
    path: &Path,
    force: bool,
) -> Result<(Option<String>, Option<Vec<u8>>), String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(err) => {
            return Err(format!(
                "Failed to read {}: {err}. Refusing to overwrite without a backup.",
                path.display()
            ));
        }
    };
    match String::from_utf8(bytes) {
        Ok(text) => Ok((Some(text), None)),
        Err(err) if force => Ok((None, Some(err.into_bytes()))),
        Err(err) => Err(format!(
            "Failed to read {}: {err}; re-run with --force to overwrite.",
            path.display()
        )),
    }
}

/// Verify that `<path>.fallow-bak` does not already exist.
pub(super) fn ensure_backup_slot_available(path: &Path) -> Result<(), String> {
    let backup = settings_backup_path(path);
    if std::fs::symlink_metadata(&backup).is_ok() {
        return Err(format!(
            "Backup {} already exists. Move or remove it before re-running with --force.",
            backup.display()
        ));
    }
    Ok(())
}

/// Atomically write a non-overwriting backup of `path` to `<path>.fallow-bak`
/// without following symlinks, preserving the original file permissions on Unix.
pub(super) fn write_settings_backup(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let backup = settings_backup_path(path);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).map_or(0o600, |meta| meta.permissions().mode() & 0o777)
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = match opts.open(&backup) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "Backup {} already exists. Move or remove it before re-running with --force.",
                backup.display()
            ));
        }
        Err(err) => {
            return Err(format!(
                "Failed to write backup {}: {err}",
                backup.display()
            ));
        }
    };
    file.write_all(bytes)
        .map_err(|e| format!("Failed to write backup {}: {e}", backup.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(mode));
    }
    Ok(backup)
}

/// Merge the desired gate handler into an existing hook config file
/// (`.claude/settings.json` or `.codex/hooks.json`), or write the file fresh
/// if none exists. Under `--force`, backs up malformed settings byte-for-byte
/// to `<file>.fallow-bak` before replacement.
pub(super) fn merge_hook_settings(
    path: &Path,
    desired: &serde_json::Value,
    matcher: &str,
    force: bool,
    dry_run: bool,
) -> Result<SettingsOutcome, String> {
    let (existing_raw, backup_bytes) = read_settings_for_merge(path, force)?;
    let (serialized, outcome, needs_backup) =
        merge_hook_settings_content(path, existing_raw.as_deref(), desired, matcher, force)?;

    let backup_payload = backup_bytes.as_deref().or_else(|| {
        needs_backup
            .then(|| existing_raw.as_deref().map(str::as_bytes))
            .flatten()
    });

    if dry_run {
        if backup_payload.is_some() {
            ensure_backup_slot_available(path)?;
        }
        return Ok(outcome);
    }

    if matches!(outcome, SettingsOutcome::Unchanged { .. }) {
        return Ok(outcome);
    }

    if let Some(bytes) = backup_payload {
        write_settings_backup(path, bytes)?;
    }

    std::fs::write(path, serialized)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    Ok(outcome)
}

fn merge_hook_settings_content(
    path: &Path,
    existing_raw: Option<&str>,
    desired: &serde_json::Value,
    matcher: &str,
    force: bool,
) -> Result<(String, SettingsOutcome, bool), String> {
    let Some(raw) = existing_raw.filter(|raw| !raw.trim().is_empty()) else {
        return Ok((
            serialize_settings(desired)?,
            SettingsOutcome::Created,
            false,
        ));
    };

    let current: Option<serde_json::Value> = match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(v) if v.is_object() => Some(v),
        Ok(_) => {
            if !force {
                return Err(format!(
                    "{} must be a JSON object; re-run with --force to overwrite.",
                    path.display()
                ));
            }
            None
        }
        Err(e) => {
            if !force {
                return Err(format!(
                    "{} is not valid JSON ({e}); re-run with --force to overwrite.",
                    path.display()
                ));
            }
            None
        }
    };
    let Some(current) = current else {
        return Ok((serialize_settings(desired)?, SettingsOutcome::Created, true));
    };

    let (value, added, removed, preserved) = merge_settings_value(&current, desired, matcher)?;
    let serialized = serialize_settings(&value)?;
    let outcome = if raw == serialized {
        SettingsOutcome::Unchanged {
            handlers_preserved: preserved,
        }
    } else {
        SettingsOutcome::Updated {
            handlers_added: added,
            handlers_removed: removed,
            handlers_preserved: preserved,
        }
    };
    Ok((serialized, outcome, false))
}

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

    fn check_script_ownership(
        &self,
        opts: &SetupHooksOptions<'_>,
        mode: Mode,
    ) -> Result<Option<String>, String> {
        let force = opts.flags.contains(SetupHooksFlags::FORCE);
        if force {
            return Ok(None);
        }
        let scope = if opts.flags.contains(SetupHooksFlags::USER) {
            GateScope::User
        } else {
            GateScope::Project
        };
        let shell_event = self.agent == HookAgentArg::Grok;
        if let Some(script) = read_optional_text(&self.script_path)
            .map_err(|e| format!("Failed to read {}: {e}", self.script_path.display()))?
            && !is_unmodified_gate_script(&script, scope, shell_event)
        {
            let reason = if is_generated_gate_script(&script) {
                "was modified after fallow generated it"
            } else {
                "is not a fallow-generated script"
            };
            let action = match mode {
                Mode::Install => "replace",
                Mode::Uninstall => "remove",
            };
            return Ok(Some(format!(
                "{} {reason}. Pass --force to {action} it.",
                self.script_path.display()
            )));
        }
        Ok(None)
    }

    pub(super) fn execute(
        &self,
        opts: &SetupHooksOptions<'_>,
        mode: Mode,
    ) -> Result<GateReport, String> {
        let dry_run = opts.flags.contains(SetupHooksFlags::DRY_RUN);
        let force = opts.flags.contains(SetupHooksFlags::FORCE);
        let user = opts.flags.contains(SetupHooksFlags::USER);
        let scope = if user {
            GateScope::User
        } else {
            GateScope::Project
        };
        let shell_event = self.agent == HookAgentArg::Grok;
        // Verify script ownership before mutating settings or the script.
        if let Some(message) = self.check_script_ownership(opts, mode)? {
            return Err(message);
        }
        if mode == Mode::Install
            && !dry_run
            && let Some(parent) = self.script_path.parent()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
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
                let local_only = if user {
                    false
                } else {
                    opts.local_only
                        .unwrap_or_else(|| existing_gate_is_local_only(&self.script_path))
                };
                let script =
                    render_event_script(scope, bin.as_deref(), strict, local_only, shell_event);
                write_executable_script(
                    &self.script_path,
                    &script,
                    force,
                    dry_run,
                    scope,
                    shell_event,
                )?
            }
            Mode::Uninstall => {
                remove_gate_script(&self.script_path, force, dry_run, scope, shell_event)?
            }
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
