use std::fs;

use serde_json::{Value, json};

use super::super::mutation_test_run::PLAN_FORMAT;
use super::*;
use crate::mutation::protocol::Capabilities;
use crate::mutation::protocol::{InitOptions, InitRequest};
use crate::mutation::result_cache::{KeyFiles, ResultCache};
use crate::mutation::run_dir::RunFile;

const A: &str = "test/a.test.ts";
const B: &str = "test/b.test.ts";
const RUNNER: &str = "5.0.4";
const RUNTIME: &str = "v24.11.0";

struct Fixture {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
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
            imports_root_manifest: false,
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
        root: root.to_path_buf(),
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
        "tests": [{ "test_id": test, "duration_ms": 2.0, "status": "pass", "seen": seen }],
        "hits": { test: hits },
        "static_hits": [],
        "loaded": ["src/a.ts", "src/elsewhere.ts"],
        "setup_ms": 1.0,
        "seen": seen,
    })
}

fn facts(fixture: &Fixture, files: &Value) -> Value {
    json!({
        "format": 2,
        "plan_id": fixture.cache.plan_id(),
        "projects": [],
        "project_filter": [],
        "config_option": false,
        "config_file": null,
        "root_option": false,
        "cwd": fixture.root,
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

/// The plan directory of the fixture, with the plan of `projects`.
fn plan_dir(fixture: &Fixture, projects: &[&str], config: Option<&str>) -> std::path::PathBuf {
    let plan_id = fixture.cache.plan_id();
    let dir = fixture.mutation_cache.join(TEST_RUNS_DIR).join(&plan_id);
    fs::create_dir_all(&dir).unwrap();
    let plan = json!({
        "format": PLAN_FORMAT,
        "fallow_version": "0.0.0",
        "plan_id": plan_id,
        "nonce": "n1",
        "root": fixture.root,
        "config_path": config,
        "run_dir": "/cache/run-1",
        "path_map": { "src/a.ts": "run/src/a.ts" },
        "projects": projects,
        "plugin": "/companion/test-run/vitest.mjs",
        "facts_dir": dir,
        "key_parts": {
            A: fixture.cache.plan_part(A),
            B: fixture.cache.plan_part(B),
        },
    });
    fs::write(dir.join(PLAN_FILE), plan.to_string()).unwrap();
    dir
}

/// Writes the plan and the facts of one process.
fn write(fixture: &Fixture, facts: &Value) -> std::path::PathBuf {
    let dir = plan_dir(fixture, &[], None);
    let path = dir.join("facts-1-a.json");
    fs::write(&path, facts.to_string()).unwrap();
    path
}

fn open(fixture: &Fixture) -> TestRunFacts {
    try_open(fixture).expect("facts")
}

fn try_open(fixture: &Fixture) -> Option<TestRunFacts> {
    TestRunFacts::open(
        &fixture.mutation_cache,
        Arc::clone(&fixture.cache),
        &fixture.root,
    )
}

fn lookup(facts: &TestRunFacts, file: &str) -> Option<StoredDryRun> {
    let key = facts.key(&ready(), file);
    facts.get(file, &key)
}

#[test]
fn a_run_without_facts_of_its_plan_reads_none() {
    let fixture = fixture();
    assert!(try_open(&fixture).is_none());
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
            imports_root_manifest: false,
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
    let facts = TestRunFacts::open(&fixture.mutation_cache, changed, &fixture.root).expect("facts");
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
    assert_eq!(facts.output().refused.as_deref(), Some("hits-not-recorded"));
}

#[test]
fn a_test_that_saw_a_mutant_and_reports_only_probes_refuses_the_run() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({ A: file(A, &["r1"], true), B: file(B, &["m1"], true) }),
        ),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, B).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("hits-not-recorded"));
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
    assert_eq!(facts.output().fallback_reasons["not-in-plan"], 1);
}

/// The facts with the identity fields of `change` applied.
fn with(fixture: &Fixture, change: &dyn Fn(&mut Value)) -> Value {
    let mut document = facts(fixture, &json!({ A: file(A, &["m1"], true) }));
    change(&mut document);
    document
}

#[test]
fn a_plan_with_no_facts_file_says_that_the_test_run_wrote_none() {
    let fixture = fixture();
    plan_dir(&fixture, &[], None);
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    let output = facts.output();
    assert_eq!(output.refused.as_deref(), Some("no-facts"));
    assert_eq!(output.fallback_reasons["no-facts"], 1);
}

