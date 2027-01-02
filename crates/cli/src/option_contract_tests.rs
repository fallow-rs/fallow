//! Drift checks comparing `contracts/options.json` against the real `clap` command tree,
//! `GLOBAL_OPTION_SUPPORT`, `env_policy`, and VS Code settings.

use std::any::TypeId;
use std::path::PathBuf;

use clap::{Arg, ArgAction, Command, CommandFactory};
use fallow_config::{CommandKind, EnvVar, Surface};
use fallow_engine::resolved_run::env_var_applies;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use serde_json::Value;

use crate::cli_args::Cli;
use crate::global_option_support::{BARE_RUN, GLOBAL_OPTION_SUPPORT, Support};

const OPTIONS_JSON: &str = include_str!("../../../contracts/options.json");
const VSCODE_PACKAGE_JSON: &str = include_str!("../../../editors/vscode/package.json");

const EXPECTED_HOSTS: [&str; 5] = ["cli", "mcp", "napi", "lsp", "vscode"];

/// Non-hidden global CLI flags outside `contracts/options.json` because they apply
/// to fewer than three hosts.
const NON_CONTRACT_GLOBAL_FLAGS: &[(&str, &str)] = &[
    ("baseline-base", "CLI-only baseline growth comparison ref."),
    (
        "baseline-mode",
        "Exposed on CLI and MCP only (fewer than three hosts).",
    ),
    ("ci", "CLI-only CI preset shorthand."),
    (
        "diff-file",
        "Exposed on CLI and NAPI only (fewer than three hosts).",
    ),
    ("diff-stdin", "CLI-only stdin shorthand for --diff-file -."),
    (
        "explain",
        "Exposed on CLI and NAPI only (fewer than three hosts).",
    ),
    (
        "fail-on-baseline-growth",
        "CLI-only baseline growth CI gate.",
    ),
    ("fail-on-parse-error", "CLI-only parse error CI gate."),
    ("fail-on-stale-baseline", "CLI-only stale baseline CI gate."),
    ("format", "CLI-only output format selector."),
    ("full-tables", "CLI-only modifier for --lean JSON output."),
    ("json-file", "CLI-only sidecar JSON output path."),
    ("lean", "CLI-only compact JSON output flag."),
    ("max-file-size", "CLI-only file size cap flag."),
    ("output-file", "CLI-only report output path."),
    ("performance", "CLI-only per-stage timing output flag."),
    ("pretty", "CLI-only indented JSON output flag."),
    ("quiet", "CLI-only progress suppression flag."),
    ("report-path-prefix", "CLI-only CI path prefix override."),
    ("sarif-file", "CLI-only sidecar SARIF output path."),
    ("save-baseline", "CLI-only baseline writer flag."),
    (
        "save-regression-baseline",
        "CLI-only regression baseline writer flag.",
    ),
    (
        "type-aware-run-external-code",
        "CLI-only opt-in for external tsrs content mappers.",
    ),
];

