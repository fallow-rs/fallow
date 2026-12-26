//! `fallow config show` subcommand: show the resolved config and which file was loaded.
//!
//! Mirrors `eslint --print-config`, `dprint output-resolved-config`, and similar
//! ecosystem patterns. Closes the "is my config even loaded?" silent-failure gap.

use std::path::Path;
use std::process::ExitCode;

use fallow_config::{
    CommandKind, EnvSnapshot, FallowConfig, OutputFormat, ProductionAnalysis,
    SEMANTIC_REFINABLE_KINDS, Severity, TypeAwareInputs,
};
use fallow_engine::resolved_run::{TypeAwareConfigInput, decide_type_aware};

use crate::error::emit_input_error;
use crate::exit_codes::RESOURCE_UNAVAILABLE_EXIT_CODE as EXIT_NO_CONFIG;

/// Run the `fallow config show` subcommand.
///
/// - `path_only = false` (default): print the JSON-serialized config (with
///   `extends` resolved) to stdout, and the `loaded config: <path>` provenance
///   line to stderr (unless `quiet`), so stdout stays clean, parseable JSON that
///   pipes straight into `jq` regardless of `--format`.
/// - `path_only = true`: print only the path to stdout, one line, no JSON.
///   Easier to consume from shell scripts.
///
/// When `explicit_config` is `Some`, that path is loaded directly (matching
/// the global `--config` flag's semantics elsewhere in the CLI). Otherwise
/// `find_and_load` walks up from `root` looking for a config file.
///
/// `output` selects the error envelope: `OutputFormat::Json` emits structured
/// `{"error": true, "message": ..., "exit_code": 2}` on stdout for failed
/// loads (matching the rest of the CLI's error contract); other formats
/// render to stderr.
#[cfg(test)]
fn run_config(
    root: &Path,
    explicit_config: Option<&Path>,
    path_only: bool,
    output: OutputFormat,
    quiet: bool,
) -> ExitCode {
    run_config_with_options(&RunConfigInput {
        root,
        explicit_config,
        path_only,
        output,
        quiet,
        json_style: crate::json_style::JsonStyle::Compact,
        options: fallow_engine::project_config::ConfigFileOptions::default(),
        env: &EnvSnapshot::none(),
        explain: false,
    })
}

#[derive(Clone)]
pub struct RunConfigInput<'a> {
    pub(crate) root: &'a Path,
    pub(crate) explicit_config: Option<&'a Path>,
    pub(crate) path_only: bool,
    pub(crate) explain: bool,
    pub(crate) output: OutputFormat,
    pub(crate) quiet: bool,
    pub(crate) json_style: crate::json_style::JsonStyle,
    pub(crate) options: fallow_engine::project_config::ConfigFileOptions,
    pub(crate) env: &'a EnvSnapshot,
}

/// Shown when a type-aware run can give a finding a higher severity than the
/// one that the JSON shows for its rule.
const CONFIRMED_CLASS_MEMBER_NOTE: &str = "note: when type-aware analysis confirms an `unused-class-member` finding, its severity can be `error`, not `warn`. To keep `warn`, set `rules.unused-class-member` to `warn`. A matching `overrides` entry has priority.";

/// Whether type-aware analysis is on for an analysis run or for an audit.
fn type_aware_active(input: &RunConfigInput<'_>, config: &FallowConfig) -> bool {
    let section = TypeAwareConfigInput {
        section: &config.type_aware,
        audit: config.audit.type_aware,
        file: None,
        root: None,
    };
    [CommandKind::DeadCode, CommandKind::Audit]
        .into_iter()
        .filter_map(|command| {
            decide_type_aware(command, &TypeAwareInputs::default(), input.env, section).ok()
        })
        .any(|settings| *settings.enabled.value())
}

struct SeverityNoteContext<'a> {
    config: &'a FallowConfig,
    type_aware: bool,
    dead_code_prod: bool,
}

