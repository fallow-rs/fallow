use std::fs;

use serde_json::{Value, json};

use super::*;
use crate::mutation::protocol::{InitOptions, InitRequest};
use crate::mutation::result_cache::{KeyFiles, ResultCache};
use crate::mutation::run_dir::RunFile;

const A: &str = "test/a.test.ts";
const B: &str = "test/b.test.ts";
const RUNNER: &str = "5.0.4";
const RUNTIME: &str = "v24.11.0";

struct Fixture {
    _dir: tempfile::TempDir,
    mutation_cache: std::path::PathBuf,
    cache: Arc<DryRunCache>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (path, text) in [
        ("src/a.ts", "export const a = 1;\n"),
        (A, "import { a } from '../src/a';\n"),
        (B, "import { a } from '../src/a';\n"),
        ("package.json", "{\"name\":\"fixture\"}\n"),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    let mutation_cache = root.join(".fallow/mutation");
    let keys = Arc::new(ResultCache::keys_only(
        &mutation_cache,
        root,
        "vitest",
        KeyFiles {
            reach_files: vec!["src/a.ts".to_owned()],
            test_file_reach: BTreeMap::from([(A.to_owned(), vec![0]), (B.to_owned(), vec![0])]),
            support_files: Vec::new(),
            runner_projects: Vec::new(),
        },
    ));
    let init = InitRequest {
        root: root.to_string_lossy().into_owned(),
        runner: "vitest".to_owned(),
        config_path: None,
        run_dir: "/cache/run-1".to_owned(),
        path_map: BTreeMap::from([("src/a.ts".to_owned(), "run/src/a.ts".to_owned())]),
        options: InitOptions::default(),
    };
    let files = [RunFile {
        path: "src/a.ts",
        code: "export const a = __m(1) ? 0 : 1;\n",
    }];
    let cache = Arc::new(DryRunCache::open(
        &mutation_cache,
        keys,
        &files,
        None,
        &init,
    ));
    Fixture {
        _dir: dir,
        mutation_cache,
        cache,
    }
}

fn ready() -> Ready {
    Ready {
        runner_version: RUNNER.to_owned(),
        runtime_version: RUNTIME.to_owned(),
        test_files: Vec::new(),
        capabilities: capabilities(),
        notes: Vec::new(),
    }
}

fn capabilities() -> Capabilities {
    Capabilities {
        per_test_attribution: true,
        test_filter: true,
        hot_switch: true,
        bail: true,
        fresh_modules_per_run: true,
        replay: true,
        record: true,
        adopt: true,
        worker_check: true,
        ..Capabilities::default()
    }
}

/// The facts of one test file whose test hits `hits`.
fn file(name: &str, hits: &[&str], seen: bool) -> Value {
    let test = format!("{name}::adds");
    json!({
        "tests": [{ "test_id": test, "duration_ms": 2.0, "status": "pass" }],
        "hits": { test: hits },
        "static_hits": [],
        "loaded": ["src/a.ts", "src/elsewhere.ts"],
        "setup_ms": 1.0,
        "seen": seen,
    })
}

fn facts(fixture: &Fixture, files: &Value) -> Value {
    json!({
        "format": 1,
        "plan_id": fixture.cache.plan_id(),
        "nonce": "n1",
        "runner_version": RUNNER,
        "runtime_version": RUNTIME,
        "capabilities": {
            "per_test_attribution": true, "test_filter": true, "hot_switch": true,
            "bail": true, "fresh_modules_per_run": true, "batch_mutants": false,
            "replay": true, "record": true, "adopt": true, "worker_check": true,
        },
        "files": files,
    })
}

fn write(fixture: &Fixture, facts: &Value) -> std::path::PathBuf {
    let plan_id = fixture.cache.plan_id();
    let dir = fixture.mutation_cache.join(TEST_RUNS_DIR).join(&plan_id);
    fs::create_dir_all(&dir).unwrap();
    let plan = json!({
        "format": PLAN_FORMAT,
        "fallow_version": "0.0.0",
        "plan_id": plan_id,
        "nonce": "n1",
        "root": "/project",
        "config_path": null,
        "run_dir": "/cache/run-1",
        "path_map": { "src/a.ts": "run/src/a.ts" },
        "projects": [],
        "plugin": "/companion/test-run/vitest.mjs",
        "facts": dir.join(FACTS_FILE),
        "key_parts": {
            A: fixture.cache.plan_part(A),
            B: fixture.cache.plan_part(B),
        },
    });
    fs::write(dir.join(PLAN_FILE), plan.to_string()).unwrap();
    let path = dir.join(FACTS_FILE);
    fs::write(&path, facts.to_string()).unwrap();
    path
}

fn open(fixture: &Fixture) -> TestRunFacts {
    TestRunFacts::open(&fixture.mutation_cache, Arc::clone(&fixture.cache)).expect("facts")
}

fn lookup(facts: &TestRunFacts, file: &str) -> Option<StoredDryRun> {
    let key = facts.key(&ready(), file);
    facts.get(file, &key)
}

#[test]
fn a_run_without_facts_of_its_plan_reads_none() {
    let fixture = fixture();
    assert!(TestRunFacts::open(&fixture.mutation_cache, Arc::clone(&fixture.cache)).is_none());
}

#[test]
fn the_facts_of_a_file_with_the_key_of_the_run_stand_in_for_its_dry_run() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(&fixture, &json!({ A: file(A, &["m1"], true) })),
    );
    let facts = open(&fixture);
    let stored = lookup(&facts, A).expect("used");
    assert!(stored.from_test_run);
    assert_eq!(stored.loaded_paths, vec!["src/a.ts".to_owned()]);
    assert_eq!(stored.hits[&format!("{A}::adds")], vec!["m1".to_owned()]);
    assert!(lookup(&facts, B).is_none());
    let output = facts.output();
    assert_eq!((output.used, output.fell_back), (1, 1));
    assert_eq!(output.fallback_reasons[NOT_IN_TEST_RUN], 1);
    assert_eq!(output.refused, None);
}

