use super::*;

#[test]
fn tracing_filter_defaults_to_warn_without_env() {
    let filter = build_tracing_filter(None, false);
    assert!(filter.would_enable("fallow_core", &tracing::Level::WARN));
    assert!(!filter.would_enable("fallow_core", &tracing::Level::INFO));
    assert!(filter.would_enable(ANALYSIS_DIAGNOSTIC_LOG_TARGET, &tracing::Level::WARN));
}

#[test]
fn a_quiet_run_hides_only_analysis_diagnostic_warnings() {
    let filter = build_tracing_filter(None, true);
    assert!(!filter.would_enable(ANALYSIS_DIAGNOSTIC_LOG_TARGET, &tracing::Level::WARN));
    assert!(!filter.would_enable(ANALYSIS_DIAGNOSTIC_LOG_TARGET, &tracing::Level::ERROR));
    assert!(filter.would_enable("fallow_config", &tracing::Level::WARN));
    assert!(!filter.would_enable("fallow_core", &tracing::Level::INFO));
}

#[test]
fn an_explicit_env_filter_wins_over_quiet() {
    let filter = build_tracing_filter(Some("warn"), true);
    assert!(filter.would_enable(ANALYSIS_DIAGNOSTIC_LOG_TARGET, &tracing::Level::WARN));
}

#[test]
fn tracing_filter_respects_explicit_env_directives() {
    let filter = build_tracing_filter(Some("info"), false);
    assert!(filter.would_enable("fallow_core", &tracing::Level::INFO));
    assert!(!filter.would_enable("fallow_core", &tracing::Level::DEBUG));

    let filter = build_tracing_filter(Some("fallow=debug"), false);
    assert!(filter.would_enable("fallow_core::lib", &tracing::Level::DEBUG));
    assert!(!filter.would_enable("oxc_resolver", &tracing::Level::ERROR));
}

#[test]
fn tracing_filter_skips_a_directive_that_it_cannot_read() {
    let directives = "fallow[span{id=1}]=trace,fallow_graph=debug,warn";
    let filter = build_tracing_filter(Some(directives), false);
    assert!(filter.would_enable("fallow_graph", &tracing::Level::DEBUG));
    assert!(filter.would_enable("oxc_resolver", &tracing::Level::WARN));
    assert!(!filter.would_enable("fallow_core", &tracing::Level::TRACE));
}

#[test]
fn tracing_filter_treats_empty_env_as_off() {
    for value in ["", "   "] {
        let filter = build_tracing_filter(Some(value), false);
        assert!(!filter.would_enable("fallow_core", &tracing::Level::ERROR));
    }
}

/// Tracing color follows the terminal, so a pipe or a log file gets
/// plain warnings.
#[test]
fn tracing_color_needs_a_terminal_and_no_no_color() {
    assert!(tracing_uses_ansi(true, None, None));
    assert!(tracing_uses_ansi(true, Some(OsStr::new("")), None));
    assert!(!tracing_uses_ansi(false, None, None));
    assert!(!tracing_uses_ansi(true, Some(OsStr::new("1")), None));
    // CLICOLOR_FORCE wins, as it does for the report output.
    assert!(tracing_uses_ansi(false, None, Some(OsStr::new("1"))));
    assert!(tracing_uses_ansi(
        true,
        Some(OsStr::new("1")),
        Some(OsStr::new("1"))
    ));
    assert!(!tracing_uses_ansi(false, None, Some(OsStr::new("0"))));
}

fn analysis_flag_error(args: &[&str]) -> Option<String> {
    use clap::Parser;
    let argv = std::iter::once("fallow").chain(args.iter().copied());
    analysis_flag_without_analysis_error(&Cli::try_parse_from(argv).expect("parses"))
}

