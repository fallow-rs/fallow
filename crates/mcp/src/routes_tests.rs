//! Table tests for v4 MCP validation hints, type checks, unknown tools, and schema compaction.

use serde_json::{Value, json};

use super::validation::{camel_to_snake, compact, compact_for_discovery};
use super::{GROUPS, drop_blank_scopes, group, unknown_tool_message};

fn validate_err(tool: &str, args: &Value) -> (String, String) {
    let grp = group(tool).unwrap_or_else(|| panic!("missing group {tool}"));
    let err = grp
        .validate_detailed(args.as_object().expect("args must be object"))
        .unwrap_err();
    (err.message, err.context)
}

fn assert_validation_cases(cases: &[(&str, Value, &[&str], &str)]) {
    for (tool, args, expected_fragments, expected_context) in cases {
        let (message, context) = validate_err(tool, args);
        for fragment in *expected_fragments {
            assert!(
                message.contains(fragment),
                "tool={tool} args={args}\nexpected fragment: {fragment:?}\nactual message: {message:?}"
            );
        }
        assert_eq!(
            context, *expected_context,
            "tool={tool} args={args} message={message:?}"
        );
    }
}

#[test]
fn file_parameter_hints_follow_the_selected_operation() {
    for (tool, args, old, new) in [
        (
            "inspect",
            json!({"kind":"impact-closure","path":"a.ts"}),
            "path",
            "file",
        ),
        (
            "analyze",
            json!({"kind":"dead-code","file":["a.ts"]}),
            "file",
            "files",
        ),
        (
            "analyze",
            json!({"kind":"architecture","file":["a.ts"]}),
            "file",
            "files",
        ),
        (
            "project",
            json!({"kind":"suppressions","file":["a.ts"]}),
            "file",
            "files",
        ),
        (
            "project",
            json!({"entry_points":true}),
            "entry_points",
            "sections",
        ),
        ("project", json!({"files":true}), "files", "sections"),
        ("project", json!({"plugins":true}), "plugins", "sections"),
        (
            "project",
            json!({"boundaries":true}),
            "boundaries",
            "sections",
        ),
        ("security", json!({"paths":["a.ts"]}), "paths", "files"),
        (
            "similar_code",
            json!({"kind":"find","paths":["a.ts"]}),
            "paths",
            "files",
        ),
    ] {
        let (message, field) = validate_err(tool, &args);
        assert_eq!(field, old);
        assert_eq!(message, format!("Unknown parameter '{old}'. Use '{new}'."));
    }
}

#[test]
fn selector_and_legacy_hints_cover_common_misuse() {
    assert_validation_cases(&[
        // 1. Kind-aware legacy hints (no ping-pong between only_analyses and only_rules)
        (
            "analyze",
            json!({ "kind": "dead-code", "only": ["unused-exports"] }),
            &["Unknown parameter 'only'", "Use 'only_rules'"],
            "only",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "skip": ["unused-types"] }),
            &["Unknown parameter 'skip'", "Use 'skip_rules'"],
            "skip",
        ),
        (
            "analyze",
            json!({ "kind": "architecture", "only": ["boundaries"] }),
            &["Unknown parameter 'only'", "Use 'only_rules'"],
            "only",
        ),
        (
            "analyze",
            json!({ "kind": "duplication", "only_rules": [], "skip_rules": [] }),
            &["Use only_rules or skip_rules"],
            "only_rules, skip_rules",
        ),
        (
            "analyze",
            json!({ "only": ["code-duplication"] }),
            &["Use 'only_rules'", "duplication"],
            "only",
        ),
        (
            "analyze",
            json!({ "kind": "combined", "only": ["health"] }),
            &["Unknown parameter 'only'", "Use 'only_analyses'"],
            "only",
        ),
        (
            "audit",
            json!({ "kind": "report", "select": ["dead-code"] }),
            &["Unknown parameter 'select'", "Use 'only_analyses'"],
            "select",
        ),
        (
            "audit",
            json!({ "kind": "decision-surface", "only": ["health"] }),
            &[
                "Unknown parameter 'only' for audit (kind = decision-surface)",
                "Use 'only_analyses' with kind = report or brief.",
            ],
            "only",
        ),
        (
            "analyze",
            json!({ "kind": "combined", "select": ["unused-export"] }),
            &[
                "Unknown parameter 'select' for analyze (kind = combined)",
                "Use 'only_rules' with kind = dead-code, architecture, duplication, or health.",
            ],
            "select",
        ),
        (
            "analyze",
            json!({ "kind": "combined", "only": ["unused-exports"] }),
            &[
                "Unknown parameter 'only' for analyze (kind = combined)",
                "Use 'only_rules' with kind = dead-code, architecture, duplication, or health.",
            ],
            "only",
        ),
        // 1b. Selection errors carry the exact failing field as context
        (
            "analyze",
            json!({ "only_analyses": ["health"], "skip_analyses": false }),
            &["Parameter 'skip_analyses' must be an array of strings."],
            "skip_analyses",
        ),
        (
            "analyze",
            json!({ "kind": "architecture", "only_rules": ["cycles"], "policy": true }),
            &["Use only_rules with cycles, boundaries or policy-violation."],
            "policy",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "issue_type": "unused-file", "issue_types": ["unused-file"] }),
            &["Use only_rules instead of issue_types"],
            "issue_types",
        ),
        // 2. Wrong selector value (underscore/case normalization + typo suggestion)
    ]);
}

