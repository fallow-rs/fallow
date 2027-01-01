use super::*;

#[test]
fn severity_for_kind_maps_configured_fields_and_default() {
    let rules = RulesConfig {
        unused_exports: Severity::Warn,
        unused_types: Severity::Off,
        unresolved_imports: Severity::Warn,
        boundary_violation: Severity::Off,
        ..RulesConfig::default()
    };

    assert_eq!(rules.severity_for_kind(Rule::UnusedExport), Severity::Warn);
    assert_eq!(rules.severity_for_kind(Rule::UnusedType), Severity::Off);
    assert_eq!(
        rules.severity_for_kind(Rule::UnresolvedImport),
        Severity::Warn
    );
    assert_eq!(
        rules.severity_for_kind(Rule::BoundaryViolation),
        Severity::Off
    );
    assert_eq!(rules.severity_for_kind(Rule::UnusedFile), Severity::Warn);
    assert_eq!(
        rules.severity_for_kind(Rule::PrivateTypeLeak),
        Severity::Off
    );
    assert_eq!(
        rules.severity_for_kind(Rule::HighCyclomaticComplexity),
        Severity::Warn
    );
    assert_eq!(
        rules.severity_for_kind(Rule::CodeDuplication),
        Severity::Warn
    );
}

#[test]
fn rules_default_severities() {
    let rules = RulesConfig::default();
    assert_eq!(rules.unused_files, Severity::Warn);
    assert_eq!(rules.unused_exports, Severity::Error);
    assert_eq!(rules.unused_types, Severity::Error);
    assert_eq!(rules.private_type_leaks, Severity::Off);
    assert_eq!(rules.deprecated_exports_in_use, Severity::Warn);
    assert_eq!(rules.dev_dependencies_in_production, Severity::Warn);
    assert_eq!(rules.test_only_exports, Severity::Off);
    assert_eq!(rules.constant_parameters, Severity::Off);
    assert_eq!(rules.unused_return_keys, Severity::Off);
    assert_eq!(rules.unused_argument_keys, Severity::Off);
    assert_eq!(rules.absent_component_slots, Severity::Off);
    assert_eq!(rules.absent_component_listeners, Severity::Off);
    assert_eq!(rules.low_signal_tests, Severity::Warn);
    assert_eq!(rules.missing_unique_constraints, Severity::Warn);
    assert_eq!(rules.unused_dependencies, Severity::Error);
    assert_eq!(rules.unused_dev_dependencies, Severity::Warn);
    assert_eq!(rules.unused_optional_dependencies, Severity::Warn);
    assert_eq!(rules.unused_enum_members, Severity::Warn);
    assert_eq!(rules.unused_class_members, Severity::Warn);
    assert_eq!(rules.unresolved_imports, Severity::Warn);
    assert_eq!(rules.unlisted_dependencies, Severity::Error);
    assert_eq!(rules.duplicate_exports, Severity::Warn);
    assert_eq!(rules.duplicate_export_aliases, Severity::Warn);
    assert_eq!(rules.type_only_dependencies, Severity::Warn);
    assert_eq!(rules.test_only_dependencies, Severity::Warn);
    assert_eq!(rules.circular_dependencies, Severity::Error);
    assert_eq!(rules.boundary_violation, Severity::Error);
    assert_eq!(rules.boundary_coverage, Severity::Error);
    assert_eq!(rules.boundary_call_violation, Severity::Error);
    assert_eq!(rules.untested_file, Severity::Off);
    assert_eq!(rules.feature_flags, Severity::Off);
    assert_eq!(rules.stale_suppressions, Severity::Warn);
    assert_eq!(rules.invalid_suppression_marker, Severity::Warn);
    assert_eq!(rules.invalid_threshold_override, Severity::Warn);
    assert_eq!(rules.unused_catalog_entries, Severity::Warn);
    assert_eq!(rules.empty_catalog_groups, Severity::Warn);
    assert_eq!(rules.unresolved_catalog_references, Severity::Warn);
}

#[test]
fn rules_deserialize_kebab_case() {
    let json_str = r#"{
            "unused-file": "error",
            "unused-export": "warn",
            "unused-type": "off"
        }"#;
    let rules: RulesConfig = serde_json::from_str(json_str).unwrap();
    assert_eq!(rules.unused_files, Severity::Error);
    assert_eq!(rules.unused_exports, Severity::Warn);
    assert_eq!(rules.unused_types, Severity::Off);
    assert_eq!(rules.unresolved_imports, Severity::Warn);
}

