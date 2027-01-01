mod cli_reference;
pub mod deprecations;
mod environment;
mod exit_code_table;
mod finding_labels;
#[cfg(test)]
mod global_flags_tests;
#[cfg(test)]
mod rule_registry_tests;

use std::process::ExitCode;

#[cfg(test)]
use clap::CommandFactory;
use clap::ValueEnum;
use environment::ENVIRONMENT_VARIABLES;
use fallow_output::finding_output_contract_by_code;
use fallow_types::finding_meta::{finding_is_fixable, finding_meta_by_code};
use fallow_types::mcp_manifest::{MCP_RESOURCES, MCP_TOOLS, RUNTIME_COVERAGE_LICENSE_NOTE};
use fallow_types::rules::RULES;
use fallow_types::suppress::Rule;

#[cfg(test)]
use crate::Cli;
use crate::cli_format::Format;
use crate::exit_codes::exit_invalid_input;
use crate::explain::{RuleDef, rule_docs_url};
use fallow_output::explain::{all_rules, bare_rule_id, rule_command};

pub use cli_reference::SchemaArgs;

pub fn run_schema(args: SchemaArgs, json_style: crate::json_style::JsonStyle) -> ExitCode {
    use cli_reference::SchemaTarget;
    let rendered = match args.target {
        Some(SchemaTarget::Config) => return crate::init::run_config_schema(json_style),
        Some(SchemaTarget::Plugin) => return crate::init::run_plugin_schema(json_style),
        Some(SchemaTarget::RulePack) => return crate::init::run_rule_pack_schema(json_style),
        Some(SchemaTarget::Rules) => json_style.serialize_document(&rule_registry()),
        None if args.cli_reference => json_style.serialize_report(
            cli_reference::build_cli_reference(&crate::ext_dispatch::reference_command()),
        ),
        None => {
            json_style.serialize_report(build_cli_schema(&crate::ext_dispatch::reference_command()))
        }
    };
    match rendered {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            errln!("Error: failed to serialize schema: {e}");
            exit_invalid_input()
        }
    }
}

fn subcommand_flags(sub: &clap::Command) -> serde_json::Value {
    let flags: serde_json::Map<_, _> = sub
        .get_subcommands()
        .map(|child| {
            let options: Vec<_> = child
                .get_arguments()
                .filter(|arg| !arg.is_global_set() && arg.get_id() != "help")
                .map(build_arg_schema)
                .collect();
            (
                child.get_name().to_owned(),
                serde_json::Value::Array(options),
            )
        })
        .collect();
    flags.into()
}

pub fn build_cli_schema(cmd: &clap::Command) -> serde_json::Value {
    let mut global_flags = Vec::new();
    for arg in cmd.get_arguments() {
        if arg.get_id() == "help" || arg.get_id() == "version" {
            continue;
        }
        let mut flag = build_arg_schema(arg);
        flag["command_support"] = arg
            .get_long()
            .and_then(|long| crate::global_option_support::option_support(&format!("--{long}")))
            .map_or(serde_json::Value::Null, |row| row.to_json());
        global_flags.push(flag);
    }

    let mut commands = Vec::new();
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" || sub.is_hide_set() {
            continue;
        }
        let mut flags = Vec::new();
        for arg in sub.get_arguments() {
            if arg.get_id() == "help" || arg.get_id() == "version" {
                continue;
            }
            let mut flag = build_arg_schema(arg);
            if let Some(deprecated) =
                deprecations::deprecation_json(sub.get_name(), flag["name"].as_str())
            {
                flag["deprecated"] = deprecated;
            }
            flags.push(flag);
        }
        let mut command = serde_json::json!({
            "name": sub.get_name(),
            "description": sub.get_about().map(std::string::ToString::to_string),
            "flags": flags,
        });
        let targets: Vec<_> = sub.get_subcommands().map(clap::Command::get_name).collect();
        if !targets.is_empty() {
            command["subcommands"] = serde_json::json!(targets);
        }
        if matches!(sub.get_name(), "project" | "config" | "setup") {
            command["subcommand_flags"] = subcommand_flags(sub);
        }
        if let Some(deprecated) = deprecations::deprecation_json(sub.get_name(), None) {
            command["deprecated"] = deprecated;
        }
        commands.push(command);
    }

    serde_json::json!({
        "name": cmd.get_name(),
        "version": env!("CARGO_PKG_VERSION"),
        "manifest_version": "2",
        "description": cmd.get_about().map(std::string::ToString::to_string),
        "global_flags": global_flags,
        "commands": commands,
        "default_command": null,
        "default_behavior": "Runs dead code, architecture, duplication and health. Use --only-analyses or --skip-analyses to select.",
        "rules": rules_schema(),
        "inventory": RULES.iter().filter(|row|row.inventory).map(|row|row.code).collect::<Vec<_>>(),
        "explain_topics": all_rules().map(bare_rule_id).filter(|id|Rule::from_code(id).is_none()).collect::<Vec<_>>(),
        "rule_groups": fallow_types::rules::RULE_GROUPS.iter().map(|(name,rules)|(*name,rules.iter().map(|r|r.descriptor().code).collect::<Vec<_>>())).collect::<std::collections::BTreeMap<_,_>>(),
        "suppression_comments": {
            "next_line": "// fallow-ignore-next-line [rule-code]",
            "file": "// fallow-ignore-file [rule-code]",
            "note": "Use a rule code or group. Omit the token to suppress all rules. Each unknown token produces a stale-suppression finding with a suggested code. Valid tokens still apply."
        },
        "output_formats": output_formats_schema(),
        "exit_codes": exit_codes_schema(),
        "environment_variables": environment_variables_schema(),
        "severity_levels": ["error", "warn", "off"],
        "field_notes": {
            "inventory": "Topics that describe inventories. An inventory can also appear in rules.",
            "explain_topics": "IDs in rules without a detector descriptor. Check configurable separately for severity support.",
            "id": "Use this code with fallow explain. Check only_rules for selection and suppressible for inline suppression.",
            "configurable": "True when rules.<id> accepts a severity in configuration. An individual rule takes precedence over a group in the same rules object.",
            "default_severity": "The default on the command that reports the rule. Unset security rules default to warn on fallow security except for opt-in rules.",
            "opt_in": "true when the rule defaults to off and reports nothing until enabled. Enabling an opt_in rule blindly is the most common way to flood a repo with findings, so treat true as a deliberate decision.",
            "frameworks": "Non-empty ONLY when the rule's DETECTOR self-gates on that framework (it does nothing unless the framework is declared). An EMPTY array does NOT mean the rule is framework-agnostic: many rules are framework-relevant (see the description) yet fire on any matching syntax, so never disable a rule solely because frameworks is empty.",
        },
        "related_schemas": {
            "note": "This manifest lists RULES, capabilities, presets, and the taste catalog. To author a config FILE you also need its shape, which is a separate schema.",
            "config_schema_command": "fallow schema config",
            "config_schema_note": "Full JSON Schema of the config file: every top-level key (rules, entry, ignorePatterns, ignoreWorkspaces, ignoreFindings, workspaces, boundaries, duplication, health, security, rulePacks, production, cache, ...) and its shape. entry declares entry points; ignorePatterns excludes files from analysis; ignoreWorkspaces excludes matching workspaces from workspace discovery, file discovery, and the module graph; ignoreFindings hides source-owned dead-code findings after analysis while keeping files in the module graph. fallow also auto-honors package.json exports/main/module for library public APIs.",
            "rule_pack_schema_command": "fallow schema rule-pack",
            "rule_pack_schema_note": "JSON Schema for a declarative rule pack referenced from rulePacks.",
            "plugin_schema_command": "fallow schema plugin",
            "plugin_schema_note": "JSON Schema for a user-authored external plugin (fallow-plugin-*.jsonc). Teach fallow about an unsupported framework declaratively: detection, entryPoints, alwaysUsed, usedExports, usedClassMembers, and manifestEntries (derive entry points from per-package manifest files, including typed [*] traversal and exists predicates).",
            "plugin_check_command": "fallow config plugins",
            "plugin_check_note": "Read-only dry-run of your external plugins: reports which activated, which manifests each manifestEntries rule matched, what it seeded (with path-exists), and typed warnings (manifests-matched-none, when-excluded-all, field-path-unresolved, entries-empty, manifest-parse-failed, field-values-limit-exceeded, entry-expansion-limit-exceeded, entry-outside-root, seeded-paths-missing). Run it after authoring a fallow-plugin-*.jsonc to verify it before a full analysis.",
            "config_files": [".fallowrc.json", ".fallowrc.jsonc", "fallow.toml", ".fallow.toml"]
        },
        "boundary_presets": crate::onboarding::boundary_presets_schema(),
        "taste_choices": crate::onboarding::taste_choices_schema(),
        "security_categories": security_categories_schema(),
        "mcp_tools": mcp_tools_schema(),
        "mcp_resources": mcp_resources_schema(),
        "plugins": plugins_schema(),
        "task_matrix": task_matrix_schema(),
    })
}

