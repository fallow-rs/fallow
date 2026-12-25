use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

use super::super::super::protocol::{
    DryRunResult, DryTest, InitRequest, LinkFault, Ready, RemoteError, Request, Response,
    TestStatus, UnhandledError,
};
use super::super::clock::Clock as _;
use super::super::kill::{Killers, SettledVerdict};
use super::super::stored::overlay_entry_id;
use super::{
    CachedResult, FakeClock, FakeJournal, FakeSpawner, MutantStatus, OutcomeJournal, ResultLookup,
    RunStatus, ScheduleConfig, ScheduledOverlay, VITEST_CAPS, config, plan, ready, run_result,
    run_schedule, tid,
};
use rustc_hash::FxHashMap;

fn overlay(index: usize, key: &str, file: &str, code: &str) -> ScheduledOverlay {
    let source: Arc<str> = Arc::from(code);
    let end = u32::try_from(source.len()).expect("len");
    ScheduledOverlay {
        index,
        key: key.to_owned(),
        mutant_id: format!("ov-{key}"),
        file: file.to_owned(),
        patch_sha256: format!("{index:064x}"),
        source,
        region: (0, end),
        replacement: code.to_owned(),
        cacheable: true,
    }
}

fn baseline_dry(tests: &[(&str, f64)]) -> DryRunResult {
    DryRunResult {
        tests: tests
            .iter()
            .map(|&(name, ms)| DryTest {
                test_id: tid(name),
                file: "test/a.test.ts".to_owned(),
                duration_ms: Some(ms),
                status: TestStatus::Pass,
                failure_kind: None,
                message: None,
                index: None,
            })
            .collect(),
        hits: tests
            .iter()
            .map(|&(name, _)| (tid(name), vec!["m1".to_owned()]))
            .collect(),
        static_hits: Vec::new(),
        file_hits: None,
        unhandled_errors: Vec::new(),
        unloaded_paths: Vec::new(),
        file_setup_ms: BTreeMap::from([("test/a.test.ts".to_owned(), 10.0)]),
        duplicate_test_ids: Vec::new(),
        incomplete_files: Vec::new(),
    }
}

