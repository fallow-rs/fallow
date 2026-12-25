use super::*;
use fallow_types::extract::MemberKind;
use fallow_types::output_dead_code::*;
use fallow_types::results::*;
use std::path::PathBuf;

fn resolved_config(type_aware_enabled: bool) -> ResolvedConfig {
    let config: fallow_config::FallowConfig = serde_json::from_value(serde_json::json!({
        "typeAware": { "enabled": type_aware_enabled }
    }))
    .expect("config");
    config.resolve(
        PathBuf::from("/repo"),
        fallow_config::OutputFormat::Json,
        1,
        false,
        true,
        None,
    )
}

/// First match wins: CLI flag, then command-scoped config override, then
/// the top-level `typeAware.enabled` opt-in. The environment layer is not
/// exercised here because env vars are process-global across tests.
#[test]
fn type_aware_override_precedence_is_cli_then_scoped_config_then_config() {
    let cases: [(Option<bool>, Option<bool>, bool, bool); 6] = [
        // --no-type-aware beats every config layer.
        (Some(false), Some(true), true, false),
        // --type-aware beats a scoped opt-out.
        (Some(true), Some(false), false, true),
        // audit.typeAware=false keeps audit syntactic under typeAware.enabled=true.
        (None, Some(false), true, false),
        // audit.typeAware=true opts audit in alone.
        (None, Some(true), false, true),
        // Unset layers inherit typeAware.enabled.
        (None, None, true, true),
        (None, None, false, false),
    ];
    for (cli, scoped, config_enabled, expected) in cases {
        let mut config = resolved_config(config_enabled);
        apply_type_aware_overrides_from(
            None,
            fallow_config::OutputFormat::Json,
            &TypeAwareRequest {
                enabled: cli,
                config_override: scoped,
                projects: &[],
                require: None,
                finding_filters_active: false,
            },
            &mut config,
        )
        .expect("overrides should apply");
        assert_eq!(
            config.type_aware.enabled, expected,
            "cli={cli:?} scoped={scoped:?} config={config_enabled}"
        );
    }
}

/// Every command that decides type-aware analysis through
/// `apply_type_aware_overrides_from` (check, watch, fix, inspect) gets the
/// rule default of a type-aware run. Only a run whose filter flags select the
/// reported rules keeps the rule off.
#[test]
fn the_type_aware_decision_applies_the_private_type_leak_default() {
    for (enabled, filters, expected) in [
        (Some(true), false, Severity::Warn),
        (Some(true), true, Severity::Off),
        (Some(false), false, Severity::Off),
        (None, false, Severity::Off),
    ] {
        let mut config = resolved_config(false);
        apply_type_aware_overrides_from(
            None,
            fallow_config::OutputFormat::Json,
            &TypeAwareRequest {
                enabled,
                finding_filters_active: filters,
                ..TypeAwareRequest::default()
            },
            &mut config,
        )
        .expect("overrides should apply");
        assert_eq!(
            config.rules.private_type_leaks, expected,
            "enabled={enabled:?} filters={filters}"
        );
    }
}

#[test]
fn dependency_findings_are_reported_without_filters_or_with_a_dependency_filter() {
    let reports =
        |filters: &FindingFilters| filters.selection.selected().reports_dependency_findings();
    assert!(reports(&no_filters()));
    let mut files_only = no_filters();
    files_only.enable(Selector::UnusedFiles);
    assert!(!reports(&files_only));
    let mut unlisted = files_only;
    unlisted.enable(Selector::UnlistedDeps);
    assert!(reports(&unlisted));
    let mut unused = no_filters();
    unused.enable(Selector::UnusedDeps);
    assert!(reports(&unused));
}

fn no_filters() -> FindingFilters {
    FindingFilters::default()
}

