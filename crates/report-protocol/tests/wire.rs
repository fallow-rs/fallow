//! Pins the exact JSON of each contract type.
//!
//! A consumer of the report contract reads these bytes. A change to a member
//! name, to the member order or to an omission rule must make this test fail.

#![expect(
    clippy::expect_used,
    reason = "tests use expect to keep serialization assertions concise"
)]

use fallow_report_protocol::{
    Action, AnalysisKind, ErrorOutput, Finding, GateFile, GateFileReason, GateOutcome,
    GateOutcomes, GateStatus, IdScheme, InfoKind, InfoOutput, Language, Location,
    REPORT_PROTOCOL_VERSION, ReportHeader, Severity, TextEdit, exit_code, fnv1a64_hex,
    fnv1a64_parts, fnv1a64_parts_hex,
};

fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("value serializes")
}

fn from_json<T: serde::de::DeserializeOwned>(json: &str) -> T {
    serde_json::from_str(json).expect("value deserializes")
}

#[test]
fn a_gate_that_compares_no_number_writes_status_and_enforced_only() {
    assert_eq!(
        to_json(&GateOutcome::new(GateStatus::Pass, true)),
        r#"{"status":"pass","enforced":true}"#
    );
}

#[test]
fn a_measured_gate_writes_observed_and_threshold() {
    assert_eq!(
        to_json(&GateOutcome::measured(GateStatus::Fail, true, 85.0, 90.0)),
        r#"{"status":"fail","enforced":true,"observed":85.0,"threshold":90.0}"#
    );
}

#[test]
fn a_counted_gate_writes_observed_and_threshold_label() {
    assert_eq!(
        to_json(&GateOutcome::counted(GateStatus::Warn, false, 3.0, "error")),
        r#"{"status":"warn","enforced":false,"observed":3.0,"threshold_label":"error"}"#
    );
}

#[test]
fn a_file_judging_gate_writes_each_file_and_counts_them() {
    let outcome = GateOutcome::with_files(
        GateStatus::Fail,
        true,
        vec![
            GateFile {
                path: "src/a.ts".to_owned(),
                error_count: 2,
                panicked: false,
                reason: None,
            },
            GateFile {
                path: "src/b.ts".to_owned(),
                error_count: 1,
                panicked: true,
                reason: Some(GateFileReason::NestingTooDeep),
            },
        ],
    );
    assert_eq!(
        to_json(&outcome),
        concat!(
            r#"{"status":"fail","enforced":true,"observed":2.0,"files":["#,
            r#"{"path":"src/a.ts","error_count":2,"panicked":false},"#,
            r#"{"path":"src/b.ts","error_count":1,"panicked":true,"reason":"nesting-too-deep"}"#,
            r#"]}"#
        )
    );
}

#[test]
fn a_skipped_gate_writes_the_kebab_case_status() {
    assert_eq!(
        to_json(&GateOutcome::new(GateStatus::Skipped, false)),
        r#"{"status":"skipped","enforced":false}"#
    );
}

#[test]
fn a_gate_map_writes_each_outcome_under_the_gate_name_of_the_tool() {
    let mut gates = GateOutcomes::new();
    gates.insert("lint-errors", GateOutcome::new(GateStatus::Fail, false));
    gates.insert("format", GateOutcome::new(GateStatus::Pass, true));
    assert_eq!(
        to_json(&gates),
        concat!(
            r#"{"format":{"status":"pass","enforced":true},"#,
            r#""lint-errors":{"status":"fail","enforced":false}}"#
        )
    );
    assert!(!gates.fails_run());
    gates.insert("lint-errors", GateOutcome::new(GateStatus::Fail, true));
    assert!(gates.fails_run());
    assert_eq!(
        gates.get("format").map(|gate| gate.status),
        Some(GateStatus::Pass)
    );
}

#[test]
fn an_empty_gate_map_collapses_to_absent() {
    let gates: GateOutcomes<&str> = GateOutcomes::new();
    assert!(gates.is_empty());
    assert!(gates.into_option().is_none());
}

#[test]
fn an_error_document_includes_the_protocol_header_and_omits_absent_options() {
    assert_eq!(
        to_json(&ErrorOutput::new("boom", 2)),
        r#"{"protocol_version":1,"schema_version":1,"type_aware":{"enabled":false,"version":null},"error":true,"message":"boom","exit_code":2}"#
    );
}

