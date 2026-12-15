//! Apply the invocation rewrite to the project files that run Fallow:
//! `package.json` scripts, GitHub workflows and `.gitlab-ci.yml`.

use super::files::{Edit, Plan};
use super::invocations::{Command, analysis_list, rewrite_command, rule_list};
use super::yaml_commands::{Found, command_spans};

/// Add the rewrites of the project files to the plan.
pub(super) fn add(plan: &mut Plan) -> Result<(), String> {
    let root = plan.root.clone();
    let mut targets: Vec<(std::path::PathBuf, Kind)> = Vec::new();
    targets.push((root.join("package.json"), Kind::PackageJson));
    targets.push((root.join(".gitlab-ci.yml"), Kind::GitLab));
    if let Ok(entries) = std::fs::read_dir(root.join(".github/workflows")) {
        let mut workflows: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext == "yml" || ext == "yaml")
            })
            .collect();
        workflows.sort();
        targets.extend(workflows.into_iter().map(|path| (path, Kind::Workflow)));
    }
    let mut changed = false;
    for (path, kind) in targets {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let display = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            plan.notes.push(format!(
                "{display}: left unchanged. The file is a symbolic link. Check its target by hand."
            ));
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let mut edit = Edit::read(&root, &path)?;
        let mut notes = Vec::new();
        let after = match kind {
            Kind::PackageJson => package_json(&edit.before, &mut notes),
            Kind::Workflow => workflow(&edit.before, &mut notes),
            Kind::GitLab => gitlab(&edit.before, &mut notes),
        };
        let display = edit.path.to_string_lossy().replace('\\', "/");
        plan.notes.extend(
            notes
                .into_iter()
                .map(|(line, note)| format!("{display}:{line}: left unchanged. {note}.")),
        );
        if matches!(kind, Kind::GitLab) {
            plan.notes.push(format!(
                "{display}: variables set in the GitLab project or group settings are not visible here. Rename FALLOW_ISSUE_TYPES, FALLOW_ONLY, FALLOW_SKIP and FALLOW_FAIL_ON_ISSUES there by hand."
            ));
        }
        if after != edit.before {
            edit.after = after;
            plan.add(edit)?;
            changed = true;
        }
    }
    for (path, line) in other_files(&root) {
        plan.notes.push(format!(
            "{}:{line}: names fallow with a v3 selection flag. Rewrite it by hand.",
            path.strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/")
        ));
    }
    if changed {
        plan.notes.push(
            "The rewritten scripts, workflows and CI variables need fallow 3.59 or newer, and work on v4."
                .into(),
        );
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Kind {
    PackageJson,
    Workflow,
    GitLab,
}

/// A note on one line of a file. Line 0 means the whole file.
type Note = (usize, String);

fn line_of(source: &str, offset: usize) -> usize {
    source[..offset].matches('\n').count() + 1
}

fn package_json(source: &str, notes: &mut Vec<Note>) -> String {
    let mut out = source.to_owned();
    for (start, end) in script_values(source).into_iter().rev() {
        let Ok(script) = serde_json::from_str::<String>(&source[start..end]) else {
            continue;
        };
        let line = line_of(source, start);
        let rewrite = rewrite_command(&script);
        notes.extend(rewrite.skipped.into_iter().map(|note| (line, note)));
        if let Some(new) = rewrite
            .text
            .and_then(|new| serde_json::to_string(&new).ok())
        {
            out.replace_range(start..end, &new);
        }
    }
    out
}

/// The index after the closing quote of the JSON string that starts at
/// `start`.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start + 1;
    while end < bytes.len() && bytes[end] != b'"' {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    (end + 1).min(bytes.len())
}

/// The state of a scan for the string values of the `scripts` object.
#[derive(Default)]
struct ScriptScan {
    depth: usize,
    key: Option<(usize, usize)>,
    after_colon: bool,
    scripts_depth: Option<usize>,
    values: Vec<(usize, usize)>,
}

impl ScriptScan {
    fn string(&mut self, span: (usize, usize)) {
        if !self.after_colon {
            self.key = Some(span);
        } else if self.scripts_depth == Some(self.depth) {
            self.values.push(span);
        }
        self.after_colon = false;
    }

    fn open(&mut self, source: &str, object: bool) {
        let scripts = self
            .key
            .is_some_and(|(start, end)| &source[start..end] == "\"scripts\"");
        if object && self.after_colon && self.depth == 1 && scripts {
            self.scripts_depth = Some(self.depth + 1);
        }
        self.depth += 1;
        self.after_colon = false;
    }

    fn close(&mut self) {
        if self.scripts_depth == Some(self.depth) {
            self.scripts_depth = None;
        }
        self.depth = self.depth.saturating_sub(1);
    }
}

/// The byte range of each string value in the top-level `scripts` object,
/// with its quotes.
fn script_values(source: &str) -> Vec<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut scan = ScriptScan::default();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let end = string_end(bytes, index);
                scan.string((index, end));
                index = end;
                continue;
            }
            b':' => scan.after_colon = true,
            open @ (b'{' | b'[') => scan.open(source, open == b'{'),
            b'}' | b']' => scan.close(),
            byte if !byte.is_ascii_whitespace() => scan.after_colon = false,
            _ => {}
        }
        index += 1;
    }
    scan.values
}