#[test]
fn empty_rules_object_matches_default_impl() {
    // Regression for issue #1745: a present-but-empty `rules` object must
    // deserialize field-by-field to exactly the same severities as an
    // absent `rules` key (which fills from `RulesConfig::default()`).
    // A bare `#[serde(default)]` resolves to `Severity::default()` (Error),
    // so any field whose Default-impl value is Warn/Off silently promoted
    // to Error, flipping exit codes (coverage-gaps gated `fallow health`,
    // the component/store/inject rules gated CI on Vue/Svelte/Angular).
    let from_empty: RulesConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(
        from_empty,
        RulesConfig::default(),
        "empty `rules` object must equal RulesConfig::default(); a field whose \
             Default is Warn/Off needs an explicit #[serde(default = ...)]"
    );
}

#[test]
fn empty_rules_object_preserves_non_error_defaults() {
    // Spot-check the nine fields fixed by #1745 so the intent is explicit
    // even if the wholesale equality assertion above is later relaxed.
    let rules: RulesConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(rules.untested_file, Severity::Off);
    assert_eq!(rules.unused_namespace_members, Severity::Warn);
    assert_eq!(rules.unused_protected_class_members, Severity::Off);
    assert_eq!(rules.unused_frozen_object_members, Severity::Off);
    assert_eq!(rules.namespace_escapes, Severity::Off);
    assert_eq!(rules.test_only_exports, Severity::Off);
    assert_eq!(rules.unused_store_members, Severity::Warn);
    assert_eq!(rules.unprovided_injects, Severity::Warn);
    assert_eq!(rules.writes_outside_transaction, Severity::Warn);
    assert_eq!(rules.unrendered_components, Severity::Warn);
    assert_eq!(rules.unused_component_props, Severity::Warn);
    assert_eq!(rules.unused_component_emits, Severity::Warn);
    assert_eq!(rules.unused_component_inputs, Severity::Warn);
    assert_eq!(rules.unused_component_outputs, Severity::Warn);
    assert_eq!(rules.unused_server_actions, Severity::Warn);
}

