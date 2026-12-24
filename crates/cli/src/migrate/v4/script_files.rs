//! Project files that can run Fallow and that the migration does not edit:
//! shell scripts, Makefiles and other CI configurations.

use super::super::health_gates::HealthGateOptions;
use super::super::invocations::{
    bare_duplication_override_notes, command_notes, quoted_commands, rewrite_command_for_migration,
};
use super::gate_calls::DataValues;
use super::threshold_notes::script_threshold;
use super::{
    Disabled, Requests, manual_note, manual_replacements, path_replacements, removed_inputs,
    string_end, support, unused_inputs,
};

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

/// Files that name the `fallow` package or a path and never run a command.
/// Their names and extensions do not tell them apart from a file with commands.
const DATA_FILES: &[&str] = &["package-lock.json", "npm-shrinkwrap.json", "CODEOWNERS"];

/// The lines of other project files that run Fallow with a v3 selection
/// flag. The migration lists them and changes none.
pub(super) fn other_files(
    root: &std::path::Path,
    candidates: Vec<std::path::PathBuf>,
    handled: &rustc_hash::FxHashSet<std::path::PathBuf>,
    disabled: &Disabled,
    gates: HealthGateOptions,
    plan: &mut super::super::files::Plan,
) -> Result<Vec<(std::path::PathBuf, usize, String)>, String> {
    let mut found = Vec::new();
    let mut managed: Vec<std::path::PathBuf> = Vec::new();
    for path in candidates
        .into_iter()
        .filter(|path| !handled.contains(path))
    {
        let Ok(source) = fallow_io::read_guard::read_to_string_inside(root, &path, 1024 * 1024)
        else {
            continue;
        };
        if !source.contains("fallow") || source.contains('\0') {
            continue;
        }
        if support::is_managed_agent_file(root, &path, &source) {
            managed.push(path);
            continue;
        }
        if is_saved_report(&path, &source) {
            continue;
        }
        if disabled.needs_check() {
            let mut requests = Requests::default();
            requests.script(&source);
            disabled.check(path.strip_prefix(root).unwrap_or(&path), requests)?;
        }
        plan.commands.extend(super::gate_commands::of_other_file(
            &super::display_path(root, &path),
            &path,
            &source,
        ));
        let mut notes = plan.shared.source_notes(root, &path, &source);
        notes.extend(file_notes(&path, &source, gates));
        found.extend(
            notes
                .into_iter()
                .map(|(line, note)| (path.clone(), line, note)),
        );
    }
    found.sort();
    managed.sort();
    if let Some(first) = managed.into_iter().next() {
        found.push((first, 1, MANAGED_FILES_NOTE.to_owned()));
    }
    Ok(found)
}

/// Whether a file is the saved JSON output of a Fallow command. Its
/// `next_steps` and descriptions name commands that nothing runs.
fn is_saved_report(path: &std::path::Path, source: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Report {
        #[serde(rename = "kind")]
        _kind: String,
        schema_version: serde_json::Value,
        elapsed_ms: Option<u64>,
        protocol_version: Option<u64>,
    }
    path.extension().is_some_and(|ext| ext == "json")
        && serde_json::from_str::<Report>(source).is_ok_and(|report| {
            (report.schema_version.is_u64() || report.schema_version.is_string())
                && (report.elapsed_ms.is_some() || report.protocol_version.is_some())
        })
}

/// The notes for the commands and the inputs in one file.
fn file_notes(
    path: &std::path::Path,
    source: &str,
    gates: HealthGateOptions,
) -> Vec<(usize, String)> {
    let mut notes = old_selection_lines_for_path(path, source, gates);
    notes.extend(wrapper_input_notes(path, source));
    // A document explains a command and does not gate a build.
    if !path
        .extension()
        .is_some_and(|ext| ext == "md" || ext == "mdx")
    {
        notes.extend(command_notes::file_notes(source, has_blocks(path)));
    }
    notes
}

/// One note stands for all files that the next install replaces.
const MANAGED_FILES_NOTE: &str = "Fallow writes this file and the other Fallow agent files. Run `fallow setup agent install` to update them.";

