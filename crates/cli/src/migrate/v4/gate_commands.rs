//! The commands of the project files, for the check of the gates.
//!
//! The scan reads each file after the edits of the migration. A command that
//! the rewrite left unchanged is thus in the scan with its v3 spelling.

use super::super::gates::{Command, Origin};
use super::super::invocations::gate_runs::{FallowRun, Source, is_launcher};
use super::support::{self, yaml::YamlNode};
use super::{Kind, line_of, script_files::task_runner_commands, script_values};
use std::path::Path;

/// The commands of a file that the migration edits.
pub(super) fn of_edited_file(file: &str, source: &str, kind: Kind) -> Vec<Command> {
    let mut scan = Scan::new(file);
    match kind {
        Kind::PackageJson => {
            for (start, end) in script_values(source) {
                if let Ok(script) = serde_json::from_str::<String>(&source[start..end]) {
                    scan.dir = parent_dir(file);
                    scan.script(line_of(source, start), &script);
                }
            }
            // Other tools have commands in this file too, such as lint-staged.
            let scripts: Vec<usize> = scan.found.iter().map(|command| command.line).collect();
            for (index, line) in source.lines().enumerate() {
                if line.contains("fallow") && !scripts.contains(&(index + 1)) {
                    for literal in string_literals(line) {
                        scan.text(index + 1, literal);
                    }
                }
            }
        }
        Kind::Workflow => scan.yaml(source, &["run"], true),
        Kind::GitLab => scan.yaml(source, &["script", "before_script", "after_script"], true),
    }
    scan.found
}

/// The commands of a file that the migration only reads. A document explains
/// a command and does not run it.
pub(super) fn of_other_file(file: &str, path: &Path, source: &str) -> Vec<Command> {
    let mut scan = Scan::new(file);
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if matches!(extension, "md" | "mdx" | "txt" | "html" | "svg" | "lock") {
        return scan.found;
    }
    if matches!(extension, "yml" | "yaml") {
        const KEYS: &[&str] = &[
            "after_script",
            "before_script",
            "cmd",
            "cmds",
            "command",
            "commands",
            "entry",
            "run",
            "script",
        ];
        scan.yaml(source, KEYS, false);
        return scan.found;
    }
    if let Some(commands) = task_runner_commands(path, source) {
        for (line, command) in commands {
            scan.script(line, &command);
        }
        return scan.found;
    }
    if starts_in_its_directory(path) {
        scan.dir = parent_dir(file);
    }
    let shell = is_shell_file(path, extension, source);
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let changes_dir = shell && line.trim_start().starts_with("cd ");
        if (!line.contains("fallow") && !changes_dir) || is_comment(line) {
            continue;
        }
        let end = continued_end(&lines, index);
        let text = lines[index..end].join("\n");
        if shell && !is_exec_form(line) {
            scan.script(index + 1, command_text(&text));
        } else {
            scan.code(index + 1, line, &text, &lines[index..]);
        }
    }
    scan.found
}

/// The directory of a file, relative to the project root.
fn parent_dir(file: &str) -> String {
    file.rsplit_once('/')
        .map_or_else(String::new, |(dir, _)| dir.to_owned())
}

/// Whether a tool starts the commands of a file in the directory of the file.
/// Other scripts start in the directory of their caller.
fn starts_in_its_directory(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let name = name.to_ascii_lowercase();
            matches!(&*name, "makefile" | "deno.json" | "deno.jsonc")
        })
}

/// The index after the last line of a command that `\` continues.
fn continued_end(lines: &[&str], index: usize) -> usize {
    lines[index..]
        .iter()
        .position(|line| !line.trim_end().ends_with('\\'))
        .map_or(lines.len(), |count| index + count + 1)
}

/// Whether a line of code is a comment, which can name a command.
fn is_comment(line: &str) -> bool {
    let text = line.trim_start();
    ["//", "/*", "* ", "#"]
        .iter()
        .any(|mark| text.starts_with(mark))
}

