//! Notes for commands whose result changes in v4 while their text stays valid.
//!
//! `fallow dead-code` has no cycles, boundary violations or policy violations
//! in v4. A bare `fallow` run with a machine format exits 1 when a finding
//! fails a gate, where v3 exited 0.

use super::super::support::yaml::YamlNode;
use super::super::yaml_commands::{Found, command_spans};
use super::{
    DEAD_CODE_FLAGS, Token, architecture_accepts, command_position, commands, first_subcommand,
    first_word, is_fallow, options_part, output_format, requests, rewrite_command,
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

/// The notes for a shell script, a Makefile or another CI configuration.
pub(in super::super) fn file_notes(source: &str) -> Vec<Line> {
    let lines: Vec<&str> = source.lines().map(shell_part).collect();
    let calls = join_lines(lines.iter().enumerate().map(|(at, line)| (at + 1, *line)));
    notes(&calls, false)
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
                    Some(Wrapper::new(step.get("with"), at, &ACTION))
                })
                .collect()
        })
    })
}

/// The notes for a GitLab CI file.
pub(in super::super) fn gitlab_notes(source: &str, root: YamlNode<'_>) -> Vec<Line> {
    let keys = ["script", "before_script", "after_script"];
    job_notes(source, root, &keys, |name, job| {
        let variables = if name == "variables" {
            Some(job)
        } else {
            job.get("variables")
        };
        variables
            .and_then(|map| Some((map, map.get("FALLOW_COMMAND")?.byte_range()?.start)))
            .map(|(map, at)| Wrapper::new(Some(map), at, &GITLAB))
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
    advice: "add a job with `FALLOW_COMMAND: architecture`",
};

/// A CI wrapper step, as the command line that it runs.
struct Wrapper {
    at: usize,
    text: String,
    advice: &'static str,
}

impl Wrapper {
    fn new(map: Option<YamlNode<'_>>, at: usize, inputs: &Inputs) -> Self {
        let get = |key| {
            map.and_then(|map| map.get(key)?.as_str())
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
        Self {
            at,
            text,
            advice: inputs.advice,
        }
    }
}

fn job_notes(
    source: &str,
    jobs: YamlNode<'_>,
    keys: &[&str],
    wrappers: impl Fn(&str, YamlNode<'_>) -> Vec<Wrapper>,
) -> Vec<Line> {
    let line_of = |at: usize| source[..at].matches('\n').count();
    let lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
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
        let calls = job_commands(&lines[*start..end.max(*start)], *start, keys);
        let wrappers = wrappers(name, *job);
        let covered = wrappers.iter().any(|step| keeps_architecture(&step.text));
        found.extend(notes(&calls, covered));
        if covered || calls.iter().any(|(_, text)| keeps_architecture(text)) {
            continue;
        }
        found.extend(wrappers.iter().filter_map(|step| {
            let tokens = commands(&step.text).into_iter().next()?;
            architecture_command(&step.text, &tokens, 0)?;
            Some((line_of(step.at) + 1, moved_note(step.advice)))
        }));
    }
    found
}

/// The commands of one job, each with its continued lines.
fn job_commands(lines: &[String], first: usize, keys: &[&str]) -> Vec<Line> {
    let mut parts = Vec::new();
    for found in command_spans(lines, keys, |_| true) {
        match found {
            Found::Command { line, start, end } => {
                parts.push((first + line + 1, lines[line][start..end].to_owned()));
            }
            Found::Folded { line, end } => {
                let text: Vec<&str> = lines[line..end].iter().map(|line| line.trim()).collect();
                parts.push((first + line + 1, text.join(" ")));
            }
            Found::Escaped { .. } => {}
        }
    }
    join_lines(parts.iter().map(|(line, text)| (*line, text.as_str())))
}

fn join_lines<'a>(lines: impl Iterator<Item = (usize, &'a str)>) -> Vec<Line> {
    let mut joined: Vec<Line> = Vec::new();
    let mut open = false;
    for (line, text) in lines {
        let body = text.trim_end();
        let part = body.strip_suffix('\\');
        let continues = part.is_some();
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
            found.extend(exit_code_note(&tokens[launcher + 1..]).map(|note| (*line, note)));
        }
    }
    found
}

