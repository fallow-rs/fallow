//! Project files that can run Fallow and that the migration does not edit:
//! shell scripts, Makefiles and other CI configurations.

use super::super::health_gates::HealthGateOptions;
use super::super::invocations::{command_notes, rewrite_command_for_migration};
use super::threshold_notes::script_threshold;
use super::{Disabled, Requests, manual_note, manual_replacements};

/// Folders that hold no hand-written command of the project.
const SKIPPED_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    "coverage",
    "vendor",
    ".fallow",
    ".next",
    ".turbo",
];

/// The lines of other project files that run Fallow with a v3 selection
/// flag. The migration lists them and changes none.
pub(super) fn other_files(
    root: &std::path::Path,
    candidates: Vec<std::path::PathBuf>,
    handled: &rustc_hash::FxHashSet<std::path::PathBuf>,
    disabled: &Disabled,
    gates: HealthGateOptions,
    shared: &mut super::super::config_paths::SharedConfigs,
) -> Result<Vec<(std::path::PathBuf, usize, String)>, String> {
    let mut found = Vec::new();
    for path in candidates {
        if !handled.contains(&path) {
            let Ok(source) = fallow_io::read_guard::read_to_string_inside(root, &path, 1024 * 1024)
            else {
                continue;
            };
            if !source.contains("fallow") || source.contains('\0') {
                continue;
            }
            if disabled.needs_check() {
                let mut requests = Requests::default();
                requests.script(&source);
                disabled.check(path.strip_prefix(root).unwrap_or(&path), requests)?;
            }
            for (line, note) in shared.source_notes(root, &path, &source) {
                found.push((path.clone(), line, note));
            }
            for (line, suggestion) in old_selection_lines_for_path(&path, &source, gates) {
                found.push((path.clone(), line, suggestion));
            }
            // A document explains a command and does not gate a build.
            if !path
                .extension()
                .is_some_and(|ext| ext == "md" || ext == "mdx")
            {
                let notes = command_notes::file_notes(&source, has_blocks(&path));
                found.extend(
                    notes
                        .into_iter()
                        .map(|(line, note)| (path.clone(), line, note)),
                );
            }
        }
    }
    found.sort();
    Ok(found)
}

fn has_blocks(path: &std::path::Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("makefile")
            || name.eq_ignore_ascii_case("gnumakefile")
            || name.eq_ignore_ascii_case("justfile")
    }) || path
        .extension()
        .is_some_and(|ext| ext == "mk" || ext == "yml" || ext == "yaml")
}

const ROOT_TASK_RUNNERS: &[&str] = &["mise.toml", ".mise.toml", "justfile", "Justfile"];

/// Project files can run Fallow from scripts with any name or extension.
pub(super) fn command_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files: Vec<std::path::PathBuf> = ignore::WalkBuilder::new(root)
        .hidden(false)
        .parents(false)
        .git_global(false)
        .require_git(false)
        .filter_entry(|entry| {
            entry.depth() == 0 || !SKIPPED_DIRS.iter().any(|name| entry.file_name() == *name)
        })
        .build()
        .filter_map(Result::ok)
        .filter(|entry| {
            !entry.path_is_symlink() && entry.metadata().is_ok_and(|meta| meta.is_file())
        })
        .map(ignore::DirEntry::into_path)
        .collect();
    for name in ROOT_TASK_RUNNERS {
        let candidate = root.join(name);
        if !files.contains(&candidate)
            && std::fs::symlink_metadata(&candidate)
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
        {
            files.push(candidate);
        }
    }
    files
}

fn is_mise_toml(path: &std::path::Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "mise.toml" || name == ".mise.toml")
}

fn is_justfile(path: &std::path::Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("justfile"))
}

fn strip_just_prefix(line: &str) -> &str {
    line.trim_start().trim_start_matches(['@', '-'])
}

/// Extract quoted TOML string literals on a single line that mention `fallow`.
fn toml_quoted_commands(line: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            i += 1;
            continue;
        }
        i += 1;
        let mut content = String::new();
        while i < bytes.len() {
            if quote == b'"' && bytes[i] == b'\\' && i + 1 < bytes.len() {
                let next = bytes[i + 1];
                content.push(match next {
                    b'n' => '\n',
                    b't' => '\t',
                    b'r' => '\r',
                    other => other as char,
                });
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                i += 1;
                break;
            }
            let ch = line[i..].chars().next().unwrap_or_default();
            content.push(ch);
            i += ch.len_utf8();
        }
        if content.contains("fallow") {
            commands.push(content);
        }
    }
    commands
}

fn line_notices(candidate: &str, continuation: &str, gates: HealthGateOptions) -> Vec<String> {
    let rewrite = rewrite_command_for_migration(candidate, gates.preserve);
    let suggestion = rewrite
        .text
        .map(|text| format!("Use `{}`.", text.trim()))
        .or_else(|| {
            (!rewrite.skipped.is_empty())
                .then(|| manual_note(&rewrite.skipped.join(". "), candidate))
        })
        .or_else(|| {
            if !candidate.contains("--") {
                return None;
            }
            let hints = manual_replacements(candidate);
            (!hints.is_empty()).then_some(hints)
        });
    let mut notices = rewrite.notices;
    notices.extend(script_threshold(continuation, gates));
    notices.extend(suggestion);
    notices
}

fn old_selection_lines_for_path(
    path: &std::path::Path,
    source: &str,
    gates: HealthGateOptions,
) -> Vec<(usize, String)> {
    let mise = is_mise_toml(path);
    let just = is_justfile(path);
    let lines: Vec<&str> = source.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            if !line.contains("fallow") {
                return None;
            }
            let end = lines[index..]
                .iter()
                .position(|line| !line.trim_end().ends_with('\\'))
                .map_or(lines.len(), |count| index + count + 1);
            let continuation = lines[index..end].join("\n");
            let candidate = if just { strip_just_prefix(line) } else { line };
            let mut notices = line_notices(candidate, &continuation, gates);
            if notices.is_empty() && mise {
                for quoted in toml_quoted_commands(line) {
                    notices.extend(line_notices(&quoted, &quoted, gates));
                }
            }
            (!notices.is_empty()).then(|| (index + 1, notices.join(" ")))
        })
        .collect()
}

/// The 1-based lines of a file that run Fallow with a v3 selection flag or an
/// affected v3 advisory health invocation.
#[cfg(test)]
pub(super) fn old_selection_lines(source: &str, gates: HealthGateOptions) -> Vec<(usize, String)> {
    old_selection_lines_for_path(std::path::Path::new("script.sh"), source, gates)
}