#[test]
fn type_aware_summary_reports_clean_and_retained_outcomes() {
    let clean = fallow_types::envelope::TypeAwareMeta {
        candidate_count: 1,
        confirmed_used_count: 1,
        ..fallow_types::envelope::TypeAwareMeta::default()
    };
    assert_eq!(
        format_type_aware_summary(&clean),
        "Type-aware refinement: 1 candidate, 1 confirmed use, 0 preserved contracts, \
             0 candidates without static references (0 guarded fixes), 0 unresolved findings, \
             0 abstained findings"
    );

    let retained = fallow_types::envelope::TypeAwareMeta {
        candidate_count: 3,
        confirmed_used_count: 1,
        no_static_references_count: 1,
        fix_eligible_count: 1,
        unresolved_count: 1,
        ..fallow_types::envelope::TypeAwareMeta::default()
    };
    assert_eq!(
        format_type_aware_summary(&retained),
        "Type-aware refinement: 3 candidates, 1 confirmed use, 0 preserved contracts, \
             1 candidate without static references (1 guarded fix), 1 unresolved finding, \
             0 abstained findings"
    );

    let abstained = fallow_types::envelope::TypeAwareMeta {
        candidate_count: 2,
        contract_preserved_count: 1,
        abstained_count: 1,
        ..fallow_types::envelope::TypeAwareMeta::default()
    };
    assert_eq!(
        format_type_aware_summary(&abstained),
        "Type-aware refinement: 2 candidates, 0 confirmed uses, 1 preserved contract, \
             0 candidates without static references (0 guarded fixes), 0 unresolved findings, \
             1 abstained finding"
    );
}

#[test]
fn private_type_leaks_filter_opts_in_off_by_default_rule() {
    let mut rules = fallow_config::RulesConfig::default();
    assert_eq!(rules.private_type_leaks, fallow_config::Severity::Off);

    let mut filters = no_filters();
    filters.enable(Selector::PrivateTypeLeaks);
    filters.activate_explicit_opt_ins(&mut rules);

    assert_eq!(rules.private_type_leaks, fallow_config::Severity::Warn);
}

#[test]
fn deprecated_exports_selection_respects_the_configured_severity() {
    let mut filters = no_filters();
    filters.enable(Selector::DeprecatedExportsInUse);

    for (json, expected) in [
        ("{}", fallow_config::Severity::Warn),
        (
            r#"{"rules":{"deprecated-export-in-use":"off"}}"#,
            fallow_config::Severity::Off,
        ),
    ] {
        let mut rules = load_and_resolve_config_file(json).rules;
        filters.activate_explicit_opt_ins(&mut rules);
        assert_eq!(rules.deprecated_exports_in_use, expected, "{json}");
        assert_eq!(rules.private_type_leaks, fallow_config::Severity::Off);
    }
}