/// The removed and unused wrapper inputs of a composite action, a reusable pipeline or
/// another YAML file that the migration does not edit.
fn wrapper_input_notes(path: &std::path::Path, source: &str) -> Vec<(usize, String)> {
    if path
        .extension()
        .is_none_or(|ext| ext != "yml" && ext != "yaml")
    {
        return Vec::new();
    }
    let Ok(document) = support::yaml::parse_with_locations(source) else {
        return Vec::new();
    };
    [
        removed_inputs::Wrapper::Action,
        removed_inputs::Wrapper::GitLab,
    ]
    .into_iter()
    .flat_map(|wrapper| removed_inputs::find(source, document.root(), wrapper))
    .map(removed_inputs::Found::into_note)
    .chain(unused_inputs::action_notes(source, document.root()))
    .chain(unused_inputs::pipeline_notes(source, document.root()))
    .collect()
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

fn is_root_task_runner_name(name: &str) -> bool {
    matches!(name, "mise.toml" | ".mise.toml") || name.eq_ignore_ascii_case("justfile")
}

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
            !DATA_FILES.iter().any(|name| entry.file_name() == *name)
                && !entry.path_is_symlink()
                && entry.metadata().is_ok_and(|meta| meta.is_file())
        })
        .map(ignore::DirEntry::into_path)
        .collect();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.filter_map(Result::ok) {
            let file_name = entry.file_name();
            if !file_name.to_str().is_some_and(is_root_task_runner_name) {
                continue;
            }
            let candidate = entry.path();
            if !files.contains(&candidate)
                && std::fs::symlink_metadata(&candidate)
                    .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
            {
                files.push(candidate);
            }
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

/// Extract `(1-based line, command)` pairs from task-runner files (`mise.toml`
/// and `justfile`) so both flag-rewrite notices and `--config`/`--root`
/// discovery share the same comment-aware parser.
pub(in super::super) fn task_runner_commands(
    path: &std::path::Path,
    source: &str,
) -> Option<Vec<(usize, String)>> {
    if is_justfile(path) {
        Some(justfile_commands(source))
    } else if is_mise_toml(path) {
        Some(mise_toml_commands(source))
    } else {
        None
    }
}

fn justfile_commands(source: &str) -> Vec<(usize, String)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut commands = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let end = lines[index..]
            .iter()
            .position(|entry| !entry.trim_end().ends_with('\\'))
            .map_or(lines.len(), |count| index + count + 1);
        let command = if end == index + 1 {
            strip_just_prefix(line).to_owned()
        } else {
            let mut joined = strip_just_prefix(line).to_owned();
            for cont in &lines[index + 1..end] {
                joined.push('\n');
                joined.push_str(cont);
            }
            joined
        };
        commands.push((index + 1, command));
    }
    commands
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MiseSection {
    Other,
    TasksRoot,
    TaskSubtable,
}

#[derive(Clone, Copy)]
struct TomlMultiline {
    delimiter: &'static str,
    is_run: bool,
}

#[derive(Default)]
struct MiseParser {
    section: Option<MiseSection>,
    multiline: Option<TomlMultiline>,
    in_run_array: bool,
    out: Vec<(usize, String)>,
}

impl MiseParser {
    fn parse(source: &str) -> Vec<(usize, String)> {
        let mut parser = Self::default();
        for (index, raw_line) in source.lines().enumerate() {
            parser.process_line(index + 1, raw_line);
        }
        parser.out
    }

