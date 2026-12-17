//! OpenCode MCP config helpers (`opencode.json` / `opencode.jsonc`).
//!
//! OpenCode v2 stores local MCP servers under `mcp.servers.<name>` with
//! `type: "local"`, a string-array `command`, and an optional `environment`
//! map. Legacy v1 stored them directly under `mcp.<name>`. This module handles
//! v2 writes, safe v1-to-v2 migration, mixed-layout refusal, and comment-safe
//! JSONC reads.

use std::path::{Path, PathBuf};

use super::{
    FileOutcome, JsonStyle, McpCommand, McpSource, SERVER_KEY, delete_file, parse_json_object,
    skills_off_env, write_json,
};
use crate::state_file::read_optional_text;

pub(super) fn parse_opencode_command_array(
    entry: &serde_json::Value,
) -> Option<(String, Vec<String>)> {
    let items = entry.as_object()?.get("command")?.as_array()?;
    let (first, rest) = items.split_first()?;
    let command = first.as_str()?.to_owned();
    let mut args = Vec::with_capacity(rest.len());
    for item in rest {
        args.push(item.as_str()?.to_owned());
    }
    Some((command, args))
}

pub(super) fn opencode_entry_is_fallow_shape(entry: &serde_json::Value) -> bool {
    let Some(object) = entry.as_object() else {
        return false;
    };
    let known = ["type", "command", "environment"];
    if object.keys().any(|key| !known.contains(&key.as_str())) {
        return false;
    }
    if object.get("type").and_then(serde_json::Value::as_str) != Some("local") {
        return false;
    }
    if object
        .get("environment")
        .is_some_and(|env| *env != skills_off_env())
    {
        return false;
    }
    let Some((command, args)) = parse_opencode_command_array(entry) else {
        return false;
    };
    McpCommand {
        command,
        args,
        source: McpSource::Registered,
    }
    .is_fallow_shape()
}

fn opencode_json_entry(command: &McpCommand, skills_on_disk: bool) -> serde_json::Value {
    let mut words = Vec::with_capacity(1 + command.args.len());
    words.push(command.command.clone());
    words.extend(command.args.iter().cloned());
    let mut entry = serde_json::json!({
        "type": "local",
        "command": words,
    });
    if skills_on_disk {
        entry["environment"] = skills_off_env();
    }
    entry
}

/// Set or remove `mcp.servers.fallow` in an OpenCode `opencode.json` file.
///
/// Handles both OpenCode v2 (`mcp.servers.fallow`) and legacy v1 (`mcp.fallow`):
/// - Refuses mixed layouts where both `mcp.servers.fallow` and `mcp.fallow` exist
///   unless `--force`.
/// - Migrates a fallow-shaped legacy `mcp.fallow` into `mcp.servers.fallow` on
///   install so OpenCode does not see duplicate servers.
/// - Refuses a foreign `mcp.fallow` or `mcp.servers.fallow` unless `--force`.
pub fn merge_opencode_server(
    path: &Path,
    command: Option<&McpCommand>,
    skills_on_disk: bool,
    dry_run: bool,
    force: bool,
) -> Result<FileOutcome, String> {
    let existing = read_optional_text(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let Some(existing) = existing else {
        let Some(command) = command else {
            return Ok(FileOutcome::NotPresent);
        };
        let entry = opencode_json_entry(command, skills_on_disk);
        let value = serde_json::json!({ "mcp": { "servers": { SERVER_KEY: entry } } });
        return write_json(path, &value, &JsonStyle::default_style(), dry_run)
            .map(|()| FileOutcome::Changed);
    };
    let style = JsonStyle::detect(&existing);
    let (mut value, backup) =
        match parse_json_object(path, &existing, force, command.is_none(), dry_run)? {
            Ok(parsed) => parsed,
            Err(outcome) => return Ok(outcome),
        };
    let before = style.render(&value)?;
    let Some(object) = value.as_object_mut() else {
        return Ok(FileOutcome::NotAnObject);
    };

    if let Some(mcp) = object.get("mcp")
        && let Some(conflict) = opencode_mcp_conflict(mcp, command.is_none(), force)
    {
        return Ok(conflict);
    }

    merge_opencode_into_object(
        OpencodeMerge {
            path,
            style: &style,
            before: &before,
            backup,
            command,
            skills_on_disk,
            dry_run,
        },
        &mut value,
    )
}

fn opencode_mcp_conflict(
    mcp: &serde_json::Value,
    removing: bool,
    force: bool,
) -> Option<FileOutcome> {
    let Some(mcp_obj) = mcp.as_object() else {
        return (!force || removing).then_some(FileOutcome::ServersNotATable);
    };
    let servers = mcp_obj.get("servers");
    if servers.is_some_and(|value| !value.is_object()) && (!force || removing) {
        return Some(FileOutcome::ServersNotATable);
    }
    if force {
        return None;
    }
    let v2_entry = servers
        .and_then(serde_json::Value::as_object)
        .and_then(|table| table.get(SERVER_KEY));
    let v1_entry = mcp_obj.get(SERVER_KEY);
    let mixed = v2_entry.is_some() && v1_entry.is_some();
    let unmanaged = [v2_entry, v1_entry]
        .into_iter()
        .flatten()
        .any(|entry| !opencode_entry_is_fallow_shape(entry));
    (mixed || unmanaged).then_some(FileOutcome::Foreign)
}

struct OpencodeMerge<'a> {
    path: &'a Path,
    style: &'a JsonStyle,
    before: &'a str,
    backup: Option<PathBuf>,
    command: Option<&'a McpCommand>,
    skills_on_disk: bool,
    dry_run: bool,
}

