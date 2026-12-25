//! The gate script file: write, remove, and read its strict mode.

use std::io::Write;
use std::path::Path;

use super::{
    GateScope, ScriptOutcome, is_generated_gate_script, is_local_only_gate_script,
    is_strict_gate_script, is_unmodified_gate_script,
};

/// True when `path` holds a fallow-written gate script with strict mode on.
/// A reinstall without `--strict` or `--no-strict` keeps that value, so a
/// plain reinstall does not turn off the strict mode of a team.
pub(super) fn existing_gate_is_strict(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|script| is_generated_gate_script(&script) && is_strict_gate_script(&script))
}

/// True when `path` holds a fallow-written gate script with local-only mode on.
/// A reinstall without `--local-only` or `--no-local-only` keeps that value, so
/// a plain reinstall does not turn off the local-only policy of a team.
pub(super) fn existing_gate_is_local_only(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|script| is_generated_gate_script(&script) && is_local_only_gate_script(&script))
}

/// The strict mode choice of the `--strict` and `--no-strict` flags.
#[must_use]
pub const fn strict_choice(strict: bool, no_strict: bool) -> Option<bool> {
    if strict {
        Some(true)
    } else if no_strict {
        Some(false)
    } else {
        None
    }
}

/// The local-only mode choice of the `--local-only` and `--no-local-only` flags.
#[must_use]
pub const fn local_only_choice(local_only: bool, no_local_only: bool) -> Option<bool> {
    if local_only {
        Some(true)
    } else if no_local_only {
        Some(false)
    } else {
        None
    }
}

/// Write an executable shell script. On Unix sets mode `0o755`.
///
/// Overwrites an existing file without `--force` only when its bytes match the
/// managed gate template. Modified or foreign scripts require `--force`.
pub(super) fn write_executable_script(
    path: &Path,
    content: &str,
    force: bool,
    dry_run: bool,
    scope: GateScope,
    shell_event: bool,
) -> Result<ScriptOutcome, String> {
    let existed = path.exists();
    let existing = if existed {
        match std::fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(_) if force => None,
            Err(e) => return Err(format!("Failed to read {}: {e}", path.display())),
        }
    } else {
        None
    };

    let outcome = match existing.as_deref() {
        None if !existed => ScriptOutcome::Created,
        None => ScriptOutcome::Updated,
        Some(prev) if prev == content => ScriptOutcome::Unchanged,
        Some(prev) => {
            if !is_unmodified_gate_script(prev, scope, shell_event) && !force {
                let reason = if is_generated_gate_script(prev) {
                    "was modified after fallow generated it"
                } else {
                    "does not look like a fallow-generated script"
                };
                return Err(format!(
                    "{} already exists and {reason}; re-run with --force to overwrite.",
                    path.display()
                ));
            }
            ScriptOutcome::Updated
        }
    };

    if dry_run {
        return Ok(outcome);
    }

    if matches!(outcome, ScriptOutcome::Unchanged) {
        set_executable_bit(path);
        return Ok(outcome);
    }

    let mut file = std::fs::File::create(path)
        .map_err(|e| format!("Failed to create {}: {e}", path.display()))?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    drop(file);
    set_executable_bit(path);
    Ok(outcome)
}

pub(super) fn remove_gate_script(
    path: &Path,
    force: bool,
    dry_run: bool,
    scope: GateScope,
    shell_event: bool,
) -> Result<ScriptOutcome, String> {
    if !path.exists() {
        return Ok(ScriptOutcome::NotPresent);
    }
    if !force {
        let existing = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if !is_unmodified_gate_script(&existing, scope, shell_event) {
            let reason = if is_generated_gate_script(&existing) {
                "was modified after fallow generated it"
            } else {
                "is not a fallow-generated script"
            };
            return Err(format!(
                "{} {reason}. Pass --force to remove it.",
                path.display()
            ));
        }
    }
    if dry_run {
        return Ok(ScriptOutcome::Removed);
    }
    std::fs::remove_file(path).map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
    Ok(ScriptOutcome::Removed)
}

#[cfg(unix)]
fn set_executable_bit(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(mut perms) = std::fs::metadata(path).map(|m| m.permissions()) {
        perms.set_mode(0o755);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_executable_bit(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::super::{
        HookAgentArg, Mode, SetupHooksFlags, SetupHooksOptions, execute_agent_hooks, inspect_hooks,
        is_local_only_gate_script, is_strict_gate_script, rendered_gate_script,
    };
    use tempfile::tempdir;

    #[test]
    fn strict_flag_writes_strict_mode_and_a_reinstall_keeps_it() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join(".claude/hooks/fallow-gate.sh");
        let install = |strict: Option<bool>| {
            let o = SetupHooksOptions {
                root: tmp.path(),
                agent: Some(HookAgentArg::Claude),
                flags: SetupHooksFlags::empty(),
                home: None,
                strict,
                local_only: None,
            };
            execute_agent_hooks(&o, Mode::Install).unwrap().unwrap();
            is_strict_gate_script(&std::fs::read_to_string(&script).unwrap())
        };

        assert!(!install(None), "a new script is not strict");
        assert!(install(Some(true)));
        assert!(
            install(None),
            "a reinstall without a flag keeps strict mode"
        );
        assert!(!install(Some(false)));
        assert!(!install(None));
        assert_eq!(
            std::fs::read_to_string(&script).unwrap(),
            rendered_gate_script()
        );
    }

    #[test]
    fn local_only_flag_writes_local_only_mode_and_a_reinstall_keeps_it() {
        let tmp = tempdir().unwrap();
        let script = tmp.path().join(".claude/hooks/fallow-gate.sh");
        let install = |strict: Option<bool>, local_only: Option<bool>| {
            let o = SetupHooksOptions {
                root: tmp.path(),
                agent: Some(HookAgentArg::Claude),
                flags: SetupHooksFlags::empty(),
                home: None,
                strict,
                local_only,
            };
            execute_agent_hooks(&o, Mode::Install).unwrap().unwrap();
            let content = std::fs::read_to_string(&script).unwrap();
            (
                is_strict_gate_script(&content),
                is_local_only_gate_script(&content),
            )
        };

        assert_eq!(install(None, None), (false, false));
        assert_eq!(install(Some(true), Some(true)), (true, true));
        let status = inspect_hooks(tmp.path()).report;
        assert!(status.claude.installed);
        assert!(!status.claude.user_edited);
        assert_eq!(
            install(None, None),
            (true, true),
            "a reinstall without flags keeps both strict and local-only modes"
        );
        assert_eq!(install(Some(false), Some(false)), (false, false));
        assert_eq!(
            std::fs::read_to_string(&script).unwrap(),
            rendered_gate_script()
        );
    }
}