    fn process_line(&mut self, line_no: usize, raw_line: &str) {
        if let Some(state) = self.multiline {
            self.consume_multiline(line_no, raw_line, state);
            return;
        }
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return;
        }
        if self.in_run_array {
            self.consume_run_array_line(line_no, trimmed);
            return;
        }
        if let Some(next_section) = parse_mise_section(trimmed) {
            self.section = Some(next_section);
            return;
        }
        if let Some((key, rhs)) = split_toml_assignment(trimmed) {
            self.handle_assignment(line_no, key.trim(), rhs.trim_start());
        }
    }

    fn consume_multiline(&mut self, line_no: usize, raw_line: &str, state: TomlMultiline) {
        let body = if let Some((before, _)) = raw_line.split_once(state.delimiter) {
            self.multiline = None;
            before
        } else {
            raw_line
        };
        if state.is_run {
            self.push_non_comment(line_no, body);
        }
    }

    fn consume_run_array_line(&mut self, line_no: usize, trimmed: &str) {
        let code = strip_toml_comment(trimmed);
        for cmd in extract_toml_strings(code) {
            self.out.push((line_no, cmd));
        }
        if find_unquoted_byte(code, b']').is_some() {
            self.in_run_array = false;
        }
    }

    fn handle_assignment(&mut self, line_no: usize, key: &str, rhs: &str) {
        match self.section {
            Some(MiseSection::TaskSubtable) if key == "run" => {
                self.collect_run_value(rhs, line_no);
            }
            Some(MiseSection::TasksRoot) => {
                let target = if rhs.starts_with('{') {
                    inline_table_run_rhs(rhs)
                } else {
                    Some(rhs)
                };
                if let Some(run_rhs) = target {
                    self.collect_run_value(run_rhs, line_no);
                }
            }
            _ => track_non_run_multiline(rhs, &mut self.multiline),
        }
    }

    fn collect_run_value(&mut self, rhs: &str, line_no: usize) {
        let rhs = rhs.trim_start();
        if self.try_start_multiline_run(rhs, line_no) {
            return;
        }
        let code = strip_toml_comment(rhs);
        for cmd in extract_toml_strings(code) {
            self.out.push((line_no, cmd));
        }
        if code.starts_with('[') && find_unquoted_byte(code, b']').is_none() {
            self.in_run_array = true;
        }
    }

    fn try_start_multiline_run(&mut self, rhs: &str, line_no: usize) -> bool {
        for delimiter in ["\"\"\"", "'''"] {
            let Some(rest) = rhs.strip_prefix(delimiter) else {
                continue;
            };
            if let Some((inline, _)) = rest.split_once(delimiter) {
                self.push_non_comment(line_no, inline);
            } else {
                self.push_non_comment(line_no, rest);
                self.multiline = Some(TomlMultiline {
                    delimiter,
                    is_run: true,
                });
            }
            return true;
        }
        false
    }

    fn push_non_comment(&mut self, line_no: usize, text: &str) {
        let trimmed = text.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            self.out.push((line_no, trimmed.to_owned()));
        }
    }
}

fn mise_toml_commands(source: &str) -> Vec<(usize, String)> {
    MiseParser::parse(source)
}

fn parse_mise_section(trimmed: &str) -> Option<MiseSection> {
    if !trimmed.starts_with('[') {
        return None;
    }
    let header = strip_toml_comment(trimmed).trim();
    let inner = header
        .strip_prefix("[[")
        .and_then(|rest| rest.strip_suffix("]]"))
        .or_else(|| {
            header
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
        })?
        .trim();
    if inner == "tasks" {
        Some(MiseSection::TasksRoot)
    } else if inner.starts_with("tasks.") {
        Some(MiseSection::TaskSubtable)
    } else {
        Some(MiseSection::Other)
    }
}

fn track_non_run_multiline(rhs: &str, multiline: &mut Option<TomlMultiline>) {
    for delimiter in ["\"\"\"", "'''"] {
        if let Some(rest) = rhs.strip_prefix(delimiter)
            && !rest.contains(delimiter)
        {
            *multiline = Some(TomlMultiline {
                delimiter,
                is_run: false,
            });
            return;
        }
    }
}

/// Step past one byte in a TOML line, tracking open quotes and escapes.
/// Returns `(next_index, is_unquoted)`.
fn step_toml_quote(bytes: &[u8], i: usize, quote: &mut Option<u8>) -> (usize, bool) {
    let b = bytes[i];
    if let Some(q) = *quote {
        if q == b'"' && b == b'\\' && i + 1 < bytes.len() {
            return (i + 2, false);
        }
        if b == q {
            *quote = None;
        }
        return (i + 1, false);
    }
    if b == b'"' || b == b'\'' {
        *quote = Some(b);
        return (i + 1, false);
    }
    (i + 1, true)
}