/// Non-hidden subcommand-local CLI flags outside `contracts/options.json` because
/// they apply to fewer than three hosts or act as positional/target/view selectors.
const NON_CONTRACT_SUBCOMMAND_FLAGS: &[(&str, &[(&str, &str)])] = &[
    (
        "duplication",
        &[
            (
                "no-fragments",
                "CLI and MCP only (MCP uses inverted include_fragments).",
            ),
            ("trace", "CLI-only trace selector; MCP uses trace:clone."),
        ],
    ),
    (
        "health",
        &[
            (
                "crap-coverage",
                "CLI-only override for health.crapCoverage.",
            ),
            (
                "fail-on-stale-threshold-override",
                "CLI-only threshold override gate.",
            ),
            (
                "fail-on-unmatched-coverage",
                "CLI-only unmatched coverage gate.",
            ),
            ("low-traffic-threshold", "CLI and MCP only (2 hosts)."),
            ("min-invocations-hot", "CLI and MCP only (2 hosts)."),
            ("min-observation-volume", "CLI and MCP only (2 hosts)."),
            ("mutation-report", "CLI-only saved mutation report join."),
            (
                "no-fail-on-stale-threshold-override",
                "CLI-only negation of --fail-on-stale-threshold-override.",
            ),
            ("save-snapshot", "CLI-only health snapshot writer."),
        ],
    ),
    (
        "audit",
        &[
            (
                "approve-config-change",
                "CLI-only scoped maintainer approval for config-locked guardrail changes.",
            ),
            ("brief", "CLI view selector; MCP/NAPI use kind = brief."),
            ("critical-entry", "CLI-only brief startup-closure input."),
            (
                "decisions",
                "CLI view selector; MCP uses audit:decision-surface.",
            ),
            ("fail-on-weakening", "CLI-only guardrail-weakening gate."),
            ("mark-viewed", "CLI-only walkthrough state mutation."),
            ("max-decisions", "CLI and MCP only (2 hosts)."),
            ("min-invocations-hot", "CLI and MCP only (2 hosts)."),
            ("mutation-report", "CLI-only saved mutation report join."),
            (
                "no-fail-on-findings",
                "CLI-only negation of --fail-on-findings on audit.",
            ),
            (
                "no-fail-on-baseline-growth",
                "CLI-only negation of --fail-on-baseline-growth on audit.",
            ),
            (
                "no-fail-on-weakening",
                "CLI-only negation of --fail-on-weakening.",
            ),
            ("production-dead-code", "CLI and MCP only (2 hosts)."),
            ("production-duplication", "CLI and MCP only (2 hosts)."),
            ("production-health", "CLI and MCP only (2 hosts)."),
            ("show-cleared", "CLI-only walkthrough view option."),
            ("show-deprioritized", "CLI-only brief view option."),
            ("staged", "CLI-only staged index audit mode."),
            ("walkthrough", "CLI-only staged review walkthrough."),
            ("walkthrough-file", "CLI-only walkthrough judgment input."),
            ("walkthrough-guide", "CLI-only walkthrough guide emitter."),
        ],
    ),
    (
        "security",
        &[
            ("min-invocations-hot", "CLI-only on security."),
            (
                "runtime-coverage",
                "CLI-only on security (MCP security omits it).",
            ),
        ],
    ),
    ("similar-code", &[]),
    (
        "inspect",
        &[
            ("cloud", "CLI and MCP only (2 hosts)."),
            ("file", "Target selector; MCP/NAPI use tagged target."),
            ("repo", "CLI and MCP only (2 hosts)."),
            ("symbol", "Target selector; MCP/NAPI use tagged target."),
        ],
    ),
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionTable {
    schema_version: u32,
    description: String,
    hosts: Vec<String>,
    unsupported_shape: String,
    options: Vec<OptionRow>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionRow {
    id: String,
    #[serde(rename = "type")]
    value_type: OptionType,
    #[serde(default)]
    values: Vec<String>,
    doc: String,
    commands: Vec<String>,
    hosts: Hosts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OptionType {
    Boolean,
    String,
    Integer,
    Number,
    StringList,
    Enum,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hosts {
    cli: HostEntry<CliBinding>,
    mcp: HostEntry<McpBinding>,
    napi: HostEntry<NapiBinding>,
    lsp: HostEntry<LspBinding>,
    vscode: HostEntry<VscodeBinding>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum HostEntry<T> {
    Unsupported(UnsupportedHost),
    Supported(T),
}

impl<T> HostEntry<T> {
    const fn is_supported(&self) -> bool {
        matches!(self, Self::Supported(_))
    }

    fn validate_reason(&self, row_id: &str, host: &str) -> Result<(), String> {
        if let Self::Unsupported(entry) = self
            && entry.unsupported_reason.trim().is_empty()
        {
            return Err(format!(
                "{row_id}: host `{host}` has an empty unsupported_reason"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnsupportedHost {
    unsupported_reason: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CliBinding {
    flag: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    negated_flag: Option<String>,
    env: Option<String>,
    #[serde(default)]
    inverted: bool,
    #[serde(default)]
    omitted_commands: FxHashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct McpBinding {
    param: String,
    #[serde(default)]
    wire_type: Option<OptionType>,
    #[serde(default)]
    omitted_commands: FxHashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NapiBinding {
    field: String,
    #[serde(default)]
    wire_type: Option<OptionType>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LspBinding {
    key: String,
    #[serde(default)]
    inverted: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VscodeBinding {
    setting: String,
    #[serde(default)]
    inverted: bool,
    #[serde(default)]
    wire_type: Option<OptionType>,
}

fn parse_table() -> OptionTable {
    serde_json::from_str(OPTIONS_JSON).expect("contracts/options.json should parse")
}

fn vscode_settings() -> FxHashSet<String> {
    let manifest: Value =
        serde_json::from_str(VSCODE_PACKAGE_JSON).expect("editors/vscode/package.json");
    manifest["contributes"]["configuration"]["properties"]
        .as_object()
        .expect("VS Code configuration properties")
        .keys()
        .cloned()
        .collect()
}

fn resolve_command<'a>(root: &'a Command, name: &str) -> Result<&'a Command, String> {
    match name {
        "combined" => Ok(root),
        "project-info" => root
            .find_subcommand("project")
            .and_then(|cmd| cmd.find_subcommand("info"))
            .ok_or_else(|| "missing CLI subcommand `project info`".to_string()),
        "project-boundaries" => root
            .find_subcommand("project")
            .and_then(|cmd| cmd.find_subcommand("boundaries"))
            .ok_or_else(|| "missing CLI subcommand `project boundaries`".to_string()),
        "project-suppressions" => root
            .find_subcommand("project")
            .and_then(|cmd| cmd.find_subcommand("suppressions"))
            .ok_or_else(|| "missing CLI subcommand `project suppressions`".to_string()),
        other => root
            .find_subcommand(other)
            .ok_or_else(|| format!("missing CLI subcommand `{other}`")),
    }
}

fn global_support_path(command: &str) -> &str {
    match command {
        "combined" => BARE_RUN,
        "project-info" => "project info",
        "project-boundaries" => "project boundaries",
        "project-suppressions" => "project suppressions",
        other => other,
    }
}

fn command_kind_for(command: &str) -> Result<CommandKind, String> {
    match command {
        "combined" => Ok(CommandKind::Combined),
        "dead-code" | "architecture" => Ok(CommandKind::DeadCode),
        "duplication" => Ok(CommandKind::Duplication),
        "health" => Ok(CommandKind::Health),
        "flags" => Ok(CommandKind::Flags),
        "audit" => Ok(CommandKind::Audit),
        "security" => Ok(CommandKind::Security),
        "similar-code" => Ok(CommandKind::SimilarCode),
        "inspect" => Ok(CommandKind::Inspect),
        "fix" => Ok(CommandKind::Fix),
        "project-info" | "project-boundaries" => Ok(CommandKind::List),
        "project-suppressions" => Ok(CommandKind::Suppressions),
        other => Err(format!("no CommandKind mapping for `{other}`")),
    }
}

fn expected_cli_env_var(row_id: &str) -> Option<EnvVar> {
    match row_id {
        "audit_base" => Some(EnvVar::AuditBase),
        "code_config" => Some(EnvVar::CodeConfig),
        "coverage" => Some(EnvVar::Coverage),
        "coverage_root" => Some(EnvVar::CoverageRoot),
        "no_package_baselines" => Some(EnvVar::PackageBaselines),
        "production" => Some(EnvVar::Production),
        "type_aware" => Some(EnvVar::TypeAware),
        "type_aware_projects" => Some(EnvVar::TypeAwareProjects),
        "type_aware_require" => Some(EnvVar::TypeAwareRequire),
        _ => None,
    }
}

fn find_flag<'a>(root: &'a Command, cmd: &'a Command, long_name: &str) -> Option<&'a Arg> {
    cmd.get_arguments()
        .find(|arg| arg.get_long() == Some(long_name))
        .or_else(|| {
            root.get_arguments()
                .find(|arg| arg.is_global_set() && arg.get_long() == Some(long_name))
        })
}

fn is_single_value_arg(arg: &Arg) -> bool {
    matches!(arg.get_action(), ArgAction::Set)
        && arg.get_value_delimiter().is_none()
        && arg
            .get_num_args()
            .is_none_or(|range| range.min_values() == 1 && range.max_values() == 1)
}

fn check_single_value_type(
    row_id: &str,
    command_name: &str,
    flag: &str,
    expected: OptionType,
    arg: &Arg,
) -> Result<(), String> {
    let action = arg.get_action();
    if !is_single_value_arg(arg) {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): expected single-value {expected:?} flag, got action {action:?} num_args {:?}",
            arg.get_num_args()
        ));
    }
    let type_id = arg.get_value_parser().type_id();
    let valid = match expected {
        OptionType::String => {
            type_id == TypeId::of::<String>() || type_id == TypeId::of::<PathBuf>()
        }
        OptionType::Integer => [
            TypeId::of::<u16>(),
            TypeId::of::<u32>(),
            TypeId::of::<u64>(),
            TypeId::of::<usize>(),
            TypeId::of::<i32>(),
            TypeId::of::<i64>(),
        ]
        .iter()
        .any(|id| type_id == *id),
        OptionType::Number => type_id == TypeId::of::<f64>() || type_id == TypeId::of::<f32>(),
        _ => false,
    };
    if !valid {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): unexpected value parser {type_id:?} for {expected:?}"
        ));
    }
    Ok(())
}

fn check_string_list_arg(
    row_id: &str,
    command_name: &str,
    flag: &str,
    arg: &Arg,
) -> Result<(), String> {
    let action = arg.get_action();
    let is_multi = matches!(action, ArgAction::Append) || arg.get_value_delimiter().is_some();
    if !action.takes_values() || !is_multi {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): expected repeatable or delimited list flag, got action {action:?}"
        ));
    }
    let type_id = arg.get_value_parser().type_id();
    let valid_elem = type_id == TypeId::of::<String>()
        || type_id == TypeId::of::<PathBuf>()
        || !arg.get_possible_values().is_empty();
    if !valid_elem {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): expected string, path, or enum list element parser, got {type_id:?}"
        ));
    }
    Ok(())
}

fn check_enum_arg(
    row_id: &str,
    command_name: &str,
    flag: &str,
    enum_values: &[String],
    arg: &Arg,
) -> Result<(), String> {
    if !is_single_value_arg(arg) {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): expected single-value enum flag, got action {:?} num_args {:?}",
            arg.get_action(),
            arg.get_num_args()
        ));
    }
    let actual: Vec<String> = arg
        .get_possible_values()
        .into_iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| value.get_name().to_string())
        .collect();
    if actual != enum_values {
        return Err(format!(
            "{row_id} on `{command_name}` ({flag}): enum values mismatch: table has {enum_values:?}, clap has {actual:?}"
        ));
    }
    Ok(())
}

