//! The parse work of the typed tool sequence that the MCP server runs:
//! `run_dead_code`, `run_duplication`, `run_health` and `run_trace_file`,
//! then the same sequence again.
//!
//! The store is process-wide. A child process keeps other engine tests out
//! of the counts. A store that keeps nothing counts the parse work of the path
//! without a warm store: each session parses through the persisted cache.
//!
//! Unix only: a warm parse needs the inode change time of each source file,
//! which other platforms do not expose, so there the store never reuses a
//! parse and counts nothing.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap/expect to keep fixture setup concise"
)]

use std::path::Path;
use std::sync::Arc;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::{
    ComplexityOptions, DeadCodeOptions, DuplicationOptions, TraceFileOptions, run_dead_code,
    run_duplication, run_health, run_trace_file,
};
use fallow_engine::warm_parse::{self, WarmParseCounts, WarmParseLimits, WarmParseStore};

const SOURCE_FILES: usize = 4;

fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"warm-parse-sequence","main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './utils';\nimport { other } from './other';\nused(other);\n",
    )
    .expect("index");
    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = (value: number): number => value;\nexport const unused = 1;\n",
    )
    .expect("utils");
    std::fs::write(root.join("src/other.ts"), "export const other = 2;\n").expect("other");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 3;\n").expect("orphan");
    project
}

fn analysis(root: &Path) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        ..AnalysisOptions::default()
    }
}

fn run_sequence(root: &Path) {
    run_dead_code(&DeadCodeOptions {
        analysis: analysis(root),
        ..DeadCodeOptions::default()
    })
    .expect("dead code");
    run_duplication(&DuplicationOptions {
        analysis: analysis(root),
        ..DuplicationOptions::default()
    })
    .expect("duplication");
    run_health(&ComplexityOptions {
        analysis: analysis(root),
        ..ComplexityOptions::default()
    })
    .expect("health");
    run_trace_file(&TraceFileOptions {
        analysis: analysis(root),
        file: "src/index.ts".to_string(),
    })
    .expect("trace file");
}

fn counts_for(limits: WarmParseLimits) -> WarmParseCounts {
    let project = project();
    let store = Arc::new(WarmParseStore::new(limits));
    warm_parse::install(Some(Arc::clone(&store)));
    run_sequence(project.path());
    run_sequence(project.path());
    warm_parse::install(None);
    store.counts()
}

#[test]
fn a_repeated_tool_sequence_parses_each_file_once_with_a_warm_store() {
    const CHILD: &str = "FALLOW_TEST_WARM_PARSE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args([
                "--exact",
                "warm_parse_sequence::a_repeated_tool_sequence_parses_each_file_once_with_a_warm_store",
            ])
            .output()
            .expect("run the parse sequence in isolation");
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "The child must run the parse sequence. {output:?}"
        );
        return;
    }

    let without_reuse = counts_for(WarmParseLimits {
        max_entries: 0,
        ..WarmParseLimits::default()
    });
    let warm = counts_for(WarmParseLimits::default());

    assert_eq!(
        without_reuse,
        WarmParseCounts {
            parse_runs: 6,
            modules_parsed: SOURCE_FILES,
            disk_cache_hits: 5 * SOURCE_FILES,
            modules_reused: 0,
        },
        "without reuse, each dead-code, health and trace session reads the persisted cache"
    );
    assert_eq!(
        warm,
        WarmParseCounts {
            parse_runs: 1,
            modules_parsed: SOURCE_FILES,
            disk_cache_hits: 0,
            modules_reused: 5 * SOURCE_FILES,
        },
        "with the store, only the first session parses"
    );
}
