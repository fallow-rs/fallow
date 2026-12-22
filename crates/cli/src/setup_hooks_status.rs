//! The public hook report and the local diagnostics for agent status.

use super::{
    GROK_GATE_DIR, GateScope, display_rel, extract_installer_version, extract_min_version_floor,
    grok, is_unmodified_gate_script, read_in_root, read_optional_text, settings_has_fallow_handler,
};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct HooksStatusReport {
    pub git: HookSurfaceStatus,
    pub claude: HookSurfaceStatus,
    /// The `AGENTS.md` routing block.
    pub codex: HookSurfaceStatus,
    /// The `.codex/hooks.json` PreToolUse gate and its script.
    pub codex_gate: HookSurfaceStatus,
    pub grok: HookSurfaceStatus,
}

#[derive(Debug, Serialize)]
pub struct HookSurfaceStatus {
    pub installed: bool,
    pub managed_block_present: bool,
    pub user_edited: bool,
    pub path: String,
    pub script_version: Option<String>,
    pub min_version_floor: Option<String>,
}

pub struct HookInspection {
    pub report: HooksStatusReport,
    /// The installed handler differs from the command for this project root.
    pub claude_handler_stale: bool,
    pub codex_handler_stale: bool,
}

pub fn grok_status(root: &Path, user: bool) -> HookSurfaceStatus {
    let dir = root.join(GROK_GATE_DIR);
    let read = |path: &Path| {
        if user {
            read_optional_text(path)
        } else {
            read_in_root(root, path)
        }
        .ok()
        .flatten()
    };
    let managed = read(&dir.join("hooks.json")).is_some_and(|raw| grok::installed(&raw, user));
    let script_path = dir.join("hooks/fallow-gate.sh");
    let scope = if user {
        GateScope::User
    } else {
        GateScope::Project
    };
    script_status(
        root,
        &script_path,
        managed,
        read(&script_path).as_deref(),
        scope,
        true,
    )
}

fn script_status(
    root: &Path,
    script_path: &Path,
    settings_has_handler: bool,
    script: Option<&str>,
    scope: GateScope,
    shell_event: bool,
) -> HookSurfaceStatus {
    let script_unmodified =
        script.is_some_and(|text| is_unmodified_gate_script(text, scope, shell_event));
    HookSurfaceStatus {
        installed: settings_has_handler && script_unmodified,
        managed_block_present: settings_has_handler,
        user_edited: script.is_some() && !script_unmodified,
        path: display_rel(root, script_path),
        script_version: script.and_then(extract_installer_version),
        min_version_floor: script.and_then(extract_min_version_floor),
    }
}

/// Status of a script-backed PreToolUse gate: a handler in the harness hook
/// config plus the generated gate script.
pub(super) fn gate_hook_status(
    root: &Path,
    settings_path: &Path,
    script_path: &Path,
    expected_handler: &str,
) -> (HookSurfaceStatus, bool) {
    let settings = read_in_root(root, settings_path).ok().flatten();
    let settings_has_handler = settings.as_deref().is_some_and(settings_has_fallow_handler);
    let handler_stale = settings_has_handler
        && !settings.as_deref().is_some_and(|raw| {
            raw.contains(&serde_json::to_string(expected_handler).unwrap_or_default())
        });
    (
        script_status(
            root,
            script_path,
            settings_has_handler,
            read_in_root(root, script_path).ok().flatten().as_deref(),
            GateScope::Project,
            false,
        ),
        handler_stale,
    )
}

pub(super) fn render_hooks_status_json(
    report: &HooksStatusReport,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, serde_json::Error> {
    // `serialize_report` adds `protocol_version` and `schema_version` to a
    // document with a `kind`. The contract of this report has neither.
    json_style.serialize_document(&serde_json::json!({
        "kind": "hooks-status",
        "hooks": report,
        "exit_code": fallow_output::exit_code::EXIT_OK,
    }))
}