fn check_arg_type(
    row_id: &str,
    command_name: &str,
    flag: &str,
    expected: OptionType,
    enum_values: &[String],
    arg: &Arg,
) -> Result<(), String> {
    match expected {
        OptionType::Boolean => {
            let action = arg.get_action();
            if !matches!(action, ArgAction::SetTrue | ArgAction::SetFalse) {
                return Err(format!(
                    "{row_id} on `{command_name}` ({flag}): expected SetTrue/SetFalse boolean flag, got action {action:?}"
                ));
            }
            Ok(())
        }
        OptionType::String | OptionType::Integer | OptionType::Number => {
            check_single_value_type(row_id, command_name, flag, expected, arg)
        }
        OptionType::StringList => check_string_list_arg(row_id, command_name, flag, arg),
        OptionType::Enum => check_enum_arg(row_id, command_name, flag, enum_values, arg),
    }
}

fn validate_table_metadata(table: &OptionTable) -> Result<(), String> {
    if table.schema_version != 1 {
        return Err(format!(
            "expected schema_version 1, got {}",
            table.schema_version
        ));
    }
    if table.description.trim().is_empty() {
        return Err("table description must not be empty".to_string());
    }
    if table.unsupported_shape.trim().is_empty() {
        return Err("table unsupported_shape must not be empty".to_string());
    }
    let expected_hosts: Vec<String> = EXPECTED_HOSTS.iter().map(|h| (*h).to_string()).collect();
    if table.hosts != expected_hosts {
        return Err(format!(
            "table hosts mismatch: expected {expected_hosts:?}, got {:?}",
            table.hosts
        ));
    }
    if table.options.is_empty() {
        return Err("table options must not be empty".to_string());
    }
    Ok(())
}

