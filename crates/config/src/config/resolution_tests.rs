use super::*;
use crate::CacheConfig;
use crate::config::boundaries::BoundaryConfig;
use crate::config::health::HealthConfig;

#[test]
fn mutation_section_reaches_resolved_config_and_leaves_the_detection_digest() {
    let resolve = |json: &str| {
        let authored: FallowConfig = serde_json::from_str(json).expect("config deserializes");
        authored.resolve(
            PathBuf::from("/project"),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    };
    let plain = resolve("{}");
    let with_mutation = resolve(r#"{"mutation":{"minScore":75,"operators":["removed-call"]}}"#);
    assert_eq!(with_mutation.mutation.min_score, Some(75.0));
    assert_eq!(
        with_mutation.mutation.operators,
        Some(vec![crate::MutationOperatorName::RemovedCall])
    );
    assert_eq!(
        plain.detection_config_digest,
        with_mutation.detection_config_digest
    );
    let detecting = resolve(r#"{"ignorePatterns":["gen/**"]}"#);
    assert_ne!(
        plain.detection_config_digest,
        detecting.detection_config_digest
    );
}

/// A single `*` in a config path glob stays within one path segment.
/// Only `**` crosses directories.
#[test]
fn single_star_stays_within_one_segment_in_config_path_globs() {
    let authored: FallowConfig = serde_json::from_str(
            r#"{
                "ignorePatterns": ["gen/*.ts"],
                "ignoreFindings": ["legacy/*.ts"],
                "overrides": [{ "files": ["old/*.ts"], "rules": { "unused-file": "off" } }],
                "ignoreExports": [{ "file": "api/*.ts", "exports": ["*"] }],
                "ignoreCatalogReferences": [{ "package": "react", "consumer": "apps/*/package.json" }],
                "boundaries": {
                    "zones": [{ "name": "ui", "patterns": ["ui/*.ts"] }],
                    "coverage": { "allowUnmatched": ["scripts/*.ts"] }
                }
            }"#,
        )
        .expect("config deserializes");
    let resolved = authored.resolve(
        PathBuf::from("/project"),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    );

    assert!(resolved.ignore_patterns.is_match("gen/a.ts"));
    assert!(!resolved.ignore_patterns.is_match("gen/deep/a.ts"));

    assert!(resolved.ignore_findings.is_ignored("legacy/a.ts"));
    assert!(!resolved.ignore_findings.is_ignored("legacy/deep/a.ts"));

    let off = |path: &str| {
        resolved
            .resolve_rules_for_path(Path::new(path))
            .unused_files
            == Severity::Off
    };
    assert!(off("/project/old/a.ts"));
    assert!(!off("/project/old/deep/a.ts"));

    let export_rule = &resolved.compiled_ignore_exports[0].matcher;
    assert!(export_rule.is_match("api/a.ts"));
    assert!(!export_rule.is_match("api/deep/a.ts"));

    let catalog_rule = &resolved.compiled_ignore_catalog_references[0];
    assert!(catalog_rule.matches("react", "default", "apps/web/package.json"));
    assert!(!catalog_rule.matches("react", "default", "apps/web/nested/package.json"));

    assert_eq!(resolved.boundaries.classify_zone("ui/a.ts"), Some("ui"));
    assert_eq!(resolved.boundaries.classify_zone("ui/deep/a.ts"), None);

    let allow_unmatched = &resolved.boundaries.coverage.allow_unmatched[0];
    assert!(allow_unmatched.is_match("scripts/a.ts"));
    assert!(!allow_unmatched.is_match("scripts/deep/a.ts"));
}

#[test]
fn workspace_patterns_reach_resolved_config() {
    let authored: FallowConfig =
        serde_json::from_str(r#"{"workspaces":{"patterns":["apps/*/*"]}}"#)
            .expect("workspace patterns deserialize");
    let resolved = authored.resolve(
        PathBuf::from("/project"),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    );

    assert_eq!(resolved.workspace_patterns, vec!["apps/*/*".to_string()]);
}

#[test]
fn workspace_changed_since_reaches_resolved_config() {
    let authored: FallowConfig = serde_json::from_str(
            r#"{"workspaces":{"changedSince":{"packages/web":"main","packages/legacy":"release/2024.10"}}}"#,
        )
        .expect("workspace baselines deserialize");
    let resolved = authored.resolve(
        PathBuf::from("/project"),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    );

    assert_eq!(resolved.workspace_changed_since.len(), 2);
    assert_eq!(resolved.workspace_changed_since["packages/web"], "main");
    assert_eq!(
        resolved.workspace_changed_since["packages/legacy"],
        "release/2024.10"
    );
}

#[test]
fn cache_config_hash_keys_on_user_flag_patterns() {
    let builtin = cache_config_hash(&[], &FlagsConfig::default());
    let with_pattern = |function: &str| FlagsConfig {
        sdk_patterns: vec![super::super::flags::SdkPattern {
            function: function.to_string(),
            name_arg: 0,
            provider: None,
        }],
        ..FlagsConfig::default()
    };

    assert_eq!(
        builtin,
        xxhash_rust::xxh3::Xxh3::new().digest(),
        "a config without flag patterns keeps the plugin-only hash"
    );
    assert_ne!(builtin, cache_config_hash(&[], &with_pattern("isOn")));
    assert_ne!(
        cache_config_hash(&[], &with_pattern("isOn")),
        cache_config_hash(&[], &with_pattern("isOff"))
    );
    assert_ne!(
        builtin,
        cache_config_hash(
            &[],
            &FlagsConfig {
                config_object_heuristics: true,
                ..FlagsConfig::default()
            }
        )
    );
    assert_ne!(
        builtin,
        cache_config_hash(
            &[],
            &FlagsConfig {
                env_prefixes: vec!["MYAPP_".to_string()],
                ..FlagsConfig::default()
            }
        )
    );
}

#[test]
fn resolve_rules_for_path_no_overrides() {
    let config = FallowConfig {
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: crate::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: crate::UnusedComponentPropsConfig::default(),
        duplication: DuplicationConfig::default(),
        similar_code: SimilarCodeConfig::default(),
        mutation: MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        overrides: vec![],
        type_aware: crate::TypeAwareConfig::default(),
        audit: crate::config::AuditConfig::default(),
        baselines: crate::config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: SecurityConfig::default(),
        fix: crate::config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: CacheConfig::default(),
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let rules = resolved.resolve_rules_for_path(Path::new("/project/src/foo.ts"));
    assert_eq!(rules.unused_files, Severity::Warn);
}

#[test]
fn resolve_rules_for_path_with_matching_override() {
    let config = FallowConfig {
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: crate::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: crate::UnusedComponentPropsConfig::default(),
        duplication: DuplicationConfig::default(),
        similar_code: SimilarCodeConfig::default(),
        mutation: MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        overrides: vec![ConfigOverride {
            files: vec!["**/*.test.ts".to_string()],
            rules: PartialRulesConfig {
                unused_exports: Some(Severity::Off),
                ..Default::default()
            },
        }],
        type_aware: crate::TypeAwareConfig::default(),
        audit: crate::config::AuditConfig::default(),
        baselines: crate::config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: SecurityConfig::default(),
        fix: crate::config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: CacheConfig::default(),
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let test_rules = resolved.resolve_rules_for_path(Path::new("/project/src/utils.test.ts"));
    assert_eq!(test_rules.unused_exports, Severity::Off);
    assert_eq!(test_rules.unused_files, Severity::Warn); // not overridden

    let src_rules = resolved.resolve_rules_for_path(Path::new("/project/src/utils.ts"));
    assert_eq!(src_rules.unused_exports, Severity::Error);
}

#[test]
fn override_severity_for_path_tells_an_off_override_from_a_top_level_off() {
    let config = FallowConfig {
        overrides: vec![
            ConfigOverride {
                files: vec!["src/**".to_string()],
                rules: PartialRulesConfig {
                    untested_file: Some(Severity::Error),
                    ..Default::default()
                },
            },
            ConfigOverride {
                files: vec!["src/gen/**".to_string()],
                rules: PartialRulesConfig {
                    untested_file: Some(Severity::Off),
                    unused_files: Some(Severity::Warn),
                    ..Default::default()
                },
            },
        ],
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let rule = |path: &str| {
        resolved.override_severity_for_path(Path::new(path), |rules| rules.untested_file)
    };

    assert_eq!(resolved.rules.untested_file, Severity::Off);
    assert_eq!(rule("/project/src/a.ts"), Some(Severity::Error));
    assert_eq!(rule("/project/src/gen/a.ts"), Some(Severity::Off));
    assert_eq!(rule("/project/lib/a.ts"), None);
}

#[test]
fn resolve_rules_for_path_later_override_wins() {
    let config = FallowConfig {
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: crate::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: crate::UnusedComponentPropsConfig::default(),
        duplication: DuplicationConfig::default(),
        similar_code: SimilarCodeConfig::default(),
        mutation: MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        overrides: vec![
            ConfigOverride {
                files: vec!["*.ts".to_string()],
                rules: PartialRulesConfig {
                    unused_files: Some(Severity::Warn),
                    ..Default::default()
                },
            },
            ConfigOverride {
                files: vec!["*.test.ts".to_string()],
                rules: PartialRulesConfig {
                    unused_files: Some(Severity::Off),
                    ..Default::default()
                },
            },
        ],
        type_aware: crate::TypeAwareConfig::default(),
        audit: crate::config::AuditConfig::default(),
        baselines: crate::config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: SecurityConfig::default(),
        fix: crate::config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: CacheConfig::default(),
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let rules = resolved.resolve_rules_for_path(Path::new("/project/foo.test.ts"));
    assert_eq!(rules.unused_files, Severity::Off);

    let rules2 = resolved.resolve_rules_for_path(Path::new("/project/foo.ts"));
    assert_eq!(rules2.unused_files, Severity::Warn);
}

#[test]
fn resolve_keeps_a_project_level_rule_in_its_override_entry() {
    let config = FallowConfig {
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: crate::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: crate::UnusedComponentPropsConfig::default(),
        duplication: DuplicationConfig::default(),
        similar_code: SimilarCodeConfig::default(),
        mutation: MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        overrides: vec![ConfigOverride {
            files: vec!["**/ui/**".to_string()],
            rules: PartialRulesConfig {
                duplicate_exports: Some(Severity::Off),
                unused_files: Some(Severity::Warn),
                ..Default::default()
            },
        }],
        type_aware: crate::TypeAwareConfig::default(),
        audit: crate::config::AuditConfig::default(),
        baselines: crate::config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: SecurityConfig::default(),
        fix: crate::config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: CacheConfig::default(),
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert_eq!(
        resolved.overrides.len(),
        1,
        "a project-level rule must not drop the override; co-located file-scoped rules still apply"
    );
    let rules = resolved.resolve_rules_for_path(Path::new("/project/ui/dialog.ts"));
    assert_eq!(rules.unused_files, Severity::Warn);
}

/// Helper to build a FallowConfig with minimal boilerplate.
fn make_config(production: bool) -> FallowConfig {
    FallowConfig {
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: crate::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: crate::UnusedComponentPropsConfig::default(),
        duplication: DuplicationConfig::default(),
        similar_code: SimilarCodeConfig::default(),
        mutation: MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: production.into(),
        plugins: vec![],
        overrides: vec![],
        type_aware: crate::TypeAwareConfig::default(),
        audit: crate::config::AuditConfig::default(),
        baselines: crate::config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: SecurityConfig::default(),
        fix: crate::config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: CacheConfig::default(),
        ..Default::default()
    }
}

#[test]
fn resolve_tracks_rule_pack_sources_in_config_order() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("rule-packs")).unwrap();
    std::fs::write(
        dir.path().join("rule-packs/team-policy.jsonc"),
        r#"{
  "version": 1,
  "name": "team-policy",
  "rules": [
    {
      "id": "no-moment",
      "kind": "banned-import",
      "specifiers": ["moment"]
    }
  ]
}
"#,
    )
    .unwrap();

    let mut config = make_config(false);
    config.rule_packs = vec!["rule-packs/team-policy.jsonc".into()];

    let resolved = config.resolve(
        dir.path().to_path_buf(),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert_eq!(resolved.rule_packs.len(), 1);
    assert_eq!(resolved.rule_packs[0].name, "team-policy");
    assert_eq!(
        resolved.rule_pack_sources,
        vec![PathBuf::from("rule-packs/team-policy.jsonc")]
    );
}

#[test]
fn resolve_production_forces_dev_deps_off() {
    let resolved = make_config(true).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert_eq!(
        resolved.rules.unused_dev_dependencies,
        Severity::Off,
        "production mode should force unused_dev_dependencies to off"
    );
}

#[test]
fn resolve_production_preserves_other_rules() {
    let resolved = make_config(true).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert_eq!(resolved.rules.unused_files, Severity::Warn);
    assert_eq!(resolved.rules.unused_exports, Severity::Error);
    assert_eq!(resolved.rules.unused_dependencies, Severity::Error);
}

/// Issue #2638: source discovery maps a `GlobSet` match index back to the
/// pattern text through this layout, so the split point and the order of
/// the built-ins are an output contract, not an implementation detail.
/// A future reordering of `compile_ignore_patterns` fails here first.
#[test]
fn the_compiled_ignore_union_puts_user_patterns_first_and_the_built_ins_in_order() {
    let mut config = make_config(false);
    config.ignore_patterns = vec!["vendor/**".to_owned(), "legacy/**".to_owned()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert_eq!(resolved.user_ignore_pattern_count, 2);
    assert_eq!(
        resolved.ignore_patterns.len(),
        2 + DEFAULT_IGNORE_PATTERNS.len(),
        "the union only ever adds"
    );
    assert_eq!(
        resolved.ignore_patterns.matches("vendor/a.ts"),
        vec![0],
        "a user pattern keeps its configured index"
    );
    for (offset, pattern) in DEFAULT_IGNORE_PATTERNS.iter().enumerate() {
        let sample = match *pattern {
            "**/node_modules/**" => "node_modules/react/index.js",
            "**/dist/**" => "dist/a.ts",
            "**/build/**" => "build/a.ts",
            "**/.git/**" => ".git/hooks/a.js",
            "**/coverage/**" => "coverage/a.ts",
            "**/*.min.js" => "a.min.js",
            "**/*.min.mjs" => "a.min.mjs",
            "**/*.min.cjs" => "a.min.cjs",
            "**/*.bundle.js" => "a.bundle.js",
            "fallow-viz.html" => "fallow-viz.html",
            other => panic!("no sample path for built-in ignore {other}"),
        };
        assert_eq!(
            resolved.ignore_patterns.matches(sample),
            vec![resolved.user_ignore_pattern_count + offset],
            "{pattern} must sit at its DEFAULT_IGNORE_PATTERNS offset"
        );
    }
}

/// A file both a user pattern and a built-in match reports the user index
/// first, which is how discovery tells an explicit project choice from a
/// built-in the user never asked for (issue #2638).
#[test]
fn a_user_pattern_that_overlaps_a_built_in_matches_at_the_lower_index() {
    let mut config = make_config(false);
    config.ignore_patterns = vec!["dist/**".to_owned()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let matches = resolved.ignore_patterns.matches("dist/a.ts");
    assert_eq!(matches.first(), Some(&0));
    assert!(matches.len() > 1, "the built-in still matches too");
}

#[test]
fn resolve_default_ignores_build_at_any_depth() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(
        resolved.ignore_patterns.is_match("build/output.js"),
        "root build/ should be ignored"
    );
    assert!(
        resolved.ignore_patterns.is_match("src/build/helper.ts"),
        "nested build/ should be ignored, like dist/ and coverage/"
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("projects/app/build/index.js"),
        "build/ inside a workspace package should be ignored"
    );
}

#[test]
fn resolve_default_ignores_match_build_only_as_a_whole_segment() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!resolved.ignore_patterns.is_match("src/build.ts"));
    assert!(!resolved.ignore_patterns.is_match("src/rebuild/helper.ts"));
    assert!(!resolved.ignore_patterns.is_match("src/buildings/a.ts"));
    assert!(!resolved.ignore_patterns.is_match("src/prebuild/a.ts"));
}

/// A workspace package directory named `build` keeps its entry in workspace
/// discovery, because a declared member holding a manifest survives
/// `ignorePatterns`, but everything inside it is filtered out: the source
/// files never reach the walker in `crates/core/src/discover/walk.rs`, and
/// the manifest never reaches the dependency filter in
/// `crates/core/src/analyze/unused_deps.rs`. Both consumers read this one
/// globset, so pin both paths here and keep the consequence a deliberate
/// choice rather than a documentation guess.
#[test]
fn resolve_default_ignores_cover_a_workspace_package_named_build() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("packages/build/package.json"),
        "the manifest stops contributing unused-dependency findings"
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("packages/build/src/index.ts"),
        "the package's source stops being analyzed entirely"
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("packages/build/src/nested/deep.ts"),
        "including source below the package's own subdirectories"
    );
}

/// A framework config inside a nested `build/` directory is filtered out of
/// discovery with everything else under the segment, so the path aliases it
/// declares are lost and imports through them are reported as unlisted
/// dependencies. Pinned so that consequence is a recorded choice.
#[test]
fn resolve_default_ignores_cover_a_framework_config_inside_build() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("app/build/webpack.config.js")
    );
}

#[test]
fn resolve_default_ignores_minified_files() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.ignore_patterns.is_match("vendor/jquery.min.js"));
    assert!(resolved.ignore_patterns.is_match("lib/utils.min.mjs"));
    assert!(resolved.ignore_patterns.is_match("lib/legacy.min.cjs"));
    assert!(resolved.ignore_patterns.is_match("public/app.bundle.js"));
    assert!(
        resolved
            .ignore_patterns
            .is_match("src/vendor/app.bundle.js")
    );
    // Hand-written source with a similar name stays analyzed.
    assert!(!resolved.ignore_patterns.is_match("src/bundle.ts"));
    assert!(!resolved.ignore_patterns.is_match("src/app.cjs"));
}

