//! Each analysis returns only the workspace diagnostics of its own run.
//!
//! The MCP server, the language server and the Node binding run many analyses
//! in one process. A diagnostic of one analysis must not reach the report of
//! another analysis of the same root, before it or beside it (issue #7009).

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use fallow_engine::programmatic::{
    AnalysisOptions, ComplexityFlags, ComplexityOptions, DeadCodeOptions, DuplicationOptions,
    run_dead_code, run_duplication, run_health,
};

use crate::common::{commit, git, write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Analysis {
    DeadCode,
    Duplication,
    Health,
}

const ANALYSES: [Analysis; 3] = [Analysis::DeadCode, Analysis::Duplication, Analysis::Health];

/// A checkout with one commit. Health then records `change-coupling-skipped`,
/// and dead code records the checks that the project does not configure.
fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    write(
        root,
        "package.json",
        r#"{"name":"run-diagnostics","main":"src/index.ts"}"#,
    );
    write(
        root,
        "src/index.ts",
        "export const entry = (): number => 1;\nconsole.log(entry());\n",
    );
    git(root, &["init", "-q"]);
    commit(root, "first");
    project
}

/// The sorted diagnostic kinds that one analysis of `root` returns.
fn kinds(analysis: Analysis, root: &Path) -> Vec<String> {
    let options = AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        ..AnalysisOptions::default()
    };
    let diagnostics = match analysis {
        Analysis::DeadCode => {
            run_dead_code(&DeadCodeOptions {
                analysis: options,
                ..DeadCodeOptions::default()
            })
            .expect("dead code runs")
            .output
            .workspace_diagnostics
        }
        Analysis::Duplication => {
            run_duplication(&DuplicationOptions {
                analysis: options,
                ..DuplicationOptions::default()
            })
            .expect("duplication runs")
            .output
            .workspace_diagnostics
        }
        Analysis::Health => {
            run_health(&ComplexityOptions {
                analysis: options,
                flags: fallow_types::flag_set!(ComplexityFlags { HOTSPOTS: true }),
                ..ComplexityOptions::default()
            })
            .expect("health runs")
            .workspace_diagnostics
        }
    };
    let mut kinds: Vec<String> = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.kind.id().to_owned())
        .collect();
    kinds.sort();
    kinds
}

/// The kinds of an analysis on a root that no other analysis read.
fn first_run_kinds(analysis: Analysis) -> Vec<String> {
    kinds(analysis, project().path())
}

#[test]
fn an_analysis_returns_no_diagnostic_of_an_earlier_analysis() {
    let expected = ANALYSES.map(|analysis| (analysis, first_run_kinds(analysis)));
    assert!(
        expected[2]
            .1
            .contains(&"change-coupling-skipped".to_owned())
            && !expected[1]
                .1
                .contains(&"change-coupling-skipped".to_owned()),
        "only health records the skipped section: {expected:?}"
    );

    for earlier in ANALYSES {
        for (later, alone) in &expected {
            let project = project();
            kinds(earlier, project.path());
            assert_eq!(
                &kinds(*later, project.path()),
                alone,
                "{later:?} after {earlier:?}"
            );
        }
    }
}

#[test]
fn overlapping_analyses_do_not_share_diagnostics() {
    const ROUNDS: usize = 8;
    let project = project();
    let root = project.path();
    let start = std::sync::Barrier::new(2);

    // The assertions run after the join: a panic between two rounds would
    // leave the other thread at the barrier.
    let rounds = std::thread::scope(|scope| {
        [Analysis::Health, Analysis::Duplication]
            .map(|analysis| {
                let start = &start;
                scope.spawn(move || {
                    let seen: Vec<Vec<String>> = std::iter::repeat_with(|| {
                        start.wait();
                        kinds(analysis, root)
                    })
                    .take(ROUNDS)
                    .collect();
                    (analysis, seen)
                })
            })
            .map(|thread| thread.join().expect("analysis thread"))
    });
    for (analysis, seen) in rounds {
        let alone = first_run_kinds(analysis);
        for (round, kinds) in seen.iter().enumerate() {
            assert_eq!(kinds, &alone, "{analysis:?}, round {round}");
        }
    }
}
