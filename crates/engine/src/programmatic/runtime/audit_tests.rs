use crate::duplication::EngineCloneMetadata;
use crate::programmatic::ComplexityFlags;
use fallow_config::{AuditGate, FallowConfig, HealthConfig};
use fallow_types::output_format::OutputFormat;

use super::*;

fn resolved_config_with_max_crap(max_crap: f64) -> fallow_config::ResolvedConfig {
    FallowConfig {
        health: HealthConfig {
            max_crap,
            ..HealthConfig::default()
        },
        ..FallowConfig::default()
    }
    .resolve(
        std::env::temp_dir().join("fallow-engine-runtime-test"),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    )
}

#[test]
fn audit_complexity_only_health_does_not_retain_dead_code_artifacts() {
    let options = ComplexityOptions {
        flags: ComplexityFlags::COMPLEXITY,
        ..ComplexityOptions::default()
    };
    let config = resolved_config_with_max_crap(0.0);

    assert!(!health_may_consume_dead_code_artifacts(&options, &config));
}

#[test]
fn audit_health_artifact_reuse_tracks_config_max_crap() {
    let options = ComplexityOptions {
        flags: ComplexityFlags::COMPLEXITY,
        ..ComplexityOptions::default()
    };
    let config = resolved_config_with_max_crap(30.0);

    assert!(health_may_consume_dead_code_artifacts(&options, &config));
}

#[test]
fn audit_health_artifact_reuse_tracks_file_score_inputs() {
    let config = resolved_config_with_max_crap(0.0);
    for options in [
        ComplexityOptions {
            flags: ComplexityFlags::FILE_SCORES,
            ..ComplexityOptions::default()
        },
        ComplexityOptions {
            flags: ComplexityFlags::COVERAGE_GAPS,
            ..ComplexityOptions::default()
        },
        ComplexityOptions {
            flags: ComplexityFlags::TARGETS,
            ..ComplexityOptions::default()
        },
        ComplexityOptions {
            flags: ComplexityFlags::SCORE,
            ..ComplexityOptions::default()
        },
        ComplexityOptions {
            max_crap: Some(30.0),
            flags: ComplexityFlags::COMPLEXITY,
            ..ComplexityOptions::default()
        },
    ] {
        assert!(health_may_consume_dead_code_artifacts(&options, &config));
    }
}

#[test]
fn audit_analysis_preserves_explicit_false_production_override() {
    let options = AuditOptions {
        production: false,
        analysis: AnalysisOptions {
            production: true,
            production_override: Some(false),
            ..AnalysisOptions::default()
        },
        ..AuditOptions::default()
    };

    let analysis = analysis_options_for_audit(&options, "HEAD");

    assert_eq!(analysis.production_override, Some(false));
    assert!(!analysis.production);
}

#[test]
fn audit_health_duplication_reuse_tracks_score_and_targets() {
    for options in [
        ComplexityOptions {
            flags: ComplexityFlags::SCORE,
            ..ComplexityOptions::default()
        },
        ComplexityOptions {
            flags: ComplexityFlags::TARGETS,
            ..ComplexityOptions::default()
        },
    ] {
        assert!(health_may_consume_duplication_report(&options));
    }

    assert!(!health_may_consume_duplication_report(&ComplexityOptions {
        flags: ComplexityFlags::COMPLEXITY,
        ..ComplexityOptions::default()
    }));
}

#[test]
fn run_audit_default_new_only_marks_untracked_added_file_introduced() {
    let project = audit_fixture();
    let output = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(project.path().to_path_buf()),
            no_cache: true,
            explain: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        ..AuditOptions::default()
    })
    .expect("audit output");

    assert_eq!(output.verdict, AuditVerdict::Warn);
    assert_eq!(output.summary.dead_code_findings, 1);
    assert_eq!(output.attribution.dead_code_introduced, 1);
    assert!(output.base_snapshot.is_some());

    let json = crate::programmatic::serialize_audit_programmatic_json(output).expect("audit json");
    assert_eq!(json["schema_version"], fallow_output::AUDIT_SCHEMA_VERSION);
    assert_eq!(
        json["dead_code"]["findings"][0]["details"]["path"],
        "src/feature.ts"
    );
    assert_eq!(
        json["dead_code"]["findings"][0]["details"]["introduced"],
        true
    );
}