type SeverityNoteRule = (fn(&SeverityNoteContext<'_>) -> bool, &'static str);

const SEVERITY_NOTE_RULES: &[SeverityNoteRule] = &[
    (
        |ctx| ctx.type_aware && !ctx.config.rules.unused_class_members_configured,
        CONFIRMED_CLASS_MEMBER_NOTE,
    ),
    (
        |ctx| {
            ctx.type_aware
                && ctx.config.rules.private_type_leaks == Severity::Off
                && !ctx.config.rules.private_type_leaks_configured
        },
        "note: type-aware analysis enables `private-type-leak` as `warn` by default. Set `rules.private-type-leak` to `off` to keep it disabled.",
    ),
    (
        |ctx| ctx.type_aware && has_error_refinable_rule(ctx.config),
        "note: when the type-aware companion is unavailable, `error` on refinable rules (`unused-export`, `unused-type`, `unused-class-member`, `test-only-export`, `private-type-leak`) is lowered to `warn`.",
    ),
    (
        |ctx| ctx.dead_code_prod && has_production_disabled_rule(ctx.config),
        "note: production mode disables `unused-dev-dependency`, `unused-optional-dependency`, `test-only-dependency`, `test-only-export`, `test-only-file`, and `unused-package-import`.",
    ),
    (
        |ctx| !ctx.dead_code_prod && ctx.config.rules.type_only_dependencies != Severity::Off,
        "note: `type-only-dependency` is reported only when production mode is active.",
    ),
    (
        |ctx| {
            ctx.config.rules.complexity_file_lines != Severity::Off
                && !ctx.config.health.file_lines_check_enabled()
        },
        "note: `long-file` is inactive until `health.maxFileLines` is set.",
    ),
    (
        |ctx| !ctx.config.overrides.is_empty(),
        "note: `overrides` can change rule severities for matching file globs.",
    ),
    (
        |ctx| {
            !ctx.config.banned_dependencies.is_empty()
                && ctx.config.rules.policy_violation != Severity::Off
        },
        "note: `bannedDependencies` reports `policy-violation` as `error` by default (or each entry's severity) instead of `rules.policy-violation`.",
    ),
    (
        |ctx| {
            !ctx.config.rule_packs.is_empty() && ctx.config.rules.policy_violation != Severity::Off
        },
        "note: `rulePacks` can set a per-rule severity for `policy-violation` findings instead of `rules.policy-violation`.",
    ),
    (
        |ctx| {
            !ctx.config.audit.gate_test_files.unwrap_or(false)
                && has_error_complexity_rule(ctx.config)
        },
        "note: `fallow audit` lowers complexity `error` findings in test files to `warn` when `audit.gateTestFiles` is off.",
    ),
];

fn has_error_refinable_rule(config: &FallowConfig) -> bool {
    SEMANTIC_REFINABLE_KINDS
        .iter()
        .any(|&rule| config.rules.severity_for_kind(rule) == Severity::Error)
}

const fn has_production_disabled_rule(config: &FallowConfig) -> bool {
    let rules = &config.rules;
    !matches!(rules.unused_dev_dependencies, Severity::Off)
        || !matches!(rules.unused_optional_dependencies, Severity::Off)
        || !matches!(rules.test_only_dependencies, Severity::Off)
        || !matches!(rules.test_only_exports, Severity::Off)
        || !matches!(rules.test_only_files, Severity::Off)
        || !matches!(rules.unused_package_imports, Severity::Off)
}

const fn has_error_complexity_rule(config: &FallowConfig) -> bool {
    let rules = &config.rules;
    matches!(rules.complexity_cyclomatic, Severity::Error)
        || matches!(rules.complexity_cognitive, Severity::Error)
        || matches!(rules.complexity_crap, Severity::Error)
        || matches!(rules.complexity_file_lines, Severity::Error)
}

/// Collect stderr notes for rules whose runtime severity can differ from the
/// JSON printed by `fallow config show`.
fn config_severity_notes(input: &RunConfigInput<'_>, config: &FallowConfig) -> Vec<&'static str> {
    let ctx = SeverityNoteContext {
        config,
        type_aware: type_aware_active(input, config),
        dead_code_prod: config.production.for_analysis(ProductionAnalysis::DeadCode),
    };
    let mut notes: Vec<&'static str> = SEVERITY_NOTE_RULES
        .iter()
        .filter_map(|&(matches, note)| matches(&ctx).then_some(note))
        .collect();
    if !notes.is_empty() {
        notes.push(
            "note: run `fallow config show --resolved --for <command>` to see the effective severity of every rule.",
        );
    }
    notes
}

pub fn run_config_with_options(input: &RunConfigInput<'_>) -> ExitCode {
    let output = input.output;
    let result = fallow_engine::project_config::load_config_file(
        input.root,
        input.explicit_config,
        input.options.clone(),
    )
    .map(|file| file.path.map(|path| (file.config, path)));

    match result {
        Ok(Some((mut config, path))) => {
            if let Err(errors) = config.validate_resolved_boundaries(input.root) {
                let joined = errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n  - ");
                let msg = format!("invalid boundary configuration:\n  - {joined}");
                return emit_input_error(&msg, output);
            }
            crate::runtime_support::warn_ignored_plugins(
                config.plugin_notice(input.root).as_slice(),
            );
            if input.explain {
                crate::runtime_support::explain_config_paths(&config);
            }
            if input.path_only {
                // Machine payload for `--path`: the config file path on stdout.
                crate::report::sink::outln!("{}", path.display());
                return ExitCode::SUCCESS;
            }
            config.framework.retain(|plugin| !plugin.is_copy);
            print_config(
                input,
                &config,
                &format!("loaded config: {}", path.display()),
            )
        }
        Ok(None) => {
            if input.path_only {
                // No config file exists, so there is no path to print. Preserve
                // the not-found exit code for scripts that probe for a config.
                return ExitCode::from(EXIT_NO_CONFIG);
            }
            // `fallow config show` answers "what am I running with?" On a zero-config
            // project (fully supported) that is the resolved default config, and
            // the command succeeds: exit 0 with the defaults on stdout so
            // `fallow config show | jq` works and an agent does not read a non-zero
            // code as an error. The provenance line stays stderr chrome.
            print_config(
                input,
                &FallowConfig::default(),
                "no config file found, using defaults",
            )
        }
        Err(fallow_engine::project_config::ConfigLoadError::Code { error, .. })
            if matches!(output, OutputFormat::Json) =>
        {
            let mut body = serde_json::json!({
                "error": true,
                "code": error.kind.error_code(),
                "message": error.message,
                "exit_code": crate::exit_codes::EXIT_INVALID_INPUT,
            });
            if let Some(hint) = &error.hint {
                body["help"] = serde_json::Value::String(hint.clone());
            }
            crate::report::sink::stdoutln!("{body}");
            crate::exit_codes::exit_invalid_input()
        }
        Err(err) => emit_input_error(&err.command_line_message(input.root, None), output),
    }
}

/// Print the config JSON on stdout. The provenance line and the note go to
/// stderr, so `fallow config show | jq` gets clean, parseable JSON with each
/// format.
fn print_config(input: &RunConfigInput<'_>, config: &FallowConfig, provenance: &str) -> ExitCode {
    if !input.quiet {
        errln!("{provenance}");
        for note in config_severity_notes(input, config) {
            errln!("{note}");
        }
    }
    match input.json_style.serialize(config) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => emit_input_error(&format!("failed to serialize config: {e}"), input.output),
    }
}

/// Run `fallow config show`: the view of the run with `--resolved`, else the
/// loaded config file.
pub fn run_config_command(
    dispatch: &crate::DispatchContext<'_>,
    args: &crate::cli_args::ConfigArgs,
) -> ExitCode {
    if args.resolved {
        return run_resolved_view(dispatch, args);
    }
    let env = EnvSnapshot::capture();
    let code_trust = crate::run_inputs::resolved_cli_code_config_trust(
        dispatch.cli.code_config.map(Into::into),
        &env,
    );
    run_config_with_options(&RunConfigInput {
        root: dispatch.root,
        explain: dispatch.cli.explain,
        explicit_config: dispatch.cli.config.as_deref(),
        path_only: args.path,
        output: dispatch.output,
        quiet: dispatch.quiet,
        json_style: dispatch.json_style,
        options: fallow_engine::project_config::ConfigFileOptions::new(
            dispatch.cli.allow_remote_extends,
            code_trust,
            &env,
        ),
        env: &env,
    })
}

/// Run `fallow config show --resolved`: resolve the run of the command that
/// `--for` names, without its side effects, and print the view of the run as
/// JSON on stdout for each output format. A path under the root prints
/// relative to the root. The run notices print as notes on stderr when the
/// user selected the human format. A resolve error, and `--only-analyses` or `--skip-analyses`
/// with a `--for` command of one analysis, print as a structured error and
/// give exit code 2.
pub fn run_resolved_view(
    dispatch: &crate::DispatchContext<'_>,
    args: &crate::cli_args::ConfigArgs,
) -> ExitCode {
    let output = dispatch.output;
    if let Some(message) = single_analysis_list_error(args) {
        return emit_input_error(&message, output);
    }
    let Some(inputs) = dispatch.run_inputs else {
        return emit_input_error("this command resolves no run", output);
    };
    let run = match fallow_engine::resolved_run::resolve_run(inputs) {
        Ok(run) => run,
        Err(err) => {
            let given = dispatch.cli.config.as_deref();
            return emit_input_error(
                &crate::cli_production::resolve_error_message(&err, dispatch.root, given),
                output,
            );
        }
    };
    if let Err(message) = crate::check::validate_resolved_type_aware_inputs(&run) {
        return emit_input_error(&message, output);
    }
    crate::runtime_support::warn_ignored_plugins(run.notices());
    let mut view = match serde_json::to_value(run.view()) {
        Ok(view) => view,
        Err(e) => return emit_input_error(&format!("failed to serialize the run: {e}"), output),
    };
    let notes = crate::cli_format::selected_output(dispatch.cli);
    crate::report::notices::print_run_notices(run.notices(), notes, dispatch.quiet);
    relativize_paths(&mut view, run.root().value());
    match dispatch.json_style.serialize_report(view) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => emit_input_error(&format!("failed to serialize the run: {e}"), output),
    }
}

