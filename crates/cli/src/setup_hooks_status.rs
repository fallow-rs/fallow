//! The public hook report and the local diagnostics for agent status.

use serde::Serialize;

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
