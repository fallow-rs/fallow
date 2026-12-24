//! Notes for commands whose result changes in v4 while their text stays valid.
//!
//! `fallow dead-code` has no cycles, boundary violations or policy violations
//! in v4. A bare `fallow` run with a machine format exits 1 when a finding
//! fails a gate, where v3 exited 0.

use super::super::support::yaml::YamlNode;
use super::{
    DEAD_CODE_FLAGS, Token, architecture_accepts, command_position, commands, expands,
    first_subcommand, first_word, is_fallow, options_part, output_format, requests,
    rewrite_command,
};

/// A 1-based line and its text.
type Line = (usize, String);

/// The notes for a `package.json` script.
pub(in super::super) fn script_notes(script: &str) -> Vec<String> {
    let calls = [(1, script.to_owned())];
    let covered = keeps_architecture(script);
    notes(&calls, covered)
        .into_iter()
        .map(|(_, note)| note)
        .collect()
}

/// The notes for a shell script, a Makefile or another CI configuration. A
/// Makefile and a CI configuration hold independent targets or jobs, so
/// `by_block` limits a covering command to its own block.
pub(in super::super) fn file_notes(source: &str, by_block: bool) -> Vec<Line> {
    let lines: Vec<&str> = source.lines().collect();
    let parts = lines.iter().enumerate();
    let calls = join_lines(parts.map(|(at, line)| (at + 1, shell_part(line))));
    if !by_block {
        return notes(&calls, false);
    }
    let architecture: Vec<usize> = calls
        .iter()
        .filter(|(_, text)| keeps_architecture(text))
        .map(|(line, _)| line - 1)
        .collect();
    calls
        .iter()
        .filter(|(_, text)| text.contains("fallow"))
        .flat_map(|call| {
            let covered = architecture
                .iter()
                .any(|&other| same_block(&lines, call.0 - 1, other));
            notes(std::slice::from_ref(call), covered)
        })
        .collect()
}

/// Whether two lines are in the same recipe or step list: no line between
/// them has a smaller indent.
fn same_block(lines: &[&str], one: usize, other: usize) -> bool {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let least = indent(lines[one]);
    lines[one.min(other)..=one.max(other)]
        .iter()
        .all(|line| line.trim().is_empty() || indent(line) >= least)
}

/// The notes for a GitHub workflow.
pub(in super::super) fn workflow_notes(source: &str, root: YamlNode<'_>) -> Vec<Line> {
    root.get("jobs").map_or_else(Vec::new, |jobs| {
        job_notes(source, jobs, &["run"], |_, job| {
            job.get("steps")
                .and_then(|steps| steps.as_sequence())
                .into_iter()
                .flatten()
                .filter_map(|step| {
                    let uses = step.get("uses")?;
                    uses.as_str()?.strip_prefix("fallow-rs/fallow@")?;
                    let at = uses.byte_range()?.start;
                    Some(Wrapper::new(step.get("with"), None, at, &ACTION))
                })
                .collect()
        })
    })
}

/// The notes for a GitLab CI file.
pub(in super::super) fn gitlab_notes(source: &str, root: YamlNode<'_>) -> Vec<Line> {
    let keys = ["script", "before_script", "after_script"];
    let shared = root.get("variables");
    job_notes(source, root, &keys, |name, job| {
        let variables = if name == "variables" {
            Some(job)
        } else {
            job.get("variables")
        };
        variables
            .and_then(|map| Some((map, map.get("FALLOW_COMMAND")?.byte_range()?.start)))
            .map(|(map, at)| Wrapper::new(Some(map), shared, at, &GITLAB))
            .into_iter()
            .collect()
    })
}

/// The inputs of a CI wrapper that select the analysis.
struct Inputs {
    command: &'static str,
    args: &'static str,
    /// Each input and the option that has the same effect.
    selections: [(&'static str, &'static str); 6],
    /// The inputs that name a file with regression counts.
    regression: &'static [&'static str],
    advice: &'static str,
}

const ACTION: Inputs = Inputs {
    command: "command",
    args: "args",
    selections: [
        ("only", "--only"),
        ("only-analyses", "--only"),
        ("skip", "--skip"),
        ("skip-analyses", "--skip"),
        ("issue-types", "--only-rules"),
        ("only-rules", "--only-rules"),
    ],
    regression: &["regression-baseline", "save-regression-baseline"],
    advice: "add a step with `command: architecture`",
};