fn find_unquoted_byte(slice: &str, target: u8) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut quote = None;
    let mut i = 0;
    while i < bytes.len() {
        let (next, unquoted) = step_toml_quote(bytes, i, &mut quote);
        if unquoted && bytes[i] == target {
            return Some(i);
        }
        i = next;
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    find_unquoted_byte(line, b'#').map_or(line, |idx| &line[..idx])
}

fn split_toml_assignment(line: &str) -> Option<(&str, &str)> {
    let idx = find_unquoted_byte(line, b'=')?;
    Some((&line[..idx], &line[idx + 1..]))
}

fn inline_table_entries(inner: &str) -> Vec<&str> {
    let bytes = inner.as_bytes();
    let mut entries = Vec::new();
    let mut start = 0;
    let mut quote = None;
    let mut depth: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        let (next, unquoted) = step_toml_quote(bytes, i, &mut quote);
        if unquoted {
            match bytes[i] {
                b'[' => depth += 1,
                b']' => depth = depth.saturating_sub(1),
                b',' if depth == 0 => {
                    entries.push(&inner[start..i]);
                    start = next;
                }
                _ => {}
            }
        }
        i = next;
    }
    entries.push(&inner[start..]);
    entries
}

fn inline_table_run_rhs(rhs: &str) -> Option<&str> {
    let code = strip_toml_comment(rhs).trim();
    let inner = code.strip_prefix('{')?.strip_suffix('}').unwrap_or(code);
    inline_table_entries(inner).into_iter().find_map(|entry| {
        let (key, value) = split_toml_assignment(entry)?;
        (key.trim() == "run").then(|| value.trim())
    })
}

/// Extract quoted TOML string literals from a comment-stripped slice.
fn extract_toml_strings(slice: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let bytes = slice.as_bytes();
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
            let ch = slice[i..].chars().next().unwrap_or_default();
            content.push(ch);
            i += ch.len_utf8();
        }
        if !content.is_empty() {
            strings.push(content);
        }
    }
    strings
}

fn line_notices(candidate: &str, continuation: &str, gates: HealthGateOptions) -> Vec<String> {
    let rewrite = rewrite_command_for_migration(candidate, gates);
    let suggestion = rewrite
        .text
        .map(|text| format!("Use `{}`.", text.trim()))
        .or_else(|| {
            (!rewrite.skipped.is_empty())
                .then(|| manual_note(&rewrite.skipped.join(". "), candidate))
        })
        .or_else(|| {
            let hints = if candidate.contains("--") {
                manual_replacements(candidate, false)
            } else if quoted_commands::code_spans(candidate).next().is_some() {
                path_replacements(candidate).join(" ")
            } else {
                String::new()
            };
            (!hints.is_empty()).then_some(hints)
        })
        .or_else(|| quoted_commands::argument_list_note(candidate));
    let mut notices = rewrite.notices;
    notices.extend(script_threshold(continuation, gates));
    notices.extend(bare_duplication_override_notes(continuation));
    notices.extend(suggestion);
    notices
}

/// The notes for the string values on one line of a JSON file, such as the
/// `command` of a hook in an agent settings file.
fn json_notices(line: &str, gates: HealthGateOptions) -> Vec<String> {
    let bytes = line.as_bytes();
    let mut notices = Vec::new();
    let mut index = 0;
    let mut key = "";
    while index < bytes.len() {
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        let end = string_end(bytes, index);
        let is_key = line
            .get(end..)
            .is_some_and(|rest| rest.trim_start().starts_with(':'));
        if is_key {
            key = line.get(index..end).unwrap_or_default();
        } else if let Some(text) = line
            .get(index..end)
            .filter(|text| text.contains("fallow"))
            .and_then(|text| serde_json::from_str::<String>(text).ok())
            .filter(|text| key == "\"command\"" || quoted_commands::can_run_fallow(text))
        {
            for notice in line_notices(&text, &text, gates) {
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
            }
        }
        index = end;
    }
    notices
}