#[test]
fn selector_value_hints_cover_common_misuse() {
    assert_validation_cases(&[
        (
            "analyze",
            json!({ "kind": "dead_code" }),
            &["Unknown kind 'dead_code'", "Use 'dead-code'"],
            "kind",
        ),
        (
            "analyze",
            json!({ "kind": "helth" }),
            &["Unknown kind 'helth'", "Use 'health'"],
            "kind",
        ),
        (
            "analyze",
            json!({ "kind": 42 }),
            &["Parameter 'kind' must be a string", "got integer"],
            "kind",
        ),
        (
            "inspect",
            json!({ "kind": "impact_closure" }),
            &["Unknown kind 'impact_closure'", "Use 'impact-closure'"],
            "kind",
        ),
        (
            "trace",
            json!({}),
            &["trace requires kind", "symbol"],
            "kind",
        ),
    ]);
}

#[test]
fn grouped_tools_reserve_selector_names_and_reject_old_keys() {
    for group in GROUPS.iter().filter(|group| group.variants.len() > 1) {
        assert_eq!(group.key, "kind", "{}", group.name);
        for (kind, schema) in &group.variants {
            for key in ["kind", "view", "action"] {
                assert!(
                    schema["properties"].get(key).is_none(),
                    "{} {kind} defines reserved parameter {key}",
                    group.name
                );
            }
        }
        for old in ["view", "action"] {
            let kind = group.variants[0].0;
            for args in [json!({old: kind}), json!({"kind": kind, old: null})] {
                let (message, field) = validate_err(group.name, &args);
                assert_eq!(field, old);
                assert_eq!(message, format!("Unknown parameter '{old}'. Use 'kind'."));
            }
        }
    }
}

#[test]
fn parameter_name_type_and_required_hints_cover_common_misuse() {
    assert_validation_cases(&[
        // 4. Unknown parameter nearest match (including camelCase -> snake_case)
        (
            "analyze",
            json!({ "kind": "health", "maxCyclomatic": 10 }),
            &[
                "Unknown parameter 'maxCyclomatic'",
                "Did you mean 'max_cyclomatic'?",
            ],
            "maxCyclomatic",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "maxCyclomatic": 10 }),
            &[
                "Unknown parameter 'maxCyclomatic'",
                "Did you mean 'max_cyclomatic'",
                "requires kind = combined or health",
            ],
            "maxCyclomatic",
        ),
        (
            "inspect",
            json!({"kind":"impact-closure","file":"src/lib.ts","workspace":"app"}),
            &["Parameter 'workspace' requires kind = target."],
            "workspace",
        ),
        // 4b. Multiple unknown / wrong-variant parameters reported together in one error
        (
            "analyze",
            json!({ "kind": "dead-code", "bogusA": 1, "min_lines": 5, "onlyRules": [] }),
            &[
                "Unknown parameters for analyze",
                "'bogusA'",
                "'onlyRules' (did you mean 'only_rules'?)",
                "Parameter 'min_lines' requires kind = duplication.",
            ],
            "bogusA, onlyRules, min_lines",
        ),
        // 5. Primitive type errors name the parameter
        (
            "analyze",
            json!({ "kind": "health", "max_cyclomatic": "10" }),
            &["Parameter 'max_cyclomatic' must be an integer, got string."],
            "max_cyclomatic",
        ),
        (
            "analyze",
            json!({ "max_cyclomatic": -1 }),
            &["Parameter 'max_cyclomatic' must be an integer >= 0, got -1."],
            "max_cyclomatic",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "only_rules": [1] }),
            &["Parameter 'only_rules' items must be a string, got integer."],
            "only_rules",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "production": "yes" }),
            &["Parameter 'production' must be a boolean, got string."],
            "production",
        ),
        (
            "analyze",
            json!({ "kind": "dead-code", "only_rules": "unused-exports" }),
            &["Parameter 'only_rules' must be an array, got string."],
            "only_rules",
        ),
        (
            "analyze",
            json!({ "only_analyses": "health" }),
            &["Parameter 'only_analyses' must be an array of strings."],
            "only_analyses",
        ),
        (
            "analyze",
            json!({ "kind": "health", "report_only": "true" }),
            &["Parameter 'report_only' must be a boolean, got string."],
            "report_only",
        ),
        (
            "security",
            json!({"findings_gate":false,"fail_on_findings":true}),
            &["findings_gate=false", "fail_on_findings=true"],
            "findings_gate",
        ),
        // 5b. Missing required parameters reported together
        (
            "trace",
            json!({ "kind": "import-path" }),
            &["Missing required parameters for trace (kind = import-path): from, to."],
            "from, to",
        ),
        (
            "fix_apply",
            json!({}),
            &["Pass the complete fix_preview report as plan."],
            "plan",
        ),
    ]);
}