fn load_and_resolve_config_file(json: &str) -> ResolvedConfig {
    let dir = tempfile::tempdir().expect("tempdir");
    let config_path = dir.path().join(".fallowrc.json");
    std::fs::write(&config_path, json).expect("config file is written");
    fallow_config::FallowConfig::load(&config_path)
        .expect("config file loads")
        .resolve(
            dir.path().to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
}

#[test]
fn loaded_explicit_private_type_leaks_off_survives_resolve_and_type_aware_default() {
    let mut config = load_and_resolve_config_file(
        r#"{"typeAware": {"enabled": true}, "rules": {"private-type-leak": "off"}}"#,
    );
    assert!(config.type_aware.enabled);
    assert!(config.rules.private_type_leaks_configured);

    config.apply_type_aware_rule_defaults(false);

    assert_eq!(config.rules.private_type_leaks, Severity::Off);
}

#[test]
fn loaded_unset_private_type_leaks_defaults_on_after_resolve_under_type_aware() {
    let mut config = load_and_resolve_config_file(r#"{"typeAware": {"enabled": true}}"#);
    assert!(config.type_aware.enabled);
    assert!(!config.rules.private_type_leaks_configured);

    config.apply_type_aware_rule_defaults(false);

    assert_eq!(config.rules.private_type_leaks, Severity::Warn);
}

#[expect(
    clippy::too_many_lines,
    reason = "test fixture; linear setup/assert, length is not a maintainability concern"
)]
fn make_results() -> AnalysisResults {
    let mut r = AnalysisResults::default();
    r.unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: PathBuf::from("/project/src/a.ts"),
        }));
    r.unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: PathBuf::from("/project/src/b.ts"),
            export_name: "foo".into(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    r.unused_types
        .push(UnusedTypeFinding::with_actions(UnusedExport {
            path: PathBuf::from("/project/src/c.ts"),
            export_name: "MyType".into(),
            is_type_only: true,
            line: 5,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    r.unused_dependencies
        .push(UnusedDependencyFinding::with_actions(UnusedDependency {
            package_name: "lodash".into(),
            location: DependencyLocation::Dependencies,
            path: PathBuf::from("/project/package.json"),
            line: 5,
            used_in_workspaces: Vec::new(),
            declared_and_imported_in: Vec::new(),
        }));
    r.unused_dev_dependencies
        .push(UnusedDevDependencyFinding::with_actions(UnusedDependency {
            package_name: "jest".into(),
            location: DependencyLocation::DevDependencies,
            path: PathBuf::from("/project/package.json"),
            line: 5,
            used_in_workspaces: Vec::new(),
            declared_and_imported_in: Vec::new(),
        }));
    r.test_only_dependencies
        .push(TestOnlyDependencyFinding::with_actions(
            TestOnlyDependency {
                package_name: "msw".into(),
                path: PathBuf::from("/project/package.json"),
                line: 9,
            },
        ));
    r.unused_enum_members
        .push(UnusedEnumMemberFinding::with_actions(UnusedMember {
            path: PathBuf::from("/project/src/d.ts"),
            parent_name: "Status".into(),
            member_name: "Pending".into(),
            kind: MemberKind::EnumMember,
            line: 3,
            col: 0,
        }));
    r.unused_class_members
        .push(UnusedClassMemberFinding::with_actions(UnusedMember {
            path: PathBuf::from("/project/src/e.ts"),
            parent_name: "Service".into(),
            member_name: "helper".into(),
            kind: MemberKind::ClassMethod,
            line: 10,
            col: 0,
        }));
    r.unresolved_imports
        .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
            path: PathBuf::from("/project/src/f.ts"),
            specifier: "./missing".into(),
            line: 1,
            col: 0,
            specifier_col: 0,
        }));
    r.unlisted_dependencies
        .push(UnlistedDependencyFinding::with_actions(
            UnlistedDependency {
                package_name: "chalk".into(),
                imported_from: vec![ImportSite {
                    path: PathBuf::from("/project/src/g.ts"),
                    line: 1,
                    col: 0,
                }],
            },
        ));
    r.duplicate_exports
        .push(DuplicateExportFinding::with_actions(DuplicateExport {
            export_name: "helper".into(),
            locations: vec![
                DuplicateLocation {
                    path: PathBuf::from("/project/src/h.ts"),
                    line: 15,
                    col: 0,
                },
                DuplicateLocation {
                    path: PathBuf::from("/project/src/i.ts"),
                    line: 30,
                    col: 0,
                },
            ],
        }));
    r
}

#[test]
fn save_baseline_writes_trailing_newline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let baseline_path = dir.path().join("baseline.json");
    let mut results = make_results();

    handle_baseline(
        &mut results,
        &BaselineIo {
            save_path: Some(&baseline_path),
            load_path: None,
            config_path: None,
            command: "dead-code",
            config: &resolved_config(false),
            quiet: true,
            output: OutputFormat::Json,
            analysis_identity: &fallow_types::semantic::SemanticAnalysisIdentity::default(),
            scope_reasons: fallow_output::BaselineScopeReasons::empty(),
            filters: &FindingFilters::default(),
            selectors: &[],
            production: &fallow_types::sourced::Sourced::new(
                false,
                fallow_types::sourced::Source::Default { rule: "production" },
                fallow_types::sourced::Scope::Global,
            ),
        },
    )
    .expect("baseline save succeeds");

    let saved = std::fs::read_to_string(&baseline_path).expect("baseline is written");
    assert!(saved.ends_with('\n'));
    assert!(!saved.ends_with("\n\n"));
}

#[test]
fn no_filters_means_none_active() {
    assert!(!no_filters().any_active());
}

#[test]
fn every_dead_code_rule_or_group_registers_as_active() {
    for (name, rules) in fallow_types::rules::RuleSurface::DeadCode.names() {
        let filters = FindingFilters::from_names(&[name]);
        assert!(filters.any_active(), "{name}");
        assert_eq!(filters.selection.explicit(), rules, "{name}");
    }
}

#[test]
fn apply_no_active_filters_preserves_all_results() {
    let mut results = make_results();
    let original_total = results.total_findings();
    no_filters().apply(&mut results);
    assert_eq!(results.total_findings(), original_total);
}

