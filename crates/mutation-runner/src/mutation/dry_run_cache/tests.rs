use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use fallow_config::MutationCacheKey;

use super::super::protocol::{Capabilities, InitOptions, TestStatus};
use super::super::result_cache::KeyFiles;
use super::super::scheduler::StoredTest;
use super::*;

const TEST: &str = "test/a.test.ts";

/// A project with two source files, one test file that reaches `src/a.ts`
/// and `test/helper.ts`, a setup file, a lockfile and a runner config.
fn project(dir: &Path) {
    for (path, text) in [
        ("src/a.ts", "export const a = 1 + 1;\n"),
        ("src/other.ts", "export const other = 3;\n"),
        ("test/helper.ts", "export const exact = true;\n"),
        (TEST, "import { a } from '../src/a';\n"),
        ("test/setup.ts", "globalThis.ready = true;\n"),
        ("package-lock.json", "{\"lockfileVersion\":3}\n"),
        ("vitest.config.ts", "export default {};\n"),
        ("package.json", "{\"name\":\"fixture\"}\n"),
    ] {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

fn result_cache(root: &Path) -> Arc<ResultCache> {
    result_cache_with(root, MutationCacheKey::default())
}

fn result_cache_with(root: &Path, cache_key: MutationCacheKey) -> Arc<ResultCache> {
    Arc::new(ResultCache::keys_only(
        &root.join(".fallow/mutation"),
        root,
        "vitest",
        KeyFiles {
            reach_files: vec!["src/a.ts".to_owned(), "test/helper.ts".to_owned()],
            test_file_reach: BTreeMap::from([(TEST.to_owned(), vec![0, 1])]),
            support_files: vec!["test/setup.ts".to_owned()],
            runner_projects: Vec::new(),
            runner_config: None,
            imports_root_manifest: false,
            content_files: BTreeSet::new(),
            cache_key,
        },
    ))
}

fn init(env: &[(&str, &str)], test_files: &[&str]) -> InitRequest {
    InitRequest {
        root: "/project".to_owned(),
        runner: "vitest".to_owned(),
        config_path: None,
        run_dir: "/cache/run-1".to_owned(),
        path_map: BTreeMap::new(),
        options: InitOptions {
            test_files: test_files.iter().map(|&file| file.to_owned()).collect(),
            env: env
                .iter()
                .map(|&(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            ..InitOptions::default()
        },
    }
}

/// The parts of one run that the tests vary.
struct Run<'a> {
    instrumented: [(&'a str, &'a str); 2],
    operators: Option<&'a [String]>,
    init: InitRequest,
    ready: Ready,
}

impl Default for Run<'_> {
    fn default() -> Self {
        Self {
            instrumented: [
                ("src/a.ts", "export const a = __m(1) ? 1 - 1 : 1 + 1;\n"),
                ("src/other.ts", "export const other = 3;\n"),
            ],
            operators: None,
            init: init(&[], &[]),
            ready: ready("4.1.0", "v26.13.0"),
        }
    }
}

fn ready(runner: &str, runtime: &str) -> Ready {
    Ready {
        runner_version: runner.to_owned(),
        runtime_version: runtime.to_owned(),
        test_files: Vec::new(),
        capabilities: Capabilities::default(),
        notes: Vec::new(),
    }
}

fn open(root: &Path, run: &Run<'_>) -> DryRunCache {
    let files: Vec<RunFile<'_>> = run
        .instrumented
        .iter()
        .map(|&(path, code)| RunFile { path, code })
        .collect();
    DryRunCache::open(
        &root.join(".fallow/mutation"),
        result_cache(root),
        &files,
        run.operators,
        &run.init,
    )
}

fn key(root: &Path, run: &Run<'_>) -> String {
    open(root, run).key(&run.ready, TEST)
}

fn edit(root: &Path, path: &str) {
    let file = root.join(path);
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str("// changed\n");
    fs::write(file, text).unwrap();
}

fn facts() -> StoredDryRun {
    StoredDryRun {
        tests: vec![StoredTest {
            test_id: format!("{TEST}::adds"),
            duration_ms: Some(3.0),
            status: TestStatus::Pass,
            index: None,
        }],
        hits: BTreeMap::from([(format!("{TEST}::adds"), vec!["m1".to_owned()])]),
        setup_ms: Some(1.5),
        ..StoredDryRun::default()
    }
}

#[test]
fn the_key_is_stable_when_no_key_part_changes() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let first = key(dir.path(), &Run::default());
    assert_eq!(first, key(dir.path(), &Run::default()));
    edit(dir.path(), "src/other.ts");
    let scoped = Run {
        init: init(&[], &[TEST, "test/b.test.ts"]),
        instrumented: [
            ("src/a.ts", "export const a = __m(1) ? 1 - 1 : 1 + 1;\n"),
            ("src/other.ts", "export const other = __m(2) ? 2 : 3;\n"),
        ],
        ..Run::default()
    };
    assert_eq!(
        first,
        key(dir.path(), &scoped),
        "a source file outside the reach, its instrumented code, and the test file selection are not key parts"
    );
}

#[test]
fn each_input_of_the_dry_run_of_a_file_changes_its_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let first = key(dir.path(), &Run::default());
    let operators = ["arithmetic-operator".to_owned()];
    let runs = [
        (
            "the instrumented code of a reached source file",
            Run {
                instrumented: [
                    ("src/a.ts", "export const a = __m(9) ? 1 * 1 : 1 + 1;\n"),
                    ("src/other.ts", "export const other = 3;\n"),
                ],
                ..Run::default()
            },
        ),
        (
            "the operators",
            Run {
                operators: Some(&operators),
                ..Run::default()
            },
        ),
        (
            "the runner environment",
            Run {
                init: init(&[("TZ", "UTC")], &[]),
                ..Run::default()
            },
        ),
        (
            "the project root",
            Run {
                init: InitRequest {
                    root: "/moved/project".to_owned(),
                    ..init(&[], &[])
                },
                ..Run::default()
            },
        ),
        (
            "the runner version",
            Run {
                ready: ready("4.1.1", "v26.13.0"),
                ..Run::default()
            },
        ),
        (
            "the runtime version",
            Run {
                ready: ready("4.1.0", "v26.14.0"),
                ..Run::default()
            },
        ),
    ];
    for (part, run) in runs {
        assert_ne!(first, key(dir.path(), &run), "{part}");
    }
    for path in [
        TEST,
        "test/helper.ts",
        "src/a.ts",
        "test/setup.ts",
        "package-lock.json",
        "vitest.config.ts",
    ] {
        edit(dir.path(), path);
        assert_ne!(first, key(dir.path(), &Run::default()), "{path}");
    }
}