#[test]
fn a_test_run_of_another_runner_version_gives_no_facts() {
    let fixture = fixture();
    let mut document = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    document["runner_version"] = json!("4.1.0");
    write(&fixture, &document);
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().fallback_reasons[KEY_CHANGED], 1);
}

#[test]
fn a_changed_test_file_after_the_test_run_gives_no_facts() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(&fixture, &json!({ A: file(A, &["m1"], true) })),
    );
    let root = fixture.mutation_cache.parent().unwrap().parent().unwrap();
    fs::write(root.join(A), "import { a } from '../src/a';\n// changed\n").unwrap();
    let keys = Arc::new(ResultCache::keys_only(
        &fixture.mutation_cache,
        root,
        "vitest",
        KeyFiles {
            reach_files: vec!["src/a.ts".to_owned()],
            test_file_reach: BTreeMap::from([(A.to_owned(), vec![0])]),
            support_files: Vec::new(),
            runner_projects: Vec::new(),
        },
    ));
    let init = InitRequest {
        root: root.to_string_lossy().into_owned(),
        runner: "vitest".to_owned(),
        config_path: None,
        run_dir: "/cache/run-1".to_owned(),
        path_map: BTreeMap::from([("src/a.ts".to_owned(), "run/src/a.ts".to_owned())]),
        options: InitOptions::default(),
    };
    let files = [RunFile {
        path: "src/a.ts",
        code: "export const a = __m(1) ? 0 : 1;\n",
    }];
    let changed = Arc::new(DryRunCache::open(
        &fixture.mutation_cache,
        keys,
        &files,
        None,
        &init,
    ));
    assert_eq!(changed.plan_id(), fixture.cache.plan_id());
    let facts = TestRunFacts::open(&fixture.mutation_cache, changed).expect("facts");
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().fallback_reasons[KEY_CHANGED], 1);
}

#[test]
fn a_run_option_unlike_a_dry_run_refuses_each_fact() {
    let fixture = fixture();
    let mut document = facts(
        &fixture,
        &json!({ A: file(A, &["m1"], true), B: file(B, &["m1"], true) }),
    );
    document["unusable"] = json!(["isolate-false"]);
    write(&fixture, &document);
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert!(lookup(&facts, B).is_none());
    let output = facts.output();
    assert_eq!(output.refused.as_deref(), Some("isolate-false"));
    assert_eq!(output.fallback_reasons["isolate-false"], 2);
    assert_eq!(output.used, 0);
}

#[test]
fn a_file_that_saw_hits_and_reports_none_refuses_the_run() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({ A: file(A, &[], true), B: file(B, &["m1"], true) }),
        ),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, B).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some(HITS_LOST));
}