fn overlay_dry_result(statuses: &[(&str, TestStatus, Option<&str>)]) -> DryRunResult {
    DryRunResult {
        tests: statuses
            .iter()
            .map(|&(name, status, failure_kind)| DryTest {
                test_id: tid(name),
                file: "test/a.test.ts".to_owned(),
                duration_ms: Some(5.0),
                status,
                failure_kind: failure_kind.map(str::to_owned),
                message: None,
                index: None,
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

fn overlay_config(concurrency: usize, run_dir: &Path) -> ScheduleConfig {
    let mut cfg = config(concurrency);
    cfg.init.run_dir = run_dir.to_string_lossy().into_owned();
    cfg.init
        .path_map
        .insert("src/a.ts".to_owned(), "files/src/a.ts".to_owned());
    cfg.init.options.probe_only_files = vec!["src/a.ts".to_owned(), "src/other.ts".to_owned()];
    cfg
}

fn is_overlay_init(init: &InitRequest) -> Option<&str> {
    init.path_map
        .values()
        .map(String::as_str)
        .find(|mapped| mapped.starts_with("overlays/"))
}

/// Tracks which companion indices received an overlay `InitRequest`.
#[derive(Default)]
struct OverlayTracker {
    overlay_indices: Mutex<rustc_hash::FxHashSet<usize>>,
}

impl OverlayTracker {
    fn record_init(&self, index: usize, init: &InitRequest) -> Option<String> {
        let mapped = is_overlay_init(init)?.to_owned();
        self.overlay_indices.lock().expect("lock").insert(index);
        Some(mapped)
    }

    fn is_overlay(&self, index: usize) -> bool {
        self.overlay_indices.lock().expect("lock").contains(&index)
    }

    fn count(&self) -> usize {
        self.overlay_indices.lock().expect("lock").len()
    }
}

#[derive(Debug, Default)]
struct OverlayFakeCache {
    entries: FxHashMap<String, (String, CachedResult)>,
}

impl ResultLookup for OverlayFakeCache {
    fn key(
        &self,
        _ready: &Ready,
        mutant: &super::ScheduledMutant,
        _tests: &[String],
        _test_files: &[String],
    ) -> String {
        format!("key-{}", mutant.id)
    }

    fn get(&self, mutant_id: &str, key: &str) -> Option<CachedResult> {
        self.entries
            .get(mutant_id)
            .filter(|(stored, _)| stored == key)
            .map(|(_, result)| result.clone())
    }
}

#[test]
fn overlay_runs_after_last_switch_retry_and_removes_file() {
    let dir = tempfile::tempdir().expect("dir");
    let run_dir = dir.path().to_path_buf();
    let seen_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let overlay_paths = Arc::new(Mutex::new(Vec::<(String, bool, bool)>::new()));
    let tracker = Arc::new(OverlayTracker::default());
    let events = Arc::clone(&seen_events);
    let paths = Arc::clone(&overlay_paths);
    let run_dir_check = run_dir.clone();
    let track = Arc::clone(&tracker);

    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            if let Some(mapped) = track.record_init(index, init) {
                let on_disk = run_dir_check.join(&mapped).is_file();
                let probe_removed = !init
                    .options
                    .probe_only_files
                    .iter()
                    .any(|file| file == "src/a.ts");
                paths
                    .lock()
                    .expect("paths")
                    .push((mapped, on_disk, probe_removed));
                events
                    .lock()
                    .expect("events")
                    .push(format!("overlay-init:{index}"));
            } else {
                events
                    .lock()
                    .expect("events")
                    .push(format!("switch-init:{index}"));
            }
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if track.is_overlay(index) {
                events
                    .lock()
                    .expect("events")
                    .push(format!("overlay-dry:{index}"));
                // Both t2 and t1 fail: smallest test id (t1) must win.
                Ok(Response::DryRun(overlay_dry_result(&[
                    ("t2", TestStatus::Fail, Some("assertion")),
                    ("t1", TestStatus::Fail, Some("assertion")),
                ])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t2", 5.0), ("t1", 5.0)])))
            }
        }
        Request::Run(run) => {
            events
                .lock()
                .expect("events")
                .push(format!("switch-run:{index}"));
            // m1 survives so it triggers a switch retry before the overlay pass.
            Ok(run_result(run, RunStatus::Survived, None))
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut p = plan(&["m1"]);
    p.overlays = vec![overlay(0, "a-first", "src/a.ts", "export const X = 4;\n")];
    let cfg = overlay_config(1, &run_dir);
    let outcome = run_schedule(&spawner, &p, &cfg).expect("schedule");

    let log = seen_events.lock().expect("events").clone();
    let last_switch_run = log
        .iter()
        .rposition(|event| event.starts_with("switch-run:"))
        .expect("switch runs");
    let first_overlay_init = log
        .iter()
        .position(|event| event.starts_with("overlay-init:"))
        .expect("overlay init");
    assert!(
        first_overlay_init > last_switch_run,
        "overlay must start after the last switch retry: {log:?}"
    );

    let recorded_paths = overlay_paths.lock().expect("paths").clone();
    assert_eq!(recorded_paths.len(), 1);
    assert_eq!(recorded_paths[0].0, "overlays/0/src/a.ts");
    assert!(recorded_paths[0].1, "overlay file exists during process");
    assert!(
        recorded_paths[0].2,
        "overlay file removed from probe_only_files"
    );
    assert!(
        !run_dir.join("overlays/0/src/a.ts").exists(),
        "overlay file removed after process ends"
    );

    let result = &outcome.overlay_results["a-first"];
    assert_eq!(result.status(), MutantStatus::Killed);
    assert_eq!(result.killed_by().cloned(), Some(tid("t1")));
    assert_eq!(result.covering_tests, vec![tid("t1"), tid("t2")]);
}

#[test]
fn no_overlay_edits_makes_no_extra_spawns() {
    let spawner = FakeSpawner::new(move |_, request| match request {
        Request::Init(_) => Ok(ready(VITEST_CAPS, "5.0.4")),
        Request::DryRun { .. } => Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)]))),
        Request::Run(run) => Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let p = plan(&["m1"]);
    let outcome = run_schedule(&spawner, &p, &config(1)).expect("schedule");
    assert_eq!(spawner.spawns.load(Ordering::SeqCst), 1);
    assert!(outcome.overlay_results.is_empty());
    assert_eq!(outcome.timings.overlay, Duration::ZERO);
}

#[test]
fn overlay_pass_respects_concurrency_and_entry_id_order() {
    let dir = tempfile::tempdir().expect("dir");
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(2));
    let tracker = Arc::new(OverlayTracker::default());
    let gated = Arc::new(AtomicUsize::new(0));

    let active = Arc::clone(&in_flight);
    let peak = Arc::clone(&max_in_flight);
    let gate = Arc::clone(&barrier);
    let track = Arc::clone(&tracker);
    let gate_count = Arc::clone(&gated);

    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            track.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if !track.is_overlay(index) {
                return Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])));
            }
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(current, Ordering::SeqCst);
            if gate_count.fetch_add(1, Ordering::SeqCst) < 2 {
                gate.wait();
            }
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(Response::DryRun(overlay_dry_result(&[(
                "t1",
                TestStatus::Fail,
                Some("assertion"),
            )])))
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut p = plan(&[]);
    p.overlays = vec![
        overlay(0, "a", "src/a.ts", "export const A = 1;\n"),
        overlay(1, "b", "src/a.ts", "export const B = 2;\n"),
        overlay(2, "c", "src/a.ts", "export const C = 3;\n"),
    ];
    let cfg = overlay_config(2, dir.path());
    let outcome = run_schedule(&spawner, &p, &cfg).expect("schedule");

    assert_eq!(max_in_flight.load(Ordering::SeqCst), 2);
    assert_eq!(outcome.overlay_results.len(), 3);
    assert!(
        outcome
            .overlay_results
            .values()
            .all(|r| r.status() == MutantStatus::Killed)
    );

    // With concurrency 1, order is strictly 0, 1, 2.
    let single_order = Arc::new(Mutex::new(Vec::<String>::new()));
    let single_track = Arc::new(OverlayTracker::default());
    let order_ref = Arc::clone(&single_order);
    let st = Arc::clone(&single_track);
    let single = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            if let Some(mapped) = st.record_init(index, init) {
                order_ref.lock().expect("order").push(mapped);
            }
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if st.is_overlay(index) {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Fail,
                    Some("assertion"),
                )])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    run_schedule(&single, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert_eq!(
        *single_order.lock().expect("order"),
        vec![
            "overlays/0/src/a.ts",
            "overlays/1/src/a.ts",
            "overlays/2/src/a.ts"
        ]
    );
}

