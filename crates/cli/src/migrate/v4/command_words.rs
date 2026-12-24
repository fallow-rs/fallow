//! The words of each command in a shell line.

use super::{Quoting, Token};

/// The commands of a line with the parentheses of a subshell in their words.
pub(super) fn grouped_commands(line: &str) -> Vec<Vec<Token<'_>>> {
    let mut out = vec![Vec::new()];
    let mut start = None::<usize>;
    let mut quoting = Quoting::default();
    for (index, &byte) in line.as_bytes().iter().enumerate() {
        if quoting.covers(byte) {
            start.get_or_insert(index);
            continue;
        }
        if byte == b'#' && start.is_none() {
            break;
        }
        // A line break ends a command, as in a script with several lines.
        let bytes = line.as_bytes();
        // `2>&1` and `&>out.txt` are redirections.
        let redirects = byte == b'&'
            && (bytes.get(index + 1) == Some(&b'>') || (index > 0 && bytes[index - 1] == b'>'));
        let separator = matches!(byte, b';' | b'|' | b'&' | b'\n' | b'\r') && !redirects;
        if byte.is_ascii_whitespace() || separator {
            if let Some(from) = start.take() {
                push_token(&mut out, line, from, index);
            }
            if separator {
                out.push(Vec::new());
            }
            continue;
        }
        // `health>out.json` is a value and a redirection. `2>` is one word.
        if matches!(byte, b'<' | b'>')
            && let Some(from) = start.filter(|&from| is_value(&line[from..index]))
        {
            push_token(&mut out, line, from, index);
            start = None;
        }
        start.get_or_insert(index);
    }
    if let Some(from) = start {
        push_token(&mut out, line, from, line.len());
    }
    out.retain(|command| !command.is_empty());
    out
}

/// Whether a shell word opens a block or a condition. It is not part of the
/// command that comes after it.
pub(super) fn opens_block(word: &str) -> bool {
    matches!(
        word,
        "if" | "elif" | "then" | "else" | "while" | "until" | "do" | "!" | "{"
    )
}

/// Remove the parentheses of a subshell from its first and its last word, as
/// in `(cd app && fallow audit)`. The parentheses of `$(...)`, `<(...)` and
/// `name()` stay in their words.
pub(super) fn ungroup(commands: &mut Vec<Vec<Token<'_>>>) {
    // `true` is the open parenthesis of a subshell.
    let mut open = Vec::new();
    for command in commands.iter_mut() {
        let mut first = true;
        for token in command.iter_mut() {
            let mut quoting = Quoting::default();
            let mut from = 0;
            let mut to = token.text.len();
            for (index, byte) in token.text.bytes().enumerate() {
                if quoting.covers(byte) {
                    continue;
                }
                match byte {
                    b'(' => {
                        let group = first && index == from;
                        from += usize::from(group);
                        open.push(group);
                    }
                    b')' if open.pop() == Some(true) => to = to.min(index),
                    _ => {}
                }
            }
            // A closing parenthesis with text after it is not the end of a word.
            if token.text[to..].bytes().any(|byte| byte != b')') {
                to = token.text.len();
            }
            token.end = token.start + to.max(from);
            token.start += from;
            token.text = &token.text[from..to.max(from)];
            // `( fallow audit )` has the parentheses in words of their own.
            first &= token.text.is_empty() || opens_block(token.text) || token.text == "time";
        }
        command.retain(|token| !token.text.is_empty());
    }
    commands.retain(|command| !command.is_empty());
}

/// Whether the text before a `<` or `>` is a word of its own, and not a file
/// descriptor, the first half of `>>` or a part of a `<dir>` placeholder.
fn is_value(text: &str) -> bool {
    !text.contains('<')
        && !text.ends_with('=')
        && !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'>' | b'&'))
}

fn push_token<'a>(out: &mut [Vec<Token<'a>>], line: &'a str, start: usize, end: usize) {
    if let Some(command) = out.last_mut() {
        command.push(Token {
            start,
            end,
            text: &line[start..end],
            quote: 0,
        });
    }
}

/// The options of `bun`, `bun run` and `yarn run` that take no value. Another
/// option can take `fallow` as its value.
const RUN_SWITCHES: &[&str] = &[
    "--binaries-only",
    "--bun",
    "--if-present",
    "--silent",
    "--smol",
    "--top-level",
    "-B",
    "-T",
    "-b",
    "-s",
];

/// Whether the words before `fallow` start it as a command: nothing, a
/// variable assignment, a shell word such as `exec` or `if`, or a package
/// runner such as `npx`, `pnpm exec`, `yarn dlx`, `yarn run`, `bun`, `bun run`
/// or `bunx`, with its options.
pub(super) fn command_position(prefix: &[Token<'_>]) -> bool {
    let words = prefix.iter().map(|token| token.text).skip_while(|word| {
        matches!(
            *word,
            "exec"
                | "command"
                | "time"
                | "if"
                | "elif"
                | "then"
                | "else"
                | "while"
                | "until"
                | "do"
                | "!"
                | "{"
        ) || word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
    });
    let (options, words): (Vec<&str>, Vec<&str>) = words.partition(|word| word.starts_with('-'));
    match words.as_slice() {
        []
        | ["npx" | "bunx" | "pnpx" | "pnpm" | "yarn"]
        | ["pnpm" | "yarn", "exec" | "dlx"]
        | ["npm" | "bun", "exec" | "x"] => true,
        // Unlike npm and pnpm, these also run the binary of a dependency. In
        // `bun --filter fallow check`, `fallow` is the value of the option.
        ["bun"] | ["bun" | "yarn", "run"] => options
            .iter()
            .all(|option| option.contains('=') || RUN_SWITCHES.contains(option)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::rewrite_command;

    #[test]
    fn a_command_in_a_subshell_gets_an_edit() {
        for script in [
            "(cd app && fallow check) || true",
            "for d in a b; do (cd app && fallow check); done",
            "if (fallow check); then echo ok; fi",
            "{ time (fallow check); }",
        ] {
            let text = rewrite_command(script).text;
            assert_eq!(text, Some(script.replace("check", "dead-code")), "{script}");
        }
    }
}