const GITLAB: Inputs = Inputs {
    command: "FALLOW_COMMAND",
    args: "FALLOW_ARGS",
    selections: [
        ("FALLOW_ONLY", "--only"),
        ("FALLOW_ONLY_ANALYSES", "--only"),
        ("FALLOW_SKIP", "--skip"),
        ("FALLOW_SKIP_ANALYSES", "--skip"),
        ("FALLOW_ISSUE_TYPES", "--only-rules"),
        ("FALLOW_ONLY_RULES", "--only-rules"),
    ],
    regression: &[
        "FALLOW_REGRESSION_BASELINE",
        "FALLOW_SAVE_REGRESSION_BASELINE",
    ],
    advice: "add a job with `FALLOW_COMMAND: architecture`",
};

/// A CI wrapper step, as the command line that it runs.
struct Wrapper {
    at: usize,
    text: String,
    advice: String,
}

impl Wrapper {
    /// `shared` has the values that `map` inherits.
    fn new(
        map: Option<YamlNode<'_>>,
        shared: Option<YamlNode<'_>>,
        at: usize,
        inputs: &Inputs,
    ) -> Self {
        let get = |key: &str| {
            [map, shared]
                .into_iter()
                .find_map(|map| map?.get(key))
                .and_then(|value| value.as_str())
                .filter(|value| !value.is_empty())
        };
        let mut text = format!("fallow {}", get(inputs.command).unwrap_or_default());
        for (key, option) in inputs.selections {
            if let Some(value) = get(key) {
                text.extend([" ", option, "="]);
                text.push_str(&value.replace([' ', '\n'], ""));
            }
        }
        text.push(' ');
        text.push_str(get(inputs.args).unwrap_or_default());
        let mut advice = inputs.advice.to_owned();
        if text.contains("regression-baseline")
            || inputs.regression.iter().any(|key| get(key).is_some())
        {
            advice.push_str(" and its own regression file. ");
            advice.push_str(SAVE_REPLACES);
        }
        Self { at, text, advice }
    }
}

fn job_notes(
    source: &str,
    jobs: YamlNode<'_>,
    keys: &[&str],
    wrappers: impl Fn(&str, YamlNode<'_>) -> Vec<Wrapper>,
) -> Vec<Line> {
    let breaks: Vec<usize> = source.match_indices('\n').map(|(at, _)| at).collect();
    let line_of = |at: usize| breaks.partition_point(|end| *end < at);
    let lines: Vec<&str> = source.lines().collect();
    let mut jobs: Vec<_> = jobs
        .as_mapping()
        .into_iter()
        .flat_map(|map| map.iter())
        .filter_map(|(key, job)| Some((line_of(key.byte_range()?.start), key.as_str()?, job)))
        .collect();
    jobs.sort_by_key(|(line, ..)| *line);
    let mut found = Vec::new();
    for (index, (start, name, job)) in jobs.iter().enumerate() {
        let end = jobs.get(index + 1).map_or(lines.len(), |next| next.0);
        let mut values = Vec::new();
        let steps = job.get("steps").and_then(|steps| steps.as_sequence());
        for holder in steps.into_iter().flatten().chain([*job]) {
            for key in keys {
                command_values(holder.get(key), &mut values);
            }
        }
        let calls: Vec<Line> = values
            .iter()
            .flat_map(|(at, text)| {
                let first = at.map_or(*start, line_of).min(end);
                value_commands(&lines, first..end, text)
            })
            .collect();
        let wrappers = wrappers(name, *job);
        let covered = wrappers.iter().any(|step| keeps_architecture(&step.text));
        found.extend(notes(&calls, covered));
        if covered || calls.iter().any(|(_, text)| keeps_architecture(text)) {
            continue;
        }
        found.extend(wrappers.iter().filter_map(|step| {
            let tokens = commands(&step.text).into_iter().next()?;
            architecture_command(&step.text, &tokens, 0)?;
            Some((line_of(step.at) + 1, moved_note(&step.advice)))
        }));
    }
    found
}

/// The text of a command key, which can be a list with nested lists.
fn command_values<'a>(node: Option<YamlNode<'a>>, found: &mut Vec<(Option<usize>, &'a str)>) {
    let Some(node) = node else { return };
    if let Some(text) = node.as_str() {
        found.push((node.byte_range().map(|range| range.start), text));
    } else if let Some(items) = node.as_sequence() {
        for item in items {
            command_values(Some(item), found);
        }
    }
}

/// The commands of one YAML value. A quoted, folded or anchored value can
/// differ from its source lines. Such a command gets the closest known line.
fn value_commands(lines: &[&str], range: std::ops::Range<usize>, text: &str) -> Vec<Line> {
    let mut at = range.start;
    let parts: Vec<_> = text
        .lines()
        .map(|part| {
            let same = |line: &&str| !part.trim().is_empty() && line.contains(part.trim());
            let found = lines
                .get(at..range.end)
                .and_then(|rest| rest.iter().position(same));
            at += found.unwrap_or(0);
            (at + 1, part)
        })
        .collect();
    join_lines(parts.into_iter())
}

fn join_lines<'a>(lines: impl Iterator<Item = (usize, &'a str)>) -> Vec<Line> {
    let mut joined: Vec<Line> = Vec::new();
    let mut open = false;
    for (line, text) in lines {
        let body = text.trim_end();
        let part = body.strip_suffix('\\').map(str::trim_end);
        // The next line starts a command after an operator.
        let continues = part.is_some_and(|part| !part.ends_with(['&', '|', ';']));
        let part = part.unwrap_or(body);
        match joined.last_mut().filter(|_| open) {
            Some((_, call)) => {
                call.push(' ');
                call.push_str(part.trim());
            }
            None => joined.push((line, part.to_owned())),
        }
        open = continues;
    }
    joined
}

