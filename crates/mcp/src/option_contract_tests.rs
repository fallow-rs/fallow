//! Drift checks comparing `contracts/options.json` against the real MCP schemas
//! and route validation.

use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::params::{
    AnalyzeParams, ArchitectureParams, AuditParams, CombinedParams, FeatureFlagsParams,
    FindDuplicationParams, FindSimilarCodeParams, FixParams, HealthParams, InspectTargetParams,
    ListBoundariesParams, ListSuppressionsParams, ProjectInfoParams, SecurityCandidatesParams,
};
use crate::routes::{Arguments, ROUTER_INJECTED_GATE_PARAMS, group};
use crate::tools::VALID_DUPLICATION_MODES;

const OPTIONS_JSON: &str = include_str!("../../../contracts/options.json");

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
    cli: Value,
    mcp: HostEntry<McpBinding>,
    napi: Value,
    lsp: Value,
    vscode: Value,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum HostEntry<T> {
    Unsupported(UnsupportedHost),
    Supported(T),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnsupportedHost {
    unsupported_reason: String,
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

struct McpRouteTarget {
    tool: &'static str,
    kind: &'static str,
    raw_schema: Value,
}

fn raw_schema<T: JsonSchema>() -> Value {
    schemars::schema_for!(T).to_value()
}

fn route_targets_for(command: &str) -> Result<Vec<McpRouteTarget>, String> {
    let target = |tool: &'static str, kind: &'static str, raw_schema: Value| McpRouteTarget {
        tool,
        kind,
        raw_schema,
    };
    match command {
        "combined" => Ok(vec![target(
            "analyze",
            "combined",
            raw_schema::<CombinedParams>(),
        )]),
        "dead-code" => Ok(vec![target(
            "analyze",
            "dead-code",
            raw_schema::<AnalyzeParams>(),
        )]),
        "architecture" => Ok(vec![target(
            "analyze",
            "architecture",
            raw_schema::<ArchitectureParams>(),
        )]),
        "duplication" => Ok(vec![target(
            "analyze",
            "duplication",
            raw_schema::<FindDuplicationParams>(),
        )]),
        "health" => Ok(vec![target(
            "analyze",
            "health",
            raw_schema::<HealthParams>(),
        )]),
        "flags" => Ok(vec![target(
            "analyze",
            "flags",
            raw_schema::<FeatureFlagsParams>(),
        )]),
        "audit" => Ok(vec![target("audit", "report", raw_schema::<AuditParams>())]),
        "security" => Ok(vec![target(
            "security",
            "",
            raw_schema::<SecurityCandidatesParams>(),
        )]),
        "similar-code" => Ok(vec![target(
            "similar_code",
            "find",
            raw_schema::<FindSimilarCodeParams>(),
        )]),
        "inspect" => Ok(vec![target(
            "inspect",
            "target",
            raw_schema::<InspectTargetParams>(),
        )]),
        "fix" => Ok(vec![
            target("fix_preview", "", raw_schema::<FixParams>()),
            target("fix_apply", "", raw_schema::<FixParams>()),
        ]),
        "project-info" => Ok(vec![target(
            "project",
            "info",
            raw_schema::<ProjectInfoParams>(),
        )]),
        "project-boundaries" => Ok(vec![target(
            "project",
            "boundaries",
            raw_schema::<ListBoundariesParams>(),
        )]),
        "project-suppressions" => Ok(vec![target(
            "project",
            "suppressions",
            raw_schema::<ListSuppressionsParams>(),
        )]),
        other => Err(format!(
            "unknown command `{other}` in contracts/options.json"
        )),
    }
}

fn resolve_schema_node<'a>(schema: &'a Value, root: &'a Value) -> &'a Value {
    if let Some(ref_path) = schema.get("$ref").and_then(Value::as_str)
        && let Some(def_name) = ref_path.strip_prefix("#/$defs/")
        && let Some(def) = root
            .get("$defs")
            .and_then(Value::as_object)
            .and_then(|defs| defs.get(def_name))
    {
        return def;
    }
    if let Some(branches) = schema.get("anyOf").and_then(Value::as_array) {
        let non_null: Vec<&Value> = branches
            .iter()
            .filter(|branch| branch.get("type").and_then(Value::as_str) != Some("null"))
            .collect();
        if non_null.len() == 1 {
            return resolve_schema_node(non_null[0], root);
        }
    }
    schema
}

/// Returns true only when every non-null JSON Schema type equals `expected`.
fn schema_has_exact_type(schema: &Value, expected: &str) -> bool {
    match schema.get("type") {
        Some(Value::String(ty)) => ty == expected,
        Some(Value::Array(types)) => {
            let non_null: Vec<&str> = types
                .iter()
                .filter_map(Value::as_str)
                .filter(|ty| *ty != "null")
                .collect();
            !non_null.is_empty() && non_null.iter().all(|ty| *ty == expected)
        }
        _ => false,
    }
}

fn schema_enum_values(schema: &Value) -> Option<Vec<String>> {
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        let strings: Vec<String> = values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !strings.is_empty() {
            return Some(strings);
        }
    }
    if let Some(branches) = schema.get("oneOf").and_then(Value::as_array) {
        let strings: Vec<String> = branches
            .iter()
            .filter_map(|branch| branch.get("const").and_then(Value::as_str))
            .map(str::to_owned)
            .collect();
        if !strings.is_empty() {
            return Some(strings);
        }
    }
    None
}

fn check_mcp_property_type(
    row: &OptionRow,
    mcp: &McpBinding,
    route_label: &str,
    prop_schema: &Value,
    root_schema: &Value,
) -> Result<(), String> {
    let row_id = row.id.as_str();
    let param = mcp.param.as_str();
    let expected = mcp.wire_type.unwrap_or(row.value_type);
    let enum_values = row.values.as_slice();
    let resolved = resolve_schema_node(prop_schema, root_schema);
    match expected {
        OptionType::Boolean => {
            if !schema_has_exact_type(resolved, "boolean") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected boolean schema, got {resolved}"
                ));
            }
        }
        OptionType::String => {
            if !schema_has_exact_type(resolved, "string") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected string schema, got {resolved}"
                ));
            }
        }
        OptionType::Integer => {
            if !schema_has_exact_type(resolved, "integer") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected integer schema, got {resolved}"
                ));
            }
        }
        OptionType::Number => {
            if !schema_has_exact_type(resolved, "number") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected number schema, got {resolved}"
                ));
            }
        }
        OptionType::StringList => {
            if !schema_has_exact_type(resolved, "array") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected array schema, got {resolved}"
                ));
            }
            let items = resolved.get("items").ok_or_else(|| {
                format!("{row_id} on `{route_label}` ({param}): array schema missing items")
            })?;
            let resolved_items = resolve_schema_node(items, root_schema);
            if !schema_has_exact_type(resolved_items, "string") {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected string items, got {resolved_items}"
                ));
            }
        }
        OptionType::Enum => {
            let is_string_enum =
                schema_has_exact_type(resolved, "string") || schema_enum_values(resolved).is_some();
            if !is_string_enum {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): expected string/enum schema, got {resolved}"
                ));
            }
            if let Some(actual_values) = schema_enum_values(resolved)
                && actual_values != enum_values
            {
                return Err(format!(
                    "{row_id} on `{route_label}` ({param}): enum values mismatch: table has {enum_values:?}, MCP has {actual_values:?}"
                ));
            }
            if row_id == "duplication_mode" && enum_values != VALID_DUPLICATION_MODES {
                return Err(format!(
                    "{row_id}: enum values mismatch with VALID_DUPLICATION_MODES ({VALID_DUPLICATION_MODES:?})"
                ));
            }
        }
    }
    Ok(())
}