#[test]
fn resolve_max_file_size_bytes_default_and_unlimited() {
    // Unset keeps the built-in default.
    assert_eq!(
        resolve_max_file_size_bytes(None),
        Some(DEFAULT_MAX_FILE_SIZE_BYTES)
    );
    // `0` means no limit.
    assert_eq!(resolve_max_file_size_bytes(Some(0)), None);
    // Any other value is that many megabytes in bytes.
    assert_eq!(resolve_max_file_size_bytes(Some(2)), Some(2 * 1024 * 1024));
    assert_eq!(DEFAULT_MAX_FILE_SIZE_MB, 5);
}

#[test]
fn resolve_source_files_not_ignored_by_default() {
    let resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!resolved.ignore_patterns.is_match("src/index.ts"));
    assert!(
        !resolved
            .ignore_patterns
            .is_match("src/components/Button.tsx")
    );
    assert!(!resolved.ignore_patterns.is_match("lib/utils.js"));
}

#[test]
fn resolve_custom_ignore_patterns_merged_with_defaults() {
    let mut config = make_config(false);
    config.ignore_patterns = vec!["**/__generated__/**".to_string()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(
        resolved
            .ignore_patterns
            .is_match("src/__generated__/types.ts")
    );
    assert!(resolved.ignore_patterns.is_match("node_modules/foo/bar.js"));
}

#[test]
fn resolve_normalizes_leading_dot_ignore_patterns() {
    let mut config = make_config(false);
    config.ignore_patterns = vec!["./src/generated/**".to_string()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert!(resolved.ignore_patterns.is_match("src/generated/client.ts"));
    assert!(
        !resolved
            .ignore_patterns
            .is_match("./src/generated/client.ts")
    );
}

#[test]
fn resolve_normalizes_leading_dot_ignore_unresolved_imports() {
    let mut config = make_config(false);
    config.ignore_unresolved_imports = vec!["./src/generated/**".to_string()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert!(
        resolved
            .ignore_unresolved_imports
            .iter()
            .any(|matcher| matcher.is_match("src/generated/client"))
    );
    assert!(
        !resolved
            .ignore_unresolved_imports
            .iter()
            .any(|matcher| matcher.is_match("./src/generated/client"))
    );
}

#[test]
fn resolve_passes_through_ignore_dependencies() {
    let mut config = make_config(false);
    config.ignore_dependencies = vec!["postcss".to_string(), "autoprefixer".to_string()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.ignore_dependencies.is_ignored("postcss"));
    assert!(resolved.ignore_dependencies.is_ignored("autoprefixer"));
    assert!(!resolved.ignore_dependencies.is_ignored("postcss-cli"));
}

#[test]
fn resolve_compiles_ignore_unresolved_imports_as_raw_specifier_globs() {
    let mut config = make_config(false);
    config.ignore_unresolved_imports = vec![
        "@example/icons".to_string(),
        "@example/icons/**".to_string(),
        "../generated/**".to_string(),
    ];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert!(
        resolved
            .ignore_unresolved_imports
            .iter()
            .any(|matcher| matcher.is_match("@example/icons"))
    );
    assert!(
        resolved
            .ignore_unresolved_imports
            .iter()
            .any(|matcher| matcher.is_match("@example/icons/metadata"))
    );
    assert!(
        resolved
            .ignore_unresolved_imports
            .iter()
            .any(|matcher| matcher.is_match("../generated/client"))
    );
}

#[test]
fn ignore_unresolved_imports_subpath_glob_does_not_match_bare_specifier() {
    let mut config = make_config(false);
    config.ignore_unresolved_imports = vec!["@example/icons/**".to_string()];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    assert!(
        !resolved.ignore_unresolved_imports[0].is_match("@example/icons"),
        "globset treats @example/icons/** as subpaths only; list the bare specifier separately"
    );
    assert!(resolved.ignore_unresolved_imports[0].is_match("@example/icons/metadata"));
}

#[test]
fn resolve_uses_relative_configured_cache_dir_from_root() {
    let config = FallowConfig {
        cache: crate::CacheConfig {
            dir: Some(PathBuf::from(".cache/fallow")),
            ..Default::default()
        },
        ..make_config(false)
    };
    let resolved = config.resolve(
        PathBuf::from("/my/project"),
        OutputFormat::Human,
        1,
        false,
        true,
        None,
    );
    assert_eq!(
        resolved.cache_dir,
        PathBuf::from("/my/project/.cache/fallow")
    );
}

#[test]
fn a_configured_cache_dir_outside_the_project_is_ignored() {
    for dir in [
        "/home/user",
        "../shared",
        "sub/../..",
        ".",
        "",
        ".git/hooks",
    ] {
        assert_eq!(
            config_cache_dir(Path::new("/my/project"), Some(PathBuf::from(dir))),
            PathBuf::from("/my/project/.fallow"),
            "{dir}"
        );
    }
}

#[test]
fn a_configured_cache_dir_in_git_metadata_is_ignored_in_any_spelling() {
    for dir in [
        ".GIT/hooks",
        ".Git",
        "sub/.git./x",
        "sub/.git /x",
        ".git. ./x",
        ".git::$INDEX_ALLOCATION/x",
        "cache:stream",
        "GIT~1/hooks",
        "sub/git~12",
    ] {
        assert_eq!(
            config_cache_dir(Path::new("/my/project"), Some(PathBuf::from(dir))),
            PathBuf::from("/my/project/.fallow"),
            "{dir}"
        );
    }
    assert_eq!(
        config_cache_dir(
            Path::new("/my/project"),
            Some(PathBuf::from(".github/cache"))
        ),
        PathBuf::from("/my/project/.github/cache")
    );
}

#[test]
fn a_relative_root_does_not_accept_an_outside_cache_dir() {
    let dir = config_cache_dir(Path::new("."), Some(PathBuf::from("/home/user")));
    assert!(dir.ends_with(".fallow"), "{}", dir.display());
}

#[test]
fn a_configured_cache_dir_inside_the_project_is_kept() {
    for (dir, expected) in [
        (".cache/fallow", "/my/project/.cache/fallow"),
        ("/my/project/build/cache", "/my/project/build/cache"),
        ("sub/../cache", "/my/project/cache"),
    ] {
        assert_eq!(
            config_cache_dir(Path::new("/my/project"), Some(PathBuf::from(dir))),
            PathBuf::from(expected),
            "{dir}"
        );
    }
}

#[test]
fn an_absolute_cache_dir_still_comes_from_the_environment() {
    let config = FallowConfig {
        cache: crate::CacheConfig {
            dir: Some(PathBuf::from("/home/user")),
            ..Default::default()
        },
        ..make_config(false)
    };
    let mut resolved = config.resolve(
        PathBuf::from("/my/project"),
        OutputFormat::Human,
        1,
        false,
        true,
        None,
    );
    assert_eq!(resolved.cache_dir, PathBuf::from("/my/project/.fallow"));
    resolved.override_cache_dir(PathBuf::from("/tmp/fallow-cache"));
    assert_eq!(resolved.cache_dir, PathBuf::from("/tmp/fallow-cache"));
}

#[test]
fn cache_dir_override_wins_over_configured_cache_dir() {
    let config = FallowConfig {
        cache: crate::CacheConfig {
            dir: Some(PathBuf::from(".cache/from-config")),
            ..Default::default()
        },
        ..make_config(false)
    };
    let mut resolved = config.resolve(
        PathBuf::from("/my/project"),
        OutputFormat::Human,
        1,
        false,
        true,
        None,
    );

    resolved.override_cache_dir(PathBuf::from(".cache/from-env"));
    assert_eq!(
        resolved.cache_dir,
        PathBuf::from("/my/project/.cache/from-env")
    );
    resolved.override_cache_dir(PathBuf::from("/tmp/fallow-cache"));
    assert_eq!(resolved.cache_dir, PathBuf::from("/tmp/fallow-cache"));
}

fn resolved_with_cache_dir(root: &str, cache_dir: &str) -> ResolvedConfig {
    let mut resolved = make_config(false).resolve(
        PathBuf::from(root),
        OutputFormat::Human,
        1,
        false,
        true,
        None,
    );
    resolved.override_cache_dir(PathBuf::from(cache_dir));
    resolved
}

#[test]
fn scoped_shared_cache_dir_gives_each_root_its_own_subdirectory() {
    let mut first = resolved_with_cache_dir("/work/app", "/var/cache/fallow");
    let mut second = resolved_with_cache_dir("/other/app", "/var/cache/fallow");
    first.scope_shared_cache_dir_to_root();
    second.scope_shared_cache_dir_to_root();

    assert_eq!(
        first.cache_dir.parent(),
        Some(Path::new("/var/cache/fallow"))
    );
    assert_eq!(
        second.cache_dir.parent(),
        Some(Path::new("/var/cache/fallow"))
    );
    assert_ne!(
        first.cache_dir, second.cache_dir,
        "two roots with the same folder name must not share a cache"
    );
    let name = first
        .cache_dir
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with("app-"), "the folder name leads: {name}");
}

#[test]
fn scoped_cache_dir_is_stable_for_one_root() {
    let mut first = resolved_with_cache_dir("/work/app", "/var/cache/fallow");
    let mut again = resolved_with_cache_dir("/work/app", "/var/cache/fallow");
    first.scope_shared_cache_dir_to_root();
    again.scope_shared_cache_dir_to_root();
    assert_eq!(first.cache_dir, again.cache_dir);
}

#[test]
fn scoping_keeps_a_cache_dir_inside_the_root() {
    let mut relative = resolved_with_cache_dir("/work/app", ".cache/fallow");
    relative.scope_shared_cache_dir_to_root();
    assert_eq!(relative.cache_dir, PathBuf::from("/work/app/.cache/fallow"));

    let mut absolute = resolved_with_cache_dir("/work/app", "/work/app/.fallow");
    absolute.scope_shared_cache_dir_to_root();
    assert_eq!(absolute.cache_dir, PathBuf::from("/work/app/.fallow"));
}

#[test]
fn resolve_skips_an_unvalidated_invalid_override_glob() {
    let mut config = make_config(false);
    config.overrides = vec![ConfigOverride {
        files: vec!["[invalid".to_string()],
        rules: PartialRulesConfig {
            unused_files: Some(Severity::Off),
            ..Default::default()
        },
    }];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.overrides.is_empty());
}

#[test]
fn resolve_override_with_empty_files_skipped() {
    let mut config = make_config(false);
    config.overrides = vec![ConfigOverride {
        files: vec![],
        rules: PartialRulesConfig {
            unused_files: Some(Severity::Off),
            ..Default::default()
        },
    }];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(
        resolved.overrides.is_empty(),
        "override with no file patterns should be skipped"
    );
}

#[test]
fn resolve_expands_boundary_preset() {
    use crate::config::boundaries::BoundaryPreset;

    let mut config = make_config(false);
    config.boundaries.preset = Some(BoundaryPreset::Hexagonal);
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert_eq!(resolved.boundaries.zones.len(), 3);
    assert_eq!(resolved.boundaries.rules.len(), 3);
    assert_eq!(resolved.boundaries.zones[0].name, "adapters");
    assert_eq!(
        resolved.boundaries.classify_zone("src/adapters/http.ts"),
        Some("adapters")
    );
}

#[test]
fn resolve_boundary_preset_with_user_override() {
    use crate::config::boundaries::{BoundaryPreset, BoundaryZone};

    let mut config = make_config(false);
    config.boundaries.preset = Some(BoundaryPreset::Hexagonal);
    config.boundaries.zones = vec![BoundaryZone {
        name: "domain".to_string(),
        patterns: vec!["src/core/**".to_string()],
        auto_discover: vec![],
        root: None,
        public_files: vec![],
    }];
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert_eq!(resolved.boundaries.zones.len(), 3);
    assert_eq!(
        resolved.boundaries.classify_zone("src/core/user.ts"),
        Some("domain")
    );
    assert_eq!(
        resolved.boundaries.classify_zone("src/domain/user.ts"),
        None
    );
}

#[test]
fn resolve_no_preset_unchanged() {
    let config = make_config(false);
    let resolved = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.boundaries.is_empty());
}

