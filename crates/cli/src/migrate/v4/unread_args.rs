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
        if super::is_command(command) || super::expands(command) {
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
    check_from(line, tokens, 0, changes)
}

pub(super) fn check_from(
    line: &str,
    tokens: &[Token<'_>],
    min_start: usize,
    changes: &mut Vec<Change>,
) -> Result<Vec<String>, String> {
    let Some(target) = target(tokens) else {
        return Ok(Vec::new());
    };
    let words = tokens.iter().copied().map(word).collect::<Vec<_>>();
    let mut notices = Vec::new();
    for token in tokens.iter().copied().filter(|t| t.start >= min_start) {
        let option = name(token);
        if target.classify(option, false) == Some(Migration::Applied) {
            notices.push(format!("Version 3 ignores {option} on this command. Version 4 applies it. Remove the option to keep the version 3 result."));
        }
    }
    for removal in removals(target, &words)? {
        let start = tokens[removal.first].start;
        if start < min_start {
            continue;
        }
        let start = if removal.keep.is_empty() {
            line[..start].trim_end().len().max(min_start)
        } else {
            start
        };
        let end = tokens[removal.last].end;
        changes.retain(|(from, to, _)| *to <= start || *from >= end);
        changes.push((start, end, removal.keep.to_owned()));
        let note = match (removal.option, removal.keep) {
            ("--ci", "") if matches!(target, Target::ImpactClosure) => {
                "Removed --ci. The trace already requests quiet output and version 4 rejects --ci."
                    .to_owned()
            }
            ("--ci", _) if matches!(target, Target::ImpactClosure) => {
                "Replaced --ci with --quiet to preserve quiet trace output. Version 4 rejects --ci."
                    .to_owned()
            }
            ("--ci", "") => {
                "Removed --ci. The command already requests its output format and quiet mode, and version 4 rejects --ci."
                    .to_owned()
            }
            ("--ci", keep) => {
                format!("Replaced --ci with {keep}. Version 4 rejects --ci on this command.")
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
            Some(Migration::CiOutput(ci_format)) => {
                super::ci_output_flags_for_format(ci_format, words.iter().copied())
            }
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
    use super::super::{Rewrite, rewrite_command};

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
            "fallow audit --brief --only $ANALYSES",
            "fallow audit --brief --fail-on-weakening=$KIND",
            "fallow audit --mutation-report $REPORT",
            "fallow audit --dupes-baseline $BASELINE",
            "fallow baselines prune --dupes-baseline $BASELINE",
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
            assert_eq!(result.skipped.len(), 1, "{line}");
        }
    }

    #[test]
    fn audit_mode_options_are_removed_only_where_ignored() {
        for (old, new, count) in [
            (
                "audit --brief --only dupes --base main",
                "audit --brief --base main",
                1,
            ),
            (
                "audit --brief --only-analyses=duplication --type-aware",
                "audit --brief --type-aware",
                1,
            ),
            (
                "audit --walkthrough --skip health --base main",
                "audit --walkthrough --base main",
                1,
            ),
            (
                "audit --walkthrough-guide --skip-analyses=health --fail-on-weakening",
                "audit --walkthrough-guide",
                2,
            ),
            (
                "audit --brief --fail-on-weakening src",
                "audit --brief src",
                1,
            ),
            (
                "audit --walkthrough-file guide.json --fail-on-weakening=test-weakened --no-fail-on-weakening",
                "audit --walkthrough-file guide.json",
                2,
            ),
            (
                "review --only dupes --no-fail-on-weakening --type-aware-require complete",
                "audit --brief --type-aware-require complete",
                2,
            ),
            (
                "audit --base main --mutation-report report.json --only dupes",
                "audit --base main --only-analyses duplication",
                1,
            ),
            (
                "audit --base main --mutation-report=report.json --fail-on-weakening=test-weakened",
                "audit --base main --fail-on-weakening=test-weakened",
                1,
            ),
        ] {
            let result = rewrite_command(&format!("fallow {old}"));
            assert_eq!(result.text, Some(format!("fallow {new}")), "{old}");
            assert_eq!(result.notices.len(), count, "{old}: {:?}", result.notices);
            assert!(result.skipped.is_empty(), "{old}: {:?}", result.skipped);
            let second = rewrite_command(&format!("fallow {new}"));
            assert!(
                second.text.is_none() && second.notices.is_empty() && second.skipped.is_empty(),
                "idempotent {new}: {second:?}"
            );
        }
        // Valid inverse cases stay untouched.
        for kept in [
            "fallow audit --base main --only-analyses duplication --fail-on-weakening",
            "fallow audit --base main --skip-analyses health --no-fail-on-weakening",
            "fallow audit --brief --mutation-report report.json --type-aware",
            "fallow audit --walkthrough-guide --mutation-report=report.json",
        ] {
            let result = rewrite_command(kept);
            assert!(
                result.text.is_none() && result.notices.is_empty() && result.skipped.is_empty(),
                "{kept}: {result:?}"
            );
        }
    }

    #[test]
    fn baseline_flags_migrate_on_audit_and_prune_and_warn_on_bare() {
        for (old, new) in [
            (
                "baselines prune --check --only-analyses duplication --dupes-baseline dup.json --type-aware --format json",
                "config baselines prune --check --only-analyses duplication --duplication-baseline dup.json --format json",
            ),
            (
                "baselines prune --only dupes --dupes-baseline=dup.json --no-type-aware",
                "config baselines prune --only-analyses duplication --duplication-baseline=dup.json",
            ),
            (
                "config baselines prune --dupes-baseline dup.json --type-aware",
                "config baselines prune --duplication-baseline dup.json --type-aware",
            ),
            (
                "audit --base main --dupes-baseline dup.json",
                "audit --base main --duplication-baseline dup.json",
            ),
            (
                "audit --base main --dupes-baseline=dup.json --health-baseline health.json",
                "audit --base main --duplication-baseline=dup.json --health-baseline health.json",
            ),
            (
                "review --base main --dupes-baseline dup.json --only dupes",
                "audit --brief --base main --duplication-baseline dup.json",
            ),
        ] {
            let first = rewrite_command(&format!("fallow {old}"));
            assert_eq!(first.text, Some(format!("fallow {new}")), "{old}");
            assert!(first.skipped.is_empty(), "{old}: {:?}", first.skipped);
            let second = rewrite_command(&format!("fallow {new}"));
            assert!(
                second.text.is_none() && second.notices.is_empty() && second.skipped.is_empty(),
                "idempotent {new}: {second:?}"
            );
        }
        // Bare fallow baseline flags cannot be safely rewritten in place.
        for (line, config_key) in [
            ("fallow --dupes-baseline dup.json", "baselines.duplication"),
            (
                "fallow --only dupes --dupes-baseline=dup.json --type-aware",
                "baselines.duplication",
            ),
            (
                "fallow --duplication-baseline dup.json",
                "baselines.duplication",
            ),
            (
                "fallow --health-baseline health.json --format json",
                "baselines.health",
            ),
            (
                "fallow . --dupes-baseline dup.json --health-baseline health.json",
                "baselines.duplication",
            ),
        ] {
            let result = rewrite_command(line);
            assert!(result.text.is_none() && result.notices.is_empty(), "{line}");
            assert_eq!(result.skipped.len(), 1, "{line}");
            assert!(
                result.skipped[0].contains(config_key),
                "{line}: {:?}",
                result.skipped
            );
        }
    }

    /// The shell removes quotes and starts a redirection inside a word.
    #[test]
    fn the_rewrite_keeps_the_word_boundaries_of_the_shell() {
        for (line, expected) in [
            (
                "fallow audit --brief --only health>out.json",
                "fallow audit --brief>out.json",
            ),
            (
                "fallow audit --brief --only health 2>err.log >>out.txt",
                "fallow audit --brief 2>err.log >>out.txt",
            ),
            (
                "fallow audit '--brief' \"--only\" 'health'",
                "fallow audit '--brief'",
            ),
            (
                "fallow audit \"--dupes-baseline=my dup.json\"",
                "fallow audit \"--duplication-baseline=my dup.json\"",
            ),
            (
                "\"fallow\" \"audit\" '--dupes-baseline' dup.json",
                "\"fallow\" \"audit\" '--duplication-baseline' dup.json",
            ),
            (
                "fallow \"baselines\" prune --dupes-baseline dup.json",
                "fallow config baselines prune --duplication-baseline dup.json",
            ),
            (
                "fallow review --brief --base subset --only health",
                "fallow audit --brief --base subset",
            ),
            (
                "fallow.exe audit --brief --no-fail-on-weakening",
                "fallow.exe audit --brief",
            ),
            (
                r".\node_modules\.bin\fallow.cmd audit --brief --only-analyses health",
                r".\node_modules\.bin\fallow.cmd audit --brief",
            ),
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text.as_deref(), Some(expected), "{line}");
            assert!(rewrite.skipped.is_empty(), "{line}: {rewrite:?}");
            let again = rewrite_command(expected);
            assert_eq!(again.text, None, "{expected}");
        }

        // A placeholder in the docs is one word.
        for root in ["--root <dir>", "--root=<dir>"] {
            let paths = super::super::project_paths(&format!("fallow audit {root}"));
            assert_eq!(paths[0].0, "<dir>");
        }

        // The words after a quoted `--` are paths.
        let line = "fallow audit --only-analyses health --fail-on-weakening \"--\" --brief";
        assert_eq!(rewrite_command(line), Rewrite::default());

        for line in [
            r"fallow audit --mutation-report reports/last\ run.json",
            "fallow audit --mutation-report x `echo --brief`",
            "fallow audit --mutation-report x %MODE%",
            "fallow audit --mutation-report x $(echo --brief)",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}: {rewrite:?}");
        }
    }

    /// Docs, comments and the arguments of other programs also name Fallow.
    #[test]
    fn text_that_does_not_start_fallow_gets_no_expansion_note() {
        for line in [
            "- Verify facts against fallow `main`, not the latest release tag.",
            "fallow still reports. `cases.json` records the reviewed label",
            "An empty `allow` list isolates a zone. Fallow checks it, and fallow `init` adds one.",
            "bash verify.sh --fallow-bin \"${CARGO_TARGET_DIR:-./target}/debug/fallow\"",
            "chmod +x \"$PLATFORM_DIR/fallow\"",
            "echo \"fallow@${VERSION} is public\"",
            "\"${CARGO_TARGET_DIR:-./target}/release/fallow\" \\",
            "\"${CARGO_TARGET_DIR:-./target}/debug/fallow\"",
        ] {
            assert_eq!(rewrite_command(line), Rewrite::default(), "{line}");
        }
        let line = "- Run `pnpm exec fallow review --base main --brief` for orientation.";
        let rewrite = rewrite_command(line);
        assert!(
            rewrite.skipped[0].contains("names fallow but does not start it"),
            "{rewrite:?}"
        );
    }

    #[test]
    fn ignored_gate_options_are_removed_or_replaced_while_supported_gates_stay() {
        for (old, new) in [
            ("fix --dry-run --fail-on-issues", "fix --dry-run"),
            ("fix --dry-run --fail-on-findings", "fix --dry-run"),
            ("fix --dry-run --fail-on-stale-baseline", "fix --dry-run"),
            ("flags --fail-on-parse-error", "flags"),
            ("flags --fail-on-stale-baseline", "flags"),
            ("fix --dry-run --ci", "fix --dry-run --quiet"),
            ("fix --dry-run --ci --quiet", "fix --dry-run --quiet"),
            (
                "fix --dry-run --ci --format json",
                "fix --dry-run --quiet --format json",
            ),
            (
                "fix --dry-run --ci --format json --quiet",
                "fix --dry-run --format json --quiet",
            ),
            ("watch --ci", "watch --format sarif --quiet"),
            ("watch --ci --quiet", "watch --format sarif --quiet"),
            ("watch --ci --format json", "watch --quiet --format json"),
            ("recommend --ci", "setup recommend --format json --quiet"),
            (
                "setup recommend --ci --quiet",
                "setup recommend --format json --quiet",
            ),
            (
                "setup recommend --ci --format human",
                "setup recommend --quiet --format human",
            ),
            ("workspaces --ci", "project workspaces --quiet"),
            ("viz --ci", "viz --quiet"),
            ("telemetry status --ci", "telemetry status --quiet"),
            (
                "report --from r.json --format markdown --fail-on-issues",
                "report --from r.json --format markdown",
            ),
        ] {
            let result = rewrite_command(&format!("fallow {old}"));
            assert_eq!(result.text, Some(format!("fallow {new}")), "{old}");
            assert!(result.skipped.is_empty(), "{old}: {:?}", result.skipped);
            assert_eq!(result.notices.len(), 1, "{old}: {:?}", result.notices);
            let second = rewrite_command(&format!("fallow {new}"));
            assert!(
                second.text.is_none() && second.notices.is_empty() && second.skipped.is_empty(),
                "idempotent {new}: {second:?}"
            );
        }

        // `audit --decisions` preserves all four gate options and `report --ci` stays valid.
        let decisions_ci = rewrite_command("fallow audit --decisions --ci");
        assert_eq!(
            decisions_ci.text.as_deref(),
            Some("fallow audit --decisions --ci --fail-on-findings")
        );
        assert!(decisions_ci.skipped.is_empty());

        for kept in [
            "fallow audit --decisions --ci --fail-on-findings",
            "fallow audit --decisions --fail-on-stale-baseline --fail-on-parse-error",
            "fallow duplication --fail-on-parse-error",
            "fallow report --from r.json --ci",
        ] {
            let result = rewrite_command(kept);
            assert!(
                result.text.is_none() && result.notices.is_empty() && result.skipped.is_empty(),
                "{kept}: {result:?}"
            );
        }
    }
}
