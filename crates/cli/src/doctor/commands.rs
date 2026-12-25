//! Check command lines in project files that Fallow can install.
use std::path::Path;

use crate::migrate::v4::invocations::rewrite_command;
use crate::{init, setup_hooks};
use fallow_output::{
    DoctorCheck, DoctorCheckCategory, DoctorCheckId, DoctorCheckStatus, DoctorRemediation,
};

pub(super) fn read(root: &Path, path: &str) -> Option<String> {
    fallow_io::read_guard::read_to_string_inside(root, &root.join(path), 1024 * 1024).ok()
}

fn inspect(
    checks: &mut Vec<DoctorCheck>,
    path: &str,
    command: &str,
    repair: Option<&str>,
    wrapper: Option<&str>,
) {
    let command = command.trim();
    let result = rewrite_command(command);
    let suggestion = match result.text {
        Some(new) => {
            let before = restore_wrapper(command, wrapper);
            let after = restore_wrapper(&new, wrapper);
            format!("Replace `{before}` with `{after}`.")
        }
        None if !result.skipped.is_empty() => {
            let joined = result.skipped.join(". ");
            match wrapper {
                Some(name) => joined.replace("`fallow ", &format!("`{name} ")),
                None => joined,
            }
        }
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

fn restore_wrapper(text: &str, wrapper: Option<&str>) -> String {
    match wrapper {
        Some(name) => text
            .strip_prefix("fallow ")
            .map_or_else(|| text.to_owned(), |rest| format!("{name} {rest}")),
        None => text.to_owned(),
    }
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
                    inspect(checks, path, part, Some("fallow setup agent install"), None);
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
            inspect(checks, path, command, None, None);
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
            for invocation in extract_fallow_invocations(line) {
                inspect(
                    checks,
                    path,
                    &invocation.normalized,
                    Some(repair),
                    invocation.wrapper,
                );
            }
        }
    }
}

struct HookInvocation {
    /// Command slice starting at the package runner or `fallow` launcher, with
    /// leading shell keywords and environment assignments removed and
    /// `run_fallow` normalized to `fallow`.
    normalized: String,
    /// Original wrapper name when the hook invoked `run_fallow`.
    wrapper: Option<&'static str>,
}

/// Extract simple shell commands on `line` that invoke `fallow` or `run_fallow`
/// in command position. Comments, quoted strings, variable assignments, array
/// literals, and helper arguments are ignored.
fn extract_fallow_invocations(line: &str) -> Vec<HookInvocation> {
    split_simple_commands(line)
        .into_iter()
        .filter_map(extract_hook_invocation)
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

/// Split one simple shell command into `(byte_offset, word)` pairs while
/// keeping quoted parts intact.
pub(super) fn shell_words(command: &str) -> Vec<(usize, &str)> {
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
                words.push((start, &command[start..index]));
            }
            continue;
        }
        word_start.get_or_insert(index);
    }
    if let Some(start) = word_start {
        words.push((start, &command[start..]));
    }
    words
}

/// Build a [`HookInvocation`] when `command` invokes `fallow` or `run_fallow`
/// with arguments in command position. Leading shell keywords and environment
/// assignments are stripped from the returned command text.
fn extract_hook_invocation(command: &str) -> Option<HookInvocation> {
    let words = shell_words(command);
    let command_start = skip_shell_prefixes(&words)?;
    let launcher_index = skip_package_runner(&words, command_start);
    let &(launcher_offset, launcher) = words.get(launcher_index)?;
    let unquoted = unquote_word(launcher);
    let wrapper =
        (launcher_index == command_start && unquoted == "run_fallow").then_some("run_fallow");
    if wrapper.is_none() && !is_fallow_launcher(unquoted) {
        return None;
    }
    let args = &words[launcher_index + 1..];
    if args.is_empty()
        || args
            .iter()
            .all(|(_, arg)| matches!(*arg, "--" | "\"$@\"" | "$@" | "\"$*\"" | "$*"))
    {
        return None;
    }
    let normalized = if wrapper.is_some() {
        let rest = &command[launcher_offset + launcher.len()..];
        format!("fallow{rest}")
    } else {
        let start_offset = words[command_start].0;
        command[start_offset..].to_owned()
    };
    Some(HookInvocation {
        normalized,
        wrapper,
    })
}

/// Skip leading shell keywords, environment assignments, `env` prefixes, and
/// `command` flags. Return `None` for `command -v` and `command -V` lookups.
pub(super) fn skip_shell_prefixes(words: &[(usize, &str)]) -> Option<usize> {
    let mut index = 0;
    while let Some(&(_, word)) = words.get(index) {
        if matches!(
            word,
            "exec" | "time" | "if" | "then" | "elif" | "else" | "do" | "!"
        ) || is_env_assignment(word)
        {
            index += 1;
        } else if word == "command" {
            index = skip_command_builtin(words, index + 1)?;
        } else if word == "env" {
            index = skip_env_builtin(words, index + 1);
        } else {
            break;
        }
    }
    Some(index)
}

fn skip_command_builtin(words: &[(usize, &str)], mut index: usize) -> Option<usize> {
    while let Some(&(_, flag)) = words.get(index) {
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

fn skip_env_builtin(words: &[(usize, &str)], mut index: usize) -> usize {
    while let Some(&(_, word)) = words.get(index) {
        if word == "--" {
            index += 1;
            break;
        }
        if matches!(
            word,
            "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string"
        ) {
            index += 2;
        } else if word.starts_with('-') || is_env_assignment(word) {
            index += 1;
        } else {
            break;
        }
    }
    index
}

/// Advance past a package runner such as `npx` or `yarn exec` and its flags.
pub(super) fn skip_package_runner(words: &[(usize, &str)], index: usize) -> usize {
    let next = match words.get(index).map(|&(_, word)| word) {
        Some("npx" | "bunx" | "pnpx") => index + 1,
        Some("pnpm" | "yarn") => {
            if matches!(
                words.get(index + 1).map(|&(_, word)| word),
                Some("exec" | "dlx")
            ) {
                index + 2
            } else {
                index + 1
            }
        }
        Some("npm" | "bun")
            if matches!(
                words.get(index + 1).map(|&(_, word)| word),
                Some("exec" | "x")
            ) =>
        {
            index + 2
        }
        _ => return index,
    };
    let mut cursor = next;
    while words
        .get(cursor)
        .is_some_and(|(_, word)| word.starts_with('-'))
    {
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

pub(super) fn unquote_word(word: &str) -> &str {
    let Some(quote) = word.chars().next().filter(|ch| matches!(ch, '\'' | '"')) else {
        return word;
    };
    word.strip_prefix(quote)
        .and_then(|rest| rest.strip_suffix(quote))
        .filter(|inner| !inner.contains(quote))
        .unwrap_or(word)
}

pub(super) fn is_fallow_launcher(token: &str) -> bool {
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