/// Whether a script runs the architecture analysis.
fn keeps_architecture(script: &str) -> bool {
    requests(script, |args| {
        let Some(at) = first_subcommand(args) else {
            return is_bare(args)
                && analyses(args, ["--only", "--only-analyses"])
                    .is_none_or(|list| lists(list, &["architecture", "dead-code", "check"]))
                && !analyses(args, ["--skip", "--skip-analyses"])
                    .is_some_and(|list| lists(list, &["architecture"]));
        };
        args[at].text == "architecture"
    })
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

fn is_bare(args: &[Token<'_>]) -> bool {
    let redirect = |token: &Token<'_>| token.text.contains(['<', '>']);
    first_word(args).is_none_or(|at| args[..=at].iter().any(redirect))
        && !args
            .iter()
            .any(|token| matches!(token.text, "--help" | "-h" | "--version" | "-v" | "-V"))
}

/// The `fallow architecture` form of a `dead-code` call that reported all
/// issue types. It keeps the options that `architecture` also has.
fn architecture_command(line: &str, tokens: &[Token<'_>], launcher: usize) -> Option<String> {
    let args = options_part(&tokens[launcher + 1..]);
    let at = first_subcommand(args)?;
    if !matches!(args[at].text, "dead-code" | "check")
        || args.iter().any(|token| selects_findings(token.text))
    {
        return None;
    }
    let raw = |token: &Token<'_>| line[token.start..token.end].to_owned();
    let mut words: Vec<String> = tokens[..=launcher].iter().map(raw).collect();
    let mut keep = true;
    let mut report_file = false;
    for (index, token) in args.iter().enumerate() {
        if index == at {
            words.push("architecture".to_owned());
            keep = true;
            continue;
        }
        if token.text.contains(['<', '>']) && token.unquoted().is_none() {
            report_file = true;
            break;
        }
        if token.text.starts_with('-') {
            let file = writes_file(token.text);
            report_file |= file;
            keep = !file && architecture_accepts(token.text);
        }
        if keep {
            words.push(raw(token));
        }
    }
    let own_file = if report_file {
        " with its own report file"
    } else {
        ""
    };
    Some(format!("also run `{}`{own_file}", words.join(" ")))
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
            | "--finding-id"
            | "--trace"
            | "--trace-file"
            | "--trace-dependency"
            | "--impact-closure"
            | "--symbol-impact"
            | "--help"
            | "-h"
    ) || name
        .strip_prefix("--")
        .is_some_and(|flag| DEAD_CODE_FLAGS.iter().any(|rule| rule.flag == flag))
}

fn writes_file(option: &str) -> bool {
    matches!(
        option_name(option),
        "--sarif-file" | "--json-file" | "--output-file" | "-o"
    )
}

fn moved_note(advice: &str) -> String {
    format!(
        "V4 moved cycles, boundary violations and policy violations out of `dead-code`. To keep these checks, {advice}."
    )
}

fn exit_code_note(args: &[Token<'_>]) -> Option<String> {
    let args = options_part(args);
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
    if first_subcommand(args).is_some() || !is_bare(args) || args.iter().any(explicit) {
        return None;
    }
    let format = output_format(args.iter().map(|token| token.text));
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
                "fallow dead-code -o dead.txt --baseline b.json",
                "`fallow architecture --baseline b.json` with its own report file",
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
        assert_eq!(lines(notes), [6, 14, 25]);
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
";
        let document = parse_with_locations(source).unwrap();
        assert_eq!(lines(gitlab_notes(source, document.root())), [3, 10]);
        let circle = "steps:\n  - run: fallow dead-code\n  - run: echo done\n";
        assert_eq!(lines(file_notes(circle)), [2]);
        let make = "lint:\n\t@fallow dead-code \\\n\t  --production\nall:\n\tfallow\n";
        assert_eq!(lines(file_notes(make)), [0; 0]);
    }
}