#[test]
fn a_bare_run_without_the_reading_analysis_rejects_its_option() {
    for args in [
        &[
            "--only-analyses",
            "duplication",
            "--type-aware-project",
            "tsconfig.json",
        ][..],
        &[
            "--skip-analyses",
            "dead-code,architecture,health",
            "--type-aware-project",
            "tsconfig.json",
        ],
    ] {
        let message = analysis_flag_error(args).unwrap_or_else(|| panic!("{args:?}"));
        assert!(
            message.starts_with("This run does not include dead code, architecture or health"),
            "{message}"
        );
    }
    for args in [
        &["--only-analyses", "health", "--baseline", "b.json"][..],
        &[
            "--only-analyses",
            "duplication",
            "--save-baseline",
            "b.json",
        ],
        &[
            "--only-analyses",
            "health,duplication",
            "--baseline",
            "b.json",
        ],
        &[
            "--skip-analyses",
            "dead-code,architecture",
            "--save-baseline",
            "b.json",
        ],
    ] {
        let message = analysis_flag_error(args).unwrap_or_else(|| panic!("{args:?}"));
        assert!(
            message.starts_with("This run does not include the dead-code analysis"),
            "{message}"
        );
        assert!(
            !message.contains("--duplication-baseline") && !message.contains("--health-baseline"),
            "hint must not recommend removed bare-run flags: {message}"
        );
        assert!(
            message.contains("fallow duplication") && message.contains("fallow health"),
            "hint must recommend standalone subcommands: {message}"
        );
    }
    for args in [
        &[
            "--only-analyses",
            "health",
            "--type-aware-project",
            "tsconfig.json",
        ][..],
        &["health", "--churn-file", "c.json"],
        &["--only-analyses", "dead-code", "--baseline", "b.json"],
        &[
            "--only-analyses",
            "architecture",
            "--save-baseline",
            "b.json",
        ],
        &["--baseline", "b.json"],
        &["health", "--baseline", "b.json"],
        &["duplication", "--save-baseline", "b.json"],
    ] {
        assert_eq!(analysis_flag_error(args), None, "{args:?}");
    }
}

#[test]
fn schema_parse_errors_use_json_envelope_without_affecting_help_or_option_values() {
    assert!(parse_error_uses_json_envelope(
        argv(&["schema", "--unknown"]),
        2
    ));
    assert!(!parse_error_uses_json_envelope(
        argv(&["schema", "--help"]),
        0
    ));
    assert!(!parse_error_uses_json_envelope(
        argv(&["--root", "schema", "--unknown"]),
        2
    ));
    assert!(parse_error_uses_json_envelope(
        argv(&["--format", "json", "dead-code", "--unknown"]),
        2
    ));
}

#[test]
fn raw_format_detection_reads_short_clusters_like_clap() {
    for args in [
        &["-fjson"][..],
        &["-f=json"],
        &["-f", "json"],
        &["-qfjson"],
        &["-qf=json"],
        &["-qf", "json"],
    ] {
        assert_eq!(raw_format_value(args), Some("json"), "{args:?}");
    }
    for args in [
        &["-rfjson"][..],
        &["-qrfjson"],
        &["-q"],
        &["--", "-fjson"],
        &["--", "--format", "json"],
    ] {
        assert_eq!(raw_format_value(args), None, "{args:?}");
    }
}

#[test]
fn spaced_negative_numeric_flags_parse_as_values_not_unknown_flags() {
    use clap::Parser;
    let cli = Cli::try_parse_from(["fallow", "similar-code", "--threshold", "-0.1"])
        .expect("-0.1 parses as f64 for range validation");
    assert!(matches!(
        cli.command,
        Some(Command::SimilarCode {
            threshold: Some(v),
            ..
        }) if (v - (-0.1)).abs() < f64::EPSILON
    ));

    let cli_neg_zero = Cli::try_parse_from(["fallow", "similar-code", "--threshold", "-0"])
        .expect("-0 parses as f64");
    assert!(matches!(
        cli_neg_zero.command,
        Some(Command::SimilarCode {
            threshold: Some(v),
            ..
        }) if v == 0.0
    ));

    for args in [
        &["fallow", "similar-code", "--min-lines", "-1"][..],
        &["fallow", "similar-code", "--top", "-1"],
        &["fallow", "--threads", "-1"],
    ] {
        let err = Cli::try_parse_from(args)
            .err()
            .unwrap_or_else(|| panic!("{args:?} must fail numeric parse"));
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::ValueValidation,
            "{args:?}: {err}"
        );
        assert!(
            err.to_string().contains("not a non-negative integer"),
            "{args:?}: {err}"
        );
    }

    for args in [
        &["fallow", "similar-code", "--threshold", "--quiet"][..],
        &["fallow", "--threads", "--quiet"],
    ] {
        let err = Cli::try_parse_from(args)
            .err()
            .unwrap_or_else(|| panic!("{args:?} must not swallow --quiet"));
        assert_ne!(
            err.kind(),
            clap::error::ErrorKind::ValueValidation,
            "{args:?}: {err}"
        );
    }
}