#[test]
fn explicit_rule_severity_still_overrides_default() {
    // Control: the fix must not break explicit opt-in. Setting a value
    // still wins over the (now correct) default.
    let rules: RulesConfig =
        serde_json::from_str(r#"{ "untested-file": "error", "unused-component-prop": "off" }"#)
            .unwrap();
    assert_eq!(rules.untested_file, Severity::Error);
    assert_eq!(rules.unused_component_props, Severity::Off);
}

#[test]
fn component_rules_set_the_severity_in_both_maps() {
    let json = r#"{"thin-wrapper":"error","duplicate-prop-shape":"warn"}"#;
    let rules: RulesConfig = serde_json::from_str(json).unwrap();
    let partial: PartialRulesConfig = serde_json::from_str(json).unwrap();
    assert_eq!(rules.thin_wrapper, Severity::Error);
    assert_eq!(rules.duplicate_prop_shape, Severity::Warn);
    assert_eq!(partial.thin_wrapper, Some(Severity::Error));
    assert_eq!(partial.duplicate_prop_shape, Some(Severity::Warn));
}

#[test]
fn rules_deserialize_report_codes() {
    let json_str = r#"{
            "unused-file": "off",
            "unused-export": "off",
            "unused-type": "off",
            "private-type-leak": "warn",
            "unused-dependency": "off",
            "unused-dev-dependency": "off",
            "unused-optional-dependency": "off",
            "unused-enum-member": "off",
            "unused-class-member": "off",
            "unresolved-import": "off",
            "unlisted-dependency": "off",
            "duplicate-export": "off",
            "type-only-dependency": "off",
            "test-only-dependency": "off",
            "untested-file": "warn",
            "feature-flag": "warn",
            "stale-suppression": "off",
            "missing-suppression-reason": "warn",
            "unused-catalog-entry": "error",
            "empty-catalog-group": "error",
            "unresolved-catalog-reference": "warn"
        }"#;

    let rules: RulesConfig = serde_json::from_str(json_str).unwrap();
    assert_eq!(rules.unused_files, Severity::Off);
    assert_eq!(rules.unused_exports, Severity::Off);
    assert_eq!(rules.unused_types, Severity::Off);
    assert_eq!(rules.private_type_leaks, Severity::Warn);
    assert_eq!(rules.unused_dependencies, Severity::Off);
    assert_eq!(rules.unused_dev_dependencies, Severity::Off);
    assert_eq!(rules.unused_optional_dependencies, Severity::Off);
    assert_eq!(rules.unused_enum_members, Severity::Off);
    assert_eq!(rules.unused_class_members, Severity::Off);
    assert_eq!(rules.unresolved_imports, Severity::Off);
    assert_eq!(rules.unlisted_dependencies, Severity::Off);
    assert_eq!(rules.duplicate_exports, Severity::Off);
    assert_eq!(rules.type_only_dependencies, Severity::Off);
    assert_eq!(rules.test_only_dependencies, Severity::Off);
    assert_eq!(rules.untested_file, Severity::Warn);
    assert_eq!(rules.feature_flags, Severity::Warn);
    assert_eq!(rules.stale_suppressions, Severity::Off);
    assert_eq!(rules.require_suppression_reason, Severity::Warn);
    assert_eq!(rules.unused_catalog_entries, Severity::Error);
    assert_eq!(rules.empty_catalog_groups, Severity::Error);
    assert_eq!(rules.unresolved_catalog_references, Severity::Warn);

    let partial: PartialRulesConfig = serde_json::from_str(json_str).unwrap();
    assert_eq!(partial.unused_files, Some(Severity::Off));
    assert_eq!(partial.unused_exports, Some(Severity::Off));
    assert_eq!(partial.unused_types, Some(Severity::Off));
    assert_eq!(partial.private_type_leaks, Some(Severity::Warn));
    assert_eq!(partial.unused_dependencies, Some(Severity::Off));
    assert_eq!(partial.unused_dev_dependencies, Some(Severity::Off));
    assert_eq!(partial.unused_optional_dependencies, Some(Severity::Off));
    assert_eq!(partial.unused_enum_members, Some(Severity::Off));
    assert_eq!(partial.unused_class_members, Some(Severity::Off));
    assert_eq!(partial.unresolved_imports, Some(Severity::Off));
    assert_eq!(partial.unlisted_dependencies, Some(Severity::Off));
    assert_eq!(partial.duplicate_exports, Some(Severity::Off));
    assert_eq!(partial.type_only_dependencies, Some(Severity::Off));
    assert_eq!(partial.test_only_dependencies, Some(Severity::Off));
    assert_eq!(partial.untested_file, Some(Severity::Warn));
    assert_eq!(partial.feature_flags, Some(Severity::Warn));
    assert_eq!(partial.stale_suppressions, Some(Severity::Off));
    assert_eq!(partial.require_suppression_reason, Some(Severity::Warn));
    assert_eq!(partial.unused_catalog_entries, Some(Severity::Error));
    assert_eq!(partial.empty_catalog_groups, Some(Severity::Error));
    assert_eq!(partial.unresolved_catalog_references, Some(Severity::Warn));
}

#[test]
fn severity_from_str() {
    assert_eq!("error".parse::<Severity>().unwrap(), Severity::Error);
    assert_eq!("warn".parse::<Severity>().unwrap(), Severity::Warn);
    assert!("warning".parse::<Severity>().unwrap_err().contains("warn"));
    assert_eq!("off".parse::<Severity>().unwrap(), Severity::Off);
    assert!("none".parse::<Severity>().unwrap_err().contains("off"));
    assert!("invalid".parse::<Severity>().is_err());
}

#[test]
fn apply_partial_only_some_fields() {
    let mut rules = RulesConfig::default();
    let partial = PartialRulesConfig {
        unused_files: Some(Severity::Warn),
        unused_exports: Some(Severity::Off),
        ..Default::default()
    };
    rules.apply_partial(&partial);
    assert_eq!(rules.unused_files, Severity::Warn);
    assert_eq!(rules.unused_exports, Severity::Off);
    assert_eq!(rules.unused_types, Severity::Error);
    assert_eq!(rules.unresolved_imports, Severity::Warn);
    assert_eq!(rules.require_suppression_reason, Severity::Off);
}

#[test]
fn missing_suppression_reason_config_and_override() {
    let rules: RulesConfig = serde_json::from_str(
        r#"{
                "missing-suppression-reason": "error"
            }"#,
    )
    .unwrap();
    assert_eq!(rules.require_suppression_reason, Severity::Error);

    let partial: PartialRulesConfig = serde_json::from_str(
        r#"{
                "missing-suppression-reason": "warn"
            }"#,
    )
    .unwrap();
    assert_eq!(partial.require_suppression_reason, Some(Severity::Warn));
}

