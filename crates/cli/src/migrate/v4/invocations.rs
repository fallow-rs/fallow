//! Rewrite of Fallow invocations to the version 4 selection names.
//!
//! The rewritten text works on v3.59 and on v4. The module reads no files:
//! it maps one command line, one Action input or one GitLab variable to its
//! new form. `invocation_files.rs` applies it to project files.

/// A v3 rule flag (without `--`) and the v4 rule names that select the same
/// findings. A dead-code flag of an architecture rule has `architecture` set:
/// v4 `dead-code` takes no architecture rule.
struct RuleFlag {
    flag: &'static str,
    names: &'static [&'static str],
    architecture: bool,
}

const fn dead_code(flag: &'static str, names: &'static [&'static str]) -> RuleFlag {
    RuleFlag {
        flag,
        names,
        architecture: false,
    }
}

const fn architecture(flag: &'static str, names: &'static [&'static str]) -> RuleFlag {
    RuleFlag {
        flag,
        names,
        architecture: true,
    }
}

/// The boolean rule flags of `fallow dead-code`.
const DEAD_CODE_FLAGS: &[RuleFlag] = &[
    dead_code("unused-files", &["unused-file"]),
    dead_code("unused-exports", &["unused-export"]),
    dead_code("unused-deps", &["unused-deps", "misplaced-deps"]),
    dead_code("unused-types", &["unused-type"]),
    dead_code("private-type-leaks", &["private-type-leak"]),
    dead_code("deprecated-exports-in-use", &["deprecated-export-in-use"]),
    dead_code("unused-enum-members", &["unused-enum-member"]),
    dead_code("unused-class-members", &["unused-class-member"]),
    dead_code("unused-namespace-members", &["unused-namespace-member"]),
    dead_code(
        "unused-protected-class-members",
        &["unused-protected-class-member"],
    ),
    dead_code("namespace-escapes", &["namespace-escape"]),
    dead_code("test-only-exports", &["test-only-export"]),
    dead_code("low-signal-tests", &["low-signal-test"]),
    dead_code("unused-store-members", &["unused-store-member"]),
    dead_code("unprovided-injects", &["unprovided-inject"]),
    dead_code("unrendered-components", &["unrendered-component"]),
    dead_code("unused-component-props", &["unused-component-prop"]),
    dead_code("absent-component-props", &["absent-component-prop"]),
    dead_code("constant-parameters", &["constant-parameter"]),
    dead_code("unused-component-emits", &["unused-component-emit"]),
    dead_code("unused-component-inputs", &["unused-component-input"]),
    dead_code("unused-component-outputs", &["unused-component-output"]),
    dead_code("unused-svelte-events", &["unused-svelte-event"]),
    dead_code("unused-effect-layers", &["unused-effect-layer"]),
    dead_code("unused-tagged-errors", &["unused-tagged-error"]),
    dead_code("unproduced-catch-tags", &["unproduced-catch-tag"]),
    dead_code("unused-server-actions", &["unused-server-action"]),
    dead_code("unused-load-data-keys", &["unused-load-data-key"]),
    dead_code("unresolved-imports", &["unresolved-import"]),
    dead_code("unlisted-deps", &["unlisted-dependency"]),
    dead_code("unlisted-binaries", &["unlisted-binary"]),
    dead_code("duplicate-exports", &["duplicate-export"]),
    dead_code("duplicate-export-aliases", &["duplicate-export-alias"]),
    dead_code("stale-suppressions", &["suppressions"]),
    dead_code("unused-catalog-entries", &["unused-catalog-entry"]),
    dead_code("empty-catalog-groups", &["empty-catalog-group"]),
    dead_code(
        "unresolved-catalog-references",
        &["unresolved-catalog-reference"],
    ),
    dead_code(
        "unused-dependency-overrides",
        &["unused-dependency-override"],
    ),
    dead_code(
        "misconfigured-dependency-overrides",
        &["misconfigured-dependency-override"],
    ),
    architecture("circular-deps", &["circular-dependency"]),
    architecture("re-export-cycles", &["re-export-cycle"]),
    architecture("package-cycles", &["package-cycle"]),
    architecture("boundary-violations", &["boundaries"]),
    architecture("policy-violations", &["policy-violation"]),
];

/// The boolean rule flags of `fallow architecture`.
const ARCHITECTURE_FLAGS: &[RuleFlag] = &[
    architecture("cycles", &["cycles"]),
    architecture("boundaries", &["boundaries"]),
    architecture("policy", &["policy-violation"]),
];

/// The command that a selection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    DeadCode,
    Architecture,
}

impl Command {
    /// The command of a Fallow subcommand name. `check` is the v3 alias of
    /// `dead-code`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "dead-code" | "check" => Some(Self::DeadCode),
            "architecture" => Some(Self::Architecture),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DeadCode => "dead-code",
            Self::Architecture => "architecture",
        }
    }

    fn flags(self) -> &'static [RuleFlag] {
        match self {
            Self::DeadCode => DEAD_CODE_FLAGS,
            Self::Architecture => ARCHITECTURE_FLAGS,
        }
    }
}