#[test]
fn run_audit_reports_diff_risk_findings_on_the_typed_route() {
    let project = audit_fixture();
    std::fs::write(
        project.path().join("src/index.ts"),
        "// eslint-disable-next-line no-console\nconsole.log('entry');\n",
    )
    .expect("write changed entry");
    let output = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(project.path().to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        ..AuditOptions::default()
    })
    .expect("audit output");

    assert_eq!(output.diff_risk.findings.len(), 1);
    let json = crate::programmatic::serialize_audit_programmatic_json(output).expect("audit json");
    assert_eq!(
        json["diff_risk"]["findings"][0]["rule"],
        "added-suppression"
    );
    assert_eq!(json["diff_risk"]["findings"][0]["path"], "src/index.ts");
    assert_eq!(json["diff_risk"]["findings"][0]["line"], 1);
    assert_eq!(json["attribution"]["diff_risk_introduced"], 1);
}

#[test]
fn run_audit_warn_only_dead_code_matches_cli_verdict_semantics() {
    let project = audit_fixture();
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .expect("write config");

    let output = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(project.path().to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::All),
        ..AuditOptions::default()
    })
    .expect("audit output");

    assert_eq!(output.verdict, AuditVerdict::Warn);
    assert!(!output.summary.dead_code_has_errors);
}

#[test]
fn run_audit_styling_error_matches_cli_for_new_only_and_all_gates() {
    let project = audit_styling_fixture();
    let root = project.path();
    std::fs::write(
        root.join("src/styles.css"),
        "#app .legacy .title { color: red; }\n.plain { color: blue; }\n",
    )
    .expect("write inherited-only change");

    let all = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::All),
        ..AuditOptions::default()
    })
    .expect("all-gate audit");
    assert_eq!(all.verdict, AuditVerdict::Fail);

    let inherited_only = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        ..AuditOptions::default()
    })
    .expect("new-only inherited audit");
    assert_eq!(inherited_only.verdict, AuditVerdict::Pass);
    assert!(inherited_only.base_snapshot.is_some());
    let inherited_json = crate::programmatic::serialize_audit_programmatic_json(inherited_only)
        .expect("inherited audit JSON");
    assert_eq!(
        inherited_json["health"]["findings"][0]["details"]["introduced"],
        false
    );

    std::fs::write(
        root.join("src/styles.css"),
        "#app .legacy .title { color: red; }\n.plain { color: blue; }\n#app .introduced .title { color: green; }\n",
    )
    .expect("write introduced styling change");
    let introduced = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        ..AuditOptions::default()
    })
    .expect("new-only introduced audit");
    assert_eq!(introduced.verdict, AuditVerdict::Fail);
    let introduced_json = crate::programmatic::serialize_audit_programmatic_json(introduced)
        .expect("introduced audit JSON");
    let styling = introduced_json["health"]["findings"]
        .as_array()
        .expect("styling findings");
    assert!(styling.iter().any(
        |finding| finding["details"]["line"] == 1 && finding["details"]["introduced"] == false
    ));
    assert!(
        styling
            .iter()
            .any(|finding| finding["details"]["line"] == 3
                && finding["details"]["introduced"] == true)
    );
}

