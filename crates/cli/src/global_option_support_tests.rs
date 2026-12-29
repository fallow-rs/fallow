use clap::{CommandFactory, FromArgMatches};

use super::*;
use crate::Cli;

fn rejection(args: &[&str]) -> Option<String> {
    let root = Cli::command();
    let argv = std::iter::once("fallow").chain(args.iter().copied());
    let matches = root
        .clone()
        .try_get_matches_from(argv)
        .expect("the command line parses");
    let cli = Cli::from_arg_matches(&matches).expect("the command line converts");
    let output = crate::cli_format::resolve_format_with_matches(&cli, &matches).output;
    rejected_option(&root, &matches, output, None)
}

#[test]
fn external_commands_reject_unsupported_host_flags_before_opening_files() {
    let root = Cli::command();
    for (command, flag) in [
        ("ci", "--output-file"),
        ("feedback", "--config"),
        ("telemetry", "--config"),
    ] {
        let matches = root
            .clone()
            .try_get_matches_from(["fallow", flag, "existing.txt"])
            .unwrap();
        assert!(rejected_option(&root, &matches, OutputFormat::Human, Some(command)).is_some());
    }
}

fn global_longs() -> Vec<String> {
    let mut root = Cli::command();
    root.build();
    root.get_arguments()
        .filter(|arg| arg.is_global_set())
        .map(|arg| {
            let long = arg
                .get_long()
                .unwrap_or_else(|| panic!("global argument {} has no long", arg.get_id()));
            format!("--{long}")
        })
        .collect()
}

#[test]
fn every_global_argument_has_one_row() {
    let longs = global_longs();
    for long in &longs {
        let rows = GLOBAL_OPTION_SUPPORT
            .iter()
            .filter(|row| row.option == long)
            .count();
        assert_eq!(
            rows, 1,
            "{long} needs exactly one row in GLOBAL_OPTION_SUPPORT"
        );
    }
    for row in GLOBAL_OPTION_SUPPORT {
        assert!(
            longs.iter().any(|long| long == row.option),
            "{} has a row but is no global argument",
            row.option
        );
    }
}

#[test]
fn every_row_names_existing_commands_once() {
    let root = Cli::command();
    for row in GLOBAL_OPTION_SUPPORT {
        let mut seen: Vec<&str> = Vec::new();
        for entry in row.commands.iter().flat_map(|group| group.iter()) {
            let known = entry.command == BARE_RUN
                || entry
                    .command
                    .split(' ')
                    .try_fold(&root, |cmd, name| cmd.find_subcommand(name))
                    .is_some();
            assert!(
                known,
                "{} names the unknown command {}",
                row.option, entry.command
            );
            assert!(
                !seen.contains(&entry.command),
                "{} names {} more than once",
                row.option,
                entry.command
            );
            seen.push(entry.command);
        }
    }
}

#[test]
fn every_rejected_message_uses_known_placeholders() {
    let placeholder = |text: &str| -> Vec<String> {
        text.split('<')
            .skip(1)
            .filter_map(|rest| rest.split_once('>').map(|(name, _)| name.to_owned()))
            .collect()
    };
    for row in GLOBAL_OPTION_SUPPORT {
        let supports = std::iter::once(row.default).chain(
            row.commands
                .iter()
                .flat_map(|group| group.iter())
                .map(|entry| entry.support),
        );
        for support in supports {
            if let Support::Rejected { message } | Support::SupportedWithFormats { message, .. } =
                support
            {
                for name in placeholder(message) {
                    assert!(
                        // `<file>` and `<PATH>` are value names of the text, not
                        // placeholders.
                        matches!(
                            name.as_str(),
                            "option" | "command" | "formats" | "file" | "PATH"
                        ),
                        "{} has the unknown placeholder <{name}>: {message}",
                        row.option
                    );
                }
            }
        }
    }
}

#[test]
fn accepted_command_lines_have_no_rejection() {
    for args in [
        &["--save-baseline", "b.json"][..],
        &["dead-code", "--save-baseline", "b.json"],
        &["duplication", "--ci"],
        &["health", "--group-by", "owner", "--group", "src"],
        &["security", "--sarif-file", "s.sarif"],
        &["doctor", "--format", "json", "--quiet"],
        &["init", "--root", "."],
        &["dead-code", "--tolerance", "0"],
        &["watch", "--baseline", "b.json"],
        &["watch", "--no-baseline"],
    ] {
        assert_eq!(rejection(args), None, "{args:?}");
    }
}

#[test]
fn a_command_without_a_baseline_rejects_the_baseline_options() {
    assert_eq!(
        rejection(&["fix", "--save-baseline", "b.json"]).as_deref(),
        Some(
            "`fallow fix` does not load or save a baseline, so `--save-baseline` has no effect. Use `--save-baseline` with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow duplication` or `fallow health`, or use `fallow audit --dead-code-baseline`, `--health-baseline` or `--duplication-baseline`."
        )
    );
    for (args, option) in [
        (&["fix", "--baseline", "b.json"][..], "--baseline"),
        (&["watch", "--save-baseline", "b.json"], "--save-baseline"),
        (
            &["watch", "--fail-on-stale-baseline"],
            "--fail-on-stale-baseline",
        ),
        (
            &["init", "--fail-on-baseline-growth"],
            "--fail-on-baseline-growth",
        ),
        (&["flags", "--baseline-base", "main"], "--baseline-base"),
    ] {
        let message = rejection(args).unwrap_or_else(|| panic!("{args:?} is rejected"));
        assert!(
            message.contains(&format!("so `{option}` has no effect")),
            "{message}"
        );
    }
}

