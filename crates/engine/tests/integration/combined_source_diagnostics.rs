//! A combined run and an audit report the source problems of each analysis on
//! every run.
//!
//! A production mode per analysis gives the analyses different file sets. Dead
//! code and duplication then walk the project at the same time, and health
//! parses its own files (issue #7014).

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use fallow_engine::programmatic::{
    AnalysisOptions, AuditOptions, CombinedOptions, DeadCodeOptions, run_combined, run_dead_code,
    serialize_combined_programmatic_json,
};
use fallow_types::workspace::WorkspaceDiagnostic;

use crate::common::{commit, git, run_audit, write};

/// The number of runs per case. The walks overlap in another order in each
/// run.
const ROUNDS: usize = 8;

fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    write(
        root,
        "package.json",
        r#"{"name":"source-diagnostics","main":"index.ts"}"#,
    );
    write(root, "pnpm-workspace.yaml", "packages: [\n");
    write(root, "index.ts", "export const entry = 1;\n");
    write(root, "syntax.ts", "const = ;");
    std::fs::write(root.join("broken.test.ts"), [0xff, 0xfe, 0x00]).expect("invalid UTF-8");
    project
}

fn analysis(root: &Path, threads: usize) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        threads: Some(threads),
        ..AnalysisOptions::default()
    }
}

/// The analysis that runs in production mode. The other two do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Production {
    DeadCode,
    Duplication,
    Health,
}

/// The kind and the path of each diagnostic of a combined run, in order.
fn combined(root: &Path, threads: usize, production: Production) -> Vec<(String, String)> {
    let output = run_combined(&CombinedOptions {
        analysis: analysis(root, threads),
        production_dead_code: Some(production == Production::DeadCode),
        production_duplication: Some(production == Production::Duplication),
        production_health: Some(production == Production::Health),
        ..CombinedOptions::default()
    })
    .expect("combined runs");
    let json = serialize_combined_programmatic_json(output).expect("combined serializes");
    json["workspace_diagnostics"]
        .as_array()
        .expect("the run has diagnostics")
        .iter()
        .map(|entry| {
            let text = |key: &str| entry[key].as_str().expect("a string field").to_owned();
            (text("kind"), text("path"))
        })
        .collect()
}

/// The kind and the path of each diagnostic, in order.
fn entries_of(root: &Path, diagnostics: &[WorkspaceDiagnostic]) -> Vec<(String, String)> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            let path = diagnostic.path.strip_prefix(root);
            let path = path.unwrap_or(&diagnostic.path).to_string_lossy();
            (diagnostic.kind.id().to_owned(), path.replace('\\', "/"))
        })
        .collect()
}

/// The kind and the path of each diagnostic of a dead-code run, in order.
fn dead_code(root: &Path) -> Vec<(String, String)> {
    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis(root, 1),
        ..DeadCodeOptions::default()
    })
    .expect("dead code runs");
    entries_of(root, &run.output.workspace_diagnostics)
}

#[test]
fn a_combined_run_keeps_the_source_diagnostics_of_each_analysis() {
    let project = project();
    let root = dunce::canonicalize(project.path()).expect("canonical root");
    let alone = dead_code(&root);
    for kind in ["source-read-failure", "source-parse-degraded"] {
        assert!(alone.iter().any(|entry| entry.0 == kind), "{alone:?}");
    }

    for production in [
        Production::DeadCode,
        Production::Duplication,
        Production::Health,
    ] {
        let first = combined(&root, 1, production);
        for threads in [1, 3] {
            for round in 0..ROUNDS {
                let entries = combined(&root, threads, production);
                let case = format!("production {production:?}, threads {threads}, round {round}");
                assert_eq!(entries, first, "{case}: the same list in each run");
                for entry in &alone {
                    assert!(entries.contains(entry), "{case}: {entry:?} in {entries:?}");
                }
                if production != Production::DeadCode {
                    assert_eq!(
                        entries[..alone.len()],
                        alone,
                        "{case}: dead code comes first"
                    );
                }
            }
        }
    }
}

#[test]
fn an_audit_reports_the_source_diagnostics_of_the_head_only() {
    let project = project();
    let root = dunce::canonicalize(project.path()).expect("canonical root");
    let problems = ["syntax.ts", "broken.test.ts"];
    let contents = problems.map(|file| std::fs::read(root.join(file)).expect("read fixture"));
    for file in problems {
        std::fs::remove_file(root.join(file)).expect("the base has no such file");
    }
    write(&root, "base.ts", "const = ;");
    git(&root, &["init", "-q"]);
    commit(&root, "base");
    std::fs::remove_file(root.join("base.ts")).expect("the head has no such file");
    for (file, content) in problems.iter().zip(contents) {
        std::fs::write(root.join(file), content).expect("write fixture");
    }
    commit(&root, "head");

    for threads in [1, 3] {
        for production_health in [false, true] {
            let output = run_audit(&AuditOptions {
                analysis: analysis(&root, threads),
                base: Some("HEAD~1".to_owned()),
                production_health: Some(production_health),
                ..AuditOptions::default()
            })
            .expect("audit runs");
            let section = output.dead_code.expect("audit runs dead code");
            let mut found = entries_of(&root, &section.output.workspace_diagnostics);
            found.retain(|(kind, _)| kind.starts_with("source-"));
            assert_eq!(
                found,
                [
                    (
                        "source-read-failure".to_owned(),
                        "broken.test.ts".to_owned()
                    ),
                    ("source-parse-degraded".to_owned(), "syntax.ts".to_owned()),
                ],
                "threads {threads}, production health {production_health}"
            );
        }
    }
}
