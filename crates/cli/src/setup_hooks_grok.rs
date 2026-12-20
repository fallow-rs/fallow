//! Grok Build runs project hooks from the workspace and user hooks from ~/.cursor.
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

pub(super) fn update(
    path: &Path,
    user: bool,
    mode: Mode,
    dry_run: bool,
    force: bool,
) -> Result<SettingsOutcome, String> {
    let raw =
        read_optional_text(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    let existing = raw.as_deref().filter(|s| !s.trim().is_empty());
    if existing.is_none() && mode == Mode::Uninstall {
        return Ok(SettingsOutcome::NotPresent);
    }
    let mut config = parse_config(path, existing.unwrap_or("{}"), mode, force)?;
    let invalid = || {
        format!(
            "Expected a Grok Build version 1 hooks object with a {EVENT} array in {}",
            path.display()
        )
    };
    let obj = config.as_object_mut().ok_or_else(invalid)?;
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
    if !dry_run {
        write_config(path, &config, mode)?;
    }
    Ok(if existing.is_none() {
        SettingsOutcome::Created
    } else {
        SettingsOutcome::Updated {
            handlers_added: added,
            handlers_removed: removed,
            handlers_preserved: preserved,
        }
    })
}

fn parse_config(path: &Path, raw: &str, mode: Mode, force: bool) -> Result<Value, String> {
    match serde_json::from_str(raw) {
        Ok(value) => Ok(value),
        Err(_) if mode == Mode::Install && force => Ok(json!({})),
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