fn argv(args: &[&str]) -> Vec<String> {
    std::iter::once("fallow")
        .chain(args.iter().copied())
        .map(str::to_string)
        .collect()
}

#[test]
fn ext_dispatch_keeps_the_command_and_its_raw_arguments() {
    let commands = [crate::ext_dispatch::ExtensionCommand {
        name: "example",
        extension: "fallow-example",
        about: "Example",
        install_hint: "Install fallow-example",
    }];
    let args = [
        "fallow", "--root", "example", "example", "--help", "--", "-q",
    ];
    let parsed = parse_host_args(args.map(Into::into).to_vec(), &commands).expect("host arguments");
    assert_eq!(parsed.cli.root.as_deref(), Some(Path::new("example")));
    let Some(Command::Extension(raw)) = parsed.cli.command else {
        panic!("expected an extension")
    };
    assert_eq!(raw, &args[3..]);
    let args = ["fallow", "--root", "help", "example", "--format=json", "-q"];
    let parsed = parse_host_args(args.map(Into::into).to_vec(), &commands).unwrap();
    assert_eq!(parsed.cli.root.as_deref(), Some(Path::new("help")));
    assert!(parsed.cli.quiet);
    assert!(matches!(parsed.cli.command, Some(Command::Extension(raw)) if raw == ["example"]));
    let args = ["fallow", "help", "example", "status"];
    let parsed = parse_host_args(args.map(Into::into).to_vec(), &commands).unwrap();
    assert!(
        matches!(parsed.cli.command, Some(Command::Extension(raw)) if raw == ["example", "status", "--help"])
    );
    let paths = ["fallow", "--", "path", "example"];
    assert!(parse_host_args(paths.map(Into::into).to_vec(), &commands).is_err());
}

#[test]
fn retired_words_in_paths_are_not_commands() {
    for name in ["hooks", "list", "impact", "agent", "workspaces", "check"] {
        for prefix in ["fallow --", "fallow --format json --"] {
            let args = prefix
                .split_whitespace()
                .chain([name])
                .map(Into::into)
                .collect();
            let parsed = parse_host_args(args, &[]).unwrap();
            assert!(parsed.cli.command.is_none());
            assert_eq!(parsed.cli.path.as_deref(), Some(Path::new(name)));
        }
    }
    for args in ["fallow dead-code -- list", "fallow project info hooks"] {
        let parsed =
            parse_host_args(args.split_whitespace().map(Into::into).collect(), &[]).unwrap();
        assert!(parsed.cli.command.is_some());
    }
}

#[test]
fn decision_bridge_values_match_the_global_option_definitions() {
    use crate::migrate::v4::paths;
    for arg in <Cli as clap::CommandFactory>::command().get_arguments() {
        for name in option_spellings(arg) {
            if paths::decision_option(&name) {
                assert_eq!(
                    paths::decision_value_option(&name),
                    arg.get_action().takes_values(),
                    "{name}"
                );
            }
        }
    }
}

#[test]
fn bridge_round_trips_keep_the_parsed_command_and_options() {
    use crate::migrate::v4::{invocations, paths};
    use clap::CommandFactory as _;
    for line in [
        "audit --decisions --max-decisions 5",
        "audit --max-decisions 5 --decisions",
        "audit --format json --decisions",
        "audit --format json --decisions --max-decisions 5",
        "audit --root=--decisions --decisions",
        "setup hooks install --target agent --dry-run",
        "setup hooks install --agent claude --target agent",
    ] {
        let words: Vec<_> = line.split_whitespace().collect();
        let (count, mut old) = paths::reverse(&words).unwrap();
        old.extend_from_slice(&words[count..]);
        let migrated = invocations::rewrite_command(&format!("fallow {}", old.join(" ")))
            .text
            .unwrap();
        let parse = |text: &str| {
            Cli::command()
                .try_get_matches_from(text.split_whitespace())
                .unwrap()
        };
        let original = parse(&format!("fallow {line}"));
        let restored = parse(&migrated);
        let mut before = &original;
        let mut after = &restored;
        loop {
            assert_eq!(before.subcommand_name(), after.subcommand_name(), "{line}");
            for id in before.ids() {
                let values = |args: &clap::ArgMatches| {
                    args.get_raw(id.as_str())
                        .map(|raw| raw.map(std::ffi::OsStr::to_owned).collect::<Vec<_>>())
                };
                assert_eq!(values(before), values(after), "{line}: {id}");
            }
            let Some((name, next)) = before.subcommand() else {
                break;
            };
            before = next;
            after = after.subcommand_matches(name).unwrap();
        }
    }
}