fn output_formats_schema() -> Vec<String> {
    let mut formats = Vec::new();
    for format in Format::value_variants() {
        let Some(possible_value) = format.to_possible_value() else {
            continue;
        };
        formats.extend(possible_value.get_name_and_aliases().map(str::to_owned));
    }
    formats
}

fn exit_codes_schema() -> serde_json::Value {
    serde_json::Value::Object(
        exit_code_table::EXIT_CODES
            .iter()
            .map(|def| (def.code.to_string(), def.description.into()))
            .collect(),
    )
}

/// Agent-discoverability task-to-command matrix (R2). One row per agent
/// intent; the `command` may contain `<placeholder>` tokens (docs context),
/// unlike the runnable-only `next_steps[]` contract. `note` is always present
/// (null when None) to honor the manifest's no-absent-key convention. Sourced
/// from the single `crate::task_matrix::TASK_MATRIX` slice that also drives the
/// `init --agents` template, the agent-hook managed block, and root `--help`.
fn task_matrix_schema() -> serde_json::Value {
    serde_json::Value::Array(
        crate::task_matrix::TASK_MATRIX
            .iter()
            .map(fallow_types::task_matrix::TaskRow::to_json)
            .collect(),
    )
}

fallow_types::flag_set! {
    /// Flags for [`RuleMeta`].
    struct RuleMetaFlags {
        LSP,
        COUNTS_IN_TOTAL,
        FIXABLE,
        FREEMIUM,
    }
}

