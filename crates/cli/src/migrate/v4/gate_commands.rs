//! The commands of the project files, for the check of the gates.
//!
//! The scan reads each file after the edits of the migration. A command that
//! the rewrite left unchanged is thus in the scan with its v3 spelling.

use super::super::action_outputs::step_version;
use super::super::baseline_options::CI_BASELINE;
use super::super::gates::{Command, Origin};
use super::super::invocations::gate_runs::{FallowRun, Source, is_launcher, quoted};
use super::gate_calls::{DataValues, Place, Use, can_start_commands, changes_directory};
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
                    scan.start_unit(&script);
                    scan.script(line_of(source, start), &script);
                }
            }
            scan.unit = None;
            // Other tools have commands in this file too, such as lint-staged.
            let scripts: Vec<usize> = scan.found.iter().map(|command| command.line).collect();
            let lines: Vec<&str> = source.lines().collect();
            for (index, line) in lines.iter().enumerate() {
                if line.contains("fallow") && !scripts.contains(&(index + 1)) {
                    scan.literals(index + 1, Place::new(&lines, index), false);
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
            "entrypoint",
            "run",
            "script",
        ];
        scan.yaml(source, KEYS, false);
        return scan.found;
    }
    if let Some(commands) = task_runner_commands(path, source) {
        for (line, command) in commands {
            scan.start_unit(&command);
            scan.script(line, &command);
        }
        return scan.found;
    }
    if starts_in_its_directory(path) {
        scan.dir = parent_dir(file);
    }
    let shell = is_shell_file(path, extension, source);
    let lines: Vec<&str> = source.lines().collect();
    let stops = path.parent().is_some_and(|dir| dir.ends_with(".husky"))
        || lines
            .iter()
            .find(|line| !line.trim().is_empty() && !is_comment(line))
            .is_some_and(|line| line.trim().starts_with("set -e"));
    let is_unit = shell && stops && always_runs(source);
    scan.start_unit(source);
    scan.is_dir_known = shell || !changes_directory(source);
    let starts_commands = can_start_commands(file, extension, source);
    let data = matches!(extension, "json" | "jsonc" | "json5")
        .then(|| DataValues::parse(source))
        .flatten();
    for (index, line) in lines.iter().enumerate() {
        let changes_dir = shell && line.trim_start().starts_with("cd ");
        if (!line.contains("fallow") && !changes_dir) || is_comment(line) {
            continue;
        }
        let end = continued_end(&lines, index);
        let text = lines[index..end].join("\n");
        if !is_unit {
            scan.start_unit(&text.replace("\\\n", ""));
        }
        if shell && !is_exec_form(line) {
            scan.script(index + 1, command_text(&text));
        } else {
            // A condition in the code can select one of two commands.
            scan.unit = None;
            scan.code(
                index + 1,
                &text,
                Place::new(&lines, index).without(data.as_ref()),
                !starts_commands,
            );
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
    /// The code of the file does not change the directory of a program.
    is_dir_known: bool,
    /// The unit of the next command. See `Command::unit`.
    unit: Option<usize>,
    units: usize,
    found: Vec<Command>,
}

impl<'a> Scan<'a> {
    const fn new(file: &'a str) -> Self {
        Self {
            file,
            dir: String::new(),
            is_dir_known: true,
            unit: None,
            units: 0,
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
                unit: self.unit,
            });
        }
    }

    /// Put the next commands in a unit of their own.
    fn start_unit(&mut self, script: &str) {
        self.units += 1;
        self.unit = always_runs(script).then_some(self.units);
    }

    /// Each command of a script on its own line. A script in one string has
    /// the line of the string.
    fn script(&mut self, line: usize, script: &str) {
        let runs = FallowRun::parse(script, Source::Shell, &mut self.dir);
        self.push(line, runs, Origin::Script);
    }

    /// A command in a text that can also be prose or a label.
    fn text(&mut self, line: usize, text: &str) {
        self.quoted(line, text, Source::Text);
    }

    /// The commands of one quoted text.
    fn quoted(&mut self, line: usize, text: &str, source: Source) {
        if !text.trim().contains(char::is_whitespace) {
            return;
        }
        let mut runs = FallowRun::parse(text, source, &mut self.dir.clone());
        if !self.is_dir_known {
            runs = runs.into_iter().map(|run| run.start_in(None)).collect();
        }
        self.push(line, runs, Origin::Script);
    }

    fn command(&mut self, line: usize, text: &str, source: Source) {
        match source {
            Source::Shell => self.script(line, text),
            Source::Text => self.text(line, text),
        }
    }

    /// The commands in the quoted texts of a line. `started` is true when only
    /// the text of a process call counts.
    fn literals(&mut self, line: usize, place: Place<'_>, started: bool) {
        for (literal, usage) in place.literals() {
            match usage {
                Use::Started => self.quoted(line, &literal, Source::Shell),
                Use::Unknown if !started => self.text(line, &literal),
                Use::Unknown | Use::Shown => {}
            }
        }
    }

    /// The command that a line of code starts from a string or from a list.
    fn code(&mut self, line: usize, continued: &str, place: Place<'_>, started: bool) {
        let before = self.found.len();
        self.literals(line, place, started);
        let dir = self.is_dir_known.then(|| self.dir.clone());
        let runs = place.calls(started);
        let runs = runs.into_iter().map(|run| run.start_in(dir.as_deref()));
        self.push(line, runs.collect(), Origin::Script);
        if self.found.len() == before && !started && !place.has_quoted_text() {
            self.text(line, continued);
        }
    }

    /// The commands under `keys` and the runs of the Fallow wrappers.
    fn yaml(&mut self, source: &str, keys: &[&str], jobs: bool) {
        let Ok(document) = support::yaml::parse_with_locations(source) else {
            return;
        };
        let root = document.root();
        let defaults = root.get("variables");
        let mut pending = vec![(root, String::new(), None)];
        while let Some((node, inherited, steps)) = pending.pop() {
            if let Some(items) = node.as_sequence() {
                pending.extend(items.map(|item| (item, inherited.clone(), steps)));
                continue;
            }
            let dir = working_directory(node).unwrap_or(inherited);
            let Some(map) = node.as_mapping() else {
                continue;
            };
            let steps = steps.filter(|_| !is_conditional(node));
            for (key, value) in map.iter() {
                let key = key.as_str().unwrap_or_default();
                self.dir.clone_from(&dir);
                if key == "script" {
                    // GitLab runs both lists in one shell.
                    change_dir(before_script(root, node), &mut self.dir);
                }
                self.start_unit(&script_text(value));
                if key == "run" && self.unit.is_some() {
                    self.unit = steps.or(self.unit);
                }
                self.yaml_value(source, key, value, keys);
                self.units += 1;
                let items = value.as_sequence().is_some().then_some(self.units);
                pending.push((value, dir.clone(), items));
            }
            if keys.contains(&"script") {
                self.inherited_script(source, root, node);
            }
            self.unit = steps;
            self.action_step(source, node);
            if jobs && node.get("uses").is_none() {
                self.unit = None;
                self.template_job(source, node, defaults);
            }
        }
        // An anchor gives the same command more than once.
        let mut seen = rustc_hash::FxHashSet::default();
        self.found.retain(|command| {
            seen.insert((
                command.line,
                command.unit,
                command.origin,
                command.runs.clone(),
            ))
        });
        self.found.sort_by_key(|command| command.line);
    }

    /// The commands in the value of a key. A value of another key can also have
    /// a command.
    fn yaml_value(&mut self, source: &str, key: &str, value: YamlNode<'_>, keys: &[&str]) {
        if keys.contains(&key) {
            let is_words = matches!(key, "cmd" | "command" | "entry" | "entrypoint");
            if !is_words || !self.yaml_list(source, value) {
                self.yaml_script(source, value, Source::Shell);
            }
        } else if !matches!(key, "name" | "description" | "title") {
            self.yaml_script(source, value, Source::Text);
        }
    }

    /// The script that a GitLab job takes from another job. It starts in the
    /// directory of this job.
    fn inherited_script(&mut self, source: &str, root: YamlNode<'_>, job: YamlNode<'_>) {
        if job.get("script").is_some() {
            return;
        }
        let Some(script) = job_value(root, job, "script", MAX_EXTENDS) else {
            return;
        };
        self.dir.clear();
        change_dir(before_script(root, job), &mut self.dir);
        self.start_unit(&script_text(script));
        self.yaml_script(source, script, Source::Shell);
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
        self.wrapper(line, get, !is_v4(step_version(source, uses).unwrap_or(pin)));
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
        let command = get(&["command"]);
        let baseline = match command.as_deref() {
            None | Some("audit") => CI_BASELINE,
            Some(_) => "--baseline",
        };
        words.extend(command);
        for (inputs, option) in [
            (&["only-analyses", "only"][..], "--only-analyses"),
            (&["skip-analyses", "skip"], "--skip-analyses"),
            (&["only-rules", "issue-types"], "--only-rules"),
            (&["threshold"], "--threshold"),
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
        for (input, option) in [
            ("config", "--config"),
            ("root", "--root"),
            ("baseline", baseline),
            ("save-baseline", "--save-baseline"),
        ] {
            if let Some(path) = get(&[input]) {
                words.push(format!("{option}={}", quoted(&path)));
            }
        }
        if is_true(&["fail-on-findings"]) {
            words.push("--fail-on-findings".to_owned());
        }
        if is_true(&["production"]) {
            words.push("--production".to_owned());
        }
        match get(&["type-aware"]).as_deref() {
            Some("true") => words.push("--type-aware".to_owned()),
            Some("false") => words.push("--no-type-aware".to_owned()),
            _ => {}
        }
        if is_true(&["report-only"]) {
            words.push("--report-only".to_owned());
        } else if !gate {
            // The gates with an input of their own stay.
            words.push("--no-findings-gate".to_owned());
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
fn change_dir(node: Option<YamlNode<'_>>, dir: &mut String) {
    let Some(node) = node else {
        return;
    };
    if let Some(script) = node.as_str() {
        FallowRun::parse(script, Source::Shell, dir);
    }
    for item in node.as_sequence().into_iter().flatten() {
        change_dir(Some(item), dir);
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

/// The text of a scalar. An input can be a boolean or a number. A CI service
/// gives `False` to the wrapper as `false`.
fn text(node: YamlNode<'_>) -> Option<String> {
    node.as_bool()
        .map(|value| value.to_string())
        .or_else(|| node.scalar_text().map(str::to_owned))
}

fn is_v4(pin: &str) -> bool {
    pin.trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 4)
}

/// GitLab permits eleven levels of `extends`.
const MAX_EXTENDS: usize = 11;

/// A value of a GitLab job, also from the jobs that it extends. The last name
/// of the list has priority.
fn job_value<'a>(
    root: YamlNode<'a>,
    job: YamlNode<'a>,
    key: &str,
    depth: usize,
) -> Option<YamlNode<'a>> {
    if depth == 0 {
        return None;
    }
    let of_parent = |parent: YamlNode<'a>| job_value(root, parent, key, depth - 1);
    job.get(key)
        .or_else(|| of_parent(job.get("<<")?))
        .or_else(|| {
            let parents = job.get("extends")?;
            if let Some(name) = parents.as_str() {
                return of_parent(root.get(name)?);
            }
            let names: Vec<_> = parents.as_sequence()?.collect();
            names
                .iter()
                .rev()
                .find_map(|name| of_parent(root.get(name.as_str()?)?))
        })
}

/// The commands that GitLab runs before the script of a job.
fn before_script<'a>(root: YamlNode<'a>, job: YamlNode<'a>) -> Option<YamlNode<'a>> {
    let default = || {
        let inherit = job_value(root, job, "inherit", MAX_EXTENDS);
        let is_off = inherit
            .and_then(|inherit| inherit.get("default"))
            .is_some_and(|names| {
                names.as_bool() == Some(false)
                    || names.as_sequence().is_some_and(|mut names| {
                        !names.any(|name| name.as_str() == Some("before_script"))
                    })
            });
        if is_off {
            return None;
        }
        root.get("before_script")
            .or_else(|| root.get("default")?.get("before_script"))
    };
    job_value(root, job, "before_script", MAX_EXTENDS).or_else(default)
}

/// Whether CI can skip a step, or can ignore its failure.
fn is_conditional(step: YamlNode<'_>) -> bool {
    ["if", "when", "continue-on-error", "shell"]
        .iter()
        .any(|key| step.get(key).is_some())
}

/// The commands of a string or of a list, one on each line.
fn script_text(node: YamlNode<'_>) -> String {
    let items = node.as_sequence().into_iter().flatten().map(script_text);
    node.as_str()
        .map(str::to_owned)
        .into_iter()
        .chain(items)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether each command of a script runs, and whether its failure stops the
/// script. The caller knows that the shell stops at a line that fails.
fn always_runs(script: &str) -> bool {
    const CONDITIONS: &[&str] = &[
        "!", "+e", "case", "exit", "for", "function", "if", "return", "select", "until", "while",
    ];
    let script = script.trim();
    // `set -e` ignores a failure on the left of `&&`.
    if script.contains('\n') && script.contains("&&") {
        return false;
    }
    // The shell ignores the status of a command in a substitution.
    if script.contains("$(") || script.contains('`') {
        return false;
    }
    let operators = script
        .replace("&&", " ")
        .replace(">&", ">")
        .replace("&>", ">");
    !operators.contains(['|', ';', '&'])
        && !operators.contains("()")
        && !operators
            .split_whitespace()
            .any(|word| CONDITIONS.contains(&word))
}