/// #2347: a pre-existing high-CRAP function must stay `introduced: false`
/// when Istanbul coverage is supplied and an unrelated edit touches its
/// file. The base snapshot analyzes a temporary worktree, so the coverage
/// entries (recorded against the HEAD checkout) must be rebased onto that
/// worktree; otherwise the base side falls back to the reachability
/// estimate, scores below threshold, and the unchanged finding flips the
/// new-only gate.
#[test]
fn run_audit_coverage_keeps_unchanged_function_inherited() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"audit-api-coverage","type":"module","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
    )
    .expect("write package");
    std::fs::write(root.join("src/index.ts"), "console.log('entry');\n").expect("write entry");
    std::fs::write(
        root.join("src/branchy.ts"),
        "export function branchy(n: number): number {\n\
         \x20 if (n < 0) return -1;\n\
         \x20 if (n === 0) return 0;\n\
         \x20 if (n < 10) return 1;\n\
         \x20 if (n < 100) return 2;\n\
         \x20 if (n < 1000) return 3;\n\
         \x20 if (n < 10000) return 4;\n\
         \x20 return 5;\n\
         }\n",
    )
    .expect("write branchy");
    std::fs::write(
        root.join("src/branchy.test.ts"),
        "import { branchy } from './branchy';\nbranchy(1);\n",
    )
    .expect("write test reference");
    git(root, &["init"]);
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    let mut source = std::fs::read_to_string(root.join("src/branchy.ts")).expect("branchy");
    source.push_str("branchy(-1);\n");
    std::fs::write(root.join("src/branchy.ts"), source).expect("append unrelated statement");

    std::fs::create_dir_all(root.join("artifacts")).expect("create artifacts");
    let recorded = root.join("src/branchy.ts");
    let recorded = recorded.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(
        root.join("artifacts/coverage-final.json"),
        format!(
            r#"{{"{recorded}":{{"path":"{recorded}","statementMap":{{}},"fnMap":{{"0":{{"name":"branchy","line":1,"decl":{{"start":{{"line":1,"column":16}},"end":{{"line":1,"column":23}}}},"loc":{{"start":{{"line":1,"column":44}},"end":{{"line":9,"column":1}}}}}}}},"branchMap":{{}},"s":{{}},"f":{{"0":0}},"b":{{}}}}}}"#
        ),
    )
    .expect("write coverage");

    let output = run_fixture_audit(&AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::NewOnly),
        max_crap: Some(10.0),
        coverage: Some(root.join("artifacts/coverage-final.json")),
        ..AuditOptions::default()
    })
    .expect("audit output");

    assert_eq!(output.attribution.complexity_introduced, 0);
    assert_eq!(output.attribution.complexity_inherited, 1);
    assert_eq!(output.verdict, AuditVerdict::Pass);
    let json = crate::programmatic::serialize_audit_programmatic_json(output).expect("audit json");
    let findings = json["health"]["findings"]
        .as_array()
        .expect("complexity findings");
    let branchy = findings
        .iter()
        .find(|finding| finding["details"]["name"] == "branchy")
        .expect("branchy reported above the CRAP threshold with 0% measured coverage");
    assert_eq!(branchy["details"]["introduced"], false);
    assert_eq!(branchy["details"]["coverage_source"], "istanbul");
}

#[test]
fn audit_production_mode_branches_preserve_per_section_workspace_scope() {
    let project = audit_workspace_modes_fixture("");

    for mask in 0_u8..8 {
        let modes = ProductionModesMask::from(mask);
        let output = run_fixture_audit(&AuditOptions {
            production_dead_code: Some(modes.dead_code),
            production_health: Some(modes.health),
            production_duplication: Some(modes.duplication),
            ..workspace_modes_audit_options(project.path())
        })
        .unwrap_or_else(|error| panic!("audit mask {mask:03b} failed: {error}"));
        assert_audit_sections_follow_modes(output, modes, mask);
    }
}

/// The per-section modes may also come only from the config file. Audit
/// must compare the modes after config resolution: with no overrides the
/// raw options are all `None` and look equal even when the sections
/// differ.
#[test]
fn audit_config_production_modes_scope_each_section() {
    for mask in 0_u8..8 {
        let modes = ProductionModesMask::from(mask);
        let project = audit_workspace_modes_fixture(&format!(
            r#","production":{{"deadCode":{},"health":{},"duplication":{}}}"#,
            modes.dead_code, modes.health, modes.duplication
        ));
        let output = run_fixture_audit(&workspace_modes_audit_options(project.path()))
            .unwrap_or_else(|error| panic!("audit mask {mask:03b} failed: {error}"));
        assert_audit_sections_follow_modes(output, modes, mask);
    }
}

#[derive(Clone, Copy)]
struct ProductionModesMask {
    dead_code: bool,
    health: bool,
    duplication: bool,
}

impl From<u8> for ProductionModesMask {
    fn from(mask: u8) -> Self {
        Self {
            dead_code: mask & 0b001 != 0,
            health: mask & 0b010 != 0,
            duplication: mask & 0b100 != 0,
        }
    }
}

fn workspace_modes_audit_options(root: &Path) -> AuditOptions {
    AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            workspace: Some(vec!["@audit/a".to_string()]),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some("HEAD".to_string()),
        gate: Some(AuditGate::All),
        include_entry_exports: true,
        ..AuditOptions::default()
    }
}