#[test]
fn security_rejects_the_analysis_options() {
    for (args, option) in [
        (&["--baseline", "b.json"][..], "--baseline"),
        (&["--fail-on-stale-baseline"], "--fail-on-stale-baseline"),
        (&["--fail-on-parse-error"], "--fail-on-parse-error"),
        (&["--production"], "--production"),
        (&["--group-by", "owner"], "--group-by"),
        (
            &["--save-regression-baseline"],
            "--save-regression-baseline",
        ),
        (&["--include-entry-exports"], "--include-entry-exports"),
        (&["--show-cascade"], "--show-cascade"),
        (&["--performance"], "--performance"),
        (&["--tolerance", "2"], "--tolerance"),
    ] {
        let mut argv = vec!["security"];
        argv.extend_from_slice(args);
        assert_eq!(
            rejection(&argv),
            Some(format!("{option} is not valid with `fallow security`.")),
            "{argv:?}"
        );
    }
}

#[test]
fn doctor_rejects_every_option_except_project_presentation_and_ignored_noops() {
    for row in GLOBAL_OPTION_SUPPORT {
        let support = row.support_for("doctor");
        if matches!(
            row.option,
            "--root" | "--config" | "--format" | "--pretty" | "--quiet"
        ) {
            assert_eq!(support, Support::Supported, "doctor and {}", row.option);
        } else if matches!(row.option, "--full-tables" | "--no-cache" | "--threads") {
            assert!(
                matches!(support, Support::Ignored { reason } if !reason.is_empty()),
                "doctor should ignore {} with a reason, got {support:?}",
                row.option
            );
        } else {
            assert!(
                matches!(support, Support::Rejected { .. }),
                "doctor should reject {}, got {support:?}",
                row.option
            );
        }
    }
    assert_eq!(rejection(&["doctor", "--no-cache"]), None);
    assert_eq!(rejection(&["doctor", "--threads", "2"]), None);
    assert_eq!(
        rejection(&["doctor", "--performance"]).as_deref(),
        Some("--performance is not valid with `fallow doctor`.")
    );
    assert_eq!(
        rejection(&["doctor", "--type-aware"]).as_deref(),
        Some("--type-aware is not valid with `fallow doctor`.")
    );
    assert_eq!(
        rejection(&["doctor", "--output-file", "r.json"]).as_deref(),
        Some(
            "--output-file is not valid with `fallow doctor`; doctor is read-only and writes its report to stdout"
        )
    );
}

#[test]
fn commands_without_a_report_reject_the_output_and_gate_options() {
    let message =
        "This command does not accept --ci, --fail-on-findings, --sarif-file, or --output-file";
    for args in [
        &["init", "--ci"][..],
        &["schema", "--output-file", "x.json"],
        &["schema", "config", "--fail-on-findings"],
        &["explain", "unused-file", "--sarif-file", "x.sarif"],
    ] {
        assert_eq!(rejection(args).as_deref(), Some(message), "{args:?}");
    }
}

#[test]
fn only_sarif_writers_accept_sarif_file() {
    assert_eq!(
        rejection(&["duplication", "--sarif-file", "x.sarif"]).as_deref(),
        Some(
            "`fallow duplication` does not write a SARIF file, so `--sarif-file` has no effect. Use `--format sarif` with `--output-file`, or use `--sarif-file` with bare `fallow`, `fallow dead-code`, `fallow architecture` or `fallow security`."
        )
    );
    let other = rejection(&["fix", "--sarif-file", "x.sarif"]).expect("fix rejects it");
    assert!(
        other.starts_with("This command does not write a SARIF file"),
        "{other}"
    );
    for args in [
        &["--sarif-file", "x.sarif"][..],
        &["dead-code", "--sarif-file", "x.sarif"],
        &["architecture", "--sarif-file", "x.sarif"],
    ] {
        assert_eq!(rejection(args), None, "{args:?}");
    }
}

#[test]
fn the_remaining_command_checks_come_from_the_table() {
    assert_eq!(
        rejection(&["fix", "--fail-on-parse-error"]).as_deref(),
        Some(
            "--fail-on-parse-error is not valid with `fallow fix`. Use it with dead-code, architecture, duplication, health, audit or the bare run."
        )
    );
    assert_eq!(
        rejection(&["check", "--group-by", "owner", "--group", "src"]).as_deref(),
        Some("--group is valid with `fallow health --group-by` only.")
    );
    assert_eq!(
        rejection(&["audit", "--baseline", "b.json"]).as_deref(),
        Some(
            "audit uses per-analysis baselines. Use --dead-code-baseline, --health-baseline, or --duplication-baseline (or save them with `fallow dead-code|health|duplication --save-baseline <file>`)"
        )
    );
    assert_eq!(
        rejection(&["similar-code", "--ci"]).as_deref(),
        Some("--ci is not valid with this `fallow similar-code` command.")
    );
}

#[test]
fn an_option_before_the_subcommand_counts() {
    assert_eq!(
        rejection(&["--performance", "doctor"]).as_deref(),
        Some("--performance is not valid with `fallow doctor`.")
    );
    assert_eq!(rejection(&["--no-cache", "doctor"]), None);
    assert_eq!(rejection(&["--threads", "2", "doctor"]), None);
}

#[test]
fn analysis_commands_without_a_regression_baseline_reject_the_regression_options() {
    let message =
        rejection(&["duplication", "--save-regression-baseline"]).expect("duplication rejects it");
    assert!(
        message.starts_with("`fallow duplication` has no regression baseline, so `--save-regression-baseline` has no effect."),
        "{message}"
    );
    assert!(
        message.contains("fallow duplication --baseline <file>"),
        "{message}"
    );
    let message = rejection(&["health", "--fail-on-regression"]).expect("health rejects it");
    assert!(
        message.contains("fallow health --baseline <file>"),
        "{message}"
    );
    let message = rejection(&["fix", "--tolerance", "2"]).expect("fix rejects it");
    assert!(
        message.starts_with("This command has no regression baseline, so `--tolerance`"),
        "{message}"
    );
    assert_eq!(
        rejection(&["project", "info", "--entry-weight", "--fail-on-regression"]),
        None
    );
    assert_eq!(
        rejection(&["mutation", "--compare", "r.json", "--fail-on-regression"]),
        None
    );
    assert_eq!(
        rejection(&["mutation", "--fail-on-regression"]).as_deref(),
        Some("`fallow mutation` reads --fail-on-regression only with --compare.")
    );
    assert!(rejection(&["mutation", "tasks", "--fail-on-regression"]).is_some());
    let message = rejection(&["mutation", "--compare", "r.json", "--tolerance", "2"])
        .expect("mutation rejects it");
    assert!(
        message.contains("--compare <file> --fail-on-regression"),
        "{message}"
    );
}

