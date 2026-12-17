//! Restrictions within a command that the command-level support row cannot express.

use clap::ArgMatches;
use serde_json::{Value, json};

const PROJECT: &str = "project info";
const CLOSURE: &str = "--impact-closure";

enum Rule {
    Requires(&'static [&'static str]),
    Excludes(&'static str),
}

fn rule(command: &str, option: &str) -> Option<Rule> {
    use Rule::{Excludes, Requires};
    match (command, option) {
        (PROJECT, "--changed-since") => Some(Requires(&["--entry-weight", "--affected-tests"])),
        (PROJECT, "--workspace") => Some(Requires(&["--affected-tests"])),
        (PROJECT, "--production" | "--no-production") => Some(Excludes("--affected-tests")),
        (
            PROJECT,
            "--fail-on-regression"
            | "--regression-baseline"
            | "--save-regression-baseline"
            | "--tolerance"
            | "--report-only",
        ) => Some(Requires(&["--entry-weight"])),
        (
            "inspect",
            "--type-aware"
            | "--no-type-aware"
            | "--type-aware-project"
            | "--type-aware-require"
            | "--report-only",
        ) => Some(Requires(&["--symbol"])),
        (
            "dead-code",
            "--lean"
            | "--full-tables"
            | "--changed-since"
            | "--no-package-baselines"
            | "--diff-file"
            | "--diff-stdin"
            | "--baseline"
            | "--baseline-mode"
            | "--save-baseline"
            | "--no-baseline"
            | "--workspace"
            | "--changed-workspaces"
            | "--group-by"
            | "--explain"
            | "--explain-skipped"
            | "--summary"
            | "--ci"
            | "--fail-on-findings"
            | "--no-findings-gate"
            | "--report-only"
            | "--sarif-file"
            | "--json-file"
            | "--report-path-prefix"
            | "--fail-on-regression"
            | "--fail-on-stale-baseline"
            | "--fail-on-baseline-growth"
            | "--baseline-base"
            | "--fail-on-parse-error"
            | "--tolerance"
            | "--regression-baseline"
            | "--save-regression-baseline"
            | "--include-entry-exports"
            | "--show-cascade"
            | "--type-aware"
            | "--no-type-aware"
            | "--type-aware-project"
            | "--type-aware-require",
        ) => Some(Excludes(CLOSURE)),
        _ => None,
    }
}

pub(super) fn describe(option: &str, support: &mut Value) {
    for command in [PROJECT, "inspect", "dead-code"] {
        let Some(rule) = rule(command, option) else {
            continue;
        };
        support["mode_restrictions"][command] = match rule {
            Rule::Requires(flags) => json!({"requires_any": flags}),
            Rule::Excludes(flag) => json!({"conflicts_with": [flag]}),
        };
    }
}

pub(super) fn rejection(command: &str, leaf: &ArgMatches, option: &str) -> Option<String> {
    let present = |name: &str| {
        let id = name.trim_start_matches("--").replace('-', "_");
        leaf.value_source(&id) == Some(clap::parser::ValueSource::CommandLine)
    };
    if command == PROJECT && option == "--changed-workspaces" && present("--affected-tests") {
        return Some("`fallow project info --affected-tests` does not accept --changed-workspaces. Select a package with --workspace <NAME>.".into());
    }
    let name = match option {
        "--changed-since" => "--changed-since (--base)",
        "--report-path-prefix" => "--report-path-prefix (--annotations-path-prefix)",
        _ => option,
    };
    match rule(command, option)? {
        Rule::Requires(flags) if !flags.iter().copied().any(present) => Some(format!(
            "`fallow {command}` reads {name} only with {}.",
            flags.join(" or ")
        )),
        Rule::Excludes(CLOSURE) if present(CLOSURE) => {
            let hint = if matches!(
                option,
                "--baseline"
                    | "--baseline-base"
                    | "--changed-since"
                    | "--report-only"
                    | "--fail-on-baseline-growth"
            ) {
                " Run the gate in a separate `fallow dead-code` command."
            } else {
                ""
            };
            Some(format!(
                "`fallow dead-code --impact-closure` does not accept {name}.{hint}"
            ))
        }
        Rule::Excludes(flag) if present(flag) => {
            Some(format!("`fallow {command} {flag}` does not accept {name}."))
        }
        _ => None,
    }
}