fn merge_opencode_into_object(
    merge: OpencodeMerge<'_>,
    value: &mut serde_json::Value,
) -> Result<FileOutcome, String> {
    let OpencodeMerge {
        path,
        style,
        before,
        backup,
        command,
        skills_on_disk,
        dry_run,
    } = merge;
    let Some(object) = value.as_object_mut() else {
        return Ok(FileOutcome::NotAnObject);
    };
    match command {
        Some(command) => {
            let mcp = object
                .entry("mcp")
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            if !mcp.is_object() {
                *mcp = serde_json::Value::Object(serde_json::Map::new());
            }
            if let Some(mcp_obj) = mcp.as_object_mut() {
                mcp_obj.remove(SERVER_KEY);
                let servers = mcp_obj
                    .entry("servers")
                    .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
                if !servers.is_object() {
                    *servers = serde_json::Value::Object(serde_json::Map::new());
                }
                if let Some(servers_obj) = servers.as_object_mut() {
                    servers_obj.insert(
                        SERVER_KEY.to_string(),
                        opencode_json_entry(command, skills_on_disk),
                    );
                }
            }
        }
        None => {
            let Some(mcp_obj) = object
                .get_mut("mcp")
                .and_then(serde_json::Value::as_object_mut)
            else {
                return Ok(FileOutcome::Unchanged);
            };
            let removed_v1 = mcp_obj.remove(SERVER_KEY).is_some();
            let removed_v2 = mcp_obj
                .get_mut("servers")
                .and_then(serde_json::Value::as_object_mut)
                .is_some_and(|servers| servers.remove(SERVER_KEY).is_some());
            if !removed_v1 && !removed_v2 {
                return Ok(FileOutcome::Unchanged);
            }
            if mcp_obj
                .get("servers")
                .and_then(serde_json::Value::as_object)
                .is_some_and(serde_json::Map::is_empty)
            {
                mcp_obj.remove("servers");
            }
            if mcp_obj.is_empty() {
                object.remove("mcp");
            }
            if object.is_empty() {
                return delete_file(path, dry_run).map(|()| FileOutcome::Deleted);
            }
        }
    }
    let after = style.render(value)?;
    if after == before && backup.is_none() {
        return Ok(FileOutcome::Unchanged);
    }
    write_json(path, value, style, dry_run)?;
    Ok(backup.map_or(FileOutcome::Changed, FileOutcome::ChangedAfterBackup))
}

pub(super) fn opencode_entry_command(value: &serde_json::Value) -> Option<McpCommand> {
    let mcp = value.get("mcp")?.as_object()?;
    let v2 = mcp
        .get("servers")
        .and_then(serde_json::Value::as_object)
        .and_then(|servers| servers.get(SERVER_KEY));
    let v1 = mcp.get(SERVER_KEY);
    let (entry, mixed) = match (v2, v1) {
        (Some(entry), Some(_)) => (entry, true),
        (Some(entry), None) | (None, Some(entry)) => (entry, false),
        (None, None) => return None,
    };
    let managed = !mixed && opencode_entry_is_fallow_shape(entry);
    let (command, args) = parse_opencode_command_array(entry)
        .unwrap_or_else(|| ("<non-local entry>".to_string(), Vec::new()));
    let source = if managed {
        McpSource::Registered
    } else {
        McpSource::Path
    };
    Some(McpCommand {
        command,
        args,
        source,
    })
}

/// Strip `//` and `/* ... */` comments and trailing commas from JSONC so
/// `opencode.jsonc` can be read without mutating comments.
pub(super) fn strip_jsonc(input: &str) -> String {
    let stripped = strip_jsonc_comments(input);
    strip_trailing_commas(&stripped)
}

fn strip_jsonc_comments(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap_or('\0');
        let len = ch.len_utf8();
        if in_string {
            out.push(ch);
            if ch == '\\' && i + len < bytes.len() {
                let next = input[i + len..].chars().next().unwrap_or('\0');
                out.push(next);
                i += len + next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            i += len;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            i += len;
        } else if input[i..].starts_with("//") {
            i = input[i..]
                .find('\n')
                .map_or(bytes.len(), |offset| i + offset);
        } else if input[i..].starts_with("/*") {
            i = input[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |offset| i + 2 + offset + 2);
        } else {
            out.push(ch);
            i += len;
        }
    }
    out
}

fn strip_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap_or('\0');
        let len = ch.len_utf8();
        if in_string {
            out.push(ch);
            if ch == '\\' && i + len < bytes.len() {
                let next = input[i + len..].chars().next().unwrap_or('\0');
                out.push(next);
                i += len + next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            i += len;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
        } else if ch == ',' {
            let next_non_ws = input[i + len..].trim_start().as_bytes().first().copied();
            if !matches!(next_non_ws, Some(b'}' | b']')) {
                out.push(',');
            }
        } else {
            out.push(ch);
        }
        i += len;
    }
    out
}