#[test]
fn complexity_rules_default_to_warn_and_deserialize() {
    let rules = RulesConfig::default();
    assert_eq!(rules.complexity_cyclomatic, Severity::Warn);
    assert_eq!(rules.complexity_cognitive, Severity::Warn);
    assert_eq!(rules.complexity_crap, Severity::Warn);
    assert_eq!(rules.complexity_file_lines, Severity::Warn);

    let partial: PartialRulesConfig = serde_json::from_str(
        r#"{ "high-crap-score": "warn", "high-cognitive-complexity": "off" }"#,
    )
    .unwrap();
    assert_eq!(partial.complexity_crap, Some(Severity::Warn));
    assert_eq!(partial.complexity_cognitive, Some(Severity::Off));
    assert_eq!(partial.complexity_cyclomatic, None);
}

#[test]
fn complexity_severity_takes_the_most_severe_contributing_rule() {
    let rules = RulesConfig {
        complexity_cyclomatic: Severity::Warn,
        complexity_cognitive: Severity::Off,
        complexity_crap: Severity::Error,
        ..RulesConfig::default()
    };
    assert_eq!(
        rules.complexity_severity(true, false, true),
        Severity::Error
    );
    assert_eq!(rules.complexity_severity(true, true, false), Severity::Warn);
    assert_eq!(rules.complexity_severity(false, true, false), Severity::Off);
    assert_eq!(
        rules.complexity_severity(true, false, false),
        Severity::Warn
    );
    assert_eq!(
        rules.complexity_severity(false, false, false),
        Severity::Off
    );
}

#[test]
fn severity_display() {
    assert_eq!(Severity::Error.to_string(), "error");
    assert_eq!(Severity::Warn.to_string(), "warn");
    assert_eq!(Severity::Off.to_string(), "off");
}

/// A `RulesConfig` with every rule at `severity`.
fn rules_all_at(severity: &str) -> RulesConfig {
    let mut value = serde_json::to_value(RulesConfig::default()).expect("RulesConfig serializes");
    for rule in value
        .as_object_mut()
        .expect("RulesConfig serializes to an object")
        .values_mut()
    {
        *rule = severity.into();
    }
    serde_json::from_value(value).expect("RulesConfig deserializes")
}

/// The rule names whose severity is not `severity`.
fn rules_not_at(rules: &RulesConfig, severity: &str) -> Vec<String> {
    let value = serde_json::to_value(rules).expect("RulesConfig serializes");
    value
        .as_object()
        .expect("RulesConfig serializes to an object")
        .iter()
        .filter(|(_, rule)| rule.as_str() != Some(severity))
        .map(|(name, _)| name.clone())
        .collect()
}