/// The pairs of a file option and a command that ignore the option on
/// purpose. `cache` must clean up when the config does not load
/// (`audit_cache_prune_ignores_a_config_that_does_not_load`). The schema
/// commands, `telemetry` and `feedback` read no project, and accept `--root` because a
/// caller can pass it to each command
/// (`rule_pack_schema_matches_legacy_top_level_command`).
const INTENTIONALLY_IGNORED: &[(&str, &str)] = &[
    ("--config", "config cache"),
    ("--root", "schema"),
    ("--root", "telemetry"),
    ("--root", "feedback"),
];

/// A command that ignores an option that names a file accepts the command
/// line, exits 0, and reads or writes no file (issue #4931). Such a pair is
/// supported, so the file test runs it, or it is rejected.
#[test]
fn no_command_ignores_an_option_that_names_a_file() {
    let globals = global_longs();
    for option in [
        "--save-regression-baseline",
        "--regression-baseline",
        "--save-baseline",
        "--baseline",
        "--sarif-file",
        "--output-file",
        "--diff-file",
        "--config",
        "--root",
        "--type-aware-project",
    ] {
        let Some(row) = option_support(option) else {
            assert!(
                !globals.iter().any(|long| long == option),
                "{option} is global and needs a row"
            );
            continue;
        };
        assert!(
            !matches!(row.default, Support::Ignored { .. }),
            "{option} has an ignored default"
        );
        for entry in row.commands.iter().flat_map(|group| group.iter()) {
            if INTENTIONALLY_IGNORED.contains(&(option, entry.command)) {
                continue;
            }
            assert!(
                !matches!(entry.support, Support::Ignored { .. }),
                "{} ignores {option}",
                entry.command
            );
        }
    }
}

#[test]
fn the_baseline_hint_names_each_baseline_command() {
    let row = option_support("--baseline").expect("row");
    let Support::Rejected { message } = row.default else {
        panic!("--baseline rejects a command without a baseline");
    };
    for command in ["dead-code", "architecture", "duplication", "health"] {
        assert_eq!(row.support_for(command), Support::Supported, "{command}");
        assert!(
            message.contains(&format!("`fallow {command}`")),
            "{command}: {message}"
        );
    }
}

#[test]
fn lean_applies_to_the_commands_with_a_lean_envelope() {
    for accepted in [
        &["--lean"][..],
        &["dead-code", "--lean"],
        &["check", "--lean"],
        &["health", "--lean"],
    ] {
        assert_eq!(rejection(accepted), None, "{accepted:?}");
    }
    for command in ["duplication", "audit", "architecture", "doctor"] {
        assert_eq!(
            rejection(
                &command
                    .split_whitespace()
                    .chain(["--lean"])
                    .collect::<Vec<_>>()
            )
            .as_deref(),
            Some(
                "--lean applies to `fallow dead-code`, `fallow health` and bare `fallow`. Remove --lean."
            ),
            "{command}"
        );
    }
}

#[test]
fn the_impact_statusline_rejects_the_output_and_gate_options() {
    let gate =
        "This command does not accept --ci, --fail-on-findings, --sarif-file, or --output-file";
    for option in ["--ci", "--fail-on-findings"] {
        assert_eq!(
            rejection(&["project", "impact", "statusline", option]).as_deref(),
            Some(gate),
            "{option}"
        );
        let status_rejection = rejection(&["project", "impact", "status", option])
            .unwrap_or_else(|| panic!("project impact status should reject {option}"));
        assert!(
            status_rejection.contains("`fallow project impact` has no findings gate"),
            "{option}: {status_rejection}"
        );
    }
    assert_eq!(
        rejection(&["project", "impact", "statusline", "--output-file", "s.out"]).as_deref(),
        Some(
            "`fallow project impact` prints its output to stdout, so `--output-file` has no effect. Redirect stdout to a file instead."
        )
    );
}

#[test]
fn commands_that_print_to_stdout_reject_output_file() {
    for args in [
        &["setup", "recommend"][..],
        &["project", "workspaces"],
        &["project", "suppressions"],
        &["config", "rule-pack", "schema"],
        &["project", "impact", "status"],
    ] {
        let mut argv = args.to_vec();
        argv.extend(["--output-file", "o.out"]);
        let message = rejection(&argv).unwrap_or_else(|| panic!("{argv:?} is rejected"));
        assert!(
            message.contains(&format!(
                "`fallow {}` prints its output to stdout",
                args[..2].join(" ")
            )),
            "{message}"
        );
    }
    assert_eq!(
        rejection(&["mutation", "tasks", "--output-file", "o.out"]),
        None
    );
    assert_eq!(
        rejection(&["setup", "type-aware", "status", "--output-file", "o.out"]),
        None
    );
}

#[test]
fn a_subcommand_entry_names_the_subcommand_in_its_message() {
    assert_eq!(
        rejection(&["security", "blind-spots", "--sarif-file", "s.sarif"]).as_deref(),
        Some("--sarif-file is not valid with `fallow security blind-spots`.")
    );
    assert_eq!(
        rejection(&[
            "security",
            "survivors",
            "--candidates",
            "c.json",
            "--verdicts",
            "v.json",
            "--summary"
        ])
        .as_deref(),
        Some("--summary is not valid with `fallow security survivors`.")
    );
    assert_eq!(
        rejection(&["security", "blind-spots", "--baseline", "b.json"]).as_deref(),
        Some("--baseline is not valid with `fallow security`.")
    );
    assert_eq!(rejection(&["security", "--sarif-file", "s.sarif"]), None);
}