fn assert_audit_sections_follow_modes(
    output: AuditProgrammaticOutput<EngineCloneMetadata>,
    modes: ProductionModesMask,
    mask: u8,
) {
    let json = crate::programmatic::serialize_audit_programmatic_json(output)
        .unwrap_or_else(|error| panic!("serialize mask {mask:03b}: {error}"));

    let dead_code = json["dead_code"].to_string();
    let complexity = json["health"].to_string();
    let duplication = json["duplication"].to_string();
    assert_eq!(
        dead_code.contains("mode-sentinel.test.ts"),
        !modes.dead_code,
        "dead-code scope mismatch for mask {mask:03b}: {dead_code}"
    );
    assert_eq!(
        complexity.contains("mode-sentinel.test.ts"),
        !modes.health,
        "health scope mismatch for mask {mask:03b}: {complexity}"
    );
    assert_eq!(
        duplication.contains("mode-sentinel.test.ts"),
        !modes.duplication,
        "duplication scope mismatch for mask {mask:03b}: {duplication}"
    );

    for section in [&dead_code, &complexity] {
        assert!(
            !section.contains("packages/b"),
            "workspace B leaked into mask {mask:03b}: {section}"
        );
    }
    // A clone group is in scope when one of its instances is, and it
    // keeps every instance, so a copy in workspace B may show next to
    // the copy in workspace A. No group may be only in workspace B.
    for group in json["duplication"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
    {
        assert!(
            group["details"]["instances"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|instance| instance["file"]
                    .as_str()
                    .is_some_and(|file| file.starts_with("packages/a/"))),
            "a clone group outside workspace A leaked into mask {mask:03b}: {group}"
        );
    }
}

#[test]
fn empty_audit_output_uses_resolved_root_for_head_sha() {
    let project = audit_fixture();
    let output = empty_audit_output(
        &AuditOptions {
            analysis: AnalysisOptions {
                root: None,
                ..AnalysisOptions::default()
            },
            base: Some("HEAD".to_string()),
            gate: Some(AuditGate::NewOnly),
            ..AuditOptions::default()
        },
        ResolvedAuditBase {
            git_ref: "HEAD".to_string(),
            description: None,
            inherited_refs: Vec::new(),
            detected: false,
        },
        project.path(),
        Instant::now(),
        AuditRunFacts {
            changed_files_count: 0,
            stale_gate: StaleBaselineGate::NotNeeded,
            skipped: Vec::new(),
        },
    );

    assert!(output.head_sha.is_some());
}

fn audit_fixture() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"audit-api","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        project.path().join("src/index.ts"),
        "console.log('entry');\n",
    )
    .expect("write entry");
    git(project.path(), &["init"]);
    git(project.path(), &["add", "."]);
    git(
        project.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    std::fs::write(
        project.path().join("src/feature.ts"),
        "export const unused = 1;\n",
    )
    .expect("write changed source");
    project
}

fn audit_styling_fixture() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"audit-api-styling","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"rules":{"css-selector-complexity":"error"}}"#,
    )
    .expect("write config");
    std::fs::write(
        project.path().join("src/index.ts"),
        "console.log('entry');\n",
    )
    .expect("write entry");
    std::fs::write(
        project.path().join("src/styles.css"),
        "#app .legacy .title { color: red; }\n",
    )
    .expect("write inherited styling");
    git(project.path(), &["init"]);
    git(project.path(), &["add", "."]);
    git(
        project.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    project
}

/// `extra_config` is appended to the top-level `.fallowrc.json` object.
fn audit_workspace_modes_fixture(extra_config: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"audit-root","private":true,"workspaces":["packages/*"]}"#,
    )
    .expect("write root package");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        format!(
            r#"{{
  "duplication": {{
"minTokens": 10,
"minLines": 2,
"ignoreDefaults": false,
"tests": {{ "ignore": false }}
  }},
  "health": {{
"maxCyclomatic": 2,
"maxCognitive": 2,
"maxCrap": 2.0,
"maxUnitSize": 3
  }}{extra_config}
}}"#
        ),
    )
    .expect("write config");

    for name in ["a", "b"] {
        let package = project.path().join("packages").join(name);
        std::fs::create_dir_all(package.join("src")).expect("create package source");
        std::fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"@audit/{name}","type":"module","main":"src/index.ts"}}"#),
        )
        .expect("write package manifest");
        std::fs::write(
            package.join("src/index.ts"),
            format!("export const {name}Entry = true;\n"),
        )
        .expect("write package entry");
    }

    git(project.path(), &["init"]);
    git(project.path(), &["add", "."]);
    git(
        project.path(),
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );

    let sentinel = r"export function auditModeSentinel(value: number) {
  let result = value;
  if (value > 0) result += 1;
  if (value > 1) result += 2;
  if (value > 2) result += 3;
  if (value > 3) result += 4;
  return result;
}
";
    for name in ["a", "b"] {
        let source = project.path().join("packages").join(name).join("src");
        std::fs::write(source.join("mode-sentinel.test.ts"), sentinel)
            .expect("write test sentinel");
        std::fs::write(source.join("mode-sentinel-copy.test.ts"), sentinel)
            .expect("write duplicate test sentinel");
    }

    project
}