/// The v4 form of a list of v3 rule flags, written without `--`.
#[derive(Debug, PartialEq, Eq)]
pub struct RuleList {
    /// The command that takes the names. A dead-code list of architecture
    /// flags moves to `architecture`.
    pub command: Command,
    /// The v4 rule names, comma-separated.
    pub names: String,
}

/// Map v3 rule flags of `command` to the v4 rule names. An error names the
/// reason when no single v4 command can take the list.
pub fn rule_list(command: Command, flags: &[&str]) -> Result<RuleList, String> {
    let mut names: Vec<&str> = Vec::new();
    let mut architecture_flags = 0;
    for flag in flags {
        let Some(rule) = command.flags().iter().find(|rule| rule.flag == *flag) else {
            return Err(format!("`{flag}` is not a {} rule flag", command.name()));
        };
        if rule.architecture {
            architecture_flags += 1;
        }
        for name in rule.names {
            if !names.contains(name) {
                names.push(name);
            }
        }
    }
    let command = match command {
        Command::DeadCode if architecture_flags == flags.len() && !flags.is_empty() => {
            Command::Architecture
        }
        Command::DeadCode if architecture_flags > 0 => {
            return Err(
                "the list mixes dead-code and architecture rules. Version 4 runs them in two commands"
                    .to_owned(),
            );
        }
        command => command,
    };
    Ok(RuleList {
        command,
        names: names.join(","),
    })
}

