use std::path::PathBuf;

use super::*;
use fallow_config::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_types::output_dead_code::{
    BoundaryViolationFinding, CircularDependencyFinding, DuplicateExportFinding,
    NamespaceEscapeFinding, PrivateTypeLeakFinding, UnlistedDependencyFinding,
    UnusedClassMemberFinding, UnusedEnumMemberFinding, UnusedExportFinding, UnusedFileFinding,
    UnusedTypeFinding,
};
use fallow_types::results::{
    BoundaryViolation, CircularDependency, DuplicateExport, DuplicateLocation, ImportSite,
    NamespaceEscape, NamespaceEscapeReason, PrivateTypeLeak, UnlistedDependency, UnusedExport,
    UnusedFile, UnusedMember,
};

#[test]
fn finding_id_filter_keeps_request_order_and_drops_duplicates() {
    let a = "dc1:unused-export:0123456789abcdef";
    let b = "dc1:unused-file:0123456789abcdef~1";

    let filter = FindingIdFilter::parse(&[b, a, b])
        .expect("valid ids")
        .expect("a filter");

    assert_eq!(filter.requested, vec![b.to_owned(), a.to_owned()]);
    assert_eq!(FindingIdFilter::parse::<&str>(&[]), Ok(None));
}

#[test]
fn normalized_text_ignores_line_endings_and_trailing_newlines() {
    assert_eq!(normalized_text(b"dist\r\nbuild\r\n"), "dist\nbuild");
    assert_eq!(normalized_text(b"dist\nbuild\n\n"), "dist\nbuild");
    assert_eq!(normalized_text(b"dist\nbuild"), "dist\nbuild");
    assert_ne!(
        normalized_text(b"dist\nbuild"),
        normalized_text(b"dist\nbuilt")
    );
}

#[test]
fn a_crlf_checkout_has_the_same_fingerprint_as_an_lf_checkout() {
    let write_project = |line_end: &str| {
        let dir = tempfile::tempdir().expect("project");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("src");
        std::fs::write(
            root.join(".gitignore"),
            format!("dist{line_end}coverage{line_end}"),
        )
        .expect("gitignore");
        std::fs::write(
            root.join("package.json"),
            format!("{{{line_end}  \"name\": \"crlf\"{line_end}}}{line_end}"),
        )
        .expect("package.json");
        dir
    };
    let config_at = |root: &std::path::Path| {
        fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    };
    let lf = write_project("\n");
    let crlf = write_project("\r\n");

    assert_eq!(
        analysis_fingerprint_for_version(&config_at(lf.path()), "1.0.0"),
        analysis_fingerprint_for_version(&config_at(crlf.path()), "1.0.0")
    );
}

#[test]
fn a_tsconfig_extends_target_outside_the_walk_is_an_input() {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".config")).expect("hidden dir");
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{ "extends": "./.config/tsconfig.base.json" }"#,
    )
    .expect("tsconfig");
    let base = root.join(".config/tsconfig.base.json");
    std::fs::write(&base, r#"{ "compilerOptions": { "baseUrl": "." } }"#).expect("base");
    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let before = analysis_fingerprint_for_version(&config, "1.0.0");

    std::fs::write(&base, r#"{ "compilerOptions": { "baseUrl": "src" } }"#).expect("edit");

    assert_ne!(analysis_fingerprint_for_version(&config, "1.0.0"), before);
}

#[test]
fn analysis_fingerprint_depends_on_the_version_and_hidden_rules_but_not_on_the_root() {
    let config_at = |root: &std::path::Path| {
        fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        )
    };
    let a = tempfile::tempdir().expect("project a");
    let b = tempfile::tempdir().expect("project b");
    let config_a = config_at(a.path());
    let config_b = config_at(b.path());

    let base = analysis_fingerprint_for_version(&config_a, "1.0.0");
    assert!(base.starts_with("af1:"), "{base}");
    assert_eq!(base, analysis_fingerprint_for_version(&config_a, "1.0.0"));
    assert_eq!(base, analysis_fingerprint_for_version(&config_b, "1.0.0"));
    assert_ne!(base, analysis_fingerprint_for_version(&config_a, "1.0.1"));

    let mut config_set = config_at(a.path());
    config_set.rules.low_signal_tests_configured = true;
    assert_ne!(base, analysis_fingerprint_for_version(&config_set, "1.0.0"));
}

#[test]
fn finding_id_filter_refuses_a_malformed_id() {
    let error =
        FindingIdFilter::parse(&["dc1:unused-export:helper"]).expect_err("malformed id refused");

    assert!(error.contains("dc1:unused-export:helper"), "{error}");
}