fn every_rule_off() -> PartialRulesConfig {
    PartialRulesConfig {
        sink_group: None,
        unused_files: Some(Severity::Off),
        unused_exports: Some(Severity::Off),
        unused_types: Some(Severity::Off),
        private_type_leaks: Some(Severity::Off),
        unused_dependencies: Some(Severity::Off),
        unused_dev_dependencies: Some(Severity::Off),
        unused_optional_dependencies: Some(Severity::Off),
        unused_enum_members: Some(Severity::Off),
        unused_class_members: Some(Severity::Off),
        unused_namespace_members: Some(Severity::Off),
        unused_protected_class_members: Some(Severity::Off),
        unused_frozen_object_members: Some(Severity::Off),
        namespace_escapes: Some(Severity::Off),
        test_only_exports: Some(Severity::Off),
        test_only_files: Some(Severity::Off),
        unconsumed_workspace_exports: Some(Severity::Off),
        unused_package_imports: Some(Severity::Off),
        missing_package_targets: Some(Severity::Off),
        low_signal_tests: Some(Severity::Off),
        missing_unique_constraints: Some(Severity::Off),
        unused_store_members: Some(Severity::Off),
        unprovided_injects: Some(Severity::Off),
        writes_outside_transaction: Some(Severity::Off),
        unrendered_components: Some(Severity::Off),
        unused_component_props: Some(Severity::Off),
        absent_component_props: Some(Severity::Off),
        constant_parameters: Some(Severity::Off),
        unused_return_keys: Some(Severity::Off),
        unused_argument_keys: Some(Severity::Off),
        absent_component_slots: Some(Severity::Off),
        absent_component_listeners: Some(Severity::Off),
        unused_component_emits: Some(Severity::Off),
        unused_component_inputs: Some(Severity::Off),
        unused_component_outputs: Some(Severity::Off),
        unused_svelte_events: Some(Severity::Off),
        unused_effect_layers: Some(Severity::Off),
        unused_tagged_errors: Some(Severity::Off),
        unproduced_catch_tags: Some(Severity::Off),
        unused_server_actions: Some(Severity::Off),
        unused_load_data_keys: Some(Severity::Off),
        prop_drilling: Some(Severity::Off),
        thin_wrapper: Some(Severity::Off),
        duplicate_prop_shape: Some(Severity::Off),
        css_token_drift: Some(Severity::Off),
        css_duplicate_block: Some(Severity::Off),
        css_selector_complexity: Some(Severity::Off),
        css_dead_surface: Some(Severity::Off),
        css_broken_reference: Some(Severity::Off),
        complexity_cyclomatic: Some(Severity::Off),
        complexity_cognitive: Some(Severity::Off),
        complexity_crap: Some(Severity::Off),
        complexity_file_lines: Some(Severity::Off),
        unresolved_imports: Some(Severity::Off),
        unlisted_dependencies: Some(Severity::Off),
        unlisted_binaries: Some(Severity::Off),
        duplicate_exports: Some(Severity::Off),
        duplicate_export_aliases: Some(Severity::Off),
        type_only_dependencies: Some(Severity::Off),
        test_only_dependencies: Some(Severity::Off),
        dev_dependencies_in_production: Some(Severity::Off),
        circular_dependencies: Some(Severity::Off),
        re_export_cycle: Some(Severity::Off),
        package_cycle: Some(Severity::Off),
        boundary_violation: Some(Severity::Off),
        boundary_coverage: Some(Severity::Off),
        boundary_call_violation: Some(Severity::Off),
        untested_file: Some(Severity::Off),
        feature_flags: Some(Severity::Off),
        stale_suppressions: Some(Severity::Off),
        code_duplication: Some(Severity::Off),
        invalid_suppression_marker: Some(Severity::Off),
        invalid_threshold_override: Some(Severity::Off),
        require_suppression_reason: Some(Severity::Off),
        unused_catalog_entries: Some(Severity::Off),
        empty_catalog_groups: Some(Severity::Off),
        unresolved_catalog_references: Some(Severity::Off),
        unused_dependency_overrides: Some(Severity::Off),
        misconfigured_dependency_overrides: Some(Severity::Off),
        security: crate::config::SecurityLevels::default(),
        untested_export: Some(Severity::Off),
        policy_violation: Some(Severity::Off),
        invalid_client_export: Some(Severity::Off),
        mixed_client_server_barrel: Some(Severity::Off),
        misplaced_directive: Some(Severity::Off),
        route_collision: Some(Severity::Off),
        dynamic_segment_name_conflict: Some(Severity::Off),
        deprecated_exports_in_use: Some(Severity::Off),
        weakened_tests: Some(Severity::Off),
        added_suppression: Some(Severity::Off),
        test_only_branch: Some(Severity::Off),
        diverged_clone_sibling: Some(Severity::Off),
        introduced_clone_group: Some(Severity::Off),
        added_dependency: Some(Severity::Off),
        dropped_mapped_column: Some(Severity::Off),
    }
}

#[test]
fn apply_partial_all_fields_set() {
    // Every rule starts at `error`, so a field that `apply_partial` misses
    // stays `error` also for a rule that defaults to `off`.
    let mut rules = rules_all_at("error");
    assert!(rules_not_at(&rules, "error").is_empty());
    rules.apply_partial(&every_rule_off());
    assert_eq!(rules_not_at(&rules, "off"), Vec::<String>::new());
}

#[test]
fn diff_risk_rules_default_and_parse_from_kebab_keys() {
    let rules = RulesConfig::default();
    assert_eq!(rules.weakened_tests, Severity::Warn);
    assert_eq!(rules.added_suppression, Severity::Warn);
    assert_eq!(rules.test_only_branch, Severity::Warn);
    assert_eq!(rules.diverged_clone_sibling, Severity::Off);
    assert_eq!(rules.introduced_clone_group, Severity::Warn);
    assert_eq!(rules.added_dependency, Severity::Off);

    let json = r#"{"weakened-test": "error", "added-dependency": "warn"}"#;
    let partial: PartialRulesConfig = serde_json::from_str(json).expect("partial rules");
    let mut merged = RulesConfig::default();
    merged.apply_partial(&partial);
    assert_eq!(merged.weakened_tests, Severity::Error);
    assert_eq!(merged.added_dependency, Severity::Warn);
    assert_eq!(merged.added_suppression, Severity::Warn);
    assert_eq!(
        merged.severity_for_kind(Rule::WeakenedTest),
        Severity::Error
    );
    assert_eq!(
        merged.severity_for_kind(Rule::AddedDependency),
        Severity::Warn
    );
}