#[test]
fn deadline_and_mutant_time_cap_give_pending_without_spawning() {
    let dir = tempfile::tempdir().expect("dir");
    let clock = FakeClock::new();
    let clock_step = Arc::clone(&clock);
    let tracker = Arc::new(OverlayTracker::default());
    let track = Arc::clone(&tracker);

    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            assert!(
                track.record_init(index, init).is_none(),
                "overlay process must not start when deadline passed"
            );
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            clock_step.advance(Duration::from_secs(10));
            Ok(Response::DryRun(baseline_dry(&[("t1", 500.0)])))
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut p = plan(&[]);
    p.overlays = vec![overlay(0, "a", "src/a.ts", "export const A = 1;\n")];
    let mut cfg = overlay_config(1, dir.path());
    cfg.deadline = Some(clock.now() + Duration::from_secs(5));
    cfg.clock = clock;

    let outcome = run_schedule(&spawner, &p, &cfg).expect("schedule");
    assert_eq!(tracker.count(), 0);
    assert_eq!(outcome.overlay_results["a"].status(), MutantStatus::Pending);

    // Mutant time cap lower than estimate also gives pending with 0 overlay spawns.
    let cap_tracker = Arc::new(OverlayTracker::default());
    let ct = Arc::clone(&cap_tracker);
    let cap_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            assert!(
                ct.record_init(index, init).is_none(),
                "overlay process must not start when capped"
            );
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => Ok(Response::DryRun(baseline_dry(&[("t1", 500.0)]))),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut cap_cfg = overlay_config(1, dir.path());
    cap_cfg.mutant_time_cap = Some(Duration::from_millis(100));
    let cap_outcome = run_schedule(&cap_spawner, &p, &cap_cfg).expect("schedule");
    assert_eq!(cap_tracker.count(), 0);
    assert_eq!(
        cap_outcome.overlay_results["a"].status(),
        MutantStatus::Pending
    );
}