#[test]
fn a_saved_entry_is_found_under_its_key_only() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let cache = open(dir.path(), &run);
    let key = cache.key(&run.ready, TEST);
    let stored = cache.record(&[DryRunEntry {
        test_file: TEST.to_owned(),
        key: key.clone(),
        facts: facts(),
    }]);
    assert_eq!(stored, 1);
    cache.save().unwrap();

    let reopened = open(dir.path(), &run);
    assert_eq!(reopened.get(TEST, &key), Some(facts()));
    assert_eq!(reopened.get(TEST, "other key"), None);
    assert_eq!(reopened.get("test/b.test.ts", &key), None);
    crate::mutation::id_epoch::change_store_epoch(
        &dir.path().join(".fallow/mutation").join(DRY_RUN_CACHE_FILE),
    );
    assert_eq!(open(dir.path(), &run).get(TEST, &key), None);
}

#[test]
fn a_file_of_another_format_or_a_broken_file_gives_an_empty_cache() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let cache = open(dir.path(), &run);
    let key = cache.key(&run.ready, TEST);
    cache.record(&[DryRunEntry {
        test_file: TEST.to_owned(),
        key: key.clone(),
        facts: facts(),
    }]);
    cache.save().unwrap();
    let path = dir.path().join(".fallow/mutation").join(DRY_RUN_CACHE_FILE);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace(
            &format!("\"format_version\":{FORMAT_VERSION}"),
            "\"format_version\":0",
        ),
    )
    .unwrap();
    assert_eq!(open(dir.path(), &run).get(TEST, &key), None);
    fs::write(&path, "{").unwrap();
    assert_eq!(open(dir.path(), &run).get(TEST, &key), None);
}

