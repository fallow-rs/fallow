//! The fallow handler in the `PreToolUse` groups of a hook configuration.

use super::{CODEX_USER_HANDLER_COMMAND, LEGACY_CODEX_USER_HANDLER_COMMAND};

const FALLOW_GATE_POSIX_SUFFIX: &str = "/.claude/hooks/fallow-gate.sh";
const FALLOW_GATE_WINDOWS_SUFFIX: &str = "\\.claude\\hooks\\fallow-gate.sh";
const CODEX_GATE_POSIX_SUFFIX: &str = "/.codex/hooks/fallow-gate.sh";
const CODEX_GATE_WINDOWS_SUFFIX: &str = "\\.codex\\hooks\\fallow-gate.sh";

/// Merge desired hook handlers into an existing settings `serde_json::Value`.
///
/// Ensures `$schema` sits at position 0, `hooks.PreToolUse` exists as an
/// array, and a group that covers `matcher` holds the desired handler. Any
/// pre-existing fallow handlers in any group (identified by command path ending
/// in `/fallow-gate.sh`) are replaced by the desired handler so upgrades from
/// earlier fallow versions do not leave stale or duplicate entries.
///
/// Returns the merged value and the tuple `(added, removed, preserved)`
/// where `preserved` counts the `PreToolUse` handlers that are NOT owned by
/// fallow (the existing typecheck/lint / user's own handlers).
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
    let RemovedHandlers {
        removed,
        preserved,
        groups,
    } = remove_fallow_handlers(pretool_arr);
    let added_now = desired_handlers.len();
    place_fallow_handlers(pretool_arr, &groups, desired_handlers, matcher)?;

    Ok((out, added_now, removed, preserved))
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

struct RemovedHandlers {
    removed: usize,
    /// The handlers of the user in all groups.
    preserved: usize,
    /// The indexes of the groups that held a fallow handler.
    groups: Vec<usize>,
}

/// Removes the fallow handlers from all `PreToolUse` groups. A user can change
/// the matcher of a group, so the matcher does not tell which group is ours.
fn remove_fallow_handlers(groups: &mut [serde_json::Value]) -> RemovedHandlers {
    let mut result = RemovedHandlers {
        removed: 0,
        preserved: 0,
        groups: Vec::new(),
    };
    for (idx, group) in groups.iter_mut().enumerate() {
        let Some(handlers) = group
            .get_mut("hooks")
            .and_then(serde_json::Value::as_array_mut)
        else {
            continue;
        };
        let before = handlers.len();
        handlers.retain(|handler| !is_fallow_handler(handler));
        if handlers.len() < before {
            result.groups.push(idx);
        }
        result.removed += before - handlers.len();
        result.preserved += handlers.len();
    }
    result
}

/// Adds the fallow handlers to one group. The first match wins:
///
/// 1. A group that held a fallow handler and covers `matcher`.
/// 2. A group with exactly `matcher`.
/// 3. A group that held only fallow handlers. It gets `matcher`.
/// 4. A new group.
///
/// A handler of the user keeps the matcher of its group. `owned` holds the
/// indexes of the groups that held a fallow handler.
fn place_fallow_handlers(
    groups: &mut Vec<serde_json::Value>,
    owned: &[usize],
    handlers: Vec<serde_json::Value>,
    matcher: &str,
) -> Result<(), String> {
    let target = owned
        .iter()
        .copied()
        .find(|&idx| group_covers_matcher(&groups[idx], matcher))
        .or_else(|| {
            groups.iter().position(|group| {
                group.get("matcher").and_then(serde_json::Value::as_str) == Some(matcher)
            })
        })
        .or_else(|| {
            owned
                .iter()
                .copied()
                .find(|&idx| group_has_no_handlers(&groups[idx]))
        });
    if let Some(idx) = target {
        let covers = group_covers_matcher(&groups[idx], matcher);
        let group = groups[idx]
            .as_object_mut()
            .ok_or_else(|| "PreToolUse group must be a JSON object".to_string())?;
        if !covers {
            group.insert("matcher".to_string(), matcher.into());
        }
        group
            .entry("hooks".to_string())
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or_else(|| "PreToolUse group `hooks` must be an array".to_string())?
            .extend(handlers);
    } else {
        groups.push(serde_json::json!({
            "matcher": matcher,
            "hooks": handlers,
        }));
    }

    let mut idx = 0;
    groups.retain(|group| {
        let emptied = owned.contains(&idx) && group_has_no_handlers(group);
        idx += 1;
        !emptied
    });
    Ok(())
}

