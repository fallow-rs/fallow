use fallow_config::{
    BoundaryCallsConfig, BoundaryConfig, BoundaryCoverageConfig, BoundaryPreset, BoundaryRule,
    BoundaryZone, DuplicatesConfig, FallowConfig, FlagsConfig, HealthConfig, OutputFormat,
    ResolveConfig, RulesConfig, Severity,
};

use super::common::fixture_path;

fn create_boundary_config(
    root: std::path::PathBuf,
    boundaries: BoundaryConfig,
) -> fallow_config::ResolvedConfig {
    create_boundary_config_with_entry(root, boundaries, "src/ui/App.ts")
}

fn create_boundary_config_with_entry(
    root: std::path::PathBuf,
    boundaries: BoundaryConfig,
    entry: &str,
) -> fallow_config::ResolvedConfig {
    FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![entry.to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None)
}

#[test]
fn detects_boundary_violation() {
    let root = fixture_path("boundary-violations");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "db".to_string(),
                patterns: vec!["src/db/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "shared".to_string(),
                patterns: vec!["src/shared/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: vec![],
            },
            BoundaryRule {
                from: "db".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: vec![],
            },
        ],
    };
    let config = create_boundary_config(root, boundaries);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "expected 1 boundary violation, got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!("{} -> {}", v.violation.from_zone, v.violation.to_zone))
            .collect::<Vec<_>>()
    );

    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "ui");
    assert_eq!(v.violation.to_zone, "db");
    assert!(
        v.violation
            .from_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/ui/App.ts"),
        "from_path should end with src/ui/App.ts, got: {}",
        v.violation.from_path.display()
    );
    assert!(
        v.violation
            .to_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/db/query.ts"),
        "to_path should end with src/db/query.ts, got: {}",
        v.violation.to_path.display()
    );
}

#[test]
fn no_violations_when_boundaries_disabled() {
    let root = fixture_path("boundary-violations");
    let config = super::common::create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        results.boundary_violations.is_empty(),
        "no boundary violations expected with default config"
    );
}

