//! The public hook report and the local diagnostics for agent status.

use super::{
    GROK_GATE_DIR, HOOK_SCRIPT_MARKER, display_rel, extract_installer_version,
    extract_min_version_floor, grok, read_in_root, read_optional_text,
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
    script_status(root, &script_path, managed, read(&script_path).as_deref())
}

pub(super) fn script_status(
    root: &Path,
    script_path: &Path,
    settings_has_handler: bool,
    script: Option<&str>,
) -> HookSurfaceStatus {
    let script_managed = script.is_some_and(|text| text.contains(HOOK_SCRIPT_MARKER));
    HookSurfaceStatus {
        installed: settings_has_handler && script_managed,
        managed_block_present: settings_has_handler,
        user_edited: script.is_some() && !script_managed,
        path: display_rel(root, script_path),
        script_version: script.and_then(extract_installer_version),
        min_version_floor: script.and_then(extract_min_version_floor),
    }
}