fn validate_row_hosts(row: &OptionRow, valid_vscode: &FxHashSet<String>) -> Result<(), String> {
    row.hosts.cli.validate_reason(&row.id, "cli")?;
    row.hosts.mcp.validate_reason(&row.id, "mcp")?;
    row.hosts.napi.validate_reason(&row.id, "napi")?;
    row.hosts.lsp.validate_reason(&row.id, "lsp")?;
    row.hosts.vscode.validate_reason(&row.id, "vscode")?;

    if let HostEntry::Supported(mcp) = &row.hosts.mcp {
        if mcp.param.trim().is_empty() {
            return Err(format!("{}: mcp.param must not be empty", row.id));
        }
        for (cmd, reason) in &mcp.omitted_commands {
            if !row.commands.contains(cmd) {
                return Err(format!(
                    "{}: mcp.omitted_commands key `{cmd}` is not in row.commands",
                    row.id
                ));
            }
            if reason.trim().is_empty() {
                return Err(format!(
                    "{}: mcp.omitted_commands[`{cmd}`] must not be empty",
                    row.id
                ));
            }
        }
        let _ = mcp.wire_type;
    }
    if let HostEntry::Supported(napi) = &row.hosts.napi {
        if napi.field.trim().is_empty() {
            return Err(format!("{}: napi.field must not be empty", row.id));
        }
        let _ = napi.wire_type;
    }
    if let HostEntry::Supported(lsp) = &row.hosts.lsp {
        if lsp.key.trim().is_empty() {
            return Err(format!("{}: lsp.key must not be empty", row.id));
        }
        let _ = lsp.inverted;
    }
    if let HostEntry::Supported(vscode) = &row.hosts.vscode {
        if !valid_vscode.contains(&vscode.setting) {
            return Err(format!(
                "{}: vscode.setting `{}` does not exist in editors/vscode/package.json",
                row.id, vscode.setting
            ));
        }
        let _ = (vscode.inverted, vscode.wire_type);
    }

    let host_count = [
        row.hosts.cli.is_supported(),
        row.hosts.mcp.is_supported(),
        row.hosts.napi.is_supported(),
        row.hosts.lsp.is_supported(),
        row.hosts.vscode.is_supported(),
    ]
    .into_iter()
    .filter(|supported| *supported)
    .count();
    if host_count < 3 {
        return Err(format!(
            "{}: shared option table requires at least 3 supported hosts, found {host_count}",
            row.id
        ));
    }
    Ok(())
}

