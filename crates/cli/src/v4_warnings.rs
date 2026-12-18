//! Migration notices for deprecated spellings and options that a command ignores.

use crate::migrate::v4::paths;
use crate::migrate::v4::unread::{Migration, Target, canonical};
use clap::parser::ValueSource;
use clap::{ArgMatches, Command};

pub(super) fn warn(root: &Command, matches: &ArgMatches) {
    // clap stores an alias under its canonical name. Check the original
    // spelling only when the parsed command actually sets the format.
    if matches.value_source("format") == Some(ValueSource::CommandLine) && supplied("--output") {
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
            if long == "dupes-baseline" {
                eprintln!(
                    "warning: --dupes-baseline on bare fallow is deprecated. Version 4 removes it. Set baselines.duplication in the config for combined runs, or use fallow duplication --baseline."
                );
                continue;
            }
            if long == "health-baseline" {
                eprintln!(
                    "warning: --health-baseline on bare fallow is deprecated. Version 4 removes it. Set baselines.health in the config for combined runs, or use fallow health --baseline."
                );
                continue;
            }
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

/// Emit one notice per explicit flag on the resolved run. In particular,
/// the two revisions of an audit share the same selection.
pub fn warn_type_aware_selection(
    dispatch: &crate::DispatchContext<'_>,
    command: fallow_config::RunCommand,
    plan: fallow_config::RunPlan,
) {
    use fallow_config::RunCommand;
    if dispatch.quiet {
        return;
    }
    let raw: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let args: Vec<_> = raw.iter().map(String::as_str).collect();
    if command == RunCommand::Combined
        && let Some((option, value)) = crate::migrate::v4::unread::architecture_change(&args)
    {
        eprintln!(
            "warning: In version 4, {value} in {option} no longer includes the architecture report. Add architecture to the list to keep today's result."
        );
    }
    let name = match command {
        RunCommand::Combined => "fallow",
        RunCommand::Audit => "audit",
    };
    let no_reader = selection_ignores_types(name, &args);
    if command.reads_type_aware(plan.dead_code.runs(), plan.health.runs())
        || (!no_reader && command == RunCommand::Combined)
    {
        return;
    }
    let reason = match command {
        RunCommand::Combined => "this run skips the dead-code and health analyses",
        RunCommand::Audit => "this audit skips the dead-code analysis",
    };
    warn_type_aware_flags(dispatch.cli, reason, command == RunCommand::Audit);
}

fn selection_ignores_types(command: &str, args: &[&str]) -> bool {
    Target::from_command(command, |flag| args.contains(&flag)).is_some_and(|target| {
        target
            .with_selection(command, args)
            .classify("--type-aware", false)
            == Some(Migration::Remove)
    })
}

pub fn warn_duplication_prune(cli: &crate::Cli) {
    warn_type_aware_flags(cli, "this prune runs only the duplication analysis", true);
}

fn warn_type_aware_flags(cli: &crate::Cli, reason: &str, accepts_project: bool) {
    for (flag, explicit) in [
        ("--type-aware", cli.type_aware),
        ("--no-type-aware", cli.no_type_aware),
        ("--type-aware-require", cli.type_aware_require.is_some()),
        (
            "--type-aware-project",
            accepts_project && !cli.type_aware_project.is_empty(),
        ),
    ] {
        if explicit {
            eprintln!(
                "warning: {flag} has no effect, because {reason}. Version 4 rejects it. Remove the option."
            );
        }
    }
}

/// Compare the original input with the resolved run. The latter retains
/// only the variables that the command actually reads.
pub fn warn_production_env(
    inputs: Option<&fallow_config::RunInputs>,
    run: &fallow_engine::resolved_run::ResolvedRun,
    quiet: bool,
    command: &str,
) {
    use fallow_config::{EnvVar, PlannedAnalysis};
    if quiet {
        return;
    }
    let Some(inputs) = inputs else { return };
    let requested = [EnvVar::ProductionDeadCode, EnvVar::Production]
        .into_iter()
        .find_map(|var| inputs.env().bool(var).set().map(|value| (var, value)));
    // Explicit switches take precedence over either variable in version 4.
    if let Some((variable, value)) = requested
        && value != *run.production(PlannedAnalysis::DeadCode).value()
        && !supplied("--production")
        && !supplied("--no-production")
    {
        let invoked = super::first_subcommand_token(
            std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()),
        );
        let command = match (command, invoked.as_deref()) {
            ("trace error", Some("trace-error")) => "trace-error",
            ("rule-pack test", Some("config")) => "config rule-pack test",
            ("plugin-check", Some("config")) => "config plugins",
            _ => command,
        };
        eprintln!(
            "warning: {} has no effect on fallow {command}. Version 4 applies it.",
            variable.name()
        );
    }
}

pub(super) fn warn_unread(root: &Command, matches: &ArgMatches, bridged: bool, quiet: bool) {
    let Some((name, sub)) = matches.subcommand() else {
        return;
    };
    let (path, leaf) = command_path(name, sub);
    let review_alias = name == "audit"
        && super::args_invoked_review_alias(
            std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()),
        );
    let has = |flag: &str| {
        if flag == "--brief" && review_alias {
            return true;
        }
        let id = flag.trim_start_matches("--").replace('-', "_");
        on_command_line(sub, &id)
    };
    if !quiet {
        warn_dupes_baseline(&path, leaf);
    }
    let Some(target) = Target::from_command(&path, has).or_else(|| Target::from_command(name, has))
    else {
        return;
    };
    let command = mode_name(target, &path, bridged, has);
    let growth_gate = matches.get_flag("fail_on_baseline_growth");
    for arg in root.get_arguments().filter(|arg| arg.is_global_set()) {
        if matches.value_source(arg.get_id().as_str()) != Some(ValueSource::CommandLine) {
            continue;
        }
        let Some(long) = arg.get_long() else { continue };
        let option = format!("--{long}");
        let migration = target.classify(canonical(&option), growth_gate);
        if quiet && migration != Some(Migration::QuietTrace) {
            continue;
        }
        let option = match option.as_str() {
            "--changed-since" if supplied("--base") => "--base",
            "--report-path-prefix" if supplied("--annotations-path-prefix") => {
                "--annotations-path-prefix"
            }
            other => other,
        };
        emit_unread_warning(migration, option, &command);
    }
    if quiet {
        return;
    }
    if name == "audit"
        && let Some(audit) = root.find_subcommand(name)
    {
        warn_audit_options(audit, sub, target, &command);
    }
    if target == Target::ImpactClosure && growth_gate {
        eprintln!("Run the baseline growth gate in a separate `fallow dead-code` command.");
    }
}