#[test]
fn the_regression_options_keep_their_error_order() {
    let first = |args: &[&str]| -> String {
        let message = rejection(args).expect("rejected");
        [
            "--fail-on-regression",
            "--regression-baseline",
            "--save-regression-baseline",
            "--tolerance",
        ]
        .into_iter()
        .find(|option| message.contains(&format!("`{option}`")))
        .expect("names a regression option")
        .to_owned()
    };
    assert_eq!(
        first(&[
            "duplication",
            "--tolerance",
            "2",
            "--regression-baseline",
            "r.json"
        ]),
        "--regression-baseline"
    );
    assert_eq!(
        first(&[
            "duplication",
            "--tolerance",
            "2",
            "--save-regression-baseline",
            "--fail-on-regression"
        ]),
        "--fail-on-regression"
    );
    assert_eq!(
        first(&["health", "--tolerance", "2", "--save-regression-baseline"]),
        "--save-regression-baseline"
    );
    assert_eq!(first(&["fix", "--tolerance", "2"]), "--tolerance");
}

#[test]
fn output_file_works_with_the_formats_that_write_the_file() {
    for (args, format) in [
        (&["setup", "agent", "status"][..], "json"),
        (&["setup", "agent", "install"], "json"),
        (&["config", "rule-pack", "list"], "json"),
        (&["fix", "--dry-run"], "github-summary"),
    ] {
        let mut argv = args.to_vec();
        argv.extend(["--output-file", "o.out", "--format", format]);
        assert_eq!(rejection(&argv), None, "{argv:?}");

        let mut argv = args.to_vec();
        argv.extend(["--output-file", "o.out", "--format", "human"]);
        let message = rejection(&argv).unwrap_or_else(|| panic!("{argv:?} is rejected"));
        assert_eq!(
            message,
            format!(
                "`fallow {}` writes the file of `--output-file` only with `--format {format}`. With another format it prints its output to stdout, so `--output-file` has no effect.",
                if args[0] == "config" {
                    "config rule-pack list"
                } else if args[0] == "setup" {
                    "setup agent"
                } else {
                    args[0]
                }
            )
        );
    }
    assert!(rejection(&["setup", "agent", "status", "--output-file", "o.out"]).is_some());
    assert_eq!(
        rejection(&["setup", "agent", "status", "--format", "markdown"]),
        None
    );

    for format in [
        "human",
        "json",
        "compact",
        "sarif",
        "markdown",
        "codeclimate",
    ] {
        assert_eq!(
            rejection(&["flags", "--format", format, "--output-file", "o.out"]),
            None,
            "flags --format {format} --output-file must be accepted"
        );
    }
    assert_eq!(
        rejection(&["flags", "--format", "badge", "--output-file", "o.out"]).as_deref(),
        Some(
            "`fallow flags` writes the file of `--output-file` only with `--format human`, `--format json`, `--format compact`, `--format sarif`, `--format markdown` or `--format codeclimate`."
        )
    );
    assert_eq!(
        rejection(&["flags", "--ci"]).as_deref(),
        Some(
            "--ci is not valid with `fallow flags`. Use `--ci` and `--fail-on-findings` with dead-code, architecture, duplication, health, audit, security, or bare invocation."
        )
    );
    assert_eq!(
        rejection(&["flags", "--fail-on-findings"]).as_deref(),
        Some(
            "--fail-on-findings is not valid with `fallow flags`. Use `--ci` and `--fail-on-findings` with dead-code, architecture, duplication, health, audit, security, or bare invocation."
        )
    );
    assert_eq!(
        rejection(&["flags", "--sarif-file", "flags.sarif"]).as_deref(),
        Some(
            "`fallow flags` does not write a SARIF file, so `--sarif-file` has no effect. Use `--format sarif` with `--output-file`, or use `--sarif-file` with bare `fallow`, `fallow dead-code`, `fallow architecture` or `fallow security`."
        )
    );
}

/// The MCP tools and the Node API refuse these options with the texts of
/// `fallow_types::unused_option`.
#[test]
fn the_shared_texts_match_the_command_line() {
    use fallow_types::unused_option;

    assert_eq!(
        rejection(&["flags", "--fail-on-findings"]),
        Some(unused_option::flags_findings_promotion(
            "--fail-on-findings",
            "`--ci` and `--fail-on-findings`"
        ))
    );
    for command in [
        &["flags", "--no-findings-gate"][..],
        &["audit", "--decisions", "--no-findings-gate"],
    ] {
        assert_eq!(
            rejection(command),
            Some(unused_option::findings_gate_off("--no-findings-gate")),
            "{command:?}"
        );
    }
    for (command, option) in [
        (
            &["audit", "--no-package-baselines"][..],
            "--no-package-baselines",
        ),
        (&["guard", "a.ts", "--explain"], "--explain"),
        (&["inspect", "--file", "a.ts", "--explain"], "--explain"),
    ] {
        assert_eq!(
            rejection(command),
            Some(unused_option::not_read(command[0], option)),
            "{command:?}"
        );
    }
}

#[test]
fn a_command_that_does_not_read_a_file_option_rejects_it() {
    let not_read = |command: &str, option: &str| {
        format!("`fallow {command}` does not read `{option}`, so the option has no effect.")
    };
    assert_eq!(
        rejection(&["explain", "unused-file", "--config", "f.json"]),
        Some(not_read("explain", "--config"))
    );
    assert_eq!(rejection(&["schema", "--root", "."]), None);
    assert_eq!(
        rejection(&["schema", "--config", "f.json"]),
        Some(not_read("schema", "--config"))
    );
    assert_eq!(
        rejection(&["config", "cache", "prune", "--config", "f.json"]),
        None
    );
    assert_eq!(
        rejection(&["project", "impact", "statusline", "--diff-file", "d.patch"]),
        Some(not_read("project impact statusline", "--diff-file"))
    );
    assert_eq!(
        rejection(&["duplication", "--type-aware-project", "tsconfig.json"]),
        Some(not_read("duplication", "--type-aware-project"))
    );
    assert_eq!(
        rejection(&["dead-code", "--type-aware-project", "tsconfig.json"]),
        None
    );
}

