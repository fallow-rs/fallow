//! The commands of the project files, for the check of the gates.
//!
//! The scan reads each file after the edits of the migration. A command that
//! the rewrite left unchanged is thus in the scan with its v3 spelling.

use super::super::gates::{Command, Origin};
use super::super::invocations::gate_runs::{FallowRun, Source};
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
    let shell = is_shell_file(path, extension, source);
    let lines: Vec<&str> = source.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        if !line.contains("fallow") {
            continue;
        }
        let end = continued_end(&lines, index);
        let text = lines[index..end].join("\n");
        if shell {
            scan.script(index + 1, command_text(&text));
        } else {
            scan.code(index + 1, line, &text, &lines[index..]);
        }
    }
    scan.found
}

/// The index after the last line of a command that `\` continues.
fn continued_end(lines: &[&str], index: usize) -> usize {
    lines[index..]
        .iter()
        .position(|line| !line.trim_end().ends_with('\\'))
        .map_or(lines.len(), |count| index + count + 1)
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
        || name == "procfile"
        || path.parent().is_some_and(|dir| dir.ends_with(".husky"))
        || source
            .lines()
            .next()
            .is_some_and(|line| line.starts_with("#!") && line.ends_with("sh"))
}

/// A line without the marks of a recipe and without the word `RUN`.
fn command_text(line: &str) -> &str {
    let text = line.trim_start();
    let text = text.strip_prefix("RUN ").unwrap_or(text);
    text.trim_start_matches(['@', '-'])
}
struct Scan<'a> {
    file: &'a str,
    found: Vec<Command>,
}

impl<'a> Scan<'a> {
    const fn new(file: &'a str) -> Self {
        Self {
            file,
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
        self.push(
            line,
            FallowRun::parse(script, Source::Shell),
            Origin::Script,
        );
    }

    /// A command in a text that can also be prose or a label.
    fn text(&mut self, line: usize, text: &str) {
        if text.trim().contains(' ') {
            self.push(line, FallowRun::parse(text, Source::Text), Origin::Script);
        }
    }

    /// The command that a line of code starts from a string or from a list.
    fn code(&mut self, line: usize, text: &str, continued: &str, rest: &[&str]) {
        let before = self.found.len();
        let literals = string_literals(text);
        for literal in &literals {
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
            .position(|word| super::super::invocations::is_fallow(word))
            .and_then(|at| FallowRun::from_words(&words[at + 1..]));
        self.push(line, run.into_iter().collect(), Origin::Script);
    }

    /// The commands under `keys` and the runs of the Fallow wrappers.
    fn yaml(&mut self, source: &str, keys: &[&str], jobs: bool) {
        let Ok(document) = support::yaml::parse_with_locations(source) else {
            return;
        };
        let root = document.root();
        let defaults = root.get("variables");
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if let Some(items) = node.as_sequence() {
                pending.extend(items);
                continue;
            }
            let Some(map) = node.as_mapping() else {
                continue;
            };
            for (key, value) in map.iter() {
                let key = key.as_str().unwrap_or_default();
                if keys.contains(&key) {
                    self.yaml_script(source, value);
                } else if let (Some(text), Some(range)) = (value.as_str(), value.byte_range())
                    && !matches!(key, "name" | "description" | "title")
                {
                    self.text(line_of(source, range.start), text);
                }
                pending.push(value);
            }
            self.action_step(source, node);
            if jobs && node.get("uses").is_none() {
                self.template_job(source, node, defaults);
            }
        }
        // An anchor gives the same command more than once.
        let mut seen = rustc_hash::FxHashSet::default();
        self.found
            .retain(|command| seen.insert((command.line, command.origin)));
        self.found.sort_by_key(|command| command.line);
    }

    fn yaml_script(&mut self, source: &str, node: YamlNode<'_>) {
        if let Some(items) = node.as_sequence() {
            for item in items {
                self.yaml_script(source, item);
            }
        }
        let (Some(script), Some(range)) = (node.as_str(), node.byte_range()) else {
            return;
        };
        let line = line_of(source, range.start);
        let text = &source[range];
        if !text.contains('\n') || text.starts_with(['"', '\'']) {
            self.script(line, script);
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
                self.script(line + at.unwrap_or(0), script);
            } else {
                self.script(line + index, &lines[index..end].join("\n"));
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
            (&["only-rules"], "--only-rules"),
            (&["config"], "--config"),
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
        let runs = FallowRun::parse(&words.join(" "), Source::Shell);
        self.push(line, runs, origin);
    }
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
