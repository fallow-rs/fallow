//! Authored mutants (`--mutants`) through a real `node:test` run.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::git_fixture::fixture_git as git;
use fallow_output::{AuthoredMutantStatus, AuthoredNotAppliedReason, MutationReport};

use super::e2e_tests::end_to_end::child_runner_package;
use crate::mutation::{AuthoredMutantSpec, MutationRunOptions, MutationRunScope};
use crate::{AnalysisOptions, run_mutation};

const RETRY: &str = "// retry helper\nexport function retry(write, attempts) {\n  let done = 0;\n  for (let i = 0; i < attempts; i++) {\n    if (write(i)) {\n      done++;\n      break;\n    }\n  }\n  return done;\n}\n\nexport const LIMIT = 3;\nexport const twice = (x) => x * 2 + 0 * 2;\n";

const TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { retry } from \"../src/retry.mjs\";\n\ntest(\"retry stops after the first write\", () => {\n  let calls = 0;\n  const done = retry(() => { calls++; return true; }, 5);\n  assert.equal(done, 1);\n  assert.equal(calls, 1);\n});\n";

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    let files = [
        (
            "package.json",
            r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/retry.test.mjs"}}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/retry.mjs","src/other.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
        ),
        ("src/retry.mjs", RETRY),
        ("src/other.mjs", "export const other = 1;\n"),
        ("test/retry.test.mjs", TEST),
    ];
    for (file, text) in files {
        let target = root.join(file);
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::write(target, text).expect("write");
    }
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    (dir, root)
}

fn spec(id: &str, source: &str, find: &str, replace: &str) -> AuthoredMutantSpec {
    AuthoredMutantSpec {
        id: id.to_owned(),
        source: source.to_owned(),
        find: find.to_owned(),
        replace: replace.to_owned(),
        intent: format!("intent of {id}"),
        author: "reviewer".to_owned(),
        source_sha256: None,
    }
}

fn run(root: &Path, authored: Vec<AuthoredMutantSpec>) -> MutationReport {
    let options = MutationRunOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        scope: MutationRunScope::Paths(vec![PathBuf::from("src/retry.mjs")]),
        concurrency: Some(1),
        authored,
        ..MutationRunOptions::default()
    };
    run_mutation(&options).expect("the run completes")
}

/// Each file below `dir` whose text holds `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_holding(&path, needle));
        } else if fs::read_to_string(&path).is_ok_and(|text| text.contains(needle)) {
            found.push(path);
        }
    }
    found
}

/// The status and the reason of each entry of the fixture document.
fn assert_statuses(section: &fallow_output::MutationAuthoredOutput) {
    let status = |id: &str| {
        let mutant = section
            .mutants
            .iter()
            .find(|mutant| mutant.id == id)
            .unwrap_or_else(|| panic!("no entry {id}"));
        (mutant.status, mutant.reason)
    };
    assert_eq!(status("kill"), (AuthoredMutantStatus::Killed, None));
    assert_eq!(status("survive"), (AuthoredMutantStatus::Survived, None));
    assert_eq!(
        status("uncovered"),
        (AuthoredMutantStatus::NoCoverage, None)
    );
    let dna = AuthoredMutantStatus::DoesNotApply;
    assert_eq!(
        status("missing"),
        (dna, Some(AuthoredNotAppliedReason::NoMatch))
    );
    assert_eq!(
        status("twice"),
        (dna, Some(AuthoredNotAppliedReason::MultipleMatches))
    );
    assert_eq!(
        status("parse"),
        (dna, Some(AuthoredNotAppliedReason::ParseError))
    );
    assert_eq!(
        status("comment"),
        (dna, Some(AuthoredNotAppliedReason::NoRuntimeChange))
    );
    assert_eq!(
        status("top-level"),
        (dna, Some(AuthoredNotAppliedReason::NotSwitchable))
    );
    assert_eq!(
        status("scope"),
        (dna, Some(AuthoredNotAppliedReason::OutOfScope))
    );
    assert_eq!(
        status("digest"),
        (dna, Some(AuthoredNotAppliedReason::SourceChanged))
    );
}

#[test]
fn authored_mutants_run_outside_the_score_and_leave_no_trace() {
    use crate::mutation::discovery::RuntimeKind;
    if child_runner_package("node-test", RuntimeKind::Node).is_none() {
        return;
    }
    let (_dir, root) = project();
    let baseline = run(&root, Vec::new());
    assert!(baseline.authored.is_none());

    let skip_write = "const ok = write(i)";
    let authored = vec![
        spec("kill", "src/retry.mjs", "if (write(i))", "if (true)"),
        spec(
            "survive",
            "src/retry.mjs",
            "i < attempts",
            "i < (attempts + 1)",
        ),
        spec(
            "uncovered",
            "src/retry.mjs",
            "x * 2 + 0 * 2",
            "x * 2 + 0 * 3",
        ),
        spec("missing", "src/retry.mjs", skip_write, "const ok = true"),
        spec("twice", "src/retry.mjs", "* 2", "* 4"),
        spec("parse", "src/retry.mjs", "let done = 0;", "let done = ;"),
        spec("comment", "src/retry.mjs", "// retry helper", "// changed"),
        spec("top-level", "src/retry.mjs", "LIMIT = 3", "LIMIT = 4"),
        spec("scope", "src/other.mjs", "other = 1", "other = 2"),
        AuthoredMutantSpec {
            source_sha256: Some("0".repeat(64)),
            ..spec("digest", "src/retry.mjs", "done++;", "done += 2;")
        },
    ];
    let before = fs::read(root.join("src/retry.mjs")).expect("read");
    let report = run(&root, authored.clone());

    assert_eq!(
        report.summary, baseline.summary,
        "the score does not change"
    );
    assert_eq!(report.mutants.len(), baseline.mutants.len());
    assert!(
        report
            .mutants
            .iter()
            .all(|mutant| mutant.location.operator != "authored")
    );
    let section = report.authored.as_ref().expect("an authored section");
    assert_statuses(section);
    assert_eq!(section.counts.total, authored.len());
    let killed = section
        .mutants
        .iter()
        .find(|mutant| mutant.id == "kill")
        .and_then(|mutant| mutant.result.as_ref())
        .expect("a run result");
    assert!(!killed.mutant_id.is_empty());
    assert!(killed.killed_by.is_some());

    let json = serde_json::to_string(&report).expect("json");
    for entry in &authored {
        assert!(!json.contains(&entry.replace), "{} leaks", entry.replace);
    }
    assert_eq!(fs::read(root.join("src/retry.mjs")).expect("read"), before);
    // The instrumented copy of a run with authored mutants holds the patch
    // text, so the run removes its run directory.
    let leaked = files_holding(&root.join(".fallow"), "(attempts + 1)");
    assert!(
        leaked.is_empty(),
        "the patch text stays on disk: {leaked:?}"
    );

    let again = run(&root, authored);
    assert_eq!(
        serde_json::to_string(&again.authored).expect("json"),
        serde_json::to_string(&report.authored).expect("json"),
        "a repeat run gives the same authored bytes"
    );
}