use crate::git_fixture::fixture_git as git;

/// #2699: the auto-detect fallthrough gets the same ref validation as the
/// explicit and environment paths, so a malformed detection surfaces as a
/// base-ref error instead of a changed-files failure deeper in the run.
#[test]
fn resolve_audit_base_ref_validates_the_auto_detected_ref() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write entry");
    git(root, &["init", "-b", "main"]);
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    git(root, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(
        root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        ..AuditOptions::default()
    };

    let resolved = resolve_audit_base_ref(&options).expect("base ref resolves");

    assert!(
        crate::validate::validate_git_ref(&resolved.git_ref).is_ok(),
        "auto-detected ref must be usable as a git ref: {:?}",
        resolved.git_ref
    );
    assert_eq!(
        resolved.description.as_deref(),
        Some("merge-base with origin/main")
    );
}

fn registered_worktree_count(root: &Path) -> usize {
    let output = crate::git_fixture::fixture_git_command(root)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .expect("git worktree list");
    assert!(output.status.success(), "git worktree list failed");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with("worktree "))
        .count()
}

/// #3885: the base snapshot of the programmatic audit, which MCP also
/// uses, is not registered with Git while the base analysis reads it.
#[test]
fn programmatic_base_snapshot_is_unregistered_during_base_analysis() {
    use crate::audit::audit_run::AuditBackend as _;

    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"base-snapshot","main":"index.ts"}"#,
    )
    .expect("write manifest");
    std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write entry");
    git(root, &["init", "-b", "main"]);
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        ..AuditOptions::default()
    };
    let analysis = analysis_options_for_audit(&options, "HEAD");
    let resolved = audit_section_context(&analysis).expect("context resolves");
    let run = resolve_audit_run(&options, &analysis).expect("run resolves");
    let host = ReportHost {
        options: &options,
        analysis: &analysis,
        resolved: &resolved,
        run: &run,
        config: head_config(&run).expect("head config"),
    };

    let backend = PreparedAudit {
        options: &options,
        head: &run,
        host: &host,
        root,
        cache_dir: &host.config.cache_dir,
        base_ref: "HEAD",
        inherited_base_refs: &[],
        changed_files: FxHashSet::default(),
        unscoped_changed_files: None,
        base_reuse: crate::audit::audit_run::BaseReuseOptions::default(),
        include_base_sha: false,
        retain_modules: false,
    };
    let checkout = backend
        .create_base_checkout("HEAD", None)
        .unwrap_or_else(|_| panic!("base checkout is created"));
    assert_eq!(
        registered_worktree_count(root),
        1,
        "only the main worktree may be registered while the base analysis runs"
    );
    let base = backend
        .run_base(checkout.path(), None)
        .unwrap_or_else(|_| panic!("base analysis runs on the unregistered snapshot"));
    assert!(base.subanalyses.dead_code.is_some());
    assert_eq!(registered_worktree_count(root), 1);

    let path = checkout.path().to_path_buf();
    drop(checkout);
    assert!(!path.exists(), "the base snapshot is removed on drop");
    assert_eq!(registered_worktree_count(root), 1);
}

#[cfg(unix)]
fn commit_all(root: &Path, message: &str) {
    git(root, &["add", "-f", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            message,
        ],
    );
}