/// The JSON keys with a text for a person.
const TEXT_KEYS: &[&str] = &["\"description\"", "\"message\"", "\"title\""];

/// A line of a JSON file without the texts for a person. A task can have the
/// name of such a text, so `is_command` tells whether a command starts at a
/// position of the line.
fn without_texts(line: &str, is_command: impl Fn(usize) -> bool) -> std::borrow::Cow<'_, str> {
    if !TEXT_KEYS.iter().any(|key| line.contains(key)) {
        return line.into();
    }
    let bytes = line.as_bytes();
    let mut kept = String::with_capacity(line.len());
    let (mut index, mut from) = (0, 0);
    let mut is_text = false;
    while index < bytes.len() {
        if bytes[index] != b'"' {
            // The text comes directly after its key.
            is_text &= bytes[index] == b':' || bytes[index].is_ascii_whitespace();
            index += 1;
            continue;
        }
        let end = string_end(bytes, index).min(bytes.len());
        if is_text && !is_command(index) {
            kept.push_str(&line[from..index]);
            kept.push_str("\"\"");
            from = end;
        }
        is_text = !is_text
            && TEXT_KEYS.contains(&&line[index..end])
            && line[end..].trim_start().starts_with(':');
        index = end;
    }
    kept.push_str(&line[from..]);
    kept.into()
}

