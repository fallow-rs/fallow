//! Migration notices for spellings that clap resolves to a current argument.

use clap::parser::ValueSource;
use clap::{ArgMatches, Command};

pub(super) fn warn(root: &Command, matches: &ArgMatches) {
    // clap stores an alias under its canonical name. Check the original
    // spelling only when the parsed command actually sets the format.
    if matches.value_source("format") == Some(ValueSource::CommandLine)
        && std::env::args_os()
            .skip(1)
            .take_while(|arg| arg != "--")
            .any(|arg| arg == "--output" || arg.as_encoded_bytes().starts_with(b"--output="))
    {
        eprintln!("warning: --output is deprecated. Use --format.");
    }
    if matches
        .get_raw("save_regression_baseline")
        .is_some_and(|mut values| values.any(|v| v.is_empty()))
    {
        eprintln!(
            "warning: --save-regression-baseline without a path is deprecated. Specify a file and read it with --regression-baseline."
        );
    }
    if matches
        .get_raw("baseline_mode")
        .is_some_and(|mut values| values.any(|v| v == "count"))
    {
        eprintln!(
            "warning: --baseline-mode count is deprecated. Save an identity baseline with --baseline-mode identity."
        );
    }
    if matches.value_source("dupes_mode") == Some(ValueSource::CommandLine) {
        warn_mode("--dupes-mode");
    }
    let Some((name, sub)) = matches.subcommand() else {
        warn_combined_options(root, matches);
        return;
    };
    if name == "audit"
        && super::args_invoked_review_alias(
            std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()),
        )
    {
        eprintln!(
            "warning: The review alias can change in v4. Use fallow audit --brief to keep this behavior."
        );
    }
    match name {
        "config-schema" | "plugin-schema" | "rule-pack-schema" => {
            let target = name.trim_end_matches("-schema");
            eprintln!("warning: fallow {name} is deprecated. In v4 use fallow schema {target}.");
        }
        "trace-error" => {
            eprintln!("warning: fallow trace-error is deprecated. In v4 use fallow trace error.");
        }
        "audit-cache" => {
            eprintln!("warning: fallow audit-cache is deprecated. In v4 use fallow cache.");
        }
        "dead-code" if sub.value_source("unused_deps") == Some(ValueSource::CommandLine) => {
            eprintln!(
                "warning: --unused-deps includes misplaced dependencies in v3. In v4 use --unused-deps --misplaced-deps to keep this selection."
            );
        }
        "dupes" if sub.value_source("mode") == Some(ValueSource::CommandLine) => {
            warn_mode("--mode");
        }
        _ => {}
    }
}

fn warn_mode(option: &str) {
    eprintln!(
        "warning: The v3 {option} names become deprecated aliases in v4. Review duplicates.mode before you upgrade."
    );
}

fn warn_combined_options(root: &Command, matches: &ArgMatches) {
    for selector in ["only", "skip"] {
        if matches
            .get_raw(selector)
            .is_some_and(|mut values| values.any(|v| v == "check"))
        {
            eprintln!("warning: check in --{selector} is deprecated. Use dead-code.");
        }
    }
    for arg in root.get_arguments() {
        let Some(long) = arg.get_long() else { continue };
        let command = if long.starts_with("dupes-") {
            "dupes"
        } else if arg.get_help_heading() == Some("Health")
            || matches!(long, "health-baseline" | "production-health")
        {
            "health"
        } else {
            continue;
        };
        if matches.value_source(arg.get_id().as_str()) == Some(ValueSource::CommandLine) {
            let option = long
                .strip_prefix("dupes-")
                .or_else(|| long.strip_prefix("health-"))
                .or_else(|| long.strip_suffix("-health"))
                .unwrap_or(long);
            eprintln!(
                "warning: --{long} on bare fallow is deprecated. Use fallow {command} --{option} for that analysis."
            );
        }
    }
}
