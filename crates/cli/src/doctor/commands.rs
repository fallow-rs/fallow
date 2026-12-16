//! Check command lines in project files that Fallow can install.
use std::path::Path;

use crate::migrate::v4::invocations::rewrite_command;
use crate::{init, setup_hooks};
use fallow_output::{
    DoctorCheck, DoctorCheckCategory, DoctorCheckId, DoctorCheckStatus, DoctorRemediation,
};

fn read(root: &Path, path: &str) -> Option<String> {
    fallow_io::read_guard::read_to_string_inside(root, &root.join(path), 1024 * 1024).ok()
}

fn inspect(checks: &mut Vec<DoctorCheck>, path: &str, command: &str, repair: Option<&str>) {
    let command = command.trim();
    let result = rewrite_command(command);
    let suggestion = match result.text {
        Some(new) => format!("Replace `{command}` with `{new}`."),
        None if !result.skipped.is_empty() => result.skipped.join(". "),
        None => return,
    };
    let message = format!("{path}: {suggestion}");
    checks.push(DoctorCheck {
        id: DoctorCheckId::CommandPath,
        category: DoctorCheckCategory::Configuration,
        status: DoctorCheckStatus::Warn,
        required: false,
        message: fallow_types::display_text::display_text(&message).into_owned(),
        remediation: repair.map(|command| DoctorRemediation {
            command: command.to_owned(),
            cwd: ".".to_owned(),
            mutating: true,
        }),
    });
}

pub(super) fn check_managed_commands(root: &Path, checks: &mut Vec<DoctorCheck>) {
    for path in ["AGENTS.md", "CLAUDE.md"] {
        if let Some(text) = read(root, path)
            && let Some((start, end)) = setup_hooks::find_managed_block_bounds(&text)
        {
            for line in text[start..end].lines() {
                for part in line
                    .split('`')
                    .map(str::trim)
                    .filter(|word| word.starts_with("fallow "))
                {
                    inspect(checks, path, part, Some("fallow setup agent install"));
                }
            }
        }
    }
    check_hook_commands(root, checks);
    for path in [".claude/settings.json", ".claude/settings.local.json"] {
        if let Some(text) = read(root, path)
            && let Ok(settings) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(command) = settings
                .pointer("/statusLine/command")
                .and_then(serde_json::Value::as_str)
        {
            inspect(checks, path, command, None);
        }
    }
}

fn check_hook_commands(root: &Path, checks: &mut Vec<DoctorCheck>) {
    for path in [
        ".git/hooks/pre-commit",
        ".husky/pre-commit",
        ".claude/hooks/fallow-gate.sh",
        ".codex/hooks/fallow-gate.sh",
    ] {
        let Some(text) = read(root, path) else {
            continue;
        };
        let repair = if setup_hooks::is_generated_gate_script(&text) {
            "fallow setup hooks install --target agent"
        } else if init::is_managed_git_hook(&text) {
            if text.contains("baselines prune") {
                "fallow setup hooks install --target git --prune-baselines --force"
            } else {
                "fallow setup hooks install --target git --force"
            }
        } else {
            continue;
        };
        for line in text
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
        {
            if let Some((_, tail)) = line.split_once("fallow ") {
                let args = tail.split([';', '"', '\'', '`']).next().unwrap_or_default();
                inspect(checks, path, &format!("fallow {args}"), Some(repair));
            }
        }
    }
}
