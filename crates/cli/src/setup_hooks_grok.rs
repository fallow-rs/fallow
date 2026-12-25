//! Grok Build runs project hooks from the workspace and user hooks from ~/.cursor.
use super::files::{ensure_backup_slot_available, read_settings_for_merge, write_settings_backup};
use super::{Mode, SettingsOutcome, read_optional_text, serialize_settings};
use serde_json::{Value, json};
use std::path::Path;

const EVENT: &str = "beforeShellExecution";

fn command(user: bool) -> &'static str {
    if user {
        "./hooks/fallow-gate.sh"
    } else {
        ".cursor/hooks/fallow-gate.sh"
    }
}

pub(super) fn installed(raw: &str, user: bool) -> bool {
    let Ok(config) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    config["version"] == 1
        && config["hooks"][EVENT].as_array().is_some_and(|handlers| {
            handlers
                .iter()
                .any(|entry| entry["command"] == command(user))
        })
}

struct LoadedGrokConfig {
    config: Value,
    existed: bool,
    backup_payload: Option<Vec<u8>>,
}

fn load_config_for_update(
    path: &Path,
    mode: Mode,
    force: bool,
) -> Result<Option<LoadedGrokConfig>, String> {
    let (raw, backup_bytes) = if mode == Mode::Install {
        read_settings_for_merge(path, force)?
    } else {
        (
            read_optional_text(path)
                .map_err(|e| format!("Failed to read {}: {e}", path.display()))?,
            None,
        )
    };
    let existing = raw.as_deref().filter(|s| !s.trim().is_empty());
    if existing.is_none() && backup_bytes.is_none() && mode == Mode::Uninstall {
        return Ok(None);
    }
    let (config, needs_backup) = if backup_bytes.is_some() {
        (json!({}), true)
    } else {
        parse_config(path, existing.unwrap_or("{}"), mode, force)?
    };
    let existed = existing.is_some() && !needs_backup;
    let backup_payload =
        backup_bytes.or_else(|| needs_backup.then(|| raw.map(String::into_bytes)).flatten());
    Ok(Some(LoadedGrokConfig {
        config,
        existed,
        backup_payload,
    }))
}

pub(super) fn update(
    path: &Path,
    user: bool,
    mode: Mode,
    dry_run: bool,
    force: bool,
) -> Result<SettingsOutcome, String> {
    let Some(mut loaded) = load_config_for_update(path, mode, force)? else {
        return Ok(SettingsOutcome::NotPresent);
    };
    let invalid = || {
        format!(
            "Expected a Grok Build version 1 hooks object with a {EVENT} array in {}",
            path.display()
        )
    };
    let obj = loaded.config.as_object_mut().ok_or_else(invalid)?;
    let needs_version = mode == Mode::Install && !obj.contains_key("version");
    if mode == Mode::Install && *obj.entry("version").or_insert(json!(1)) != 1 {
        return Err(invalid());
    }
    let hooks = obj
        .entry("hooks")
        .or_insert(json!({}))
        .as_object_mut()
        .ok_or_else(invalid)?;
    let handlers = hooks
        .entry(EVENT)
        .or_insert(json!([]))
        .as_array_mut()
        .ok_or_else(invalid)?;
    let count = handlers.len();
    let mut kept = false;
    handlers.retain(|entry| {
        if entry["command"] != command(user) {
            return true;
        }
        if mode == Mode::Uninstall || kept {
            return false;
        }
        kept = true;
        true
    });
    let preserved = handlers.len();
    let added = usize::from(mode == Mode::Install && !kept);
    if added == 1 {
        handlers.push(json!({"command":command(user)}));
    }
    let removed = count - preserved;
    if added == 0 && removed == 0 && !needs_version {
        return Ok(SettingsOutcome::Unchanged {
            handlers_preserved: preserved,
        });
    }
    if mode == Mode::Uninstall && handlers.is_empty() {
        hooks.remove(EVENT);
        if hooks.is_empty() {
            obj.remove("hooks");
        }
    }
    if dry_run {
        if loaded.backup_payload.is_some() {
            ensure_backup_slot_available(path)?;
        }
    } else {
        if let Some(bytes) = loaded.backup_payload.as_deref() {
            write_settings_backup(path, bytes)?;
        }
        write_config(path, &loaded.config, mode)?;
    }
    Ok(if loaded.existed {
        SettingsOutcome::Updated {
            handlers_added: added,
            handlers_removed: removed,
            handlers_preserved: preserved,
        }
    } else {
        SettingsOutcome::Created
    })
}

fn parse_config(path: &Path, raw: &str, mode: Mode, force: bool) -> Result<(Value, bool), String> {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) if value.is_object() => Ok((value, false)),
        Ok(_) | Err(_) if mode == Mode::Install && force => Ok((json!({}), true)),
        Ok(value) => Ok((value, false)),
        Err(error) => {
            let hint = if mode == Mode::Install {
                " Re-run with --force to overwrite."
            } else {
                ""
            };
            Err(format!(
                "Invalid JSON in {}: {error}.{hint}",
                path.display()
            ))
        }
    }
}

fn write_config(path: &Path, config: &Value, mode: Mode) -> Result<(), String> {
    let empty = *config == json!({"version": 1}) || *config == json!({});
    if mode == Mode::Uninstall && empty {
        std::fs::remove_file(path)
            .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
    } else {
        std::fs::write(path, serialize_settings(config)?)
            .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    }
    Ok(())
}
