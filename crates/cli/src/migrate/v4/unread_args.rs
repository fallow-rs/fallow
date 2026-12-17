//! Changes to one invocation. Keep the byte offsets of the original script
//! so quoting, command separators and unrelated options survive the edit.

use super::super::unread::{Target, canonical};
use super::{Change, Token, first_word, takes_value};

fn word(token: Token<'_>) -> &str {
    token.text.trim_matches(['\'', '"'])
}

fn name(token: Token<'_>) -> &str {
    word(token).split('=').next().unwrap_or_default()
}

fn target(tokens: &[Token<'_>]) -> Option<Target> {
    let index = first_word(tokens)?;
    let command = word(tokens[index]);
    let command = if command == "project" {
        let child = first_word(&tokens[index + 1..])?;
        if word(tokens[index + 1 + child]) != "info" {
            return None;
        }
        "project info"
    } else {
        command
    };
    Target::from_command(command, |flag| tokens.iter().any(|&t| name(t) == flag))
}

/// An argument list can supply the mode as well as options not visible in
/// the script. Leave variable expansion to the project owner.
pub(super) fn dynamic_mode(args: &[Token<'_>]) -> bool {
    first_word(args).is_some_and(|index| {
        let command = word(args[index]);
        matches!(
            command,
            "inspect" | "list" | "security" | "dupes" | "duplication"
        ) || command.contains('$')
            || target(args).is_some()
    })
}

pub(super) fn check(
    line: &str,
    tokens: &[Token<'_>],
    changes: &mut Vec<Change>,
) -> Result<Vec<String>, String> {
    let Some(target) = target(tokens) else {
        return Ok(Vec::new());
    };
    if target == Target::ImpactClosure
        && tokens
            .iter()
            .any(|&t| name(t) == "--fail-on-baseline-growth")
    {
        return Err("Split the command into the trace and a separate `fallow dead-code` gate run. Version 4 rejects --fail-on-baseline-growth with --impact-closure.".into());
    }
    let mut notices = Vec::new();
    let mut args = tokens.iter().copied().peekable();
    while let Some(token) = args.next() {
        let flag = name(token);
        let short = flag.strip_prefix('-').map(|s| s.trim_start_matches('q'));
        let workspace = short.is_some_and(|s| s.starts_with('w'));
        let option = if workspace {
            "--workspace"
        } else {
            canonical(flag)
        };
        if !target.rejects(option) {
            continue;
        }
        let mut end = token.end;
        if takes_value(word(token)) {
            if let Some(value) =
                args.next_if(|next| !next.text.starts_with('-') || next.text == "-")
            {
                end = value.end;
            } else if option != "--save-regression-baseline" {
                return Err(format!("Check the value of {flag} by hand."));
            }
        }
        // A short option can share its word with preceding quiet flags.
        let (start, replacement) = if workspace && flag.starts_with("-q") {
            (
                token.start,
                flag.split('w').next().unwrap_or_default().to_owned(),
            )
        } else {
            (line[..token.start].trim_end().len(), String::new())
        };
        changes.retain(|(from, to, _)| *to <= start || *from >= end);
        changes.push((start, end, replacement));
        let removed = if workspace { "--workspace" } else { flag };
        notices.push(format!(
            "Removed {removed}: it had no effect in version 3 and version 4 rejects it."
        ));
    }
    Ok(notices)
}

#[cfg(test)]
mod tests {
    use super::super::rewrite_command;

    #[test]
    fn remove_only_unused_options_and_keep_their_neighbors() {
        for (old, new, count) in [
            ("--base main list -wapp --files", "project info --files", 2),
            (
                "list --entry-weight --base=HEAD -qw app",
                "project info --entry-weight --base=HEAD -q",
                1,
            ),
            (
                "list --affected-tests --base main --workspace x --production",
                "project info --affected-tests --base main --workspace x",
                1,
            ),
            (
                "inspect --file a.ts --type-aware --type-aware-require complete --no-cache",
                "inspect --file a.ts --no-cache",
                2,
            ),
            (
                "security --no-type-aware -- --type-aware",
                "security -- --type-aware",
                1,
            ),
            ("dupes --type-aware-require=complete", "duplication", 1),
            (
                "list --format github-annotations --report-path-prefix app",
                "project info --format github-annotations",
                1,
            ),
            (
                "dead-code --impact-closure a --summary --baseline b --baseline-base HEAD",
                "dead-code --impact-closure a",
                3,
            ),
            (
                "check --impact-closure=a --base main --fail-on-issues",
                "dead-code --impact-closure=a",
                2,
            ),
        ] {
            let result = rewrite_command(&format!("fallow {old}"));
            assert_eq!(result.text, Some(format!("fallow {new}")), "{old}");
            assert_eq!(result.notices.len(), count, "{old}");
            assert_eq!(rewrite_command(&format!("fallow {new}")).text, None);
        }
    }

    #[test]
    fn never_drop_an_armed_gate_or_guess_a_dynamic_mode() {
        for line in [
            "fallow check --impact-closure a --base main --fail-on-baseline-growth",
            "fallow list --base main $MODE",
            "fallow inspect $TARGET --type-aware",
            "fallow security $FALLOW_ARGS",
            "$FALLOW security --type-aware",
            "fallow inspect --file a --type-aware-require $LEVEL",
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
            assert_eq!(result.skipped.len(), 1, "{line}");
        }
    }
}