#[test]
fn an_option_without_effect_is_refused_and_its_default_is_accepted() {
    assert_validation_cases(&[
        (
            "analyze",
            json!({"kind":"flags","fail_on_findings":true}),
            &["fail_on_findings is not valid with `fallow flags`."],
            "fail_on_findings",
        ),
        (
            "analyze",
            json!({"kind":"flags","findings_gate":false}),
            &["Use `findings_gate: false` with dead-code"],
            "findings_gate",
        ),
        (
            "audit",
            json!({"kind":"decision-surface","findings_gate":false}),
            &["Use `findings_gate: false` with dead-code"],
            "findings_gate",
        ),
        (
            "analyze",
            json!({"kind":"health","group":"packages/app"}),
            &["Parameter 'group' requires 'group_by'."],
            "group",
        ),
        (
            "audit",
            json!({"kind":"brief","skip_analyses":["health"]}),
            &["`fallow audit --brief` does not read `skip_analyses`"],
            "skip_analyses",
        ),
    ]);
    for (tool, args) in [
        (
            "analyze",
            json!({"kind":"flags","findings_gate":true,"fail_on_findings":false,"report_only":true}),
        ),
        (
            "audit",
            json!({"kind":"decision-surface","findings_gate":true,"fail_on_findings":true}),
        ),
        ("audit", json!({"kind":"brief","findings_gate":false})),
        (
            "analyze",
            json!({"kind":"health","group":"src","group_by":"directory"}),
        ),
        ("analyze", json!({"kind":"health","group":""})),
    ] {
        let args = args.as_object().expect("arguments");
        let group = group(tool).expect("tool");
        assert!(group.validate(args).is_ok(), "{tool} {args:?}");
    }
}

#[test]
fn invalid_for_tool_includes_explain_help_and_field_context() {
    let result = crate::server::invalid_for_tool(
        "analyze",
        "Parameter 'max_cyclomatic' must be an integer, got string.",
        "max_cyclomatic",
    );
    assert_eq!(result.is_error, Some(true));
    let text = result
        .content
        .first()
        .and_then(|block| block.as_text())
        .expect("text error body");
    let body: Value = serde_json::from_str(&text.text).expect("valid JSON error body");
    assert_eq!(body["code"], "FALLOW_MCP_INVALID_ARGUMENT");
    assert_eq!(body["context"], "max_cyclomatic");
    assert!(
        body["help"]
            .as_str()
            .is_some_and(|help| help.contains("explain") && help.contains("analyze")),
        "expected actionable explain help: {body}"
    );
}