#[test]
fn finding_id_rule_is_off_reads_rules_and_overrides() {
    let id = "dc1:unused-export:0123456789abcdef";
    let mut config = fallow_config::FallowConfig::default().resolve(
        PathBuf::from("/repo"),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    assert!(!finding_id_rule_is_off(id, &config));

    config.rules.unused_exports = Severity::Off;
    assert!(finding_id_rule_is_off(id, &config));
    assert!(!finding_id_rule_is_off(
        "dc1:unused-file:0123456789abcdef",
        &config
    ));

    let with_override = serde_json::from_str::<fallow_config::FallowConfig>(
        r#"{"overrides":[{"files":["src/a.ts"],"rules":{"unused-export":"off"}}]}"#,
    )
    .expect("config parses")
    .resolve(
        PathBuf::from("/repo"),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    assert!(finding_id_rule_is_off(id, &with_override));
}

#[test]
fn workspace_filter_keeps_findings_under_workspace_root() {
    let root = PathBuf::from("/repo/packages/app");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: root.join("src/unused.ts"),
        }));
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: PathBuf::from("/repo/packages/docs/src/unused.ts"),
        }));

    filter_to_workspaces(&mut results, &vec![root.clone()].into());

    assert_eq!(results.unused_files.len(), 1);
    assert_eq!(
        results.unused_files[0].file.path,
        root.join("src/unused.ts")
    );
}

