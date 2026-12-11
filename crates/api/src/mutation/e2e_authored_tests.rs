//! Authored mutants (`--mutants`) through a real `node:test` run.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::git_fixture::fixture_git as git;
use fallow_output::{
    AuthoredMutantMode, AuthoredMutantStatus, AuthoredNotAppliedReason, MutationReport,
};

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
    assert_eq!(status("top-level"), (AuthoredMutantStatus::Survived, None));
    let top_level = section
        .mutants
        .iter()
        .find(|mutant| mutant.id == "top-level")
        .and_then(|mutant| mutant.result.as_ref())
        .expect("top-level overlay run result");
    assert_eq!(top_level.mode, Some(AuthoredMutantMode::Overlay));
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

#[test]
fn whole_file_overlays_cover_killed_survived_no_coverage_cache_and_no_trace() {
    use crate::mutation::discovery::RuntimeKind;
    if child_runner_package("node-test", RuntimeKind::Node).is_none() {
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    let files = [
        (
            "package.json",
            r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/retry.test.mjs"}}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/retry.mjs","src/uncovered.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
        ),
        (
            "src/retry.mjs",
            "export const LIMIT = 3;\nexport const UNCHECKED = \"ORIGINAL_VALUE\";\nexport function add(a, b) { return a + b; }\n",
        ),
        ("src/uncovered.mjs", "export const IDLE = 1;\n"),
        (
            "test/retry.test.mjs",
            "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { LIMIT, add } from \"../src/retry.mjs\";\n\ntest(\"limit is three\", () => {\n  assert.equal(LIMIT, 3);\n  assert.equal(add(1, 2), 3);\n});\n",
        ),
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

    let marker = "OVERLAY_UNIQUE_MARKER_6084";
    let run_with = |authored: Vec<AuthoredMutantSpec>, no_cache: bool| {
        let options = MutationRunOptions {
            analysis: AnalysisOptions {
                root: Some(root.clone()),
                no_cache,
                ..AnalysisOptions::default()
            },
            scope: MutationRunScope::Paths(vec![
                PathBuf::from("src/retry.mjs"),
                PathBuf::from("src/uncovered.mjs"),
            ]),
            concurrency: Some(1),
            authored,
            ..MutationRunOptions::default()
        };
        run_mutation(&options).expect("the run completes")
    };

    let baseline = run_with(Vec::new(), true);
    let authored = vec![
        spec("ov-killed", "src/retry.mjs", "LIMIT = 3", "LIMIT = 4"),
        spec(
            "ov-survived",
            "src/retry.mjs",
            "UNCHECKED = \"ORIGINAL_VALUE\"",
            &format!("UNCHECKED = \"{marker}\""),
        ),
        spec("ov-nocov", "src/uncovered.mjs", "IDLE = 1", "IDLE = 2"),
    ];

    let first = run_with(authored.clone(), false);
    let normalize_mutants = |mutants: &[fallow_output::MutantResult]| {
        let mut copy = mutants.to_vec();
        for mutant in &mut copy {
            mutant.duration_ms = None;
            for attempt in &mut mutant.attempts {
                attempt.duration_ms = None;
            }
        }
        serde_json::to_string(&copy).expect("json")
    };
    assert_eq!(
        serde_json::to_string(&first.summary).expect("json"),
        serde_json::to_string(&baseline.summary).expect("json"),
    );
    assert_eq!(
        serde_json::to_string(&first.functions).expect("json"),
        serde_json::to_string(&baseline.functions).expect("json"),
    );
    assert_eq!(
        normalize_mutants(&first.mutants),
        normalize_mutants(&baseline.mutants),
    );
    assert_eq!(
        serde_json::to_string(&first.completion).expect("json"),
        serde_json::to_string(&baseline.completion).expect("json"),
    );
    assert_eq!(
        serde_json::to_string(&first.gate_outcomes).expect("json"),
        serde_json::to_string(&baseline.gate_outcomes).expect("json"),
    );

    let section = first.authored.as_ref().expect("authored section");
    let entry = |id: &str| {
        section
            .mutants
            .iter()
            .find(|mutant| mutant.id == id)
            .unwrap_or_else(|| panic!("missing {id}"))
    };
    let killed = entry("ov-killed");
    assert_eq!(killed.status, AuthoredMutantStatus::Killed);
    assert_eq!(
        killed.result.as_ref().and_then(|result| result.mode),
        Some(AuthoredMutantMode::Overlay)
    );
    assert!(
        killed
            .result
            .as_ref()
            .and_then(|result| result.killed_by.as_deref())
            .is_some()
    );

    let survived = entry("ov-survived");
    assert_eq!(survived.status, AuthoredMutantStatus::Survived);
    assert_eq!(
        survived.result.as_ref().and_then(|result| result.mode),
        Some(AuthoredMutantMode::Overlay)
    );

    let nocov = entry("ov-nocov");
    assert_eq!(nocov.status, AuthoredMutantStatus::NoCoverage);
    assert_eq!(
        nocov.result.as_ref().and_then(|result| result.mode),
        Some(AuthoredMutantMode::Overlay)
    );

    // No marker text in cache directory or project directory.
    assert!(
        files_holding(&root.join(".fallow"), marker).is_empty(),
        "marker text stayed in cache dir"
    );
    assert!(
        files_holding(&root.join("src"), marker).is_empty(),
        "marker text stayed in project src"
    );

    // Second run with cache enabled hits the cache and emits identical authored bytes.
    let cached = run_with(authored, false);
    assert!(
        cached.cache.as_ref().is_some_and(|cache| cache.hits >= 2),
        "expected cached hits on repeat overlay run: {:?}",
        cached.cache
    );
    assert_eq!(
        serde_json::to_string(&cached.authored).expect("json"),
        serde_json::to_string(&first.authored).expect("json"),
        "cached overlay run emits identical authored bytes"
    );
}
