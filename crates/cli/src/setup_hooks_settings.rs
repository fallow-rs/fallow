//! The fallow handler in the `PreToolUse` groups of a hook configuration.

use super::{CODEX_USER_HANDLER_COMMAND, LEGACY_CODEX_USER_HANDLER_COMMAND};

const FALLOW_GATE_POSIX_SUFFIX: &str = "/.claude/hooks/fallow-gate.sh";
const FALLOW_GATE_WINDOWS_SUFFIX: &str = "\\.claude\\hooks\\fallow-gate.sh";
const CODEX_GATE_POSIX_SUFFIX: &str = "/.codex/hooks/fallow-gate.sh";
const CODEX_GATE_WINDOWS_SUFFIX: &str = "\\.codex\\hooks\\fallow-gate.sh";

/// Merge desired hook handlers into an existing settings `serde_json::Value`.
///
/// Ensures `$schema` sits at position 0, `hooks.PreToolUse` exists as an
/// array, and the `{"matcher": <matcher>}` group is present. Any pre-existing
/// fallow handlers (identified by command path ending in `/fallow-gate.sh`)
/// are replaced by the desired handler so upgrades from earlier fallow
/// versions do not leave stale or duplicate entries.
///
/// Returns the merged value and the tuple `(added, removed, preserved)`
/// where `preserved` counts handlers in the matcher group that are
/// NOT owned by fallow (the existing typecheck/lint / user's own handlers).
pub(super) fn merge_settings_value(
    current: &serde_json::Value,
    desired: &serde_json::Value,
    matcher: &str,
) -> Result<(serde_json::Value, usize, usize, usize), String> {
    let current_obj = current
        .as_object()
        .ok_or_else(|| "hook config must be a JSON object".to_string())?
        .clone();
    let mut out = rebuild_settings_object(current_obj, desired);
    let pretool_arr = settings_pretool_array(&mut out)?;
    let desired_handlers = desired_pretool_handlers(desired);
    let (removed_existing, preserved, first_bash_idx) =
        clean_bash_pretool_groups(pretool_arr, matcher)?;
    let added_now = desired_handlers.len();
    merge_desired_bash_handlers(pretool_arr, first_bash_idx, desired_handlers, matcher)?;

    Ok((out, added_now, removed_existing, preserved))
}

fn rebuild_settings_object(
    current_obj: serde_json::Map<String, serde_json::Value>,
    desired: &serde_json::Value,
) -> serde_json::Value {
    let mut rebuilt = serde_json::Map::with_capacity(current_obj.len() + 1);
    if let Some(schema) = current_obj
        .get("$schema")
        .cloned()
        .or_else(|| desired.get("$schema").cloned())
    {
        rebuilt.insert("$schema".to_string(), schema);
    }
    for (key, value) in current_obj {
        if key != "$schema" {
            rebuilt.insert(key, value);
        }
    }
    serde_json::Value::Object(rebuilt)
}