#[test]
fn a_call_facts_request_does_not_turn_the_constant_parameter_rule_on() {
    let mut resolved = make_config(false).resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(!resolved.reads_call_facts());
    resolved.runtime = resolved
        .runtime
        .with(crate::ResolvedConfigFlags::CALL_FACTS_REQUESTED);
    assert!(resolved.reads_call_facts());
    assert!(!resolved.constant_parameters_enabled());
}

/// The reference for [`canonical_json`]: rebuild each object from its sorted
/// entries. The digest is a cache identity, so both must give equal bytes.
fn rebuilt_canonical_json(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            entries
                .into_iter()
                .map(|(key, value)| (key, rebuilt_canonical_json(value)))
                .collect()
        }
        serde_json::Value::Array(items) => items.into_iter().map(rebuilt_canonical_json).collect(),
        other => other,
    }
}

/// A JSON value from a fixed random sequence: nested objects and arrays, keys
/// with escapes, non-ASCII letters and shared prefixes, and each scalar kind.
fn generated_json(next: &mut impl FnMut(usize) -> usize, depth: usize) -> serde_json::Value {
    const TEXT: &[&str] = &[
        "",
        "a",
        "ab",
        "a/b",
        "a-b",
        "A",
        "z",
        "é",
        "e\u{301}",
        "日本",
        "😀",
        "\"",
        "\\",
        "\n",
        "\t",
        "\u{0}",
        "\u{1f}",
        "\u{7f}",
        "\u{2028}",
        "10",
        "9",
        "src/**",
        "ignorePatterns",
    ];
    match next(if depth == 0 { 6 } else { 10 }) {
        0 => serde_json::Value::Null,
        1 => serde_json::json!(next(2) == 0),
        2 => serde_json::json!(next(1_000_000)),
        3 => serde_json::json!(-i64::try_from(next(1_000)).unwrap()),
        4 => serde_json::json!(next(1_000_000) as f64 / 7.0),
        5 => serde_json::json!(TEXT[next(TEXT.len())]),
        6 | 7 => {
            let len = next(6);
            std::iter::repeat_with(|| generated_json(next, depth - 1))
                .take(len)
                .collect()
        }
        _ => {
            let len = next(24);
            std::iter::repeat_with(|| {
                let key = format!("{}{}", TEXT[next(TEXT.len())], TEXT[next(TEXT.len())]);
                (key, generated_json(next, depth - 1))
            })
            .take(len)
            .collect()
        }
    }
}

#[test]
fn canonical_json_gives_the_bytes_of_a_rebuilt_sorted_value() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound as u64).unwrap()
    };
    let mut reordered = 0;
    for _ in 0..2_000 {
        let value = generated_json(&mut next, 4);
        let expected = rebuilt_canonical_json(value.clone()).to_string();
        let unsorted = value.to_string();
        reordered += usize::from(unsorted != expected);
        assert_eq!(canonical_json(value), expected);
    }
    assert!(reordered > 100, "only {reordered} values needed a sort");

    let config = serde_json::to_value(make_config(true)).unwrap();
    assert_eq!(
        canonical_json(config.clone()),
        rebuilt_canonical_json(config).to_string()
    );
}