fn check_mcp_doc(
    row_id: &str,
    route_label: &str,
    param: &str,
    variant_schema: &Value,
    raw_schema: &Value,
) -> Result<(), String> {
    if let Some(raw_prop) = raw_schema
        .get("properties")
        .and_then(Value::as_object)
        .and_then(|props| props.get(param))
    {
        let doc = raw_prop
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if doc.is_empty() {
            return Err(format!(
                "{row_id} on `{route_label}` ({param}): schemars property is missing a non-empty description"
            ));
        }
        return Ok(());
    }

    if param == "summary" {
        let doc = variant_schema
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|props| props.get(param))
            .and_then(|prop| prop.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if doc.is_empty() {
            return Err(format!(
                "{row_id} on `{route_label}` ({param}): router-injected summary property is missing a description"
            ));
        }
        return Ok(());
    }

    if let Some(&(_, _, doc)) = ROUTER_INJECTED_GATE_PARAMS
        .iter()
        .find(|&&(name, _, _)| name == param)
    {
        if doc.trim().is_empty() {
            return Err(format!(
                "{row_id} on `{route_label}` ({param}): router-injected gate param has an empty description"
            ));
        }
        return Ok(());
    }

    Err(format!(
        "{row_id} on `{route_label}` ({param}): missing from raw schemars struct schema"
    ))
}