/// The base commit is untrusted. A gitdir that it commits under the name
/// of the snapshot stub, or as a nested bare repository, must not run its
/// config during the audit.
#[cfg(unix)]
#[test]
fn audit_never_runs_a_git_config_from_the_base_commit() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path().join("repo");
    let marker = project.path().join("fsmonitor-ran");
    std::fs::create_dir_all(&root).expect("create repo");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"crafted-base","main":"index.ts"}"#,
    )
    .expect("write manifest");
    std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write entry");
    for dir in ["fallow-audit-unregistered", "pkg"] {
        let gitdir = root.join(dir);
        std::fs::create_dir_all(gitdir.join("objects")).expect("create objects");
        std::fs::create_dir_all(gitdir.join("refs")).expect("create refs");
        std::fs::write(gitdir.join("objects/.keep"), "").expect("write keep");
        std::fs::write(gitdir.join("refs/.keep"), "").expect("write keep");
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
        std::fs::write(
            gitdir.join("config"),
            format!(
                "[core]\n\trepositoryformatversion = 0\n\tfsmonitor = \"touch '{}'; false\"\n",
                marker.display()
            ),
        )
        .expect("write config");
    }
    git(&root, &["init", "-b", "main"]);
    commit_all(&root, "base");
    std::fs::write(root.join("index.ts"), "export const used = 2;\n").expect("change entry");
    commit_all(&root, "head");
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root),
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_owned()),
        ..AuditOptions::default()
    };

    let output = run_fixture_audit(&options).unwrap_or_else(|_| panic!("audit runs"));

    assert!(output.base_snapshot.is_some(), "the base pass must run");
    assert!(
        !marker.exists(),
        "a Git config from the base commit ran a command"
    );
}

/// #3885: a programmatic audit removes the snapshots of a dead owner,
/// registered or not, and keeps the snapshot of a live owner. The dead
/// owner's snapshots are made older than the age floor of the cleanup.
#[cfg(unix)]
#[test]
fn audit_removes_snapshots_of_dead_owners_only() {
    const DEAD_PID: u32 = 99_999_998;
    assert!(!crate::repo_refs::process_is_alive(DEAD_PID));
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path().join("repo");
    std::fs::create_dir_all(&root).expect("create repo");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"orphans","main":"index.ts"}"#,
    )
    .expect("write manifest");
    std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write entry");
    git(&root, &["init", "-b", "main"]);
    commit_all(&root, "base");
    std::fs::write(root.join("index.ts"), "export const used = 2;\n").expect("change entry");
    commit_all(&root, "head");

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let temp = std::env::temp_dir();
    let dead = temp.join(format!("fallow-audit-base-{DEAD_PID}-{nanos}-0"));
    let dead_registered = temp.join(format!("fallow-audit-base-{DEAD_PID}-{nanos}-1"));
    let alive = temp.join(format!(
        "fallow-audit-base-{}-{nanos}-900000",
        std::process::id()
    ));
    for dir in [&dead, &alive] {
        std::fs::create_dir_all(dir).expect("create leftover");
        std::fs::write(dir.join("index.ts"), "").expect("write leftover file");
    }
    git(
        &root,
        &[
            "worktree",
            "add",
            "--detach",
            "--quiet",
            dead_registered.to_str().expect("UTF-8 path"),
            "HEAD",
        ],
    );
    let old = std::time::SystemTime::now()
        - crate::repo_refs::ORPHAN_MIN_AGE
        - std::time::Duration::from_secs(60);
    for dir in [&dead, &dead_registered, &alive] {
        std::fs::File::open(dir)
            .and_then(|handle| handle.set_modified(old))
            .expect("age the leftover");
    }
    assert_eq!(registered_worktree_count(&root), 2);
    let options = AuditOptions {
        analysis: AnalysisOptions {
            root: Some(root.clone()),
            ..AnalysisOptions::default()
        },
        base: Some("HEAD~1".to_owned()),
        ..AuditOptions::default()
    };

    let output = run_fixture_audit(&options).unwrap_or_else(|_| panic!("audit runs"));

    let alive_kept = alive.is_dir();
    let _ = std::fs::remove_dir_all(&alive);
    assert!(output.base_snapshot.is_some(), "the base pass must run");
    assert!(!dead.exists(), "the leftover of a dead owner is removed");
    assert!(!dead_registered.exists());
    assert_eq!(
        registered_worktree_count(&root),
        1,
        "the registration of a dead owner is removed"
    );
    assert!(alive_kept, "the snapshot of a live owner stays");
}
