use super::common::{create_config, fixture_path};
use fallow_config::{FallowConfig, OutputFormat, RulesConfig};

#[test]
fn rules_off_disables_unused_files() {
    let root = fixture_path("detect-config");
    let mut config = create_config(root);
    config.rules.unused_files = fallow_config::Severity::Off;
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unused_files.is_empty(),
        "unused files should be empty when rule is off"
    );
}

#[test]
fn rules_off_disables_unused_exports() {
    let root = fixture_path("detect-config");
    let mut config = create_config(root);
    config.rules.unused_exports = fallow_config::Severity::Off;
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unused_exports.is_empty(),
        "unused exports should be empty when rule is off"
    );
}

#[test]
fn rules_off_disables_unused_types() {
    let root = fixture_path("detect-config");
    let mut config = create_config(root);
    config.rules.unused_types = fallow_config::Severity::Off;
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unused_types.is_empty(),
        "unused types should be empty when rule is off"
    );
}

#[test]
fn rules_off_disables_unused_dependencies() {
    let root = fixture_path("detect-config");
    let mut config = create_config(root);
    config.rules.unused_dependencies = fallow_config::Severity::Off;
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unused_dependencies.is_empty(),
        "unused dependencies should be empty when rule is off"
    );
}

#[test]
fn rules_off_disables_duplicate_exports() {
    let root = fixture_path("duplicate-exports");
    let mut config = create_config(root);
    config.rules.duplicate_exports = fallow_config::Severity::Off;
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.duplicate_exports.is_empty(),
        "duplicate exports should be empty when rule is off"
    );
}

#[test]
fn ignore_exports_wildcard() {
    let root = fixture_path("ignore-exports");
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![fallow_config::IgnoreExportRule {
            file: "src/utils.ts".to_string(),
            exports: vec!["*".to_string()],
        }],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
        low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
        duplication: fallow_config::DuplicationConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: fallow_config::HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: fallow_config::BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
        dynamically_loaded: vec![],
        contract_consumers: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: fallow_config::FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: fallow_config::ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        paths: fallow_config::ConfigPaths::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
        production_sources: fallow_config::ProductionSources::default(),
        code: None,
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);

    let results = crate::run(&config).expect("analysis should succeed");

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    assert!(
        !unused_export_names.contains(&"ignored"),
        "ignored should not appear when wildcard ignore is set"
    );
    assert!(
        !unused_export_names.contains(&"notIgnored"),
        "notIgnored should also be ignored by wildcard"
    );
}

#[test]
fn ignore_exports_specific() {
    let root = fixture_path("ignore-exports");
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![fallow_config::IgnoreExportRule {
            file: "src/utils.ts".to_string(),
            exports: vec!["ignored".to_string()],
        }],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
        low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
        duplication: fallow_config::DuplicationConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: fallow_config::HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: fallow_config::BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
        dynamically_loaded: vec![],
        contract_consumers: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: fallow_config::FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: fallow_config::ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        paths: fallow_config::ConfigPaths::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
        production_sources: fallow_config::ProductionSources::default(),
        code: None,
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);

    let results = crate::run(&config).expect("analysis should succeed");

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    assert!(
        !unused_export_names.contains(&"ignored"),
        "ignored should not appear when specifically ignored"
    );
    assert!(
        unused_export_names.contains(&"notIgnored"),
        "notIgnored should still be reported, found: {unused_export_names:?}"
    );
}

#[test]
fn exports_used_only_in_file_are_reported_by_default() {
    let root = fixture_path("ignore-exports-used-in-file");
    let config = create_config(root);

    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results
            .unused_exports
            .iter()
            .any(|e| e.export.export_name == "usedOnlyHere"),
        "same-file references should not suppress unused exports by default"
    );
    assert!(
        results
            .unused_types
            .iter()
            .any(|e| e.export.export_name == "LocallyUsedType"),
        "same-file references should not suppress unused types by default"
    );
}

#[test]
fn ignore_exports_used_in_file_boolean_suppresses_local_references() {
    let root = fixture_path("ignore-exports-used-in-file");
    let mut config = create_config(root);
    config.ignore_exports_used_in_file = true.into();

    let results = crate::run(&config).expect("analysis should succeed");

    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        !unused_export_names.contains(&"usedOnlyHere"),
        "usedOnlyHere is referenced by publicApi and should be suppressed"
    );
    assert!(
        unused_export_names.contains(&"completelyUnused"),
        "completelyUnused has no references and should still be reported"
    );

    let unused_type_names: Vec<&str> = results
        .unused_types
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();
    assert!(
        !unused_type_names.contains(&"LocallyUsedType"),
        "LocallyUsedType is referenced by LocalConsumer and should be suppressed"
    );
    assert!(
        unused_type_names.contains(&"DeadType"),
        "DeadType has no references and should still be reported"
    );
}