#[expect(
    clippy::expect_used,
    reason = "rebuilt settings value is explicitly constructed as an object"
)]
fn settings_pretool_array(
    out: &mut serde_json::Value,
) -> Result<&mut Vec<serde_json::Value>, String> {
    let out_obj = out
        .as_object_mut()
        .expect("rebuilt value must remain an object");
    let hooks_entry = out_obj
        .entry("hooks".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let hooks_obj = hooks_entry
        .as_object_mut()
        .ok_or_else(|| "hook config `hooks` must be a JSON object".to_string())?;

    let pretool_entry = hooks_obj
        .entry("PreToolUse".to_string())
        .or_insert_with(|| serde_json::json!([]));
    pretool_entry
        .as_array_mut()
        .ok_or_else(|| "hook config `hooks.PreToolUse` must be an array".to_string())
}

fn desired_pretool_handlers(desired: &serde_json::Value) -> Vec<serde_json::Value> {
    desired
        .get("hooks")
        .and_then(|h| h.get("PreToolUse"))
        .and_then(|p| p.as_array())
        .and_then(|groups| groups.first())
        .and_then(|group| group.get("hooks"))
        .and_then(|h| h.as_array())
        .cloned()
        .unwrap_or_default()
}

fn clean_bash_pretool_groups(
    pretool_arr: &mut [serde_json::Value],
    matcher: &str,
) -> Result<(usize, usize, Option<usize>), String> {
    let mut removed_existing = 0usize;
    let mut preserved = 0usize;
    let mut first_bash_idx = None;

    for (idx, group) in pretool_arr.iter_mut().enumerate() {
        let Some(group_obj) = group.as_object_mut() else {
            continue;
        };
        if group_obj.get("matcher").and_then(serde_json::Value::as_str) != Some(matcher) {
            continue;
        }
        if first_bash_idx.is_none() {
            first_bash_idx = Some(idx);
        }
        let group_hooks = group_obj
            .entry("hooks".to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or_else(|| "PreToolUse group `hooks` must be an array".to_string())?;
        let before = group_hooks.len();
        group_hooks.retain(|handler| !is_fallow_handler(handler));
        removed_existing += before - group_hooks.len();
        preserved += group_hooks.len();
    }

    Ok((removed_existing, preserved, first_bash_idx))
}

fn merge_desired_bash_handlers(
    pretool_arr: &mut Vec<serde_json::Value>,
    first_bash_idx: Option<usize>,
    desired_handlers: Vec<serde_json::Value>,
    matcher: &str,
) -> Result<(), String> {
    if let Some(idx) = first_bash_idx {
        let group = pretool_arr[idx]
            .as_object_mut()
            .ok_or_else(|| "PreToolUse group must be a JSON object".to_string())?;
        let group_hooks = group
            .entry("hooks".to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or_else(|| "PreToolUse group `hooks` must be an array".to_string())?;
        group_hooks.extend(desired_handlers);
    } else {
        pretool_arr.push(serde_json::json!({
            "matcher": matcher,
            "hooks": desired_handlers,
        }));
    }

    Ok(())
}

/// Strip fallow-owned handlers from a settings `serde_json::Value`,
/// collapsing empty scaffolding as it drops to zero entries.
///
/// Returns the updated value, the number of fallow handlers removed, and
/// the number of non-fallow handlers preserved in the matcher group
/// (for reporting).
pub(super) fn strip_fallow_handlers(
    current: &serde_json::Value,
    matcher: &str,
) -> Result<(serde_json::Value, usize, usize), String> {
    let mut out = current.clone();
    let Some(out_obj) = out.as_object_mut() else {
        return Err("hook config must be a JSON object".to_string());
    };
    let Some(hooks_val) = out_obj.get_mut("hooks") else {
        return Ok((out, 0, 0));
    };
    let Some(hooks_obj) = hooks_val.as_object_mut() else {
        return Ok((out, 0, 0));
    };
    let Some(pretool_val) = hooks_obj.get_mut("PreToolUse") else {
        return Ok((out, 0, 0));
    };
    let Some(pretool_arr) = pretool_val.as_array_mut() else {
        return Ok((out, 0, 0));
    };

    let mut removed = 0usize;
    let mut preserved = 0usize;
    for group in pretool_arr.iter_mut() {
        let Some(group_obj) = group.as_object_mut() else {
            continue;
        };
        let is_bash = group_obj.get("matcher").and_then(serde_json::Value::as_str) == Some(matcher);
        if !is_bash {
            continue;
        }
        let Some(group_hooks) = group_obj
            .get_mut("hooks")
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        let before = group_hooks.len();
        group_hooks.retain(|handler| !is_fallow_handler(handler));
        removed += before - group_hooks.len();
        preserved += group_hooks.len();
    }

    pretool_arr.retain(|group| {
        let Some(group_obj) = group.as_object() else {
            return true;
        };
        match group_obj.get("hooks").and_then(serde_json::Value::as_array) {
            Some(hooks) => !hooks.is_empty(),
            None => true,
        }
    });
    let pretool_empty = pretool_arr.is_empty();
    if pretool_empty {
        hooks_obj.remove("PreToolUse");
    }
    if hooks_obj.is_empty() {
        out_obj.remove("hooks");
    }

    Ok((out, removed, preserved))
}

/// Handlers the tool owns are identified by a `command` field whose path
/// ends in `/fallow-gate.sh`. Non-fallow handlers in the same matcher group
/// are left untouched.
pub(super) fn is_fallow_handler(handler: &serde_json::Value) -> bool {
    handler
        .get("command")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|cmd| is_owned_fallow_command(cmd.trim()))
}

pub(super) fn is_owned_fallow_command(command: &str) -> bool {
    command == CODEX_USER_HANDLER_COMMAND
        || command == LEGACY_CODEX_USER_HANDLER_COMMAND
        || is_walk_up_handler(command)
        || is_canonical_fallow_command(command)
        || is_canonical_fallow_command(trim_outer_quotes(command))
        || is_legacy_fallow_path(trim_outer_quotes(command))
}

/// A walk-up handler that this or an earlier fallow wrote. The match uses the
/// shape, not the exact string, so a later change to the handler text replaces
/// the old handler and does not add a second gate.
fn is_walk_up_handler(command: &str) -> bool {
    let walk_up = command.starts_with("d=\"$(pwd)\"; until ")
        || ((command.starts_with("r=\"$(cd ") || command.starts_with("c=\"$(git "))
            && command.contains("; until [ \"$d\" = \"$r\" ] || [ -e \"$d/.git\" ]"));
    walk_up
        && [
            "/.claude/hooks/fallow-gate.sh",
            "/.codex/hooks/fallow-gate.sh",
        ]
        .into_iter()
        .any(|suffix| command.contains(suffix))
}

fn is_canonical_fallow_command(command: &str) -> bool {
    [
        "\"$CLAUDE_PROJECT_DIR\"",
        "$CLAUDE_PROJECT_DIR",
        "\"$HOME\"",
        "$HOME",
        "\"${HOME}\"",
        "${HOME}",
    ]
    .into_iter()
    .filter_map(|prefix| command.strip_prefix(prefix))
    .any(has_fallow_gate_suffix)
}

fn is_legacy_fallow_path(command: &str) -> bool {
    has_fallow_gate_suffix(command)
        && (command.starts_with("~/")
            || command.starts_with("~\\")
            || command.starts_with('/')
            || command.starts_with("\\\\")
            || command.starts_with('\\')
            || is_windows_drive_path(command))
}

fn has_fallow_gate_suffix(command: &str) -> bool {
    [
        FALLOW_GATE_POSIX_SUFFIX,
        FALLOW_GATE_WINDOWS_SUFFIX,
        CODEX_GATE_POSIX_SUFFIX,
        CODEX_GATE_WINDOWS_SUFFIX,
    ]
    .into_iter()
    .any(|suffix| command.ends_with(suffix))
}

fn is_windows_drive_path(command: &str) -> bool {
    let bytes = command.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn trim_outer_quotes(command: &str) -> &str {
    command
        .strip_prefix('"')
        .and_then(|trimmed| trimmed.strip_suffix('"'))
        .unwrap_or(command)
}