#[test]
fn configured_filter_removes_findings_added_after_engine_analysis() {
    let project = tempfile::tempdir().expect("project");
    let config = serde_json::from_str::<fallow_config::FallowConfig>(
        r#"{"ignoreFindings":["src/hidden.ts"]}"#,
    )
    .expect("config parses")
    .resolve(
        project.path().to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let mut results = AnalysisResults::default();
    results
        .private_type_leaks
        .push(PrivateTypeLeakFinding::with_actions(PrivateTypeLeak {
            path: project.path().join("src/hidden.ts"),
            export_name: "publicApi".to_string(),
            type_name: "PrivateShape".to_string(),
            line: 1,
            col: 0,
            span_start: 0,
            semantic: None,
        }));
    results
        .boundary_violations
        .push(BoundaryViolationFinding::with_actions(BoundaryViolation {
            from_path: project.path().join("src/hidden.ts"),
            to_path: project.path().join("src/data.ts"),
            from_zone: "ui".to_string(),
            to_zone: "data".to_string(),
            import_specifier: "./data".to_string(),
            line: 1,
            col: 0,
            via_path: None,
            reason: fallow_types::results::BoundaryViolationReason::DisallowedZone,
            public_files: vec![],
        }));

    filter_configured_ignored_findings(&mut results, &config);

    assert!(results.private_type_leaks.is_empty());
    assert_eq!(results.boundary_violations.len(), 1);
}

fn unmatched_patterns(diagnostics: &[WorkspaceDiagnostic]) -> Vec<(&'static str, String)> {
    diagnostics
        .iter()
        .filter_map(|diagnostic| match &diagnostic.kind {
            WorkspaceDiagnosticKind::IgnoreFindingsPatternUnmatched { pattern } => {
                Some(("ignoreFindings", pattern.clone()))
            }
            WorkspaceDiagnosticKind::IgnoreDependenciesGlobUnmatched { pattern } => {
                Some(("ignoreDependencies", pattern.clone()))
            }
            _ => None,
        })
        .collect()
}

fn write_manifest(root: &Path, dependencies: &str) {
    std::fs::write(
        root.join("package.json"),
        format!(
            r#"{{"name":"app","private":true,"main":"src/index.ts","dependencies":{dependencies}}}"#
        ),
    )
    .expect("write package.json");
}

#[test]
fn config_pattern_diagnostics_describe_the_latest_pass_only() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(root.join("src/index.ts"), "export const main = 1;\n").expect("write entry");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 1;\n").expect("write orphan");
    write_manifest(root, r#"{"@acme/lib":"1.0.0"}"#);
    let config = serde_json::from_str::<fallow_config::FallowConfig>(
        r#"{"ignoreDependencies":["@acme/*","@typo/*"],"ignoreFindings":["src/legcy/**"]}"#,
    )
    .expect("config parses")
    .resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    crate::session::AnalysisSession::from_resolved_config(config.clone())
        .expect("session")
        .analyze_dead_code()
        .expect("first pass");
    assert_eq!(
        unmatched_patterns(&config_pattern_diagnostics(&config, true)),
        vec![
            ("ignoreFindings", "src/legcy/**".to_owned()),
            ("ignoreDependencies", "@typo/*".to_owned()),
        ]
    );
    assert_eq!(
        unmatched_patterns(&config_pattern_diagnostics(&config, false)),
        vec![("ignoreFindings", "src/legcy/**".to_owned())],
        "a run that reports no dependency findings omits the dependency globs"
    );

    // A long-lived process keeps the config. The second pass must not
    // inherit the `@acme/*` hit of the first pass.
    write_manifest(root, r#"{"react":"1.0.0"}"#);
    crate::session::AnalysisSession::from_resolved_config(config.clone())
        .expect("session")
        .analyze_dead_code()
        .expect("second pass");
    assert_eq!(
        unmatched_patterns(&config_pattern_diagnostics(&config, true)),
        vec![
            ("ignoreFindings", "src/legcy/**".to_owned()),
            ("ignoreDependencies", "@acme/*".to_owned()),
            ("ignoreDependencies", "@typo/*".to_owned()),
        ]
    );
}

fn config_with_override(
    pattern: &str,
    configure: impl FnOnce(&mut fallow_config::PartialRulesConfig),
) -> ResolvedConfig {
    let mut partial = fallow_config::PartialRulesConfig::default();
    configure(&mut partial);
    fallow_config::FallowConfig {
        rules: RulesConfig {
            private_type_leaks: Severity::Warn,
            ..RulesConfig::default()
        },
        overrides: vec![fallow_config::ConfigOverride {
            files: vec![pattern.to_string()],
            rules: partial,
        }],
        ..fallow_config::FallowConfig::default()
    }
    .resolve(
        PathBuf::from("/project"),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    )
}

fn unused_export(path: &str) -> UnusedExportFinding {
    UnusedExportFinding::with_actions(UnusedExport {
        path: PathBuf::from(path),
        export_name: "Unused".to_string(),
        is_type_only: false,
        line: 1,
        col: 0,
        span_start: 0,
        is_re_export: false,
        deprecated: false,
        deprecated_reason: None,
    })
}

fn private_type_leak(path: &str) -> PrivateTypeLeakFinding {
    PrivateTypeLeakFinding::with_actions(PrivateTypeLeak {
        path: PathBuf::from(path),
        export_name: "Unused".to_string(),
        type_name: "Props".to_string(),
        line: 1,
        col: 0,
        span_start: 0,
        semantic: None,
    })
}

fn overridden_fixture() -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(unused_export("/project/src/ui/kit.ts"));
    results
        .unused_exports
        .push(unused_export("/project/src/lib/util.ts"));
    results
        .private_type_leaks
        .push(private_type_leak("/project/src/ui/kit.ts"));
    results
        .private_type_leaks
        .push(private_type_leak("/project/src/lib/util.ts"));
    results
}

#[test]
fn rule_severities_drop_findings_only_on_overridden_paths() {
    let config = config_with_override("src/ui/**", |rules| {
        rules.unused_exports = Some(Severity::Off);
        rules.private_type_leaks = Some(Severity::Off);
    });
    let mut results = overridden_fixture();

    apply_rule_severities(&mut results, &config);

    assert_eq!(
        results
            .unused_exports
            .iter()
            .map(|finding| finding.export.path.clone())
            .collect::<Vec<_>>(),
        vec![PathBuf::from("/project/src/lib/util.ts")]
    );
    assert_eq!(
        results
            .private_type_leaks
            .iter()
            .map(|finding| finding.leak.path.clone())
            .collect::<Vec<_>>(),
        vec![PathBuf::from("/project/src/lib/util.ts")]
    );
}

#[test]
fn rule_severities_are_idempotent() {
    // The editor path resolves severities once after analysis and again
    // after type-aware reconciliation, so a second pass must not change
    // the result set.
    let config = config_with_override("src/ui/**", |rules| {
        rules.unused_exports = Some(Severity::Off);
        rules.private_type_leaks = Some(Severity::Off);
    });

    let mut once = overridden_fixture();
    apply_rule_severities(&mut once, &config);
    let mut twice = overridden_fixture();
    apply_rule_severities(&mut twice, &config);
    apply_rule_severities(&mut twice, &config);

    assert_eq!(
        once.unused_exports
            .iter()
            .map(|finding| finding.export.path.clone())
            .collect::<Vec<_>>(),
        twice
            .unused_exports
            .iter()
            .map(|finding| finding.export.path.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        once.private_type_leaks
            .iter()
            .map(|finding| finding.leak.path.clone())
            .collect::<Vec<_>>(),
        twice
            .private_type_leaks
            .iter()
            .map(|finding| finding.leak.path.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn rule_severities_keep_a_cycle_when_any_member_file_stays_enabled() {
    let config = config_with_override("src/ui/**", |rules| {
        rules.circular_dependencies = Some(Severity::Off);
    });
    let mut results = AnalysisResults::default();
    results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![
                    PathBuf::from("/project/src/ui/a.ts"),
                    PathBuf::from("/project/src/lib/b.ts"),
                ],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ));
    results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![
                    PathBuf::from("/project/src/ui/c.ts"),
                    PathBuf::from("/project/src/ui/d.ts"),
                ],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ));

    apply_rule_severities(&mut results, &config);

    assert_eq!(results.circular_dependencies.len(), 1);
    assert_eq!(
        results.circular_dependencies[0].cycle.files[0],
        PathBuf::from("/project/src/ui/a.ts")
    );
}

#[test]
fn rule_severities_clear_base_rules_without_overrides() {
    let config = fallow_config::FallowConfig {
        rules: RulesConfig {
            unused_exports: Severity::Off,
            private_type_leaks: Severity::Warn,
            ..RulesConfig::default()
        },
        ..fallow_config::FallowConfig::default()
    }
    .resolve(
        PathBuf::from("/project"),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let mut results = overridden_fixture();

    apply_rule_severities(&mut results, &config);

    assert!(results.unused_exports.is_empty());
    assert_eq!(results.private_type_leaks.len(), 2);
}

const DEAD_FILE: &str = "/project/src/dead.ts";
const LIVE_FILE: &str = "/project/src/live.ts";

fn resolve(config: fallow_config::FallowConfig) -> ResolvedConfig {
    config.resolve(
        PathBuf::from("/project"),
        fallow_config::OutputFormat::Human,
        1,
        true,
        true,
        None,
    )
}

fn member(path: &str, kind: fallow_types::extract::MemberKind) -> UnusedMember {
    UnusedMember {
        path: PathBuf::from(path),
        parent_name: "Parent".to_string(),
        member_name: "member".to_string(),
        kind,
        line: 2,
        col: 0,
    }
}

fn unused_type(path: &str) -> UnusedTypeFinding {
    let mut export = unused_export(path).export;
    export.is_type_only = true;
    UnusedTypeFinding::with_actions(export)
}

/// One finding of each cascade kind in `DEAD_FILE` and in `LIVE_FILE`,
/// plus findings of other kinds that touch `DEAD_FILE`.
fn cascade_fixture() -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: PathBuf::from(DEAD_FILE),
        }));
    for path in [DEAD_FILE, LIVE_FILE] {
        results.unused_exports.push(unused_export(path));
        results.unused_types.push(unused_type(path));
        results
            .unused_enum_members
            .push(UnusedEnumMemberFinding::with_actions(member(
                path,
                fallow_types::extract::MemberKind::EnumMember,
            )));
        results
            .unused_class_members
            .push(UnusedClassMemberFinding::with_actions(member(
                path,
                fallow_types::extract::MemberKind::ClassMethod,
            )));
    }
    results
        .duplicate_exports
        .push(DuplicateExportFinding::with_actions(DuplicateExport {
            export_name: "Shared".to_string(),
            locations: [DEAD_FILE, LIVE_FILE]
                .iter()
                .map(|path| DuplicateLocation {
                    path: PathBuf::from(path),
                    line: 1,
                    col: 0,
                })
                .collect(),
        }));
    results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![PathBuf::from(DEAD_FILE), PathBuf::from(LIVE_FILE)],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ));
    results
        .unlisted_dependencies
        .push(UnlistedDependencyFinding::with_actions(
            UnlistedDependency {
                package_name: "left-pad".to_string(),
                imported_from: vec![ImportSite {
                    path: PathBuf::from(DEAD_FILE),
                    line: 1,
                    col: 0,
                }],
            },
        ));
    results
        .boundary_violations
        .push(BoundaryViolationFinding::with_actions(BoundaryViolation {
            from_path: PathBuf::from(DEAD_FILE),
            to_path: PathBuf::from(LIVE_FILE),
            from_zone: "ui".to_string(),
            to_zone: "data".to_string(),
            import_specifier: "./live".to_string(),
            line: 1,
            col: 0,
            via_path: None,
            reason: fallow_types::results::BoundaryViolationReason::DisallowedZone,
            public_files: vec![],
        }));
    results
}