fn validate_cli_env(row: &OptionRow, cli: &CliBinding) -> Result<(), String> {
    let expected = expected_cli_env_var(&row.id);
    match (&cli.env, expected) {
        (Some(env_name), Some(expected_var)) => {
            let Some(var) = EnvVar::from_name(env_name) else {
                return Err(format!(
                    "{}: cli.env `{env_name}` is not registered in fallow_config::EnvVar::ALL",
                    row.id
                ));
            };
            if var != expected_var {
                return Err(format!(
                    "{}: cli.env `{env_name}` does not match expected `{}`",
                    row.id,
                    expected_var.name()
                ));
            }
            for command_name in &row.commands {
                if cli.omitted_commands.contains_key(command_name) {
                    continue;
                }
                let kind = command_kind_for(command_name)?;
                if !env_var_applies(var, Surface::Cli, kind) {
                    return Err(format!(
                        "{}: cli.env `{env_name}` does not apply on CLI command `{command_name}` ({kind:?})",
                        row.id
                    ));
                }
            }
        }
        (Some(env_name), None) => {
            return Err(format!(
                "{}: cli.env `{env_name}` is not a CLI environment variable for this option",
                row.id
            ));
        }
        (None, Some(expected_var)) => {
            return Err(format!(
                "{}: missing cli.env `{}`",
                row.id,
                expected_var.name()
            ));
        }
        (None, None) => {}
    }
    Ok(())
}

fn check_global_support(
    row: &OptionRow,
    cli: &CliBinding,
    command_name: &str,
) -> Result<(), String> {
    let Some(support_row) = GLOBAL_OPTION_SUPPORT
        .iter()
        .find(|entry| entry.option == cli.flag)
    else {
        return Ok(());
    };
    let path = global_support_path(command_name);
    match support_row.support_for(path) {
        Support::Supported | Support::SupportedWithFormats { .. } => Ok(()),
        Support::Ignored { reason } => Err(format!(
            "{}: CLI flag `{}` is ignored on `{command_name}` ({reason})",
            row.id, cli.flag
        )),
        Support::Rejected { message } => Err(format!(
            "{}: CLI flag `{}` is rejected on `{command_name}` ({message})",
            row.id, cli.flag
        )),
    }
}