#[test]
fn unfinished_confirmation_and_budget_timeout_become_pending() {
    let dir = tempfile::tempdir().expect("dir");
    let clock = FakeClock::new();
    let clock_step = Arc::clone(&clock);
    let tracker = Arc::new(OverlayTracker::default());
    let track = Arc::clone(&tracker);

    // First overlay run survives and advances past deadline -> retry cannot
    // start -> must become Pending (NOT unconfirmed Survived).
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            track.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if track.is_overlay(index) {
                clock_step.advance(Duration::from_secs(10));
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Pass,
                    None,
                )])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut p = plan(&[]);
    p.overlays = vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")];
    let mut cfg = overlay_config(1, dir.path());
    cfg.deadline = Some(clock.now() + Duration::from_secs(5));
    cfg.clock = clock;
    let outcome = run_schedule(&spawner, &p, &cfg).expect("schedule");
    assert_eq!(tracker.count(), 1);
    assert_eq!(outcome.overlay_results["a"].status(), MutantStatus::Pending);

    // Global deadline expiry during overlay dry_run returns Pending, NOT Timeout.
    let clock2 = FakeClock::new();
    let step2 = Arc::clone(&clock2);
    let track2 = Arc::new(OverlayTracker::default());
    let t2 = Arc::clone(&track2);
    let budget_timeout_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t2.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if t2.is_overlay(index) {
                step2.advance(Duration::from_secs(10));
                Err(LinkFault::Timeout)
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut cfg2 = overlay_config(1, dir.path());
    cfg2.deadline = Some(clock2.now() + Duration::from_secs(5));
    cfg2.clock = clock2;
    let outcome2 = run_schedule(&budget_timeout_spawner, &p, &cfg2).expect("schedule");
    assert_eq!(track2.count(), 1, "no doubled retry on budget expiry");
    assert_eq!(
        outcome2.overlay_results["a"].status(),
        MutantStatus::Pending
    );
}