#[test]
fn an_error_document_with_code_and_help_writes_them_last() {
    let error = ErrorOutput::new("boom", 2)
        .with_code(Some("FALLOW_BOOM".to_owned()))
        .with_help(Some("try again".to_owned()));
    assert_eq!(
        to_json(&error),
        r#"{"protocol_version":1,"schema_version":1,"type_aware":{"enabled":false,"version":null},"error":true,"message":"boom","exit_code":2,"code":"FALLOW_BOOM","help":"try again"}"#
    );
}

#[test]
fn the_contract_constants_keep_their_values() {
    assert_eq!(REPORT_PROTOCOL_VERSION, 1);
    assert_eq!(exit_code::EXIT_OK, 0);
    assert_eq!(exit_code::EXIT_GATE_FAILED, 1);
    assert_eq!(exit_code::EXIT_INVALID_INPUT, 2);
}

#[test]
fn an_info_document_is_a_success_document_with_a_kind() {
    assert_eq!(
        to_json(&InfoOutput::new(InfoKind::Version, "tool 1.2.3")),
        concat!(
            r#"{"kind":"version","protocol_version":1,"schema_version":1,"#,
            r#""type_aware":{"enabled":false,"version":null},"#,
            r#""message":"tool 1.2.3","exit_code":0}"#
        )
    );
}

