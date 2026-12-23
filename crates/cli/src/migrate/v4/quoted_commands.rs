//! Commands in a quoted argument, as in `concurrently "fallow check" "tsc"`,
//! and in a command substitution.

use super::super::health_gates::{HealthGateOptions, SecurityScope};
use super::{
    Change, Rewrite, Token, command_position, commands, invocation_text, is_fallow, paths,
    rewrite_command_inner,
};

/// The arguments that a program runs as a command line.
#[derive(Clone, Copy)]
enum Commands {
    /// The word after an option cluster with `c`, as in `sh -ec "..."`.
    ShellScript,
    /// The value of one of these options.
    Option(&'static [&'static str]),
    /// Each positional argument. The listed options take no value.
    Each(&'static [&'static str]),
    /// The first positional argument. The listed options take no value.
    First(&'static [&'static str]),
}

const RUNNERS: &[(&[&str], Commands)] = &[
    (&["bash", "dash", "sh", "zsh"], Commands::ShellScript),
    (&["cmd"], Commands::Option(&["/c", "/k", "//c", "//k"])),
    (
        &["powershell", "pwsh"],
        Commands::Option(&["-c", "-command"]),
    ),
    (&["nodemon"], Commands::Option(&["-x", "--exec"])),
    (&["chokidar"], Commands::Option(&["-c", "--command"])),
    (
        &["concurrently"],
        Commands::Each(&[
            "-g",
            "--group",
            "-i",
            "--handle-input",
            "-k",
            "--kill-others",
            "--kill-others-on-fail",
            "--no-color",
            "--pad-prefix",
            "-r",
            "--raw",
            "--timings",
        ]),
    ),
    (
        &["npm-run-all", "npm-run-all2", "run-p", "run-s"],
        Commands::Each(&[
            "--aggregate-output",
            "-c",
            "--continue-on-error",
            "-l",
            "--print-label",
            "-n",
            "--print-name",
            "-p",
            "--parallel",
            "-r",
            "--race",
            "-s",
            "--sequential",
            "--serial",
            "--silent",
        ]),
    ),
    (&["start-server-and-test"], Commands::Each(&[])),
    (&["cross-env-shell"], Commands::First(&[])),
    (
        &["watchexec"],
        Commands::First(&["-c", "--clear", "-q", "--quiet", "-r", "--restart"]),
    ),
];

impl Commands {
    fn of(program: &str) -> Option<Self> {
        RUNNERS
            .iter()
            .find(|(names, _)| names.contains(&program))
            .map(|(_, commands)| *commands)
    }

    /// The indexes of the quoted words that the program runs. Another word can
    /// be a label, a file or data, so the rewrite does not edit it.
    fn indexes(self, args: &[Token<'_>]) -> Vec<usize> {
        let positionals = |switches: &'static [&'static str]| {
            args.iter()
                .enumerate()
                .take_while(|(_, token)| token.text != "--")
                .filter(move |&(index, token)| {
                    !token.text.starts_with('-')
                        && !index
                            .checked_sub(1)
                            .is_some_and(|before| takes_value(args[before].text, switches))
                })
                .map(|(index, _)| index)
        };
        let mut found: Vec<usize> = match self {
            Self::ShellScript => shell_script(args).into_iter().collect(),
            Self::Option(names) => option_command(args, names).into_iter().collect(),
            Self::Each(switches) => positionals(switches).collect(),
            Self::First(switches) => positionals(switches)
                .find(|&index| !is_assignment(args[index].text))
                .into_iter()
                .collect(),
        };
        // Quotes later in a word are a part of a value, as in `label="..."`.
        // Only an option such as `--exec="..."` has its command there.
        let option = matches!(self, Self::Option(_));
        found.retain(|&index| {
            args.get(index).is_some_and(|token| {
                token.text.starts_with(['"', '\'']) || (option && token.text.starts_with('-'))
            })
        });
        found
    }
}