fn sample_value_for(row: &OptionRow, mcp: &McpBinding) -> Value {
    match mcp.wire_type.unwrap_or(row.value_type) {
        OptionType::Boolean => {
            if mcp.param == "findings_gate" {
                json!(false)
            } else {
                json!(true)
            }
        }
        OptionType::String => json!("sample"),
        OptionType::Integer => json!(2),
        OptionType::Number => json!(0.5),
        OptionType::StringList => {
            if matches!(mcp.param.as_str(), "only_analyses" | "skip_analyses") {
                json!(["dead-code"])
            } else {
                json!(["sample"])
            }
        }
        OptionType::Enum => json!(row.values[0]),
    }
}

fn validate_route_accepts_param(
    row: &OptionRow,
    mcp: &McpBinding,
    target: &McpRouteTarget,
    route_label: &str,
) -> Result<(), String> {
    let route_group =
        group(target.tool).ok_or_else(|| format!("missing MCP group `{}`", target.tool))?;
    let mut args = Arguments::new();
    if !target.kind.is_empty() {
        args.insert("kind".to_string(), json!(target.kind));
    }
    if target.tool == "fix_apply" {
        args.insert("plan".to_string(), json!({}));
    }
    if mcp.param == "group" {
        args.insert("group_by".to_string(), json!("directory"));
    }
    args.insert(mcp.param.clone(), sample_value_for(row, mcp));
    route_group.validate(&args).map_err(|err| {
        format!(
            "{}: MCP route `{route_label}` rejected sample `{}`: {err}",
            row.id, mcp.param
        )
    })?;
    Ok(())
}

fn parse_table() -> OptionTable {
    serde_json::from_str(OPTIONS_JSON).expect("contracts/options.json should parse")
}

fn validate_omitted_command(
    row: &OptionRow,
    mcp: &McpBinding,
    command: &str,
    reason: &str,
    targets: &[McpRouteTarget],
) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err(format!(
            "{}: mcp.omitted_commands[`{command}`] needs a non-empty reason",
            row.id
        ));
    }
    for target in targets {
        let route_group =
            group(target.tool).ok_or_else(|| format!("missing MCP group `{}`", target.tool))?;
        let variant_schema = route_group.variant_schema(target.kind).ok_or_else(|| {
            format!(
                "missing MCP variant `{}` on group `{}`",
                target.kind, target.tool
            )
        })?;
        let exists = variant_schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|props| props.contains_key(&mcp.param));
        if exists {
            return Err(format!(
                "{}: mcp.omitted_commands lists `{command}`, but `{}` exists on `{}:{}`",
                row.id, mcp.param, target.tool, target.kind
            ));
        }
    }
    Ok(())
}

fn validate_mcp_row(
    row: &OptionRow,
    mcp: &McpBinding,
    override_raw: Option<(&str, &str, &Value)>,
) -> Result<(), String> {
    for cmd in mcp.omitted_commands.keys() {
        if !row.commands.contains(cmd) {
            return Err(format!(
                "{}: mcp.omitted_commands key `{cmd}` is not in row.commands",
                row.id
            ));
        }
    }

    for command in &row.commands {
        let targets = route_targets_for(command)?;
        if let Some(reason) = mcp.omitted_commands.get(command) {
            validate_omitted_command(row, mcp, command, reason, &targets)?;
            continue;
        }

        for target in &targets {
            let route_label = if target.kind.is_empty() {
                target.tool.to_string()
            } else {
                format!("{}:{}", target.tool, target.kind)
            };
            let route_group =
                group(target.tool).ok_or_else(|| format!("missing MCP group `{}`", target.tool))?;
            let variant_schema = route_group.variant_schema(target.kind).ok_or_else(|| {
                format!(
                    "missing MCP variant `{}` on group `{}`",
                    target.kind, target.tool
                )
            })?;
            let Some(prop_schema) = variant_schema
                .get("properties")
                .and_then(Value::as_object)
                .and_then(|props| props.get(&mcp.param))
            else {
                return Err(format!(
                    "{}: MCP param `{}` is missing on `{route_label}`",
                    row.id, mcp.param
                ));
            };

            check_mcp_property_type(row, mcp, &route_label, prop_schema, variant_schema)?;
            validate_route_accepts_param(row, mcp, target, &route_label)?;

            let raw = match override_raw {
                Some((tool, kind, schema)) if tool == target.tool && kind == target.kind => schema,
                _ => &target.raw_schema,
            };
            check_mcp_doc(&row.id, &route_label, &mcp.param, variant_schema, raw)?;
        }
    }
    Ok(())
}