/// Per-rule metadata that cannot be derived from the explain rule
/// registry: CLI filter flag, suppression-comment shape, and caveats.
/// Fixability comes from the shared `FIXABLE_FINDING_CODES` list. A rule without
/// an arm in the per-command meta functions below gets safe defaults (no
/// filter flag, not suppressible); add an arm when a new rule has any of those
/// capabilities.
#[derive(Default)]
struct RuleMeta {
    label: Option<&'static str>,
    registry_index: Option<usize>,
    flags: RuleMetaFlags,
    summary_label: Option<&'static str>,
    summary_docs_anchor: Option<&'static str>,
    sarif_rule_ids: Option<Vec<String>>,
    codeclimate_check_names: Option<Vec<String>>,
    /// `(suppression token, file_level)` when comment-suppressible. The
    /// token MUST round-trip through `Rule::parse`; a test below
    /// enforces it so agents never copy a no-op suppression comment.
    suppress: Option<(&'static str, bool)>,
    note: Option<&'static str>,
}

impl RuleMeta {
    fn from_shared(bare_id: &str) -> Self {
        let mut meta = Self {
            flags: RuleMetaFlags::empty()
                .with_value(RuleMetaFlags::FIXABLE, finding_is_fixable(bare_id)),
            ..Self::default()
        };
        if let Some(shared) = finding_meta_by_code(bare_id) {
            meta.label = Some(shared.label);
            meta.registry_index = Some(shared.rule as usize);
            meta.flags = meta
                .flags
                .with_value(RuleMetaFlags::LSP, shared.hosts.lsp.binding().is_some());
            if let Some(token) = shared.suppress_token() {
                meta.suppress = Some((token, shared.suppress_file_level()));
            }
        }
        if let Some(contract) = finding_output_contract_by_code(bare_id) {
            meta.summary_label = Some(contract.summary_label);
            meta.summary_docs_anchor = Some(contract.summary_docs_anchor);
            meta.sarif_rule_ids = Some(contract.sarif_rule_ids);
            if !contract.codeclimate_check_names.is_empty() {
                meta.codeclimate_check_names = Some(contract.codeclimate_check_names);
            }
            meta.flags = meta
                .flags
                .with_value(RuleMetaFlags::COUNTS_IN_TOTAL, contract.counts_in_total);
        }
        meta
    }
}

/// The machine-readable catalogue of security rules.
/// `exclude`: every valid category id, its title, CWE (when it maps to one),
/// and whether it is include-required (runs only when explicitly named). This
/// is the id list the config file's `security` key needs and the config-schema
/// itself does not carry (it only describes the mechanism).
fn security_categories_schema() -> serde_json::Value {
    let categories: Vec<serde_json::Value> = fallow_security::security_categories()
        .into_iter()
        .map(|category| {
            serde_json::json!({
                "id": category.id,
                "title": category.title,
                "cwe": category.cwe,
                "include_required": category.include_required,
                "default_without_source": fallow_security::DEFAULT_SECURITY_CATEGORIES.contains(&category.id.as_str()),
            })
        })
        .collect();
    serde_json::json!({
        "note": "Set levels in rules. By default, client-server-leak requires a sensitive name. List codes or groups in security.candidates to include matches without source evidence.",
        "categories": categories,
    })
}

fn rules_schema() -> Vec<serde_json::Value> {
    let defaults = fallow_output::explain::default_rule_severities();
    all_rules()
        .map(|rule| rule_row(rule, rule_command(rule), &defaults))
        .collect()
}

/// The npm registry lists indexed rules first, then diagnostics by code.
fn rule_registry() -> serde_json::Value {
    let mut rows = rules_schema();
    rows.sort_unstable_by(|a, b| {
        let index = |row: &serde_json::Value| row["registry_index"].as_u64().unwrap_or(u64::MAX);
        index(a)
            .cmp(&index(b))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    serde_json::json!({
        "schema_version": 2,
        "source": "fallow schema rules",
        "rules": rows,
    })
}

/// The frameworks whose DETECTOR self-gates on the framework being declared, so
/// the rule genuinely does nothing unless the project uses that framework.
///
/// Only a rule whose detector short-circuits on a framework dependency belongs
/// here. "Commonly relevant to framework X" is the OPPOSITE semantics and must
/// NOT be encoded: labeling a framework-agnostic rule (e.g. `unused-server-action`,
/// which fires on any `use server` export) as framework-specific would tell an
/// agent to disable a real safeguard. When in doubt, return the empty slice.
/// Verified against the detectors: `route_collision` / `dynamic_segment_name_conflict`
/// / `invalid_client_export` gate on `declared_deps.contains("next")`;
/// `misplaced_directive` / `mixed_client_server_barrel` gate on the broader
/// framework-agnostic RSC-directive predicate, so they stay empty.
fn frameworks_for_kind(kind: Rule) -> &'static [&'static str] {
    match kind {
        Rule::RouteCollision | Rule::DynamicSegmentNameConflict | Rule::InvalidClientExport => {
            &["next"]
        }
        _ => &[],
    }
}

fn rule_row(
    rule: &RuleDef,
    command: &str,
    default_severities: &serde_json::Value,
) -> serde_json::Value {
    let bare_id = bare_rule_id(rule);
    let meta = rule_meta(rule, command);
    let shared = meta.registry_index.and_then(|i| RULES.get(i));
    let kind = shared.map(|m| m.rule);
    let surface = shared.and_then(|row| row.surface());
    let default_severity = default_severities
        .get(bare_id)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let opt_in = default_severity.as_deref().map(|sev| sev == "off");
    let frameworks = kind.map_or(&[][..], frameworks_for_kind);
    let suppress_comment = meta
        .suppress
        .map(|(token, file_level)| suppress_comment(bare_id, token, file_level));
    serde_json::json!({
        "id": bare_id,
        "rule_id": rule.id,
        "command": command,
        "category": rule.category,
        "description": rule.short,
        "label": meta.label,
        "registry_index": meta.registry_index,
        "lsp": meta.flags.contains(RuleMetaFlags::LSP),
        "only_rules": surface.map(|_| bare_id),
        "summary_label": meta.summary_label,
        "summary_docs_anchor": meta.summary_docs_anchor,
        "sarif_rule_ids": meta.sarif_rule_ids,
        "codeclimate_check_names": meta.codeclimate_check_names,
        "counts_in_total": meta.flags.contains(RuleMetaFlags::COUNTS_IN_TOTAL),
        "fixable": meta.flags.contains(RuleMetaFlags::FIXABLE),
        "suppressible": meta.suppress.is_some(),
        "suppress_comment": suppress_comment,
        "configurable": default_severity.is_some(),
        "default_severity": default_severity,
        // True when the rule defaults to off and detects nothing until enabled.
        // The single most load-bearing signal for avoiding a findings flood.
        "opt_in": opt_in,
        // Frameworks whose detector self-gates on the framework (empty for the
        // framework-agnostic majority). "detector self-gates on X", NOT
        // "commonly relevant to X"; see frameworks_for_kind.
        "frameworks": frameworks,
        "note": meta.note,
        "license": if meta.flags.contains(RuleMetaFlags::FREEMIUM) { "freemium" } else { "free" },
        "license_note": meta.flags.contains(RuleMetaFlags::FREEMIUM).then_some(RUNTIME_COVERAGE_LICENSE_NOTE),
        "docs_url": rule_docs_url(rule),
    })
}

/// The text before and after the directive of a suppression comment. Unused
/// catalog entries live in `pnpm-workspace.yaml`, where a comment starts with
/// `#`, a dropped column in a SQL migration, and a slot outlet in markup.
fn suppress_comment_delimiters(bare_id: &str) -> (&'static str, &'static str) {
    match bare_id {
        "unused-catalog-entry" => ("# ", ""),
        "dropped-mapped-column" => ("-- ", ""),
        "absent-component-slot" => ("<!-- ", " -->"),
        _ => ("// ", ""),
    }
}

/// The paste-ready suppression comment of a rule.
fn suppress_comment(bare_id: &str, token: &str, file_level: bool) -> String {
    let (open, close) = suppress_comment_delimiters(bare_id);
    let directive = if file_level {
        "fallow-ignore-file"
    } else {
        "fallow-ignore-next-line"
    };
    format!("{open}{directive} {token}{close}")
}

fn rule_meta(rule: &RuleDef, command: &str) -> RuleMeta {
    let bare_id = bare_rule_id(rule);
    let mut meta = RuleMeta::from_shared(bare_id);
    match command {
        "dead-code" | "architecture" => apply_dead_code_finding_meta(bare_id, &mut meta),
        "health" => apply_health_finding_meta(bare_id, &mut meta),
        "security" => apply_security_finding_meta(bare_id, &mut meta),
        _ => apply_standalone_finding_meta(bare_id, &mut meta),
    }
    if bare_id != "introduced-clone-group" && meta.sarif_rule_ids.is_none() {
        meta.sarif_rule_ids = Some(vec![rule.id.to_owned()]);
        meta.codeclimate_check_names = Some(vec![rule.id.to_owned()]);
    }
    meta
}

fn apply_dead_code_finding_meta(bare_id: &str, m: &mut RuleMeta) {
    apply_source_finding_meta(bare_id, m);
    apply_dependency_finding_meta(bare_id, m);
    apply_architecture_finding_meta(bare_id, m);
}

fn apply_source_finding_meta(bare_id: &str, m: &mut RuleMeta) -> bool {
    match bare_id {
        "absent-component-prop" => {
            m.note = Some(
                "Opt-in manual review candidate; defaults to off. Inspect caller evidence and defaults before changing the component. No automatic fix.",
            );
        }
        "private-type-leak" => {
            m.note = Some("Opt-in API hygiene check; the rule defaults to off");
        }
        "unused-class-member" => {
            m.note = Some(
                "The default is error when type-aware analysis confirms no static references with complete reachability evidence.",
            );
        }
        "namespace-escape" => {
            m.note = Some("Opt-in coverage check of unused exports; the rule defaults to off");
        }
        "test-only-export" => {
            m.note = Some(
                "Opt-in check for default-scope runs; the rule defaults to off. No automatic fix, because a removal breaks the test-side importers.",
            );
        }
        "test-only-file" => {
            m.note = Some(
                "Opt-in check for default-scope runs; the rule defaults to off. Production mode reports such files as unused-file.",
            );
        }
        "unconsumed-workspace-export" => {
            m.note = Some(
                "Opt-in monorepo hygiene check for private workspace package.json#exports; the rule defaults to off.",
            );
        }
        "unused-package-import" => {
            m.note = Some(
                "Opt-in check for unused package.json#imports keys; the rule defaults to off. Production mode skips this rule.",
            );
        }
        "missing-package-target" => {
            m.note = Some(
                "Opt-in check for missing local target files in package.json#imports and package.json#exports; the rule defaults to off.",
            );
        }
        "low-signal-test" => {
            m.note = Some(
                "Without a severity in the config or an explicit selection, only `empty-test-body`, `discarded-test-result` and `duplicate-table-case` run. Production mode skips test files.",
            );
        }
        "missing-unique-constraint" => {
            m.note = Some(
                "Applies to projects with a Prisma schema or Drizzle tables. Skips test files and seed files.",
            );
        }
        "unused-export"
        | "unused-enum-member"
        | "unused-file"
        | "unused-type"
        | "unresolved-import"
        | "missing-suppression-reason"
        | "deprecated-export-in-use"
        | "unused-namespace-member"
        | "unused-protected-class-member"
        | "unused-frozen-object-member"
        | "unused-store-member"
        | "unprovided-inject"
        | "unrendered-component"
        | "unused-component-prop"
        | "unused-component-emit"
        | "unused-component-input"
        | "unused-component-output"
        | "unused-svelte-event"
        | "unused-effect-layer"
        | "unused-tagged-error"
        | "unproduced-catch-tag"
        | "unused-server-action"
        | "unused-load-data-key" => {}
        "duplicate-export" => {
            m.note = Some(
                "fallow fix can add an ignoreExports rule to the fallow config instead of editing source",
            );
        }
        "stale-suppression" => {
            m.note = Some("Fix by removing the stale suppression marker itself");
        }
        _ => return apply_opt_in_review_finding_meta(bare_id, m),
    }
    true
}

fn apply_opt_in_review_finding_meta(bare_id: &str, m: &mut RuleMeta) -> bool {
    match bare_id {
        "unused-return-key" => {
            m.note = Some(
                "Off by default. Check the value for side effects before you remove the key. No automatic fix.",
            );
        }
        "unused-argument-key" => {
            m.note = Some(
                "Off by default. Check each value for side effects before you remove the key. No automatic fix.",
            );
        }
        "constant-parameter" => {
            m.note = Some(
                "Opt-in manual review candidate; defaults to off. Inspect the calls and the intent of the parameter before changing the function. No automatic fix.",
            );
        }
        "absent-component-slot" => {
            m.note = Some(
                "Off by default. Manual review: keep the fallback content when you remove a slot. No automatic fix.",
            );
        }
        "absent-component-listener" => {
            m.note = Some(
                "Off by default. Manual review: first check whether a caller must handle the event. No automatic fix.",
            );
        }
        "prop-drilling" => {
            m.note = Some(
                "Opt-in: error gates CI; warn remains advisory even with --fail-on-findings. Defaults to off. Source-hop overrides decide severity.",
            );
        }
        "thin-wrapper" => {
            m.note =
                Some("Opt-in: set rules.thin-wrapper to warn or error to enable. Defaults to off.");
        }
        "duplicate-prop-shape" => {
            m.note = Some(
                "Opt-in: set rules.duplicate-prop-shape to warn or error to enable. Defaults to off.",
            );
        }
        _ => return false,
    }
    true
}

fn apply_dependency_finding_meta(bare_id: &str, m: &mut RuleMeta) -> bool {
    match bare_id {
        "unused-dependency" | "unused-dev-dependency" | "unused-optional-dependency" => {
            m.note = Some(
                "--only-rules unused-deps selects unused packages. Use --only-rules unused-deps,misplaced-deps for the v3 selection.",
            );
        }
        "type-only-dependency" => {
            m.note =
                Some("--only-rules misplaced-deps reports this kind only in --production mode");
        }
        "test-only-dependency" => {
            m.note = Some("--only-rules misplaced-deps excludes this kind in --production mode");
        }
        "unlisted-dependency" => {}
        "unlisted-binary" => {
            m.note = Some(
                "Needs installed dependencies; a project without a root node_modules reports none",
            );
        }
        _ => return false,
    }
    true
}

fn apply_architecture_finding_meta(bare_id: &str, m: &mut RuleMeta) -> bool {
    match bare_id {
        "package-cycle" => {
            m.note = Some("Requires a workspace with two or more packages.");
        }
        "boundary-violation" => {
            m.note = Some("Requires configured boundary zones (boundaries config).");
        }
        "boundary-coverage" => {
            m.note = Some("Requires boundaries.coverage.requireAllFiles.");
        }
        "boundary-call-violation" => {
            m.note = Some("Requires boundaries.calls.forbidden patterns.");
        }
        "policy-violation" => {
            m.note = Some("Requires a configured rule pack (rulePacks config).");
        }
        "invalid-client-export" => {
            m.note = Some("Requires the project to declare next");
        }
        "mixed-client-server-barrel" | "misplaced-directive" => {
            m.note = Some(
                "Requires the project to declare a React Server Components bundler, such as next, waku or @vitejs/plugin-rsc",
            );
        }
        "write-outside-transaction" => {
            m.note = Some(
                "Checks Prisma and Drizzle transaction callbacks. Test files are skipped. Set the rule to off when the project carries the transaction through AsyncLocalStorage.",
            );
        }
        _ => return false,
    }
    true
}

fn apply_health_finding_meta(bare_id: &str, m: &mut RuleMeta) {
    match bare_id {
        "runtime-safe-to-delete"
        | "runtime-review-required"
        | "runtime-low-traffic"
        | "runtime-coverage-unavailable"
        | "runtime-coverage" => {
            m.flags = m.flags.with(RuleMetaFlags::FREEMIUM);
            m.note =
                Some("Requires --runtime-coverage input (V8 directory, V8 JSON, or Istanbul map)");
        }
        "coverage-intelligence-risky-change"
        | "coverage-intelligence-delete"
        | "coverage-intelligence-review"
        | "coverage-intelligence-refactor" => {
            m.flags = m.flags.with(RuleMetaFlags::FREEMIUM);
            m.note = Some("Produced by fallow coverage analyze");
        }
        _ => {}
    }
}

fn apply_standalone_finding_meta(bare_id: &str, m: &mut RuleMeta) {
    match bare_id {
        "code-duplication" => {
            m.suppress = Some(("code-duplication", false));
            m.note = Some("Reported by fallow duplication (and bare fallow / fallow audit)");
        }
        "introduced-clone-group" => {
            m.note = Some(
                "Sets the audit verdict for code-duplication groups. No separate finding uses this ID.",
            );
        }
        "feature-flag" => {
            m.suppress = Some(("feature-flag", false));
            m.note = Some("Reported by fallow flags");
        }
        _ => {}
    }
}

fn apply_security_finding_meta(bare_id: &str, m: &mut RuleMeta) {
    if Rule::from_code(bare_id).is_some_and(Rule::requires_explicit_enable) {
        m.note = Some(
            "Enable this code explicitly in rules. A group or security.candidates alone does not enable it.",
        );
    }
}

fn mcp_tools_schema() -> serde_json::Value {
    let tools: Vec<serde_json::Value> = MCP_TOOLS
        .iter()
        .map(fallow_types::mcp_manifest::McpToolInfo::to_json)
        .collect();
    serde_json::json!({
        "server": "fallow-mcp",
        "note": fallow_types::mcp_manifest::MCP_TOOLS_KEY_PARAMS_NOTE,
        "tools": tools,
    })
}

/// MCP resource catalogue (`resources/list` plus `resources/templates/list`),
/// projected from the shared `fallow_types::mcp_manifest::MCP_RESOURCES`
/// manifest so the capability manifest, the generated skill reference, and the
/// live server agree on URIs, names, and MIME types.
fn mcp_resources_schema() -> serde_json::Value {
    let resources: Vec<serde_json::Value> = MCP_RESOURCES
        .iter()
        .map(fallow_types::mcp_manifest::McpResourceInfo::to_json)
        .collect();
    serde_json::json!({
        "server": "fallow-mcp",
        "note": "Read-only reference material served in-process by fallow-mcp; every JSON payload carries fallow_version. Rows with template: true are RFC 6570 URI templates listed under resources/templates/list; the catalogue is static, so the server declares neither subscribe nor listChanged",
        "resources": resources,
    })
}

fn plugins_schema() -> serde_json::Value {
    let names = fallow_engine::plugins::registry::builtin_plugin_names();
    serde_json::json!({
        "count": names.len(),
        "note": "Built-in framework plugins, auto-activated when their enabler dependency is present; run fallow project info --plugins for the set active in a specific project",
        "names": names,
    })
}

fn environment_variables_schema() -> serde_json::Value {
    let map: serde_json::Map<String, serde_json::Value> = ENVIRONMENT_VARIABLES
        .iter()
        .map(|variable| {
            (
                variable.name.to_string(),
                serde_json::Value::from(variable.description),
            )
        })
        .collect();
    serde_json::Value::Object(map)
}

fn build_arg_schema(arg: &clap::Arg) -> serde_json::Value {
    let name = arg
        .get_long()
        .map_or_else(|| arg.get_id().to_string(), |l| format!("--{l}"));

    let arg_type = match arg.get_action() {
        clap::ArgAction::SetTrue | clap::ArgAction::SetFalse => "bool",
        clap::ArgAction::Count => "count",
        _ => "string",
    };

    let possible: Vec<String> = arg
        .get_possible_values()
        .iter()
        .filter(|value| !value.is_hide_set())
        .map(|v| v.get_name().to_string())
        .collect();

    let mut schema = serde_json::json!({
        "name": name,
        "type": arg_type,
        "required": arg.is_required_set(),
        "description": arg.get_help().map(std::string::ToString::to_string),
    });

    if let Some(long_help) = arg.get_long_help() {
        schema["long_description"] = serde_json::json!(long_help.to_string());
    }

    if let Some(short) = arg.get_short() {
        schema["short"] = serde_json::json!(format!("-{short}"));
    }

    if let Some(default) = arg.get_default_values().first() {
        schema["default"] = serde_json::json!(default.to_str());
    }

    if !possible.is_empty() {
        schema["possible_values"] = serde_json::json!(possible);
    }

    schema
}

#[cfg(test)]
mod tests {
    use fallow_types::results::TOTAL_FINDING_RESULT_KEYS;
    use fallow_types::suppress::{KNOWN_FINDING_KIND_NAMES, Rule};
    use rustc_hash::FxHashSet;

    use super::*;

    fn schema() -> serde_json::Value {
        let cmd = Cli::command();
        build_cli_schema(&cmd)
    }

    #[test]
    fn related_schemas_points_at_plugin_authoring() {
        let schema = schema();
        let related = &schema["related_schemas"];
        assert_eq!(related["plugin_schema_command"], "fallow schema plugin");
        assert_eq!(related["plugin_check_command"], "fallow config plugins");
        assert!(
            related["plugin_schema_note"].is_string() && related["plugin_check_note"].is_string(),
            "plugin schema/check pointers must carry an agent-facing note"
        );
    }

    #[test]
    fn schema_includes_environment_variables() {
        let schema = schema();
        let env_vars = &schema["environment_variables"];
        assert!(env_vars["FALLOW_FORMAT"].is_string());
        assert!(env_vars["FALLOW_QUIET"].is_string());
        assert!(env_vars["FALLOW_CACHE_DIR"].is_string());
        assert!(env_vars.get("FALLOW_BIN").is_none());
        assert!(env_vars["FALLOW_CACHE_MAX_SIZE"].is_string());
        assert!(env_vars["FALLOW_PACKAGE_BASELINES"].is_string());
        assert!(env_vars["FALLOW_TELEMETRY"].is_string());
        assert!(env_vars["FALLOW_AUDIT_BASE"].is_string());
        assert!(env_vars["FALLOW_IMPACT_STORE_MAX_AGE_DAYS"].is_string());
        assert!(env_vars["FALLOW_TIMEOUT_SECS"].is_string());
        assert!(env_vars["FALLOW_MCP_WARM_SESSION"].is_string());
        assert!(env_vars["FALLOW_SUGGESTIONS"].is_string());
        assert!(env_vars["FALLOW_CLAUDE_CODE_HINT"].is_string());
        assert!(env_vars["DO_NOT_TRACK"].is_string());
    }

    /// #2359 / #2368: the coverage variables document one precedence and name
    /// every surface that honors it, including both MCP routes. The old
    /// "only when they fall back to the CLI" caveat must not come back.
    #[test]
    fn coverage_environment_variables_name_every_honoring_surface() {
        let schema = schema();
        let env_vars = env_var_map(&schema);
        for (var, config_field, parameter) in [
            (
                "FALLOW_COVERAGE",
                "health.coverage config field",
                "coverage",
            ),
            (
                "FALLOW_COVERAGE_ROOT",
                "health.coverageRoot config field",
                "coverage_root",
            ),
        ] {
            let description = env_vars[var].as_str().unwrap();
            for required in [
                config_field,
                "health, bare fallow, audit, and viz CLI commands",
                "MCP audit and analyze with kind health",
                &format!("explicit {parameter} parameter overrides it"),
            ] {
                assert!(
                    description.contains(required),
                    "{var} description must mention {required:?}: {description}"
                );
            }
            assert!(
                !description.contains("only when they fall back"),
                "{var} must not describe the typed route as config-blind: {description}"
            );
        }
    }

    /// Internal plumbing vars must NOT leak into the agent-facing manifest.
    /// Each excluded var carries the reason it stays internal.
    #[test]
    fn environment_variables_exclude_internal_plumbing() {
        const EXCLUDED: &[(&str, &str)] = &[
            ("FALLOW_TEST_SIGNAL_HELPER", "test harness only"),
            ("FALLOW_STUB_MODE", "test harness only"),
            ("FALLOW_MUTATION_E2E_REQUIRED", "test harness only"),
            (
                "FALLOW_RAYON_STACK_PROBE_CHILD",
                "internal child-process marker",
            ),
            (
                "FALLOW_PROGRAMMATIC_SHARED_DIFF_CHILD",
                "internal child-process marker",
            ),
            (
                "FALLOW_GITLAB_BASE_SHA",
                "set by the bundled GitLab CI template, not user-configured",
            ),
            (
                "FALLOW_GITLAB_START_SHA",
                "set by the bundled GitLab CI template, not user-configured",
            ),
            (
                "FALLOW_GITLAB_HEAD_SHA",
                "set by the bundled GitLab CI template, not user-configured",
            ),
            (
                "FALLOW_COMMENT_ID",
                "set by the bundled Action/CI scripts, not user-configured",
            ),
            (
                "FALLOW_MAX_COMMENTS",
                "set by the bundled Action/CI scripts, not user-configured",
            ),
            (
                "FALLOW_DIFF_FILTER",
                "set by the bundled Action/CI scripts, not user-configured",
            ),
            (
                "FALLOW_TYPE_AWARE_BIN_SOURCE",
                "set by the npm launcher and Node-API loader, not user-configured",
            ),
        ];
        let schema = schema();
        let env_vars = env_var_map(&schema);
        for (var, reason) in EXCLUDED {
            assert!(
                !env_vars.contains_key(*var),
                "{var} is internal plumbing ({reason}) and must not be documented in the manifest"
            );
        }
    }

    fn env_var_map(schema: &serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        schema["environment_variables"].as_object().unwrap().clone()
    }

    #[test]
    fn schema_exit_code_2_mentions_json_errors() {
        let schema = schema();
        let exit_2 = schema["exit_codes"]["2"].as_str().unwrap();
        assert!(exit_2.contains("JSON"));
    }

    #[test]
    fn schema_documents_public_special_exit_codes() {
        let schema = schema();
        let exit_codes = schema["exit_codes"].as_object().unwrap();
        let mut actual = exit_codes.keys().map(String::as_str).collect::<Vec<_>>();
        actual.sort_unstable();
        assert_eq!(
            actual,
            [
                "0", "1", "10", "11", "12", "13", "2", "3", "4", "5", "6", "7", "8"
            ]
        );
    }

    #[test]
    fn schema_has_name_and_version() {
        let schema = schema();
        assert_eq!(schema["name"], "fallow");
        assert!(schema["version"].is_string());
        assert_eq!(schema["manifest_version"], "2");
    }

    #[test]
    fn schema_has_commands_array() {
        let schema = schema();
        let commands = schema["commands"].as_array().unwrap();
        assert!(!commands.is_empty());
        assert!(
            !commands
                .iter()
                .any(|c| c["name"].as_str().unwrap() == "help")
        );
    }

    #[test]
    fn schema_has_global_flags() {
        let schema = schema();
        let flags = schema["global_flags"].as_array().unwrap();
        assert!(!flags.iter().any(|f| f["name"].as_str().unwrap() == "help"));
        assert!(
            !flags
                .iter()
                .any(|f| f["name"].as_str().unwrap() == "version")
        );
    }

    #[test]
    fn schema_has_rules() {
        let schema = schema();
        let rules = schema["rules"].as_array().unwrap();
        assert!(!rules.is_empty());
        for rule in rules {
            assert!(rule["id"].is_string());
            assert!(rule["description"].is_string());
        }
    }

    /// The docs site builds one rule page for each `rules` row, at
    /// `rules/<id>/`. Each docs link of a row must name that page, so each
    /// link resolves to a rule id of this contract.
    #[test]
    fn rule_docs_urls_name_a_rule_page_of_the_contract() {
        let schema = schema();
        let rows = schema["rules"].as_array().unwrap();
        let ids: FxHashSet<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
        for row in rows {
            let id = row["id"].as_str().unwrap();
            let expected = format!("https://fallow.tools/docs/rules/{id}/");
            assert_eq!(row["docs_url"], expected.as_str(), "docs_url of {id}");
            if !row["explanation"].is_null() {
                assert_eq!(
                    row["explanation"]["docs"],
                    expected.as_str(),
                    "explanation.docs of {id}"
                );
            }
            let linked = row["docs_url"]
                .as_str()
                .and_then(|url| url.strip_prefix("https://fallow.tools/docs/rules/"))
                .and_then(|rest| rest.strip_suffix('/'))
                .unwrap();
            assert!(ids.contains(linked), "{id} links to unknown rule {linked}");
        }
    }

    /// Every finding kind has a row, while the suppression-only inventory
    /// kind stays outside finding rows. Complexity can have several rows.
    #[test]
    fn finding_kinds_have_rows_and_inventory_stays_suppression_only() {
        let schema = schema();
        let rows = schema["rules"].as_array().unwrap();

        let mut covered: FxHashSet<Rule> = FxHashSet::default();
        for row in rows {
            if let Some(kind) = Rule::parse(row["id"].as_str().unwrap()) {
                covered.insert(kind);
            }
            if let Some(comment) = row["suppress_comment"].as_str() {
                let token = comment.split_whitespace().nth(2).unwrap();
                if let Some(kind) = Rule::parse(token) {
                    covered.insert(kind);
                }
            }
        }

        assert_eq!(Rule::parse("shared-state"), Some(Rule::SharedState));
        assert!(
            !covered.contains(&Rule::SharedState),
            "shared-state inventory must not appear in finding rows"
        );
        for name in KNOWN_FINDING_KIND_NAMES.iter() {
            let kind = Rule::parse(name).unwrap();
            if kind.descriptor().inventory {
                continue;
            }
            assert!(
                covered.contains(&kind),
                "Rule for token '{name}' has no rules row (neither id nor suppress token)"
            );
        }
    }

    /// The highest-value guard: every emitted suppress_comment must carry a
    /// token `Rule::parse` accepts, otherwise agents copy a silent
    /// no-op suppression.
    #[test]
    fn suppress_comments_round_trip_through_finding_kind_parse() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            let suppressible = row["suppressible"].as_bool().unwrap();
            let comment = &row["suppress_comment"];
            assert_eq!(
                comment.is_string(),
                suppressible,
                "suppress_comment must be a string iff suppressible ({})",
                row["id"]
            );
            if let Some(comment) = comment.as_str() {
                let (open, close) = suppress_comment_delimiters(row["id"].as_str().unwrap());
                let directive = comment
                    .strip_prefix(open)
                    .and_then(|rest| rest.strip_suffix(close))
                    .unwrap_or_else(|| panic!("unexpected suppress_comment shape: {comment}"));
                let token = directive
                    .strip_prefix("fallow-ignore-next-line ")
                    .or_else(|| directive.strip_prefix("fallow-ignore-file "))
                    .unwrap_or_else(|| panic!("unexpected suppress_comment shape: {comment}"));
                assert!(
                    Rule::parse(token).is_some(),
                    "suppress_comment token '{token}' on row {} does not parse; agents would copy a no-op suppression",
                    row["id"]
                );
            }
        }
    }