fn old_selection_lines_for_path(
    path: &std::path::Path,
    source: &str,
    gates: HealthGateOptions,
) -> Vec<(usize, String)> {
    if let Some(commands) = task_runner_commands(path, source) {
        let mut results: Vec<(usize, String)> = Vec::new();
        for (line_no, command) in commands {
            if !command.contains("fallow") {
                continue;
            }
            let notices = line_notices(&command, &command, gates);
            if !notices.is_empty() {
                let joined = notices.join(" ");
                if let Some((_, existing)) = results.last_mut().filter(|(ln, _)| *ln == line_no) {
                    existing.push(' ');
                    existing.push_str(&joined);
                } else {
                    results.push((line_no, joined));
                }
            }
        }
        return results;
    }
    let json = path
        .extension()
        .is_some_and(|ext| ext == "json" || ext == "jsonc" || ext == "json5");
    let values = json.then(|| DataValues::parse(source)).flatten();
    let lines: Vec<&str> = source.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            if !line.contains("fallow") {
                return None;
            }
            let notices = if json {
                let line = without_texts(line, |column| {
                    values
                        .as_ref()
                        .is_some_and(|values| values.is_command(index, column))
                });
                let notices = json_notices(&line, gates);
                if notices.is_empty() && line.contains("fallow") {
                    line_notices(&line, &line, gates)
                } else {
                    notices
                }
            } else {
                let end = lines[index..]
                    .iter()
                    .position(|line| !line.trim_end().ends_with('\\'))
                    .map_or(lines.len(), |count| index + count + 1);
                line_notices(line, &lines[index..end].join("\n"), gates)
            };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_files_reports_single_justfile_without_case_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::write(
            root.join("justfile"),
            "lint:\n\tfallow check --unused-files\n",
        )
        .unwrap();

        let files = command_files(&root);
        let justfiles: Vec<_> = files
            .iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("justfile"))
            })
            .collect();
        assert_eq!(
            justfiles,
            vec![&root.join("justfile")],
            "expected a single justfile entry, got: {justfiles:?}"
        );
    }

    #[test]
    fn command_files_keeps_gitignored_root_task_runner_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join(".gitignore"), "justfile\nmise.toml\n").unwrap();
        std::fs::write(
            root.join("justfile"),
            "lint:\n\tfallow check --unused-files\n",
        )
        .unwrap();
        std::fs::write(
            root.join("mise.toml"),
            "[tasks]\nlint = \"fallow check --unused-files\"\n",
        )
        .unwrap();

        let files = command_files(&root);
        let justfiles: Vec<_> = files
            .iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("justfile"))
            })
            .collect();
        assert_eq!(justfiles, vec![&root.join("justfile")]);
        assert!(files.contains(&root.join("mise.toml")));
    }

    #[test]
    fn command_files_keeps_gitignored_uppercase_justfile_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join(".gitignore"), "JUSTFILE\n").unwrap();
        std::fs::write(root.join("JUSTFILE"), "lint:\n\t@fallow dupes\n").unwrap();

        let files = command_files(&root);
        let justfiles: Vec<_> = files
            .iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("justfile"))
            })
            .collect();
        assert_eq!(
            justfiles,
            vec![&root.join("JUSTFILE")],
            "expected gitignored JUSTFILE once, got: {justfiles:?}"
        );
    }

    #[test]
    fn agent_hook_settings_report_removed_commands() {
        for (path, line) in [
            (
                ".claude/settings.json",
                r#"{"type": "command", "command": "fallow check --format json"}"#,
            ),
            (".codex/hooks.json", r#"{"command": "npx fallow dupes"}"#),
            (
                ".cursor/hooks.json",
                r#"{"command": "sh -c \"fallow check\""}"#,
            ),
            (
                ".lintstagedrc.json",
                r#"{"*.ts": ["eslint", "fallow check"]}"#,
            ),
        ] {
            let notes = old_selection_lines_for_path(
                std::path::Path::new(path),
                line,
                HealthGateOptions::default(),
            );
            assert_eq!(notes.len(), 1, "{path}: {notes:?}");
            assert!(
                notes[0].1.contains("fallow dead-code")
                    || notes[0].1.contains("fallow duplication"),
                "{path}: {notes:?}"
            );
        }
    }

    #[test]
    fn a_json_message_about_fallow_gets_no_note() {
        for line in [
            r#"  "statusMessage": "Checking fallow agent command guard...","#,
            r#"  "description": "Add \"fallow\" to ignoreDependencies in fallow config""#,
            r#"  "note": "Add \"react\" to ignoreDependencies in fallow config""#,
            r#"  "title": "Run `fallow check --unused-files`""#,
        ] {
            assert!(
                old_selection_lines_for_path(
                    std::path::Path::new("report.json"),
                    line,
                    HealthGateOptions::default()
                )
                .is_empty(),
                "{line}"
            );
        }
    }

    #[test]
    fn a_task_with_the_name_of_a_text_keeps_its_note() {
        let source = r#"{
  "tasks": {
    "title": "fallow dupes",
    "lint": { "description": "fallow dupes" }
  }
}"#;
        let path = std::path::Path::new("deno.json");
        let notes = old_selection_lines_for_path(path, source, HealthGateOptions::default());
        assert!(matches!(notes.as_slice(), [(3, _)]), "{notes:?}");
    }

    #[test]
    fn only_the_values_of_a_fallow_report_identify_it() {
        for (fields, expected) in [
            (r#""schema_version": 1, "protocol_version": 1"#, true),
            (r#""schema_version": "2", "elapsed_ms": 5"#, true),
            (r#""schema_version": 1"#, false),
            (
                r#""schema_version": 1, "protocol_version": "http/1.1""#,
                false,
            ),
            (r#""schema_version": {}, "protocol_version": 1"#, false),
            (r#""schema_version": 1, "elapsed_ms": false"#, false),
        ] {
            let source = format!(r#"{{"kind": "audit", {fields}}}"#);
            let path = std::path::Path::new("report.json");
            assert_eq!(is_saved_report(path, &source), expected, "{source}");
        }
    }

    #[test]
    fn a_view_flag_belongs_to_the_command_path() {
        for (line, expected) in [
            (
                "Run `fallow list --boundaries --format json`.",
                "Use `fallow project boundaries`.",
            ),
            ("- Use `fallow dupes` first.", "Use `fallow duplication`."),
            (
                "See `fallow review --base main`.",
                "Use `fallow audit --brief`.",
            ),
        ] {
            assert_eq!(
                old_selection_lines(line, HealthGateOptions::default()),
                vec![(1, expected.to_owned())],
                "{line}"
            );
        }
        let prose = "The fallow config file and `fallow dead-code` stay.";
        assert!(old_selection_lines(prose, HealthGateOptions::default()).is_empty());
    }
}