/// A `key: value  # comment` line of YAML.
struct KeyLine<'a> {
    indent: &'a str,
    key: &'a str,
    quote: &'a str,
    value: &'a str,
    rest: &'a str,
}

fn key_line(line: &str) -> Option<KeyLine<'_>> {
    let body = line.trim_end_matches(['\n', '\r']);
    let after_indent = body.trim_start();
    let after_dash = after_indent.strip_prefix("- ").unwrap_or(after_indent);
    let indent = &body[..body.len() - after_dash.len()];
    let colon = after_dash.find(':')?;
    let key = &after_dash[..colon];
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    let raw = after_dash[colon + 1..].trim_start();
    let (quote, inner, rest) = match raw.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let close = raw[1..].find(q)? + 1;
            (&raw[..1], &raw[1..close], &raw[close + 1..])
        }
        _ => {
            let end = raw.find(" #").unwrap_or(raw.len());
            (
                &raw[..0],
                raw[..end].trim_end(),
                &raw[raw[..end].trim_end().len()..],
            )
        }
    };
    Some(KeyLine {
        indent,
        key,
        quote,
        value: inner,
        rest,
    })
}

fn render(line: &str, key: &KeyLine<'_>, new_key: &str, new_value: &str) -> String {
    let ending = &line[line.trim_end_matches(['\n', '\r']).len()..];
    format!(
        "{}{new_key}: {}{new_value}{}{}{ending}",
        key.indent, key.quote, key.quote, key.rest
    )
}

fn split_names(list: &str) -> Vec<&str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

/// Rewrite the commands of a YAML file under `keys`.
fn command_lines(lines: &mut [String], keys: &[&str], notes: &mut Vec<Note>) {
    for found in command_spans(lines, keys) {
        match found {
            Found::Command { line, start, end } => {
                let rewrite = rewrite_command(&lines[line][start..end]);
                notes.extend(rewrite.skipped.into_iter().map(|note| (line + 1, note)));
                if let Some(text) = rewrite.text {
                    lines[line].replace_range(start..end, &text);
                }
            }
            Found::Folded { line } => notes.push((
                line + 1,
                "A folded block runs one command over several lines. Check its flags by hand"
                    .into(),
            )),
            Found::Escaped { line } if lines[line].contains("fallow") => notes.push((
                line + 1,
                "A quoted command with an escape sequence. Check its flags by hand".into(),
            )),
            Found::Escaped { .. } => {}
            Found::Shared { line } => notes.push((
                line + 1,
                "A YAML anchor or alias holds these commands, and other jobs share it. Check its flags by hand".into(),
            )),
        }
    }
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The line ranges of the steps that use the Fallow Action.
fn action_steps(lines: &[String]) -> Vec<std::ops::Range<usize>> {
    let mut steps = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        if !line.trim_start().starts_with("- ") {
            index += 1;
            continue;
        }
        let indent = indent_of(line);
        let mut end = index + 1;
        while end < lines.len() {
            let next = &lines[end];
            let blank = next.trim().is_empty() || next.trim_start().starts_with('#');
            if !blank && indent_of(next) <= indent {
                break;
            }
            end += 1;
        }
        let uses_action = lines[index..end].iter().any(|line| {
            key_line(line)
                .is_some_and(|key| key.key == "uses" && key.value.starts_with("fallow-rs/fallow@"))
        });
        if uses_action {
            steps.push(index..end);
        }
        index = if uses_action { end } else { index + 1 };
    }
    steps
}

