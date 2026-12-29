//! The programmatic audit, which the MCP server uses, reports the diagnostics
//! that only the health analysis recorded (issue #7028).

#![expect(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use fallow_engine::programmatic::{
    AnalysisOptions, AuditOptions, CombinedFlags, CombinedOptions, DuplicationOptions,
    run_combined, run_duplication, serialize_audit_programmatic_json,
    serialize_combined_programmatic_json, serialize_duplication_programmatic_json,
};

use crate::common::{commit, git, run_audit, write};

#[test]
fn the_root_names_the_files_that_only_health_could_not_read() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(project.path()).expect("canonical root");
    git(&root, &["init", "-q"]);
    write(
        &root,
        "package.json",
        r#"{"name":"audit","main":"index.ts"}"#,
    );
    write(&root, "index.ts", "export const entry = 1;\n");
    write(&root, "removed.test.ts", "const = ;");
    commit(&root, "base");
    std::fs::remove_file(root.join("removed.test.ts")).expect("remove the file");
    write(&root, "syntax.test.ts", "const = ;");
    std::fs::write(root.join("broken.test.ts"), [0xff, 0xfe, 0x00]).expect("invalid UTF-8");
    commit(&root, "head");

    for (production_dead_code, dead_code) in [(Some(true), None), (None, Some(false))] {
        for threads in [1, 3] {
            let report = run_audit(&AuditOptions {
                analysis: AnalysisOptions {
                    root: Some(root.clone()),
                    no_cache: true,
                    threads: Some(threads),
                    ..AnalysisOptions::default()
                },
                base: Some("HEAD~1".to_owned()),
                production_dead_code,
                dead_code,
                ..AuditOptions::default()
            })
            .and_then(serialize_audit_programmatic_json)
            .expect("audit runs");
            let complete = report["workspace_diagnostics"]
                .as_array()
                .expect("the root has the complete list");
            let found: Vec<_> = complete
                .iter()
                .map(|entry| (entry["kind"].as_str(), entry["path"].as_str()))
                .filter(|(kind, _)| kind.is_some_and(|kind| kind.starts_with("source-")))
                .collect();
            assert_eq!(
                found,
                [
                    (Some("source-read-failure"), Some("broken.test.ts")),
                    (Some("source-parse-degraded"), Some("syntax.test.ts")),
                ],
                "dead code {dead_code:?}, threads {threads}"
            );
        }
    }
}