#[test]
fn gate_runtime_rejects_output_files() {
    assert!(rejection(&["hooks", "gate-runtime", "probe", "--output-file", "out"]).is_some());
}

#[test]
fn decision_report_preserves_the_standalone_options() {
    use crate::migrate::v4::{invocations, paths};
    let mut root = Cli::command();
    root.build();
    let audit = root.find_subcommand("audit").unwrap();
    let decisions = audit
        .get_arguments()
        .find(|arg| arg.get_id() == "decisions")
        .unwrap();
    let conflicts = audit.get_arg_conflicts_with(decisions);
    for arg in audit.get_arguments().filter(|arg| !arg.is_global_set()) {
        if matches!(
            arg.get_id().as_str(),
            "decisions" | "max_decisions" | "help" | "version"
        ) {
            continue;
        }
        assert!(
            conflicts.iter().any(|other| other.get_id() == arg.get_id()),
            "{}",
            arg.get_id()
        );
        if let Some(long) = arg.get_long() {
            let line = format!("fallow decision-surface --{long}");
            let rewrite = invocations::rewrite_command(&line);
            assert!(
                rewrite.text.is_none() && !rewrite.skipped.is_empty(),
                "{line}"
            );
        }
    }
    for (name, value) in [
        ("--gate", "all"),
        ("--dead-code-baseline", "x.json"),
        ("--runtime-coverage", "cov.json"),
    ] {
        assert!(
            root.clone()
                .try_get_matches_from(["fallow", "audit", "--decisions", name, value])
                .is_err()
        );
    }
    for row in GLOBAL_OPTION_SUPPORT {
        let expected = modes::analysis_option(row.option)
            || matches!(
                row.option,
                "--report-only"
                    | "--type-aware-project"
                    | "--diff-stdin"
                    | "--ci"
                    | "--fail-on-findings"
                    | "--fail-on-stale-baseline"
                    | "--fail-on-parse-error"
            )
            || !matches!(row.default, Support::Rejected { .. });
        assert_eq!(
            paths::decision_option(row.option),
            expected,
            "{}",
            row.option
        );
    }
    for args in [
        "--json-file x",
        "--no-baseline",
        "--fail-on-baseline-growth",
        "--baseline-base main",
    ] {
        let argv = ["audit", "--decisions"]
            .into_iter()
            .chain(args.split_whitespace())
            .collect::<Vec<_>>();
        assert!(rejection(&argv).is_some(), "{args}");
    }
    assert!(rejection(&["audit", "--decisions", "--output-file", "x"]).is_none());
}

#[test]
fn summary_formats_cover_each_analysis_command() {
    for command in [
        None,
        Some("dead-code"),
        Some("architecture"),
        Some("duplication"),
        Some("health"),
        Some("flags"),
        Some("audit"),
        Some("security"),
    ] {
        for format in Format::value_variants() {
            let name = format.to_possible_value().unwrap();
            let args = command
                .into_iter()
                .chain(["--summary", "--format", name.get_name()])
                .collect::<Vec<_>>();
            let error = rejection(&args);
            if matches!(format, Format::Human | Format::Json) {
                assert_eq!(error, None, "{args:?}");
            } else {
                let hint = error.unwrap_or_else(|| panic!("accepted {args:?}"));
                assert!(
                    hint.contains("--summary") && hint.contains("--format json"),
                    "{args:?}: {hint}"
                );
            }
        }
    }
}

#[test]
fn migration_matches_shared_option_rejections_in_every_report_mode() {
    use crate::migrate::v4::unread::Target;
    for (command, mode) in [
        ("security", ""),
        ("duplication", ""),
        ("duplication", "--trace file.ts:3"),
        ("audit", "--decisions"),
        ("audit", "--brief"),
        ("audit", "--walkthrough"),
        ("audit", "--walkthrough-file judgments.json"),
        ("audit", "--walkthrough-guide"),
        ("dead-code", "--trace file.ts:symbol"),
        ("dead-code", "--trace-file file.ts"),
        ("dead-code", "--trace-dependency dep"),
        ("dead-code", "--symbol-impact file.ts:symbol"),
        ("trace", "--path a.ts b.ts"),
        ("trace", "--dependency react"),
        ("trace", "src/index.ts:main"),
        ("config show", "--resolved"),
        ("config show", ""),
        ("project info", ""),
        ("project info", "--entry-weight"),
        ("project info", "--affected-tests"),
        ("inspect", "--file src/index.ts"),
        ("inspect", "--symbol src/index.ts:main"),
        ("dead-code", "--impact-closure src/index.ts"),
    ] {
        let target = Target::from_command(command, |flag| {
            mode.split_whitespace().any(|arg| arg == flag)
        })
        .unwrap();
        let args = std::iter::once("fallow")
            .chain(command.split_whitespace())
            .chain(mode.split_whitespace());
        let matches = Cli::command().try_get_matches_from(args).unwrap();
        let (_, leaf) = command_path(&matches);
        for row in GLOBAL_OPTION_SUPPORT {
            if matches!(target, Target::Duplication | Target::Scope(_))
                && !modes::analysis_option(row.option)
            {
                continue;
            }
            let support = row.support_for(command);
            let rejected = matches!(support, Support::Rejected { .. })
                || modes::rejection(command, leaf, row.option).is_some();
            assert!(
                rejected || !matches!(support, Support::Ignored { .. }),
                "{command} {mode} {}",
                row.option
            );
            for growth_gate in [false, true] {
                let action = target.classify(row.option, growth_gate);
                assert_eq!(
                    action.is_some_and(
                        |action| action != crate::migrate::v4::unread::Migration::Applied
                    ),
                    rejected,
                    "{command} {mode} {}, growth gate {growth_gate}",
                    row.option
                );
            }
        }
    }
}

