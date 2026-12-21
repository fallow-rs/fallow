//! Commands in a quoted argument, as in `concurrently "fallow check" "tsc"`,
//! and in a command substitution.

use super::{
    Change, Rewrite, Token, command_position, commands, invocation_text, is_fallow, paths,
    rewrite_command_inner,
};

/// Programs that run each quoted argument as a command line.
const RUNNERS: &[&str] = &[
    "bash",
    "chokidar",
    "cmd",
    "concurrently",
    "cross-env-shell",
    "dash",
    "nodemon",
    "npm-run-all",
    "npm-run-all2",
    "onchange",
    "powershell",
    "pwsh",
    "run-p",
    "run-s",
    "sh",
    "start-server-and-test",
    "watchexec",
    "zsh",
];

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
    depth: usize,
}

impl Mode {
    pub(super) const fn gates(preserve: bool) -> Self {
        Self {
            health_gates: true,
            preserve,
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

/// The name of the program that a command starts, without its path.
fn program<'a>(tokens: &[Token<'a>]) -> Option<&'a str> {
    let index = (0..tokens.len()).find(|&index| {
        let word = tokens[index].text;
        !word.starts_with('-')
            && command_position(&tokens[..index])
            && !command_position(&tokens[..=index])
    })?;
    let name = tokens[index].text.rsplit(['/', '\\']).next()?;
    Some(
        name.strip_suffix(".cmd")
            .or_else(|| name.strip_suffix(".exe"))
            .unwrap_or(name),
    )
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
    let program = program(tokens).unwrap_or_default();
    if TEXT_PROGRAMS.contains(&program) {
        return;
    }
    let runner = RUNNERS.contains(&program);
    for token in tokens {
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
        // An unknown program can print the text, so a note needs a removed name.
        if !runner && !is_old_command(&plain, &found) {
            continue;
        }
        let quote = &line[end..=end];
        match found.text {
            Some(text) if runner && !escaped && !text.contains(quote) => {
                changes.push((start, end, text));
            }
            Some(text) => out.skipped.push(format!(
                "`{}` has a Fallow command in quotes. Use `{text}` there",
                invocation_text(line, tokens)
            )),
            None => {}
        }
        if runner {
            out.notices.extend(found.notices);
        }
        out.skipped.extend(found.skipped);
    }
}

/// Notes for the commands in `$(...)`. The rewrite does not edit them.
pub(super) fn substitutions(line: &str, mode: Mode) -> Vec<String> {
    let mut notes = Vec::new();
    let Some(mode) = mode.nested() else {
        return notes;
    };
    let mut done = 0;
    for (at, open) in line.match_indices("$(") {
        // The rewrite of the outer command reads a substitution inside it.
        if at < done {
            continue;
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
        });
        let Some(inner) = end.map(|end| &rest[..end]) else {
            continue;
        };
        done = at + open.len() + inner.len();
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