fn cascade_paths(results: &AnalysisResults) -> Vec<Vec<PathBuf>> {
    vec![
        results
            .unused_exports
            .iter()
            .map(|f| f.export.path.clone())
            .collect(),
        results
            .unused_types
            .iter()
            .map(|f| f.export.path.clone())
            .collect(),
        results
            .unused_enum_members
            .iter()
            .map(|f| f.member.path.clone())
            .collect(),
        results
            .unused_class_members
            .iter()
            .map(|f| f.member.path.clone())
            .collect(),
    ]
}

#[test]
fn rule_pass_hides_the_cascade_kinds_of_unused_files() {
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();

    apply_rule_severities(&mut results, &config);

    let live = vec![PathBuf::from(LIVE_FILE)];
    assert_eq!(cascade_paths(&results), vec![live; 4]);
    assert_eq!(results.cascade_hidden, 4);
    assert_eq!(results.cascade.hidden.len(), 4);
    assert_eq!(results.unused_files.len(), 1, "the unused file stays");
}

#[test]
fn rule_pass_keeps_other_kinds_in_unused_files() {
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();

    apply_rule_severities(&mut results, &config);

    assert_eq!(results.duplicate_exports.len(), 1);
    assert_eq!(results.circular_dependencies.len(), 1);
    assert_eq!(results.unlisted_dependencies.len(), 1);
    assert_eq!(results.boundary_violations.len(), 1);
}

