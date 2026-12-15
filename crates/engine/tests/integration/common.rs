//! Fixture helpers that more than one test module uses.

#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use fallow_engine::duplication::EngineCloneMetadata;
use std::fs;
use std::path::Path;

pub use fallow_engine::git_fixture::fixture_git as git;

/// Run nested head and base joins on this fixture's own analysis workers.
pub fn run_audit(
    options: &fallow_engine::programmatic::AuditOptions,
) -> Result<
    fallow_output::runtime_output::AuditProgrammaticOutput<EngineCloneMetadata>,
    fallow_output::ProgrammaticError,
> {
    fallow_engine::thread_pool::in_audit_pool(|| fallow_engine::programmatic::run_audit(options))
}

/// Write `content` to `path` below `root`, and create the parent directories.
pub fn write(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, content).unwrap();
}

/// Stage every change in `root` and commit it.
pub fn commit(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", message]);
}

/// Read a programmatic report for assertions about analysis and scope.
pub fn analysis(mut report: serde_json::Value) -> serde_json::Value {
    fallow_output::wire::read_report(&mut report).expect("valid saved analysis report");
    report
}