fn check_alias_and_negated(
    row_id: &str,
    cli: &CliBinding,
    target: (&Command, &Command, &str),
    arg: &Arg,
    contracted: &mut ContractedFlags,
) -> Result<(), String> {
    let (root, cmd, command_name) = target;
    if let Some(alias) = &cli.alias {
        let Some(alias_long) = alias.strip_prefix("--") else {
            return Err(format!(
                "{row_id}: cli.alias `{alias}` must start with `--`"
            ));
        };
        if !arg
            .get_all_aliases()
            .is_some_and(|aliases| aliases.contains(&alias_long))
        {
            return Err(format!(
                "{row_id}: CLI flag `{}` on `{command_name}` is missing alias `{alias}`",
                cli.flag
            ));
        }
    }

    if let Some(negated) = &cli.negated_flag {
        let Some(neg_long) = negated.strip_prefix("--") else {
            return Err(format!(
                "{row_id}: cli.negated_flag `{negated}` must start with `--`"
            ));
        };
        let Some(neg_arg) = find_flag(root, cmd, neg_long) else {
            return Err(format!(
                "{row_id}: negated CLI flag `{negated}` is missing on command `{command_name}`"
            ));
        };
        if !matches!(
            neg_arg.get_action(),
            ArgAction::SetTrue | ArgAction::SetFalse
        ) {
            return Err(format!(
                "{row_id}: negated CLI flag `{negated}` on `{command_name}` must be SetTrue/SetFalse"
            ));
        }
        if neg_arg.is_global_set() {
            contracted.global.insert(neg_long.to_string());
        } else {
            contracted
                .subcommand
                .entry(command_name.to_string())
                .or_default()
                .insert(neg_long.to_string());
        }
    }
    Ok(())
}

struct ContractedFlags {
    global: FxHashSet<String>,
    subcommand: FxHashMap<String, FxHashSet<String>>,
}

fn validate_cli_binding(
    row: &OptionRow,
    cli: &CliBinding,
    root: &Command,
    contracted: &mut ContractedFlags,
) -> Result<(), String> {
    let Some(long_name) = cli.flag.strip_prefix("--") else {
        return Err(format!(
            "{}: cli.flag `{}` must start with `--`",
            row.id, cli.flag
        ));
    };
    for cmd in cli.omitted_commands.keys() {
        if !row.commands.contains(cmd) {
            return Err(format!(
                "{}: cli.omitted_commands key `{cmd}` is not in row.commands",
                row.id
            ));
        }
    }
    validate_cli_env(row, cli)?;
    let _ = cli.inverted;

    for command_name in &row.commands {
        let cmd = resolve_command(root, command_name)?;
        if cli.omitted_commands.contains_key(command_name) {
            if find_flag(root, cmd, long_name).is_some() {
                return Err(format!(
                    "{}: cli.omitted_commands lists `{command_name}`, but `{}` exists on it",
                    row.id, cli.flag
                ));
            }
            continue;
        }

        let Some(arg) = find_flag(root, cmd, long_name) else {
            return Err(format!(
                "{}: CLI flag `{}` is missing on command `{command_name}`",
                row.id, cli.flag
            ));
        };
        if arg.is_global_set() {
            contracted.global.insert(long_name.to_string());
            check_global_support(row, cli, command_name)?;
        } else {
            contracted
                .subcommand
                .entry(command_name.clone())
                .or_default()
                .insert(long_name.to_string());
        }

        if arg.get_help().is_none() && arg.get_long_help().is_none() {
            return Err(format!(
                "{}: CLI flag `{}` on `{command_name}` has no help text",
                row.id, cli.flag
            ));
        }

        check_alias_and_negated(&row.id, cli, (root, cmd, command_name), arg, contracted)?;
        check_arg_type(
            &row.id,
            command_name,
            &cli.flag,
            row.value_type,
            &row.values,
            arg,
        )?;
    }
    Ok(())
}