#[test]
fn apply_unused_files_filter_keeps_only_unused_files() {
    let mut results = make_results();
    let mut f = no_filters();
    f.enable(Selector::UnusedFiles);
    f.apply(&mut results);

    assert_eq!(results.unused_files.len(), 1);
    assert!(results.unused_exports.is_empty());
    assert!(results.unused_types.is_empty());
    assert!(results.unused_dependencies.is_empty());
    assert!(results.unused_dev_dependencies.is_empty());
    assert!(results.test_only_dependencies.is_empty());
    assert!(results.unused_enum_members.is_empty());
    assert!(results.unused_class_members.is_empty());
    assert!(results.unresolved_imports.is_empty());
    assert!(results.unlisted_dependencies.is_empty());
    assert!(results.duplicate_exports.is_empty());
}

#[test]
fn unused_deps_excludes_used_packages() {
    let mut results = make_results();
    let mut f = no_filters();
    f.enable(Selector::UnusedDeps);
    f.apply(&mut results);

    assert_eq!(results.unused_dependencies.len(), 1);
    assert_eq!(results.unused_dev_dependencies.len(), 1);
    assert!(results.test_only_dependencies.is_empty());
    assert!(results.unused_files.is_empty());
    assert!(results.unused_exports.is_empty());
}

#[test]
fn apply_multiple_filters_keeps_selected_types() {
    let mut results = make_results();
    let mut f = no_filters();
    f.enable(Selector::UnusedFiles);
    f.enable(Selector::UnresolvedImports);
    f.apply(&mut results);

    assert_eq!(results.unused_files.len(), 1);
    assert_eq!(results.unresolved_imports.len(), 1);
    assert!(results.unused_exports.is_empty());
    assert!(results.unused_types.is_empty());
    assert!(results.duplicate_exports.is_empty());
}

#[test]
fn apply_circular_deps_filter_keeps_only_circular_deps() {
    let mut results = make_results();
    results.circular_dependencies.push(
        fallow_types::output_dead_code::CircularDependencyFinding::with_actions(
            fallow_types::results::CircularDependency {
                files: vec![
                    PathBuf::from("/project/src/a.ts"),
                    PathBuf::from("/project/src/b.ts"),
                ],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ),
    );
    let mut f = no_filters();
    f.enable(Selector::CircularDeps);
    f.apply(&mut results);

    assert_eq!(results.circular_dependencies.len(), 1);
    assert!(results.unused_files.is_empty());
    assert!(results.unused_exports.is_empty());
    assert!(results.unused_dependencies.is_empty());
}

#[test]
fn no_trace_options_means_none_active() {
    let t = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: false,
    };
    assert!(!t.any_active());
}

#[test]
fn trace_export_is_active() {
    let t = TraceOptions {
        trace_export: Some("src/foo.ts:bar".into()),
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: false,
    };
    assert!(t.any_active());
}

#[test]
fn performance_flag_is_active() {
    let t = TraceOptions {
        trace_export: None,
        trace_file: None,
        trace_dependency: None,
        impact_closure: None,
        symbol_impact: None,
        performance: true,
    };
    assert!(t.any_active());
}

#[test]
fn apply_boundary_violations_filter() {
    let mut results = make_results();
    results.boundary_violations.push(
        fallow_types::output_dead_code::BoundaryViolationFinding::with_actions(
            fallow_types::results::BoundaryViolation {
                from_path: PathBuf::from("/project/src/bad.ts"),
                to_path: PathBuf::from("/project/lib/secret.ts"),
                from_zone: "src".to_string(),
                to_zone: "lib".to_string(),
                import_specifier: "../lib/secret".to_string(),
                line: 1,
                col: 0,
                via_path: None,
                reason: fallow_types::results::BoundaryViolationReason::DisallowedZone,
                public_files: vec![],
            },
        ),
    );
    let mut f = no_filters();
    f.enable(Selector::BoundaryViolations);
    f.apply(&mut results);

    assert_eq!(results.boundary_violations.len(), 1);
    assert!(results.unused_files.is_empty());
    assert!(results.unused_exports.is_empty());
    assert!(results.unused_dependencies.is_empty());
    assert!(results.circular_dependencies.is_empty());
}