fn workflow(source: &str, notes: &mut Vec<Note>) -> String {
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    command_lines(&mut lines, &["run"], notes);
    let mut step_ids: Vec<(usize, String)> = Vec::new();
    for step in action_steps(&lines) {
        if let Some(pin) = old_pin(&lines, step.clone()) {
            notes.push((
                step.start + 1,
                format!("The step pins the Action to `{pin}`, which does not know the version 4 names. Use `fallow-rs/fallow@v3` or 3.59 or newer, then run the migration again"),
            ));
            continue;
        }
        step_ids.extend(step.clone().filter_map(|index| {
            key_line(&lines[index])
                .filter(|key| key.key == "id")
                .map(|key| (index, key.value.to_owned()))
        }));
        rewrite_step(&mut lines, step, notes);
    }
    // A step id is local to its job, so rename the output only in the job
    // that holds the Fallow step.
    for job in job_ranges(&lines) {
        let ids: Vec<String> = step_ids
            .iter()
            .filter(|(index, _)| job.contains(index))
            .map(|(_, id)| id.clone())
            .collect();
        for index in job {
            lines[index] = renamed_outputs(&lines[index], &ids);
        }
    }
    lines.concat()
}

/// The ref of a step that pins the Action to a release before 3.59, or to a
/// commit, which the migration cannot check.
fn old_pin(lines: &[String], step: std::ops::Range<usize>) -> Option<String> {
    let reference = step.into_iter().find_map(|index| {
        key_line(&lines[index])
            .filter(|key| key.key == "uses")
            .and_then(|key| {
                key.value
                    .strip_prefix("fallow-rs/fallow@")
                    .map(str::to_owned)
            })
    })?;
    let commit = reference.len() >= 7 && reference.chars().all(|ch| ch.is_ascii_hexdigit());
    let minor = reference
        .strip_prefix("v3.")
        .and_then(|rest| rest.split('.').next())
        .and_then(|minor| minor.parse::<u32>().ok());
    (commit || minor.is_some_and(|minor| minor < 59)).then_some(reference)
}

/// The line ranges of the jobs of a workflow. A file without `jobs:` is one
/// range.
fn job_ranges(lines: &[String]) -> Vec<std::ops::Range<usize>> {
    let Some(jobs) = lines.iter().position(|line| line.trim_end() == "jobs:") else {
        return std::iter::once(0..lines.len()).collect();
    };
    let Some(job_indent) = lines[jobs + 1..]
        .iter()
        .find(|line| !ignorable(line))
        .map(|line| indent_of(line))
        .filter(|indent| *indent > 0)
    else {
        return Vec::new();
    };
    let starts: Vec<usize> = (jobs + 1..lines.len())
        .filter(|index| {
            let line = &lines[*index];
            !ignorable(line) && indent_of(line) == job_indent && key_line(line).is_some()
        })
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(position, start)| *start..starts.get(position + 1).copied().unwrap_or(lines.len()))
        .collect()
}