#[test]
fn the_least_recently_used_entries_go_above_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let entry = |file: &str| DryRunEntry {
        test_file: file.to_owned(),
        key: "key".to_owned(),
        facts: facts(),
    };
    let mut cache = open(dir.path(), &run);
    cache.max_entries = 2;
    cache.record(&[entry("a"), entry("b")]);
    cache.save().unwrap();
    let mut cache = open(dir.path(), &run);
    cache.max_entries = 2;
    assert!(cache.get("a", "key").is_some(), "a run uses `a`");
    cache.record(&[entry("c")]);
    cache.save().unwrap();
    let cache = open(dir.path(), &run);
    assert!(cache.get("a", "key").is_some());
    assert!(cache.get("b", "key").is_none(), "`b` is the oldest entry");
    assert!(cache.get("c", "key").is_some());
}

#[test]
fn the_key_of_a_test_run_part_with_the_runner_facts_is_the_dry_run_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let cache = open(dir.path(), &run);
    let part = cache.plan_part(TEST);
    let composed = compose_key(
        &part,
        &run.ready.runner_version,
        &run.ready.runtime_version,
        &run.ready.capabilities,
    );
    assert_eq!(composed, cache.key(&run.ready, TEST));
    let other_runner = compose_key(
        &part,
        "5.0.0",
        &run.ready.runtime_version,
        &run.ready.capabilities,
    );
    assert_ne!(other_runner, cache.key(&run.ready, TEST));
}

#[test]
fn the_plan_part_follows_the_test_file_and_not_the_runner() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let before = open(dir.path(), &run).plan_part(TEST);
    let other_ready = Run {
        ready: ready("5.0.0", "v24.0.0"),
        ..Run::default()
    };
    assert_eq!(before, open(dir.path(), &other_ready).plan_part(TEST));
    edit(dir.path(), "test/helper.ts");
    assert_ne!(before, open(dir.path(), &run).plan_part(TEST));
}

#[test]
fn the_plan_id_follows_the_run_directory_and_the_shared_parts() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let id = open(dir.path(), &run).plan_id();
    assert_eq!(id, open(dir.path(), &Run::default()).plan_id());
    let mut moved = Run::default();
    moved.init.run_dir = "/cache/run-2".to_owned();
    assert_ne!(id, open(dir.path(), &moved).plan_id());
    let operators = ["equality".to_owned()];
    let narrowed = Run {
        operators: Some(&operators),
        ..Run::default()
    };
    assert_ne!(id, open(dir.path(), &narrowed).plan_id());
}

fn ready_with_fresh_modules(fresh: bool) -> Ready {
    let mut ready = ready("4.1.0", "v26.13.0");
    ready.capabilities.fresh_modules_per_run = fresh;
    ready
}

