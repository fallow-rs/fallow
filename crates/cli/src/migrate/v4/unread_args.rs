//! Changes to one invocation. Keep the byte offsets of the original script
//! so quoting, command separators and unrelated options survive the edit.

use super::super::unread::{Migration, Target, canonical};
use super::{Change, Token, first_word, takes_value};

fn word(token: Token<'_>) -> &str {
    token.text.trim_matches(['\'', '"'])
}

fn name(token: Token<'_>) -> &str {
    word(token).split('=').next().unwrap_or_default()
}

pub(super) fn target(tokens: &[Token<'_>]) -> Option<Target> {
    let selected = |command: &str| {
        let target = Target::from_command(command, |flag| tokens.iter().any(|&t| name(t) == flag))?;
        let words = tokens.iter().copied().map(word).collect::<Vec<_>>();
        Some(target.with_selection(command, &words))
    };
    let Some(index) = first_word(tokens) else {
        return selected("fallow");
    };
    let command = word(tokens[index]);
    let tail = &tokens[index + 1..];
    let child = first_word(tail).map(|pos| (pos, word(tail[pos])));
    let path;
    let command = match (command, child) {
        (
            "project" | "config" | "baselines" | "setup" | "coverage" | "schema" | "impact"
            | "rule-pack",
            Some((pos, name)),
        )
        | ("trace", Some((pos, name @ "error")))
        | ("security", Some((pos, name @ ("blind-spots" | "survivors"))))
        | (
            "similar-code",
            Some((pos, name @ ("status" | "setup" | "inspect" | "review" | "cache"))),
        )
        | (
            "mutation",
            Some((
                pos,
                name @ ("inspect" | "tasks" | "claims" | "laws" | "export" | "test-run"
                | "verify-tests"),
            )),
        ) => {
            path = format!("{command} {name}");
            let rest = &tail[pos + 1..];
            if matches!(
                path.as_str(),
                "project impact" | "config cache" | "config rule-pack" | "config baselines"
            ) && let Some(next) = first_word(rest)
            {
                return selected(&format!("{path} {}", word(rest[next])));
            }
            path.as_str()
        }
        _ => command,
    };
    // A positional project path is a bare run. Resolve report names first,
    // including commands that have no spelling change in the migration.
    selected(command).or_else(|| {
        if super::is_command(command) || command.contains('$') {
            None
        } else {
            selected("fallow")
        }
    })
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
            || matches!(
                target(args),
                Some(
                    Target::ImpactClosure
                        | Target::Info
                        | Target::EntryWeight
                        | Target::AffectedTests
                )
            )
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
    let words = tokens.iter().copied().map(word).collect::<Vec<_>>();
    let mut notices = Vec::new();
    for option in tokens.iter().copied().map(name) {
        if target.classify(option, false) == Some(Migration::Applied) {
            notices.push(format!("Version 3 ignores {option} on this command. Version 4 applies it. Remove the option to keep the version 3 result."));
        }
    }
    for removal in removals(target, &words)? {
        let start = tokens[removal.first].start;
        let start = if removal.keep.is_empty() {
            line[..start].trim_end().len()
        } else {
            start
        };
        let end = tokens[removal.last].end;
        changes.retain(|(from, to, _)| *to <= start || *from >= end);
        changes.push((start, end, removal.keep.to_owned()));
        let note = match (removal.option, removal.keep) {
            ("--ci", "") => {
                "Removed --ci. The trace already requests quiet output and version 4 rejects --ci."
                    .to_owned()
            }
            ("--ci", _) => {
                "Replaced --ci with --quiet to preserve quiet trace output. Version 4 rejects --ci."
                    .to_owned()
            }
            (option, _) => {
                format!("Removed {option}: it had no effect in version 3 and version 4 rejects it.")
            }
        };
        notices.push(note);
    }
    Ok(notices)
}

/// Inclusive argument indices. A short option can share its word with
/// preceding quiet flags, which stay in the command.
pub struct Removal<'a> {
    pub first: usize,
    pub last: usize,
    pub keep: &'a str,
    pub option: &'a str,
}

fn quiet_trace(words: &[&str]) -> Result<&'static str, String> {
    if !matches!(
        super::output_format(words.iter().copied()),
        "human" | "json"
    ) {
        return Err("Check --ci with --impact-closure and FALLOW_FORMAT by hand. Specify --format human or --format json and use --quiet instead of --ci.".into());
    }
    let quiet = words
        .iter()
        .any(|arg| *arg == "--quiet" || arg.starts_with("-q"));
    Ok(if quiet { "" } else { "--quiet" })
}