/// Whether the next word can be the value of this option or the target of
/// this redirection.
fn takes_value(word: &str, switches: &[&str]) -> bool {
    word.ends_with(['<', '>'])
        || (word.starts_with('-') && !word.contains('=') && !switches.contains(&word))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

/// The script of `sh -c`. The words after it are `$0`, `$1` and so on.
fn shell_script(args: &[Token<'_>]) -> Option<usize> {
    let mut index = 0;
    loop {
        let cluster = args.get(index)?.text.strip_prefix('-')?;
        let named = cluster.starts_with('-');
        let option_name = !named && cluster.ends_with(['o', 'O']);
        if !named && cluster.contains('c') {
            let plain = cluster.bytes().all(|byte| byte.is_ascii_alphabetic());
            return (plain && !cluster.contains(['o', 'O'])).then_some(index + 1);
        }
        index += if option_name { 2 } else { 1 };
    }
}

/// The value of the option that takes a command, or the word that has both.
/// The options after a script file belong to the script.
fn option_command(args: &[Token<'_>], names: &[&str]) -> Option<usize> {
    let slashes = names.contains(&"/c");
    let is_option = |word: &str| word.starts_with('-') || (slashes && word.starts_with('/'));
    // The patterns of `chokidar` come before its command option.
    let patterns_first = names.contains(&"--command");
    for (index, token) in args.iter().enumerate() {
        let word = token.text;
        let name = word.split_once('=').map_or(word, |(name, _)| name);
        if names.iter().any(|want| want.eq_ignore_ascii_case(name)) {
            return Some(if name.len() < word.len() {
                index
            } else {
                index + 1
            });
        }
        let script = !is_option(word)
            && !index
                .checked_sub(1)
                .is_some_and(|at| is_option(args[at].text));
        if word == "--" || word.eq_ignore_ascii_case("-file") || (script && !patterns_first) {
            return None;
        }
    }
    None
}

/// Programs that print or store a quoted argument.
const TEXT_PROGRAMS: &[&str] = &["echo", "gh", "git", "grep", "printf", "rg", "sed"];

/// The levels of quotes and substitutions that the rewrite reads. Without a
/// limit, a line with many levels takes exponential time.
const MAX_DEPTH: usize = 4;

/// The options of a rewrite.
#[derive(Clone, Copy, Default)]
pub(super) struct Mode {
    pub health_gates: bool,
    pub preserve: bool,
    pub security: SecurityScope,
    depth: usize,
}

impl Mode {
    pub(super) const fn gates(gates: HealthGateOptions) -> Self {
        Self {
            health_gates: true,
            preserve: gates.preserve,
            security: gates.security,
            depth: 0,
        }
    }

    fn nested(self) -> Option<Self> {
        (self.depth < MAX_DEPTH).then_some(Self {
            depth: self.depth + 1,
            ..self
        })
    }
}

/// The position and the name of the program that a command starts, without its
/// path.
fn program<'a>(tokens: &[Token<'a>]) -> Option<(usize, &'a str)> {
    let index = (0..tokens.len()).find(|&index| {
        let word = tokens[index].text;
        !word.starts_with('-')
            && command_position(&tokens[..index])
            && !command_position(&tokens[..=index])
    })?;
    let name = tokens[index].text.rsplit(['/', '\\']).next()?;
    let name = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name);
    Some((index, name))
}

/// The range of the text inside the quotes that end a word.
fn quoted(line: &str, token: &Token<'_>) -> Option<(usize, usize)> {
    let raw = &line[token.start..token.end];
    let open = raw.find(['"', '\''])?;
    let quote = &raw[open..=open];
    let end = raw.len().checked_sub(1).filter(|end| *end > open)?;
    raw.ends_with(quote)
        .then_some((token.start + open + 1, token.start + end))
}

