use super::super::FallowMcp;
use crate::tools::code_mode_subprocess_aliases;
use fallow_types::mcp_manifest::MCP_TOOLS;
use rmcp::ServerHandler;

#[test]
fn server_info_is_correct() {
    let server = FallowMcp::new();
    let info = ServerHandler::get_info(&server);
    assert_eq!(info.server_info.name, "fallow-mcp");
    assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
    assert!(info.capabilities.tools.is_some());
    let resources = info
        .capabilities
        .resources
        .as_ref()
        .expect("resources capability must be advertised");
    assert!(
        resources.subscribe.is_none() && resources.list_changed.is_none(),
        "the resource catalogue is compile-time constant; subscribe and listChanged must stay undeclared"
    );
    assert!(
        info.instructions
            .as_deref()
            .is_some_and(|text| text.contains("fallow://task-matrix")),
        "instructions must point agents at the resource surface"
    );
}

#[test]
fn discovery_matches_the_manifest_and_the_routing_table() {
    let server = FallowMcp::new();
    let tools = server.tool_router.list_all();
    let instructions = server.get_info().instructions.unwrap();
    assert!(instructions.chars().count() <= 4096);
    assert_eq!(tools.len(), 15);
    assert_eq!(tools.len(), MCP_TOOLS.len());
    for row in MCP_TOOLS {
        let tool = tools.iter().find(|t| t.name == row.name).unwrap();
        assert!(
            instructions
                .lines()
                .any(|line| line.ends_with(&format!("-> {}", row.name)))
        );
        if !row.cli_commands.is_empty() {
            let key = row.key_params[0];
            let choices = tool.input_schema["properties"][key]["enum"]
                .as_array()
                .unwrap();
            assert_eq!(choices.len(), row.cli_commands.len());
            for (choice, _) in row.cli_commands {
                assert!(choices.iter().any(|value| value == choice));
            }
        }
        let annotations = tool.annotations.as_ref().unwrap();
        assert_eq!(annotations.read_only_hint, Some(row.read_only));
        assert_eq!(annotations.destructive_hint, Some(row.modifies_source));
        assert!(annotations.open_world_hint.is_some(), "{}", row.name);
        assert!(crate::tool_guides::tool_guide(row.name).is_some());
        for key in row.key_params {
            assert!(
                tool.input_schema["properties"].get(key).is_some(),
                "{}.{}",
                row.name,
                key
            );
        }
        assert!(tool.input_schema.get("oneOf").is_none());
        assert!(tool.input_schema.get("anyOf").is_none());
        assert_eq!(tool.input_schema["additionalProperties"], false);
    }
    let mut closed_world: Vec<_> = tools
        .iter()
        .filter(|tool| tool.annotations.as_ref().unwrap().open_world_hint == Some(false))
        .map(|tool| tool.name.as_ref())
        .collect();
    closed_world.sort_unstable();
    assert_eq!(closed_world, ["explain"]);
    for (name, kind, fields) in crate::tools::all_narrow_params() {
        let group = crate::routes::group(name).unwrap();
        let schema = group.schema();
        for field in *fields {
            assert!(
                schema["properties"].get(*field).is_some(),
                "{name}({kind}).{field}"
            );
            if !kind.is_empty() {
                let mut args = serde_json::Map::new();
                args.insert(group.key.into(), serde_json::json!(kind));
                let sample = match *field {
                    "summary" | "callers" | "callees" => serde_json::json!(true),
                    "only_analyses" => serde_json::json!(["dead-code"]),
                    "only_rules" => {
                        if *kind == "architecture" {
                            serde_json::json!(["cycles"])
                        } else {
                            serde_json::json!(["unused-export"])
                        }
                    }
                    "files" => serde_json::json!(["src/index.ts"]),
                    "queries" => serde_json::json!([{ "op": "graph.modules" }]),
                    "top" | "limit" | "min_lines" | "depth" => serde_json::json!(5),
                    "kind" => serde_json::json!(kind),
                    "change" => serde_json::json!("stopped"),
                    _ => serde_json::json!("sample"),
                };
                args.insert((*field).into(), sample);
                assert!(
                    group.validate(&args).is_ok(),
                    "{name}({kind}) rejected its own narrow param '{field}'"
                );
            }
        }
    }
    assert!(!code_mode_subprocess_aliases().is_empty());
}