/// Tells if the matcher of `group` names each tool of `matcher`. A group
/// without a matcher, or with `*`, runs for each tool. A `matcher` that is a
/// regular expression (Codex) covers only itself, because the gate must not run
/// for the other tools of a wider expression.
fn group_covers_matcher(group: &serde_json::Value, matcher: &str) -> bool {
    if matcher.starts_with('^') {
        return group.get("matcher").and_then(serde_json::Value::as_str) == Some(matcher);
    }
    let Some(value) = group.get("matcher") else {
        return true;
    };
    let Some(current) = value.as_str() else {
        return false;
    };
    let tools: Vec<&str> = current.split(['|', ',']).map(str::trim).collect();
    matches!(current, "" | "*") || matcher.split('|').all(|tool| tools.contains(&tool))
}

fn group_has_no_handlers(group: &serde_json::Value) -> bool {
    group
        .get("hooks")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty)
}

/// Strip fallow-owned handlers from a settings `serde_json::Value`,
/// collapsing empty scaffolding as it drops to zero entries.
///
/// Returns the updated value, the number of fallow handlers removed, and
/// the number of non-fallow handlers preserved in `PreToolUse` (for
/// reporting).
pub(super) fn strip_fallow_handlers(
    current: &serde_json::Value,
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

    let RemovedHandlers {
        removed, preserved, ..
    } = remove_fallow_handlers(pretool_arr);
    pretool_arr.retain(|group| !group_has_no_handlers(group));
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
    let path = trim_outer_quotes(command);
    command == CODEX_USER_HANDLER_COMMAND
        || command == LEGACY_CODEX_USER_HANDLER_COMMAND
        || is_walk_up_handler(command)
        || (is_one_path(command)
            && (is_canonical_fallow_command(path) || is_legacy_fallow_path(path)))
}

/// Tells if a handler command is one path. A command of the user can end in the
/// path of the script too: `/usr/bin/wc -l ./.claude/hooks/fallow-gate.sh`.
fn is_one_path(command: &str) -> bool {
    let path = trim_outer_quotes(command);
    if path.len() < command.len() {
        return !path.contains('"');
    }
    let mut escaped = false;
    path.chars().all(|c| {
        let ends_word = !escaped && (c.is_whitespace() || ";|&<>()`".contains(c));
        escaped = c == '\\' && !escaped;
        !ends_word
    })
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

#[cfg(test)]
mod tests {
    use super::is_fallow_handler;

    #[test]
    fn is_fallow_handler_matches_canonical_and_legacy_paths() {
        let unix = serde_json::json!({ "type": "command", "command": "$CLAUDE_PROJECT_DIR/.claude/hooks/fallow-gate.sh" });
        let windows = serde_json::json!({ "type": "command", "command": "$CLAUDE_PROJECT_DIR\\.claude\\hooks\\fallow-gate.sh" });
        let quoted = serde_json::json!({ "type": "command", "command": "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/fallow-gate.sh" });
        let user_home = serde_json::json!({ "type": "command", "command": "\"$HOME\"/.claude/hooks/fallow-gate.sh" });
        let legacy_home =
            serde_json::json!({ "type": "command", "command": "~/.claude/hooks/fallow-gate.sh" });
        let legacy_absolute = serde_json::json!({ "type": "command", "command": "\"/Users/bartwaardenburg/project/.claude/hooks/fallow-gate.sh\"" });
        let legacy_windows_absolute = serde_json::json!({ "type": "command", "command": "\"C:/Users/bart/project/.claude/hooks/fallow-gate.sh\"" });
        let unrelated = serde_json::json!({ "type": "command", "command": "bun run lint" });
        let argument = serde_json::json!({ "type": "command", "command": "/usr/bin/wc -l ./.claude/hooks/fallow-gate.sh" });
        let chained = serde_json::json!({ "type": "command", "command": "\"$HOME\"/bin/lint&&$HOME/.claude/hooks/fallow-gate.sh" });
        let mentions_path = serde_json::json!({ "type": "command", "command": "bash -lc 'cp /tmp/fallow-gate.sh /tmp/fallow-gate.sh.bak && bun run lint'" });
        assert!(is_fallow_handler(&unix));
        assert!(is_fallow_handler(&windows));
        assert!(is_fallow_handler(&quoted));
        assert!(is_fallow_handler(&user_home));
        assert!(is_fallow_handler(&legacy_home));
        assert!(is_fallow_handler(&legacy_absolute));
        assert!(is_fallow_handler(&legacy_windows_absolute));
        assert!(!is_fallow_handler(&unrelated));
        assert!(!is_fallow_handler(&argument));
        assert!(!is_fallow_handler(&chained));
        assert!(!is_fallow_handler(&mentions_path));
    }
}