#[test]
fn the_root_says_that_the_run_is_empty_only_when_each_analysis_is() {
    for (file, content, production_health, expected) in [
        // The production health analysis is empty; dead code read the file.
        ("only.test.ts", "console.log(1);\n", true, 0),
        ("README.md", "text", true, 1),
        ("README.md", "text", false, 1),
    ] {
        let project = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(project.path()).expect("canonical root");
        git(&root, &["init", "-q"]);
        write(&root, "package.json", r#"{"name":"audit"}"#);
        commit(&root, "base");
        write(&root, file, content);
        commit(&root, "head");
        let report = run_audit(&AuditOptions {
            analysis: AnalysisOptions {
                root: Some(root),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            base: Some("HEAD~1".to_owned()),
            production_health: Some(production_health),
            ..AuditOptions::default()
        })
        .and_then(serialize_audit_programmatic_json)
        .expect("audit runs");
        let empty = report["workspace_diagnostics"]
            .as_array()
            .map_or(0, |entries| {
                let kind = "no-source-files-analyzed";
                entries.iter().filter(|entry| entry["kind"] == kind).count()
            });
        assert_eq!(empty, expected, "{file}: {report}");
    }
}

#[test]
fn the_combined_root_says_that_the_run_is_empty_only_when_each_analysis_is() {
    for (file, content, expected) in [
        ("only.test.ts", "console.log(1);\n", 0),
        ("README.md", "text", 1),
    ] {
        let project = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(project.path()).expect("canonical root");
        write(&root, "package.json", r#"{"name":"combined"}"#);
        write(&root, file, content);
        let report = run_combined(&CombinedOptions {
            analysis: AnalysisOptions {
                root: Some(root),
                no_cache: true,
                ..AnalysisOptions::default()
            },
            production_health: Some(true),
            ..CombinedOptions::default()
        })
        .and_then(serialize_combined_programmatic_json)
        .expect("combined runs");
        let entries = report["workspace_diagnostics"].as_array().expect("a list");
        let kind = "no-source-files-analyzed";
        let empty = entries.iter().filter(|entry| entry["kind"] == kind).count();
        assert_eq!(empty, expected, "{file}: {entries:?}");
    }
}

/// The entries of an audit in report order, for a project whose `health.ignore`
/// and `duplication.ignore` globs match no file. The CLI test has the same
/// lists.
const IGNORE_LISTS: [(&str, &[(&str, &str)]); 3] = [
    (
        "health",
        &[
            (".", "boundaries-not-configured"),
            (".", "health-ignore-unmatched"),
            (".", "rule-packs-not-configured"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
    (
        "duplication",
        &[
            (".", "duplication-ignore-unmatched"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
    (
        "health,duplication",
        &[
            (".", "boundaries-not-configured"),
            (".", "duplication-ignore-unmatched"),
            (".", "health-ignore-unmatched"),
            (".", "rule-packs-not-configured"),
            ("node_modules", "node-modules-missing"),
        ],
    ),
];
const IGNORE_CONFIG: &str =
    r#"{"health":{"ignore":["nohealth/**"]},"duplication":{"ignore":["nodup/**"]}}"#;

fn paths_and_kinds(report: &serde_json::Value) -> Vec<(&str, &str)> {
    let entries = report["workspace_diagnostics"].as_array();
    entries
        .into_iter()
        .flatten()
        .map(|entry| {
            (
                entry["path"].as_str().unwrap_or_default(),
                entry["kind"].as_str().unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn a_run_without_dead_code_states_the_unmatched_ignore_globs() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(project.path()).expect("canonical root");
    git(&root, &["init", "-q"]);
    write(&root, "package.json", r#"{"name":"audit"}"#);
    write(&root, ".fallowrc.json", IGNORE_CONFIG);
    commit(&root, "base");
    write(&root, "index.ts", "export const a = 1;\n");
    commit(&root, "head");
    let analysis = || AnalysisOptions {
        root: Some(root.clone()),
        no_cache: true,
        ..AnalysisOptions::default()
    };
    for (selection, expected) in IGNORE_LISTS {
        let report = run_audit(&AuditOptions {
            analysis: analysis(),
            base: Some("HEAD~1".to_owned()),
            dead_code: Some(false),
            health: Some(selection.contains("health")),
            duplication: Some(selection.contains("duplication")),
            ..AuditOptions::default()
        })
        .and_then(serialize_audit_programmatic_json)
        .expect("audit runs");
        assert_eq!(paths_and_kinds(&report), expected, "{selection}");
    }
}

/// `failOnParseError` applies to a typed run in which only the duplication
/// analysis reads the broken file (issue #7876).
#[test]
fn the_parse_error_gate_counts_a_file_that_only_duplication_reads() {
    for (config, armed) in [("{}", false), (r#"{"failOnParseError":true}"#, true)] {
        let project = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(project.path()).expect("canonical root");
        git(&root, &["init", "-q"]);
        write(
            &root,
            "package.json",
            r#"{"name":"gate","main":"index.ts"}"#,
        );
        write(&root, ".fallowrc.json", config);
        write(&root, "index.ts", "export const entry = 1;\n");
        commit(&root, "base");
        write(&root, "broken.ts", "const = ;");
        commit(&root, "head");
        let analysis = || AnalysisOptions {
            root: Some(root.clone()),
            no_cache: true,
            ..AnalysisOptions::default()
        };
        let reports = [
            run_duplication(&DuplicationOptions {
                analysis: analysis(),
                ..DuplicationOptions::default()
            })
            .and_then(serialize_duplication_programmatic_json),
            run_combined(&CombinedOptions {
                analysis: analysis(),
                flags: CombinedFlags::ALL_DOMAINS
                    .without(CombinedFlags::DEAD_CODE)
                    .without(CombinedFlags::HEALTH),
                ..CombinedOptions::default()
            })
            .and_then(serialize_combined_programmatic_json),
            run_audit(&AuditOptions {
                analysis: analysis(),
                base: Some("HEAD~1".to_owned()),
                dead_code: Some(false),
                health: Some(false),
                ..AuditOptions::default()
            })
            .and_then(serialize_audit_programmatic_json),
        ];
        for report in reports {
            let report = report.expect("the analysis runs");
            assert_eq!(report["exit_code"], u8::from(armed), "{report}");
            let gate = &report["gate_outcomes"]["parse-error"];
            if armed {
                assert_eq!(gate["status"], "fail", "{report}");
                assert_eq!(gate["files"][0]["path"], "broken.ts", "{report}");
            } else {
                assert!(gate.is_null(), "{report}");
            }
        }
    }
}