#[test]
fn retired_paths_match_migration_and_parse_at_the_destination() {
    use crate::migrate::v4::{invocations, paths};
    for line in [
        "fallow config plugin",
        "fallow config baseline prune",
        "fallow config rule-packs list",
    ] {
        let err = parse_host_args(line.split_whitespace().map(Into::into).collect(), &[])
            .err()
            .unwrap();
        assert!(!err.to_string().contains("moved to"), "{err}");
        assert_eq!(
            invocations::rewrite_command(line),
            invocations::Rewrite::default()
        );
    }
    for line in ["fallow config --format json", "fallow --format json config"] {
        let err = parse_host_args(line.split_whitespace().map(Into::into).collect(), &[])
            .err()
            .unwrap();
        let new = line.replace("config", "config show");
        assert!(err.to_string().contains(&new), "{err}");
        assert_eq!(invocations::rewrite_command(line).text, Some(new));
    }
    for row in paths::ROWS {
        let suffix = match row.old {
            "hooks" | "agent" | "type-aware" => " status",
            "rule-pack" => " list",
            "ci-template" => " gitlab",
            "baselines" | "audit-cache" => " prune",
            "config" => " --path",
            "trace-error" => " error.txt",
            "decision-surface" => " --max-decisions 5",
            _ => "",
        };
        for prefix in [
            "fallow",
            "fallow --root list --format json",
            "fallow -qr list",
        ] {
            let old = format!("{prefix} {}{suffix}", row.old);
            let new = format!("{prefix} {}{suffix}", row.new);
            let args = |line: &str| line.split_whitespace().map(Into::into).collect();
            let error = parse_host_args(args(&old), &[]).err().expect(&old);
            assert_eq!(error.exit_code(), 2, "{old}");
            assert!(error.to_string().contains(&format!("`{new}`")), "{error}");
            parse_host_args(args(&new), &[]).unwrap_or_else(|err| panic!("{new}: {err}"));
            let migration = invocations::rewrite_command(&old);
            if row.rewrite {
                assert_eq!(migration.text.as_deref(), Some(new.as_str()), "{old}");
            } else {
                assert!(
                    migration.text.is_none() && migration.skipped.join(" ").contains(&new),
                    "{old}"
                );
            }
            assert_eq!(
                invocations::rewrite_command(&new),
                invocations::Rewrite::default(),
                "{new}"
            );
        }
    }
}