#[test]
fn reports_unmatched_files_when_boundary_coverage_is_required() {
    let root = fixture_path("boundary-violations");
    let boundaries = BoundaryConfig {
        zones: vec![BoundaryZone {
            name: "ui".to_string(),
            patterns: vec!["src/ui/**".to_string()],
            auto_discover: vec![],
            root: None,
            public_files: vec![],
        }],
        coverage: BoundaryCoverageConfig {
            require_all_files: true,
            allow_unmatched: vec![],
        },
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config(root, boundaries);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let paths = results
        .boundary_coverage_violations
        .iter()
        .map(|v| v.violation.path.to_string_lossy().replace('\\', "/"))
        .collect::<Vec<_>>();
    assert!(
        paths.iter().any(|p| p.ends_with("src/generated/client.ts")),
        "expected generated client to be reported as unmatched, got {paths:?}"
    );
}

#[test]
fn allow_unmatched_excludes_boundary_coverage_findings() {
    let root = fixture_path("boundary-violations");
    let boundaries = BoundaryConfig {
        zones: vec![BoundaryZone {
            name: "ui".to_string(),
            patterns: vec!["src/ui/**".to_string()],
            auto_discover: vec![],
            root: None,
            public_files: vec![],
        }],
        coverage: BoundaryCoverageConfig {
            require_all_files: true,
            allow_unmatched: vec!["src/generated/**".to_string(), "src/db/**".to_string()],
        },
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config(root, boundaries);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        results.boundary_coverage_violations.iter().all(|v| !v
            .violation
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/generated/client.ts")),
        "allowUnmatched should suppress generated client coverage findings"
    );
}

fn calls_boundaries(forbidden: Vec<fallow_config::ForbiddenCallRule>) -> BoundaryConfig {
    BoundaryConfig {
        zones: vec![
            BoundaryZone {
                name: "domain".to_string(),
                patterns: vec!["src/domain/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        calls: BoundaryCallsConfig { forbidden },
        ..BoundaryConfig::default()
    }
}

fn forbid_call(from: &str, callee: &str) -> fallow_config::ForbiddenCallRule {
    fallow_config::ForbiddenCallRule {
        from: from.to_string(),
        callee: fallow_config::ForbiddenCallee::Single(callee.to_string()),
    }
}

#[test]
fn reports_forbidden_calls_from_zoned_files() {
    let root = fixture_path("boundary-violations");
    let boundaries = calls_boundaries(vec![
        forbid_call("domain", "child_process.*"),
        forbid_call("domain", "console.*"),
    ]);
    let config = create_boundary_config_with_entry(root, boundaries, "src/**/*.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let entries: Vec<(String, String, String, String)> = results
        .boundary_call_violations
        .iter()
        .map(|v| {
            (
                v.violation.path.to_string_lossy().replace('\\', "/"),
                v.violation.zone.clone(),
                v.violation.callee.clone(),
                v.violation.pattern.clone(),
            )
        })
        .collect();

    assert!(
        entries.iter().any(|(path, zone, callee, pattern)| {
            path.ends_with("src/domain/policy.ts")
                && zone == "domain"
                && callee == "execSync"
                && pattern == "child_process.*"
        }),
        "expected the named-import execSync call to canonicalize and fire, got {entries:?}"
    );
    assert!(
        entries.iter().any(|(path, zone, callee, pattern)| {
            path.ends_with("src/domain/policy.ts")
                && zone == "domain"
                && callee == "console.log"
                && pattern == "console.*"
        }),
        "expected the global console.log call to fire on the written path, got {entries:?}"
    );
    assert!(
        entries
            .iter()
            .all(|(path, _, _, _)| !path.ends_with("src/ui/App.ts")),
        "ui zone has no forbidden-call rule, so its console.log must stay quiet: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .all(|(path, _, _, _)| !path.ends_with("src/domain/suppressed.ts")),
        "file-level boundary-violation suppression must be consumed: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .all(|(path, _, _, _)| !path.ends_with("src/domain/alias-suppressed.ts")),
        "the rule-id-shaped `boundary-call-violation` token must suppress as a \
         boundary-family alias, not silently no-op: {entries:?}"
    );
    assert!(
        results.stale_suppressions.iter().all(|s| !s
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/domain/alias-suppressed.ts")),
        "the alias token is a recognized, consumed suppression, so it must not \
         surface as stale or unknown: {:?}",
        results.stale_suppressions
    );
}

#[test]
fn no_forbidden_call_findings_without_calls_config() {
    let root = fixture_path("boundary-violations");
    let boundaries = calls_boundaries(vec![]);
    let config = create_boundary_config_with_entry(root, boundaries, "src/**/*.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    assert!(results.boundary_call_violations.is_empty());
}

#[test]
fn no_violations_when_rule_is_off() {
    let root = fixture_path("boundary-violations");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "db".to_string(),
                patterns: vec!["src/db/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![BoundaryRule {
            from: "ui".to_string(),
            allow: vec![],
            allow_type_only: vec![],
        }],
    };
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec!["src/ui/App.ts".to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Off,
            ..RulesConfig::default()
        },
        boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);

    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    assert!(
        results.boundary_violations.is_empty(),
        "boundary violations should be empty when rule is off"
    );
}

#[test]
fn preset_detects_boundary_violation() {
    let root = fixture_path("boundary-preset");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: Some(BoundaryPreset::Hexagonal),
        preset_public_files: false,
        zones: vec![],
        rules: vec![],
    };
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec!["src/adapters/http.ts".to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "expected 1 boundary violation, got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!(
                "{} ({}) -> {} ({})",
                v.violation.from_zone,
                v.violation.from_path.display(),
                v.violation.to_zone,
                v.violation.to_path.display()
            ))
            .collect::<Vec<_>>()
    );

    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "adapters");
    assert_eq!(v.violation.to_zone, "domain");
}

#[test]
fn root_field_classifies_per_subtree() {
    let root = fixture_path("boundary-root");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/**".to_string()],
                auto_discover: vec![],
                root: Some("packages/app/".to_string()),
                public_files: vec![],
            },
            BoundaryZone {
                name: "domain".to_string(),
                patterns: vec!["src/**".to_string()],
                auto_discover: vec![],
                root: Some("packages/core/".to_string()),
                public_files: vec![],
            },
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec![],
                allow_type_only: vec![],
            },
            BoundaryRule {
                from: "domain".to_string(),
                allow: vec![],
                allow_type_only: vec![],
            },
        ],
    };
    let config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec!["packages/app/src/login.tsx".to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "expected 1 boundary violation, got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!(
                "{} ({}) -> {} ({})",
                v.violation.from_zone,
                v.violation.from_path.display(),
                v.violation.to_zone,
                v.violation.to_path.display()
            ))
            .collect::<Vec<_>>()
    );

    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "ui");
    assert_eq!(v.violation.to_zone, "domain");
    assert!(
        v.violation
            .from_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("packages/app/src/login.tsx"),
        "from_path should end with packages/app/src/login.tsx, got: {}",
        v.violation.from_path.display()
    );
    assert!(
        v.violation
            .to_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("packages/core/src/order.ts"),
        "to_path should end with packages/core/src/order.ts, got: {}",
        v.violation.to_path.display()
    );
}

#[test]
fn root_field_genuinely_disambiguates_flat_patterns() {
    let root = fixture_path("boundary-root");

    let flat_boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![BoundaryZone {
            name: "ui".to_string(),
            patterns: vec!["packages/*/src/**".to_string()],
            auto_discover: vec![],
            root: None,
            public_files: vec![],
        }],
        rules: vec![BoundaryRule {
            from: "ui".to_string(),
            allow: vec![],
            allow_type_only: vec![],
        }],
    };
    let flat_config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec!["packages/app/src/login.tsx".to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries: flat_boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root.clone(), OutputFormat::Human, 4, true, true, None);
    let flat_results = fallow_core::analyze(&flat_config).expect("analysis should succeed");
    assert!(
        flat_results.boundary_violations.is_empty(),
        "without root, both files share the same zone so self-imports are allowed"
    );

    let scoped_boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/**".to_string()],
                auto_discover: vec![],
                root: Some("packages/app/".to_string()),
                public_files: vec![],
            },
            BoundaryZone {
                name: "domain".to_string(),
                patterns: vec!["src/**".to_string()],
                auto_discover: vec![],
                root: Some("packages/core/".to_string()),
                public_files: vec![],
            },
        ],
        rules: vec![BoundaryRule {
            from: "ui".to_string(),
            allow: vec![],
            allow_type_only: vec![],
        }],
    };
    let scoped_config = FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec!["packages/app/src/login.tsx".to_string()],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        duplicates: DuplicatesConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: HealthConfig::default(),
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries: scoped_boundaries,
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        dynamically_loaded: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        regression: None,
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let scoped_results = fallow_core::analyze(&scoped_config).expect("analysis should succeed");
    assert_eq!(
        scoped_results.boundary_violations.len(),
        1,
        "with root, the cross-package import is now a cross-zone violation"
    );
    let v = &scoped_results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "ui");
    assert_eq!(v.violation.to_zone, "domain");
}

#[test]
fn auto_discover_isolates_child_boundary_zones() {
    let root = fixture_path("boundary-auto-discover");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "app".to_string(),
                patterns: vec!["src/app/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "features".to_string(),
                patterns: vec![],
                auto_discover: vec!["src/features".to_string()],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "shared".to_string(),
                patterns: vec!["src/shared/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![
            BoundaryRule {
                from: "app".to_string(),
                allow: vec!["features".to_string(), "shared".to_string()],
                allow_type_only: vec![],
            },
            BoundaryRule {
                from: "features".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: vec![],
            },
        ],
    };
    let config = create_boundary_config_with_entry(root, boundaries, "src/app/page.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "expected only the cross-feature import to violate boundaries, got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!("{} -> {}", v.violation.from_zone, v.violation.to_zone))
            .collect::<Vec<_>>()
    );

    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "features/auth");
    assert_eq!(v.violation.to_zone, "features/billing");
    assert!(
        v.violation
            .from_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/features/auth/login.ts"),
        "from_path should end with src/features/auth/login.ts, got: {}",
        v.violation.from_path.display()
    );
    assert!(
        v.violation
            .to_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/features/billing/invoice.ts"),
        "to_path should end with src/features/billing/invoice.ts, got: {}",
        v.violation.to_path.display()
    );
}

#[test]
fn bulletproof_preset_detects_violation() {
    let root = fixture_path("boundary-bulletproof");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: Some(BoundaryPreset::Bulletproof),
        preset_public_files: false,
        zones: vec![],
        rules: vec![],
    };
    let config = FallowConfig {
        entry: vec!["src/app/page.ts".to_string()],
        rules: RulesConfig {
            boundary_violation: Severity::Error,
            ..RulesConfig::default()
        },
        boundaries,
        ..FallowConfig::default()
    }
    .resolve(root, OutputFormat::Human, 4, true, true, None);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "expected 1 boundary violation, got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!(
                "{} ({}) -> {} ({})",
                v.violation.from_zone,
                v.violation.from_path.display(),
                v.violation.to_zone,
                v.violation.to_path.display()
            ))
            .collect::<Vec<_>>()
    );

    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "features/auth");
    assert_eq!(v.violation.to_zone, "app");
    assert!(
        v.violation
            .from_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/features/auth/login.ts"),
        "from_path should end with src/features/auth/login.ts, got: {}",
        v.violation.from_path.display()
    );
    assert!(
        v.violation
            .to_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/app/page.ts"),
        "to_path should end with src/app/page.ts, got: {}",
        v.violation.to_path.display()
    );
}

/// Regression for the Bulletproof preset's `autoDiscover` strict mode. The
/// preset classifies top-level files inside `src/features/` under the parent
/// `features` zone while discovered child zones keep sibling isolation. This
/// test pins both sides of that behavior:
///
/// 1. `src/features/index.ts` (the barrel) re-exports `auth/login` and
///    `types`. The parent `features` rule must allow the discovered
///    `features/auth` child, otherwise it would surface a false positive.
/// 2. `src/features/types.ts` imports `src/app/page`. Under the preset
///    `types.ts` must classify as `features`, so this strict-mode violation
///    is reported.
#[test]
fn bulletproof_top_level_features_file_is_strict_without_barrel_false_positive() {
    let root = fixture_path("boundary-bulletproof-toplevel");
    let boundaries = BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: Some(BoundaryPreset::Bulletproof),
        preset_public_files: false,
        zones: vec![],
        rules: vec![],
    };
    let config = create_boundary_config_with_entry(root, boundaries, "src/app/page.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        results.boundary_violations.len(),
        1,
        "Bulletproof preset should allow the src/features/index.ts barrel to \
         re-export discovered children, but still report strict top-level \
         feature files that import forbidden zones. Got: {:?}",
        results
            .boundary_violations
            .iter()
            .map(|v| format!(
                "{} ({}) -> {} ({})",
                v.violation.from_zone,
                v.violation.from_path.display(),
                v.violation.to_zone,
                v.violation.to_path.display()
            ))
            .collect::<Vec<_>>()
    );
    let v = &results.boundary_violations[0];
    assert_eq!(v.violation.from_zone, "features");
    assert_eq!(v.violation.to_zone, "app");
    assert!(
        v.violation
            .from_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/features/types.ts"),
        "from_path should end with src/features/types.ts, got: {}",
        v.violation.from_path.display()
    );
    assert!(
        v.violation
            .to_path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/app/page.ts"),
        "to_path should end with src/app/page.ts, got: {}",
        v.violation.to_path.display()
    );
}

/// Build a ui/db/shared boundary config for the boundary-type-only
/// fixture. `allow_type_only_db` is the list of zones the `ui` rule
/// admits type-only imports from. Both `ui` and `db` already allow
/// `shared` in their regular `allow` list (matches the fixture's
/// shared/utils.ts importers).
fn type_only_boundaries(allow_type_only_db: Vec<String>) -> BoundaryConfig {
    BoundaryConfig {
        coverage: BoundaryCoverageConfig::default(),
        calls: BoundaryCallsConfig::default(),
        preset: None,
        preset_public_files: false,
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "db".to_string(),
                patterns: vec!["src/db/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "shared".to_string(),
                patterns: vec!["src/shared/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: allow_type_only_db,
            },
            BoundaryRule {
                from: "db".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: vec![],
            },
        ],
    }
}

/// Collect violation paths relative to the fixture root, with forward
/// slashes, for stable cross-platform assertions.
fn collect_violation_from_paths(
    results: &fallow_types::results::AnalysisResults,
    fixture_root: &std::path::Path,
) -> std::collections::BTreeSet<String> {
    results
        .boundary_violations
        .iter()
        .map(|v| {
            v.violation
                .from_path
                .strip_prefix(fixture_root)
                .map_or_else(
                    |_| v.violation.from_path.to_string_lossy().replace('\\', "/"),
                    |p| p.to_string_lossy().replace('\\', "/"),
                )
        })
        .collect()
}

#[test]
fn allow_type_only_admits_whole_decl_inline_and_namespace_type_imports() {
    let root = fixture_path("boundary-type-only");
    let boundaries = type_only_boundaries(vec!["db".to_string()]);
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let from_paths = collect_violation_from_paths(&results, &root);

    let expected: std::collections::BTreeSet<String> = [
        "src/ui/value.ts",
        "src/ui/mixed.ts",
        "src/ui/side_effect.ts",
        "src/ui/sibling_imports.ts",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();

    assert_eq!(
        from_paths, expected,
        "allowTypeOnly=[db] should admit type_only.ts, inline_type.ts, namespace_type.ts, \
         type_reexport.ts and still flag value.ts, mixed.ts, side_effect.ts, sibling_imports.ts"
    );
}

#[test]
fn mixed_edge_violation_anchors_on_the_value_import_line_not_the_type_only_one() {
    let root = fixture_path("boundary-type-only");
    let boundaries = type_only_boundaries(vec!["db".to_string()]);
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let sibling = results
        .boundary_violations
        .iter()
        .find(|v| {
            v.violation
                .from_path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/ui/sibling_imports.ts")
        })
        .expect("sibling_imports.ts must produce a violation");

    let source = std::fs::read_to_string(root.join("src/ui/sibling_imports.ts"))
        .expect("fixture must exist");
    let value_line = source
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("import { runQuery }"))
        .map(|(i, _)| (i as u32) + 1)
        .expect("value import line must exist in fixture");
    let type_only_line = source
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("import type { Query }"))
        .map(|(i, _)| (i as u32) + 1)
        .expect("type-only import line must exist in fixture");

    assert_eq!(
        sibling.violation.line, value_line,
        "violation must anchor on the value-import line ({value_line}), \
         not the type-only line ({type_only_line}); got {}",
        sibling.violation.line
    );
}

#[test]
fn empty_allow_type_only_flags_every_cross_zone_import() {
    let root = fixture_path("boundary-type-only");
    let boundaries = type_only_boundaries(vec![]);
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let from_paths = collect_violation_from_paths(&results, &root);

    let expected: std::collections::BTreeSet<String> = [
        "src/ui/type_only.ts",
        "src/ui/inline_type.ts",
        "src/ui/namespace_type.ts",
        "src/ui/value.ts",
        "src/ui/mixed.ts",
        "src/ui/side_effect.ts",
        "src/ui/type_reexport.ts",
        "src/ui/sibling_imports.ts",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();

    assert_eq!(
        from_paths, expected,
        "default (empty) allowTypeOnly must preserve pre-feature behavior: \
         every ui -> db importer in the fixture fires"
    );
}

#[test]
fn allow_type_only_with_unlisted_zone_does_not_admit_db_imports() {
    let root = fixture_path("boundary-type-only");
    let boundaries = type_only_boundaries(vec!["sandbox".to_string()]);
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let from_paths = collect_violation_from_paths(&results, &root);

    let expected: std::collections::BTreeSet<String> = [
        "src/ui/type_only.ts",
        "src/ui/inline_type.ts",
        "src/ui/namespace_type.ts",
        "src/ui/value.ts",
        "src/ui/mixed.ts",
        "src/ui/side_effect.ts",
        "src/ui/type_reexport.ts",
        "src/ui/sibling_imports.ts",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();

    assert_eq!(
        from_paths, expected,
        "allowTypeOnly listing a different zone must NOT admit type-only imports to db"
    );
}

#[test]
fn allow_type_only_admits_type_only_re_exports() {
    let root = fixture_path("boundary-type-only");
    let boundaries = type_only_boundaries(vec!["db".to_string()]);
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let from_paths = collect_violation_from_paths(&results, &root);
    assert!(
        !from_paths.contains("src/ui/type_reexport.ts"),
        "type-only re-export must not fire under allowTypeOnly=[db]; got: {from_paths:?}"
    );
}

fn zone(name: &str, patterns: &[&str]) -> BoundaryZone {
    BoundaryZone {
        name: name.to_string(),
        patterns: patterns.iter().map(|p| (*p).to_string()).collect(),
        auto_discover: vec![],
        root: None,
        public_files: vec![],
    }
}

fn deny_all(from: &str) -> BoundaryRule {
    BoundaryRule {
        from: from.to_string(),
        allow: vec![],
        allow_type_only: vec![],
    }
}

/// Boundaries for the `boundary-unreachable` fixture: `tools/orphan-task.ts`
/// is in the `tools` zone, but no entry point reaches it (issue #2937).
fn unreachable_fixture_boundaries() -> BoundaryConfig {
    BoundaryConfig {
        zones: vec![
            zone("app", &["src/app/**", "src/index.ts"]),
            zone("secret", &["src/secret/**"]),
            zone("tools", &["tools/**"]),
        ],
        rules: vec![deny_all("app"), deny_all("tools"), deny_all("secret")],
        calls: BoundaryCallsConfig {
            forbidden: vec![
                forbid_call("app", "child_process.*"),
                forbid_call("tools", "child_process.*"),
            ],
        },
        coverage: BoundaryCoverageConfig {
            require_all_files: true,
            allow_unmatched: vec![],
        },
        ..BoundaryConfig::default()
    }
}

fn normalized(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[test]
fn boundary_checks_cover_files_that_no_entry_point_reaches() {
    let root = fixture_path("boundary-unreachable");
    let config =
        create_boundary_config_with_entry(root, unreachable_fixture_boundaries(), "src/index.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| normalized(&f.file.path))
        .collect();
    assert!(
        unused.iter().any(|p| p.ends_with("tools/orphan-task.ts")),
        "the orphan task must stay an unused file, got {unused:?}"
    );

    let imports: Vec<(String, String)> = results
        .boundary_violations
        .iter()
        .map(|v| {
            (
                normalized(&v.violation.from_path),
                normalized(&v.violation.to_path),
            )
        })
        .collect();
    assert!(
        imports
            .iter()
            .any(|(from, to)| from.ends_with("tools/orphan-task.ts")
                && to.ends_with("src/secret/store.ts")),
        "the unreachable orphan task imports the secret zone, got {imports:?}"
    );
    assert!(
        imports
            .iter()
            .any(|(from, _)| from.ends_with("src/app/main.ts")),
        "the reachable app file must still be reported, got {imports:?}"
    );

    let calls: Vec<String> = results
        .boundary_call_violations
        .iter()
        .map(|v| normalized(&v.violation.path))
        .collect();
    assert!(
        calls.iter().any(|p| p.ends_with("tools/orphan-task.ts")),
        "the unreachable orphan task calls child_process, got {calls:?}"
    );

    let coverage: Vec<String> = results
        .boundary_coverage_violations
        .iter()
        .map(|v| normalized(&v.violation.path))
        .collect();
    assert!(
        coverage
            .iter()
            .any(|p| p.ends_with("misc/unzoned-orphan.ts")),
        "requireAllFiles must report the unreachable unzoned file, got {coverage:?}"
    );
    assert!(
        coverage
            .iter()
            .any(|p| p.ends_with("misc/unzoned-reach.ts")),
        "requireAllFiles must still report the reachable unzoned file, got {coverage:?}"
    );
}

/// Boundaries for the `boundary-reexport-chain` fixture (issue #2939). The
/// `ui` zone may import `shared` and `kit`, `kit` may import only `shared`,
/// and `shared` has no rule, so its barrels can forward `core` symbols.
fn reexport_chain_boundaries(ui_allow_type_only: Vec<String>) -> BoundaryConfig {
    BoundaryConfig {
        zones: vec![
            zone("ui", &["src/ui/**"]),
            zone("shared", &["src/shared/**"]),
            zone("kit", &["src/kit/**"]),
            zone("core", &["src/core/**"]),
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["shared".to_string(), "kit".to_string()],
                allow_type_only: ui_allow_type_only,
            },
            BoundaryRule {
                from: "kit".to_string(),
                allow: vec!["shared".to_string()],
                allow_type_only: vec![],
            },
            deny_all("core"),
        ],
        ..BoundaryConfig::default()
    }
}

fn relative_to(path: &std::path::Path, root: &std::path::Path) -> String {
    normalized(path.strip_prefix(root).unwrap_or(path))
}

/// `(from_path, to_path)` pairs relative to the fixture root.
fn reexport_chain_pairs(
    ui_allow_type_only: Vec<String>,
) -> std::collections::BTreeSet<(String, String)> {
    let root = fixture_path("boundary-reexport-chain");
    let config = create_boundary_config_with_entry(
        root.clone(),
        reexport_chain_boundaries(ui_allow_type_only),
        "src/ui/App.ts",
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    results
        .boundary_violations
        .iter()
        .map(|v| {
            (
                relative_to(&v.violation.from_path, &root),
                relative_to(&v.violation.to_path, &root),
            )
        })
        .collect()
}

fn pair_set(pairs: &[(&str, &str)]) -> std::collections::BTreeSet<(String, String)> {
    pairs
        .iter()
        .map(|(from, to)| ((*from).to_string(), (*to).to_string()))
        .collect()
}

#[test]
fn boundary_checks_follow_re_export_chains_to_the_origin_module() {
    let pairs = reexport_chain_pairs(vec![]);

    let expected = pair_set(&[
        ("src/ui/control-direct.ts", "src/core/direct.ts"),
        ("src/ui/via-named.ts", "src/core/named.ts"),
        ("src/ui/via-alias.ts", "src/core/aliased.ts"),
        ("src/ui/via-star.ts", "src/core/star.ts"),
        ("src/ui/via-deep.ts", "src/core/deep.ts"),
        ("src/ui/via-type.ts", "src/core/types.ts"),
        ("src/ui/via-type-hop.ts", "src/core/types.ts"),
        ("src/ui/via-namespace-reexport.ts", "src/core/ns.ts"),
        ("src/ui/multi.ts", "src/core/aliased.ts"),
        ("src/ui/multi.ts", "src/core/named.ts"),
        ("src/ui/direct-and-barrel.ts", "src/core/named.ts"),
        // The barrel hop itself is the violation, so its consumer
        // `src/ui/via-kit.ts` is not reported a second time.
        ("src/kit/index.ts", "src/core/kit-core.ts"),
    ]);

    assert_eq!(pairs, expected);
}

#[test]
fn re_export_chains_keep_allow_type_only_semantics() {
    let pairs = reexport_chain_pairs(vec!["core".to_string()]);

    assert!(
        !pairs.iter().any(|(from, _)| from == "src/ui/via-type.ts"),
        "a type-only import through a barrel must use allowTypeOnly, got {pairs:?}"
    );
    assert!(
        !pairs
            .iter()
            .any(|(from, _)| from == "src/ui/via-type-hop.ts"),
        "a type-only re-export hop must use allowTypeOnly, got {pairs:?}"
    );
    assert!(
        pairs.contains(&(
            "src/ui/via-named.ts".to_string(),
            "src/core/named.ts".to_string()
        )),
        "a value import through a barrel must still fire, got {pairs:?}"
    );
}

#[test]
fn re_export_chain_violations_name_the_barrel_in_via_path() {
    let root = fixture_path("boundary-reexport-chain");
    let config = create_boundary_config_with_entry(
        root.clone(),
        reexport_chain_boundaries(vec![]),
        "src/ui/App.ts",
    );
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let via_of = |from: &str, to: &str| -> Option<Option<String>> {
        results
            .boundary_violations
            .iter()
            .find(|v| {
                relative_to(&v.violation.from_path, &root) == from
                    && relative_to(&v.violation.to_path, &root) == to
            })
            .map(|v| {
                v.violation
                    .via_path
                    .as_deref()
                    .map(|via| relative_to(via, &root))
            })
    };

    assert_eq!(
        via_of("src/ui/via-deep.ts", "src/core/deep.ts"),
        Some(Some("src/shared/index.ts".to_string())),
        "via_path names the barrel that the importer imports directly"
    );
    assert_eq!(
        via_of("src/ui/control-direct.ts", "src/core/direct.ts"),
        Some(None),
        "a direct import has no via_path"
    );
    assert_eq!(
        via_of("src/ui/direct-and-barrel.ts", "src/core/named.ts"),
        Some(None),
        "a direct import of the origin wins over the barrel import"
    );

    let via_named = results
        .boundary_violations
        .iter()
        .find(|v| relative_to(&v.violation.from_path, &root) == "src/ui/via-named.ts")
        .expect("via-named.ts must produce a violation");
    assert_eq!(via_named.violation.to_zone, "core");
    assert_eq!(
        via_named.violation.line, 1,
        "the finding anchors on the import line"
    );
}

#[path = "boundary_public_files.rs"]
mod public_files;

/// A barrel hop is judged by its own import kind. The consumer of
/// `src/kit/index.ts` imports `Shape` as a type, but the barrel forwards it
/// with a value re-export that the `kit` zone does not allow. The hop gets its
/// own finding, and the consumer does not get a second one.
#[test]
fn barrel_hop_uses_its_own_import_kind() {
    let root = fixture_path("boundary-reexport-hop-kind");
    let boundaries = BoundaryConfig {
        zones: vec![
            zone("ui", &["src/ui/**"]),
            zone("kit", &["src/kit/**"]),
            zone("core", &["src/core/**"]),
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["kit".to_string()],
                allow_type_only: vec![],
            },
            BoundaryRule {
                from: "kit".to_string(),
                allow: vec![],
                allow_type_only: vec!["core".to_string()],
            },
        ],
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/ui/App.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let pairs: std::collections::BTreeSet<(String, String)> = results
        .boundary_violations
        .iter()
        .map(|v| {
            (
                relative_to(&v.violation.from_path, &root),
                relative_to(&v.violation.to_path, &root),
            )
        })
        .collect();

    assert_eq!(
        pairs,
        pair_set(&[("src/kit/index.ts", "src/core/shape.ts")])
    );
}

/// A re-export edge has an empty `import_span` in the graph. The finding
/// must name the `export ... from` line, so a `fallow-ignore-next-line`
/// comment above that line suppresses it (issue #5818).
#[test]
fn re_export_violation_names_the_export_from_line() {
    let root = fixture_path("boundary-reexport-line");
    let boundaries = BoundaryConfig {
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "db".to_string(),
                patterns: vec!["src/db/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![BoundaryRule {
            from: "ui".to_string(),
            allow: vec![],
            allow_type_only: vec![],
        }],
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/index.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let lines: std::collections::BTreeSet<(String, u32)> = results
        .boundary_violations
        .iter()
        .map(|v| {
            let path = v
                .violation
                .from_path
                .strip_prefix(&root)
                .expect("finding path is inside the fixture")
                .to_string_lossy()
                .replace('\\', "/");
            (path, v.violation.line)
        })
        .collect();
    let expected: std::collections::BTreeSet<(String, u32)> = [
        ("src/ui/named.ts".to_string(), 3),
        ("src/ui/star.ts".to_string(), 3),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        lines, expected,
        "each re-export finding names its `export ... from` line, and the comment \
         above the re-export in suppressed.ts suppresses its finding"
    );
}

const BARREL_REEXPORT_FILES: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{"name":"boundary-reexport-barrel","private":true,"type":"module","main":"src/index.ts"}"#,
    ),
    (
        "src/db/repo.ts",
        "export const r = 1;\nexport const other = 2;\nexport default function dbDefault(): number { return 1; }\nexport interface DbType { id: number; }\n",
    ),
    ("src/db/star.ts", "export const starred = 1;\n"),
    (
        "src/lib/index.ts",
        "export { r, other, default } from '../db/repo';\nexport type { DbType } from '../db/repo';\nexport * from '../db/star';\nexport const helper = 1;\n",
    ),
    ("src/kit/index.ts", "export { r } from '../db/repo';\n"),
    (
        "src/ui/chain.ts",
        "export const d = 1;\n\nexport { r } from '../lib';\n",
    ),
    (
        "src/ui/imp.ts",
        "import { r } from '../lib';\nexport const e = r;\n",
    ),
    (
        "src/ui/alias-star.ts",
        "export const a = 1;\n\nexport { starred as uiStarred } from '../lib';\n",
    ),
    (
        "src/ui/default-reexport.ts",
        "export const def = 1;\n\nexport { default } from '../lib';\n",
    ),
    (
        "src/ui/type-only.ts",
        "export const t = 1;\n\nexport type { DbType } from '../lib';\n",
    ),
    (
        "src/ui/inline-type.ts",
        "export const it = 1;\n\nexport { type DbType } from '../lib';\n",
    ),
    (
        "src/ui/type-then-value.ts",
        "export const m = 1;\nexport type { DbType } from '../lib';\n\nexport { r } from '../lib';\n",
    ),
    (
        "src/ui/suppressed.ts",
        "export const s = 1;\n// fallow-ignore-next-line boundary-violation\nexport { r } from '../lib';\n",
    ),
    (
        "src/ui/allowed-local.ts",
        "export { helper } from '../lib';\n",
    ),
    (
        "src/ui/namespace-reexport.ts",
        "export * as libNs from '../lib';\n",
    ),
    ("src/ui/star-reexport.ts", "export * from '../lib';\n"),
    (
        "src/ui/direct-and-barrel.ts",
        "export { r } from '../db/repo';\nexport { other } from '../lib';\n",
    ),
    ("src/ui/via-kit.ts", "export { r } from '../kit';\n"),
    (
        "src/ui/renamed.ts",
        "export const rn = 1;\n\nexport { r as renamed } from '../lib';\n",
    ),
    (
        "src/ui/default-as.ts",
        "export const da = 1;\n\nexport { default as dbDefault } from '../lib';\n",
    ),
    (
        "src/ui/import-and-reexport.ts",
        "export { other } from '../lib';\nimport { r } from '../lib';\nexport const ir = r;\n",
    ),
    ("src/index.ts", "export const entry = 1;\n"),
];

fn barrel_reexport_findings(
    ui_allow_type_only: Vec<String>,
) -> std::collections::BTreeSet<(String, String, u32, Option<String>)> {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().to_path_buf();
    for (rel, content) in BARREL_REEXPORT_FILES {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("mkdir");
        std::fs::write(&path, content).expect("write fixture file");
    }
    let boundaries = BoundaryConfig {
        zones: vec![
            zone("ui", &["src/ui/**"]),
            zone("db", &["src/db/**"]),
            zone("kit", &["src/kit/**"]),
        ],
        rules: vec![
            BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["kit".to_string()],
                allow_type_only: ui_allow_type_only,
            },
            deny_all("kit"),
        ],
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/index.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    results
        .boundary_violations
        .iter()
        .map(|f| {
            let v = &f.violation;
            (
                relative_to(&v.from_path, &root),
                relative_to(&v.to_path, &root),
                v.line,
                v.via_path.as_deref().map(|via| relative_to(via, &root)),
            )
        })
        .collect()
}

/// A named or default re-export through a barrel resolves to the origin
/// module, names the barrel in `via_path`, anchors on the re-exported specifier
/// line, and honors `fallow-ignore-next-line` suppressions (issue #5830).
#[test]
fn re_export_through_barrel_reports_violation_with_via_path_and_line() {
    let found = barrel_reexport_findings(vec![]);
    let via = Some("src/lib/index.ts");
    let row = |from: &str, to: &str, line: u32, via: Option<&str>| {
        (
            from.to_string(),
            to.to_string(),
            line,
            via.map(str::to_string),
        )
    };
    let expected: std::collections::BTreeSet<_> = [
        row("src/ui/chain.ts", "src/db/repo.ts", 3, via),
        row("src/ui/imp.ts", "src/db/repo.ts", 1, via),
        row("src/ui/alias-star.ts", "src/db/star.ts", 3, via),
        row("src/ui/default-reexport.ts", "src/db/repo.ts", 3, via),
        row("src/ui/type-only.ts", "src/db/repo.ts", 3, via),
        row("src/ui/inline-type.ts", "src/db/repo.ts", 3, via),
        row("src/ui/type-then-value.ts", "src/db/repo.ts", 4, via),
        row("src/ui/direct-and-barrel.ts", "src/db/repo.ts", 1, None),
        row("src/kit/index.ts", "src/db/repo.ts", 1, None),
        row("src/ui/renamed.ts", "src/db/repo.ts", 3, via),
        row("src/ui/default-as.ts", "src/db/repo.ts", 3, via),
        row("src/ui/import-and-reexport.ts", "src/db/repo.ts", 2, via),
    ]
    .into_iter()
    .collect();
    assert_eq!(found, expected);
}

#[test]
fn re_export_through_barrel_keeps_allow_type_only_semantics() {
    let found = barrel_reexport_findings(vec!["db".to_string()]);
    assert!(
        !found
            .iter()
            .any(|(from, ..)| from == "src/ui/type-only.ts" || from == "src/ui/inline-type.ts"),
        "a type-only re-export through a barrel must use allowTypeOnly, got {found:?}"
    );
    assert!(
        found.contains(&(
            "src/ui/type-then-value.ts".to_string(),
            "src/db/repo.ts".to_string(),
            4,
            Some("src/lib/index.ts".to_string()),
        )),
        "a value re-export must override an earlier type-only re-export and anchor on the value line, got {found:?}"
    );
}

/// A finding on a multi-line import or re-export names the line of the
/// statement, not the line of the binding inside it. A
/// `fallow-ignore-next-line` comment above the statement then suppresses the
/// finding (issue #5831).
#[test]
fn multi_line_statement_violation_names_the_statement_line() {
    let root = fixture_path("boundary-multiline-statement-line");
    let boundaries = BoundaryConfig {
        zones: vec![
            BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
            BoundaryZone {
                name: "db".to_string(),
                patterns: vec!["src/db/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            },
        ],
        rules: vec![BoundaryRule {
            from: "ui".to_string(),
            allow: vec![],
            allow_type_only: vec![],
        }],
        ..BoundaryConfig::default()
    };
    let config = create_boundary_config_with_entry(root.clone(), boundaries, "src/index.ts");
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let lines: std::collections::BTreeSet<(String, u32)> = results
        .boundary_violations
        .iter()
        .map(|v| {
            let path = v
                .violation
                .from_path
                .strip_prefix(&root)
                .expect("finding path is inside the fixture")
                .to_string_lossy()
                .replace('\\', "/");
            (path, v.violation.line)
        })
        .collect();
    let expected: std::collections::BTreeSet<(String, u32)> = [
        ("src/ui/imp.ts".to_string(), 2),
        ("src/ui/re.ts".to_string(), 2),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        lines, expected,
        "each finding names the first line of its statement, and the comment \
         above each suppressed statement suppresses its finding"
    );
}