fn validate_global_flag_coverage(
    root: &Command,
    contracted_global_flags: &FxHashSet<String>,
) -> Result<(), String> {
    let non_contract: FxHashMap<&str, &str> = NON_CONTRACT_GLOBAL_FLAGS.iter().copied().collect();
    let mut seen_global = FxHashSet::default();
    for arg in root.get_arguments() {
        if !arg.is_global_set() || arg.is_hide_set() {
            continue;
        }
        let Some(long_name) = arg.get_long() else {
            continue;
        };
        if matches!(long_name, "help" | "version") {
            continue;
        }
        seen_global.insert(long_name.to_string());
        let in_table = contracted_global_flags.contains(long_name);
        let in_non_contract = non_contract.contains_key(long_name);
        if !in_table && !in_non_contract {
            return Err(format!(
                "global CLI flag `--{long_name}` is neither in contracts/options.json nor in NON_CONTRACT_GLOBAL_FLAGS"
            ));
        }
        if in_table && in_non_contract {
            return Err(format!(
                "global CLI flag `--{long_name}` is in both contracts/options.json and NON_CONTRACT_GLOBAL_FLAGS"
            ));
        }
    }

    for (flag, reason) in NON_CONTRACT_GLOBAL_FLAGS {
        if reason.trim().is_empty() {
            return Err(format!(
                "NON_CONTRACT_GLOBAL_FLAGS entry `{flag}` needs a reason"
            ));
        }
        if !seen_global.contains(*flag) {
            return Err(format!(
                "NON_CONTRACT_GLOBAL_FLAGS entry `--{flag}` is stale: no visible global flag has that name"
            ));
        }
    }
    Ok(())
}

fn validate_one_subcommand_flags(
    command_name: &str,
    cmd: &Command,
    contracted: &FxHashSet<String>,
    non_contract_entries: &[(&str, &str)],
) -> Result<(), String> {
    let non_contract: FxHashMap<&str, &str> = non_contract_entries.iter().copied().collect();
    let mut seen = FxHashSet::default();

    for arg in cmd.get_arguments() {
        if arg.is_global_set() || arg.is_hide_set() {
            continue;
        }
        let Some(long_name) = arg.get_long() else {
            continue;
        };
        if matches!(long_name, "help" | "version") {
            continue;
        }
        seen.insert(long_name.to_string());
        let in_table = contracted.contains(long_name);
        let in_non_contract = non_contract.contains_key(long_name);
        if !in_table && !in_non_contract {
            return Err(format!(
                "subcommand CLI flag `{command_name} --{long_name}` is neither in contracts/options.json nor in NON_CONTRACT_SUBCOMMAND_FLAGS"
            ));
        }
        if in_table && in_non_contract {
            return Err(format!(
                "subcommand CLI flag `{command_name} --{long_name}` is in both contracts/options.json and NON_CONTRACT_SUBCOMMAND_FLAGS"
            ));
        }
    }

    for (flag, reason) in non_contract_entries {
        if reason.trim().is_empty() {
            return Err(format!(
                "NON_CONTRACT_SUBCOMMAND_FLAGS entry `{command_name} --{flag}` needs a reason"
            ));
        }
        if !seen.contains(*flag) {
            return Err(format!(
                "NON_CONTRACT_SUBCOMMAND_FLAGS entry `{command_name} --{flag}` is stale"
            ));
        }
    }
    Ok(())
}

fn validate_subcommand_flag_coverage(
    root: &Command,
    contracted_subcommand_flags: &FxHashMap<String, FxHashSet<String>>,
) -> Result<(), String> {
    let empty = FxHashSet::default();
    for &(command_name, non_contract_entries) in NON_CONTRACT_SUBCOMMAND_FLAGS {
        let cmd = resolve_command(root, command_name)?;
        let contracted = contracted_subcommand_flags
            .get(command_name)
            .unwrap_or(&empty);
        validate_one_subcommand_flags(command_name, cmd, contracted, non_contract_entries)?;
    }
    Ok(())
}

fn validate_cli_contract(table: &OptionTable, root: &Command) -> Result<(), String> {
    validate_table_metadata(table)?;
    let valid_vscode = vscode_settings();

    let mut seen_ids = FxHashSet::default();
    let mut prev_id: Option<&str> = None;
    let mut contracted = ContractedFlags {
        global: FxHashSet::default(),
        subcommand: FxHashMap::default(),
    };

    for row in &table.options {
        if row.id.trim().is_empty() {
            return Err("option id must not be empty".to_string());
        }
        if !seen_ids.insert(row.id.as_str()) {
            return Err(format!("duplicate option id `{}`", row.id));
        }
        if let Some(prev) = prev_id
            && row.id.as_str() < prev
        {
            return Err(format!(
                "options must be sorted by id: `{}` appears after `{prev}`",
                row.id
            ));
        }
        prev_id = Some(row.id.as_str());

        if row.doc.trim().is_empty() {
            return Err(format!("{}: doc must not be empty", row.id));
        }
        if row.commands.is_empty() {
            return Err(format!("{}: commands must not be empty", row.id));
        }
        if row.value_type == OptionType::Enum && row.values.is_empty() {
            return Err(format!("{}: enum option must declare values", row.id));
        }
        if row.value_type != OptionType::Enum && !row.values.is_empty() {
            return Err(format!(
                "{}: non-enum option must not declare values",
                row.id
            ));
        }

        validate_row_hosts(row, &valid_vscode)?;

        if let HostEntry::Supported(cli) = &row.hosts.cli {
            validate_cli_binding(row, cli, root, &mut contracted)?;
        }
    }

    validate_global_flag_coverage(root, &contracted.global)?;
    validate_subcommand_flag_coverage(root, &contracted.subcommand)
}

