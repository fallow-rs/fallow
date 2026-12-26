//! Fake-transport tests for PR 5 (`adopt` + `run` with `bail: true` for
//! whole-file overlay runs on runners that support test-index adoption).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::super::protocol::{
    Adopted, Capabilities, DryRunResult, DryTest, InitRequest, LinkFault, RemoteError, Request,
    Response, RunRequest, RunResult, RunStatus, RunTest, TestStatus, UnhandledError,
};
use super::super::overlay::ScheduledOverlay;
use super::super::stored::OutcomeJournal;
use super::super::{ScheduleConfig, SchedulePlan, run_schedule};
use super::{FakeJournal, FakeSpawner, VITEST_CAPS, config, ready, run_result};
use fallow_output::MutantStatus;
use rustc_hash::FxHashSet;

const ADOPT_CAPS: Capabilities = Capabilities {
    adopt: true,
    ..VITEST_CAPS
};

const TEST_FILE: &str = "test/a.test.ts";

fn tid(name: &str) -> String {
    format!("{TEST_FILE}::{name}")
}

fn overlay(index: usize, key: &str, file: &str, patched: &str) -> ScheduledOverlay {
    ScheduledOverlay {
        key: key.to_owned(),
        mutant_id: format!("ov-{key}"),
        file: file.to_owned(),
        patch_sha256: format!("{index:064x}"),
        index,
        source: Arc::from("export const A = 1;\n"),
        region: (0, "export const A = 1;\n".len() as u32),
        replacement: patched.to_owned(),
        cacheable: true,
    }
}

fn overlay_config(run_dir: &Path) -> ScheduleConfig {
    let mut cfg = config(1);
    cfg.init.run_dir = run_dir.to_string_lossy().into_owned();
    cfg.runner_timeout = Duration::from_secs(5);
    cfg
}

fn is_overlay_init(init: &InitRequest) -> Option<String> {
    init.path_map
        .values()
        .find(|path| path.contains("overlays/"))
        .cloned()
}

fn indexed_baseline(tests: &[(&str, f64)]) -> DryRunResult {
    DryRunResult {
        tests: tests
            .iter()
            .map(|(name, ms)| DryTest {
                test_id: tid(name),
                file: TEST_FILE.to_owned(),
                duration_ms: Some(*ms),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
                index: Some(
                    serde_json::json!({ "project": "", "module": TEST_FILE, "task": name }),
                ),
            })
            .collect(),
        hits: BTreeMap::new(),
        static_hits: Vec::new(),
        file_hits: None,
        unhandled_errors: Vec::new(),
        unloaded_paths: Vec::new(),
        file_setup_ms: BTreeMap::new(),
        duplicate_test_ids: Vec::new(),
        incomplete_files: Vec::new(),
    }
}

fn plan(overlays: Vec<ScheduledOverlay>) -> SchedulePlan {
    SchedulePlan {
        test_files: vec![TEST_FILE.to_owned()],
        file_test_files: BTreeMap::from([("src/a.ts".to_owned(), vec![TEST_FILE.to_owned()])]),
        overlay_file_test_files: BTreeMap::new(),
        mutants: Vec::new(),
        pending: Vec::new(),
        unreached: Vec::new(),
        sampled_out: Vec::new(),
        known_ids: FxHashSet::default(),
        reaching_test_files: BTreeMap::new(),
        overlays,
    }
}

#[derive(Default)]
struct Tracker {
    overlay_companions: Mutex<FxHashSet<usize>>,
    adopted_counts: Mutex<Vec<usize>>,
    run_requests: Mutex<Vec<RunRequest>>,
    overlay_dry_runs: Mutex<usize>,
}

impl Tracker {
    fn record_init(&self, index: usize, init: &InitRequest) {
        if is_overlay_init(init).is_some() {
            self.overlay_companions.lock().expect("lock").insert(index);
        }
    }

    fn is_overlay(&self, index: usize) -> bool {
        self.overlay_companions
            .lock()
            .expect("lock")
            .contains(&index)
    }
}