/// The command of a line in a Makefile or in the YAML of another CI service.
fn shell_part(line: &str) -> &str {
    let text = line.trim_start().trim_start_matches("- ").trim_start();
    let text = match text.split_once(": ") {
        Some((key, value)) if !key.contains(char::is_whitespace) => value.trim_start(),
        _ => text,
    };
    text.trim_start_matches('@')
}

fn notes(calls: &[Line], covered: bool) -> Vec<Line> {
    let covered = covered || calls.iter().any(|(_, text)| keeps_architecture(text));
    let mut found = Vec::new();
    for (line, text) in calls {
        if !text.contains("fallow") {
            continue;
        }
        // The suggested command uses the v4 names of the options.
        let text = rewrite_command(text).text.unwrap_or_else(|| text.clone());
        for tokens in commands(&text) {
            let Some(launcher) = tokens.iter().position(|token| is_fallow(token.text)) else {
                continue;
            };
            if !command_position(&tokens[..launcher]) {
                continue;
            }
            if !covered && let Some(command) = architecture_command(&text, &tokens, launcher) {
                found.push((*line, moved_note(&command)));
            }
            found.extend(exit_code_note(&tokens, launcher).map(|note| (*line, note)));
        }
    }
    found
}

/// Whether a script runs the architecture analysis.
fn keeps_architecture(script: &str) -> bool {
    requests(script, |args| {
        if asks_for_text(args) {
            return false;
        }
        let Some(at) = subcommand(args) else {
            return analyses(args, ["--only", "--only-analyses"])
                .is_none_or(|list| lists(list, &["architecture", "dead-code", "check"]))
                && !analyses(args, ["--skip", "--skip-analyses"])
                    .is_some_and(|list| lists(list, &["architecture", "dead-code", "check"]));
        };
        args[at].text == "architecture"
    })
}

/// The index of the subcommand, also after a project path as in
/// `fallow . dead-code`.
fn subcommand(args: &[Token<'_>]) -> Option<usize> {
    first_subcommand(args).or_else(|| {
        let next = first_word(args)? + 1;
        first_subcommand(&args[next..]).map(|at| next + at)
    })
}

fn asks_for_text(args: &[Token<'_>]) -> bool {
    args.iter()
        .any(|token| matches!(token.text, "--help" | "-h" | "--version" | "-v" | "-V"))
}

fn lists(list: &str, names: &[&str]) -> bool {
    list.trim_matches(['"', '\''])
        .split(',')
        .any(|name| names.contains(&name.trim()))
}

fn analyses<'a>(args: &[Token<'a>], options: [&str; 2]) -> Option<&'a str> {
    args.iter()
        .enumerate()
        .find_map(|(index, token)| match token.text.split_once('=') {
            Some((name, value)) => options.contains(&name).then_some(value),
            None if options.contains(&token.text) => args.get(index + 1).map(|next| next.text),
            None => None,
        })
}

/// Whether a shell word opens a block or a condition. It is not part of the
/// command that comes after it.
fn opens_block(word: &str) -> bool {
    matches!(
        word,
        "if" | "elif" | "then" | "else" | "while" | "until" | "do" | "!" | "{"
    )
}