/// Rewrite the quoted commands of one command that is not Fallow itself.
pub(super) fn check(
    line: &str,
    tokens: &[Token<'_>],
    mode: Mode,
    changes: &mut Vec<Change>,
    out: &mut Rewrite,
) {
    let Some(mode) = mode.nested() else {
        return;
    };
    if tokens.iter().any(|token| is_fallow(token.text)) {
        return;
    }
    let (args_start, name) = program(tokens).map_or((0, ""), |(index, name)| (index + 1, name));
    if TEXT_PROGRAMS.contains(&name) {
        return;
    }
    let run: Vec<usize> = Commands::of(name)
        .map_or_else(Vec::new, |commands| commands.indexes(&tokens[args_start..]));
    for (index, token) in tokens.iter().enumerate() {
        let Some((start, end)) = quoted(line, token) else {
            continue;
        };
        let inner = &line[start..end];
        // One word is a path to the binary, without a command to migrate.
        if !inner.contains("fallow") || !inner.trim().contains(char::is_whitespace) {
            continue;
        }
        let escaped = inner.contains('\\');
        let plain = inner.replace("\\\"", "\"");
        let found = rewrite_command_inner(&plain, mode);
        let runs = index
            .checked_sub(args_start)
            .is_some_and(|index| run.contains(&index));
        // The program can print other text, so a note needs a removed name.
        if !runs && !is_old_command(&plain, &found) {
            continue;
        }
        let quote = &line[end..=end];
        match found.text {
            Some(text) if runs && !escaped && !text.contains(quote) => {
                changes.push((start, end, text));
            }
            Some(text) if runs => out.skipped.push(format!(
                "`{}` has a Fallow command in quotes. Use `{text}` there",
                invocation_text(line, tokens)
            )),
            Some(text) => out.skipped.push(format!(
                "`{}` has the quoted text `{inner}`. If it runs as a command, use `{text}` there",
                invocation_text(line, tokens)
            )),
            None => {}
        }
        if runs {
            out.notices.extend(found.notices);
        }
        out.skipped.extend(found.skipped);
    }
}

/// The outer texts in `$(...)` of a line.
pub(super) fn substitution_texts(line: &str) -> impl Iterator<Item = &str> {
    let mut done = 0;
    line.match_indices("$(").filter_map(move |(at, open)| {
        // The caller reads a substitution inside another one.
        if at < done {
            return None;
        }
        let rest = &line[at + open.len()..];
        let mut depth = 1_usize;
        let end = rest.bytes().position(|byte| {
            match byte {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            depth == 0
        })?;
        done = at + open.len() + end;
        Some(&rest[..end])
    })
}

/// Programs that run each quoted argument as a command line. The rewrite does
/// not edit these arguments.
const QUOTED_RUNNERS: &[&str] = &["entr", "eval", "onchange", "parallel", "retry", "ssh", "su"];

/// The commands in the quotes of a command that is not Fallow itself. A
/// launcher can come before the program that runs the quotes, as in
/// `timeout 9 bash -c "..."`.
pub(super) fn nested_commands(line: &str, tokens: &[Token<'_>]) -> Vec<String> {
    for (at, token) in tokens.iter().enumerate() {
        let name = token.text.rsplit(['/', '\\']).next().unwrap_or_default();
        let args = &tokens[at + 1..];
        if at == 0 && TEXT_PROGRAMS.contains(&name) {
            break;
        }
        let indexes = match Commands::of(name) {
            Some(commands) => commands.indexes(args),
            None if QUOTED_RUNNERS.contains(&name) => (0..args.len()).collect(),
            None => continue,
        };
        return indexes
            .into_iter()
            .filter_map(|index| quoted(line, args.get(index)?))
            .map(|(start, end)| line[start..end].replace("\\\"", "\""))
            .collect();
    }
    Vec::new()
}

/// Notes for the commands in `$(...)`. The rewrite does not edit them.
pub(super) fn substitutions(line: &str, mode: Mode) -> Vec<String> {
    let mut notes = Vec::new();
    let Some(mode) = mode.nested() else {
        return notes;
    };
    for inner in substitution_texts(line) {
        if !inner.contains("fallow") {
            continue;
        }
        let found = rewrite_command_inner(inner, mode);
        if !is_old_command(inner, &found) {
            continue;
        }
        notes.extend(found.text.map(|text| {
            format!("`$({inner})` runs Fallow in a command substitution. Use `$({text})`")
        }));
        notes.extend(found.skipped);
    }
    notes
}

/// The replacement for a removed command name in an argument list, as in
/// `spawn("fallow", ["dupes"])`.
pub(in super::super) fn argument_list_note(line: &str) -> Option<String> {
    let mut words = line
        .split(['"', '\''])
        .skip_while(|word| !is_fallow(word))
        .skip(1);
    let between = words.next()?;
    let name = words.next()?;
    let list = between.contains(',') && between.chars().all(|ch| ", [(\t".contains(ch));
    let row = paths::lookup(name).filter(|row| list && row.kind == paths::Kind::Removed)?;
    Some(format!(
        "Use `{}` for `{name}` in this argument list.",
        row.new
    ))
}

/// Whether a text starts with a Fallow command.
fn starts_fallow(text: &str) -> bool {
    commands(text).first().is_some_and(|tokens| {
        tokens
            .iter()
            .position(|token| is_fallow(token.text))
            .is_some_and(|launcher| command_position(&tokens[..launcher]))
    })
}

/// Whether a text has a Fallow command that needs an edit.
fn is_old_command(text: &str, found: &Rewrite) -> bool {
    found.text.is_some()
        || fallow_commands(text).any(|command| !super::path_hints(command).is_empty())
}

/// The parts of a text that start with a Fallow command. Prose names Fallow
/// after other words.
fn fallow_commands(text: &str) -> impl Iterator<Item = &str> {
    text.split(['"', '\'', '`', '(', ')', ';', '|', '&'])
        .map(str::trim)
        .filter(|part| starts_fallow(part))
}

/// Whether a text can run Fallow.
pub(in super::super) fn can_run_fallow(text: &str) -> bool {
    fallow_commands(text).next().is_some()
}

/// The commands in backticks, as in Markdown text.
pub(in super::super) fn code_spans(line: &str) -> impl Iterator<Item = &str> {
    line.split('`')
        .skip(1)
        .step_by(2)
        .filter(|span| starts_fallow(span))
}

/// The 1-based lines of a guide that name a removed command in a code span or
/// on a line of a code block.
pub fn removed_command_lines(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let block = Some(line.trim()).filter(|line| starts_fallow(line));
        if code_spans(line)
            .chain(block)
            .any(|command| !super::path_hints(command).is_empty())
        {
            found.push(index + 1);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::rewrite_command;
    use super::*;

    #[test]
    fn commands_in_the_quotes_of_a_runner_are_rewritten() {
        for (line, expected) in [
            (
                "concurrently \"fallow check\" \"tsc\"",
                "concurrently \"fallow dead-code\" \"tsc\"",
            ),
            ("sh -c \"fallow dupes\"", "sh -c \"fallow duplication\""),
            (
                "npx run-p 'fallow check' 'npx fallow dupes'",
                "npx run-p 'fallow dead-code' 'npx fallow duplication'",
            ),
            (
                "CI=1 /bin/bash -c 'tsc && fallow check --unused-files'",
                "CI=1 /bin/bash -c 'tsc && fallow dead-code --only-rules unused-file'",
            ),
            (
                "nodemon --exec=\"fallow check\"",
                "nodemon --exec=\"fallow dead-code\"",
            ),
            (
                "sh -c \"concurrently 'fallow check'\"",
                "sh -c \"concurrently 'fallow dead-code'\"",
            ),
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text.as_deref(), Some(expected), "{line}");
            assert!(rewrite.skipped.is_empty(), "{line}: {:?}", rewrite.skipped);
        }
    }

    #[test]
    fn unsafe_quoted_commands_get_a_note() {
        for line in [
            "my-runner \"fallow check\"",
            "sh -c \"fallow check --config \\\"a b.json\\\"\"",
            "sh -c \"fallow check $ARGS\"",
            "REPORT=$(fallow check --format json)",
            "cat <<< \"$(fallow dupes)\"",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}: {:?}", rewrite.skipped);
        }
        for line in [
            "git commit -m \"fallow dupes\"",
            "concurrently \"fallow dead-code\" \"tsc\"",
            "sh -c \"echo fallow\"",
            "notify \"Checking fallow agent command guard...\"",
            "notify \"Update to fallow ${VERSION} from $URL\"",
            "notify \"fallow ${VERSION} (signed)\"",
            "BIN=\"$(command -v fallow 2> /dev/null)\"",
            "REPORT=$(fallow dead-code --format json)",
        ] {
            assert_eq!(rewrite_command(line), Rewrite::default(), "{line}");
        }
    }

    #[test]
    fn only_the_command_arguments_of_a_runner_are_rewritten() {
        for (line, expected) in [
            (
                "bash -eo pipefail -c \"fallow check\" _ \"fallow dupes\"",
                Some("bash -eo pipefail -c \"fallow dead-code\" _ \"fallow dupes\""),
            ),
            (
                "concurrently -k -n \"fallow check\" \"fallow check\"",
                Some("concurrently -k -n \"fallow check\" \"fallow dead-code\""),
            ),
            (
                "chokidar \"src/**\" -c \"fallow check\"",
                Some("chokidar \"src/**\" -c \"fallow dead-code\""),
            ),
            (
                "cmd /d /c \"fallow check\"",
                Some("cmd /d /c \"fallow dead-code\""),
            ),
            (
                "pwsh -NoProfile -Command \"fallow check\"",
                Some("pwsh -NoProfile -Command \"fallow dead-code\""),
            ),
            (
                "watchexec -e ts \"fallow check\"",
                Some("watchexec -e ts \"fallow dead-code\""),
            ),
            (
                "cross-env-shell CI=1 \"fallow check\"",
                Some("cross-env-shell CI=1 \"fallow dead-code\""),
            ),
            ("sh -c 'printf \"%s\" \"$1\"' _ \"fallow check\"", None),
            ("sh -c -e \"fallow check\"", None),
            ("bash run.sh -c \"fallow check\"", None),
            ("bash -e run.sh -c \"fallow check\"", None),
            ("LABEL=\"fallow check\" concurrently \"tsc\" \"vite\"", None),
            ("concurrently --names=\"fallow check\" \"tsc\"", None),
            ("run-p build -- \"fallow check\"", None),
            ("nodemon app.js \"fallow check\"", None),
            ("nodemon app.js --exec \"fallow check\"", None),
            ("pwsh -File run.ps1 -Command \"fallow check\"", None),
            ("watchexec node \"fallow check\"", None),
            ("onchange \"src/**\" \"fallow check\"", None),
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text.as_deref(), expected, "{line}");
            let notes = line.matches("fallow").count() - usize::from(expected.is_some());
            assert_eq!(
                rewrite.skipped.len(),
                notes,
                "{line}: {:?}",
                rewrite.skipped
            );
        }
    }

    #[test]
    fn many_levels_end_in_a_short_time() {
        let nested = format!(
            "{}fallow audit{}",
            "$(sh -c \"".repeat(200),
            "\")".repeat(200)
        );
        let start = std::time::Instant::now();
        rewrite_command(&nested);
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(rewrite_command("A=$(B=$(fallow dupes))").skipped.len(), 1);
    }

    #[test]
    fn an_argument_list_names_the_new_command() {
        let note = argument_list_note("spawn(\"fallow\", [\"dupes\", \"--quiet\"])").unwrap();
        assert!(note.contains("`duplication`"), "{note}");
        for line in ["spawn('fallow', ['audit'])", "{\"fallow\": \"check\"}"] {
            assert!(argument_list_note(line).is_none(), "{line}");
        }
    }
}