#[test]
fn overlay_adopts_index_and_runs_fastest_first_with_bail() {
    let dir = tempfile::tempdir().expect("dir");
    let tracker = Arc::new(Tracker::default());
    let t = Arc::clone(&tracker);
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t.record_init(index, init);
            Ok(ready(ADOPT_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if t.is_overlay(index) {
                *t.overlay_dry_runs.lock().expect("lock") += 1;
                return Err(LinkFault::Protocol(
                    "overlay should use adopt+run, not dry_run".to_owned(),
                ));
            }
            Ok(Response::DryRun(indexed_baseline(&[
                ("slow", 80.0),
                ("fast", 2.0),
                ("mid", 20.0),
            ])))
        }
        Request::Adopt(adopt) => {
            assert!(t.is_overlay(index));
            t.adopted_counts
                .lock()
                .expect("lock")
                .push(adopt.tests.len());
            Ok(Response::Adopted(Adopted {
                tests: adopt.tests.len(),
            }))
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    })
    .with_control({
        let t = Arc::clone(&tracker);
        move |index, run| {
            assert!(t.is_overlay(index));
            t.run_requests.lock().expect("lock").push(run.clone());
            Ok(Response::Run(RunResult {
                switch_visit: None,
                mutant_id: None,
                status: RunStatus::Killed,
                killed_by: Some(tid("fast")),
                duration_ms: Some(3.0),
                tests_executed: 1,
                tests: vec![RunTest {
                    test_id: tid("fast"),
                    status: TestStatus::Fail,
                    failure_kind: Some("assertion".to_owned()),
                    message: None,
                }],
                unhandled_errors: Vec::new(),
                loop_timeout: false,
                worker_mode: None,
                worker_runs: Vec::new(),
                isolated_after_pass: false,
                shared_process: false,
            }))
        }
    });

    let p = plan(vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")]);
    let outcome = run_schedule(&spawner, &p, &overlay_config(dir.path())).expect("schedule");

    assert_eq!(outcome.overlay_results["a"].status(), MutantStatus::Killed);
    assert_eq!(
        outcome.overlay_results["a"].killed_by().map(String::as_str),
        Some(tid("fast").as_str())
    );
    assert_eq!(*tracker.overlay_dry_runs.lock().expect("lock"), 0);
    assert_eq!(*tracker.adopted_counts.lock().expect("lock"), vec![3]);
    let runs = tracker.run_requests.lock().expect("lock");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].mutant_id, None);
    assert!(runs[0].bail);
    assert_eq!(runs[0].loop_budget_ms, None);
    assert_eq!(runs[0].worker_mode, None);
    assert_eq!(runs[0].test_ids, vec![tid("fast"), tid("mid"), tid("slow")]);
}

#[test]
fn adopted_overlay_timeout_retries_with_doubled_timeout_ms() {
    let dir = tempfile::tempdir().expect("dir");
    let tracker = Arc::new(Tracker::default());
    let t = Arc::clone(&tracker);
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t.record_init(index, init);
            Ok(ready(ADOPT_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => Ok(Response::DryRun(indexed_baseline(&[("t1", 10.0)]))),
        Request::Adopt(adopt) => Ok(Response::Adopted(Adopted {
            tests: adopt.tests.len(),
        })),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    })
    .with_control({
        let t = Arc::clone(&tracker);
        move |_, run| {
            t.run_requests.lock().expect("lock").push(run.clone());
            Ok(run_result(run, RunStatus::Timeout, None))
        }
    });

    let p = plan(vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")]);
    let outcome = run_schedule(&spawner, &p, &overlay_config(dir.path())).expect("schedule");

    assert_eq!(outcome.overlay_results["a"].status(), MutantStatus::Timeout);
    assert!(outcome.overlay_results["a"].retried);
    let runs = tracker.run_requests.lock().expect("lock");
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1].timeout_ms, runs[0].timeout_ms * 2);
}