#[test]
fn the_store_keeps_that_the_runner_workers_share_modules_under_its_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let mutation_cache = dir.path().join(".fallow/mutation");
    let key = shares_modules_key(
        &mutation_cache,
        dir.path(),
        "vitest",
        (vec!["vitest.config.ts".to_owned()], Vec::new()),
    );
    assert!(!shares_modules(&mutation_cache, &key), "no store yet");

    let cache = open(dir.path(), &Run::default()).with_shares_modules_key(Some(key.clone()));
    cache.note_shares_modules(&ready_with_fresh_modules(false));
    cache.save().unwrap();
    assert!(shares_modules(&mutation_cache, &key));
    assert!(!shares_modules(&mutation_cache, "another key"));

    edit(dir.path(), "vitest.config.ts");
    let changed = shares_modules_key(
        &mutation_cache,
        dir.path(),
        "vitest",
        (vec!["vitest.config.ts".to_owned()], Vec::new()),
    );
    assert_ne!(changed, key, "a changed runner config asks again");
    assert!(!shares_modules(&mutation_cache, &changed));

    let cache = open(dir.path(), &Run::default()).with_shares_modules_key(Some(key.clone()));
    cache.note_shares_modules(&ready_with_fresh_modules(true));
    cache.save().unwrap();
    assert!(
        !shares_modules(&mutation_cache, &key),
        "fresh modules remove it"
    );
}

#[test]
fn a_store_with_or_without_an_unknown_part_loads() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let entry_key = key(dir.path(), &run);
    let file = dir.path().join(".fallow/mutation").join(DRY_RUN_CACHE_FILE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let entry = serde_json::json!({
        "key": entry_key,
        "facts": serde_json::to_value(facts()).unwrap(),
        "generation": 1
    });
    for extra in [None, Some(("a_later_part", serde_json::json!({"x": 1})))] {
        let mut store = serde_json::json!({
            "format_version": FORMAT_VERSION,
            "id_epoch": fallow_engine::mutation::IdEpoch::CURRENT.0,
            "generation": 1,
            "entries": { TEST: entry.clone() }
        });
        if let Some((name, value)) = &extra {
            store[*name] = value.clone();
        }
        fs::write(&file, serde_json::to_vec(&store).unwrap()).unwrap();
        assert_eq!(
            open(dir.path(), &run).get(TEST, &entry_key),
            Some(facts()),
            "{extra:?}"
        );
    }
}

/// The written-out plan part of the default `bytes` mode: the shared part,
/// the result cache part, and the content hash of each reached instrumented
/// file.
#[test]
fn the_default_plan_part_has_the_written_out_format() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let run = Run::default();
    let mut bytes = Vec::new();
    let mut text = |text: &str| {
        let mut part = (text.len() as u64).to_le_bytes().to_vec();
        part.extend_from_slice(text.as_bytes());
        bytes.extend(part);
    };
    text(&shared_part(None, &run.init));
    text(&result_cache(dir.path()).test_file_part(TEST));
    bytes.extend_from_slice(&1_u64.to_le_bytes());
    let mut text = |text: &str| {
        bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
        bytes.extend_from_slice(text.as_bytes());
    };
    text("src/a.ts");
    text(&hex(&Sha256::digest(run.instrumented[0].1.as_bytes())));
    assert_eq!(
        open(dir.path(), &run).plan_part(TEST),
        hex(&Sha256::digest(&bytes))
    );
}

/// The instrumented text holds the comments of its source, so the `code` key
/// hashes its code. It still holds the mutant ids of the text.
#[test]
fn a_comment_edit_of_a_source_file_keeps_the_code_plan_part() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let part = |cache_key, code: &str| {
        DryRunCache::open(
            &dir.path().join(".fallow/mutation"),
            result_cache_with(dir.path(), cache_key),
            &[RunFile {
                path: "src/a.ts",
                code,
            }],
            None,
            &init(&[], &[]),
        )
        .plan_part(TEST)
    };
    let plain = "export const a = m(\"1\") ? 1 - 1 : 1 + 1;\n";
    let commented = "// one\nexport const a = m(\"1\") ? 1 - 1 : 1 + 1;\n";
    let other_mutant = "export const a = m(\"2\") ? 1 - 1 : 1 + 1;\n";
    let parts = |cache_key| [plain, commented, other_mutant].map(|code| part(cache_key, code));
    let [before, comment, mutant] = parts(MutationCacheKey::Code);
    assert_eq!(before, comment);
    assert_ne!(before, mutant);
    let [before, comment, _] = parts(MutationCacheKey::Bytes);
    assert_ne!(before, comment, "the default key");
}