#[test]
fn a_plan_of_other_scope_flags_on_the_same_commit_says_so() {
    let fixture = fixture();
    git(&fixture.root, &["init", "-q"]);
    git(&fixture.root, &["add", "-A"]);
    git(
        &fixture.root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "c",
        ],
    );
    let runs = fixture.mutation_cache.join(TEST_RUNS_DIR);
    fs::create_dir_all(&runs).unwrap();
    let head = fallow_engine::repo_refs::head_sha(&fixture.root).unwrap();
    let latest =
        |head: Option<String>| json!({ "plan_id": "another-plan", "head": head }).to_string();
    fs::write(runs.join(LATEST_FILE), latest(Some("0".repeat(40)))).unwrap();
    assert!(
        try_open(&fixture).is_none(),
        "a plan step of another commit says nothing"
    );
    fs::write(runs.join(LATEST_FILE), latest(head)).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("other-scope"));
}

fn git(root: &std::path::Path, args: &[&str]) {
    let status = fallow_engine::git_fixture::fixture_git_command(root)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_test_run_of_other_projects_than_the_plan_gives_no_facts() {
    let fixture = fixture();
    plan_dir(&fixture, &[], None);
    write(
        &fixture,
        &with(&fixture, &|facts| {
            facts["projects"] = json!(["a"]);
            facts["project_filter"] = json!(["a"]);
        }),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("projects-differ"));
}

#[test]
fn a_test_run_of_the_projects_of_the_plan_gives_facts() {
    let fixture = fixture();
    let dir = plan_dir(&fixture, &["unit"], None);
    let document = with(&fixture, &|facts| {
        facts["projects"] = json!(["unit"]);
        facts["project_filter"] = json!(["unit"]);
    });
    fs::write(dir.join("facts-1-a.json"), document.to_string()).unwrap();
    assert!(lookup(&open(&fixture), A).is_some());
    let other = with(&fixture, &|facts| {
        facts["projects"] = json!(["unit", "e2e"]);
    });
    fs::write(dir.join("facts-1-a.json"), other.to_string()).unwrap();
    let facts = open(&fixture);
    assert!(
        lookup(&facts, A).is_none(),
        "a run of more projects than the plan"
    );
    assert_eq!(facts.output().refused.as_deref(), Some("projects-differ"));
}

#[test]
fn a_test_run_with_another_config_or_root_gives_no_facts() {
    let fixture = fixture();
    let config = fixture.root.join("vitest.config.ts");
    fs::write(&config, "export default {};\n").unwrap();
    let ci = fixture.root.join("vitest.ci.config.ts");
    fs::write(&ci, "export default {};\n").unwrap();
    for (plan_config, change, expected) in [
        (
            None,
            json!({ "config_option": true, "config_file": ci }),
            Some("config-differs"),
        ),
        (
            Some("vitest.config.ts"),
            json!({ "config_option": true, "config_file": ci }),
            Some("config-differs"),
        ),
        (
            Some("vitest.config.ts"),
            json!({ "config_option": true, "config_file": config }),
            None,
        ),
        (None, json!({ "config_file": config }), None),
        (None, json!({ "root_option": true }), Some("root-differs")),
        (
            None,
            json!({ "cwd": fixture.root.join("packages") }),
            Some("root-differs"),
        ),
    ] {
        let dir = plan_dir(&fixture, &[], plan_config);
        let document = with(&fixture, &|facts| {
            for (key, value) in change.as_object().unwrap() {
                facts[key] = value.clone();
            }
        });
        fs::write(dir.join("facts-1-a.json"), document.to_string()).unwrap();
        let facts = open(&fixture);
        assert_eq!(facts.output().refused.as_deref(), expected, "{change}");
        assert_eq!(lookup(&facts, A).is_some(), expected.is_none(), "{change}");
    }
}

#[test]
fn the_facts_of_two_processes_join_by_test_file() {
    let fixture = fixture();
    let dir = plan_dir(&fixture, &[], None);
    let one = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    let two = facts(&fixture, &json!({ B: file(B, &["m1"], true) }));
    fs::write(dir.join("facts-1-a.json"), one.to_string()).unwrap();
    fs::write(dir.join("facts-2-b.json"), two.to_string()).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some());
    assert!(lookup(&facts, B).is_some());
    assert_eq!(facts.output().used, 2);
}