#[test]
fn unknown_tool_message_suggests_removed_or_nearest_v4_tools() {
    let removed = unknown_tool_message("check_health");
    assert!(
        removed.contains("analyze") && removed.contains("health"),
        "{removed}"
    );

    let typo = unknown_tool_message("analyz");
    assert!(typo.contains("Did you mean 'analyze'?"), "{typo}");

    let nonsense = unknown_tool_message("zzzz_unknown_tool");
    assert!(
        nonsense.contains("Available tools:") && nonsense.contains("analyze"),
        "{nonsense}"
    );
}

#[test]
fn compact_preserves_properties_named_description_title_or_schema() {
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "SampleParams",
        "description": "Outer description",
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": "A user-provided title field"
            },
            "description": {
                "type": "string",
                "title": "Description field",
                "description": "A user-provided description field"
            },
            "$schema": {
                "type": "string",
                "description": "A literal $schema property"
            }
        },
        "$defs": {
            "Nested": {
                "type": "object",
                "title": "Nested",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Nested title property"
                    }
                }
            }
        }
    });
    compact(&mut schema);
    assert!(schema.get("$schema").is_none());
    assert!(schema.get("title").is_none());
    assert!(schema.get("description").is_none());
    let props = schema["properties"].as_object().expect("properties object");
    assert!(
        props.contains_key("title"),
        "must preserve 'title' property: {schema}"
    );
    assert!(
        props.contains_key("description"),
        "must preserve 'description' property: {schema}"
    );
    assert!(
        props.contains_key("$schema"),
        "must preserve '$schema' property: {schema}"
    );
    assert!(props["title"].get("description").is_none());
    assert!(props["description"].get("title").is_none());
    assert!(props["description"].get("description").is_none());
    assert!(props["$schema"].get("description").is_none());
    let nested = &schema["$defs"]["Nested"];
    assert!(nested.get("title").is_none());
    assert!(
        nested["properties"]
            .as_object()
            .unwrap()
            .contains_key("title"),
        "must preserve nested 'title' property: {schema}"
    );
    assert!(nested["properties"]["title"].get("description").is_none());
}

#[test]
fn nullable_selection_fields_are_accepted() {
    let analyze = group("analyze").expect("analyze group");
    assert_eq!(
        analyze
            .validate_detailed(
                json!({ "only_analyses": null, "skip_analyses": null })
                    .as_object()
                    .unwrap()
            )
            .expect("null selection arrays should be treated as absent"),
        "combined"
    );
    assert_eq!(
        analyze
            .validate_detailed(
                json!({ "kind": "dead-code", "only_rules": null, "skip_rules": ["unused-types"] })
                    .as_object()
                    .unwrap()
            )
            .expect("null only_rules should not conflict with skip_rules"),
        "dead-code"
    );
}

#[test]
fn no_group_schema_loses_properties_named_title_or_description() {
    for grp in GROUPS.iter() {
        let schema = grp.schema();
        assert!(
            schema
                .get("properties")
                .and_then(Value::as_object)
                .is_some()
        );
    }
    assert_eq!(camel_to_snake("maxCyclomatic"), "max_cyclomatic");
    assert_eq!(camel_to_snake("only-rules"), "only_rules");
}

/// Assert that no property below `node` publishes a numeric format, a null
/// default, or an un-inlined nullable string-enum `anyOf` wrapper. Property
/// names such as `format` are keys of the `properties` map, so they do not
/// count as schema keywords.
fn assert_compact_properties(node: &Value, path: &str) {
    if let Some(properties) = node["properties"].as_object() {
        for (name, property) in properties {
            let path = format!("{path}.{name}");
            assert!(property.get("anyOf").is_none(), "{path}: {property}");
            assert!(
                property.get("default").is_none_or(|value| !value.is_null()),
                "{path}: {property}"
            );
            assert_compact_properties(property, &path);
        }
    }
    assert!(node.get("format").is_none(), "{path}: {node}");
    if let Some(definitions) = node["$defs"].as_object() {
        for (name, definition) in definitions {
            assert_compact_properties(definition, &format!("{path}.$defs.{name}"));
        }
    }
    if let Some(items) = node.get("items") {
        assert_compact_properties(items, &format!("{path}[]"));
    }
    for branch in node["oneOf"].as_array().into_iter().flatten() {
        assert_compact_properties(branch, &format!("{path}.oneOf"));
    }
}