#[test]
fn cli_matches_shared_option_contract_table() {
    let table = parse_table();
    let root = Cli::command();
    if let Err(err) = validate_cli_contract(&table, &root) {
        panic!("CLI option contract drift detected: {err}");
    }
}

#[test]
fn cli_contract_check_rejects_renamed_flag() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "changed_since")
        .expect("changed_since row");
    let HostEntry::Supported(cli) = &mut row.hosts.cli else {
        panic!("changed_since must have a CLI binding");
    };
    cli.flag = "--changed-ref".to_string();

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("renamed CLI flag must fail the contract check");
    assert!(err.contains("--changed-ref"), "unexpected error: {err}");
}

#[test]
fn cli_contract_check_rejects_type_mismatch() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "threads")
        .expect("threads row");
    row.value_type = OptionType::Boolean;

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("type mismatch must fail the contract check");
    assert!(err.contains("threads"), "unexpected error: {err}");
}

#[test]
fn cli_contract_check_rejects_enum_value_drift() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "duplication_mode")
        .expect("duplication_mode row");
    row.values.pop();

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("enum value drift must fail the contract check");
    assert!(err.contains("duplication_mode"), "unexpected error: {err}");
}

#[test]
fn cli_contract_check_rejects_wrong_env_var() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "changed_since")
        .expect("changed_since row");
    let HostEntry::Supported(cli) = &mut row.hosts.cli else {
        panic!("changed_since must have a CLI binding");
    };
    cli.env = Some("FALLOW_CHANGED_SINCE".to_string());

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("MCP-only env var on CLI must fail the contract check");
    assert!(
        err.contains("FALLOW_CHANGED_SINCE"),
        "unexpected error: {err}"
    );
}

#[test]
fn cli_contract_check_rejects_unsupported_global_flag_command() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "fail_on_findings")
        .expect("fail_on_findings row");
    row.commands.push("flags".to_string());

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("CLI-rejected global flag command must fail the contract check");
    assert!(err.contains("flags"), "unexpected error: {err}");
}

#[test]
fn cli_contract_check_rejects_missing_global_flag_row() {
    let mut table = parse_table();
    table.options.retain(|row| row.id != "no_cache");

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("dropping a contracted global flag must fail the reverse check");
    assert!(err.contains("--no-cache"), "unexpected error: {err}");
}

#[test]
fn cli_contract_check_rejects_missing_subcommand_flag_row() {
    let mut table = parse_table();
    table.options.retain(|row| row.id != "duplication_near");

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("dropping a contracted subcommand flag must fail the reverse check");
    assert!(
        err.contains("duplication --near"),
        "unexpected error: {err}"
    );
}

#[test]
fn cli_contract_check_rejects_unknown_vscode_setting() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "changed_since")
        .expect("changed_since row");
    let HostEntry::Supported(vscode) = &mut row.hosts.vscode else {
        panic!("changed_since must have a VS Code binding");
    };
    vscode.setting = "fallow.doesNotExist".to_string();

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("unknown VS Code setting must fail the contract check");
    assert!(
        err.contains("fallow.doesNotExist"),
        "unexpected error: {err}"
    );
}

#[test]
fn cli_contract_check_rejects_fewer_than_three_hosts() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "no_cache")
        .expect("no_cache row");
    row.hosts.napi = HostEntry::Unsupported(UnsupportedHost {
        unsupported_reason: "test omission".to_string(),
    });

    let err = validate_cli_contract(&table, &Cli::command())
        .expect_err("row with fewer than 3 hosts must fail the contract check");
    assert!(
        err.contains("at least 3 supported hosts"),
        "unexpected error: {err}"
    );
}