#[test]
fn replacement_commands_pass_the_shared_option_check() {
    for (old, expected) in [
        ("list --base HEAD", "project info"),
        (
            "--base HEAD list --entry-weight -qw app",
            "--base HEAD project info --entry-weight -q",
        ),
        (
            "list --affected-tests --base HEAD --workspace app",
            "project info --affected-tests --base HEAD --workspace app",
        ),
        ("dupes --type-aware-require complete", "duplication"),
        ("review --brief --base HEAD", "audit --brief --base HEAD"),
        ("workspaces --no-findings-gate", "project workspaces"),
        (
            "config --resolved --for dead-code --type-aware --production",
            "config show --resolved --for dead-code --type-aware --production",
        ),
        (
            "baselines prune --only dupes --type-aware",
            "config baselines prune --only-analyses duplication",
        ),
        (
            "baselines prune --only=health,dupes --no-type-aware",
            "config baselines prune --only-analyses=health,duplication --no-type-aware",
        ),
        (
            "rule-pack test pack.json --production",
            "config rule-pack test pack.json --production",
        ),
        (
            "rule-pack test --no-production",
            "config rule-pack test --no-production",
        ),
        (
            "check --impact-closure a.ts --baseline b.json --quiet",
            "dead-code --impact-closure a.ts --quiet",
        ),
    ] {
        let args = |line: &str| {
            format!("fallow {line}")
                .split_whitespace()
                .map(Into::into)
                .collect()
        };
        let error = parse_host_args(args(old), &[]).err().unwrap();
        let quoted = expected
            .split_whitespace()
            .map(fallow_engine::shell_quote::shell_quote)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            error.to_string().contains(&format!("`fallow {quoted}`")),
            "{error}"
        );
        let parsed = parse_host_args(args(expected), &[]).unwrap();
        let rejected = crate::global_option_support::rejected_option(
            &parsed.root,
            &parsed.matches,
            resolve_format_with_matches(&parsed.cli, &parsed.matches).output,
            None,
        );
        assert_eq!(rejected, None, "{old}");
    }
    for (options, reason) in [
        (
            "--baseline b --fail-on-baseline-growth",
            "Split the command",
        ),
        ("--ci", "FALLOW_FORMAT"),
        ("--baseline-base HEAD", "already invalid in version 3"),
    ] {
        let args = format!("fallow check --impact-closure a {options}")
            .split_whitespace()
            .map(Into::into)
            .collect();
        let error = parse_host_args(args, &[]).err().unwrap().to_string();
        assert!(
            error.contains("`fallow check` was removed. Use `fallow dead-code`."),
            "{error}"
        );
        assert!(error.contains(reason), "{error}");
        assert!(
            !error.contains("fallow dead-code --impact-closure"),
            "{error}"
        );
    }
}

#[test]
fn affected_tests_hint_keeps_the_scope_decision_with_the_caller() {
    let args = "fallow list --affected-tests --base HEAD --changed-workspaces HEAD"
        .split_whitespace()
        .map(Into::into)
        .collect();
    let error = parse_host_args(args, &[]).err().unwrap().to_string();
    assert!(
        error.contains("`fallow list` moved to `fallow project info`"),
        "{error}"
    );
    assert!(error.contains("--workspace <NAME>"), "{error}");
    assert!(
        !error.contains("fallow project info --affected-tests"),
        "{error}"
    );
}

#[test]
fn only_companion_installs_use_the_signed_sibling() {
    for operation in ["setup", "cleanup"] {
        let args = ["setup", "--root", "type-aware", "type-aware", operation].map(Into::into);
        assert_eq!(companion_operation(&args), Some(3));
    }
    let args = ["setup", "type-aware", "status"].map(Into::into);
    assert_eq!(companion_operation(&args), None);
}

#[test]
fn project_views_and_audit_modes_have_one_spelling() {
    use clap::Parser as _;
    for args in [
        &["project", "info", "--boundaries"][..],
        &["project", "info", "--workspaces"],
        &["setup", "hooks", "gate-runtime", "probe"],
        &["audit", "--brief", "--decisions"],
        &["audit", "--max-decisions", "4"],
    ] {
        let error = Cli::try_parse_from(std::iter::once("fallow").chain(args.iter().copied()))
            .err()
            .unwrap();
        assert_eq!(error.exit_code(), 2, "{args:?}");
    }
    for directory in ["boundaries", "workspaces", "suppressions", "impact"] {
        Cli::try_parse_from(["fallow", "project", "info", directory]).unwrap();
    }
}

#[test]
fn audit_cache_children_match_migration_and_hints() {
    use crate::migrate::v4::{invocations, paths};
    let row = paths::lookup("audit-cache").unwrap();
    assert_eq!(row.children, &[("prune", "prune"), ("remove", "clear")]);
    for (old, new) in row.children {
        let before = format!("fallow audit-cache {old} --root remove");
        let after = format!("fallow config cache {new} --root remove");
        let argv = before.split_whitespace().map(Into::into).collect();
        let error = parse_host_args(argv, &[]).err().unwrap();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains(&format!("`{after}`")));
        assert_eq!(
            invocations::rewrite_command(&before).text.as_deref(),
            Some(after.as_str())
        );
        parse_host_args(after.split_whitespace().map(Into::into).collect(), &[]).unwrap();
    }
}