#[test]
fn ignore_exports_used_in_file_kind_form_can_target_types_only() {
    let root = fixture_path("ignore-exports-used-in-file");
    let mut config = create_config(root);
    config.ignore_exports_used_in_file = fallow_config::IgnoreExportsUsedInFileByKind {
        type_: true,
        ..Default::default()
    }
    .into();

    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results
            .unused_exports
            .iter()
            .any(|e| e.export.export_name == "usedOnlyHere"),
        "kind form should not suppress value exports"
    );
    assert!(
        !results
            .unused_types
            .iter()
            .any(|e| e.export.export_name == "LocallyUsedType"),
        "kind form should suppress type exports referenced in the same file"
    );
}

#[test]
fn ignore_exports_used_in_file_separates_unused_and_test_only_exports() {
    let root = fixture_path("ignore-exports-used-in-file");
    let mut config = create_config(root);
    config.rules.test_only_exports = fallow_config::Severity::Error;

    for (policy, report_unused, report_tested) in [
        (r#"{"testOnlyExports":true}"#, true, false),
        (r#"{"unusedExports":true}"#, false, true),
        ("true", false, false),
        ("false", true, true),
    ] {
        config.ignore_exports_used_in_file = serde_json::from_str(policy).unwrap();
        let results = crate::run(&config).unwrap();
        let unused = results
            .unused_exports
            .iter()
            .any(|e| e.export.export_name == "usedOnlyHere");
        let test_only = |name: &str| {
            results
                .test_only_exports
                .iter()
                .any(|e| e.export.export_name == name)
        };
        assert_eq!(unused, report_unused, "{policy}");
        assert_eq!(test_only("usedHereAndInTests"), report_tested, "{policy}");
        assert!(test_only("usedOnlyInTests"), "{policy}");
    }
}

/// Issue #3347: a type used by a Vue compiler macro in the same SFC is a
/// same-file use.
#[test]
fn ignore_exports_used_in_file_covers_vue_sfc_macro_type_arguments() {
    let root = fixture_path("ignore-exports-used-in-file-vue");
    let mut config = create_config(root);
    config.ignore_exports_used_in_file = true.into();

    let results = crate::run(&config).expect("analysis should succeed");
    let unused_type_names: Vec<&str> = results
        .unused_types
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    for name in [
        "ComponentProps",
        "ComponentEmits",
        "ModelValue",
        "ComponentSlots",
        "DefaultedProps",
        "SplitProps",
    ] {
        assert!(
            !unused_type_names.contains(&name),
            "{name} is used by a macro in the same SFC, found: {unused_type_names:?}"
        );
    }
    assert!(
        unused_type_names.contains(&"DeadProps"),
        "DeadProps has no same-file use and must still be reported, found: {unused_type_names:?}"
    );
}

#[test]
fn ignore_exports_used_in_file_does_not_suppress_export_specifier_self_references() {
    let root = fixture_path("ignore-exports-used-in-file");
    let mut config = create_config(root);
    config.ignore_exports_used_in_file = true.into();

    let results = crate::run(&config).expect("analysis should succeed");
    let unused_export_names: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|e| e.export.export_name.as_str())
        .collect();

    assert!(
        unused_export_names.contains(&"specifierOnlyExport"),
        "export {{ specifierOnlyExport }} must still be flagged \
         when no real same-file use exists, found: {unused_export_names:?}"
    );
    assert!(
        unused_export_names.contains(&"aliasedSpecifierExportAlias"),
        "export {{ x as y }} must still be flagged when no real same-file \
         use exists, found: {unused_export_names:?}"
    );
    assert!(
        unused_export_names.contains(&"default"),
        "export default <identifier> must still be flagged when no real \
         same-file use exists, found: {unused_export_names:?}"
    );
}

#[test]
fn ignore_dependencies_config() {
    let root = fixture_path("basic-project");
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec!["unused-dep".to_string()],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
        low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
        duplication: fallow_config::DuplicationConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: fallow_config::HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: fallow_config::BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
        dynamically_loaded: vec![],
        contract_consumers: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: fallow_config::FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: fallow_config::ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        paths: fallow_config::ConfigPaths::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
        production_sources: fallow_config::ProductionSources::default(),
        code: None,
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);

    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        !results
            .unused_dependencies
            .iter()
            .any(|d| d.dep.package_name == "unused-dep"),
        "unused-dep should be ignored"
    );
}