#[test]
fn removed_calls_identify_their_replacements() {
    let names = crate::nearest::REMOVED
        .iter()
        .chain(crate::nearest::RETAINED)
        .map(|(name, _)| name)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names.len(), 45);
    for &(name, hint) in crate::nearest::RETAINED {
        let guide = crate::tool_guides::tool_guide(name).unwrap();
        assert!(guide.sections.iter().any(|section| section.detail == hint));
        assert!(crate::routes::group(name).is_some());
    }
    for &(name, replacement) in crate::nearest::REMOVED {
        let message = crate::nearest::removed_tool(name).expect("replacement");
        assert!(message.contains(name) && message.contains(replacement));
        assert!(crate::routes::group(name).is_none());
        if !replacement.starts_with("the CLI command") {
            assert!(
                crate::routes::group(replacement.split_whitespace().next().unwrap()).is_some(),
                "{replacement}"
            );
        }
    }
}

#[test]
fn parameters_must_apply_to_the_selected_operation() {
    let group = crate::routes::group("analyze").unwrap();
    for (bad, expected) in [
        (
            serde_json::json!({"kind":"flags","min_tokens":12}),
            "duplication",
        ),
        (
            serde_json::json!({"kind":"health","save_snapshot":"s"}),
            "save_snapshot",
        ),
        (serde_json::json!({"kind":"missing"}), "combined"),
        (
            serde_json::json!({"kind":"architecture","cycles":true}),
            "only_rules",
        ),
        (
            serde_json::json!({"kind":"dead-code","boundary_violations":true}),
            "only_rules",
        ),
        (serde_json::json!({"only":["health"]}), "only_analyses"),
        (serde_json::json!({"kind":"dupes"}), "duplication"),
        (
            serde_json::json!({"kind":"dead-code","issue_types":[]}),
            "only_rules",
        ),
        (
            serde_json::json!({"only_analyses":["unused-file"]}),
            "only_rules",
        ),
        (
            serde_json::json!({"skip_analyses":["helth"]}),
            "Did you mean 'health'",
        ),
        (
            serde_json::json!({"kind":"architecture","only_rules":[],"skip_rules":[]}),
            "exclude",
        ),
    ] {
        assert!(
            group
                .validate(bad.as_object().unwrap())
                .unwrap_err()
                .contains(expected)
        );
    }
    assert_eq!(
        group.requested_kind(serde_json::json!({}).as_object().unwrap()),
        "combined"
    );
    assert_eq!(
        group.requested_kind(serde_json::json!({"kind":"health"}).as_object().unwrap()),
        "health"
    );
    assert_eq!(
        group.requested_kind(serde_json::json!({"kind":42}).as_object().unwrap()),
        ""
    );
    for name in ["trace", "inspect"] {
        let group = crate::routes::group(name).unwrap();
        let schema = group.schema();
        let examples = schema["examples"].as_array().unwrap();
        let kinds = schema["properties"]["kind"]["enum"].as_array().unwrap();
        assert_eq!(examples.len(), kinds.len());
        for kind in kinds {
            assert!(examples.iter().any(|example| example["kind"] == *kind));
        }
        for example in examples {
            assert_eq!(
                group
                    .validate_detailed(example.as_object().unwrap())
                    .unwrap(),
                example["kind"]
            );
        }
    }
}

/// The published resource must carry the shape the schema no longer inlines,
/// so an agent that follows the pointer gets the whole snapshot contract.
#[test]
fn published_snapshot_schema_carries_the_shape_the_wire_no_longer_inlines() {
    let schema = serde_json::to_string(&crate::schemas::similar_code_snapshot_schema())
        .expect("snapshot schema serializes");
    for field in [
        "generation",
        "candidate",
        "completion",
        "diagnostics",
        "source_sha256",
    ] {
        assert!(schema.contains(field), "snapshot schema is missing {field}");
    }
}