#[test]
fn show_cascade_keeps_every_finding() {
    let config = resolve(fallow_config::FallowConfig {
        show_cascade: true,
        ..fallow_config::FallowConfig::default()
    });
    let mut results = cascade_fixture();

    apply_rule_severities(&mut results, &config);

    let both = vec![PathBuf::from(DEAD_FILE), PathBuf::from(LIVE_FILE)];
    assert_eq!(cascade_paths(&results), vec![both; 4]);
    assert_eq!(results.cascade_hidden, 0);
}

#[test]
fn unused_files_rule_off_for_the_file_keeps_its_findings() {
    let config = config_with_override("src/dead.ts", |rules| {
        rules.unused_files = Some(Severity::Off);
    });
    let mut results = cascade_fixture();

    apply_rule_severities(&mut results, &config);

    assert!(results.unused_files.is_empty());
    let both = vec![PathBuf::from(DEAD_FILE), PathBuf::from(LIVE_FILE)];
    assert_eq!(cascade_paths(&results), vec![both; 4]);
    assert_eq!(results.cascade_hidden, 0);
}

#[test]
fn a_suppressed_unused_file_still_hides_its_findings() {
    // An inline `fallow-ignore-file unused-file` comment removes the file
    // from `unused_files`, and the detector records it as suppressed.
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();
    results.unused_files.clear();
    results.cascade.suppressed_unused_files = vec![PathBuf::from(DEAD_FILE)];

    apply_rule_severities(&mut results, &config);

    let live = vec![PathBuf::from(LIVE_FILE)];
    assert_eq!(cascade_paths(&results), vec![live; 4]);
    assert_eq!(results.cascade_hidden, 4);
}

#[test]
fn a_file_missing_from_the_report_hides_nothing() {
    // A rule filter without `unused-files`, a scope or a rule can
    // remove the unused file from the report. Its findings must then stay,
    // or the report loses them without a pointer to the file.
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();
    results.unused_files.clear();

    apply_rule_severities(&mut results, &config);

    let both = vec![PathBuf::from(DEAD_FILE), PathBuf::from(LIVE_FILE)];
    assert_eq!(cascade_paths(&results), vec![both; 4]);
    assert_eq!(results.cascade_hidden, 0);
}

#[test]
fn cascade_hiding_is_idempotent() {
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();

    apply_rule_severities(&mut results, &config);
    apply_rule_severities(&mut results, &config);

    assert_eq!(results.cascade_hidden, 4);
    assert_eq!(results.cascade.hidden.len(), 4);
}

#[test]
fn cascade_hidden_serializes_only_when_not_zero() {
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = cascade_fixture();
    let before = serde_json::to_value(&results).expect("serializes");
    assert!(before.get("cascade_hidden").is_none());

    apply_rule_severities(&mut results, &config);

    let after = serde_json::to_value(&results).expect("serializes");
    assert_eq!(after["cascade_hidden"], 4);
    assert!(after.get("cascade").is_none());
}

fn namespace_escape(path: &str) -> NamespaceEscapeFinding {
    NamespaceEscapeFinding::with_actions(NamespaceEscape {
        path: PathBuf::from(path),
        line: 1,
        col: 7,
        local_name: "lib".to_string(),
        module: PathBuf::from("/project/src/lib.ts"),
        hidden_exports: 1,
        reason: NamespaceEscapeReason::WholeObjectUse,
    })
}

fn namespace_escape_cascade_fixture() -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: PathBuf::from(DEAD_FILE),
        }));
    for path in [DEAD_FILE, LIVE_FILE] {
        results.namespace_escapes.push(namespace_escape(path));
    }
    results
}