    /// Whether the row reports in the dead-code envelope: a dead-code row, or
    /// an architecture row, which `fallow architecture` reports with the same
    /// arrays.
    fn in_dead_code_envelope(row: &serde_json::Value) -> bool {
        matches!(row["command"].as_str(), Some("dead-code" | "architecture"))
    }

    #[test]
    fn dead_code_schema_finding_contracts_follow_finding_kind_meta() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            if !in_dead_code_envelope(row) {
                continue;
            }

            let id = row["id"].as_str().unwrap();
            let shared = finding_meta_by_code(id)
                .unwrap_or_else(|| panic!("dead-code row {id} has no RuleDescriptor"));

            assert_eq!(
                row["only_rules"].as_str(),
                shared.surface().map(|_| shared.code)
            );
            let expected_comment = shared
                .suppress_token()
                .map(|token| suppress_comment(id, token, shared.suppress_file_level()));
            assert_eq!(
                row["suppressible"].as_bool().unwrap(),
                expected_comment.is_some(),
                "dead-code row {id} must derive suppressible from RuleDescriptor"
            );
            assert_eq!(
                row["suppress_comment"].as_str(),
                expected_comment.as_deref(),
                "dead-code row {id} must derive suppress_comment from RuleDescriptor"
            );
        }
    }

    #[test]
    fn rule_registry_fields_follow_finding_kind_meta() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            let Some(shared) = finding_meta_by_code(id) else {
                assert!(
                    row["label"].is_null(),
                    "unregistered row {id} must not invent a label"
                );
                assert!(
                    row["registry_index"].is_null(),
                    "unregistered row {id} must not invent a registry index"
                );
                assert_eq!(
                    row["lsp"].as_bool(),
                    Some(false),
                    "unregistered row {id} must not be exposed as an LSP rule"
                );
                continue;
            };

            assert_eq!(
                row["label"].as_str(),
                Some(shared.label),
                "row {id} must derive label from RuleDescriptor"
            );
            assert!(
                row["registry_index"].as_u64().is_some(),
                "row {id} must derive registry_index from RuleDescriptor"
            );
            assert_eq!(
                row["lsp"].as_bool(),
                Some(shared.hosts.lsp.binding().is_some()),
                "row {id} must derive lsp from RuleDescriptor"
            );
        }
    }

    /// The severity of a report row follows its rule or its shared detector.
    #[test]
    fn rule_default_severity_and_opt_in_track_the_gating_rule() {
        let defaults = fallow_output::explain::default_rule_severities();
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            let severity_key = Some(id);
            let expected = severity_key
                .and_then(|key| defaults.get(key))
                .and_then(serde_json::Value::as_str);
            assert_eq!(
                row["default_severity"].as_str(),
                expected,
                "row {id} default_severity must equal the loader default for its gating rule ({severity_key:?})"
            );
            match row["default_severity"].as_str() {
                Some(sev) => {
                    assert!(
                        ["error", "warn", "off"].contains(&sev),
                        "row {id} default_severity {sev} is not a severity level"
                    );
                    assert_eq!(
                        row["opt_in"].as_bool(),
                        Some(sev == "off"),
                        "row {id} opt_in must mean default severity off"
                    );
                }
                None => assert!(
                    row["opt_in"].is_null(),
                    "row {id} with no gating rule must carry null opt_in"
                ),
            }
            assert!(
                row["frameworks"].is_array(),
                "row {id} frameworks must always be an array"
            );
        }
    }

    /// The opt-in command families (security, coverage) now expose opt_in=true
    /// on their gated findings, so an agent scanning the manifest sees they are
    /// off by default like any other opt-in rule.
    #[test]
    fn opt_in_command_findings_expose_opt_in() {
        let schema = schema();
        let opt_in = |id: &str| {
            schema["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == id)
                .and_then(|row| row["opt_in"].as_bool())
        };
        for id in ["secret-to-network", "hardcoded-secret"] {
            assert_eq!(
                opt_in(id),
                Some(true),
                "security finding {id} must read as opt-in (off by default)"
            );
        }
    }

    /// The known opt-in rules (default off) are exactly the rows flagged
    /// `opt_in: true`, so an agent can trust the manifest to avoid enabling a
    /// findings-flooding rule blindly.
    #[test]
    fn opt_in_rows_are_the_off_default_rules() {
        let schema = schema();
        let mut opt_in_ids: Vec<&str> = schema["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["opt_in"].as_bool() == Some(true))
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        opt_in_ids.sort_unstable();
        opt_in_ids.dedup();
        for expected in [
            "private-type-leak",
            "prop-drilling",
            "thin-wrapper",
            "duplicate-prop-shape",
            "untested-file",
            "untested-export",
        ] {
            assert!(
                opt_in_ids.contains(&expected),
                "expected opt-in rule {expected} to be flagged opt_in in the manifest, got {opt_in_ids:?}"
            );
        }
    }

    /// The only rules whose detector self-gates on a framework carry a
    /// non-empty `frameworks`; the framework-agnostic majority stays empty so
    /// an agent never disables a real safeguard.
    #[test]
    fn only_self_gating_rules_carry_frameworks() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            let frameworks: Vec<&str> = row["frameworks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap())
                .collect();
            if frameworks.is_empty() {
                continue;
            }
            assert!(
                matches!(
                    id,
                    "route-collision" | "dynamic-segment-name-conflict" | "invalid-client-export"
                ),
                "row {id} carries frameworks {frameworks:?} but its detector is not known to self-gate"
            );
            assert_eq!(frameworks, ["next"], "row {id} unexpected frameworks");
        }
    }

    /// Catalogue metadata identifies checks that require a per-code opt-in.
    #[test]
    fn schema_has_security_categories_with_include_required_flags() {
        let schema = schema();
        let cats = schema["security_categories"]["categories"]
            .as_array()
            .expect("security_categories.categories is an array");
        assert!(!cats.is_empty(), "security categories must be listed");
        for c in cats {
            assert!(c["id"].as_str().is_some(), "each category has an id");
            assert!(c["include_required"].as_bool().is_some());
        }
        let flagged: Vec<&str> = cats
            .iter()
            .filter(|c| c["include_required"].as_bool() == Some(true))
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert!(flagged.contains(&"hardcoded-secret"));
        assert!(flagged.contains(&"secret-to-network"));
    }

    /// Nullable fields are ALWAYS present (null when not applicable), so
    /// consumers never face absent-vs-null ambiguity.
    #[test]
    fn rule_nullable_fields_are_always_present() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            let obj = row.as_object().unwrap();
            for key in [
                "only_rules",
                "summary_label",
                "summary_docs_anchor",
                "sarif_rule_ids",
                "codeclimate_check_names",
                "suppress_comment",
                "configurable",
                "default_severity",
                "opt_in",
                "frameworks",
                "note",
                "license_note",
                "rule_id",
                "command",
                "category",
                "label",
                "registry_index",
                "lsp",
                "counts_in_total",
                "fixable",
                "suppressible",
                "license",
                "docs_url",
            ] {
                assert!(
                    obj.contains_key(key),
                    "row {} is missing key {key}",
                    row["id"]
                );
            }
        }
    }

    #[test]
    fn dead_code_result_keys_match_total_finding_contract() {
        let schema = schema();
        let rows = schema["rules"].as_array().unwrap();

        let expected: FxHashSet<&str> = TOTAL_FINDING_RESULT_KEYS.iter().copied().collect();
        assert!(expected.contains("duplicate_prop_shapes"));
        assert!(expected.contains("thin_wrappers"));
        let mut counted = FxHashSet::default();
        let mut advisory = FxHashSet::default();

        for row in rows {
            if !in_dead_code_envelope(row) {
                assert!(
                    row.get("result_key").is_none(),
                    "non dead-code row {} must not expose a dead-code result_key",
                    row["id"]
                );
                assert!(
                    row["summary_label"].is_null(),
                    "non dead-code row {} must not expose a dead-code summary_label",
                    row["id"]
                );
                assert!(
                    row["summary_docs_anchor"].is_null(),
                    "non dead-code row {} must not expose a dead-code summary_docs_anchor",
                    row["id"]
                );
                assert_eq!(
                    row["counts_in_total"].as_bool(),
                    Some(false),
                    "non dead-code row {} must not count in total_findings",
                    row["id"]
                );
                continue;
            }

            let counts = row["counts_in_total"].as_bool().unwrap();
            if let Some(result_key) = row["id"]
                .as_str()
                .and_then(finding_output_contract_by_code)
                .map(|contract| contract.result_key)
            {
                assert!(
                    row["summary_label"]
                        .as_str()
                        .is_some_and(|label| !label.is_empty()),
                    "dead-code row {} has result_key {result_key} but no summary_label",
                    row["id"]
                );
                assert!(
                    row["summary_docs_anchor"]
                        .as_str()
                        .is_some_and(|anchor| !anchor.is_empty()),
                    "dead-code row {} has result_key {result_key} but no summary_docs_anchor",
                    row["id"]
                );
                let sarif_rule_ids: FxHashSet<&str> = row["sarif_rule_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_str().unwrap())
                    .collect();
                assert!(
                    sarif_rule_ids.contains(row["rule_id"].as_str().unwrap()),
                    "dead-code row {} must include the rule id in SARIF rule ids",
                    row["id"]
                );

                if counts {
                    counted.insert(result_key);
                } else {
                    advisory.insert(result_key);
                }
            } else {
                assert!(
                    !counts,
                    "dead-code row {} counts in total_findings but has no result_key",
                    row["id"]
                );
            }
        }

        assert_eq!(expected, counted);
        assert!(advisory.is_empty());
    }

    #[test]
    fn standalone_format_ids_match_the_registry() {
        let schema = schema();
        for row in schema["rules"].as_array().unwrap() {
            if in_dead_code_envelope(row) {
                continue;
            }
            if row["id"] == "introduced-clone-group" {
                assert!(row["sarif_rule_ids"].is_null());
                assert!(row["codeclimate_check_names"].is_null());
                continue;
            }
            assert_eq!(row["sarif_rule_ids"], serde_json::json!([row["rule_id"]]));
            let expected = serde_json::json!([row["rule_id"]]);
            assert_eq!(row["codeclimate_check_names"], expected, "{}", row["id"]);
        }
    }

    #[test]
    fn dead_code_codeclimate_contract_is_explicit() {
        let schema = schema();
        let rows = schema["rules"].as_array().unwrap();

        let missing: FxHashSet<&str> = rows
            .iter()
            .filter(|row| in_dead_code_envelope(row))
            .filter(|row| {
                row["id"]
                    .as_str()
                    .and_then(finding_output_contract_by_code)
                    .is_some()
            })
            .filter(|row| row["codeclimate_check_names"].is_null())
            .map(|row| row["id"].as_str().unwrap())
            .collect();

        assert!(missing.is_empty());
        for (code, check_name) in [
            ("duplicate-prop-shape", "fallow/duplicate-prop-shape"),
            ("thin-wrapper", "fallow/thin-wrapper"),
        ] {
            let row = rows
                .iter()
                .find(|row| row["id"].as_str() == Some(code))
                .expect("component-health rule must be present");
            assert_eq!(
                row["codeclimate_check_names"],
                serde_json::json!([check_name])
            );
        }

        for row in rows {
            if in_dead_code_envelope(row) && row["codeclimate_check_names"].as_array().is_some() {
                let codeclimate_check_names: FxHashSet<&str> = row["codeclimate_check_names"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|value| value.as_str().unwrap())
                    .collect();
                assert!(
                    codeclimate_check_names.contains(row["rule_id"].as_str().unwrap()),
                    "dead-code row {} must include the rule id in CodeClimate check names",
                    row["id"]
                );
            }
        }
    }

    #[test]
    fn mcp_tools_block_lists_every_manifest_tool() {
        let schema = schema();
        let block = &schema["mcp_tools"];
        assert_eq!(block["server"], "fallow-mcp");
        let tools = block["tools"].as_array().unwrap();
        assert_eq!(tools.len(), MCP_TOOLS.len());
        for tool in tools {
            let obj = tool.as_object().unwrap();
            for key in [
                "name",
                "kind",
                "description",
                "cli_command",
                "key_params",
                "license",
                "license_note",
                "read_only",
                "modifies_source",
                "code_mode_alias",
            ] {
                assert!(
                    obj.contains_key(key),
                    "mcp tool {} missing key {key}",
                    tool["name"]
                );
            }
            if tool["license"] == "freemium" {
                assert!(
                    tool["license_note"].is_string(),
                    "freemium tool {} must carry a license_note",
                    tool["name"]
                );
            }
        }
        let code_execute = tools
            .iter()
            .find(|t| t["name"] == "code_execute")
            .expect("code_execute in mcp_tools");
        assert_eq!(code_execute["kind"], "composition");
        assert!(code_execute["cli_command"].is_null());
        let analyze = tools
            .iter()
            .find(|t| t["name"] == "analyze")
            .expect("analyze in mcp_tools");
        assert_eq!(
            analyze["cli_commands"]["combined"],
            "fallow --format json --quiet"
        );
        assert_eq!(
            analyze["cli_commands"]["dead-code"],
            "fallow dead-code --format json --quiet"
        );
    }

    /// Only fix_apply edits files. Feedback can send a report.
    #[test]
    fn only_fix_apply_and_feedback_can_write() {
        let schema = schema();
        for row in schema["mcp_tools"]["tools"].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            assert_eq!(row["modifies_source"], name == "fix_apply");
            assert_eq!(row["read_only"], !matches!(name, "fix_apply" | "feedback"));
        }
    }

    /// Agents must be able to read the Code Mode allowlist off the manifest
    /// instead of parsing `code_execute`'s free-text description, so every row
    /// carries its host-API alias (or an explicit null) and the projection
    /// matches the shared manifest exactly.
    #[test]
    fn mcp_tools_block_projects_the_code_mode_allowlist() {
        let schema = schema();
        let tools = schema["mcp_tools"]["tools"].as_array().unwrap();

        for (row, manifest) in tools.iter().zip(MCP_TOOLS) {
            assert_eq!(row["name"], manifest.name);
            assert_eq!(
                row["code_mode_alias"].as_str(),
                manifest.code_mode_alias,
                "code_mode_alias for {} diverges from the shared manifest",
                manifest.name
            );
        }

        for name in [
            "code_execute",
            "fix_preview",
            "fix_apply",
            "similar_code",
            "feedback",
        ] {
            let row = tools
                .iter()
                .find(|row| row["name"] == name)
                .unwrap_or_else(|| panic!("{name} in mcp_tools"));
            assert!(
                row["code_mode_alias"].is_null(),
                "{name} must advertise itself as unreachable from Code Mode"
            );
        }

        let exposed: Vec<&str> = tools
            .iter()
            .filter_map(|row| row["code_mode_alias"].as_str())
            .collect();
        assert!(exposed.contains(&"analyze"));
        assert!(exposed.contains(&"explain"));
    }

    #[test]
    fn mcp_resources_block_lists_every_manifest_resource() {
        let schema = schema();
        let block = &schema["mcp_resources"];
        assert_eq!(block["server"], "fallow-mcp");
        assert!(block["note"].is_string());
        let resources = block["resources"].as_array().unwrap();
        assert_eq!(resources.len(), MCP_RESOURCES.len());
        for (row, manifest) in resources.iter().zip(MCP_RESOURCES) {
            let obj = row.as_object().unwrap();
            for key in ["uri", "name", "description", "mime_type", "template"] {
                assert!(
                    obj.contains_key(key),
                    "mcp resource {} missing key {key}",
                    row["uri"]
                );
            }
            assert_eq!(row["uri"], manifest.uri);
            assert_eq!(row["name"], manifest.name);
            assert_eq!(row["mime_type"], manifest.mime_type);
            assert_eq!(row["template"], manifest.template);
        }
        let template = resources
            .iter()
            .find(|r| r["uri"] == "fallow://explain/{rule}")
            .expect("explain template in mcp_resources");
        assert_eq!(template["template"], true);
    }

    #[test]
    fn plugins_block_reflects_live_registry() {
        let schema = schema();
        let block = &schema["plugins"];
        let names = block["names"].as_array().unwrap();
        let count = usize::try_from(block["count"].as_u64().unwrap()).unwrap();
        assert_eq!(names.len(), count);
        assert_eq!(
            count,
            fallow_engine::plugins::registry::builtin_plugin_names().len()
        );
        assert!(count >= 110, "plugin registry shrank unexpectedly");
    }

    #[test]
    fn schema_output_formats_include_all_formats() {
        let schema = schema();
        let formats = schema["output_formats"].as_array().unwrap();
        for expected in [
            "human",
            "json",
            "sarif",
            "compact",
            "markdown",
            "md",
            "codeclimate",
            "gitlab-codequality",
            "gitlab-code-quality",
            "pr-comment-github",
            "pr-comment-gitlab",
            "review-github",
            "review-gitlab",
            "badge",
            "github-annotations",
            "github-summary",
        ] {
            assert!(
                formats.iter().any(|f| f.as_str().unwrap() == expected),
                "missing format: {expected}"
            );
        }
    }

    #[test]
    fn schema_severity_levels() {
        let schema = schema();
        let levels = schema["severity_levels"].as_array().unwrap();
        for expected in ["error", "warn", "off"] {
            assert!(
                levels.iter().any(|l| l.as_str().unwrap() == expected),
                "missing severity level: {expected}"
            );
        }
    }

    /// Every long flag (`--name`) declared as a global argument on the root.
    fn global_flag_longs() -> FxHashSet<String> {
        Cli::command()
            .get_arguments()
            .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
            .collect()
    }

    #[test]
    fn schema_has_task_matrix() {
        let schema = schema();
        let rows = schema["task_matrix"].as_array().unwrap();
        assert!(!rows.is_empty(), "task_matrix must have at least one row");
        for row in rows {
            let obj = row.as_object().unwrap();
            for key in ["task", "command", "note"] {
                assert!(obj.contains_key(key), "task_matrix row missing key {key}");
            }
            assert!(obj["task"].is_string());
            assert!(obj["command"].is_string());
        }
    }

    /// The highest-value guard: every row with a runnable `probe` must parse
    /// through the live clap command tree, so a row can never name a flag or
    /// subcommand that does not exist.
    #[test]
    fn task_matrix_commands_parse_through_clap() {
        use clap::Parser;
        for row in crate::task_matrix::TASK_MATRIX {
            if row.probe.is_empty() {
                continue;
            }
            let argv = std::iter::once("fallow").chain(row.probe.iter().copied());
            Cli::try_parse_from(argv).unwrap_or_else(|e| {
                panic!(
                    "task matrix probe {:?} for command '{}' does not parse: {e}",
                    row.probe, row.command
                )
            });
        }
    }

    /// Read-only-evidence contract (R1): no matrix command may name a mutating
    /// command (`fix`/`init`/`hooks`/`migrate`/`watch`), mirroring
    /// the `next_steps[]` exclusion in `report/suggestions.rs`.
    #[test]
    fn task_matrix_excludes_mutating_commands() {
        for row in crate::task_matrix::TASK_MATRIX {
            let after_fallow = row.command.strip_prefix("fallow ").unwrap_or(row.command);
            let first_token = after_fallow.split_whitespace().next().unwrap_or("");
            assert!(
                !fallow_types::task_matrix::MUTATING_COMMANDS.contains(&first_token),
                "task matrix command '{}' names mutating token '{first_token}'",
                row.command
            );
        }
    }

    /// The flag-fragment "scope a monorepo" row carries an empty probe, so the
    /// parse test skips it; assert its global flags exist on the live root
    /// command instead so the row can never reference a phantom flag.
    #[test]
    fn task_matrix_workspace_flags_are_global() {
        let longs = global_flag_longs();
        for flag in ["--workspace", "--changed-workspaces"] {
            assert!(
                longs.contains(flag),
                "{flag} is not a global flag on the root command"
            );
        }
    }
}