/// Map a v3 analysis list to the v4 names: `dupes` becomes `duplication`
/// and `check` becomes `dead-code`.
pub fn analysis_list(list: &str) -> String {
    list.split(',')
        .map(|name| match name.trim() {
            "dupes" => "duplication",
            "check" => "dead-code",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The result of a command-line rewrite.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rewrite {
    /// The new text, or `None` when nothing changed.
    pub text: Option<String>,
    /// The Fallow invocations that the rewrite had to leave unchanged.
    pub skipped: Vec<String>,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    start: usize,
    end: usize,
    text: &'a str,
}

/// Split a command line into segments at `&&`, `||`, `;` and `|` outside
/// quotes. Each segment is a byte range.
fn segments(line: &str) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let (mut start, mut quote, mut index) = (0, None, 0);
    while index < bytes.len() {
        let byte = bytes[index];
        match quote {
            Some(open) if byte == open => quote = None,
            None if byte == b'\'' || byte == b'"' => quote = Some(byte),
            None if byte == b';' || byte == b'|' || byte == b'&' => {
                out.push((start, index));
                while index + 1 < bytes.len() && matches!(bytes[index + 1], b'|' | b'&') {
                    index += 1;
                }
                start = index + 1;
            }
            Some(_) | None => {}
        }
        index += 1;
    }
    out.push((start, bytes.len()));
    out
}

fn tokens(line: &str, (start, end): (usize, usize)) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut token_start = None;
    for (offset, ch) in line[start..end].char_indices() {
        let at = start + offset;
        match (ch.is_whitespace(), token_start) {
            (true, Some(from)) => {
                out.push(Token {
                    start: from,
                    end: at,
                    text: &line[from..at],
                });
                token_start = None;
            }
            (false, None) => token_start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = token_start {
        out.push(Token {
            start: from,
            end,
            text: &line[from..end],
        });
    }
    out
}

/// Whether a token starts Fallow: `fallow`, a path that ends in `/fallow`,
/// or a package spec such as `fallow@3` or `@fallow-rs/fallow@3`.
fn is_fallow(token: &str) -> bool {
    let name = token.rsplit('/').next().unwrap_or(token);
    name == "fallow" || name.starts_with("fallow@")
}

const SUBCOMMANDS: &[&str] = &[
    "dead-code",
    "check",
    "architecture",
    "dupes",
    "health",
    "audit",
    "fix",
    "security",
    "flags",
    "explain",
    "list",
    "watch",
    "init",
    "migrate",
    "baselines",
];

/// One text change: replace `start..end` with `text`.
type Change = (usize, usize, String);

/// The changes for one Fallow invocation in `tokens` after the launcher.
fn invocation_changes(line: &str, tokens: &[Token<'_>]) -> Result<Vec<Change>, String> {
    // A subcommand name right after `--only` or `--skip` is an analysis.
    let subcommand = tokens.iter().enumerate().position(|(index, token)| {
        SUBCOMMANDS.contains(&token.text)
            && !(index > 0 && matches!(tokens[index - 1].text, "--only" | "--skip"))
    });
    let Some(index) = subcommand else {
        return Ok(analysis_option_changes(tokens));
    };
    let name = tokens[index];
    let Some(command) = Command::parse(name.text) else {
        return Ok(Vec::new());
    };
    let rest = &tokens[index + 1..];
    if rest.iter().any(|token| {
        token.text.starts_with("--only-rules") || token.text.starts_with("--skip-rules")
    }) {
        return Ok(Vec::new());
    }
    let flags: Vec<Token<'_>> = rest
        .iter()
        .copied()
        .filter(|token| {
            token
                .text
                .strip_prefix("--")
                .is_some_and(|flag| command.flags().iter().any(|rule| rule.flag == flag))
        })
        .collect();
    let mut changes = Vec::new();
    let flag_names: Vec<&str> = flags.iter().map(|token| &token.text[2..]).collect();
    let target = if flags.is_empty() {
        command
    } else {
        let list = rule_list(command, &flag_names).map_err(|reason| {
            let start = tokens.first().map_or(0, |token| token.start);
            let end = tokens.last().map_or(0, |token| token.end);
            format!("`{}`: {reason}", &line[start..end])
        })?;
        let first = flags[0];
        changes.push((
            first.start,
            first.end,
            format!("--only-rules {}", list.names),
        ));
        for token in &flags[1..] {
            let start = line[..token.start].trim_end().len();
            changes.push((start, token.end, String::new()));
        }
        list.command
    };
    if target.name() != name.text {
        changes.push((name.start, name.end, target.name().to_owned()));
    }
    Ok(changes)
}

/// `--only` and `--skip` of the bare run become `--only-analyses` and
/// `--skip-analyses`, with v4 analysis names.
fn analysis_option_changes(tokens: &[Token<'_>]) -> Vec<Change> {
    let mut changes = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        for option in ["--only", "--skip"] {
            let new = format!("{option}-analyses");
            if token.text == option {
                changes.push((token.start, token.end, new));
                if let Some(value) = tokens.get(index + 1) {
                    let mapped = analysis_list(value.text);
                    if mapped != value.text {
                        changes.push((value.start, value.end, mapped));
                    }
                }
            } else if let Some(value) = token.text.strip_prefix(&format!("{option}=")) {
                changes.push((
                    token.start,
                    token.end,
                    format!("{new}={}", analysis_list(value)),
                ));
            }
        }
    }
    changes
}

/// Whether a package-manager call passes old Fallow flags after `--`, as in
/// `npm run lint -- --unused-exports`.
fn forwards_old_flags(tokens: &[Token<'_>]) -> bool {
    let Some(first) = tokens.first() else {
        return false;
    };
    if !matches!(first.text, "npm" | "pnpm" | "yarn" | "bun") {
        return false;
    }
    let Some(separator) = tokens.iter().position(|token| token.text == "--") else {
        return false;
    };
    tokens[separator + 1..].iter().any(|token| {
        let flag = token.text.split('=').next().unwrap_or(token.text);
        matches!(flag, "--only" | "--skip")
            || flag.strip_prefix("--").is_some_and(|name| {
                DEAD_CODE_FLAGS
                    .iter()
                    .chain(ARCHITECTURE_FLAGS)
                    .any(|rule| rule.flag == name)
            })
    })
}

/// Rewrite each Fallow invocation in a shell command line.
pub fn rewrite_command(line: &str) -> Rewrite {
    let mut changes: Vec<Change> = Vec::new();
    let mut skipped = Vec::new();
    let continued = line.trim_end().ends_with('\\');
    for segment in segments(line) {
        let tokens = tokens(line, segment);
        let invocation = line[segment.0..segment.1].trim();
        let Some(launcher) = tokens.iter().position(|token| is_fallow(token.text)) else {
            if forwards_old_flags(&tokens) {
                skipped.push(format!(
                    "`{invocation}` passes Fallow flags to a script after `--`. Rewrite the script and the flags by hand"
                ));
            }
            continue;
        };
        let args = &tokens[launcher + 1..];
        if continued {
            skipped.push(format!(
                "`{invocation}` continues on the next line. Check its flags by hand"
            ));
            continue;
        }
        match invocation_changes(line, args) {
            Ok(found) if found.is_empty() => {}
            Ok(found) => {
                if args.iter().any(|token| token.text.contains('$')) {
                    skipped.push(format!(
                        "`{invocation}` uses a shell or workflow variable. Rewrite it by hand"
                    ));
                } else {
                    changes.extend(found);
                }
            }
            Err(reason) => skipped.push(reason),
        }
    }
    if changes.is_empty() {
        return Rewrite {
            text: None,
            skipped,
        };
    }
    changes.sort_by_key(|change| std::cmp::Reverse(change.0));
    let mut text = line.to_owned();
    for (start, end, new) in changes {
        text.replace_range(start..end, &new);
    }
    Rewrite {
        text: Some(text),
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(line: &str) -> String {
        rewrite_command(line)
            .text
            .unwrap_or_else(|| line.to_owned())
    }

    #[test]
    fn each_dead_code_flag_maps_to_the_codes_of_its_filter() {
        use crate::rule_selection::RuleCommand;
        for flag in fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS.iter() {
            let name = flag.trim_start_matches("--");
            let rule = DEAD_CODE_FLAGS
                .iter()
                .find(|rule| rule.flag == name)
                .unwrap_or_else(|| panic!("{flag} has no v4 names"));
            let mut expected: Vec<&str> = fallow_types::issue_meta::ISSUE_KIND_META
                .iter()
                .filter(|meta| meta.filter_flag == Some(*flag))
                .map(|meta| meta.code)
                .collect();
            let command = if rule.architecture {
                RuleCommand::Architecture
            } else {
                RuleCommand::DeadCode
            };
            let only = rule
                .names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>();
            let filters = crate::rule_selection::rule_filters(command, Some(&only), None, &[])
                .expect(name)
                .expect(name);
            let crate::rule_selection::RuleSelection::Only(list) = filters.rule_selection else {
                panic!("{name}");
            };
            let mut kept = list.kept;
            expected.sort_unstable();
            kept.sort_unstable();
            assert_eq!(kept, expected, "{flag}");
        }
        assert_eq!(
            DEAD_CODE_FLAGS.len(),
            fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS.len()
        );
    }

    #[test]
    fn rule_flags_become_one_rule_list() {
        assert_eq!(
            rewrite("fallow dead-code --unused-exports --format json --unused-deps"),
            "fallow dead-code --only-rules unused-export,unused-deps,misplaced-deps --format json"
        );
        assert_eq!(
            rewrite("npx fallow check --unused-files"),
            "npx fallow dead-code --only-rules unused-file"
        );
        assert_eq!(
            rewrite("pnpm exec fallow architecture --cycles --policy"),
            "pnpm exec fallow architecture --only-rules cycles,policy-violation"
        );
    }

    #[test]
    fn dead_code_architecture_flags_move_to_the_architecture_command() {
        assert_eq!(
            rewrite("fallow dead-code --circular-deps --boundary-violations"),
            "fallow architecture --only-rules circular-dependency,boundaries"
        );
        let mixed = rewrite_command("fallow dead-code --circular-deps --unused-files");
        assert_eq!(mixed.text, None);
        assert_eq!(mixed.skipped.len(), 1);
    }

    #[test]
    fn analysis_options_take_the_v4_names() {
        assert_eq!(
            rewrite("fallow --only dupes,health && fallow --skip=check"),
            "fallow --only-analyses duplication,health && fallow --skip-analyses=dead-code"
        );
    }

    #[test]
    fn other_tools_and_other_commands_stay_unchanged() {
        for line in [
            "eslint --unused-exports && tsc",
            "fallow health --only x",
            "fallow dead-code --only-rules unused-export",
            "fallow dead-code --include-dupes",
            "echo 'fallow dead-code --unused-files'",
        ] {
            assert_eq!(rewrite_command(line).text, None, "{line}");
        }
    }

    #[test]
    fn variables_continuations_and_forwarded_flags_are_listed() {
        for line in [
            "fallow dead-code --unused-files $EXTRA",
            "fallow dead-code --unused-files \"$@\"",
            "npx fallow dead-code --unused-files --root ${{ inputs.root }}",
            "fallow dead-code \\",
            "npm run lint -- --unused-exports",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}");
        }
        assert_eq!(rewrite_command("fallow health $ARGS"), Rewrite::default());
    }

    #[test]
    fn each_segment_of_a_chain_is_rewritten() {
        assert_eq!(
            rewrite("fallow dead-code --unused-files; fallow architecture --cycles|tee out"),
            "fallow dead-code --only-rules unused-file; fallow architecture --only-rules cycles|tee out"
        );
    }

    #[test]
    fn rule_list_reports_unknown_flags() {
        assert!(rule_list(Command::Architecture, &["unused-files"]).is_err());
        assert_eq!(
            rule_list(Command::DeadCode, &["stale-suppressions"]).unwrap(),
            RuleList {
                command: Command::DeadCode,
                names: "suppressions".to_owned()
            }
        );
    }
}
