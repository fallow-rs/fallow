//! The read-set oracle of the result cache key and of the dry-run cache key:
//! a change to each project file that a cold run of the runner reads must
//! change the key of each result and of the dry run of a test file.
//!
//! The oracle sees the key through the cache counts of a real run: after a
//! neutral edit of a traced file, a cached run must not reuse a result. A
//! control run with no edit must reuse each result, so a cache that never
//! hits cannot pass the oracle.

use super::project::{Project, available_runners, vitest_package};
use super::template::{Runner, append_neutral_edit, swap};
use super::trace::trace;

/// The files that each trace must hold. A missing file means that the trace
/// stopped to see a read, and the oracle would check too little. A runner
/// release can read more files: the oracle checks each extra file too, so
/// the set is a lower bound, not an exact list.
fn expected_reads(runner: Runner) -> Vec<&'static str> {
    let mut reads = vec![
        "package.json",
        "src/math.ts",
        "test/helper.ts",
        "test/math.test.ts",
    ];
    match runner {
        Runner::Vitest => reads.extend(["test/setup.ts", "vitest.config.ts"]),
        Runner::Bun => reads.extend([
            "bunfig.toml",
            "test/preload.ts",
            "tsconfig.base.json",
            "tsconfig.json",
        ]),
    }
    reads.sort_unstable();
    reads
}

/// A project file that no runner reads. The negative control edits it.
const UNREAD_FILE: &str = "README.md";

fn check_read_set(runner: Runner) {
    let Some(vitest) = vitest_package() else {
        return;
    };
    if !available_runners().contains(&runner) {
        return;
    }
    let project = Project::new(runner, &vitest);
    let traced = trace(&project.root, runner);
    let missing: Vec<&str> = expected_reads(runner)
        .into_iter()
        .filter(|path| !traced.contains(*path))
        .collect();
    assert!(
        missing.is_empty(),
        "the {runner:?} trace misses {missing:?}: {traced:?}"
    );

    let first = project.run(true);
    assert!(
        first.stored > 0,
        "the first run stores no result: {:?}",
        first.observation
    );
    let control = project.run(true);
    assert_eq!(
        control.hits, first.stored,
        "a run with no edit reuses each stored result"
    );
    assert!(
        control.dry_run_hits > 0,
        "a run with no edit reuses each stored dry run"
    );
    append_neutral_edit(&project.root, UNREAD_FILE);
    assert!(
        !traced.contains(UNREAD_FILE),
        "the runner reads {UNREAD_FILE}"
    );
    let unread = project.run(true);
    assert_eq!(
        (unread.hits, unread.dry_run_hits),
        (first.stored, control.dry_run_hits),
        "an edit of a file that the runner does not read keeps each stored result and dry run, so a key that hashes the whole tree fails this oracle"
    );

    // The manifest fields that no test run reads are not key parts, so a
    // license and a script edit keep each stored result and dry run.
    swap(
        &project.root,
        "package.json",
        "\"private\":true,",
        "\"private\":true,\"license\":\"MIT\",\"scripts\":{\"build\":\"tsc\"},",
    );
    let metadata = project.run(true);
    assert_eq!(
        (metadata.hits, metadata.dry_run_hits),
        (first.stored, control.dry_run_hits),
        "an edit of the license and the scripts of package.json keeps each stored result and dry run"
    );

    // A traced file that only one test file reads changes the dry-run key of
    // that file only, so the check asks for fewer dry-run hits, not for none.
    let uncovered: Vec<&String> = traced
        .iter()
        .filter(|path| {
            append_neutral_edit(&project.root, path);
            let run = project.run(true);
            run.hits > 0 || run.dry_run_hits >= control.dry_run_hits
        })
        .collect();
    assert!(
        uncovered.is_empty(),
        "the {runner:?} runner reads these files, but a change to them does not change the result cache key or a dry-run key: {uncovered:?}\ntraced: {traced:?}"
    );
}

#[test]
fn each_file_that_vitest_reads_is_a_key_part() {
    check_read_set(Runner::Vitest);
}

#[test]
fn each_file_that_bun_test_reads_is_a_key_part() {
    check_read_set(Runner::Bun);
}
