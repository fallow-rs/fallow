//! Issue #317: ignoreExports must also gate namespace-barrel duplicate exports.

use fallow_config::{
    FallowConfig, IgnoreExportRule, IgnoreExportsUsedInFileConfig, OutputFormat, RulesConfig,
};

use crate::common::fixture_path;

fn make_config(
    root: std::path::PathBuf,
    ignore_exports: Vec<IgnoreExportRule>,
) -> fallow_config::ResolvedConfig {
    FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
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
        ignore_exports,
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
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
    .resolve(root, OutputFormat::Human, 4, true, true, None)
}

#[test]
fn duplicate_exports_flagged_without_ignore_exports() {
    let root = fixture_path("issue-317-namespace-barrel-ignore-exports");
    let config = make_config(root, vec![]);
    let results = crate::run(&config).expect("analysis should succeed");

    let dupe_names: Vec<&str> = results
        .duplicate_exports
        .iter()
        .map(|d| d.export.export_name.as_str())
        .collect();
    assert!(
        dupe_names.contains(&"Root"),
        "without ignoreExports, Root should surface as duplicate. got: {dupe_names:?}"
    );
    assert!(
        dupe_names.contains(&"Content"),
        "without ignoreExports, Content should surface as duplicate. got: {dupe_names:?}"
    );
    assert!(
        dupe_names.contains(&"Trigger"),
        "without ignoreExports, Trigger should surface as duplicate. got: {dupe_names:?}"
    );
}

#[test]
fn ignore_exports_wildcard_clears_duplicate_exports() {
    let root = fixture_path("issue-317-namespace-barrel-ignore-exports");
    let config = make_config(
        root,
        vec![IgnoreExportRule {
            file: "**/components/ui/**".to_owned(),
            exports: vec!["*".to_owned()],
        }],
    );
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.duplicate_exports.is_empty(),
        "wildcard ignoreExports on the barrel glob must clear all groups, got: {:?}",
        results
            .duplicate_exports
            .iter()
            .map(|d| &d.export.export_name)
            .collect::<Vec<_>>()
    );
}

#[test]
fn ignore_exports_named_clears_only_listed_names() {
    let root = fixture_path("issue-317-namespace-barrel-ignore-exports");
    let config = make_config(
        root,
        vec![IgnoreExportRule {
            file: "**/components/ui/**".to_owned(),
            exports: vec!["Root".to_owned()],
        }],
    );
    let results = crate::run(&config).expect("analysis should succeed");

    let dupe_names: Vec<&str> = results
        .duplicate_exports
        .iter()
        .map(|d| d.export.export_name.as_str())
        .collect();
    assert!(
        !dupe_names.contains(&"Root"),
        "Root listed in ignoreExports must not surface, got: {dupe_names:?}"
    );
    assert!(
        dupe_names.contains(&"Content"),
        "Content not in the ignore list must still surface, got: {dupe_names:?}"
    );
    assert!(
        dupe_names.contains(&"Trigger"),
        "Trigger not in the ignore list must still surface, got: {dupe_names:?}"
    );
}