/// Whether the lines of a file are commands: a shell script, a Git hook, a
/// Makefile or a Dockerfile.
fn is_shell_file(path: &Path, extension: &str, source: &str) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let name = name.to_ascii_lowercase();
    matches!(
        extension,
        "sh" | "bash" | "zsh" | "mk" | "cmd" | "bat" | "ps1"
    ) || name.ends_with("makefile")
        || name.starts_with("dockerfile")
        || matches!(&*name, "containerfile" | "earthfile")
        || name == "procfile"
        || path.parent().is_some_and(|dir| dir.ends_with(".husky"))
        || source
            .lines()
            .next()
            .is_some_and(|line| line.starts_with("#!") && line.ends_with("sh"))
}

/// Whether a line of a Dockerfile has its command as a list, as in
/// `CMD ["fallow", "audit"]`.
fn is_exec_form(line: &str) -> bool {
    line.trim_start()
        .split_once(char::is_whitespace)
        .is_some_and(|(word, rest)| {
            matches!(word, "RUN" | "CMD" | "ENTRYPOINT") && rest.trim_start().starts_with('[')
        })
}

/// A line without the marks of a recipe and without the word `RUN`.
fn command_text(line: &str) -> &str {
    let text = line.trim_start();
    let text = text.strip_prefix("RUN ").unwrap_or(text);
    text.trim_start_matches(['@', '-'])
}

struct Scan<'a> {
    file: &'a str,
    /// The directory of the next command, relative to the project root.
    dir: String,
    found: Vec<Command>,
}

impl<'a> Scan<'a> {
    const fn new(file: &'a str) -> Self {
        Self {
            file,
            dir: String::new(),
            found: Vec::new(),
        }
    }

    fn push(&mut self, line: usize, runs: Vec<FallowRun>, origin: Origin) {
        if !runs.is_empty() {
            self.found.push(Command {
                file: self.file.to_owned(),
                line,
                runs,
                origin,
            });
        }
    }

    /// Each command of a script on its own line. A script in one string has
    /// the line of the string.
    fn script(&mut self, line: usize, script: &str) {
        let runs = FallowRun::parse(script, Source::Shell, &mut self.dir);
        self.push(line, runs, Origin::Script);
    }

    /// A command in a text that can also be prose or a label.
    fn text(&mut self, line: usize, text: &str) {
        if text.trim().contains(' ') {
            let runs = FallowRun::parse(text, Source::Text, &mut self.dir.clone());
            self.push(line, runs, Origin::Script);
        }
    }

    fn command(&mut self, line: usize, text: &str, source: Source) {
        match source {
            Source::Shell => self.script(line, text),
            Source::Text => self.text(line, text),
        }
    }

    /// The command that a line of code starts from a string or from a list.
    fn code(&mut self, line: usize, text: &str, continued: &str, rest: &[&str]) {
        let before = self.found.len();
        let literals = string_literals(text);
        for literal in literals.iter().filter(|literal| !is_printed(text, literal)) {
            self.text(line, literal);
        }
        if self.found.len() == before {
            self.call(line, rest);
        }
        if self.found.len() == before && literals.is_empty() {
            self.text(line, continued);
        }
    }

    /// The call `spawn("fallow", ["audit"])`, also over several lines.
    fn call(&mut self, line: usize, lines: &[&str]) {
        const MAX_LINES: usize = 16;
        let mut words = Vec::new();
        for text in lines.iter().take(MAX_LINES) {
            words.extend(string_literals(text));
            if text.contains(']') {
                break;
            }
        }
        let run = words
            .iter()
            .position(|word| is_launcher(word))
            .and_then(|at| FallowRun::from_call(&words[..at], words[at], &words[at + 1..]));
        let runs = run.map(|run| run.start_in(&self.dir));
        self.push(line, runs.into_iter().collect(), Origin::Script);
    }

