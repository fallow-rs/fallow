//! Launcher resolution checks for managed MCP rows in `fallow setup agent status`.

use std::path::{Path, PathBuf};

use super::status::{Blocker, SurfaceStatus, is_executable_file};
use super::{Harness, NextAction, mcp};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum McpLauncherMissingCause {
    /// `npx --no [--] fallow-mcp` has no `node_modules/.bin/fallow-mcp` in the
    /// project root or an ancestor directory.
    ProjectBin,
    /// A bare launcher name is not on PATH.
    NotOnPath(String),
    /// A path launcher does not exist or is not executable.
    MissingFile,
}

fn missing_mcp_launcher_with(
    root: &Path,
    command: &mcp::McpCommand,
    has_project_bin: impl FnOnce() -> bool,
    find_on_path: impl FnOnce(&str) -> Option<PathBuf>,
    is_executable: impl FnOnce(&Path) -> bool,
) -> Option<McpLauncherMissingCause> {
    if command.command == "npx"
        && (command.args == ["--no", "--", "fallow-mcp"] || command.args == ["--no", "fallow-mcp"])
    {
        return (!has_project_bin()).then_some(McpLauncherMissingCause::ProjectBin);
    }
    if command.command.contains('/') || command.command.contains('\\') {
        let path = Path::new(&command.command);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        return (!is_executable(&resolved)).then_some(McpLauncherMissingCause::MissingFile);
    }
    find_on_path(&command.command)
        .is_none()
        .then(|| McpLauncherMissingCause::NotOnPath(command.command.clone()))
}

pub(super) fn missing_mcp_launcher(
    root: &Path,
    command: &mcp::McpCommand,
) -> Option<McpLauncherMissingCause> {
    missing_mcp_launcher_with(
        root,
        command,
        || root.ancestors().any(mcp::node_modules_launcher_present),
        mcp::find_on_path,
        is_executable_file,
    )
}

pub(super) fn has_project_mcp_launcher(root: &Path) -> bool {
    root.ancestors().any(mcp::node_modules_launcher_present)
        || mcp::find_on_path("fallow-mcp").is_some()
}

pub(super) fn has_user_mcp_launcher(root: &Path) -> bool {
    crate::setup_hooks::user_launcher::find_user_launcher(
        "fallow-mcp",
        crate::setup_hooks::user_launcher::search_dirs(),
        &crate::setup_hooks::user_launcher::project_dirs(root),
    )
    .is_some()
}

pub(super) fn mcp_missing_detail(words: &str, cause: &McpLauncherMissingCause) -> String {
    match cause {
        McpLauncherMissingCause::ProjectBin => {
            format!(
                "{words}; node_modules/.bin/fallow-mcp is missing; npx can start only a global npm install"
            )
        }
        McpLauncherMissingCause::NotOnPath(name) => {
            format!("{words}; {name} is not on PATH, so the server cannot start")
        }
        McpLauncherMissingCause::MissingFile => {
            format!(
                "{words}; the launcher file is missing or not executable, so the server cannot start"
            )
        }
    }
}

fn mcp_missing_next_action_reason(
    cause: &McpLauncherMissingCause,
    replacement_available: bool,
    user_scope: bool,
    harness: Option<Harness>,
    scope: &str,
) -> String {
    if replacement_available {
        if user_scope {
            if harness == Some(Harness::Claude) {
                return "The registered user-level Claude MCP entry points to a missing launcher, but another global fallow-mcp launcher is available in this shell. Run `fallow setup agent install --user --harness claude --dry-run` to print the `claude mcp add` command.".to_string();
            }
            return format!(
                "The registered user-level MCP entry points to a missing launcher, but another global fallow-mcp launcher is available in this shell. Run `fallow setup agent install --user --dry-run{scope}` to preview updating the entry."
            );
        }
        return format!(
            "The registered MCP entry points to a missing launcher, but another fallow-mcp launcher is available in this shell. Run `fallow setup agent install --dry-run{scope}` to preview updating the entry."
        );
    }
    if user_scope {
        return format!(
            "The registered user-level MCP launcher cannot start in this shell: {}.",
            mcp::NO_USER_LAUNCHER_DETAIL
        );
    }
    if matches!(cause, McpLauncherMissingCause::ProjectBin) {
        return format!(
            "node_modules/.bin/fallow-mcp is missing (npx can start only a global npm install), and {}.",
            mcp::NO_LAUNCHER_DETAIL
        );
    }
    format!(
        "The registered MCP launcher cannot start in this shell: {}.",
        mcp::NO_LAUNCHER_DETAIL
    )
}