#[test]
fn watchdog_timeout_retries_with_doubled_limit_then_reports_timeout() {
    let dir = tempfile::tempdir().expect("dir");
    let tracker = Arc::new(OverlayTracker::default());
    let track = Arc::clone(&tracker);
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            track.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if track.is_overlay(index) {
                Err(LinkFault::Timeout)
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 100.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut p = plan(&[]);
    p.overlays = vec![overlay(0, "a", "src/a.ts", "while (true) {}\n")];
    let outcome = run_schedule(&spawner, &p, &overlay_config(1, dir.path())).expect("schedule");

    let result = &outcome.overlay_results["a"];
    assert_eq!(result.status(), MutantStatus::Timeout);
    assert!(result.retried);
    assert_eq!(result.cache_key, None);
    let overlay_waits: Vec<Duration> = spawner
        .dry_run_waits
        .lock()
        .expect("waits")
        .iter()
        .filter(|(idx, _)| tracker.is_overlay(*idx))
        .map(|(_, wait)| *wait)
        .collect();
    assert_eq!(overlay_waits.len(), 2);
    // Allow 50ms slack because request_until bounds against Instant::now().
    let diff = overlay_waits[1].abs_diff(overlay_waits[0] * 2);
    assert!(
        diff < Duration::from_millis(50),
        "expected doubled timeout: first={:?}, second={:?}",
        overlay_waits[0],
        overlay_waits[1]
    );
}

#[test]
fn survivor_retry_confirms_or_marks_flaky() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = Arc::new(FakeJournal::default());

    // Both runs pass -> confirmed survived, journaled.
    let agree_track = Arc::new(OverlayTracker::default());
    let at = Arc::clone(&agree_track);
    let agree_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            at.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if at.is_overlay(index) {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Pass,
                    None,
                )])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut p = plan(&[]);
    p.overlays = vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")];
    let mut cfg = overlay_config(1, dir.path());
    cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let outcome = run_schedule(&agree_spawner, &p, &cfg).expect("schedule");
    let res = &outcome.overlay_results["a"];
    assert_eq!(res.status(), MutantStatus::Survived);
    assert!(res.retried);
    assert!(res.cache_key.is_some());
    assert_eq!(
        journal.ids(),
        vec![overlay_entry_id(&p.overlays[0].patch_sha256)]
    );

    // First run survives, retry kills -> flaky, not journaled.
    let flaky_journal = Arc::new(FakeJournal::default());
    let flaky_track = Arc::new(OverlayTracker::default());
    let ft = Arc::clone(&flaky_track);
    let overlay_runs = Arc::new(AtomicUsize::new(0));
    let runs = Arc::clone(&overlay_runs);
    let flaky_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            ft.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if !ft.is_overlay(index) {
                return Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])));
            }
            if runs.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Pass,
                    None,
                )])))
            } else {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Fail,
                    Some("assertion"),
                )])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut flaky_cfg = overlay_config(1, dir.path());
    flaky_cfg.journal = Some(Arc::clone(&flaky_journal) as Arc<dyn OutcomeJournal>);
    let flaky_outcome = run_schedule(&flaky_spawner, &p, &flaky_cfg).expect("schedule");
    let flaky_res = &flaky_outcome.overlay_results["a"];
    assert_eq!(flaky_res.status(), MutantStatus::Flaky);
    assert!(flaky_res.retried);
    assert_eq!(flaky_res.cache_key, None);
    assert!(flaky_journal.ids().is_empty());
}

#[test]
fn cache_hit_resume_and_non_cacheable_import_change() {
    let dir = tempfile::tempdir().expect("dir");
    let ov = overlay(0, "a", "src/a.ts", "export const A = 2;\n");
    let entry_id = overlay_entry_id(&ov.patch_sha256);
    let key = format!("overlay:src/a.ts:{}", ov.patch_sha256);

    // Cache hit -> 0 overlay spawns.
    let mut cache = OverlayFakeCache::default();
    cache.entries.insert(
        entry_id,
        (
            key,
            CachedResult {
                verdict: SettledVerdict::from_store(
                    MutantStatus::Killed,
                    Killers {
                        killed_by: Some(tid("t1")),
                        ..Killers::default()
                    },
                ),
                duration_ms: None,
                retried: false,
                timeout_cause: None,
            },
        ),
    );
    let cache = Arc::new(cache);
    let cache_track = Arc::new(OverlayTracker::default());
    let ct = Arc::clone(&cache_track);
    let cache_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            assert!(
                ct.record_init(index, init).is_none(),
                "cached overlay must not spawn"
            );
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)]))),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut p = plan(&[]);
    p.overlays = vec![ov.clone()];
    let mut cfg = overlay_config(1, dir.path());
    cfg.cache = Some(Arc::clone(&cache) as Arc<dyn ResultLookup>);
    let outcome = run_schedule(&cache_spawner, &p, &cfg).expect("schedule");
    assert_eq!(cache_track.count(), 0);
    let cached = &outcome.overlay_results["a"];
    assert_eq!(cached.status(), MutantStatus::Killed);
    assert!(cached.cached);
    assert!(!cached.resumed);

    // Non-cacheable overlay (changes static imports) ignores cache entry and runs fresh.
    let mut non_cacheable = ov;
    non_cacheable.cacheable = false;
    let nc_track = Arc::new(OverlayTracker::default());
    let nct = Arc::clone(&nc_track);
    let nc_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            nct.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if nct.is_overlay(index) {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Fail,
                    Some("assertion"),
                )])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut p_nc = plan(&[]);
    p_nc.overlays = vec![non_cacheable];
    let nc_outcome = run_schedule(&nc_spawner, &p_nc, &cfg).expect("schedule");
    assert_eq!(nc_track.count(), 1);
    assert!(!nc_outcome.overlay_results["a"].cached);
    assert_eq!(nc_outcome.overlay_results["a"].cache_key, None);
}

