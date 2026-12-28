//! Restrictions within a command that the command-level support row cannot express.

use clap::ArgMatches;
use fallow_config::OutputFormat;
use serde_json::{Value, json};

const PROJECT: &str = "project info";
const CLOSURE: &str = "--impact-closure";

pub(super) fn analysis_option(option: &str) -> bool {
    matches!(
        option,
        "--production"
            | "--no-production"
            | "--changed-since"
            | "--diff-file"
            | "--workspace"
            | "--changed-workspaces"
            | "--explain"
            | "--no-package-baselines"
            | "--type-aware"
            | "--no-type-aware"
            | "--type-aware-require"
            | "--type-aware-run-external-code"
    )
}

enum Rule {
    Requires(&'static [&'static str]),
    Excludes(&'static [&'static str]),
}

fn rule(command: &str, option: &str) -> Option<Rule> {
    use Rule::{Excludes, Requires};
    match (command, option) {
        ("audit", "--explain") => Some(Excludes(&[
            "--decisions",
            "--walkthrough",
            "--walkthrough-guide",
            "--walkthrough-file",
        ])),
        (
            "duplication",
            "--diff-file" | "--diff-stdin" | "--workspace" | "--changed-workspaces" | "--explain",
        ) => Some(Excludes(&["--trace"])),
        (
            "dead-code",
            "--changed-since"
            | "--diff-file"
            | "--diff-stdin"
            | "--workspace"
            | "--changed-workspaces"
            | "--no-package-baselines",
        ) => Some(Excludes(&[
            CLOSURE,
            "--trace",
            "--trace-file",
            "--trace-dependency",
            "--symbol-impact",
        ])),
        (
            "dead-code",
            "--explain"
            | "--type-aware"
            | "--type-aware-require"
            | "--type-aware-run-external-code",
        ) => Some(Excludes(&[CLOSURE, "--trace-file", "--trace-dependency"])),
        ("dead-code", "--no-type-aware") => Some(Excludes(&[
            CLOSURE,
            "--trace-file",
            "--trace-dependency",
            "--symbol-impact",
        ])),
        (
            "config show",
            "--production"
            | "--no-production"
            | "--changed-since"
            | "--no-package-baselines"
            | "--type-aware"
            | "--no-type-aware"
            | "--type-aware-project"
            | "--type-aware-require"
            | "--type-aware-run-external-code",
        ) => Some(Requires(&["--resolved"])),
        (PROJECT, "--changed-since") => Some(Requires(&["--entry-weight", "--affected-tests"])),
        (PROJECT, "--workspace") => Some(Requires(&["--affected-tests"])),
        (PROJECT, "--production" | "--no-production") => Some(Excludes(&["--affected-tests"])),
        (
            PROJECT,
            "--fail-on-regression"
            | "--regression-baseline"
            | "--save-regression-baseline"
            | "--tolerance"
            | "--report-only",
        ) => Some(Requires(&["--entry-weight"])),
        (
            "dead-code",
            "--lean"
            | "--full-tables"
            | "--baseline"
            | "--baseline-mode"
            | "--save-baseline"
            | "--no-baseline"
            | "--group-by"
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
            | "--type-aware-project",
        ) => Some(Excludes(&[CLOSURE])),
        ("mutation", "--fail-on-regression") => Some(Requires(&["--compare"])),
        _ => None,
    }
}

pub(super) fn describe(option: &str, support: &mut Value) {
    for command in [
        PROJECT,
        "dead-code",
        "duplication",
        "audit",
        "config show",
        "mutation",
    ] {
        let Some(rule) = rule(command, option) else {
            continue;
        };
        support["mode_restrictions"][command] = match rule {
            Rule::Requires(flags) => json!({"requires_any": flags}),
            Rule::Excludes(flags) => json!({"conflicts_with": flags}),
        };
    }
}

pub(super) fn format_rejection(
    command: &str,
    leaf: &ArgMatches,
    output: OutputFormat,
) -> Option<String> {
    if matches!(output, OutputFormat::Human | OutputFormat::Json) {
        return None;
    }
    let mode = match command {
        "duplication" => "trace",
        "audit" => "decisions",
        _ => return None,
    };
    (leaf.value_source(mode) == Some(clap::parser::ValueSource::CommandLine)).then(|| {
        format!("`fallow {command} --{mode}` supports only `--format human` or `--format json`.")
    })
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
        Rule::Excludes(flags) => {
            let flag = flags.iter().copied().find(|flag| present(flag))?;
            if flag == "--symbol-impact" && option == "--no-type-aware" {
                return Some("`fallow dead-code --symbol-impact` requires type-aware analysis and cannot use --no-type-aware.".into());
            }
            if flag != CLOSURE {
                return Some(format!("`fallow {command} {flag}` does not accept {name}."));
            }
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
        Rule::Requires(_) => None,
    }
}