#[test]
fn a_test_file_in_two_processes_falls_back() {
    let fixture = fixture();
    let dir = plan_dir(&fixture, &[], None);
    let one = facts(
        &fixture,
        &json!({ A: file(A, &["m1"], true), B: file(B, &["m1"], true) }),
    );
    let two = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    fs::write(dir.join("facts-1-a.json"), one.to_string()).unwrap();
    fs::write(dir.join("facts-2-b.json"), two.to_string()).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert!(lookup(&facts, B).is_some());
    assert_eq!(facts.output().fallback_reasons["file-in-two-runs"], 1);
}

#[test]
fn a_refused_process_gives_no_fact_and_keeps_the_facts_of_the_others() {
    let fixture = fixture();
    let dir = plan_dir(&fixture, &[], None);
    let mut refused = facts(&fixture, &json!({ A: file(A, &["m1"], true) }));
    refused["unusable"] = json!(["isolate-false"]);
    let usable = facts(&fixture, &json!({ B: file(B, &["m1"], true) }));
    fs::write(dir.join("facts-1-a.json"), refused.to_string()).unwrap();
    fs::write(dir.join("facts-2-b.json"), usable.to_string()).unwrap();
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert!(lookup(&facts, B).is_some());
    let output = facts.output();
    assert_eq!(output.refused, None);
    assert_eq!(output.fallback_reasons["isolate-false"], 1);
}

#[test]
fn a_test_that_recorded_a_hit_but_has_none_refuses_its_process() {
    let fixture = fixture();
    let mut lost = file(A, &["m1"], true);
    lost["tests"] = json!([
        { "test_id": format!("{A}::adds"), "duration_ms": 2.0, "status": "pass", "seen": true },
        { "test_id": format!("{A}::lost"), "duration_ms": 2.0, "status": "pass", "seen": true },
    ]);
    write(&fixture, &facts(&fixture, &json!({ A: lost })));
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_none());
    assert_eq!(facts.output().refused.as_deref(), Some("hits-not-recorded"));
}

#[test]
fn a_test_that_recorded_no_hit_keeps_its_facts() {
    let fixture = fixture();
    let mut quiet = file(A, &["m1"], true);
    quiet["tests"] = json!([
        { "test_id": format!("{A}::adds"), "duration_ms": 2.0, "status": "pass", "seen": true },
        { "test_id": format!("{A}::quiet"), "duration_ms": 2.0, "status": "pass", "seen": false },
    ]);
    write(&fixture, &facts(&fixture, &json!({ A: quiet })));
    assert!(lookup(&open(&fixture), A).is_some());
}

/// The quoted values of the reason constants in `text`.
fn reason_literals(text: &str, opening: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.trim_start().starts_with(opening))
        .filter_map(|line| line.split('"').nth(1))
        .map(str::to_owned)
        .collect()
}

#[test]
fn each_reason_of_the_import_and_the_plugin_is_in_the_reason_table_and_the_docs() {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let repo = std::path::Path::new(&manifest).join("../..");
    let read = |path: &str| fs::read_to_string(repo.join(path)).unwrap();
    let mut names = Vec::new();
    for path in [
        "crates/api/src/runtime/mutation_test_run_read.rs",
        "crates/api/src/runtime/mutation_test_run_facts.rs",
    ] {
        names.extend(
            reason_literals(&read(path), "const ")
                .into_iter()
                .filter(|name| name.contains('-')),
        );
        names.extend(
            reason_literals(&read(path), "pub(super) const ")
                .into_iter()
                .filter(|name| name.contains('-') || *name == "unreadable"),
        );
    }
    let plugin = read("tools/mutation-runner/src/test-run/vitest.mjs");
    let block = plugin
        .split("const REASONS = Object.freeze({")
        .nth(1)
        .and_then(|rest| rest.split("});").next())
        .expect("the reason block of the plugin");
    names.extend(
        block
            .lines()
            .filter_map(|line| line.split('"').nth(1))
            .map(str::to_owned),
    );
    assert!(names.len() > 20, "{names:?}");
    let docs = read("docs/mutation-testing.md");
    for name in &names {
        assert!(
            fallow_output::test_run_reason(name).is_some(),
            "{name} is not in TEST_RUN_REASONS"
        );
    }
    for reason in fallow_output::TEST_RUN_REASONS {
        assert!(
            docs.contains(&format!("| `{}` |", reason.name)),
            "{} has no row in the reason table of docs/mutation-testing.md",
            reason.name
        );
    }
}