#[test]
fn apply_all_filter_types_simultaneously() {
    let mut results = make_results();
    results.circular_dependencies.push(
        fallow_types::output_dead_code::CircularDependencyFinding::with_actions(
            fallow_types::results::CircularDependency {
                files: vec![
                    PathBuf::from("/project/src/a.ts"),
                    PathBuf::from("/project/src/b.ts"),
                ],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ),
    );
    results.boundary_violations.push(
        fallow_types::output_dead_code::BoundaryViolationFinding::with_actions(
            fallow_types::results::BoundaryViolation {
                from_path: PathBuf::from("/project/src/x.ts"),
                to_path: PathBuf::from("/project/lib/y.ts"),
                from_zone: "src".to_string(),
                to_zone: "lib".to_string(),
                import_specifier: "../lib/y".to_string(),
                line: 1,
                col: 0,
                via_path: None,
                reason: fallow_types::results::BoundaryViolationReason::DisallowedZone,
                public_files: vec![],
            },
        ),
    );

    let f = FindingFilters {
        selection: fallow_types::finding_filter_set::Selection::Only(
            fallow_types::finding_filter_set::Selection::Default.selected(),
        ),
        ..FindingFilters::default()
    };
    let total_before = results.total_findings();
    f.apply(&mut results);
    assert_eq!(results.total_findings(), total_before);
}

#[test]
fn apply_unused_deps_clears_optional_and_type_only() {
    let mut results = make_results();
    results
        .unused_optional_dependencies
        .push(UnusedOptionalDependencyFinding::with_actions(
            UnusedDependency {
                package_name: "fsevents".into(),
                location: DependencyLocation::OptionalDependencies,
                path: PathBuf::from("/project/package.json"),
                line: 5,
                used_in_workspaces: Vec::new(),
                declared_and_imported_in: Vec::new(),
            },
        ));
    results.type_only_dependencies.push(
        fallow_types::output_dead_code::TypeOnlyDependencyFinding::with_actions(
            TypeOnlyDependency {
                package_name: "zod".into(),
                path: PathBuf::from("/project/package.json"),
                line: 8,
                declared_and_imported_in: Vec::new(),
            },
        ),
    );

    let mut f = no_filters();
    f.enable(Selector::UnusedExports); // Only keep unused exports
    f.apply(&mut results);

    assert!(results.unused_dependencies.is_empty());
    assert!(results.unused_dev_dependencies.is_empty());
    assert!(results.unused_optional_dependencies.is_empty());
    assert!(results.type_only_dependencies.is_empty());
    assert_eq!(results.unused_exports.len(), 1);
}

#[test]
fn type_aware_summary_names_the_constant_parameter_evidence() {
    let meta = fallow_types::envelope::TypeAwareMeta {
        call_evidence: Some(fallow_types::envelope::TypeAwareCallEvidenceMeta {
            default_candidates: 3,
            method_candidates: 2,
            findings: 1,
            ..fallow_types::envelope::TypeAwareCallEvidenceMeta::default()
        }),
        ..fallow_types::envelope::TypeAwareMeta::default()
    };
    assert!(
        format_type_aware_summary(&meta)
            .ends_with("; 5 constant-parameter candidates checked, 1 finding with type evidence")
    );
}

#[test]
fn check_shares_parsed_modules_with_health() {
    let check = include_str!("mod.rs");
    let pipeline = include_str!("../../../engine/src/programmatic/runtime/dead_code_pipeline.rs");
    let runner = include_str!("../../../engine/src/programmatic/runtime/dead_code.rs");
    assert!(
        check.contains("DeadCodeRetention::Health")
            && check.contains("programmatic::DeadCodePipeline {")
            && check.contains("programmatic::SessionDeadCode {")
            && pipeline.contains("run_dead_code(request)")
            && runner.contains(".analyze_dead_code_with_shared_artifacts(true, true)")
            && !runner.contains(".analyze_dead_code_with_artifacts(true, true)")
            && !check.contains(".analyze_dead_code_with_artifacts(true, true)"),
        "check must hand the parsed modules of the session to health without a copy: an owned \
         copy holds every module twice and raises the peak memory of a combined run"
    );
}