/// The full command path and the matches of its last subcommand.
fn command_path<'a>(name: &str, sub: &'a ArgMatches) -> (String, &'a ArgMatches) {
    let mut path = name.to_owned();
    let mut leaf = sub;
    while let Some((child, next)) = leaf.subcommand() {
        path.push(' ');
        path.push_str(child);
        leaf = next;
    }
    (path, leaf)
}

fn on_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.try_contains_id(id).unwrap_or(false)
        && matches.value_source(id) == Some(ValueSource::CommandLine)
}

fn warn_dupes_baseline(path: &str, leaf: &ArgMatches) {
    if matches!(path, "audit" | "baselines prune")
        && on_command_line(leaf, "dupes_baseline")
        && supplied("--dupes-baseline")
    {
        eprintln!("warning: --dupes-baseline is deprecated. Use --duplication-baseline.");
    }
}

/// Warn for the options of `fallow audit` that the selected report ignores.
fn warn_audit_options(audit: &Command, matches: &ArgMatches, target: Target, command: &str) {
    for arg in audit.get_arguments().filter(|arg| !arg.is_global_set()) {
        if !on_command_line(matches, arg.get_id().as_str()) {
            continue;
        }
        let Some(long) = arg.get_long() else { continue };
        let option = format!("--{long}");
        let migration = target.classify(canonical(&option), false);
        let option = match option.as_str() {
            "--only" if supplied("--only-analyses") => "--only-analyses",
            "--skip" if supplied("--skip-analyses") => "--skip-analyses",
            other => other,
        };
        emit_unread_warning(migration, option, command);
    }
}

fn emit_unread_warning(migration: Option<Migration>, option: &str, command: &str) {
    match migration {
        Some(Migration::Remove) => {
            eprintln!("warning: {option} has no effect on fallow {command}. Version 4 rejects it.");
        }
        Some(Migration::Applied) => {
            eprintln!(
                "warning: {option} has no effect on fallow {command}. Version 4 applies it. Remove the option to keep this result after the upgrade."
            );
        }
        Some(Migration::QuietTrace) => {
            eprintln!(
                "warning: Version 4 rejects {option} on fallow {command}. Use --quiet with --format human or --format json."
            );
        }
        Some(Migration::SplitGate) => {
            eprintln!("warning: Version 4 rejects {option} on fallow {command}.");
        }
        _ => {}
    }
}

fn scope_mode(name: &str, has: impl Fn(&str) -> bool) -> Option<String> {
    let modes: &[&str] = match name {
        "list" => &["--boundaries", "--workspaces"],
        "config" => &["--resolved"],
        "trace" => &["--dependency", "--path"],
        "dead-code" => &[
            "--trace-file",
            "--trace-dependency",
            "--trace",
            "--symbol-impact",
        ],
        "dupes" => &["--trace"],
        "audit" => &[
            "--walkthrough",
            "--walkthrough-guide",
            "--walkthrough-file",
            "--brief",
        ],
        "flags" => &["--retirement"],
        _ => return None,
    };
    modes
        .iter()
        .find(|mode| has(mode))
        .map(|mode| format!("{name} {mode}"))
}

fn mode_name(target: Target, name: &str, bridged: bool, has: impl Fn(&str) -> bool) -> String {
    let scope = scope_mode(name, has);
    let path = match target {
        Target::Scope(_) => scope.as_deref().unwrap_or(name),
        Target::EntryWeight => "list --entry-weight",
        Target::AffectedTests => "list --affected-tests",
        Target::InspectFile => "inspect --file",
        Target::InspectSymbol => "inspect --symbol",
        Target::ImpactClosure => "dead-code --impact-closure",
        _ => name,
    };
    if bridged {
        for row in paths::ROWS {
            if path == row.old {
                return row.new.to_owned();
            }
            if let Some(child) = path
                .strip_prefix(row.old)
                .and_then(|rest| rest.strip_prefix(' '))
            {
                let child = row
                    .children
                    .iter()
                    .find(|(old, _)| *old == child)
                    .map_or(child, |(_, new)| new);
                return format!("{} {child}", row.new);
            }
        }
    }
    path.to_owned()
}

fn supplied(option: &str) -> bool {
    std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg.as_encoded_bytes().split(|&b| b == b'=').next() == Some(option.as_bytes()))
}