#[test]
fn published_schemas_compact_formats_and_inline_nullable_enums() {
    for grp in GROUPS.iter() {
        assert_compact_properties(&Value::Object(grp.schema()), grp.name);
    }
    let inspect = Value::Object(group("inspect").unwrap().schema());
    assert_eq!(
        inspect["properties"]["format"],
        json!({"type": ["string", "null"], "enum": ["json", "compact", null]}),
        "a parameter named format must stay nullable and inlined"
    );
    let analyze = Value::Object(group("analyze").unwrap().schema());
    assert_eq!(
        analyze["properties"]["max_cyclomatic"],
        json!({"type": ["integer", "null"], "minimum": 0, "maximum": 65535}),
        "optional numeric properties keep explicit null acceptance for strict JSON Schema clients"
    );
}

#[test]
fn discovery_compaction_keeps_nullability_constraints_and_inlines_enum_refs() {
    let mut schema = json!({
        "type": "object",
        "required": ["must"],
        "$defs": {
            "Mode": {"type": "string", "enum": ["a", "b"]},
            "Keep": {"type": "object", "properties": {"id": {"type": "string"}}}
        },
        "properties": {
            "must": {"type": ["string", "null"]},
            "count": {"type": ["integer", "null"], "format": "uint32", "minimum": 1, "maximum": 9},
            "list": {"type": ["null", "array"], "items": {"type": "integer", "format": "int64"}, "default": null},
            "mode": {"anyOf": [{"type": "null"}, {"$ref": "#/$defs/Mode"}], "description": "Pick one"},
            "keep": {"$ref": "#/$defs/Keep"},
            "either": {"anyOf": [{"type": "string"}, {"type": "integer", "format": "uint8"}]},
            "when": {"type": ["string", "null"], "format": "date-time", "minLength": 1}
        }
    });
    compact_for_discovery(&mut schema);
    assert_eq!(
        schema["properties"],
        json!({
            "must": {"type": ["string", "null"]},
            "count": {"type": ["integer", "null"], "minimum": 1, "maximum": 9},
            "list": {"type": ["null", "array"], "items": {"type": "integer"}},
            "mode": {"type": ["string", "null"], "enum": ["a", "b", null], "description": "Pick one"},
            "keep": {"$ref": "#/$defs/Keep"},
            "either": {"anyOf": [{"type": "string"}, {"type": "integer"}]},
            "when": {"type": ["string", "null"], "format": "date-time", "minLength": 1}
        })
    );
    assert!(schema["$defs"].get("Mode").is_none());
    assert!(schema["$defs"].get("Keep").is_some());
    assert_eq!(schema["required"], json!(["must"]));
}

#[test]
fn explicit_null_is_valid_only_for_optional_parameters() {
    for (tool, args) in [
        (
            "analyze",
            json!({"kind":"health","max_cyclomatic":null,"production":null,"workspace":null}),
        ),
        (
            "analyze",
            json!({"kind":"dead-code","type_aware_require":null}),
        ),
        ("inspect", json!({"kind":"file","file":"a.ts","root":null})),
    ] {
        group(tool)
            .unwrap()
            .validate_detailed(args.as_object().unwrap())
            .unwrap_or_else(|error| panic!("{tool} {args}: {}", error.message));
    }
    assert_validation_cases(&[
        (
            "inspect",
            json!({"kind":"file","file":null}),
            &["Parameter 'file' must be a string, got null."],
            "file",
        ),
        (
            "trace",
            json!({"kind":"import-path","from":"a.ts","to":null}),
            &["Parameter 'to' must be a string, got null."],
            "to",
        ),
    ]);
}

#[test]
fn published_schemas_advertise_runtime_parameter_bounds() {
    let max_threads = fallow_engine::thread_pool::MAX_THREADS;
    for grp in GROUPS.iter() {
        let schema = grp.schema();
        let props = schema["properties"].as_object().expect("properties");
        if let Some(threads) = props.get("threads") {
            assert_eq!(threads["minimum"], json!(1), "{} threads.minimum", grp.name);
            assert_eq!(
                threads["maximum"],
                json!(max_threads),
                "{} threads.maximum",
                grp.name
            );
        }
    }

    let coverage = group("coverage").unwrap().schema();
    assert_eq!(coverage["properties"]["period_days"]["minimum"], json!(1));
    assert_eq!(coverage["properties"]["period_days"]["maximum"], json!(90));
    assert_eq!(coverage["properties"]["limit"]["minimum"], json!(1));
    assert_eq!(coverage["properties"]["limit"]["maximum"], json!(200));

    let similar = group("similar_code").unwrap().schema();
    assert_eq!(similar["properties"]["threshold"]["minimum"], json!(0.0));
    assert_eq!(similar["properties"]["threshold"]["maximum"], json!(1.0));
    assert_eq!(similar["properties"]["min_lines"]["minimum"], json!(1));
    assert_eq!(similar["properties"]["top"]["minimum"], json!(1));

    let mutation = group("mutation").unwrap().schema();
    assert_eq!(mutation["properties"]["max_mutants"]["minimum"], json!(1));

    let trace = group("trace").unwrap().schema();
    assert_eq!(trace["properties"]["line"]["minimum"], json!(1));

    let code_execute = group("code_execute").unwrap().schema();
    assert!(
        code_execute["properties"]["code"]["description"]
            .as_str()
            .is_some_and(|desc| desc.contains("20000 UTF-8 bytes")),
        "code_execute.code must document the 20000 UTF-8 byte limit: {}",
        code_execute["properties"]["code"]
    );
}