#[test]
fn rule_pass_hides_namespace_escapes_of_unused_files() {
    let config = resolve(fallow_config::FallowConfig {
        rules: RulesConfig {
            namespace_escapes: Severity::Error,
            ..RulesConfig::default()
        },
        ..fallow_config::FallowConfig::default()
    });
    let mut results = namespace_escape_cascade_fixture();

    apply_rule_severities(&mut results, &config);

    let paths: Vec<PathBuf> = results
        .namespace_escapes
        .iter()
        .map(|f| f.escape.path.clone())
        .collect();
    assert_eq!(paths, vec![PathBuf::from(LIVE_FILE)]);
    assert_eq!(results.cascade_hidden, 1);
    assert_eq!(results.cascade.hidden.len(), 1);

    // Calling the rule pass a second time does not double-count the hidden escape.
    apply_rule_severities(&mut results, &config);
    assert_eq!(results.cascade_hidden, 1);
    assert_eq!(results.cascade.hidden.len(), 1);

    // Restoring cascade findings returns the hidden escape and clears the count.
    results.restore_cascade_findings();
    assert_eq!(results.namespace_escapes.len(), 2);
    assert_eq!(results.cascade_hidden, 0);
    assert!(results.cascade.hidden.is_empty());
}

#[test]
fn namespace_escapes_rule_off_does_not_inflate_cascade_hidden() {
    let config = resolve(fallow_config::FallowConfig::default());
    let mut results = namespace_escape_cascade_fixture();

    apply_rule_severities(&mut results, &config);

    assert!(results.namespace_escapes.is_empty());
    assert_eq!(results.cascade_hidden, 0);
    assert!(results.cascade.hidden.is_empty());
}

#[test]
fn show_cascade_and_suppressed_unused_file_apply_to_namespace_escapes() {
    let rules = RulesConfig {
        namespace_escapes: Severity::Warn,
        ..RulesConfig::default()
    };

    let shown_config = resolve(fallow_config::FallowConfig {
        rules: rules.clone(),
        show_cascade: true,
        ..fallow_config::FallowConfig::default()
    });
    let mut shown = namespace_escape_cascade_fixture();
    apply_rule_severities(&mut shown, &shown_config);
    assert_eq!(shown.namespace_escapes.len(), 2);
    assert_eq!(shown.cascade_hidden, 0);

    let hidden_config = resolve(fallow_config::FallowConfig {
        rules,
        ..fallow_config::FallowConfig::default()
    });
    let mut suppressed = namespace_escape_cascade_fixture();
    suppressed.unused_files.clear();
    suppressed.cascade.suppressed_unused_files = vec![PathBuf::from(DEAD_FILE)];
    apply_rule_severities(&mut suppressed, &hidden_config);
    assert_eq!(suppressed.namespace_escapes.len(), 1);
    assert_eq!(
        suppressed.namespace_escapes[0].escape.path,
        PathBuf::from(LIVE_FILE)
    );
    assert_eq!(suppressed.cascade_hidden, 1);
}

#[test]
fn apply_scope_resolves_component_severities_before_the_diff() {
    let config = resolve(
        serde_json::from_str(r#"{ "rules": { "thin-wrapper": "error" } }"#).expect("config parses"),
    );
    let diff = fallow_output::DiffIndex::from_unified_diff(
        "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,0 +1,1 @@\n+x\n",
    );
    let mut results = AnalysisResults::default();
    for (file, line) in [("/project/src/old.ts", 3), ("/project/src/a.ts", 1)] {
        results.thin_wrappers.push(
            fallow_types::output_dead_code::ThinWrapperFinding::with_actions(
                fallow_types::results::ThinWrapper {
                    file: PathBuf::from(file),
                    line,
                    component: "Wrapper".to_owned(),
                    child_component: "Child".to_owned(),
                },
            ),
        );
    }
    let scope = DeadCodeScope {
        workspace_roots: None,
        changes: None,
        diff: Some((&diff, std::path::Path::new("/project"))),
        files: None,
    };
    apply_scope(&mut results, &scope, &config);
    let kept: Vec<_> = results
        .thin_wrappers
        .iter()
        .map(|finding| finding.wrapper.file.clone())
        .collect();
    assert_eq!(kept, vec![PathBuf::from("/project/src/a.ts")]);
}

#[test]
fn filter_to_workspaces_narrows_component_findings() {
    let root = PathBuf::from("/repo/packages/app");
    let mut results = AnalysisResults::default();
    for path in [
        root.join("src/x.ts"),
        PathBuf::from("/repo/packages/docs/src/x.ts"),
    ] {
        results.thin_wrappers.push(
            fallow_types::output_dead_code::ThinWrapperFinding::with_actions(
                fallow_types::results::ThinWrapper {
                    file: path.clone(),
                    line: 5,
                    component: "Wrapper".to_owned(),
                    child_component: "Child".to_owned(),
                },
            ),
        );
        results.duplicate_prop_shapes.push(
            fallow_types::output_dead_code::DuplicatePropShapeFinding::with_actions(
                fallow_types::results::DuplicatePropShape {
                    file: path.clone(),
                    line: 5,
                    component: "Card".to_owned(),
                    shape: vec!["title".to_owned()],
                    group_size: 2,
                    sharing_components: Vec::new(),
                },
            ),
        );
        results.prop_drilling_chains.push(
            fallow_types::output_dead_code::PropDrillingChainFinding::with_actions(
                fallow_types::results::PropDrillingChain {
                    prop: "user".to_owned(),
                    depth: 1,
                    hops: vec![fallow_types::results::PropDrillHop {
                        file: path,
                        line: 5,
                        component: "Hop".to_owned(),
                    }],
                },
            ),
        );
    }

    filter_to_workspaces(&mut results, &vec![root].into());

    assert_eq!(results.thin_wrappers.len(), 1);
    assert_eq!(results.duplicate_prop_shapes.len(), 1);
    assert_eq!(results.prop_drilling_chains.len(), 1);
}

/// The fingerprint of a project at `root`, or `None` when the computation does
/// not end within a short limit.
#[cfg(unix)]
fn fingerprint_within_limit(root: &std::path::Path) -> Option<String> {
    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(analysis_fingerprint_for_version(&config, "1.0.0"));
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(3))
        .ok()
}

