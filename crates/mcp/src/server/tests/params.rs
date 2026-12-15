use crate::params::*;
use crate::tools::RULE_FLAGS;

#[test]
fn rule_flags_are_complete() {
    let expected = fallow_types::rules::RULES
        .iter()
        .filter_map(|row| {
            Some((
                row.hosts.mcp.binding()?,
                row.selector
                    .and_then(fallow_types::rules::Selector::filter_flag)
                    .expect(row.code),
            ))
        })
        .collect::<Vec<_>>();
    assert_eq!(RULE_FLAGS.as_slice(), expected);
    for &(name, key) in RULE_FLAGS.iter() {
        let row = fallow_types::rules::RULES
            .iter()
            .find(|row| row.hosts.mcp.binding() == Some(name))
            .expect(name);
        let args = crate::tools::build_analyze_args(&AnalyzeParams {
            only_rules: Some(vec![name.to_owned()]),
            ..AnalyzeParams::default()
        });
        let (command, flag) = match row.architecture_flag() {
            Some("--cycles") => {
                assert!(args.unwrap_err().contains("check_architecture"), "{name}");
                continue;
            }
            Some(flag) => ("architecture", flag),
            None => ("dead-code", key),
        };
        let args = args.expect(name);
        assert_eq!(args[0], command, "{name}");
        assert!(
            args.iter().any(|arg| arg == flag),
            "{name} must select {flag}"
        );
    }
}

#[test]
fn inspect_target_params_file_deserialize() {
    let json = r#"{
        "target": {"type": "file", "file": "src/utils.ts"},
        "root": "/project",
        "config": "fallow.toml",
        "production": true,
        "workspace": "apps/web",
        "include_churn": true,
        "no_cache": true,
        "threads": 4
    }"#;
    let params: InspectTargetParams = serde_json::from_str(json).unwrap();
    match params.target {
        InspectTarget::File { file } => assert_eq!(file, "src/utils.ts"),
        InspectTarget::Symbol { .. } => panic!("expected file target"),
    }
    assert_eq!(params.root.as_deref(), Some("/project"));
    assert_eq!(params.config.as_deref(), Some("fallow.toml"));
    assert_eq!(params.production, Some(true));
    assert_eq!(params.workspace.as_deref(), Some("apps/web"));
    assert_eq!(params.include_churn, Some(true));
    assert_eq!(params.no_cache, Some(true));
    assert_eq!(params.threads, Some(4));
}

#[test]
fn inspect_target_params_symbol_deserialize() {
    let json = r#"{"target":{"type":"symbol","file":"src/utils.ts","export_name":"usedFunction"}}"#;
    let params: InspectTargetParams = serde_json::from_str(json).unwrap();
    match params.target {
        InspectTarget::Symbol { file, export_name } => {
            assert_eq!(file, "src/utils.ts");
            assert_eq!(export_name, "usedFunction");
        }
        InspectTarget::File { .. } => panic!("expected symbol target"),
    }
    assert!(params.root.is_none());
    assert!(params.config.is_none());
}

#[test]
fn semantic_impact_params_accept_exactly_one_selector_shape() {
    let export: SemanticImpactParams =
        serde_json::from_str(r#"{"file":"src/repository.ts","export_name":"save"}"#).unwrap();
    assert!(matches!(
        export.target,
        SemanticImpactSelector::Export(SemanticExportSelector { export_name })
            if export_name == "save"
    ));

    let method: SemanticImpactParams = serde_json::from_str(
        r#"{"file":"src/repository.ts","class_name":"UserRepository","member_name":"save"}"#,
    )
    .unwrap();
    assert!(matches!(
        method.target,
        SemanticImpactSelector::ClassMethod(SemanticClassMethodSelector {
            class_name,
            member_name,
        }) if class_name == "UserRepository" && member_name == "save"
    ));

    for invalid in [
        r#"{"file":"src/repository.ts"}"#,
        r#"{"file":"src/repository.ts","class_name":"UserRepository"}"#,
        r#"{"file":"src/repository.ts","member_name":"save"}"#,
        r#"{"file":"src/repository.ts","export_name":"save","class_name":"UserRepository","member_name":"save"}"#,
        r#"{"file":"src/repository.ts","export_name":"save","unknown":true}"#,
    ] {
        assert!(serde_json::from_str::<SemanticImpactParams>(invalid).is_err());
    }
}

#[test]
fn trace_dependency_params_schema_declares_the_ranges() {
    let schema = serde_json::to_value(schemars::schema_for!(TraceDependencyParams)).unwrap();
    let properties = &schema["properties"];
    assert_eq!(properties["limit"]["minimum"], 1);
    assert_eq!(properties["limit"]["maximum"], 500);
    assert_eq!(properties["closure_depth"]["minimum"], 1);
    assert_eq!(properties["closure_depth"]["maximum"], 10);
}