#[test]
fn all_tool_schemas_are_json_objects() {
    let server = FallowMcp::new();
    let tools = server.tool_router.list_all();
    for tool in &tools {
        let name = tool.name.to_string();
        let schema_str = serde_json::to_string(&tool.input_schema).unwrap();
        let schema_value: serde_json::Value = serde_json::from_str(&schema_str).unwrap();
        assert!(
            schema_value.is_object(),
            "tool '{name}' schema should be a JSON object"
        );
        assert_eq!(
            schema_value.get("type").and_then(|t| t.as_str()),
            Some("object"),
            "tool '{name}' schema should have type=object"
        );
    }
}

/// Returns the 1-based line numbers of any field that carries BOTH a `///`
/// doc comment AND a `#[schemars(description = ...)]` attribute (single or
/// multi-line). The explicit attribute wins, so when both forms co-occur the
/// doc comment silently fails to reach the schema.
fn fields_with_both_doc_and_schemars_description(src: &str) -> Vec<usize> {
    let lines: Vec<&str> = src.lines().collect();
    let mut offenders: Vec<usize> = Vec::new();

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with("#[schemars(") {
            continue;
        }
        let mut full = String::new();
        let mut depth: i32 = 0;
        let mut j = i;
        loop {
            full.push_str(lines[j]);
            full.push(' ');
            for c in lines[j].chars() {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
            }
            if depth <= 0 || j + 1 >= lines.len() {
                break;
            }
            j += 1;
        }
        if !full.contains("description") {
            continue;
        }

        let mut has_doc = false;
        let mut k = i;
        while k > 0 {
            k -= 1;
            let prev = lines[k].trim();
            if prev.is_empty() {
                break;
            }
            if prev.starts_with("///") {
                has_doc = true;
                break;
            }
            if prev.starts_with("pub ") || prev.starts_with("pub(") {
                break;
            }
            if prev.starts_with('{') || prev.starts_with('}') {
                break;
            }
        }

        if has_doc {
            offenders.push(i + 1);
        }
    }
    offenders
}

/// Drift gate: every param struct field uses EITHER a `///` doc comment OR a
/// `#[schemars(description = "...")]` attribute, never both.
#[test]
fn params_fields_do_not_carry_both_doc_comment_and_schemars_description() {
    let src = include_str!("../../params.rs");
    let offenders = fields_with_both_doc_and_schemars_description(src);
    assert!(
        offenders.is_empty(),
        "params.rs has fields carrying BOTH a `///` doc comment AND a \
         `#[schemars(description = ...)]` attribute. The explicit attribute \
         wins and rustdoc edits silently fail to reach the schema. Drop one \
         of the two forms. Offending lines: {offenders:?}"
    );
}

#[test]
fn gate_trips_on_combined_doc_and_schemars_description() {
    let good = r#"
pub struct A {
    /// Plain doc only.
    pub a: Option<bool>,

    #[schemars(description = "Attr only")]
    pub b: Option<bool>,
}
"#;
    assert!(
        fields_with_both_doc_and_schemars_description(good).is_empty(),
        "good source should not trip the gate"
    );

    let bad_single_line = r#"
pub struct A {
    /// Doc says X.
    #[schemars(description = "Attr says Y")]
    pub a: Option<bool>,
}
"#;
    assert!(
        !fields_with_both_doc_and_schemars_description(bad_single_line).is_empty(),
        "bad source (single-line attr) should trip the gate"
    );

    let bad_multi_line = r#"
pub struct A {
    /// Doc says X.
    #[schemars(
        description = "Attr says Y"
    )]
    pub a: Option<bool>,
}
"#;
    assert!(
        !fields_with_both_doc_and_schemars_description(bad_multi_line).is_empty(),
        "bad source (multi-line attr) should trip the gate"
    );

    let benign_non_description = r"
pub struct A {
    /// Doc says X.
    #[schemars(length(min = 1))]
    pub a: String,
}
";
    assert!(
        fields_with_both_doc_and_schemars_description(benign_non_description).is_empty(),
        "schemars(length/range/...) without description should not trip the gate"
    );
}