#[cfg(unix)]
fn fifo_project(fifo: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git/info")).expect("git dir");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("source");
    let status = std::process::Command::new("mkfifo")
        .arg(root.join(fifo))
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo {fifo}");
    dir
}

#[cfg(unix)]
#[test]
fn the_fingerprint_skips_a_fifo_root_gitignore() {
    let project = fifo_project(".gitignore");
    assert!(fingerprint_within_limit(project.path()).is_some());
}

#[cfg(unix)]
#[test]
fn the_fingerprint_skips_a_fifo_git_exclude_file() {
    let project = fifo_project(".git/info/exclude");
    assert!(fingerprint_within_limit(project.path()).is_some());
}

#[cfg(unix)]
#[test]
fn the_fingerprint_skips_a_fifo_package_json() {
    let project = fifo_project("package.json");
    assert!(fingerprint_within_limit(project.path()).is_some());
}

#[cfg(unix)]
#[test]
fn the_fingerprint_reads_a_gitignore_that_links_inside_the_repository() {
    let dir = tempfile::tempdir().expect("repository");
    let repository = dir.path();
    std::fs::create_dir_all(repository.join(".git")).expect("git dir");
    std::fs::write(repository.join("shared-ignore"), "dist\n").expect("shared rules");
    let root = repository.join("packages/app");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("source");
    std::os::unix::fs::symlink("../../shared-ignore", root.join(".gitignore"))
        .expect("link inside the repository");
    let config = fallow_config::FallowConfig::default().resolve(
        root,
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let before = analysis_fingerprint_for_version(&config, "1.0.0");

    std::fs::write(repository.join("shared-ignore"), "coverage\n").expect("edit rules");

    assert_ne!(analysis_fingerprint_for_version(&config, "1.0.0"), before);
}

#[test]
fn the_fingerprint_tracks_referenced_hidden_tsconfig_and_its_extends_parent() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".config")).expect("create .config dir");
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"files":[],"references":[{"path":"./.config/app.json"}]}"#,
    )
    .expect("write solution tsconfig");
    std::fs::write(
        root.join(".config/base.json"),
        r#"{"compilerOptions":{"importHelpers":false}}"#,
    )
    .expect("write base");
    std::fs::write(
        root.join(".config/app.json"),
        r#"{"extends":"./base.json"}"#,
    )
    .expect("write app");

    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let before = analysis_fingerprint_for_version(&config, "1.0.0");

    std::fs::write(
        root.join(".config/base.json"),
        r#"{"compilerOptions":{"importHelpers":true}}"#,
    )
    .expect("toggle importHelpers in parent");
    let after_parent = analysis_fingerprint_for_version(&config, "1.0.0");
    assert_ne!(after_parent, before);

    std::fs::write(
        root.join(".config/app.json"),
        r#"{"extends":"./base.json","compilerOptions":{"importHelpers":false}}"#,
    )
    .expect("override importHelpers in referenced config");
    let after_ref = analysis_fingerprint_for_version(&config, "1.0.0");
    assert_ne!(after_ref, after_parent);
}