#[test]
fn severity_from_str_invalid_returns_error() {
    let result = "critical".parse::<Severity>();
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(
        err.contains("unknown severity"),
        "Expected descriptive error, got: {err}"
    );
}

#[test]
fn rule_schemas_accept_codes_and_groups() {
    let schema = crate::FallowConfig::json_schema();
    for section in ["RulesConfig", "PartialRulesConfig"] {
        let rules = &schema["$defs"][section];
        assert_eq!(rules["additionalProperties"], false, "{section}");
        let properties = rules["properties"].as_object().unwrap();
        assert_eq!(properties.len(), KNOWN_RULE_NAMES.len(), "{section}");
        for name in KNOWN_RULE_NAMES {
            assert!(properties.contains_key(*name), "{section} omits {name}");
        }
    }
}

#[test]
fn known_rule_names_has_no_duplicates() {
    let mut sorted: Vec<&str> = KNOWN_RULE_NAMES.to_vec();
    sorted.sort_unstable();
    let original_len = sorted.len();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        original_len,
        "KNOWN_RULE_NAMES contains a duplicate"
    );
}

#[test]
fn retired_rule_keys_are_errors_with_valid_replacements() {
    for &(old, code) in RETIRED_RULE_KEYS {
        let value = serde_json::json!({old: "off"});
        assert!(
            serde_json::from_value::<RulesConfig>(value.clone()).is_err(),
            "{old}"
        );
        assert!(
            serde_json::from_value::<PartialRulesConfig>(value.clone()).is_err(),
            "{old}"
        );
        assert_eq!(
            find_unknown_rule_keys(&value, "rules")[0].suggestion,
            Some(code)
        );
        assert!(KNOWN_RULE_NAMES.contains(&code), "{code}");
    }
}

#[test]
fn every_known_rule_name_round_trips_through_partial() {
    for &name in KNOWN_RULE_NAMES {
        let json = format!(r#"{{"{name}": "warn"}}"#);
        if let Some(members) = fallow_types::rules::rule_group(name) {
            let mut value = serde_json::from_str(&json).unwrap();
            expand_groups(&mut value);
            let _: PartialRulesConfig = serde_json::from_value(value.clone()).unwrap();
            for rule in members.iter() {
                assert_eq!(
                    value.get(rule.descriptor().code).is_some(),
                    !rule.requires_explicit_enable()
                );
            }
            continue;
        }
        let partial: PartialRulesConfig = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("'{name}' should deserialize: {e}"));

        let serialized = serde_json::to_value(&partial).unwrap();
        let map = serialized.as_object().unwrap();
        assert_eq!(map[name], "warn");
        assert_eq!(
            map.len(),
            1,
            "'{name}' should resolve to exactly one field, got: {map:?}"
        );
    }
}

#[test]
fn known_rule_names_covers_every_struct_field() {
    let json = serde_json::to_value(RulesConfig::default()).unwrap();
    let obj = json.as_object().unwrap();
    for key in obj.keys() {
        assert!(
            KNOWN_RULE_NAMES.contains(&key.as_str()),
            "field '{key}' is serialized but missing from KNOWN_RULE_NAMES"
        );
    }
}

#[test]
fn closest_known_rule_name_suggests_for_obvious_typo() {
    assert_eq!(closest_known_rule_name("unsued-file"), Some("unused-file"));
    assert_eq!(
        closest_known_rule_name("circular-dependnecy"),
        Some("circular-dependency")
    );
    assert_eq!(closest_known_rule_name("unused-dep"), Some("unused-deps"));
}

#[test]
fn closest_known_rule_name_returns_none_for_exact_match() {
    assert_eq!(closest_known_rule_name("unused-file"), None);
}

#[test]
fn find_unknown_rule_keys_flags_typo() {
    let v = serde_json::json!({
        "unsued-file": "warn",
        "unused-export": "off",
    });
    let unknown = find_unknown_rule_keys(&v, "rules");
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].key, "unsued-file");
    assert_eq!(unknown[0].context, "rules");
    assert_eq!(unknown[0].suggestion, Some("unused-file"));
}