/// The facts of [`file`] with the reach probes `entered` in its test,
/// `statics` outside each test, and `own_probes`.
fn probed_file(name: &str, entered: &[&str], statics: &[&str], own_probes: bool) -> Value {
    let mut entry = file(name, &[], true);
    let test = format!("{name}::adds");
    let mut hits = vec!["m1"];
    hits.extend_from_slice(entered);
    entry["hits"] = json!({ test: hits });
    entry["static_hits"] = json!(statics);
    entry["own_probes"] = json!(own_probes);
    entry
}

#[test]
fn the_probes_of_a_file_leave_its_facts_and_go_to_its_record() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({ A: probed_file(A, &["r1"], &["r2", "r3"], true) }),
        ),
    );
    let facts = open(&fixture);
    let stored = lookup(&facts, A).expect("the probe ids are no unknown mutants");
    assert_eq!(stored.hits[&format!("{A}::adds")], vec!["m1".to_owned()]);
    assert!(stored.static_hits.is_empty(), "{:?}", stored.static_hits);
    let share = facts.share_probes().expect("a share of the used files");
    assert_eq!(share.files, vec![A.to_owned()]);
    assert!(share.statics.is_empty());
    assert!(share.failed.is_empty());
    let entered: Vec<&str> = share.entered[A].iter().map(String::as_str).collect();
    assert_eq!(entered, vec!["r1", "r2", "r3"]);
}

#[test]
fn a_file_that_cannot_prove_it_has_each_probe_gets_no_record() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({
                A: probed_file(A, &["r1"], &["r2"], false),
                B: probed_file(B, &["r1"], &[], true),
            }),
        ),
    );
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some(), "the mutant facts stay usable");
    assert!(lookup(&facts, B).is_some());
    let share = facts.share_probes().expect("a share");
    assert_eq!(share.files, vec![A.to_owned(), B.to_owned()]);
    assert_eq!(share.failed.iter().collect::<Vec<_>>(), vec![A]);
    assert!(!share.entered.contains_key(A));
}

#[test]
fn a_file_with_no_test_that_passed_gets_no_record() {
    let fixture = fixture();
    let mut skipped = probed_file(A, &[], &["r2"], true);
    skipped["tests"][0]["status"] = json!("skip");
    write(&fixture, &facts(&fixture, &json!({ A: skipped })));
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some());
    let share = facts.share_probes().expect("a share");
    assert!(share.failed.contains(A), "{share:?}");
}

#[test]
fn a_file_with_no_test_gets_no_record() {
    let fixture = fixture();
    let mut empty = probed_file(A, &[], &["r2"], true);
    empty["tests"] = json!([]);
    empty["hits"] = json!({});
    empty["seen"] = json!(false);
    write(&fixture, &facts(&fixture, &json!({ A: empty })));
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some());
    let share = facts.share_probes().expect("a share");
    assert!(share.failed.contains(A), "{share:?}");
}

#[test]
fn a_file_with_a_skipped_test_gets_no_record() {
    let fixture = fixture();
    let mut partly = probed_file(A, &["r1"], &[], true);
    partly["tests"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "test_id": format!("{A}::later"), "status": "skip", "seen": false }));
    write(&fixture, &facts(&fixture, &json!({ A: partly })));
    let facts = open(&fixture);
    assert!(lookup(&facts, A).is_some(), "the mutant facts stay usable");
    let share = facts.share_probes().expect("a share");
    assert!(share.failed.contains(A), "{share:?}");
}

#[test]
fn only_the_files_whose_facts_the_run_used_get_a_record() {
    let fixture = fixture();
    write(
        &fixture,
        &facts(
            &fixture,
            &json!({
                A: probed_file(A, &["r1"], &[], true),
                B: probed_file(B, &["r1"], &[], true),
            }),
        ),
    );
    let facts = open(&fixture);
    assert!(facts.share_probes().is_none(), "no file was used yet");
    assert!(lookup(&facts, A).is_some());
    assert!(lookup(&facts, B).is_some());
    facts.refused(B, "bound-file-changed");
    let share = facts.share_probes().expect("a share");
    assert_eq!(share.files, vec![A.to_owned()]);
}