/// The error for `--only-analyses` or `--skip-analyses` with a `--for` command that runs one
/// analysis: that command has no selection, so the flag would have no effect.
fn single_analysis_list_error(args: &crate::cli_args::ConfigArgs) -> Option<String> {
    use crate::cli_args::ForCommand;
    let command = match args.for_command? {
        ForCommand::Combined | ForCommand::Audit => return None,
        ForCommand::DeadCode => "dead-code",
        ForCommand::Duplication => "duplication",
        ForCommand::Health => "health",
    };
    let flag = if !args.only.is_empty() {
        "--only-analyses"
    } else if !args.skip.is_empty() {
        "--skip-analyses"
    } else {
        return None;
    };
    Some(format!(
        "{flag} has no effect with --for {command}, because that command runs one analysis. \
         Use --for combined or --for audit."
    ))
}

/// Rewrite every path string under `root` relative to `root`. The `root`
/// member keeps its absolute path, so a reader can join the others to it.
fn relativize_paths(view: &mut serde_json::Value, root: &Path) {
    fn walk(value: &mut serde_json::Value, prefixes: &[String]) {
        match value {
            serde_json::Value::String(text) => {
                if let Some(rest) = prefixes.iter().find_map(|prefix| text.strip_prefix(prefix)) {
                    *text = rest.replace('\\', "/");
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, prefixes);
                }
            }
            serde_json::Value::Object(members) => {
                members
                    .values_mut()
                    .for_each(|member| walk(member, prefixes));
            }
            _ => {}
        }
    }
    let display = root.display().to_string();
    let prefixes = [
        format!("{display}/"),
        format!("{display}\\"),
        format!("{}/", display.replace('\\', "/")),
    ];
    let root_member = view.get("root").cloned();
    walk(view, &prefixes);
    if let (Some(member), Some(object)) = (root_member, view.as_object_mut()) {
        object.insert("root".to_owned(), member);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::exit_invalid_input;

    #[test]
    fn run_config_no_file_prints_defaults_and_succeeds() {
        // A zero-config project is fully supported: `fallow config show` answers
        // "what am I running with?" with the resolved defaults and exits 0, so an
        // agent does not misread a non-zero code as an error.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let exit = run_config(dir.path(), None, false, OutputFormat::Human, false);
        assert_eq!(format!("{exit:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    #[test]
    fn run_config_with_file_returns_success() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(
            dir.path().join(".fallowrc.json"),
            r#"{"entry": ["src/index.ts"]}"#,
        )
        .unwrap();
        let exit = run_config(dir.path(), None, false, OutputFormat::Human, false);
        assert_eq!(format!("{exit:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    #[test]
    fn run_config_path_only_with_file_returns_success() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".fallowrc.json"), "{}").unwrap();
        let exit = run_config(dir.path(), None, true, OutputFormat::Human, false);
        assert_eq!(format!("{exit:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    #[test]
    fn run_config_path_only_no_file_returns_exit_3() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let exit = run_config(dir.path(), None, true, OutputFormat::Human, false);
        assert_eq!(
            format!("{exit:?}"),
            format!("{:?}", ExitCode::from(EXIT_NO_CONFIG))
        );
    }

    #[test]
    fn run_config_explicit_config_path_is_used_over_discovery() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let discovered = dir.path().join(".fallowrc.json");
        std::fs::write(&discovered, r#"{"entry": ["src/discovered.ts"]}"#).unwrap();
        let explicit = dir.path().join("explicit.json");
        std::fs::write(&explicit, r#"{"entry": ["src/explicit.ts"]}"#).unwrap();

        let exit = run_config(
            dir.path(),
            Some(&explicit),
            true,
            OutputFormat::Human,
            false,
        );
        assert_eq!(format!("{exit:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    #[test]
    fn run_config_explicit_config_missing_returns_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist.json");
        let exit = run_config(
            dir.path(),
            Some(&missing),
            false,
            OutputFormat::Human,
            false,
        );
        assert_eq!(format!("{exit:?}"), format!("{:?}", exit_invalid_input()));
    }

    #[test]
    fn run_config_rejects_unknown_boundary_zone_reference() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(
            dir.path().join(".fallowrc.json"),
            r#"{
                "boundaries": {
                    "zones": [{ "name": "ui", "patterns": ["src/ui/**"] }],
                    "rules": [{ "from": "ui", "allow": ["typo-zone"] }]
                }
            }"#,
        )
        .unwrap();
        let exit = run_config(dir.path(), None, false, OutputFormat::Human, false);
        assert_eq!(format!("{exit:?}"), format!("{:?}", exit_invalid_input()));
    }
}