/// The `fallow architecture` form of a `dead-code` call that reported all
/// issue types. It keeps the options that `architecture` also has.
fn architecture_command(line: &str, tokens: &[Token<'_>], launcher: usize) -> Option<String> {
    let args = options_part(&tokens[launcher + 1..]);
    let at = subcommand(args)?;
    if asks_for_text(args)
        || !matches!(args[at].text, "dead-code" | "check")
        || args.iter().any(|token| selects_findings(token.text))
    {
        return None;
    }
    let raw = |token: &Token<'_>| line[token.start..token.end].to_owned();
    let mut words: Vec<String> = tokens[..=launcher]
        .iter()
        .skip_while(|token| opens_block(token.text))
        .map(raw)
        .collect();
    let mut keep = true;
    let mut report_file = false;
    // The files with regression counts that the command reads and saves.
    let mut regression_files = [None, None];
    let mut target = false;
    for (index, token) in args.iter().enumerate() {
        if index == at {
            words.push("architecture".to_owned());
            keep = true;
            continue;
        }
        if std::mem::take(&mut target) {
            continue;
        }
        if redirects_output(token) {
            report_file = true;
            target = token.text.ends_with('>');
            continue;
        }
        if let Some(file) = REGRESSION_FILES
            .iter()
            .position(|option| *option == option_name(token.text))
        {
            let next = args.get(index + 1).filter(|next| {
                index + 1 != at && !next.text.starts_with(['-', '<']) && !redirects_output(next)
            });
            let (_, value) = token.text.split_once('=').unzip();
            let own = own_regression_file(value.or_else(|| next.map(|next| next.text)));
            words.push(format!("{} {own}", option_name(token.text)));
            target = value.is_none() && next.is_some();
            keep = true;
            regression_files[file] = Some(own);
            continue;
        }
        let input = token.text.starts_with('<');
        if token.text.starts_with('-') {
            let file = writes_file(token.text);
            report_file |= file;
            keep = !file && accepts(token.text);
        }
        keep |= input;
        if keep {
            words.push(raw(token));
        }
    }
    let own_file = if report_file {
        " with its own report file"
    } else {
        ""
    };
    let [read, saved] = regression_files;
    let regression = read.or(saved).map_or_else(String::new, |own| {
        format!(". {SAVE_REPLACES}, so use a separate file for `architecture`. To keep the counts of the old file, convert it and copy it to {own}")
    });
    Some(format!(
        "also run `{}`{own_file}{regression}",
        words.join(" ")
    ))
}

/// Whether a word sends output to a file, as in `>out.json` or `2>&1`.
fn redirects_output(token: &Token<'_>) -> bool {
    token.text.contains('>') && token.unquoted().is_none()
}

const REGRESSION_FILES: [&str; 2] = ["--regression-baseline", "--save-regression-baseline"];

const SAVE_REPLACES: &str = "A save replaces all finding counts in a regression file";

/// The regression file of `architecture` next to the file of `dead-code`. A
/// variable can hold a directory, so it does not give a name.
fn own_regression_file(value: Option<&str>) -> String {
    let is_name = |value: &&str| !value.trim_matches(['"', '\'']).is_empty() && !expands(value);
    let Some(value) = value.filter(is_name) else {
        return "architecture-fallow-regression.json".to_owned();
    };
    let name = value
        .rfind(['/', '\\'])
        .map_or_else(|| usize::from(value.starts_with(['"', '\''])), |at| at + 1);
    format!("{}architecture-{}", &value[..name], &value[name..])
}

/// Whether `architecture` takes an option. A short option can carry its value,
/// as in `-fjson`. The parser accepts `--lean`, and the command rejects it.
fn accepts(option: &str) -> bool {
    let short = !option.starts_with("--");
    let end = option
        .char_indices()
        .nth(2)
        .filter(|_| short)
        .map_or(option.len(), |(at, _)| at);
    option != "--lean" && architecture_accepts(&option[..end])
}

fn option_name(option: &str) -> &str {
    option.split('=').next().unwrap_or(option)
}

/// Whether an option selects issue types or one finding, or asks a question
/// about the module graph.
fn selects_findings(option: &str) -> bool {
    let name = option_name(option);
    matches!(
        name,
        "--only-rules"
            | "--skip-rules"
            | "--finding-id"
            | "--trace"
            | "--trace-file"
            | "--trace-dependency"
            | "--impact-closure"
            | "--symbol-impact"
    ) || name
        .strip_prefix("--")
        .is_some_and(|flag| DEAD_CODE_FLAGS.iter().any(|rule| rule.flag == flag))
}

fn writes_file(option: &str) -> bool {
    matches!(
        option_name(option),
        "--sarif-file" | "--json-file" | "--output-file"
    ) || option.starts_with("-o")
}

fn moved_note(advice: &str) -> String {
    format!(
        "V4 moved cycles, boundary violations and policy violations out of `dead-code`. To keep these checks, {advice}."
    )
}

fn exit_code_note(tokens: &[Token<'_>], launcher: usize) -> Option<String> {
    let args = options_part(&tokens[launcher + 1..]);
    // These options already give v3 and v4 the same exit code.
    let explicit = |token: &Token<'_>| {
        matches!(
            token.text,
            "--report-only"
                | "--no-findings-gate"
                | "--fail-on-findings"
                | "--fail-on-issues"
                | "--ci"
        )
    };
    if subcommand(args).is_some() || asks_for_text(args) || args.iter().any(explicit) {
        return None;
    }
    let mut format = output_format(args.iter().map(|token| token.text));
    if format == "human" {
        let variable = |token: &Token<'_>| token.text.starts_with("FALLOW_FORMAT=");
        let token = tokens[..launcher].iter().find(|token| variable(token));
        format = token.map_or(format, |token| {
            token.text["FALLOW_FORMAT=".len()..].trim_matches(['"', '\''])
        });
    }
    let machine = matches!(format, "json" | "sarif" | "codeclimate")
        || ["github-", "gitlab-", "pr-comment-", "review-"]
            .iter()
            .any(|prefix| format.starts_with(prefix));
    machine.then(|| {
        format!(
            "V3 exited 0 for this `{format}` report. V4 exits 1 when a finding fails a gate. Add `--no-findings-gate` to keep exit code 0."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::support::yaml::parse_with_locations;
    use super::*;

    #[test]
    fn dead_code_calls_name_the_architecture_command() {
        for (script, command) in [
            ("fallow dead-code", "`fallow architecture`"),
            (
                "npx fallow check --changed-since main --production --top 5 --fail-on-issues",
                "`npx fallow architecture --changed-since main --production --fail-on-findings`",
            ),
            (
                "fallow --root 'my app' dead-code --format json > out.json",
                "`fallow --root 'my app' architecture --format json` with its own report file",
            ),
            (
                "fallow . dead-code -rapp -capp/local.json -fjson --lean",
                "`fallow . architecture -rapp -capp/local.json -fjson`.",
            ),
            (
                "fallow dead-code > out.txt --root app",
                "`fallow architecture --root app` with its own",
            ),
            (
                "fallow dead-code --diff-stdin < changes.diff",
                "`fallow architecture --diff-stdin < changes.diff`.",
            ),
            ("exec fallow dead-code", "`exec fallow architecture`"),
            (
                "fallow dead-code -o dead.txt --baseline b.json",
                "`fallow architecture --baseline b.json` with its own report file",
            ),
            (
                "fallow dead-code --save-regression-baseline ci/counts.json --quiet",
                "`fallow architecture --save-regression-baseline ci/architecture-counts.json --quiet`",
            ),
            (
                "fallow dead-code --fail-on-regression --regression-baseline='my counts.json'",
                "`fallow architecture --fail-on-regression --regression-baseline 'architecture-my counts.json'`",
            ),
            (
                "fallow dead-code --save-regression-baseline --quiet",
                "`fallow architecture --save-regression-baseline architecture-fallow-regression.json --quiet`",
            ),
            (
                "fallow dead-code --root \"$ROOT\" --save-regression-baseline \"\"",
                "--save-regression-baseline architecture-fallow-regression.json`",
            ),
            (
                "fallow dead-code --save-regression-baseline 2>&1",
                "`fallow architecture --save-regression-baseline architecture-fallow-regression.json` with its own report file",
            ),
            (
                "fallow dead-code --regression-baseline a.json --save-regression-baseline b.json app",
                "--save-regression-baseline architecture-b.json app`. A save replaces all finding counts in a regression file, so use a separate file for `architecture`. To keep the counts of the old file, convert it and copy it to architecture-a.json",
            ),
        ] {
            let notes = script_notes(script);
            assert_eq!(notes.len(), 1, "{script}: {notes:?}");
            assert!(notes[0].contains(command), "{script}: {notes:?}");
        }
        for script in [
            "fallow dead-code && fallow architecture",
            "fallow && fallow dead-code",
            "fallow dead-code --unused-files",
            "fallow dead-code --only-rules unused-file",
            "fallow dead-code --skip-rules unused-file",
            "fallow dead-code --trace src/a.ts:x",
            "fallow duplication",
            "echo fallow dead-code",
        ] {
            assert_eq!(script_notes(script), Vec::<String>::new(), "{script}");
        }
        for script in [
            "fallow --only-analyses health && fallow dead-code",
            "fallow --skip architecture && fallow dead-code",
            "fallow --version && fallow dead-code",
            "fallow architecture --help && fallow dead-code",
            "fallow dead-code && fallow --skip dead-code",
        ] {
            assert_eq!(script_notes(script).len(), 1, "{script}");
        }
    }

    #[test]
    fn bare_machine_reports_name_the_exit_code() {
        for script in [
            "fallow --format json",
            "npx fallow -f sarif > out.sarif",
            "fallow --only-analyses health --format=codeclimate",
            "fallow --format review-github",
            "fallow . -f json",
            "FALLOW_FORMAT=json fallow",
        ] {
            let notes = script_notes(script);
            assert_eq!(notes.len(), 1, "{script}: {notes:?}");
            assert!(notes[0].contains("--no-findings-gate"), "{notes:?}");
        }
        for script in [
            "fallow",
            "fallow --format compact",
            "fallow --format json --report-only",
            "fallow --format json --no-findings-gate",
            "fallow --format json --fail-on-issues",
            "fallow --ci",
            "fallow health --format json",
        ] {
            assert_eq!(script_notes(script), Vec::<String>::new(), "{script}");
        }
    }

    fn lines(notes: Vec<Line>) -> Vec<usize> {
        notes.into_iter().map(|(line, _)| line).collect()
    }

    #[test]
    fn a_job_is_the_scope_of_a_workflow_note() {
        let source = "\
jobs:
  alone:
    steps:
      - run: npm ci
      - run: |
          npm test && \\
          fallow dead-code \\
            --production
  pair:
    steps:
      - run: fallow dead-code
      - uses: fallow-rs/fallow@v3
  action:
    steps:
      - uses: fallow-rs/fallow@v3
        with:
          command: dead-code
          regression-baseline: counts.json
  selected:
    steps:
      - uses: fallow-rs/fallow@v3
        with:
          command: check
          issue-types: unused-files, unused-exports
  report:
    steps:
      - run: fallow --format json
";
        let document = parse_with_locations(source).unwrap();
        let notes = workflow_notes(source, document.root());
        assert!(notes[0].1.contains("`fallow architecture --production`"));
        assert!(notes[1].1.contains("its own regression file"), "{notes:?}");
        assert_eq!(lines(notes), [7, 15, 27]);
    }

    #[test]
    fn gitlab_jobs_and_shell_files_get_notes() {
        let source = "\
alone:
  script:
    - fallow dead-code
pair:
  script:
    - fallow dead-code
    - fallow architecture
template:
  variables:
    FALLOW_COMMAND: dead-code
flow:
  script: [\"npm ci\", [\"fallow dead-code\"]]
";
        let document = parse_with_locations(source).unwrap();
        assert_eq!(lines(gitlab_notes(source, document.root())), [3, 10, 12]);
        let shared = format!("variables:\n  FALLOW_REGRESSION_BASELINE: a.json\n{source}");
        let document = parse_with_locations(&shared).unwrap();
        let notes = gitlab_notes(&shared, document.root());
        assert!(notes[1].1.contains("its own regression file"), "{notes:?}");
        let shared = format!("variables:\n  FALLOW_ARGS: --regression-baseline a.json\n{source}");
        let document = parse_with_locations(&shared).unwrap();
        let notes = gitlab_notes(&shared, document.root());
        assert!(notes[1].1.contains("its own regression file"), "{notes:?}");
        let circle = "steps:\n  - run: fallow dead-code\n  - run: echo done\n";
        assert_eq!(lines(file_notes(circle, true)), [2]);
        let make = "lint:\n\t@fallow dead-code \\\n\t  --production\nall:\n\tfallow\n";
        assert_eq!(lines(file_notes(make, true)), [2]);
        let same = "lint:\n\tfallow dead-code\n\tfallow architecture\n";
        assert_eq!(lines(file_notes(same, true)), [0; 0]);
        let shell = "if true; then\n  fallow dead-code\nfi\nfallow architecture\n";
        assert_eq!(lines(file_notes(shell, false)), [0; 0]);
    }
}