#[test]
fn config_children_do_not_trigger_a_show_hint() {
    let root = <Cli as clap::CommandFactory>::command();
    let config = root.find_subcommand("config").unwrap();
    for child in config.get_subcommands() {
        let args = ["fallow", "config", child.get_name()].map(Into::into);
        assert!(removed_command(&args, 1, false).is_none());
    }
}

#[test]
fn public_top_level_commands() {
    let root = crate::ext_dispatch::reference_command();
    let mut names: Vec<_> = root
        .get_subcommands()
        .filter(|cmd| !cmd.is_hide_set())
        .map(clap::Command::get_name)
        .collect();
    names.sort_unstable();
    assert_eq!(
        names.join(" "),
        "architecture audit ci cloud config coverage dead-code doctor duplication explain feedback fix flags guard health init inspect license migrate mutation project report schema security setup similar-code telemetry trace viz watch"
    );
}

#[test]
fn short_option_clusters_keep_root_values_separate_from_commands() {
    for args in [&["-qr", "check", "review"][..], &["-qrcheck", "review"]] {
        assert_eq!(
            first_subcommand_token(argv(args)).as_deref(),
            Some("review")
        );
    }
}

#[test]
fn subcommand_scan_matches_every_top_level_clap_option() {
    let command = <Cli as clap::CommandFactory>::command();
    for arg in command.get_arguments().filter(|arg| !arg.is_positional()) {
        for flag in option_spellings(arg) {
            if arg.get_action().takes_values() {
                assert!(
                    first_subcommand_token(argv(&[&flag, "check", "dead-code"]))
                        .as_deref()
                        .and_then(crate::migrate::v4::paths::lookup)
                        .is_none(),
                    "{flag} takes a value, so `check` after it is that value"
                );
                assert!(
                    first_subcommand_token(argv(&[&flag, "value", "check"]))
                        .as_deref()
                        .and_then(crate::migrate::v4::paths::lookup)
                        .is_some(),
                    "{flag} value check"
                );
            } else {
                assert!(
                    first_subcommand_token(argv(&[&flag, "check"]))
                        .as_deref()
                        .and_then(crate::migrate::v4::paths::lookup)
                        .is_some(),
                    "{flag} takes no value, so `check` after it is the subcommand"
                );
            }
        }
    }
}