#[test]
fn overlay_falls_back_to_dry_run_on_adopt_rejection_or_no_adopt_capability() {
    let dir = tempfile::tempdir().expect("dir");

    // 1. Remote rejection on `adopt` falls back to `dry_run` on the same companion.
    let tracker = Arc::new(Tracker::default());
    let t = Arc::clone(&tracker);
    let reject_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t.record_init(index, init);
            Ok(ready(ADOPT_CAPS, "5.0.4"))
        }
        Request::Adopt(_) => Err(LinkFault::Remote(RemoteError {
            code: "bad-request".to_owned(),
            message: "unknown Vitest project".to_owned(),
            retryable: false,
        })),
        Request::DryRun { .. } => {
            if t.is_overlay(index) {
                *t.overlay_dry_runs.lock().expect("lock") += 1;
                let mut dry = indexed_baseline(&[("t1", 5.0)]);
                dry.tests[0].status = TestStatus::Fail;
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(indexed_baseline(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let p = plan(vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")]);
    let fallback =
        run_schedule(&reject_spawner, &p, &overlay_config(dir.path())).expect("schedule");
    assert_eq!(fallback.overlay_results["a"].status(), MutantStatus::Killed);
    assert_eq!(*tracker.overlay_dry_runs.lock().expect("lock"), 1);

    // 2. Runner without `adopt` capability (node:test) uses `dry_run` directly.
    let node_tracker = Arc::new(Tracker::default());
    let nt = Arc::clone(&node_tracker);
    let no_adopt = Capabilities {
        adopt: false,
        ..VITEST_CAPS
    };
    let node_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            nt.record_init(index, init);
            Ok(ready(no_adopt, "5.0.4"))
        }
        Request::Adopt(_) | Request::Run(_) => Err(LinkFault::Protocol(
            "node:test must not send adopt/run for overlays".to_owned(),
        )),
        Request::DryRun { .. } => {
            if nt.is_overlay(index) {
                *nt.overlay_dry_runs.lock().expect("lock") += 1;
                let mut dry = indexed_baseline(&[("t1", 5.0)]);
                dry.tests[0].status = TestStatus::Fail;
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(indexed_baseline(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let node_out = run_schedule(&node_spawner, &p, &overlay_config(dir.path())).expect("schedule");
    assert_eq!(node_out.overlay_results["a"].status(), MutantStatus::Killed);
    assert_eq!(*node_tracker.overlay_dry_runs.lock().expect("lock"), 1);
}

#[test]
fn adopted_overlay_unattributed_error_beats_failed_test_and_skips_journal_while_load_error_kills() {
    let dir = tempfile::tempdir().expect("dir");
    let p = plan(vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")]);

    let make_spawner = |file: Option<&'static str>, with_failed_test: bool| {
        let tracker = Arc::new(Tracker::default());
        let t = Arc::clone(&tracker);
        FakeSpawner::new(move |index, request| match request {
            Request::Init(init) => {
                t.record_init(index, init);
                Ok(ready(ADOPT_CAPS, "5.0.4"))
            }
            Request::DryRun { .. } => Ok(Response::DryRun(indexed_baseline(&[("t1", 5.0)]))),
            Request::Adopt(adopt) => Ok(Response::Adopted(Adopted {
                tests: adopt.tests.len(),
            })),
            _ => Err(LinkFault::Protocol("unexpected".to_owned())),
        })
        .with_control(move |_, _| {
            let tests = if with_failed_test {
                vec![RunTest {
                    test_id: tid("t1"),
                    status: TestStatus::Fail,
                    failure_kind: Some("assertion".to_owned()),
                    message: None,
                }]
            } else {
                Vec::new()
            };
            Ok(Response::Run(RunResult {
                switch_visit: None,
                mutant_id: None,
                status: RunStatus::Killed,
                killed_by: with_failed_test.then(|| tid("t1")),
                duration_ms: Some(5.0),
                tests_executed: tests.len(),
                tests,
                unhandled_errors: vec![UnhandledError {
                    origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                    message: "worker crashed".to_owned(),
                    file: file.map(str::to_owned),
                }],
                loop_timeout: false,
                worker_mode: None,
                worker_runs: Vec::new(),
                isolated_after_pass: false,
                shared_process: false,
            }))
        })
    };

    // Unattributed runner error alongside a failed test must still become
    // RuntimeError and never write to the journal or populate cache_key.
    let unattr_journal = Arc::new(FakeJournal::default());
    let mut unattr_cfg = overlay_config(dir.path());
    unattr_cfg.journal = Some(Arc::clone(&unattr_journal) as Arc<dyn OutcomeJournal>);
    let unattr = run_schedule(&make_spawner(None, true), &p, &unattr_cfg).expect("schedule");
    assert_eq!(
        unattr.overlay_results["a"].status(),
        MutantStatus::RuntimeError
    );
    assert_eq!(unattr.overlay_results["a"].cache_key, None);
    assert!(unattr_journal.ids().is_empty());

    // File-attributed module-load failure kills and records in the journal.
    let load_journal = Arc::new(FakeJournal::default());
    let mut load_cfg = overlay_config(dir.path());
    load_cfg.journal = Some(Arc::clone(&load_journal) as Arc<dyn OutcomeJournal>);
    let load_err =
        run_schedule(&make_spawner(Some(TEST_FILE), false), &p, &load_cfg).expect("schedule");
    assert_eq!(load_err.overlay_results["a"].status(), MutantStatus::Killed);
    assert_eq!(load_err.overlay_results["a"].killed_by().cloned(), None);
    assert!(load_err.overlay_results["a"].cache_key.is_some());
    assert_eq!(load_journal.ids().len(), 1);
}

#[test]
fn adopted_overlay_identity_shift_falls_back_to_dry_run_on_same_companion() {
    let dir = tempfile::tempdir().expect("dir");
    let tracker = Arc::new(Tracker::default());
    let t = Arc::clone(&tracker);
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t.record_init(index, init);
            Ok(ready(ADOPT_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if t.is_overlay(index) {
                *t.overlay_dry_runs.lock().expect("lock") += 1;
                let mut dry = indexed_baseline(&[("t1", 5.0)]);
                dry.tests[0].status = TestStatus::Fail;
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(indexed_baseline(&[("t1", 5.0)])))
            }
        }
        Request::Adopt(adopt) => Ok(Response::Adopted(Adopted {
            tests: adopt.tests.len(),
        })),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    })
    .with_control(|_, _| {
        // Adapter reports RuntimeError with empty unhandled_errors when an
        // overlay shifts positional task ids in `test.each`.
        Ok(Response::Run(RunResult {
            switch_visit: None,
            mutant_id: None,
            status: RunStatus::RuntimeError,
            killed_by: None,
            duration_ms: Some(5.0),
            tests_executed: 0,
            tests: Vec::new(),
            unhandled_errors: Vec::new(),
            loop_timeout: false,
            worker_mode: None,
            worker_runs: Vec::new(),
            isolated_after_pass: false,
            shared_process: false,
        }))
    });

    let p = plan(vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")]);
    let outcome = run_schedule(&spawner, &p, &overlay_config(dir.path())).expect("schedule");
    assert_eq!(outcome.overlay_results["a"].status(), MutantStatus::Killed);
    assert_eq!(
        outcome.overlay_results["a"].killed_by().map(String::as_str),
        Some(tid("t1").as_str())
    );
    assert_eq!(*tracker.overlay_dry_runs.lock().expect("lock"), 1);
}
