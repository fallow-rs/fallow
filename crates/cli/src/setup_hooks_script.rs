//! The gate script file: write, remove, and read its strict mode.

use std::io::Write;
use std::path::Path;

use super::{HOOK_SCRIPT_MARKER, ScriptOutcome, is_generated_gate_script, is_strict_gate_script};

/// True when `path` holds a fallow-written gate script with strict mode on.
/// A reinstall without `--strict` or `--no-strict` keeps that value, so a
/// plain reinstall does not turn off the strict mode of a team.
pub(super) fn existing_gate_is_strict(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|script| is_generated_gate_script(&script) && is_strict_gate_script(&script))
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

/// Write an executable shell script. On Unix sets mode `0o755`.
///
/// If the existing file carries the generator marker, it is overwritten so
/// upgrades to new `fallow` versions propagate automatically. Only truly
/// user-edited scripts (marker removed or replaced) require `--force`.
pub(super) fn write_executable_script(
    path: &Path,
    content: &str,
    force: bool,
    dry_run: bool,
) -> Result<ScriptOutcome, String> {
    let existing = if path.exists() {
        Some(
            std::fs::read_to_string(path)
                .map_err(|e| format!("Failed to read {}: {e}", path.display()))?,
        )
    } else {
        None
    };

    let outcome = match existing.as_deref() {
        None => ScriptOutcome::Created,
        Some(prev) if prev == content => ScriptOutcome::Unchanged,
        Some(prev) => {
            let looks_generated = prev.contains(HOOK_SCRIPT_MARKER);
            if !looks_generated && !force {
                return Err(format!(
                    "{} already exists and does not look like a fallow-generated script; re-run with --force to overwrite.",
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
) -> Result<ScriptOutcome, String> {
    if !path.exists() {
        return Ok(ScriptOutcome::NotPresent);
    }
    let existing = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let looks_generated = existing.contains(HOOK_SCRIPT_MARKER);
    if !looks_generated && !force {
        return Ok(ScriptOutcome::UserEditedPreserved);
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