#[test]
fn removed_ownership_emails_hash_names_anonymized() {
    let args = ["fallow", "health", "--ownership-emails", "hash"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .collect();
    let err = parse_host_args(args, &[])
        .err()
        .expect("hash should be rejected");
    let rendered = err.to_string();
    assert!(
        rendered.contains("--ownership-emails hash")
            && rendered.contains("--ownership-emails anonymized")
            && rendered.contains(fallow_types::MIGRATE_V4_HINT),
        "unexpected error: {rendered}"
    );
}

#[test]
fn unknown_command_before_version_or_help_is_rejected() {
    use clap::error::ErrorKind;

    let tmp = tempfile::tempdir().expect("tempdir");
    let existing = tmp.path().join("src");
    std::fs::create_dir(&existing).expect("create existing dir");
    let root_str = tmp.path().to_str().expect("utf8 path");

    for args in [
        vec!["fallow", "nope", "--version"],
        vec!["fallow", "nope", "-V"],
        vec!["fallow", "nope", "-v"],
        vec!["fallow", "nope", "--help"],
        vec!["fallow", "nope", "-h"],
        vec!["fallow", "nope", "-qv"],
        vec!["fallow", "nope", "--version", "extra"],
        vec!["fallow", "nope", "--version", "--bogus"],
        vec!["fallow", "nope", "--help", "extra"],
        vec!["fallow", "mcp-server", "--version"],
        vec!["fallow", "mcp-server", "--version", "--read-only"],
        vec!["fallow", "mcp-server", "--help", "--toolsets", "trace"],
        vec!["fallow", "lsp-server", "--version"],
        vec!["fallow", "--root", root_str, "nope", "--version"],
        vec!["fallow", "--root", root_str, "nope", "--version", "--bogus"],
        vec!["fallow", "nope", "--format", "json", "--version"],
        vec!["fallow", "nope", "--format", "json", "--help"],
    ] {
        let err = parse_host_args(args.iter().map(Into::into).collect(), &[])
            .err()
            .unwrap_or_else(|| panic!("{args:?} should fail"));
        assert_eq!(err.kind(), ErrorKind::InvalidSubcommand, "{args:?}: {err}");
        assert_eq!(err.exit_code(), 2, "{args:?}: {err}");
    }

    for args in [
        vec!["fallow", "--version"],
        vec!["fallow", "-V"],
        vec!["fallow", "-v"],
        vec!["fallow", "--version", "dead-code"],
        vec!["fallow", "--root", root_str, "src", "--version"],
        vec!["fallow", "--root", root_str, "src", "--version", "extra"],
        vec!["fallow", "--root", root_str, "src", "--version", "--bogus"],
        vec!["fallow", "./nope", "--version"],
        vec!["fallow", "nope.ts", "--version"],
    ] {
        let err = parse_host_args(args.iter().map(Into::into).collect(), &[])
            .err()
            .unwrap_or_else(|| panic!("{args:?} should return DisplayVersion"));
        assert_eq!(err.kind(), ErrorKind::DisplayVersion, "{args:?}: {err}");
        assert_eq!(err.exit_code(), 0, "{args:?}: {err}");
    }

    let err = parse_host_args(
        ["fallow", "--root", root_str, "src", "--help"]
            .into_iter()
            .map(Into::into)
            .collect(),
        &[],
    )
    .err()
    .expect("existing path with --help should return DisplayHelp");
    assert_eq!(err.kind(), ErrorKind::DisplayHelp);
    assert_eq!(err.exit_code(), 0);
}

#[test]
fn removed_coverage_flag_names_single_run_options_only_without_a_subcommand() {
    let combined = parse_host_args(
        ["fallow", "--coverage", "c.json"]
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect(),
        &[],
    )
    .err()
    .expect("bare --coverage should be rejected")
    .to_string();
    assert!(
        combined.contains("FALLOW_COVERAGE") && combined.contains("health.coverage"),
        "unexpected combined error: {combined}"
    );

    for argv in [
        ["fallow", "dead-code", "--coverage", "c.json"],
        ["fallow", "--coverage", "c.json", "dead-code"],
    ] {
        let named = parse_host_args(
            argv.into_iter().map(std::ffi::OsString::from).collect(),
            &[],
        )
        .err()
        .expect("named-command --coverage should be rejected")
        .to_string();
        assert!(
            !named.contains("FALLOW_COVERAGE") && named.contains("fallow health --coverage"),
            "unexpected named error for {argv:?}: {named}"
        );
    }
}

#[test]
fn unknown_command_with_double_dash_info_flag_does_not_panic() {
    let err = parse_host_args(
        ["fallow", "nope", "--", "--version"]
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect(),
        &[],
    )
    .err()
    .expect("unknown command should fail");
    assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    assert_eq!(err.exit_code(), 2);
    assert!(
        err.to_string().contains("unrecognized subcommand 'nope'"),
        "unexpected error: {err}"
    );

    // Passing a flag-shaped token directly exercises clap's full command build
    // in `ext_dispatch::unknown`, which panicked in debug builds when `root`
    // was not built before cloning subcommands.
    let flag_err = crate::ext_dispatch::unknown("--version");
    assert_eq!(flag_err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    assert_eq!(flag_err.exit_code(), 2);
}

#[test]
fn audit_no_fail_on_findings_conflicts_with_fail_on_findings_and_ci() {
    for argv in [
        [
            "fallow",
            "audit",
            "--no-fail-on-findings",
            "--fail-on-findings",
        ],
        [
            "fallow",
            "--fail-on-findings",
            "audit",
            "--no-fail-on-findings",
        ],
        ["fallow", "audit", "--no-fail-on-findings", "--ci"],
        ["fallow", "--ci", "audit", "--no-fail-on-findings"],
    ] {
        let err = parse_host_args(
            argv.into_iter().map(std::ffi::OsString::from).collect(),
            &[],
        )
        .err()
        .unwrap_or_else(|| panic!("{argv:?} should conflict"));
        assert_eq!(
            err.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{argv:?}: {err}"
        );
        assert_eq!(err.exit_code(), 2, "{argv:?}: {err}");
    }
}