#[test]
fn migration_matches_analysis_option_rejections_on_every_command() {
    use crate::migrate::v4::unread::Target;

    fn visit(cmd: &clap::Command, path: &str) {
        // Group commands require a child. Inspect and the default trace
        // and config views have their own mode checks above.
        if !cmd.is_subcommand_required_set()
            && !matches!(path, "inspect" | "trace" | "config show" | "project info")
        {
            let target = Target::from_command(path, |_| false)
                .unwrap_or_else(|| panic!("missing migration for {path}"));
            for row in GLOBAL_OPTION_SUPPORT
                .iter()
                .filter(|row| modes::analysis_option(row.option))
            {
                let rejected = matches!(row.support_for(path), Support::Rejected { .. });
                let action = target.classify(row.option, false);
                assert_eq!(
                    action.is_some_and(
                        |action| action != crate::migrate::v4::unread::Migration::Applied
                    ),
                    rejected,
                    "{path} {}",
                    row.option
                );
            }
        }
        for child in cmd
            .get_subcommands()
            .filter(|child| child.get_name() != "help")
        {
            let name = child.get_name();
            let next = if path == BARE_RUN {
                name.to_owned()
            } else {
                format!("{path} {name}")
            };
            visit(child, &next);
        }
    }

    let mut root = Cli::command();
    root.build();
    visit(&root, BARE_RUN);
}

#[test]
fn mode_checks_use_explicit_values_even_before_the_command() {
    for (args, command, option) in [
        (
            "--production similar-code status",
            "similar-code status",
            "--production",
        ),
        (
            "security blind-spots --no-production",
            "security blind-spots",
            "--no-production",
        ),
        (
            "--type-aware-project tsconfig.json config show",
            "config show",
            "--type-aware-project",
        ),
        ("--base main project info", "project info", "--base"),
        (
            "--workspace pkg project info --entry-weight",
            "project info",
            "--workspace",
        ),
        ("project info --tolerance 0", "project info", "--tolerance"),
        (
            "dead-code --impact-closure a --fail-on-baseline-growth",
            "dead-code --impact-closure",
            "--fail-on-baseline-growth",
        ),
    ] {
        let message = rejection(&args.split_whitespace().collect::<Vec<_>>()).unwrap();
        assert!(
            message.contains(command) && message.contains(option),
            "{message}"
        );
    }
    for args in [
        "config show --resolved --type-aware-project tsconfig.json",
        "project info --entry-weight --base main --tolerance 0",
        "project info --affected-tests --workspace pkg --base main",
        "inspect --file a --no-type-aware --report-only",
        "inspect --symbol a:x --type-aware --type-aware-require complete --report-only",
        "dead-code --fail-on-baseline-growth --baseline b.json",
    ] {
        assert_eq!(
            rejection(&args.split_whitespace().collect::<Vec<_>>()),
            None,
            "{args}"
        );
    }
}

#[test]
fn init_rejects_non_human_explicit_formats() {
    assert_eq!(rejection(&["init"]), None);
    assert_eq!(rejection(&["init", "--format", "human"]), None);
    for format in ["json", "sarif", "compact", "codeclimate"] {
        let message = rejection(&["init", "--format", format])
            .unwrap_or_else(|| panic!("init --format {format} must be rejected"));
        assert_eq!(
            message, "`fallow init` supports only `--format human`.",
            "format={format}"
        );
    }
}

#[test]
fn project_list_commands_reject_unsupported_explicit_formats() {
    for command in [
        &["project", "info"][..],
        &["project", "workspaces"],
        &["project", "boundaries"],
    ] {
        let name = command.join(" ");
        assert_eq!(rejection(command), None, "{name}");
        for accepted in ["human", "json"] {
            let mut argv = command.to_vec();
            argv.extend(["--format", accepted]);
            assert_eq!(rejection(&argv), None, "{name} --format {accepted}");
        }
        for rejected_format in ["sarif", "compact", "codeclimate", "badge"] {
            let mut argv = command.to_vec();
            argv.extend(["--format", rejected_format]);
            let message = rejection(&argv)
                .unwrap_or_else(|| panic!("{name} --format {rejected_format} must be rejected"));
            assert_eq!(
                message,
                format!("`fallow {name}` supports only `--format human` or `--format json`."),
                "{name} --format {rejected_format}"
            );
        }
    }
}

#[test]
fn duplication_trace_rejects_formats_outside_human_and_json() {
    for accepted in [
        &["duplication", "--trace", "dup:abc"][..],
        &["duplication", "--trace", "dup:abc", "--format", "human"],
        &["duplication", "--trace", "dup:abc", "--format", "json"],
        &[
            "duplication",
            "--trace",
            "dup:abc",
            "--ci",
            "--format",
            "json",
        ],
        &["duplication", "--trace", "src/a.js:3", "--format", "json"],
        &["duplication", "--format", "sarif"],
        &["duplication", "--format", "compact"],
        &["duplication", "--format", "markdown"],
        &["duplication", "--format", "codeclimate"],
        &["duplication", "--format", "github-summary"],
        &["duplication", "--ci"],
    ] {
        assert_eq!(rejection(accepted), None, "{accepted:?}");
    }

    for rejected_args in [
        &["duplication", "--trace", "dup:abc", "--format", "compact"][..],
        &["duplication", "--trace", "dup:abc", "--format", "markdown"],
        &["duplication", "--trace", "dup:abc", "--format", "sarif"],
        &[
            "duplication",
            "--trace",
            "dup:abc",
            "--format",
            "codeclimate",
        ],
        &[
            "duplication",
            "--trace",
            "dup:abc",
            "--format",
            "github-summary",
        ],
        &["duplication", "--trace", "src/a.js:3", "--format", "sarif"],
        &["duplication", "--trace", "dup:abc", "--ci"],
    ] {
        let message = rejection(rejected_args)
            .unwrap_or_else(|| panic!("{rejected_args:?} must be rejected"));
        assert_eq!(
            message,
            "`fallow duplication --trace` supports only `--format human` or `--format json`.",
            "{rejected_args:?}"
        );
    }
}