fn ignorable(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

/// `steps.<id>.outputs.issues` of a Fallow Action step becomes
/// `steps.<id>.outputs.findings`, the version 4 name of the output.
fn renamed_outputs(line: &str, ids: &[String]) -> String {
    if ids.is_empty() {
        return line.to_owned();
    }
    // An `if:` value is an expression without `${{ }}`. Elsewhere only the
    // text inside `${{ }}` is an expression.
    let spans: Vec<(usize, usize)> = match key_line(line) {
        Some(key) if key.key == "if" => {
            let body = line.trim_end_matches(['\n', '\r']);
            let value = body.len() - key.value.len() - key.rest.len() - key.quote.len();
            vec![(value.min(body.len()), body.len())]
        }
        _ => expression_spans(line),
    };
    let mut out = line.to_owned();
    for (start, end) in spans.into_iter().rev() {
        let renamed = ids.iter().fold(line[start..end].to_owned(), |text, id| {
            rename_output(&text, &format!("steps.{id}.outputs.issues"))
        });
        out.replace_range(start..end, &renamed);
    }
    out
}

/// The byte ranges of the `${{ }}` expressions of a line.
fn expression_spans(line: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find("${{") {
        let start = from + open;
        let Some(close) = line[start..].find("}}") else {
            break;
        };
        spans.push((start, start + close + 2));
        from = start + close + 2;
    }
    spans
}

/// Rename `old` to its `findings` form where it is a whole reference.
fn rename_output(text: &str, old: &str) -> String {
    let word = |ch: Option<char>| {
        ch.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    };
    let mut out = text.to_owned();
    let mut from = 0;
    while let Some(found) = out[from..].find(old) {
        let start = from + found;
        let end = start + old.len();
        let before = out[..start].chars().next_back();
        if word(out[end..].chars().next()) || before == Some('.') || word(before) {
            from = end;
            continue;
        }
        out.replace_range(end - "issues".len()..end, "findings");
        from = end + 2;
    }
    out
}

/// Rewrite the inputs of one Fallow Action step.
fn rewrite_step(lines: &mut [String], step: std::ops::Range<usize>, notes: &mut Vec<Note>) {
    // Only the inputs under `with:` are Action inputs. `env:` and other keys
    // stay as written.
    let Some(with) = step
        .clone()
        .find(|index| key_line(&lines[*index]).is_some_and(|key| key.key == "with"))
    else {
        return;
    };
    let with_indent = indent_of(&lines[with]);
    let end = (with + 1..step.end)
        .find(|index| !ignorable(&lines[*index]) && indent_of(&lines[*index]) <= with_indent)
        .unwrap_or(step.end);
    let step = with + 1..end;
    let command_line = step
        .clone()
        .find(|index| key_line(&lines[*index]).is_some_and(|key| key.key == "command"));
    let command = command_line
        .and_then(|index| key_line(&lines[index]).and_then(|key| Command::parse(key.value)));
    let mut new_command = None;
    for index in step {
        let line = lines[index].clone();
        let Some(key) = key_line(&line) else { continue };
        let replacement = if key.key == "issue-types" {
            issue_types_input(&line, &key, command).map_err(|note| notes.push((index + 1, note)))
        } else {
            Ok(renamed_input(&line, &key).map(|text| (text, None)))
        };
        if let Ok(Some((text, moved))) = replacement {
            lines[index] = text;
            new_command = moved.or(new_command);
        }
    }
    if let (Some(command), Some(index)) = (new_command, command_line) {
        let line = lines[index].clone();
        if let Some(key) = key_line(&line) {
            lines[index] = render(&line, &key, "command", command.name());
        }
    }
}

/// The v4 form of an Action input that keeps its value or maps an analysis
/// list.
fn renamed_input(line: &str, key: &KeyLine<'_>) -> Option<String> {
    match key.key {
        "command" if key.value == "check" => Some(render(line, key, "command", "dead-code")),
        "command" if key.value == "dupes" => Some(render(line, key, "command", "duplication")),
        "fail-on-issues" => Some(render(line, key, "fail-on-findings", key.value)),
        "only" => Some(render(
            line,
            key,
            "only-analyses",
            &analysis_list(key.value),
        )),
        "skip" => Some(render(
            line,
            key,
            "skip-analyses",
            &analysis_list(key.value),
        )),
        _ => None,
    }
}

/// The `only-rules` form of an `issue-types` input, and the new command when
/// the list moves to `architecture`.
fn issue_types_input(
    line: &str,
    key: &KeyLine<'_>,
    command: Option<Command>,
) -> Result<Option<(String, Option<Command>)>, String> {
    let Some(command) = command else {
        return Err(
            "The issue-types input of a step without a dead-code or architecture command".into(),
        );
    };
    let list = rule_list(command, &split_names(key.value))
        .map_err(|reason| format!("issue-types `{}`: {reason}", key.value))?;
    let moved = (list.command != command).then_some(list.command);
    Ok(Some((render(line, key, "only-rules", &list.names), moved)))
}

/// The GitLab variables whose name or value the migration changes.
const GITLAB_RENAMED: &[&str] = &[
    "FALLOW_COMMAND",
    "FALLOW_FAIL_ON_ISSUES",
    "FALLOW_ONLY",
    "FALLOW_SKIP",
    "FALLOW_ISSUE_TYPES",
];

/// Whether the file reads the variable, as `$NAME` or `${NAME}`.
fn referenced(source: &str, name: &str) -> bool {
    source.contains(&format!("${{{name}}}"))
        || source
            .match_indices(&format!("${name}"))
            .any(|(at, found)| {
                !source[at + found.len()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            })
}

fn gitlab(source: &str, notes: &mut Vec<Note>) -> String {
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    command_lines(
        &mut lines,
        &["script", "before_script", "after_script"],
        notes,
    );
    let commands: Vec<(usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            key_line(line)
                .filter(|key| key.key == "FALLOW_COMMAND")
                .map(|key| (index, key.value.to_owned()))
        })
        .collect();
    for (index, slot) in lines.iter_mut().enumerate() {
        let line = slot.clone();
        let Some(key) = key_line(&line) else { continue };
        if GITLAB_RENAMED.contains(&key.key) && referenced(source, key.key) {
            notes.push((
                index + 1,
                format!("${} is read elsewhere in the file, for example in `rules:`. Rename it and each reference by hand", key.key),
            ));
            continue;
        }
        let replacement = match key.key {
            "FALLOW_COMMAND" if key.value == "check" => {
                Some(render(&line, &key, "FALLOW_COMMAND", "dead-code"))
            }
            "FALLOW_COMMAND" if key.value == "dupes" => {
                Some(render(&line, &key, "FALLOW_COMMAND", "duplication"))
            }
            "FALLOW_FAIL_ON_ISSUES" => {
                Some(render(&line, &key, "FALLOW_FAIL_ON_FINDINGS", key.value))
            }
            "FALLOW_ONLY" => Some(render(
                &line,
                &key,
                "FALLOW_ONLY_ANALYSES",
                &analysis_list(key.value),
            )),
            "FALLOW_SKIP" => Some(render(
                &line,
                &key,
                "FALLOW_SKIP_ANALYSES",
                &analysis_list(key.value),
            )),
            "FALLOW_ISSUE_TYPES" if !key.value.is_empty() => {
                // The nearest FALLOW_COMMAND above the variable, else below.
                let command_name = commands
                    .iter()
                    .rev()
                    .find(|(at, _)| *at < index)
                    .or_else(|| commands.iter().find(|(at, _)| *at > index))
                    .map_or("dead-code", |(_, name)| name.as_str());
                let command = Command::parse(command_name).unwrap_or(Command::DeadCode);
                match rule_list(command, &split_names(key.value)) {
                    Ok(list) if list.command == command => {
                        Some(render(&line, &key, "FALLOW_ONLY_RULES", &list.names))
                    }
                    Ok(list) => {
                        notes.push((
                            index + 1,
                            format!(
                                "FALLOW_ISSUE_TYPES `{}` needs FALLOW_COMMAND: {} with FALLOW_ONLY_RULES: {}",
                                key.value,
                                list.command.name(),
                                list.names
                            ),
                        ));
                        None
                    }
                    Err(reason) => {
                        notes.push((
                            index + 1,
                            format!("FALLOW_ISSUE_TYPES `{}`: {reason}", key.value),
                        ));
                        None
                    }
                }
            }
            _ => None,
        };
        if let Some(replacement) = replacement {
            *slot = replacement;
        }
    }
    lines.concat()
}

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

/// Whether a file can hold a shell command: a script, a Makefile, a CI file
/// or a Git hook.
fn command_file(path: &std::path::Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    matches!(ext, "sh" | "bash" | "zsh" | "mk" | "yml" | "yaml")
        || matches!(
            name,
            "Makefile" | "makefile" | "GNUmakefile" | "justfile" | "Justfile" | "Jenkinsfile"
        )
        || path
            .parent()
            .and_then(|parent| parent.file_name())
            .is_some_and(|dir| dir == ".husky")
}

/// The lines of other project files that run Fallow with a v3 selection
/// flag. The migration lists them and changes none.
fn other_files(root: &std::path::Path) -> Vec<(std::path::PathBuf, usize)> {
    let handled = |path: &std::path::Path| {
        path == root.join("package.json")
            || path == root.join(".gitlab-ci.yml")
            || path.starts_with(root.join(".github/workflows"))
    };
    let mut found: Vec<(std::path::PathBuf, usize)> = command_files(root)
        .into_iter()
        .filter(|path| !handled(path))
        .flat_map(|path| {
            old_selection_lines(root, &path)
                .into_iter()
                .map(move |line| (path.clone(), line))
        })
        .collect();
    found.sort();
    found
}

/// The command files of the project, without symlinks and skipped folders.
fn command_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    const MAX_DEPTH: usize = 6;
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let skipped = SKIPPED_DIRS.iter().any(|skip| entry.file_name() == *skip);
            if kind.is_dir() && depth < MAX_DEPTH && !skipped {
                stack.push((path, depth + 1));
            } else if !kind.is_symlink()
                && entry.metadata().is_ok_and(|meta| meta.is_file())
                && command_file(&path)
            {
                files.push(path);
            }
        }
    }
    files
}