#[cfg(unix)]
#[test]
fn add_extends_chain_terminates_on_directory_symlink_cycle() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::os::unix::fs::symlink(".", root.join("a")).expect("symlink a");
    std::os::unix::fs::symlink(".", root.join("b")).expect("symlink b");
    std::os::unix::fs::symlink(".", root.join("c")).expect("symlink c");
    let tsconfig = root.join("tsconfig.json");
    std::fs::write(
        &tsconfig,
        r#"{"extends":["./a/tsconfig.json","./b/tsconfig.json","./c/tsconfig.json"],"references":[{"path":"./a"},{"path":"./b"},{"path":"./c"}]}"#,
    )
    .expect("write tsconfig");

    let mut files = std::collections::BTreeMap::new();
    super::add_extends_chain(root, &tsconfig, &mut files);
    assert!(
        files.is_empty(),
        "self-referential directory symlinks must not add duplicate entries, got {} entries",
        files.len()
    );
}

#[test]
fn add_extends_chain_collapses_non_symlink_parent_dir_fan_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("x")).expect("create x");
    std::fs::create_dir_all(root.join("y")).expect("create y");
    let tsconfig = root.join("tsconfig.json");
    std::fs::write(
        &tsconfig,
        r#"{"extends":["./x/../tsconfig.json","./y/../tsconfig.json"]}"#,
    )
    .expect("write tsconfig");

    let mut files = std::collections::BTreeMap::new();
    super::add_extends_chain(root, &tsconfig, &mut files);
    assert!(
        files.is_empty(),
        "non-symlink parent-dir aliases back to tsconfig.json must collapse, got {} entries",
        files.len()
    );
}

#[test]
fn add_extends_chain_refused_outside_reference_does_not_block_later_extends() {
    let outer = tempfile::tempdir().expect("outer temp dir");
    let shared = outer.path().join("shared");
    let root = outer.path().join("app");
    std::fs::create_dir_all(&shared).expect("create shared");
    std::fs::create_dir_all(root.join(".config")).expect("create .config");
    let shared_tsconfig = shared.join("tsconfig.json");
    std::fs::write(&shared_tsconfig, r#"{"compilerOptions":{"strict":true}}"#)
        .expect("write shared tsconfig");
    let app_tsconfig = root.join(".config/app.json");
    std::fs::write(&app_tsconfig, r#"{"extends":"../../shared/tsconfig.json"}"#)
        .expect("write app tsconfig");
    let root_tsconfig = root.join("tsconfig.json");
    std::fs::write(
        &root_tsconfig,
        r#"{"files":[],"references":[{"path":"../shared"},{"path":"./.config/app.json"}]}"#,
    )
    .expect("write root tsconfig");

    let mut files = std::collections::BTreeMap::new();
    super::add_extends_chain(&root, &root_tsconfig, &mut files);
    let keys: Vec<&str> = files.keys().map(String::as_str).collect();
    assert!(
        keys.iter().any(|key| key.ends_with(".config/app.json")),
        "expected .config/app.json in files, got {keys:?}"
    );
    assert!(
        keys.iter().any(|key| key.ends_with("shared/tsconfig.json")),
        "expected shared/tsconfig.json via later extends, got {keys:?}"
    );
}

#[test]
fn the_fingerprint_tracks_shared_tsconfigs_next_to_package_json() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"repro","private":true,"workspaces":["tooling/*"]}"#,
    )
    .expect("write root package.json");
    let pkg_dir = root.join("tooling/typescript");
    std::fs::create_dir_all(&pkg_dir).expect("create package dir");
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"@repro/typescript","private":true,"devDependencies":{"@tsconfig/node22":"22.0.0"}}"#,
    )
    .expect("write workspace package.json");
    std::fs::write(pkg_dir.join("node.json"), r#"{"extends":"./x.json"}"#)
        .expect("write initial node.json");
    std::fs::write(pkg_dir.join("report.json"), r#"{"ok":true}"#)
        .expect("write unrelated report.json");

    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let before = analysis_fingerprint_for_version(&config, "1.0.0");

    // Editing an unrelated JSON file beside package.json keeps the fingerprint stable.
    std::fs::write(pkg_dir.join("report.json"), r#"{"ok":false}"#).expect("edit report.json");
    assert_eq!(analysis_fingerprint_for_version(&config, "1.0.0"), before);

    // Extending a package from node.json changes the fingerprint.
    std::fs::write(
        pkg_dir.join("node.json"),
        r#"{"extends":"@tsconfig/node22/tsconfig.json"}"#,
    )
    .expect("edit node.json");
    let after = analysis_fingerprint_for_version(&config, "1.0.0");
    assert_ne!(after, before);

    // So does a package that only a compiler option names.
    std::fs::write(
        pkg_dir.join("node.json"),
        r#"{"compilerOptions":{"types":["node"]}}"#,
    )
    .expect("edit node.json");
    let with_types = analysis_fingerprint_for_version(&config, "1.0.0");
    assert!(with_types != after && with_types != before);
}