#[test]
fn setup_ci_template_rejects_non_human_explicit_formats() {
    assert_eq!(rejection(&["setup", "ci-template", "gitlab"]), None);
    assert_eq!(
        rejection(&["setup", "ci-template", "gitlab", "--format", "human"]),
        None
    );
    for args in [
        &["setup", "ci-template", "gitlab", "--format", "json"][..],
        &["setup", "ci-template", "gitlab", "-f", "sarif"],
        &["setup", "ci-template", "gitlab", "-qfjson"],
        &["setup", "ci-template", "gitlab", "--format", "compact"],
    ] {
        let message = rejection(args).unwrap_or_else(|| panic!("{args:?} must be rejected"));
        assert_eq!(
            message, "`fallow setup ci-template` supports only `--format human`.",
            "{args:?}"
        );
    }
}

#[test]
fn project_impact_mutations_reject_unsupported_explicit_formats() {
    for (command, expected_name) in [
        (
            &["project", "impact", "enable"][..],
            "project impact enable",
        ),
        (&["project", "impact", "disable"], "project impact disable"),
        (
            &["project", "impact", "default", "on"],
            "project impact default",
        ),
        (&["project", "impact", "reset"], "project impact reset"),
    ] {
        assert_eq!(rejection(command), None, "{expected_name}");
        for accepted in ["human", "json"] {
            let mut argv = command.to_vec();
            argv.extend(["--format", accepted]);
            assert_eq!(
                rejection(&argv),
                None,
                "{expected_name} --format {accepted}"
            );
        }
        for rejected_format in ["sarif", "compact", "markdown", "codeclimate"] {
            let mut argv = command.to_vec();
            argv.extend(["--format", rejected_format]);
            let message = rejection(&argv).unwrap_or_else(|| {
                panic!("{expected_name} --format {rejected_format} must be rejected")
            });
            assert_eq!(
                message,
                format!(
                    "`fallow {expected_name}` supports only `--format human` or `--format json`."
                ),
                "{expected_name} --format {rejected_format}"
            );
        }
    }
    assert_eq!(
        rejection(&["project", "impact", "statusline", "--format", "json"]),
        None
    );
}

#[test]
fn watch_and_config_cache_reject_unsupported_formats() {
    assert_eq!(
        rejection(&["watch", "--format", "badge"]).as_deref(),
        Some(
            "`fallow watch` does not support `--format badge`. Use `--format badge` with `fallow health`."
        )
    );
    assert_eq!(rejection(&["watch", "--format", "sarif"]), None);
    assert_eq!(rejection(&["watch", "--format", "human"]), None);

    for sub in [
        &["config", "cache", "status"][..],
        &["config", "cache", "prune"],
        &["config", "cache", "clear"],
    ] {
        for bad in ["sarif", "badge", "markdown", "compact"] {
            let mut argv = sub.to_vec();
            argv.extend(["--format", bad]);
            assert!(rejection(&argv).is_some(), "{argv:?} must be rejected");
        }
        for ok in ["human", "json"] {
            let mut argv = sub.to_vec();
            argv.extend(["--format", ok]);
            assert_eq!(rejection(&argv), None, "{argv:?}");
        }
    }
}

#[test]
fn extension_commands_reject_explicit_unsupported_formats_before_json_coercion() {
    let root = Cli::command();
    let check_ext = |command: &str, args: &[&str], resolved: OutputFormat| {
        let argv = std::iter::once("fallow").chain(args.iter().copied());
        let matches = root
            .clone()
            .try_get_matches_from(argv)
            .expect("the command line parses");
        rejected_option(&root, &matches, resolved, Some(command))
    };

    for (command, format, resolved) in [
        ("license", "sarif", OutputFormat::Sarif),
        ("telemetry", "badge", OutputFormat::Badge),
        ("feedback", "codeclimate", OutputFormat::CodeClimate),
        ("cloud", "markdown", OutputFormat::Markdown),
        ("ci", "sarif", OutputFormat::Json),
        ("ci", "human", OutputFormat::Json),
        ("coverage", "sarif", OutputFormat::Sarif),
        ("coverage setup", "badge", OutputFormat::Json),
        (
            "coverage upload-inventory",
            "github-annotations",
            OutputFormat::GithubAnnotations,
        ),
        ("coverage review-packet", "sarif", OutputFormat::Json),
        ("coverage review-packet", "human", OutputFormat::Json),
        ("coverage deployment-changes", "compact", OutputFormat::Json),
    ] {
        assert!(
            check_ext(command, &["--format", format], resolved).is_some(),
            "{command} --format {format} must be rejected"
        );
    }

    for (command, args, resolved) in [
        ("license", &["--format", "human"][..], OutputFormat::Human),
        ("license", &["--format", "json"], OutputFormat::Json),
        ("telemetry", &["--format", "json"], OutputFormat::Json),
        ("feedback", &["--format", "json"], OutputFormat::Json),
        ("cloud", &["--format", "human"], OutputFormat::Human),
        ("ci", &[], OutputFormat::Json),
        ("ci", &["--format", "json"], OutputFormat::Json),
        (
            "coverage setup",
            &["--format", "human"],
            OutputFormat::Human,
        ),
        (
            "coverage upload-inventory",
            &["--format", "json"],
            OutputFormat::Json,
        ),
        ("coverage review-packet", &[], OutputFormat::Json),
        (
            "coverage review-packet",
            &["--format", "json"],
            OutputFormat::Json,
        ),
        ("coverage deployment-changes", &[], OutputFormat::Json),
        (
            "coverage deployment-changes",
            &["--format", "json"],
            OutputFormat::Json,
        ),
    ] {
        assert_eq!(
            check_ext(command, args, resolved),
            None,
            "{command} {args:?}"
        );
    }
}

#[test]
fn viz_restricts_format_pretty_and_diff_stdin() {
    assert_eq!(rejection(&["viz", "--format", "human"]), None);
    assert_eq!(rejection(&["viz", "--format", "json"]), None);
    let msg = rejection(&["viz", "--format", "sarif"]).expect("viz rejects sarif");
    assert!(msg.contains("--viz-format"), "{msg}");
    assert!(rejection(&["viz", "--pretty"]).is_some());
    assert!(rejection(&["viz", "--diff-file", "d.patch"]).is_some());
    assert!(rejection(&["viz", "--diff-stdin"]).is_some());
    assert!(rejection(&["schema", "--diff-stdin"]).is_some());
    assert!(rejection(&["init", "--diff-stdin"]).is_some());
    assert_eq!(
        rejection(&["report", "--from", "r.json", "--diff-stdin"]),
        None
    );
    assert_eq!(rejection(&["watch", "--diff-stdin"]), None);
}