#[test]
fn resume_journal_skips_completed_overlays() {
    let dir = tempfile::tempdir().expect("dir");
    let ov = overlay(0, "a", "src/a.ts", "export const A = 2;\n");
    let ov2 = overlay(1, "b", "src/a.ts", "export const B = 3;\n");
    let entry_id = overlay_entry_id(&ov.patch_sha256);
    let key = format!("overlay:src/a.ts:{}", ov.patch_sha256);
    let mut journal = FakeJournal::default();
    journal.resume.insert(
        entry_id,
        (
            key,
            CachedResult {
                verdict: SettledVerdict::from_store(
                    MutantStatus::Survived,
                    Killers {
                        killed_by: None,
                        ..Killers::default()
                    },
                ),
                duration_ms: None,
                retried: true,
                timeout_cause: None,
            },
        ),
    );
    let journal = Arc::new(journal);
    let res_track = Arc::new(OverlayTracker::default());
    let rt = Arc::clone(&res_track);
    let resume_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            rt.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if rt.is_overlay(index) {
                Ok(Response::DryRun(overlay_dry_result(&[(
                    "t1",
                    TestStatus::Fail,
                    Some("assertion"),
                )])))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut p = plan(&[]);
    p.overlays = vec![ov, ov2.clone()];
    let mut resume_cfg = overlay_config(1, dir.path());
    resume_cfg.journal = Some(Arc::clone(&journal) as Arc<dyn OutcomeJournal>);
    let resume_outcome = run_schedule(&resume_spawner, &p, &resume_cfg).expect("schedule");
    assert_eq!(res_track.count(), 1, "only second overlay spawns");
    assert!(resume_outcome.overlay_results["a"].resumed);
    assert_eq!(
        resume_outcome.overlay_results["a"].status(),
        MutantStatus::Survived
    );
    assert_eq!(
        resume_outcome.overlay_results["b"].status(),
        MutantStatus::Killed
    );
    assert_eq!(journal.ids(), vec![overlay_entry_id(&ov2.patch_sha256)]);
}

#[test]
fn load_failure_vs_runner_signal_unattributed_error_and_sanitized_findings() {
    let dir = tempfile::tempdir().expect("dir");
    let mut p = plan(&[]);
    p.overlays = vec![overlay(
        0,
        "a",
        "src/a.ts",
        "export const SECRET_PATCH = 2;\n",
    )];

    // File-attributed load error -> killed with killed_by: None.
    let load_track = Arc::new(OverlayTracker::default());
    let lt = Arc::clone(&load_track);
    let load_fail_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            lt.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if lt.is_overlay(index) {
                let mut dry = overlay_dry_result(&[]);
                dry.unhandled_errors.push(UnhandledError {
                    origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                    message: "SyntaxError: broken module".to_owned(),
                    file: Some("test/a.test.ts".to_owned()),
                });
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let load_fail =
        run_schedule(&load_fail_spawner, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert_eq!(
        load_fail.overlay_results["a"].status(),
        MutantStatus::Killed
    );
    assert_eq!(load_fail.overlay_results["a"].killed_by().cloned(), None);

    // Node child killed by signal -> RuntimeError (NOT cached kill).
    let sig_track = Arc::new(OverlayTracker::default());
    let st = Arc::clone(&sig_track);
    let sig_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            st.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if st.is_overlay(index) {
                let mut dry = overlay_dry_result(&[]);
                dry.unhandled_errors.push(UnhandledError {
                    origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                    message: "node:test ended on signal SIGKILL".to_owned(),
                    file: Some("test/a.test.ts".to_owned()),
                });
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let sig_outcome =
        run_schedule(&sig_spawner, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert_eq!(
        sig_outcome.overlay_results["a"].status(),
        MutantStatus::RuntimeError
    );
    assert_eq!(sig_outcome.overlay_results["a"].cache_key, None);

    // Unattributed worker error (file: None) -> RuntimeError (NOT cached kill).
    let unattr_track = Arc::new(OverlayTracker::default());
    let ut = Arc::clone(&unattr_track);
    let unattr_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            ut.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if ut.is_overlay(index) {
                let mut dry = overlay_dry_result(&[]);
                dry.unhandled_errors.push(UnhandledError {
                    origin: Some(crate::mutation::protocol::ErrorOrigin::Unhandled),
                    message: "Worker terminated unexpectedly".to_owned(),
                    file: None,
                });
                Ok(Response::DryRun(dry))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let unattr_outcome =
        run_schedule(&unattr_spawner, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert_eq!(
        unattr_outcome.overlay_results["a"].status(),
        MutantStatus::RuntimeError
    );
}

#[test]
fn overlay_fault_findings_sanitize_remote_error_text() {
    let dir = tempfile::tempdir().expect("dir");
    let mut p = plan(&[]);
    p.overlays = vec![overlay(
        0,
        "a",
        "src/a.ts",
        "export const SECRET_PATCH = 2;\n",
    )];
    let leak_track = Arc::new(OverlayTracker::default());
    let lkt = Arc::clone(&leak_track);
    let leak_spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            lkt.record_init(index, init);
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => {
            if lkt.is_overlay(index) {
                Err(LinkFault::Remote(RemoteError {
                    code: "runner-error".to_owned(),
                    message: "Code frame: export const SECRET_PATCH = 2;".to_owned(),
                    retryable: false,
                }))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let leak_outcome =
        run_schedule(&leak_spawner, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert_eq!(
        leak_outcome.overlay_results["a"].status(),
        MutantStatus::RuntimeError
    );
    assert!(!leak_outcome.findings.is_empty());
    for finding in &leak_outcome.findings {
        assert!(
            !finding.message.contains("SECRET_PATCH"),
            "issue leaked authored text: {}",
            finding.message
        );
        assert_eq!(finding.stderr_tail, None);
    }
}

#[test]
fn overlay_only_failing_test_does_not_pollute_switch_baseline_and_kill_matrix_skips_overlays() {
    let dir = tempfile::tempdir().expect("dir");
    // Switch file src/a.ts -> test/a.test.ts (passing).
    // Overlay-only file src/ov.ts -> test/ov.test.ts (has a failing test AND a passing test).
    // Switch baseline must ONLY run test/a.test.ts and report 0 baseline failures.
    let track = Arc::new(OverlayTracker::default());
    let t = Arc::clone(&track);
    let spawner = FakeSpawner::new(move |index, request| match request {
        Request::Init(init) => {
            t.record_init(index, init);
            let Response::Ready(mut r) = ready(VITEST_CAPS, "5.0.4") else {
                unreachable!();
            };
            r.test_files = vec!["test/a.test.ts".to_owned(), "test/ov.test.ts".to_owned()];
            Ok(Response::Ready(r))
        }
        Request::DryRun { test_files } => {
            if t.is_overlay(index) {
                Ok(Response::DryRun(DryRunResult {
                    tests: vec![DryTest {
                        test_id: "test/ov.test.ts::passes".to_owned(),
                        file: "test/ov.test.ts".to_owned(),
                        duration_ms: Some(5.0),
                        status: TestStatus::Fail,
                        failure_kind: Some("assertion".to_owned()),
                        message: None,
                        index: None,
                    }],
                    hits: BTreeMap::new(),
                    static_hits: Vec::new(),
                    file_hits: None,
                    unhandled_errors: Vec::new(),
                    unloaded_paths: Vec::new(),
                    file_setup_ms: BTreeMap::new(),
                    duplicate_test_ids: Vec::new(),
                    incomplete_files: Vec::new(),
                }))
            } else if test_files == &["test/ov.test.ts".to_owned()] {
                Ok(Response::DryRun(DryRunResult {
                    tests: vec![
                        DryTest {
                            test_id: "test/ov.test.ts::already-broken".to_owned(),
                            file: "test/ov.test.ts".to_owned(),
                            duration_ms: Some(5.0),
                            status: TestStatus::Fail,
                            failure_kind: Some("assertion".to_owned()),
                            message: None,
                            index: None,
                        },
                        DryTest {
                            test_id: "test/ov.test.ts::passes".to_owned(),
                            file: "test/ov.test.ts".to_owned(),
                            duration_ms: Some(5.0),
                            status: TestStatus::Pass,
                            failure_kind: None,
                            message: None,
                            index: None,
                        },
                    ],
                    hits: BTreeMap::new(),
                    static_hits: Vec::new(),
                    file_hits: None,
                    unhandled_errors: Vec::new(),
                    unloaded_paths: Vec::new(),
                    file_setup_ms: BTreeMap::new(),
                    duplicate_test_ids: Vec::new(),
                    incomplete_files: Vec::new(),
                }))
            } else {
                Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)])))
            }
        }
        Request::Run(run) => Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });

    let mut p = plan(&["m1"]);
    p.overlays = vec![overlay(0, "ov", "src/ov.ts", "export const Y = 2;\n")];
    p.overlay_file_test_files
        .insert("src/ov.ts".to_owned(), vec!["test/ov.test.ts".to_owned()]);
    let outcome = run_schedule(&spawner, &p, &overlay_config(1, dir.path())).expect("schedule");
    assert!(
        outcome.baseline_failures.is_empty(),
        "overlay-only test failure must not pollute switch baseline: {:?}",
        outcome.baseline_failures
    );
    assert_eq!(outcome.results["m1"].status(), MutantStatus::Killed);
    assert_eq!(outcome.overlay_results["ov"].status(), MutantStatus::Killed);
    assert_eq!(
        outcome.overlay_results["ov"]
            .killed_by()
            .map(String::as_str),
        Some("test/ov.test.ts::passes")
    );
}

#[test]
fn kill_matrix_targets_skip_overlay_pass() {
    let dir = tempfile::tempdir().expect("dir");
    let target_spawner = FakeSpawner::new(move |_, request| match request {
        Request::Init(init) => {
            assert!(
                is_overlay_init(init).is_none(),
                "kill-matrix-for must not spawn overlay"
            );
            Ok(ready(VITEST_CAPS, "5.0.4"))
        }
        Request::DryRun { .. } => Ok(Response::DryRun(baseline_dry(&[("t1", 5.0)]))),
        Request::Run(run) => Ok(run_result(run, RunStatus::Killed, Some(&tid("t1")))),
        _ => Err(LinkFault::Protocol("unexpected".to_owned())),
    });
    let mut target_plan = plan(&["m1"]);
    target_plan.overlays = vec![overlay(0, "a", "src/a.ts", "export const A = 2;\n")];
    let mut target_cfg = overlay_config(1, dir.path());
    target_cfg.targets = vec!["test/a.test.ts".to_owned()];
    let target_outcome =
        run_schedule(&target_spawner, &target_plan, &target_cfg).expect("schedule");
    assert!(target_outcome.overlay_results.is_empty());
}