/// The 1-based lines of a file that run Fallow with a v3 selection flag.
fn old_selection_lines(root: &std::path::Path, path: &std::path::Path) -> Vec<usize> {
    const MAX_BYTES: u64 = 1024 * 1024;
    let Ok(source) = fallow_io::read_guard::read_to_string_inside(root, path, MAX_BYTES) else {
        return Vec::new();
    };
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            let rewrite = rewrite_command(line);
            rewrite.text.is_some() || !rewrite.skipped.is_empty()
        })
        .map(|(index, _)| index + 1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_json_scripts_keep_their_formatting() {
        let source = "{\n  \"scripts\": {\n    \"lint\": \"eslint .\",\n    \"dead\": \"fallow dead-code --unused-exports\"\n  }\n}\n";
        let mut notes = Vec::new();
        assert_eq!(
            package_json(source, &mut notes),
            "{\n  \"scripts\": {\n    \"lint\": \"eslint .\",\n    \"dead\": \"fallow dead-code --only-rules unused-export\"\n  }\n}\n"
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn workflow_inputs_and_run_lines_take_the_v4_names() {
        let source = "\
jobs:
  fallow:
    steps:
      - uses: actions/checkout@v4
      - run: npx fallow dead-code --unused-files
      - uses: fallow-rs/fallow@v3
        with:
          command: dead-code
          issue-types: 'circular-deps, package-cycles'  # cycles only
          fail-on-issues: false
      - uses: fallow-rs/fallow@v3
        with:
          only: dupes,health
      - uses: other/action@v1
        with:
          only: dupes
";
        let mut notes = Vec::new();
        let after = workflow(source, &mut notes);
        assert_eq!(
            after,
            "\
jobs:
  fallow:
    steps:
      - uses: actions/checkout@v4
      - run: npx fallow dead-code --only-rules unused-file
      - uses: fallow-rs/fallow@v3
        with:
          command: architecture
          only-rules: 'circular-dependency,package-cycle'  # cycles only
          fail-on-findings: false
      - uses: fallow-rs/fallow@v3
        with:
          only-analyses: duplication,health
      - uses: other/action@v1
        with:
          only: dupes
"
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn outputs_and_commands_of_a_fallow_step_take_the_v4_names() {
        let source = "\
steps:
  - uses: fallow-rs/fallow@v3
    id: fallow
    with:
      command: dupes
      fail-on-issues: true
  - uses: other/action@v1
    id: other
  - run: echo ${{ steps.fallow.outputs.issues }} ${{ steps.other.outputs.issues }} ${{ steps.fallow.outputs.issues-count }}
  - run: npx fallow dupes --fail-on-issues
";
        let mut notes = Vec::new();
        assert_eq!(
            workflow(source, &mut notes),
            "\
steps:
  - uses: fallow-rs/fallow@v3
    id: fallow
    with:
      command: duplication
      fail-on-findings: true
  - uses: other/action@v1
    id: other
  - run: echo ${{ steps.fallow.outputs.findings }} ${{ steps.other.outputs.issues }} ${{ steps.fallow.outputs.issues-count }}
  - run: npx fallow duplication --fail-on-findings
"
        );
        assert!(notes.is_empty(), "{notes:?}");
        let gitlab_source = "variables:\n  FALLOW_COMMAND: dupes\n";
        assert_eq!(
            gitlab(gitlab_source, &mut notes),
            "variables:\n  FALLOW_COMMAND: duplication\n"
        );
    }

    #[test]
    fn outputs_stay_in_their_job_and_in_expressions() {
        let source = "\
jobs:
  a:
    steps:
      - uses: fallow-rs/fallow@v3
        id: report
        env:
          command: dupes
      - run: echo 'steps.report.outputs.issues' ${{ steps.report.outputs.issues }}
      - if: steps.report.outputs.issues != '0'
        run: exit 1
  b:
    steps:
      - id: report
        run: echo 'issues=1' >> \"$GITHUB_OUTPUT\"
      - if: steps.report.outputs.issues == '1'
        run: echo one
";
        let mut notes = Vec::new();
        let after = workflow(source, &mut notes);
        assert!(
            after.contains(
                "echo 'steps.report.outputs.issues' ${{ steps.report.outputs.findings }}"
            ),
            "{after}"
        );
        assert!(
            after.contains("- if: steps.report.outputs.findings != '0'"),
            "{after}"
        );
        assert!(
            after.contains("- if: steps.report.outputs.issues == '1'"),
            "{after}"
        );
        assert!(after.contains("command: dupes"), "{after}");
    }

    #[test]
    fn an_old_action_pin_is_listed_and_left_alone() {
        let source = "\
steps:
  - uses: fallow-rs/fallow@v3.58.0
    id: fallow
    with:
      command: dupes
  - run: echo ${{ steps.fallow.outputs.issues }}
";
        let mut notes = Vec::new();
        assert_eq!(workflow(source, &mut notes), source);
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn a_gitlab_variable_read_in_rules_stays() {
        let source = "\
fallow:
  variables:
    FALLOW_COMMAND: dupes
  rules:
    - if: '$FALLOW_COMMAND == \"dupes\"'
";
        let mut notes = Vec::new();
        assert_eq!(gitlab(source, &mut notes), source);
        assert_eq!(notes.len(), 1);
        assert!(referenced("${FALLOW_ONLY}", "FALLOW_ONLY"));
        assert!(!referenced("$FALLOW_ONLY_RULES", "FALLOW_ONLY"));
    }

    #[test]
    fn gitlab_variables_take_the_v4_names() {
        let source = "\
variables:
  FALLOW_COMMAND: \"check\"
  FALLOW_ISSUE_TYPES: \"unused-files,unused-deps\"
  FALLOW_FAIL_ON_ISSUES: \"false\"
  FALLOW_SKIP_LOCAL: \"true\"
  FALLOW_SKIP: dupes
";
        let mut notes = Vec::new();
        assert_eq!(
            gitlab(source, &mut notes),
            "\
variables:
  FALLOW_COMMAND: \"dead-code\"
  FALLOW_ONLY_RULES: \"unused-file,unused-deps,misplaced-deps\"
  FALLOW_FAIL_ON_FINDINGS: \"false\"
  FALLOW_SKIP_LOCAL: \"true\"
  FALLOW_SKIP_ANALYSES: duplication
"
        );
        let source = "variables:\n  FALLOW_ISSUE_TYPES: circular-deps\n";
        assert_eq!(gitlab(source, &mut notes), source);
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].0, 2);
    }

    #[test]
    fn other_command_files_are_listed_with_their_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".husky")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(
            root.join("Makefile"),
            "lint:\n\tfallow dead-code --unused-files\n",
        )
        .unwrap();
        std::fs::write(root.join(".husky/pre-commit"), "npx fallow dead-code\n").unwrap();
        std::fs::write(
            root.join("node_modules/x/run.sh"),
            "fallow dead-code --unused-files\n",
        )
        .unwrap();
        std::fs::write(
            root.join("package.json"),
            "{\"scripts\":{\"a\":\"fallow dead-code --unused-files\"}}",
        )
        .unwrap();
        let found = other_files(root);
        assert_eq!(found, vec![(root.join("Makefile"), 2)]);
    }
}