#[test]
fn severity_serializes_in_lowercase_snake_case_and_round_trips() {
    for (variant, wire) in [
        (Severity::Error, r#""error""#),
        (Severity::Warn, r#""warn""#),
        (Severity::Info, r#""info""#),
    ] {
        assert_eq!(to_json(&variant), wire);
        assert_eq!(from_json::<Severity>(wire), variant);
    }
}

#[test]
fn analysis_kind_serializes_in_kebab_case_and_round_trips() {
    for (variant, wire) in [
        (AnalysisKind::DeadCode, r#""dead-code""#),
        (AnalysisKind::Duplication, r#""duplication""#),
        (AnalysisKind::Health, r#""health""#),
        (AnalysisKind::Architecture, r#""architecture""#),
        (AnalysisKind::Security, r#""security""#),
        (AnalysisKind::Mutation, r#""mutation""#),
        (AnalysisKind::Coverage, r#""coverage""#),
        (AnalysisKind::Flags, r#""flags""#),
    ] {
        assert_eq!(to_json(&variant), wire);
        assert_eq!(from_json::<AnalysisKind>(wire), variant);
    }
}

#[test]
fn language_serializes_in_lowercase_and_round_trips() {
    for (variant, wire) in [
        (Language::TypeScript, r#""typescript""#),
        (Language::JavaScript, r#""javascript""#),
        (Language::Rust, r#""rust""#),
        (Language::Other, r#""other""#),
    ] {
        assert_eq!(to_json(&variant), wire);
        assert_eq!(from_json::<Language>(wire), variant);
    }

    assert_eq!(from_json::<Language>(r#""python""#), Language::Other);
    assert_eq!(from_json::<Language>(r#""go""#), Language::Other);
}

#[test]
fn location_omits_absent_coordinates_and_round_trips() {
    let file_only = Location::file("src/orphan.ts");
    let file_wire = r#"{"path":"src/orphan.ts"}"#;
    assert_eq!(to_json(&file_only), file_wire);
    assert_eq!(from_json::<Location>(file_wire), file_only);

    let point = Location::line_col("src/lib.rs", 12, 4);
    let point_wire = r#"{"path":"src/lib.rs","line":12,"col":4}"#;
    assert_eq!(to_json(&point), point_wire);
    assert_eq!(from_json::<Location>(point_wire), point);

    let range = Location::line_col("src/lib.rs", 12, 4).with_end(14, 1);
    let range_wire = r#"{"path":"src/lib.rs","line":12,"col":4,"end_line":14,"end_col":1}"#;
    assert_eq!(to_json(&range), range_wire);
    assert_eq!(from_json::<Location>(range_wire), range);
}

#[test]
fn text_edit_pins_wire_shape_and_round_trips() {
    let edit = TextEdit::new("src/utils.ts", 10, 0, 10, 7, "");
    let wire = r#"{"path":"src/utils.ts","start_line":10,"start_col":0,"end_line":10,"end_col":7,"replacement":""}"#;
    assert_eq!(to_json(&edit), wire);
    assert_eq!(from_json::<TextEdit>(wire), edit);
}

#[test]
fn action_uses_type_field_and_omits_empty_optional_members() {
    let minimal = Action::new("remove-export", true, "Remove unused export `helper`");
    let minimal_wire = concat!(
        r#"{"type":"remove-export","auto_fixable":true,"#,
        r#""description":"Remove unused export `helper`"}"#
    );
    assert_eq!(to_json(&minimal), minimal_wire);
    assert_eq!(from_json::<Action>(minimal_wire), minimal);

    let full = Action::new("suppress-line", false, "Suppress this finding")
        .with_note("Add an inline ignore directive")
        .with_comment("// fallow-ignore-next-line unused-export")
        .with_edits(vec![TextEdit::new(
            "src/utils.ts",
            10,
            0,
            10,
            0,
            "// fallow-ignore-next-line unused-export\n",
        )]);
    let full_wire = concat!(
        r#"{"type":"suppress-line","auto_fixable":false,"#,
        r#""description":"Suppress this finding","#,
        r#""note":"Add an inline ignore directive","#,
        r#""comment":"// fallow-ignore-next-line unused-export","#,
        r#""edits":[{"path":"src/utils.ts","start_line":10,"start_col":0,"#,
        r#""end_line":10,"end_col":0,"replacement":"// fallow-ignore-next-line unused-export\n"}]}"#
    );
    assert_eq!(to_json(&full), full_wire);
    assert_eq!(from_json::<Action>(full_wire), full);
}

#[test]
fn finding_pins_wire_shape_and_round_trips() {
    let minimal = Finding::new(
        "dc1:unused-file:9fd2d414a2a9e611",
        "unused-file",
        Severity::Warn,
        AnalysisKind::DeadCode,
        "File is not reachable from any entry point",
        Location::file("src/orphan.ts"),
    );
    let minimal_wire = concat!(
        r#"{"finding_id":"dc1:unused-file:9fd2d414a2a9e611","#,
        r#""rule":"unused-file","severity":"warn","analysis":"dead-code","#,
        r#""message":"File is not reachable from any entry point","#,
        r#""location":{"path":"src/orphan.ts"},"actions":[]}"#
    );
    assert_eq!(to_json(&minimal), minimal_wire);
    assert_eq!(from_json::<Finding>(minimal_wire), minimal);

    let omitted_actions_wire = concat!(
        r#"{"finding_id":"dc1:unused-file:9fd2d414a2a9e611","#,
        r#""rule":"unused-file","severity":"warn","analysis":"dead-code","#,
        r#""message":"File is not reachable from any entry point","#,
        r#""location":{"path":"src/orphan.ts"}}"#
    );
    assert_eq!(from_json::<Finding>(omitted_actions_wire), minimal);

    let full = Finding::new(
        "dc1:unused-export:81a349a3b9ea3b15",
        "unused-export",
        Severity::Error,
        AnalysisKind::DeadCode,
        "Export `helper` is not used",
        Location::line_col("src/utils.ts", 4, 0),
    )
    .with_language(Language::TypeScript)
    .with_actions(vec![Action::new(
        "remove-export",
        true,
        "Remove unused export `helper`",
    )])
    .with_introduced(true);
    let full_wire = concat!(
        r#"{"finding_id":"dc1:unused-export:81a349a3b9ea3b15","#,
        r#""rule":"unused-export","severity":"error","analysis":"dead-code","#,
        r#""language":"typescript","message":"Export `helper` is not used","#,
        r#""location":{"path":"src/utils.ts","line":4,"col":0},"#,
        r#""actions":[{"type":"remove-export","auto_fixable":true,"#,
        r#""description":"Remove unused export `helper`"}],"introduced":true}"#
    );
    assert_eq!(to_json(&full), full_wire);
    assert_eq!(from_json::<Finding>(full_wire), full);
}

#[test]
fn report_header_pins_wire_shape_and_protocol_version() {
    let header = ReportHeader::new("dead-code", 1, "4.0.1", 42);
    let wire = r#"{"protocol_version":1,"schema_version":1,"kind":"dead-code","version":"4.0.1","elapsed_ms":42}"#;
    assert_eq!(header.protocol_version, REPORT_PROTOCOL_VERSION);
    assert_eq!(to_json(&header), wire);
    assert_eq!(from_json::<ReportHeader>(wire), header);
}

#[test]
fn fnv1a64_hashes_match_golden_values() {
    assert_eq!(
        fnv1a64_parts(&["src/index.ts", "FEATURE_X", "3"]),
        0x2278_c9d9_bd9d_2dd2
    );
    assert_eq!(
        fnv1a64_parts_hex(&["src/index.ts", "FEATURE_X", "3"]),
        "2278c9d9bd9d2dd2"
    );
    assert_eq!(
        fnv1a64_parts_hex(&["fallow/unused-file", "src/orphan.ts"]),
        "c03b925ddb7d871a"
    );
    assert_eq!(fnv1a64_parts(&[]), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a64_parts_hex(&[]), "cbf29ce484222325");
    assert_ne!(fnv1a64_parts(&["ab", "c"]), fnv1a64_parts(&["a", "bc"]));
    assert_eq!(
        fnv1a64_hex(b"security/client-server-leak:src/a.ts:3:7"),
        "89b6dece9d8b96d2"
    );
}

#[test]
fn id_scheme_prefixes_serde_and_formatted_ids_match_golden_values() {
    assert_eq!(IdScheme::DeadCodeV1.prefix(), "dc1");
    assert_eq!(IdScheme::RustV1.prefix(), "rs1");

    for (variant, wire) in [
        (IdScheme::DeadCodeV1, r#""dead-code-v1""#),
        (IdScheme::RustV1, r#""rust-v1""#),
    ] {
        assert_eq!(to_json(&variant), wire);
        assert_eq!(from_json::<IdScheme>(wire), variant);
    }

    assert_eq!(
        IdScheme::DeadCodeV1.format_id("unused-export", &["src/utils.ts", "helper"]),
        "dc1:unused-export:81a349a3b9ea3b15"
    );
    assert_eq!(
        IdScheme::DeadCodeV1.format_id("unused-file", &["src/orphan.ts"]),
        "dc1:unused-file:9fd2d414a2a9e611"
    );
    assert_eq!(
        IdScheme::RustV1.format_id("unused-item", &["crates/app/src/lib.rs", "helper"]),
        "rs1:unused-item:2f33b887a7853053"
    );
}

#[cfg(feature = "schema")]
fn schema_enum_values(schema: &serde_json::Value) -> Vec<&str> {
    if let Some(values) = schema.get("enum").and_then(serde_json::Value::as_array) {
        return values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
    }
    schema
        .get("oneOf")
        .and_then(serde_json::Value::as_array)
        .expect("enum schema has `enum` or `oneOf`")
        .iter()
        .filter_map(|branch| branch.get("const").and_then(serde_json::Value::as_str))
        .collect()
}

#[cfg(feature = "schema")]
#[test]
fn schema_feature_generates_json_schemas_for_protocol_types() {
    for schema in [
        schemars::schema_for!(Location),
        schemars::schema_for!(Action),
        schemars::schema_for!(TextEdit),
        schemars::schema_for!(ReportHeader),
        schemars::schema_for!(ErrorOutput),
        schemars::schema_for!(GateOutcome),
    ] {
        let json = serde_json::to_value(&schema).expect("schema serializes to JSON");
        assert!(json.is_object(), "schema root must be a JSON object");
    }

    let finding_schema =
        serde_json::to_value(schemars::schema_for!(Finding)).expect("Finding schema serializes");
    let required: Vec<&str> = finding_schema["required"]
        .as_array()
        .expect("Finding schema has required array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    for field in [
        "finding_id",
        "rule",
        "severity",
        "analysis",
        "message",
        "location",
    ] {
        assert!(
            required.contains(&field),
            "Finding schema must require `{field}`, got {required:?}"
        );
    }
    let actions_prop = &finding_schema["properties"]["actions"];
    assert_eq!(actions_prop["type"], "array");
    assert_eq!(actions_prop["default"], serde_json::json!([]));

    let severity_schema =
        serde_json::to_value(schemars::schema_for!(Severity)).expect("Severity schema serializes");
    assert_eq!(
        schema_enum_values(&severity_schema),
        vec!["error", "warn", "info"]
    );

    let analysis_schema = serde_json::to_value(schemars::schema_for!(AnalysisKind))
        .expect("AnalysisKind schema serializes");
    assert_eq!(
        schema_enum_values(&analysis_schema),
        vec![
            "dead-code",
            "duplication",
            "health",
            "architecture",
            "security",
            "mutation",
            "coverage",
            "flags",
        ]
    );

    let id_scheme_schema =
        serde_json::to_value(schemars::schema_for!(IdScheme)).expect("IdScheme schema serializes");
    assert_eq!(
        schema_enum_values(&id_scheme_schema),
        vec!["dead-code-v1", "rust-v1"]
    );

    let language_schema =
        serde_json::to_value(schemars::schema_for!(Language)).expect("Language schema serializes");
    assert!(
        language_schema.is_object(),
        "Language schema must be a JSON object"
    );
}
