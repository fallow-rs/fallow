//! Harness detection for `fallow agent`.
//!
//! Detection is capability-based (which config directories exist, which
//! session variables are set), separate from the vendor sniffing telemetry
//! does. A harness is selected when any project, home, or session signal is
//! present; nothing is fabricated when no signal exists. `AGENTS.md` is
//! deliberately not a signal: Codex, Grok Build (formerly Cursor), OpenCode,
//! GitHub Copilot, and fallow itself all write or read it, so a
//! harness-neutral install must not fabricate a harness on the next run.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::Harness;

/// Why a harness was selected.
#[derive(Clone, Debug, Serialize)]
pub struct Detection {
    pub harness: Harness,
    pub evidence: Vec<String>,
}

/// Detect harnesses from the project root, the home directory, and the
/// process environment.
pub fn detect(root: &Path, home: Option<&Path>) -> Vec<Detection> {
    detect_with_env(root, home, |key| std::env::var_os(key))
}

/// Detection with an injectable boolean environment probe for tests.
///
/// Session variables evaluate through `env_set`. Directory override variables
/// (`CODEX_HOME`, `XDG_CONFIG_HOME`, `COPILOT_HOME`) stay unset here because
/// this probe carries no paths.
#[cfg(test)]
pub fn detect_with(
    root: &Path,
    home: Option<&Path>,
    env_set: impl Fn(&str) -> bool,
) -> Vec<Detection> {
    detect_with_env(root, home, |key| {
        if matches!(key, "CODEX_HOME" | "XDG_CONFIG_HOME" | "COPILOT_HOME") {
            return None;
        }
        env_set(key).then(|| OsString::from("1"))
    })
}

/// Detection with an injectable full environment lookup for tests.
pub fn detect_with_env(
    root: &Path,
    home: Option<&Path>,
    env_get: impl Fn(&str) -> Option<OsString>,
) -> Vec<Detection> {
    let claude_native_project = project_path_hit(root, ".claude", SignalKind::Dir)
        || project_path_hit(root, "CLAUDE.md", SignalKind::File);
    let copilot_project = project_signals(Harness::Copilot)
        .iter()
        .any(|(relative, kind)| project_path_hit(root, relative, *kind));

    let mut found: Vec<Detection> = Vec::new();
    for harness in Harness::ALL {
        let mut evidence: Vec<String> = Vec::new();
        for &(relative, kind) in project_signals(harness) {
            // `.mcp.json` is shared between Claude Code and GitHub Copilot.
            // Do not treat it as Claude evidence in a Copilot-only project
            // that has neither `.claude/` nor `CLAUDE.md`.
            if harness == Harness::Claude
                && kind == SignalKind::McpJson
                && copilot_project
                && !claude_native_project
            {
                continue;
            }
            if project_path_hit(root, relative, kind) {
                evidence.push(relative.to_string());
            }
        }
        for (dir, label) in home_signals(harness, home, &env_get) {
            if dir.is_dir() {
                evidence.push(label);
            }
        }
        let session = session_signal(harness);
        if env_get(session).is_some_and(|value| !value.is_empty()) {
            evidence.push(format!("${session}"));
        }
        if !evidence.is_empty() {
            found.push(Detection { harness, evidence });
        }
    }
    found
}

/// Detect harnesses from project-level markers only (ignoring `$HOME` and
/// session environment variables). Used by project-scope selective uninstall
/// so unrelated home directories or session variables do not keep project files.
pub(super) fn detect_project_only(root: &Path) -> Vec<Harness> {
    detect_with_env(root, None, |_| None)
        .into_iter()
        .map(|item| item.harness)
        .collect()
}

/// Detect harnesses from user-level home markers only (ignoring project files
/// and session environment variables). Used by `--user` selective uninstall.
pub(super) fn detect_home_only(home: Option<&Path>) -> Vec<Harness> {
    let env_get = |key: &str| std::env::var_os(key);
    Harness::ALL
        .into_iter()
        .filter(|harness| {
            home_signals(*harness, home, &env_get)
                .into_iter()
                .any(|(dir, _)| dir.is_dir())
        })
        .collect()
}
/// True when `root` has native Claude project markers (`.claude/` or `CLAUDE.md`),
/// guarded against symlinks resolving outside `root`.
pub(super) fn has_claude_project_marker(root: &Path) -> bool {
    project_path_hit(root, ".claude", SignalKind::Dir)
        || project_path_hit(root, "CLAUDE.md", SignalKind::File)
}

/// True when `root` has native GitHub Copilot project markers, guarded against
/// symlinks resolving outside `root`.
pub(super) fn has_copilot_project_marker(root: &Path) -> bool {
    project_signals(Harness::Copilot)
        .iter()
        .any(|(relative, kind)| project_path_hit(root, relative, *kind))
}