#[test]
fn report_rejects_analysis_only_flags_and_preserves_supported_flags() {
    for args in [
        &["report", "--from", "r.json", "--show-cascade"][..],
        &["report", "--from", "r.json", "--fail-on-findings"],
    ] {
        assert!(rejection(args).is_some(), "{args:?} must be rejected");
    }
    for args in [
        &["report", "--from", "r.json", "--group-by", "owner"][..],
        &["report", "--from", "r.json", "--ci"],
        &["report", "--from", "r.json", "--workspace", "web"],
        &["report", "--from", "r.json", "--threads", "2"],
        &["report", "--from", "r.json", "--config", "f.json"],
    ] {
        assert_eq!(rejection(args), None, "{args:?}");
    }
}

#[test]
fn diff_stdin_matches_diff_file_trace_mode_restrictions() {
    for base in [
        &["dead-code", "--trace-file", "src/index.ts"][..],
        &["dead-code", "--trace", "src/index.ts:main"],
        &["dead-code", "--trace-dependency", "lodash"],
        &["dead-code", "--symbol-impact", "src/index.ts:main"],
        &["dead-code", "--impact-closure", "src/index.ts"],
        &["duplication", "--trace", "src/index.ts:3"],
    ] {
        let mut with_file = base.to_vec();
        with_file.extend(["--diff-file", "-"]);
        let mut with_stdin = base.to_vec();
        with_stdin.push("--diff-stdin");

        let file_err = rejection(&with_file).unwrap_or_else(|| panic!("{with_file:?} rejected"));
        let stdin_err = rejection(&with_stdin).unwrap_or_else(|| panic!("{with_stdin:?} rejected"));
        assert!(
            file_err.contains("--diff-file") && stdin_err.contains("--diff-stdin"),
            "file={file_err}, stdin={stdin_err}"
        );
    }
}

#[test]
fn env_selected_format_is_validated_before_dispatch_while_preserving_coerced_and_human_only_commands()
 {
    let root = Cli::command();
    let check_env_format = |args: &[&str], resolved: OutputFormat, external: Option<&str>| {
        let argv = std::iter::once("fallow").chain(args.iter().copied());
        let matches = root
            .clone()
            .try_get_matches_from(argv)
            .expect("the command line parses");
        rejected_option(&root, &matches, resolved, external)
    };

    assert!(check_env_format(&["watch"], OutputFormat::Badge, None).is_some());
    assert_eq!(
        check_env_format(&["watch"], OutputFormat::Sarif, None),
        None
    );
    assert!(check_env_format(&["config", "cache", "status"], OutputFormat::Badge, None).is_some());
    assert_eq!(
        check_env_format(&["config", "cache", "status"], OutputFormat::Json, None),
        None
    );
    assert!(check_env_format(&["viz"], OutputFormat::Sarif, None).is_some());
    assert!(check_env_format(&[], OutputFormat::Sarif, Some("license")).is_some());
    assert!(check_env_format(&[], OutputFormat::Badge, Some("telemetry")).is_some());
    assert!(check_env_format(&[], OutputFormat::Sarif, Some("coverage setup")).is_some());

    // JSON-only commands coerce FALLOW_FORMAT=human to Json when --format is omitted.
    assert_eq!(check_env_format(&[], OutputFormat::Json, Some("ci")), None);
    assert_eq!(
        check_env_format(&[], OutputFormat::Json, Some("coverage review-packet")),
        None
    );
    assert_eq!(
        check_env_format(&[], OutputFormat::Json, Some("coverage deployment-changes")),
        None
    );

    // init and setup ci-template stay human-only when --format is omitted.
    assert_eq!(check_env_format(&["init"], OutputFormat::Json, None), None);
    assert_eq!(
        check_env_format(
            &["setup", "ci-template", "gitlab"],
            OutputFormat::Json,
            None
        ),
        None
    );
}

#[test]
fn only_the_commands_that_read_a_gate_option_accept_it() {
    fn collect_commands(cmd: &clap::Command, path: &str, out: &mut Vec<String>) {
        out.push(path.to_owned());
        for child in cmd
            .get_subcommands()
            .filter(|child| child.get_name() != "help")
        {
            let name = child.get_name();
            let next = if path == BARE_RUN {
                name.to_owned()
            } else {
                format!("{path} {name}")
            };
            collect_commands(child, &next, out);
        }
    }

    let mut root = Cli::command();
    root.build();
    let mut commands = Vec::new();
    collect_commands(&root, BARE_RUN, &mut commands);

    for (option, readers) in [
        (
            "--fail-on-parse-error",
            &[
                BARE_RUN,
                "dead-code",
                "architecture",
                "duplication",
                "health",
                "audit",
            ][..],
        ),
        (
            "--fail-on-stale-baseline",
            &[
                BARE_RUN,
                "dead-code",
                "architecture",
                "duplication",
                "health",
                "audit",
            ][..],
        ),
        (
            "--fail-on-findings",
            &[
                BARE_RUN,
                "dead-code",
                "architecture",
                "duplication",
                "health",
                "audit",
                "security",
            ][..],
        ),
        (
            "--ci",
            &[
                BARE_RUN,
                "dead-code",
                "architecture",
                "duplication",
                "health",
                "audit",
                "security",
                "report",
            ][..],
        ),
    ] {
        let row = option_support(option).unwrap_or_else(|| panic!("missing row for {option}"));
        for path in &commands {
            assert_eq!(
                matches!(row.support_for(path), Support::Supported),
                readers.contains(&path.as_str()),
                "{option} on `{path}`: got {:?}",
                row.support_for(path)
            );
        }
    }
}