    /// The commands under `keys` and the runs of the Fallow wrappers.
    fn yaml(&mut self, source: &str, keys: &[&str], jobs: bool) {
        let Ok(document) = support::yaml::parse_with_locations(source) else {
            return;
        };
        let root = document.root();
        let defaults = root.get("variables");
        let before = root
            .get("before_script")
            .or_else(|| root.get("default")?.get("before_script"));
        let mut pending = vec![(root, String::new())];
        while let Some((node, inherited)) = pending.pop() {
            if let Some(items) = node.as_sequence() {
                pending.extend(items.into_iter().map(|item| (item, inherited.clone())));
                continue;
            }
            let dir = working_directory(node).unwrap_or(inherited);
            let Some(map) = node.as_mapping() else {
                continue;
            };
            for (key, value) in map.iter() {
                let key = key.as_str().unwrap_or_default();
                self.dir.clone_from(&dir);
                if key == "script"
                    && let Some(before) = node.get("before_script").or(before)
                {
                    // GitLab runs both lists in one shell.
                    change_dir(before, &mut self.dir);
                }
                if keys.contains(&key) {
                    if !self.yaml_list(source, value) {
                        self.yaml_script(source, value, Source::Shell);
                    }
                } else if !matches!(key, "name" | "description" | "title") {
                    self.yaml_script(source, value, Source::Text);
                }
                pending.push((value, dir.clone()));
            }
            self.action_step(source, node);
            if jobs && node.get("uses").is_none() {
                self.template_job(source, node, defaults);
            }
        }
        // An anchor gives the same command more than once.
        let mut seen = rustc_hash::FxHashSet::default();
        self.found
            .retain(|command| seen.insert((command.line, command.origin, command.runs.clone())));
        self.found.sort_by_key(|command| command.line);
    }

    /// A command with one word in each item of a list. The result is false for
    /// a list of commands.
    fn yaml_list(&mut self, source: &str, node: YamlNode<'_>) -> bool {
        let Some(items) = node.as_sequence() else {
            return false;
        };
        let mut words = Vec::new();
        let mut line = None;
        for item in items {
            let Some(word) = item.as_str().filter(|word| !word.contains(' ')) else {
                return false;
            };
            if line.is_none() && is_launcher(word) {
                line = item.byte_range().map(|range| line_of(source, range.start));
            }
            words.push(word);
        }
        let Some(line) = line else {
            return false;
        };
        self.script(line, &words.join(" "));
        true
    }

    fn yaml_script(&mut self, source: &str, node: YamlNode<'_>, kind: Source) {
        if let Some(items) = node.as_sequence() {
            for item in items {
                self.yaml_script(source, item, kind);
            }
        }
        let (Some(script), Some(range)) = (node.as_str(), node.byte_range()) else {
            return;
        };
        let line = line_of(source, range.start);
        let text = &source[range];
        if !text.contains('\n') || text.starts_with(['"', '\'']) {
            self.command(line, script, kind);
            return;
        }
        // The lines of a block keep their numbers. A folded block is one
        // command, so its line is the first one that names Fallow.
        let folded = text.trim_start().starts_with('>');
        let lines: Vec<&str> = text.lines().collect();
        let mut index = 0;
        while index < lines.len() {
            let end = if folded {
                lines.len()
            } else {
                continued_end(&lines, index)
            };
            if folded {
                let at = lines.iter().position(|line| line.contains("fallow"));
                self.command(line + at.unwrap_or(0), script, kind);
            } else {
                self.command(line + index, &lines[index..end].join("\n"), kind);
            }
            index = end;
        }
    }

    /// The run of a `uses: fallow-rs/fallow@v3` step.
    fn action_step(&mut self, source: &str, step: YamlNode<'_>) {
        let Some(uses) = step.get("uses") else {
            return;
        };
        let Some(pin) = uses
            .as_str()
            .and_then(|name| name.strip_prefix("fallow-rs/fallow@"))
        else {
            return;
        };
        let inputs = step.get("with");
        let get = |name: &str| text(inputs?.get(name)?);
        let line = uses
            .byte_range()
            .map_or(1, |range| line_of(source, range.start));
        self.wrapper(line, get, !is_v4(pin));
    }