/// Return a validated absolute path from an environment variable, ignoring
/// unset, empty, or relative values.
fn absolute_env_dir(env_get: impl Fn(&str) -> Option<OsString>, var: &str) -> Option<PathBuf> {
    let raw = env_get(var)?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

/// Resolve OpenCode's user config directory (`$XDG_CONFIG_HOME/opencode` when
/// `XDG_CONFIG_HOME` is an absolute path, else `~/.config/opencode`).
pub(super) fn opencode_user_dir(
    home: Option<&Path>,
    env_get: impl Fn(&str) -> Option<OsString>,
) -> Option<(PathBuf, String)> {
    if let Some(xdg) = absolute_env_dir(env_get, "XDG_CONFIG_HOME") {
        return Some((
            xdg.join("opencode"),
            "$XDG_CONFIG_HOME/opencode".to_string(),
        ));
    }
    home.map(|home| {
        (
            home.join(".config").join("opencode"),
            "~/.config/opencode".to_string(),
        )
    })
}

/// Resolve GitHub Copilot's user config directory (`$COPILOT_HOME` when set to
/// an absolute path, else `~/.copilot`).
pub(super) fn copilot_user_dir(
    home: Option<&Path>,
    env_get: impl Fn(&str) -> Option<OsString>,
) -> Option<(PathBuf, String)> {
    if let Some(dir) = absolute_env_dir(env_get, "COPILOT_HOME") {
        return Some((dir, "$COPILOT_HOME".to_string()));
    }
    home.map(|home| (home.join(".copilot"), "~/.copilot".to_string()))
}

/// Resolve Codex's user config directory (`$CODEX_HOME` when set to an
/// absolute path, else `~/.codex`).
pub(super) fn codex_user_dir(
    home: Option<&Path>,
    env_get: impl Fn(&str) -> Option<OsString>,
) -> Option<(PathBuf, String)> {
    if let Some(dir) = absolute_env_dir(env_get, "CODEX_HOME") {
        return Some((dir, "$CODEX_HOME".to_string()));
    }
    home.map(|home| (home.join(".codex"), "~/.codex".to_string()))
}

fn project_path_hit(root: &Path, relative: &str, kind: SignalKind) -> bool {
    let path = root.join(relative);
    if crate::state_file::resolves_outside_root(root, &path) {
        return false;
    }
    match kind {
        SignalKind::Dir => path.is_dir(),
        SignalKind::File => path.is_file(),
        SignalKind::McpJson => super::mcp::mcp_json_has_non_fallow_servers(&path),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SignalKind {
    Dir,
    File,
    /// A `.mcp.json` that declares at least one server; an emptied file left
    /// by an uninstall is not evidence.
    McpJson,
}

const fn project_signals(harness: Harness) -> &'static [(&'static str, SignalKind)] {
    match harness {
        Harness::Claude => &[
            (".claude", SignalKind::Dir),
            ("CLAUDE.md", SignalKind::File),
            (".mcp.json", SignalKind::McpJson),
        ],
        Harness::Codex => &[(".codex", SignalKind::Dir)],
        Harness::Cursor => &[(".cursor", SignalKind::Dir), (".grok", SignalKind::Dir)],
        Harness::Opencode => &[
            ("opencode.json", SignalKind::File),
            ("opencode.jsonc", SignalKind::File),
            (".opencode", SignalKind::Dir),
        ],
        Harness::Gemini => &[
            (".gemini", SignalKind::Dir),
            ("GEMINI.md", SignalKind::File),
        ],
        Harness::Copilot => &[
            (".github/copilot-instructions.md", SignalKind::File),
            (".github/skills", SignalKind::Dir),
        ],
    }
}

fn home_signals(
    harness: Harness,
    home: Option<&Path>,
    env_get: &impl Fn(&str) -> Option<OsString>,
) -> Vec<(PathBuf, String)> {
    match harness {
        Harness::Claude => home
            .map(|h| vec![(h.join(".claude"), "~/.claude".to_string())])
            .unwrap_or_default(),
        Harness::Codex => codex_user_dir(home, env_get).into_iter().collect(),
        Harness::Cursor => home
            .map(|h| {
                vec![
                    (h.join(".cursor"), "~/.cursor".to_string()),
                    (h.join(".grok"), "~/.grok".to_string()),
                ]
            })
            .unwrap_or_default(),
        Harness::Opencode => opencode_user_dir(home, env_get).into_iter().collect(),
        Harness::Gemini => home
            .map(|h| vec![(h.join(".gemini"), "~/.gemini".to_string())])
            .unwrap_or_default(),
        Harness::Copilot => copilot_user_dir(home, env_get).into_iter().collect(),
    }
}

/// Environment variable each harness sets in the processes it spawns.
pub const fn session_signal(harness: Harness) -> &'static str {
    match harness {
        Harness::Claude => "CLAUDECODE",
        Harness::Codex => "CODEX_THREAD_ID",
        Harness::Cursor => "CURSOR_AGENT",
        Harness::Opencode => "OPENCODE",
        Harness::Gemini => "GEMINI_CLI",
        Harness::Copilot => "COPILOT_CLI",
    }
}