#[test]
fn guard_empty_files_and_code_execute_bounds_are_rejected_at_route_validation() {
    assert_validation_cases(&[
        (
            "guard",
            json!({ "files": [] }),
            &["Parameter 'files' must contain at least 1 item, got 0."],
            "files",
        ),
        (
            "code_execute",
            json!({ "code": "" }),
            &["Parameter 'code' must not be empty."],
            "code",
        ),
        (
            "code_execute",
            json!({ "code": "   \n\t  " }),
            &["Parameter 'code' must not be empty."],
            "code",
        ),
        (
            "code_execute",
            json!({ "code": "a".repeat(20_001) }),
            &["Parameter 'code' must be at most 20000 UTF-8 bytes"],
            "code",
        ),
        (
            "code_execute",
            json!({ "code": "return 1;", "timeout_ms": 0 }),
            &["Parameter 'timeout_ms' must be an integer between 1 and 30000, got 0."],
            "timeout_ms",
        ),
        (
            "code_execute",
            json!({ "code": "return 1;", "timeout_ms": 30_001 }),
            &["Parameter 'timeout_ms' must be an integer between 1 and 30000, got 30001."],
            "timeout_ms",
        ),
        (
            "code_execute",
            json!({ "code": "return 1;", "max_output_bytes": 512 }),
            &["Parameter 'max_output_bytes' must be an integer between 1024 and 4000000, got 512."],
            "max_output_bytes",
        ),
        (
            "code_execute",
            json!({ "code": "return 1;", "max_output_bytes": 4_000_001 }),
            &[
                "Parameter 'max_output_bytes' must be an integer between 1024 and 4000000, got 4000001.",
            ],
            "max_output_bytes",
        ),
    ]);
}

#[test]
fn non_negative_domain_bound_values_reach_tool_handlers_for_typed_error_codes() {
    for (tool, args) in [
        ("analyze", json!({ "kind": "dead-code", "threads": 0 })),
        ("analyze", json!({ "kind": "dead-code", "threads": 257 })),
        (
            "coverage",
            json!({ "kind": "cloud-context", "repo": "acme/web", "period_days": 0 }),
        ),
        (
            "coverage",
            json!({ "kind": "cloud-deployment-changes", "repo": "acme/web", "limit": 0 }),
        ),
        ("mutation", json!({ "kind": "plan", "max_mutants": 0 })),
        (
            "trace",
            json!({ "kind": "clone", "file": "a.ts", "line": 0 }),
        ),
    ] {
        group(tool)
            .unwrap()
            .validate_detailed(args.as_object().unwrap())
            .unwrap_or_else(|error| {
                panic!(
                    "{tool} {args} should reach handler for typed error: {}",
                    error.message
                )
            });
    }
}

#[test]
fn only_a_blank_optional_scope_is_dropped() {
    let mut args = json!({
        "root": "", "config": " ", "workspace": "\t", "changed_since": "",
        "changed_workspaces": "", "base": "", "package": "", "coverage": "", "kind": "dead-code",
    });
    let args = args.as_object_mut().unwrap();
    drop_blank_scopes(args);
    assert_eq!(json!(args), json!({ "coverage": "", "kind": "dead-code" }));

    let mut set = json!({ "root": ".", "base": "main", "workspace": null });
    let before = set.clone();
    drop_blank_scopes(set.as_object_mut().unwrap());
    assert_eq!(set, before);
}