#[test]
fn a_file_with_no_covering_test_keeps_its_facts() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({ A: file(A, &[], false), B: file(B, &[], false) }),
        ),
    );
    let facts = open(&fixture);
    let stored = lookup(&facts, A).expect("used");
    assert!(stored.hits.values().all(Vec::is_empty));
    assert!(lookup(&facts, B).is_some());
    assert_eq!(facts.output().refused, None);
    assert_eq!(facts.output().used, 2);
}

#[test]
fn a_failed_or_retried_test_falls_back_for_its_file_only() {
    let fixture = fixture();
    let mut failed = file(A, &["m1"], true);
    failed["tests"][0]["status"] = json!("fail");
    let mut retried = file(B, &["m1"], true);
    retried["unusable"] = json!(["retried-test"]);
    write(
        &fixture,
        &facts(&fixture, &json!({ A: failed, B: retried })),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert!(lookup(&facts, B).is_none());
    let reasons = facts.output().fallback_reasons;
    assert_eq!(reasons["failed-test"], 1);
    assert_eq!(reasons["retried-test"], 1);
}

#[test]
fn a_file_with_an_error_falls_back() {
    let fixture = fixture();
    let mut document = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    document["unhandled_errors"] = json!([{ "file": A }]);
    write(&fixture, &document);
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().fallback_reasons["file-error"], 1);
}

#[test]
fn facts_of_an_earlier_plan_step_are_refused() {
    let fixture = fixture();
    let mut document = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    document["nonce"] = json!("n0");
    write(&fixture, &document);
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("other-plan"));
}

#[test]
fn a_partial_facts_file_is_refused() {
    let fixture = fixture();
    let path = write(
        &fixture,
        &facts(&fixture, &json!({ A: file(A, &["m1"], true) })),
    );
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, &text[..text.len() / 2]).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("unreadable"));
}

#[test]
fn a_file_without_the_seen_flag_is_not_a_facts_file_of_this_format() {
    let fixture = fixture();
    let mut entry = file(A, &["m1"], true);
    entry.as_object_mut().unwrap().remove("seen");
    write(&fixture, &facts(&fixture, &json!({ A: entry })));
    assert_eq!(
        open(&fixture).output().refused.as_deref(),
        Some("unreadable")
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_at_the_facts_file_is_refused() {
    let fixture = fixture();
    let path = write(
        &fixture,
        &facts(&fixture, &json!({ A: file(A, &["m1"], true) })),
    );
    let elsewhere = fixture.mutation_cache.join("elsewhere.json");
    fs::rename(&path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("unreadable"));
}

#[test]
fn facts_that_the_scheduler_refuses_count_as_a_fallback() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(&fixture, &json!({ A: file(A, &["m1"], true) })),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some());
    facts.refused(A, "unknown-mutant");
    let output = facts.output();
    assert_eq!(output.used, 0);
    assert_eq!(output.fallback_reasons["unknown-mutant"], 1);
}

#[test]
fn a_plan_whose_test_files_each_have_cached_facts_needs_no_test_run() {
    use super::super::mutation_test_run::covers;
    use crate::mutation::scheduler::DryRunEntry;
    let fixture = fixture();
    let files = [A.to_owned(), B.to_owned()];
    assert!(!covers(&fixture.cache, &files, &ready()));
    let entry = |file: &str| DryRunEntry {
        test_file: file.to_owned(),
        key: fixture.cache.key(&ready(), file),
        facts: StoredDryRun::default(),
    };
    fixture.cache.record(&[entry(A)]);
    assert!(!covers(&fixture.cache, &files, &ready()));
    fixture.cache.record(&[entry(B)]);
    assert!(covers(&fixture.cache, &files, &ready()));
    let other = Ready {
        runner_version: "4.1.0".to_owned(),
        ..ready()
    };
    assert!(!covers(&fixture.cache, &files, &other));
}

#[test]
fn a_file_outside_the_plan_falls_back_with_its_own_reason() {
    let fixture = fixture();
    let extra = "test/extra.test.ts";
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({ A: file(A, &["m1"], true), extra: file(extra, &["m1"], true) }),
        ),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some());
    assert!(lookup(&facts, extra).is_none());
    assert_eq!(facts.output().fallback_reasons[NOT_IN_PLAN], 1);
}