pub(super) fn push_mcp_next_actions(
    surfaces: &[SurfaceStatus],
    scope: &str,
    next: &mut Vec<NextAction>,
) {
    let mut emitted_project = false;
    for matches_scope in [false, true] {
        let Some((command, cause, replacement_available, harness)) =
            surfaces.iter().find_map(|row| {
                if row.user_scope != matches_scope {
                    return None;
                }
                match &row.blocker {
                    Some(Blocker::McpLauncherMissing {
                        command,
                        cause,
                        replacement_available,
                    }) => Some((command.as_str(), cause, *replacement_available, row.harness)),
                    _ => None,
                }
            })
        else {
            continue;
        };
        let id = if matches_scope && emitted_project {
            "mcp-launcher-missing-user"
        } else {
            "mcp-launcher-missing"
        };
        if !matches_scope {
            emitted_project = true;
        }
        next.push(NextAction {
            id,
            command: format!("{command} --version"),
            reason: mcp_missing_next_action_reason(
                cause,
                replacement_available,
                matches_scope,
                harness,
                scope,
            ),
            mutating: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_install::Step;
    use fallow_output::AgentSurfaceState as SurfaceState;

    #[test]
    fn missing_mcp_launcher_checks_each_managed_command_shape() {
        let root = Path::new("/repo");
        let cmd = |command: &str, args: &[&str]| mcp::McpCommand {
            command: command.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            source: mcp::McpSource::Registered,
        };

        for args in [&["--no", "--", "fallow-mcp"][..], &["--no", "fallow-mcp"]] {
            let entry = cmd("npx", args);
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || true, |_| None, |_| false),
                None
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::ProjectBin)
            );
        }

        for (name, args) in [
            ("fallow-mcp", &[][..]),
            ("fallow-mcp.exe", &[][..]),
            ("fallow-mcp.cmd", &[][..]),
            ("fallow", &["mcp-server"][..]),
        ] {
            let entry = cmd(name, args);
            assert_eq!(
                missing_mcp_launcher_with(
                    root,
                    &entry,
                    || false,
                    |lookup| (lookup == name).then(|| PathBuf::from(format!("/bin/{lookup}"))),
                    |_| false,
                ),
                None,
                "{name}"
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::NotOnPath(name.to_string())),
                "{name}"
            );
        }

        for path_cmd in [
            "/opt/bin/fallow-mcp",
            "bin/fallow-mcp",
            r"C:\tools\fallow-mcp.exe",
        ] {
            let entry = cmd(path_cmd, &[]);
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| true),
                None,
                "{path_cmd}"
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::MissingFile),
                "{path_cmd}"
            );
        }
    }

    #[test]
    fn mcp_missing_next_actions_distinguish_replacement_availability_and_scope() {
        let row = |harness: Harness,
                   user_scope: bool,
                   command: &str,
                   cause: McpLauncherMissingCause,
                   replacement_available: bool| SurfaceStatus {
            harness: Some(harness),
            step: Step::Mcp,
            state: SurfaceState::Stale,
            path: if user_scope {
                "~/.claude.json".to_string()
            } else {
                ".mcp.json".to_string()
            },
            detail: None,
            blocker: Some(Blocker::McpLauncherMissing {
                command: command.to_string(),
                cause,
                replacement_available,
            }),
            user_scope,
        };

        let mut actions = Vec::new();
        push_mcp_next_actions(
            &[row(
                Harness::Claude,
                false,
                "/gone/fallow-mcp",
                McpLauncherMissingCause::MissingFile,
                true,
            )],
            "",
            &mut actions,
        );
        let action = actions
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("project action");
        assert!(
            action
                .reason
                .contains("another fallow-mcp launcher is available")
        );
        assert!(!action.reason.contains("no fallow-mcp launcher found"));

        let mut npx_actions = Vec::new();
        push_mcp_next_actions(
            &[row(
                Harness::Claude,
                false,
                "npx --no -- fallow-mcp",
                McpLauncherMissingCause::ProjectBin,
                false,
            )],
            "",
            &mut npx_actions,
        );
        let action = npx_actions
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("npx action");
        assert!(action.reason.contains("global npm install"));
        assert!(action.reason.contains("no fallow-mcp launcher found"));

        let mut both_actions = Vec::new();
        push_mcp_next_actions(
            &[
                row(
                    Harness::Claude,
                    false,
                    "fallow-mcp",
                    McpLauncherMissingCause::NotOnPath("fallow-mcp".to_string()),
                    false,
                ),
                row(
                    Harness::Claude,
                    true,
                    "/gone/fallow-mcp",
                    McpLauncherMissingCause::MissingFile,
                    true,
                ),
            ],
            "",
            &mut both_actions,
        );
        let project_action = both_actions
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("project action");
        assert!(
            project_action
                .reason
                .contains("no fallow-mcp launcher found")
        );
        let user_action = both_actions
            .iter()
            .find(|a| a.id == "mcp-launcher-missing-user")
            .expect("user action");
        assert!(user_action.reason.contains("claude mcp add"));
    }
}