    /// The run of a GitLab job that extends the Fallow template or sets its
    /// command.
    fn template_job(&mut self, source: &str, job: YamlNode<'_>, defaults: Option<YamlNode<'_>>) {
        let variables = job.get("variables");
        let command = variables.and_then(|map| map.get("FALLOW_COMMAND"));
        let Some(anchor) = command.or_else(|| super::fallow_template_key(job)) else {
            return;
        };
        let get = |name: &str| {
            let name = format!("FALLOW_{}", name.replace('-', "_").to_ascii_uppercase());
            let find = |map: Option<YamlNode<'_>>| text(map?.get(&name)?);
            find(variables).or_else(|| find(defaults))
        };
        let line = anchor
            .byte_range()
            .map_or(1, |range| line_of(source, range.start));
        self.wrapper(line, get, true);
    }

    /// The command line that a wrapper makes from its inputs. `counts` is true
    /// for a wrapper of v3, which failed on the number of findings.
    fn wrapper(&mut self, line: usize, get: impl Fn(&str) -> Option<String>, counts: bool) {
        let get = |names: &[&str]| {
            names
                .iter()
                .find_map(|name| get(name))
                .filter(|value| !value.is_empty())
        };
        let is_true = |names: &[&str]| get(names).as_deref() == Some("true");
        let gate = get(&["findings-gate", "fail-on-issues"]).as_deref() != Some("false");
        let mut words = vec!["fallow".to_owned()];
        words.extend(get(&["command"]));
        for (inputs, option) in [
            (&["only-analyses", "only"][..], "--only-analyses"),
            (&["skip-analyses", "skip"], "--skip-analyses"),
            (&["only-rules", "issue-types"], "--only-rules"),
            (&["config"], "--config"),
            (&["root"], "--root"),
            (&["min-score"], "--min-score"),
            (&["min-severity"], "--min-severity"),
            (&["security-gate"], "--gate"),
        ] {
            if let Some(value) = get(inputs) {
                words.push(format!(
                    "{option}={}",
                    value.replace(char::is_whitespace, "")
                ));
            }
        }
        if is_true(&["fail-on-findings"]) {
            words.push("--fail-on-findings".to_owned());
        }
        if is_true(&["report-only"]) || !gate {
            words.push("--report-only".to_owned());
        }
        words.extend(get(&["args"]));
        let origin = Origin::Wrapper {
            counts: counts && gate && !is_true(&["report-only"]),
        };
        let runs = FallowRun::parse(&words.join(" "), Source::Shell, &mut String::new());
        self.push(line, runs, origin);
    }
}

/// The directory after the commands of a script.
fn change_dir(node: YamlNode<'_>, dir: &mut String) {
    if let Some(script) = node.as_str() {
        FallowRun::parse(script, Source::Shell, dir);
    }
    for item in node.as_sequence().into_iter().flatten() {
        change_dir(item, dir);
    }
}

/// The directory that a CI step or a job sets for its commands.
fn working_directory(node: YamlNode<'_>) -> Option<String> {
    let run = node.get("defaults").and_then(|node| node.get("run"));
    ["working-directory", "working_directory", "workingDirectory"]
        .iter()
        .find_map(|key| node.get(key).or_else(|| run?.get(key)))
        .and_then(|node| node.as_str().map(str::to_owned))
        .filter(|dir| !dir.contains('$'))
}

/// The text of a scalar. An input can be a boolean or a number.
fn text(node: YamlNode<'_>) -> Option<String> {
    node.as_str()
        .map(str::to_owned)
        .or_else(|| node.as_bool().map(|value| value.to_string()))
}

fn is_v4(pin: &str) -> bool {
    pin.trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 4)
}

/// Whether a line of code prints a text, as in `console.log("fallow audit")`.
fn is_printed(line: &str, text: &str) -> bool {
    let before = line.split(text).next().unwrap_or_default();
    let before = before.trim_end_matches(['"', '\'', '`']).trim_end();
    ["debug", "error", "info", "log", "print", "println!", "warn"]
        .iter()
        .any(|name| {
            before
                .strip_suffix('(')
                .is_some_and(|call| call.ends_with(name))
        })
}

/// The quoted texts of a line of code.
fn string_literals(line: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(open) = rest.find(['"', '\'', '`']) {
        let quote = &rest[open..=open];
        let body = &rest[open + 1..];
        let Some(close) = body.find(quote) else {
            break;
        };
        found.push(&body[..close]);
        rest = &body[close + 1..];
    }
    found
}