#[test]
fn find_unknown_rule_keys_carries_context() {
    let v = serde_json::json!({ "unsued-file": "warn" });
    let unknown = find_unknown_rule_keys(&v, "overrides[2].rules");
    assert_eq!(unknown[0].context, "overrides[2].rules");
}

#[test]
fn find_unknown_rule_keys_empty_when_not_object() {
    let v = serde_json::json!(null);
    assert!(find_unknown_rule_keys(&v, "rules").is_empty());

    let v = serde_json::json!([1, 2, 3]);
    assert!(find_unknown_rule_keys(&v, "rules").is_empty());
}

#[test]
fn find_unknown_rule_keys_no_suggestion_for_novel_name() {
    let v = serde_json::json!({ "totally-fabricated-rule": "warn" });
    let unknown = find_unknown_rule_keys(&v, "rules");
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].suggestion, None);
}

#[test]
fn partial_rules_all_fields_json() {
    let json = r#"{
            "unused-file": "error",
            "unused-export": "warn",
            "unused-type": "off",
            "unused-dependency": "error",
            "unused-dev-dependency": "warn",
            "unused-optional-dependency": "off",
            "unused-enum-member": "error",
            "unused-class-member": "warn",
            "unresolved-import": "off",
            "unlisted-dependency": "error",
            "duplicate-export": "warn",
            "type-only-dependency": "off",
            "test-only-dependency": "error",
            "circular-dependency": "warn",
            "boundary-violation": "off",
            "untested-file": "warn",
            "feature-flag": "error",
            "stale-suppression": "off"
        }"#;
    let partial: PartialRulesConfig = serde_json::from_str(json).unwrap();
    assert_eq!(partial.unused_files, Some(Severity::Error));
    assert_eq!(partial.unused_exports, Some(Severity::Warn));
    assert_eq!(partial.unused_types, Some(Severity::Off));
    assert_eq!(partial.unused_dependencies, Some(Severity::Error));
    assert_eq!(partial.unused_dev_dependencies, Some(Severity::Warn));
    assert_eq!(partial.unused_optional_dependencies, Some(Severity::Off));
    assert_eq!(partial.unused_enum_members, Some(Severity::Error));
    assert_eq!(partial.unused_class_members, Some(Severity::Warn));
    assert_eq!(partial.unresolved_imports, Some(Severity::Off));
    assert_eq!(partial.unlisted_dependencies, Some(Severity::Error));
    assert_eq!(partial.duplicate_exports, Some(Severity::Warn));
    assert_eq!(partial.type_only_dependencies, Some(Severity::Off));
    assert_eq!(partial.test_only_dependencies, Some(Severity::Error));
    assert_eq!(partial.circular_dependencies, Some(Severity::Warn));
    assert_eq!(partial.boundary_violation, Some(Severity::Off));
    assert_eq!(partial.untested_file, Some(Severity::Warn));
    assert_eq!(partial.feature_flags, Some(Severity::Error));
    assert_eq!(partial.stale_suppressions, Some(Severity::Off));
}

#[test]
fn rules_config_json_wire_names_and_roundtrip() {
    let rules = RulesConfig {
        unused_files: Severity::Warn,
        unused_exports: Severity::Off,
        type_only_dependencies: Severity::Error,
        ..RulesConfig::default()
    };
    let value = serde_json::to_value(&rules).unwrap();
    assert_eq!(value["unused-file"], "warn");
    assert_eq!(value["unused-export"], "off");
    assert_eq!(value["type-only-dependency"], "error");
    assert_eq!(value["unused-dependency"], "error");

    let restored: RulesConfig = serde_json::from_value(value).unwrap();
    assert_eq!(restored.unused_files, Severity::Warn);
    assert_eq!(restored.unused_exports, Severity::Off);
    assert_eq!(restored.type_only_dependencies, Severity::Error);
    assert_eq!(restored.unused_dependencies, Severity::Error);
}