fn validate_mcp_contract_with_targets(
    table: &OptionTable,
    override_raw: Option<(&str, &str, &Value)>,
) -> Result<(), String> {
    if table.schema_version != 1 {
        return Err(format!(
            "expected schema_version 1, got {}",
            table.schema_version
        ));
    }
    if table.description.trim().is_empty()
        || table.unsupported_shape.trim().is_empty()
        || table.hosts.len() != 5
    {
        return Err("invalid contracts/options.json header".to_string());
    }

    let mut seen_ids = FxHashSet::default();
    for row in &table.options {
        if !seen_ids.insert(row.id.as_str()) {
            return Err(format!("duplicate option id `{}`", row.id));
        }
        if row.doc.trim().is_empty() {
            return Err(format!("{}: doc must not be empty", row.id));
        }
        let _ = (
            &row.hosts.cli,
            &row.hosts.napi,
            &row.hosts.lsp,
            &row.hosts.vscode,
        );
        let HostEntry::Supported(mcp) = &row.hosts.mcp else {
            if let HostEntry::Unsupported(reason) = &row.hosts.mcp
                && reason.unsupported_reason.trim().is_empty()
            {
                return Err(format!(
                    "{}: mcp unsupported_reason must not be empty",
                    row.id
                ));
            }
            continue;
        };

        validate_mcp_row(row, mcp, override_raw)?;
    }

    Ok(())
}

#[test]
fn mcp_matches_shared_option_contract_table() {
    let table = parse_table();
    if let Err(err) = validate_mcp_contract_with_targets(&table, None) {
        panic!("MCP option contract drift detected: {err}");
    }
}

#[test]
fn mcp_contract_check_rejects_renamed_param() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "changed_since")
        .expect("changed_since row");
    let HostEntry::Supported(mcp) = &mut row.hosts.mcp else {
        panic!("changed_since must have an MCP binding");
    };
    mcp.param = "changed_ref".to_string();

    let err = validate_mcp_contract_with_targets(&table, None)
        .expect_err("renamed MCP param must fail the contract check");
    assert!(err.contains("changed_ref"), "unexpected error: {err}");
}

#[test]
fn mcp_contract_check_rejects_type_mismatch() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "threads")
        .expect("threads row");
    row.value_type = OptionType::Boolean;

    let err = validate_mcp_contract_with_targets(&table, None)
        .expect_err("type mismatch must fail the contract check");
    assert!(err.contains("threads"), "unexpected error: {err}");
}

#[test]
fn mcp_contract_check_rejects_extra_non_null_union_type() {
    let schema = json!({ "type": ["string", "integer", "null"] });
    assert!(
        !schema_has_exact_type(&schema, "string"),
        "union with extra non-null type must not match exact string type"
    );
}

#[test]
fn mcp_contract_check_rejects_route_rejected_param() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "fail_on_findings")
        .expect("fail_on_findings row");
    row.commands.push("flags".to_string());

    let err = validate_mcp_contract_with_targets(&table, None)
        .expect_err("route-rejected param on analyze:flags must fail the contract check");
    assert!(err.contains("analyze:flags"), "unexpected error: {err}");
}

#[test]
fn mcp_contract_check_rejects_stale_omitted_command() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "production")
        .expect("production row");
    let HostEntry::Supported(mcp) = &mut row.hosts.mcp else {
        panic!("production must have an MCP binding");
    };
    mcp.omitted_commands
        .insert("health".to_string(), "stale omission".to_string());

    let err = validate_mcp_contract_with_targets(&table, None)
        .expect_err("stale omitted_commands entry must fail the contract check");
    assert!(err.contains("health"), "unexpected error: {err}");
}

#[test]
fn mcp_contract_check_rejects_omitted_command_outside_row_commands() {
    let mut table = parse_table();
    let row = table
        .options
        .iter_mut()
        .find(|row| row.id == "production")
        .expect("production row");
    let HostEntry::Supported(mcp) = &mut row.hosts.mcp else {
        panic!("production must have an MCP binding");
    };
    mcp.omitted_commands
        .insert("security".to_string(), "not in row.commands".to_string());

    let err = validate_mcp_contract_with_targets(&table, None)
        .expect_err("omitted_commands key outside row.commands must fail");
    assert!(
        err.contains("not in row.commands"),
        "unexpected error: {err}"
    );
}

#[test]
fn mcp_contract_check_rejects_missing_schemars_doc() {
    let table = parse_table();
    let mut mutated = raw_schema::<AnalyzeParams>();
    mutated["properties"]["changed_since"]
        .as_object_mut()
        .expect("changed_since schema object")
        .remove("description");

    let err = validate_mcp_contract_with_targets(&table, Some(("analyze", "dead-code", &mutated)))
        .expect_err("missing schemars description must fail the contract check");
    assert!(err.contains("changed_since"), "unexpected error: {err}");
}