/// Use the same argument boundaries for shell scripts and CLI replacement hints.
pub fn removals<'a>(target: Target, words: &[&'a str]) -> Result<Vec<Removal<'a>>, String> {
    let growth_gate = words.contains(&"--fail-on-baseline-growth");
    let mut result = Vec::new();
    let mut args = words.iter().copied().enumerate().peekable();
    while let Some((first, word)) = args.next() {
        if matches!(
            word,
            "--task" | "--command" | "--expected" | "--actual" | "--agent"
        ) && words.contains(&"feedback")
        {
            args.next();
            continue;
        }
        let flag = word.split('=').next().unwrap_or_default();
        let short = flag.strip_prefix('-').map(|s| s.trim_start_matches('q'));
        let workspace = short.is_some_and(|s| s.starts_with('w'));
        let option = if workspace {
            "--workspace"
        } else {
            canonical(flag)
        };
        let keep = match target.classify(option, growth_gate) {
            None | Some(Migration::Unavailable | Migration::Applied) => continue,
            Some(Migration::Manual(note)) => return Err(format!("{flag}: {note}")),
            Some(Migration::SplitGate) => return Err(
                "Split the command into the trace and a separate `fallow dead-code` gate run. Version 4 rejects --fail-on-baseline-growth with --impact-closure.".into(),
            ),
            Some(Migration::QuietTrace) => quiet_trace(words)?,
            Some(Migration::Remove) if workspace && flag.starts_with("-q") => {
                flag.split('w').next().unwrap_or_default()
            }
            Some(Migration::Remove) => "",
        };
        let mut last = first;
        if takes_value(word) {
            if let Some((index, _)) =
                args.next_if(|(_, next)| !next.starts_with('-') || *next == "-")
            {
                last = index;
            } else if option != "--save-regression-baseline" {
                return Err(format!("Check the value of {flag} by hand."));
            }
        }
        result.push(Removal {
            first,
            last,
            keep,
            option: if workspace { "--workspace" } else { flag },
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::rewrite_command;

    #[test]
    fn newly_effective_options_stay_in_place_with_a_notice() {
        for line in [
            "fallow trace file.ts:name --production",
            "fallow --no-production trace --path a.ts b.ts",
            "fallow trace error stack.txt --production",
            "fallow coverage analyze --no-production",
            "fallow config rule-pack test --production",
            "fallow config plugins --production",
            "fallow mutation --no-production --plan",
            "fallow mutation test-run --production -- npm test",
            "fallow mutation verify-tests --no-production",
        ] {
            let result = rewrite_command(line);
            assert_eq!(result.text, None, "{line}");
            assert!(result.skipped.is_empty());
            assert_eq!(result.notices.len(), 1);
            assert!(result.notices[0].contains("Version 4 applies it"));
        }
        for line in [
            "fallow plugin-check --production",
            "fallow rule-pack test --no-production",
        ] {
            let result = rewrite_command(line);
            assert_eq!(result.notices.len(), 1);
            assert!(result.notices[0].contains("Version 4 applies it"));
            assert!(result.text.unwrap().ends_with("production"));
        }
        let result = rewrite_command("fallow --production trace-error stack.txt --workspace a");
        assert_eq!(
            result.text.as_deref(),
            Some("fallow --production trace error stack.txt")
        );
        assert_eq!(result.notices.len(), 2);
        for line in [
            "fallow trace --dependency foo --production",
            "fallow coverage analyze --production",
            "fallow trace file.ts:name -- --production",
        ] {
            assert!(rewrite_command(line).notices.is_empty(), "{line}");
        }
    }

    #[test]
    fn file_inspection_preserves_semantic_options_and_explains_each_change() {
        for args in [
            "--type-aware --type-aware-require complete --type-aware-project tsconfig.json",
            "--type-aware --type-aware-require=complete --type-aware-project=tsconfig.json",
        ] {
            let result = rewrite_command(&format!("fallow inspect --file a.ts {args} --no-cache"));
            assert_eq!(result.text, None);
            assert!(result.skipped.is_empty());
            assert_eq!(result.notices.len(), 3);
            for flag in [
                "--type-aware",
                "--type-aware-require",
                "--type-aware-project",
            ] {
                assert!(
                    result
                        .notices
                        .iter()
                        .any(|note| note.contains(&format!("ignores {flag} on")))
                );
            }
        }
        let report_only = rewrite_command("fallow inspect --file a.ts --report-only");
        assert_eq!(report_only.text, None);
        assert!(report_only.notices.is_empty() && report_only.skipped.is_empty());
        let inverse = rewrite_command("fallow --no-type-aware inspect --file a.ts");
        assert_eq!(inverse.text, None);
        assert_eq!(inverse.notices.len(), 1);
    }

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
                "inspect --file a.ts --type-aware --type-aware-require complete --summary",
                "inspect --file a.ts --type-aware --type-aware-require complete",
                3,
            ),
            (
                "security --no-type-aware -- --type-aware",
                "security -- --type-aware",
                1,
            ),
            (
                "trace --dependency dep --workspace app --changed-workspaces HEAD",
                "trace --dependency dep",
                2,
            ),
            (
                "config --resolved --type-aware-require complete --workspace a",
                "config show --resolved --type-aware-require complete",
                1,
            ),
            ("decision-surface --explain", "audit --decisions", 1),
            (
                "feedback --command '--production' --dry-run --explain",
                "feedback --command '--production' --dry-run",
                1,
            ),
            ("dupes --type-aware-require=complete", "duplication", 1),
            (
                "inspect --file a --format json --summary",
                "inspect --file a --format json",
                1,
            ),
            ("list --summary", "project info", 1),
            (
                "list --boundaries --production --explain",
                "project boundaries --production",
                1,
            ),
            (
                "--no-production list --boundaries --workspace a",
                "--no-production project boundaries",
                1,
            ),
            (
                "list --format github-annotations --report-path-prefix app",
                "project info --format github-annotations",
                1,
            ),
            (
                "dead-code --impact-closure a --summary --baseline b",
                "dead-code --impact-closure a",
                2,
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
    fn focused_reports_keep_only_the_options_they_read() {
        for (old, new, count) in [
            (
                "check --trace=src.ts:x --workspace a --explain",
                "dead-code --trace=src.ts:x --explain",
                1,
            ),
            (
                "--base main dead-code --trace-file src.ts --no-type-aware",
                "dead-code --trace-file src.ts",
                2,
            ),
            (
                "dead-code --trace-dependency dep -w b",
                "dead-code --trace-dependency dep",
                1,
            ),
            (
                "dead-code --symbol-impact src.ts:x --type-aware --diff-file patch",
                "dead-code --symbol-impact src.ts:x --type-aware",
                1,
            ),
            (
                "dupes --trace src.ts:3 --diff-file patch --no-package-baselines",
                "duplication --trace src.ts:3 --no-package-baselines",
                1,
            ),
            (
                "audit --walkthrough-file guide.json --explain",
                "audit --walkthrough-file guide.json",
                1,
            ),
        ] {
            let result = rewrite_command(&format!("fallow {old}"));
            assert_eq!(result.text, Some(format!("fallow {new}")), "{old}");
            assert_eq!(result.notices.len(), count, "{old}");
        }
    }

    #[test]
    fn invalid_scope_or_gate_keeps_the_entire_invocation() {
        for (line, guidance) in [
            (
                "fallow list --affected-tests --base HEAD --changed-workspaces=HEAD --type-aware",
                "--workspace <NAME>",
            ),
            (
                "fallow check --impact-closure a --baseline b --baseline-base=main",
                "already invalid in version 3",
            ),
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
            assert!(result.skipped[0].contains(guidance), "{line}");
        }
    }

    #[test]
    fn closure_keeps_quiet_output_only_with_a_known_format() {
        for (old, new) in [
            ("--ci --format human", "--quiet --format human"),
            ("--format=json --ci", "--format=json --quiet"),
            ("--quiet --ci -fjson", "--quiet -fjson"),
            ("-q --ci -f human", "-q -f human"),
        ] {
            let cmd = "fallow dead-code --impact-closure a.ts";
            let result = rewrite_command(&format!("{cmd} {old}"));
            assert_eq!(result.text, Some(format!("{cmd} {new}")));
            assert!(result.notices[0].contains("quiet"));
        }
        let result = rewrite_command("fallow check --impact-closure a.ts --ci");
        assert!(result.text.is_none() && result.skipped[0].contains("FALLOW_FORMAT"));
    }

    #[test]
    fn never_drop_an_armed_gate_or_guess_a_dynamic_mode() {
        for line in [
            "fallow check --impact-closure a --base main --fail-on-baseline-growth",
            "fallow check --impact-closure a --summary --baseline b --fail-on-baseline-growth --baseline-base HEAD",
            "fallow list --base main $MODE",
            "fallow inspect $TARGET --type-aware",
            "fallow security $FALLOW_ARGS",
            "$FALLOW security --type-aware",
            "fallow check --impact-closure a --type-aware-require $LEVEL",
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
            assert_eq!(result.skipped.len(), 1, "{line}");
        }
    }
}