/// The cap changes exactly the kinds of the list and no other rule.
#[test]
fn cap_semantic_refinable_lowers_only_listed_error_rules() {
    let mut all_error = RulesConfig {
        unused_class_members: Severity::Error,
        private_type_leaks: Severity::Error,
        test_only_exports: Severity::Error,
        ..RulesConfig::default()
    };
    let mut capped = all_error.clone();
    for kind in SEMANTIC_REFINABLE_KINDS {
        assert_eq!(all_error.severity_for_kind(kind), Severity::Error);
    }
    capped.cap_semantic_refinable_at_warn();
    for kind in SEMANTIC_REFINABLE_KINDS {
        assert_eq!(capped.severity_for_kind(kind), Severity::Warn, "{kind:?}");
    }
    capped.unused_exports = Severity::Error;
    capped.unused_types = Severity::Error;
    capped.unused_class_members = Severity::Error;
    capped.test_only_exports = all_error.test_only_exports;
    capped.private_type_leaks = all_error.private_type_leaks;
    assert_eq!(
        serde_json::to_value(&capped).unwrap(),
        serde_json::to_value(&all_error).unwrap(),
        "the cap must leave every other rule unchanged"
    );

    all_error.unused_types = Severity::Off;
    all_error.cap_semantic_refinable_at_warn();
    assert_eq!(all_error.unused_types, Severity::Off);
}

#[test]
fn cap_semantic_refinable_lowers_partial_overrides() {
    let mut partial = PartialRulesConfig {
        unused_class_members: Some(Severity::Error),
        unused_exports: Some(Severity::Off),
        unused_files: Some(Severity::Error),
        private_type_leaks: Some(Severity::Error),
        test_only_exports: Some(Severity::Error),
        ..PartialRulesConfig::default()
    };
    partial.cap_semantic_refinable_at_warn();
    assert_eq!(partial.test_only_exports, Some(Severity::Warn));
    assert_eq!(partial.unused_class_members, Some(Severity::Warn));
    assert_eq!(partial.private_type_leaks, Some(Severity::Warn));
    assert_eq!(partial.unused_exports, Some(Severity::Off));
    assert_eq!(partial.unused_types, None);
    assert_eq!(partial.unused_files, Some(Severity::Error));
}

/// The type-aware pass removes each private-type-leak candidate that the
/// checker does not confirm, so these findings are refinable too. The
/// symbol-use query does not cover them.
#[test]
fn private_type_leaks_are_refinable_but_not_symbol_use() {
    assert!(SEMANTIC_REFINABLE_KINDS.contains(&Rule::PrivateTypeLeak));
    assert!(!SYMBOL_USE_REFINABLE_KINDS.contains(&Rule::PrivateTypeLeak));
    for kind in SYMBOL_USE_REFINABLE_KINDS {
        assert!(SEMANTIC_REFINABLE_KINDS.contains(&kind), "{kind:?}");
    }
    let only_leaks = RulesConfig {
        unused_exports: Severity::Off,
        unused_types: Severity::Off,
        unused_class_members: Severity::Off,
        test_only_exports: Severity::Off,
        private_type_leaks: Severity::Error,
        ..RulesConfig::default()
    };
    assert!(!any_symbol_use_rule_active(&only_leaks));
    let only_test_only = RulesConfig {
        test_only_exports: Severity::Warn,
        ..only_leaks
    };
    assert!(any_symbol_use_rule_active(&only_test_only));
}

#[test]
fn reads_call_facts_tracks_low_signal_no_production_reach() {
    use std::path::PathBuf;

    let root = PathBuf::from("/project");
    let default_cfg = crate::FallowConfig::default().resolve(
        root.clone(),
        crate::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!default_cfg.reads_call_facts());

    let mut enabled = crate::FallowConfig::default();
    enabled.rules.low_signal_tests = Severity::Warn;
    enabled.rules.low_signal_tests_configured = true;
    let resolved_enabled = enabled.clone().resolve(
        root.clone(),
        crate::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved_enabled.reads_call_facts());

    let mut prod_enabled = enabled.clone();
    prod_enabled.production = crate::ProductionConfig::Global(true);
    let resolved_prod = prod_enabled.resolve(
        root.clone(),
        crate::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!resolved_prod.reads_call_facts());

    let mut smoke_only = enabled;
    smoke_only.low_signal_tests.categories = Some(vec!["smoke".to_string()]);
    let resolved_smoke_only = smoke_only.resolve(
        root.clone(),
        crate::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!resolved_smoke_only.reads_call_facts());

    let mut override_enabled = crate::FallowConfig::default();
    override_enabled.overrides.push(crate::ConfigOverride {
        files: vec!["src/**/*.test.ts".to_string()],
        rules: PartialRulesConfig {
            low_signal_tests: Some(Severity::Warn),
            ..PartialRulesConfig::default()
        },
    });
    let resolved_override =
        override_enabled.resolve(root, crate::OutputFormat::Human, 1, true, true, None);
    assert!(resolved_override.reads_call_facts());
}
