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
        for line in text.lines() {
            for command in extract_fallow_invocations(line) {
                inspect(checks, path, command, Some(repair));
            }
        }
    }
}

/// Extract simple shell commands on `line` that invoke `fallow` in command
/// position. Comments, quoted strings, variable assignments, array literals,
/// and helper arguments are ignored.
fn extract_fallow_invocations(line: &str) -> Vec<&str> {
    split_simple_commands(line)
        .into_iter()
        .filter(|command| starts_fallow_command(&shell_words(command)))
        .collect()
}

/// Split one shell line into simple commands at unquoted `;`, `|`, and `&`.
/// Stop at an unquoted `#` that begins a word.
fn split_simple_commands(line: &str) -> Vec<&str> {
    let mut commands = Vec::new();
    let mut cmd_start = 0;
    let mut quote = None::<u8>;
    let mut escaped = false;
    let mut at_word_start = true;
    for (index, &byte) in line.as_bytes().iter().enumerate() {
        if escaped {
            escaped = false;
            at_word_start = false;
            continue;
        }
        if byte == b'\\' && quote != Some(b'\'') {
            escaped = true;
            at_word_start = false;
            continue;
        }
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
            at_word_start = false;
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            at_word_start = false;
            continue;
        }
        if byte == b'#' && at_word_start {
            let segment = line[cmd_start..index].trim();
            if !segment.is_empty() {
                commands.push(segment);
            }
            return commands;
        }
        if matches!(byte, b';' | b'|' | b'&') {
            let segment = line[cmd_start..index].trim();
            if !segment.is_empty() {
                commands.push(segment);
            }
            cmd_start = index + 1;
            at_word_start = true;
            continue;
        }
        at_word_start = byte.is_ascii_whitespace();
    }
    let tail = line[cmd_start..].trim();
    if !tail.is_empty() {
        commands.push(tail);
    }
    commands
}

/// Split one simple shell command into words while keeping quoted parts intact.
fn shell_words(command: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut word_start = None::<usize>;
    let mut quote = None::<u8>;
    let mut escaped = false;
    for (index, &byte) in command.as_bytes().iter().enumerate() {
        if escaped {
            escaped = false;
            word_start.get_or_insert(index);
            continue;
        }
        if byte == b'\\' && quote != Some(b'\'') {
            escaped = true;
            word_start.get_or_insert(index);
            continue;
        }
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
            word_start.get_or_insert(index);
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            word_start.get_or_insert(index);
            continue;
        }
        if byte.is_ascii_whitespace() {
            if let Some(start) = word_start.take() {
                words.push(&command[start..index]);
            }
            continue;
        }
        word_start.get_or_insert(index);
    }
    if let Some(start) = word_start {
        words.push(&command[start..]);
    }
    words
}

/// Report whether `words` invokes `fallow` with arguments in command position.
fn starts_fallow_command(words: &[&str]) -> bool {
    let Some(index) = skip_shell_prefixes(words) else {
        return false;
    };
    let index = skip_package_runner(words, index);
    let Some(&launcher) = words.get(index) else {
        return false;
    };
    if !is_fallow_launcher(unquote_word(launcher)) {
        return false;
    }
    let args = &words[index + 1..];
    !args.is_empty()
        && !args
            .iter()
            .all(|arg| matches!(*arg, "--" | "\"$@\"" | "$@" | "\"$*\"" | "$*"))
}

/// Skip leading shell keywords, environment assignments, and `command` flags.
/// Return `None` for `command -v` and `command -V` lookups.
fn skip_shell_prefixes(words: &[&str]) -> Option<usize> {
    let mut index = 0;
    while let Some(&word) = words.get(index) {
        if matches!(
            word,
            "exec" | "time" | "if" | "then" | "elif" | "else" | "do" | "!"
        ) || is_env_assignment(word)
        {
            index += 1;
        } else if word == "command" {
            index = skip_command_builtin(words, index + 1)?;
        } else {
            break;
        }
    }
    Some(index)
}

fn skip_command_builtin(words: &[&str], mut index: usize) -> Option<usize> {
    while let Some(&flag) = words.get(index) {
        if !flag.starts_with('-') {
            break;
        }
        if matches!(flag, "-v" | "-V") {
            return None;
        }
        index += 1;
    }
    Some(index)
}

/// Advance past a package runner such as `npx` or `yarn exec` and its flags.
fn skip_package_runner(words: &[&str], index: usize) -> usize {
    let next = match words.get(index).copied() {
        Some("npx" | "bunx" | "pnpx") => index + 1,
        Some("pnpm" | "yarn") => {
            if matches!(words.get(index + 1).copied(), Some("exec" | "dlx")) {
                index + 2
            } else {
                index + 1
            }
        }
        Some("npm" | "bun") if matches!(words.get(index + 1).copied(), Some("exec" | "x")) => {
            index + 2
        }
        _ => return index,
    };
    let mut cursor = next;
    while words.get(cursor).is_some_and(|word| word.starts_with('-')) {
        cursor += 1;
    }
    cursor
}

fn is_env_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, value)| {
        !name.is_empty()
            && !value.starts_with('(')
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

fn unquote_word(word: &str) -> &str {
    let Some(quote) = word.chars().next().filter(|ch| matches!(ch, '\'' | '"')) else {
        return word;
    };
    word.strip_prefix(quote)
        .and_then(|rest| rest.strip_suffix(quote))
        .filter(|inner| !inner.contains(quote))
        .unwrap_or(word)
}

fn is_fallow_launcher(token: &str) -> bool {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let stem = name.rsplit_once('.').map_or(name, |(stem, ext)| {
        if ["exe", "cmd", "ps1"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
        {
            stem
        } else {
            name
        }
    });
    stem == "fallow" || name.starts_with("fallow@")
}
