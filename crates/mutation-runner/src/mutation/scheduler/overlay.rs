//! Whole-file overlay pass for authored edits without a switch host.
//!
//! Runs after the switch run and its retries finish and all switch companions
//! have stopped. Each overlay edit writes its patched file inside the authored
//! run directory, starts one companion with that file mapped in `path_map`,
//! runs the covering test files, compares the result with baseline dry-run
//! facts, shuts down the companion, and removes the overlay file.
//!
//! Test files that only overlay edits need (or that warm reach selection
//! skipped during the switch dry run) are baselined inside this pass so the
//! switch baseline, completion status, and budget never depend on `--mutants`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fallow_output::MutantStatus;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::overlay_file::OverlayFile;
use super::super::protocol::{
    AdoptRequest, AdoptedTest, DryRunResult, LinkFault, Ready, Request, Response, RunRequest,
    RunResult, RunStatus, SharedPass, TestStatus,
};
use super::super::transport::{CompanionLink, CompanionSpawner, SpawnFailure};
use super::control::{CONTROL_RUN_FAILURE, ControlMemo};
use super::dry_facts::passing_order;
use super::error_proof::{AttemptKills, FileCheck, counts, journal_settled};
use super::kill::{KillState, Killer, Killers, MutantVerdict, Proof};
use super::stored::{FinalRun, overlay_entry_id};
use super::{
    DryRunFacts, PhaseRunner, ScheduleConfig, ScheduleError, ScheduleFinding, ScheduleOutcome,
    SchedulePlan, WATCHDOG_GRACE_MS, version_error, window,
};

/// One authored edit that runs as a whole-file overlay after the switch run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledOverlay {
    /// Position in entry `id` order, used for `<run dir>/overlays/<index>/<file>`.
    pub index: usize,
    /// Document entry `id`.
    pub key: String,
    /// Authored mutant id (path, entry `id`, region, original and replacement texts).
    pub mutant_id: String,
    /// Root-relative source file path.
    pub file: String,
    /// Patch digest (`path`, `find`, `replace`).
    pub patch_sha256: String,
    /// Shared BOM-stripped source text of `file`.
    pub source: Arc<str>,
    /// Byte span in `source` to replace.
    pub region: (u32, u32),
    /// Replacement text.
    pub replacement: String,
    /// False when the patched file introduces a runtime module specifier not
    /// present in the original file, declining cache and journal reuse.
    pub cacheable: bool,
}

impl ScheduledOverlay {
    fn render_patched(&self) -> Option<String> {
        let start = self.region.0 as usize;
        let end = self.region.1 as usize;
        let before = self.source.get(..start)?;
        let after = self.source.get(end..)?;
        let mut patched =
            String::with_capacity(before.len() + self.replacement.len() + after.len());
        patched.push_str(before);
        patched.push_str(&self.replacement);
        patched.push_str(after);
        Some(patched)
    }
}

/// The result of one overlay edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayOutcome {
    pub verdict: MutantVerdict,
    pub covering_tests: Vec<String>,
    pub cached: bool,
    pub resumed: bool,
    /// True when a survivor was confirmed by a retry in a new process.
    pub retried: bool,
    pub patch_sha256: String,
    pub cache_key: Option<String>,
}

impl OverlayOutcome {
    #[must_use]
    pub const fn status(&self) -> MutantStatus {
        self.verdict.status()
    }

    #[must_use]
    pub fn killed_by(&self) -> Option<&String> {
        self.verdict.killers().killed_by.as_ref()
    }

    pub(super) fn no_coverage(patch_sha256: &str) -> Self {
        Self {
            verdict: MutantVerdict::without_killer(MutantStatus::NoCoverage),
            covering_tests: Vec::new(),
            cached: false,
            resumed: false,
            retried: false,
            patch_sha256: patch_sha256.to_owned(),
            cache_key: None,
        }
    }

    fn pending(patch_sha256: &str, covering_tests: Vec<String>) -> Self {
        Self {
            verdict: MutantVerdict::without_killer(MutantStatus::Pending),
            covering_tests,
            cached: false,
            resumed: false,
            retried: false,
            patch_sha256: patch_sha256.to_owned(),
            cache_key: None,
        }
    }
}

/// Adopted test plan for an overlay run when the runner supports `adopt` and
/// `bail`. Tests are ordered fastest first so `bail: true` stops on the first
/// failure.
struct AdoptedOverlayPlan {
    adopt_tests: Vec<AdoptedTest>,
    ordered_test_ids: Vec<String>,
}

struct OverlayJob<'a> {
    overlay: &'a ScheduledOverlay,
    covering_tests: Vec<String>,
    test_files: Vec<String>,
    adopted: Option<AdoptedOverlayPlan>,
    cache_key: Option<String>,
    estimate_ms: u64,
    timeout_ms: u64,
    watchdog_ms: u64,
}

/// The errors of a kill that need a proof, see [`super::error_proof`].
enum KillErrors {
    /// A test failed in another way, so the kill needs no proof.
    None,
    /// Each failed test threw an error that is no assertion failure.
    Tests(Vec<String>),
    /// A test of this file threw such an error, and more than one test of the
    /// edited file has its id. The id then does not name a test of the
    /// unedited file.
    OneOf(String),
    /// An error outside the tests, with its test file when it is known.
    File(Option<String>),
}

enum AttemptOutcome {
    Killed {
        killed_by: Option<String>,
        by_error: KillErrors,
    },
    Survived,
    Timeout,
    Interrupted,
    BudgetExpired,
    RuntimeError(ScheduleFinding),
}

enum StoredSource {
    Journal,
    Cache,
}

/// Additional baseline facts collected inside the overlay pass for test files
/// that did not run during the switch dry run.
struct ExtraBaseline {
    facts: DryRunFacts,
    ran_files: FxHashSet<String>,
    /// Index entries from the extra baseline dry run when the runner supports
    /// `adopt`.
    index: FxHashMap<String, AdoptedTest>,
    /// Set when the extra baseline stopped on a signal or time budget.
    pending_files: FxHashSet<String>,
    /// Set when the extra baseline failed with a non-fatal companion error.
    failed_files: FxHashSet<String>,
}

impl ExtraBaseline {
    fn empty() -> Self {
        Self {
            facts: DryRunFacts::empty(),
            ran_files: FxHashSet::default(),
            index: FxHashMap::default(),
            pending_files: FxHashSet::default(),
            failed_files: FxHashSet::default(),
        }
    }
}

/// Runs the whole-file overlay pass after all switch companions have stopped.
pub(super) fn run_overlay_pass(
    runner: PhaseRunner<'_>,
    plan: &SchedulePlan,
    ready: &Ready,
    dry_files: &[String],
    facts: &DryRunFacts,
    outcome: &mut ScheduleOutcome,
) -> Result<(), ScheduleError> {
    let config = runner.config;
    let spawner = runner.spawner;
    if plan.overlays.is_empty() || !config.targets.is_empty() {
        return Ok(());
    }
    let started = config.clock.now();
    let extra = collect_extra_baseline(
        spawner,
        plan,
        config,
        ready,
        dry_files,
        runner.caps.adopt && runner.caps.bail,
    )?;
    let jobs = prepare_jobs(runner, plan, ready, dry_files, (facts, &extra), outcome);
    if jobs.is_empty() {
        outcome.timings.overlay = config.clock.now().saturating_duration_since(started);
        return Ok(());
    }
    let workers = config.concurrency.clamp(1, jobs.len().max(1));
    let phase = OverlayPhase {
        workers,
        memo: runner.memo,
        facts,
        extra: &extra,
        jobs: Mutex::new(VecDeque::from(jobs)),
        results: Mutex::new(Vec::new()),
        fatal: Mutex::new(None),
        stop: AtomicBool::new(false),
        spawner,
        config,
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let phase = &phase;
            scope.spawn(move || phase.work());
        }
    });
    if !phase.stop.load(Ordering::SeqCst) {
        phase.check_open_kills()?;
    }
    if let Some(error) = phase.fatal.into_inner().ok().flatten() {
        return Err(error);
    }
    for (key, result, finding) in phase.results.into_inner().unwrap_or_default() {
        outcome.overlay_results.insert(key, result);
        if let Some(finding) = finding {
            outcome.findings.push(finding);
        }
    }
    outcome.timings.overlay = config.clock.now().saturating_duration_since(started);
    Ok(())
}

/// Static test files reaching `file` for overlay runs. Uses
/// `overlay_file_test_files` when present and falls back to `file_test_files`.
pub(super) fn static_test_files_for<'a>(plan: &'a SchedulePlan, file: &str) -> &'a [String] {
    plan.overlay_file_test_files
        .get(file)
        .or_else(|| plan.file_test_files.get(file))
        .map_or(&[], Vec::as_slice)
}

fn record_extra_baseline_dry(
    extra: &mut ExtraBaseline,
    missing: Vec<String>,
    dry: DryRunResult,
    can_adopt: bool,
) {
    let excluded: FxHashSet<&str> = dry
        .unhandled_errors
        .iter()
        .filter_map(|error| error.file.as_deref())
        .collect();
    if dry
        .unhandled_errors
        .iter()
        .any(|error| error.file.is_none())
    {
        extra.failed_files = missing.into_iter().collect();
        return;
    }
    for test in &dry.tests {
        if test.status == TestStatus::Pass && !excluded.contains(test.file.as_str()) {
            extra.facts.passing.insert(
                test.test_id.clone(),
                (test.file.clone(), test.duration_ms.unwrap_or(0.0)),
            );
            if can_adopt && let Some(index) = &test.index {
                extra.index.insert(
                    test.test_id.clone(),
                    AdoptedTest {
                        test_id: test.test_id.clone(),
                        index: index.clone(),
                    },
                );
            }
        }
    }
    extra.facts.file_order = passing_order(&dry.tests);
    extra.facts.duplicates = dry.duplicate_test_ids.into_iter().collect();
    extra.facts.file_setup = dry.file_setup_ms;
    extra.ran_files = missing.into_iter().collect();
}

/// Collects baseline test results for overlay static test files that the
/// switch dry run did not execute (overlay-only files or files skipped by warm
/// reach selection). Never mutates switch `baseline_failures` or `completion`.
fn collect_extra_baseline(
    spawner: &dyn CompanionSpawner,
    plan: &SchedulePlan,
    config: &ScheduleConfig,
    ready: &Ready,
    dry_files: &[String],
    can_adopt: bool,
) -> Result<ExtraBaseline, ScheduleError> {
    let dry_set: FxHashSet<&str> = dry_files.iter().map(String::as_str).collect();
    let runner_files: FxHashSet<&str> = ready.test_files.iter().map(String::as_str).collect();
    let missing: Vec<String> = plan
        .overlays
        .iter()
        .flat_map(|overlay| static_test_files_for(plan, &overlay.file))
        .filter(|file| !dry_set.contains(file.as_str()) && runner_files.contains(file.as_str()))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if missing.is_empty() {
        return Ok(ExtraBaseline::empty());
    }
    let mut extra = ExtraBaseline::empty();
    match unedited_dry_run(spawner, config, &missing)? {
        UneditedDryRun::Done(dry) => {
            record_extra_baseline_dry(&mut extra, missing, *dry, can_adopt);
        }
        UneditedDryRun::Stopped => extra.pending_files = missing.into_iter().collect(),
        UneditedDryRun::Failed => extra.failed_files = missing.into_iter().collect(),
    }
    Ok(extra)
}

/// The dry run of some test files with no edit.
enum UneditedDryRun {
    Done(Box<DryRunResult>),
    /// A signal or the time budget ended it.
    Stopped,
    Failed,
}

/// Dry-runs `files` with no edit in a new companion.
fn unedited_dry_run(
    spawner: &dyn CompanionSpawner,
    config: &ScheduleConfig,
    files: &[String],
) -> Result<UneditedDryRun, ScheduleError> {
    if fallow_process::stop_requested() || budget_expired(config) {
        return Ok(UneditedDryRun::Stopped);
    }
    let mut link = match spawner.spawn() {
        Ok(link) => link,
        Err(SpawnFailure::Integrity(message)) => return Err(ScheduleError::Integrity(message)),
        Err(SpawnFailure::Fault(_)) => return Ok(UneditedDryRun::Failed),
    };
    let init_deadline = Instant::now().checked_add(remaining_cap(config, config.runner_timeout));
    let init_resp = link.request_until(
        &Request::Init(config.init.clone()),
        config.runner_timeout,
        init_deadline,
    );
    let ready = match init_resp {
        Ok(Response::Ready(ready)) => ready,
        Err(fault) if interrupted_or_expired(config, &fault) => {
            link.shutdown();
            return Ok(UneditedDryRun::Stopped);
        }
        _ => {
            link.shutdown();
            return Ok(UneditedDryRun::Failed);
        }
    };
    if !config.runner.contains(&ready.runner_version) {
        link.shutdown();
        return Err(version_error(&config.runner, &ready.runner_version));
    }
    let dry_deadline = Instant::now().checked_add(remaining_cap(config, config.runner_timeout));
    let dry_resp = link.request_until(
        &Request::DryRun {
            test_files: files.to_vec(),
        },
        config.runner_timeout,
        dry_deadline,
    );
    link.shutdown();
    Ok(match dry_resp {
        Ok(Response::DryRun(dry)) => UneditedDryRun::Done(Box::new(dry)),
        Err(fault) if interrupted_or_expired(config, &fault) => UneditedDryRun::Stopped,
        _ => UneditedDryRun::Failed,
    })
}

/// Handles an overlay whose extra baseline stopped on a signal/budget or
/// failed with a companion error. Returns true when handled.
fn handle_extra_baseline_status(
    overlay: &ScheduledOverlay,
    static_files: &[String],
    extra: &ExtraBaseline,
    outcome: &mut ScheduleOutcome,
) -> bool {
    if static_files
        .iter()
        .any(|file| extra.pending_files.contains(file))
    {
        outcome.overlay_results.insert(
            overlay.key.clone(),
            OverlayOutcome::pending(&overlay.patch_sha256, Vec::new()),
        );
        return true;
    }
    if static_files
        .iter()
        .any(|file| extra.failed_files.contains(file))
    {
        outcome.overlay_results.insert(
            overlay.key.clone(),
            OverlayOutcome {
                verdict: MutantVerdict::without_killer(MutantStatus::RuntimeError),
                covering_tests: Vec::new(),
                cached: false,
                resumed: false,
                retried: false,
                patch_sha256: overlay.patch_sha256.clone(),
                cache_key: None,
            },
        );
        outcome.findings.push(overlay_finding(
            &overlay.mutant_id,
            "overlay baseline dry run failed",
        ));
        return true;
    }
    false
}

/// Collects adopted test index entries by test id when the runner supports
/// both `adopt` and `bail`.
fn overlay_test_index<'a>(
    runner: PhaseRunner<'a>,
    extra: &'a ExtraBaseline,
) -> FxHashMap<&'a str, &'a AdoptedTest> {
    let mut index_by_id = FxHashMap::default();
    if !(runner.caps.adopt && runner.caps.bail) {
        return index_by_id;
    }
    if let Some(index) = runner.index {
        for entry in index.all_entries() {
            index_by_id.insert(entry.test_id.as_str(), entry);
        }
    }
    for (test_id, entry) in &extra.index {
        index_by_id.entry(test_id.as_str()).or_insert(entry);
    }
    index_by_id
}

/// Builds an adopted test plan for `covering_tests` when every covering test
/// has an index entry. Orders test files fastest-file-first (baseline setup
/// plus covering test durations, tie-broken by file path), and tests within
/// each file fastest-first, so Vitest executes the fastest covering test file
/// first and stops at the first failure under `bail: true`.
fn build_adopted_plan(
    covering_tests: &[String],
    index_by_id: &FxHashMap<&str, &AdoptedTest>,
    facts: &DryRunFacts,
    extra: &ExtraBaseline,
) -> Option<AdoptedOverlayPlan> {
    if index_by_id.is_empty() {
        return None;
    }
    let mut by_file: BTreeMap<&str, Vec<(f64, &str)>> = BTreeMap::new();
    let mut adopt_tests = Vec::with_capacity(covering_tests.len());
    for test_id in covering_tests {
        let entry = *index_by_id.get(test_id.as_str())?;
        let (file, ms) = facts
            .passing
            .get(test_id)
            .or_else(|| extra.facts.passing.get(test_id))
            .map_or(("", f64::INFINITY), |(file, duration)| {
                let finite = if duration.is_finite() {
                    *duration
                } else {
                    f64::INFINITY
                };
                (file.as_str(), finite)
            });
        by_file
            .entry(file)
            .or_default()
            .push((ms, test_id.as_str()));
        adopt_tests.push(entry.clone());
    }
    let mut file_groups: Vec<_> = by_file
        .into_iter()
        .map(|(file, mut tests)| {
            tests.sort_by(|(lm, lid), (rm, rid)| lm.total_cmp(rm).then_with(|| lid.cmp(rid)));
            let setup = facts
                .file_setup
                .get(file)
                .or_else(|| extra.facts.file_setup.get(file))
                .copied()
                .unwrap_or(0.0);
            let test_sum: f64 = tests.iter().map(|(ms, _)| *ms).sum();
            let total = setup + test_sum;
            let rank = if total.is_finite() {
                total
            } else {
                f64::INFINITY
            };
            (rank, file, tests)
        })
        .collect();
    file_groups.sort_by(|(la, lf, _), (ra, rf, _)| la.total_cmp(ra).then_with(|| lf.cmp(rf)));
    let ordered_test_ids = file_groups
        .into_iter()
        .flat_map(|(_, _, tests)| tests.into_iter().map(|(_, id)| id.to_owned()))
        .collect();
    Some(AdoptedOverlayPlan {
        adopt_tests,
        ordered_test_ids,
    })
}

/// Resolves covering tests, stored cache/journal hits, and `--mutant-time-cap`
/// before spawning overlay workers.
fn prepare_jobs<'a>(
    runner: PhaseRunner<'_>,
    plan: &'a SchedulePlan,
    ready: &Ready,
    dry_files: &[String],
    (facts, extra): (&DryRunFacts, &ExtraBaseline),
    outcome: &mut ScheduleOutcome,
) -> Vec<OverlayJob<'a>> {
    let config = runner.config;
    let dry_set: FxHashSet<&str> = dry_files.iter().map(String::as_str).collect();
    let unloaded: FxHashSet<String> = outcome.unloaded_paths.iter().cloned().collect();
    let first_setup_ms = u64::try_from(outcome.timings.setup.as_millis()).unwrap_or(u64::MAX);
    let index_by_id = overlay_test_index(runner, extra);
    let mut jobs = Vec::new();
    for overlay in &plan.overlays {
        let static_files = static_test_files_for(plan, &overlay.file);
        if handle_extra_baseline_status(overlay, static_files, extra, outcome) {
            continue;
        }
        let all_switch_ran =
            !static_files.is_empty() && static_files.iter().all(|f| dry_set.contains(f.as_str()));
        if all_switch_ran && unloaded.contains(&overlay.file) {
            outcome.overlay_results.insert(
                overlay.key.clone(),
                OverlayOutcome::no_coverage(&overlay.patch_sha256),
            );
            continue;
        }
        let (covering_tests, test_files) = overlay_covering(static_files, facts, extra, &dry_set);
        if covering_tests.is_empty() {
            outcome.overlay_results.insert(
                overlay.key.clone(),
                OverlayOutcome::no_coverage(&overlay.patch_sha256),
            );
            continue;
        }
        let cache_key = if overlay.cacheable {
            overlay_cache_key(
                config,
                ready,
                &overlay.file,
                &overlay.patch_sha256,
                &covering_tests,
                &test_files,
            )
        } else {
            None
        };
        if let Some(stored) = stored_overlay(
            config,
            (facts, extra),
            &overlay.patch_sha256,
            cache_key.as_deref(),
            &covering_tests,
        ) {
            outcome.overlay_results.insert(overlay.key.clone(), stored);
            continue;
        }
        let (tests_ms, setup_ms) = overlay_durations(&covering_tests, facts, extra);
        let estimate_ms = window::scaled_ms(tests_ms + setup_ms);
        if config
            .mutant_time_cap
            .is_some_and(|cap| Duration::from_millis(estimate_ms) > cap)
        {
            outcome.overlay_results.insert(
                overlay.key.clone(),
                OverlayOutcome::pending(&overlay.patch_sha256, covering_tests),
            );
            continue;
        }
        let timeout_ms = window::timeout_ms(tests_ms);
        let watchdog_ms = estimate_ms
            .saturating_add(window::TIMEOUT_BASE_MS)
            .saturating_add(WATCHDOG_GRACE_MS)
            .saturating_add(first_setup_ms.saturating_mul(2));
        let adopted = build_adopted_plan(&covering_tests, &index_by_id, facts, extra);
        jobs.push(OverlayJob {
            overlay,
            covering_tests,
            test_files,
            adopted,
            cache_key,
            estimate_ms,
            timeout_ms,
            watchdog_ms,
        });
    }
    jobs
}

/// Passing tests of the static test files reaching an overlay file, from the
/// switch dry run and any overlay-only baseline, sorted by test id.
fn overlay_covering(
    static_files: &[String],
    facts: &DryRunFacts,
    extra: &ExtraBaseline,
    dry_set: &FxHashSet<&str>,
) -> (Vec<String>, Vec<String>) {
    let switch_files: FxHashSet<&str> = static_files
        .iter()
        .map(String::as_str)
        .filter(|file| dry_set.contains(file))
        .collect();
    let extra_files: FxHashSet<&str> = static_files
        .iter()
        .map(String::as_str)
        .filter(|file| extra.ran_files.contains(*file))
        .collect();
    if switch_files.is_empty() && extra_files.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut covering_tests = BTreeSet::new();
    let mut test_files = BTreeSet::new();
    for (test_id, (test_file, _)) in &facts.passing {
        if switch_files.contains(test_file.as_str()) {
            covering_tests.insert(test_id.clone());
            test_files.insert(test_file.clone());
        }
    }
    for (test_id, (test_file, _)) in &extra.facts.passing {
        if extra_files.contains(test_file.as_str()) {
            covering_tests.insert(test_id.clone());
            test_files.insert(test_file.clone());
        }
    }
    (
        covering_tests.into_iter().collect(),
        test_files.into_iter().collect(),
    )
}

fn overlay_durations(
    covering_tests: &[String],
    facts: &DryRunFacts,
    extra: &ExtraBaseline,
) -> (f64, f64) {
    let mut tests_ms = 0.0_f64;
    let mut files = BTreeSet::new();
    for test in covering_tests {
        if let Some((file, duration)) = facts
            .passing
            .get(test)
            .or_else(|| extra.facts.passing.get(test))
        {
            tests_ms += *duration;
            files.insert(file.as_str());
        }
    }
    let setup_ms: f64 = files
        .into_iter()
        .filter_map(|file| {
            facts
                .file_setup
                .get(file)
                .or_else(|| extra.facts.file_setup.get(file))
        })
        .sum();
    (tests_ms, setup_ms)
}

fn overlay_cache_key(
    config: &ScheduleConfig,
    ready: &Ready,
    file: &str,
    patch_sha256: &str,
    covering_tests: &[String],
    test_files: &[String],
) -> Option<String> {
    match (config.cache.as_deref(), config.journal.as_deref()) {
        (Some(cache), _) => {
            Some(cache.overlay_key(ready, file, patch_sha256, covering_tests, test_files))
        }
        (None, Some(journal)) => {
            Some(journal.overlay_key(ready, file, patch_sha256, covering_tests, test_files))
        }
        (None, None) => None,
    }
}

fn stored_overlay(
    config: &ScheduleConfig,
    (facts, extra): (&DryRunFacts, &ExtraBaseline),
    patch_sha256: &str,
    cache_key: Option<&str>,
    covering_tests: &[String],
) -> Option<OverlayOutcome> {
    let key = cache_key?;
    let entry_id = overlay_entry_id(patch_sha256);
    let (hit, source) = config
        .journal
        .as_deref()
        .and_then(|journal| journal.resumed(&entry_id, key))
        .map(|hit| (hit, StoredSource::Journal))
        .or_else(|| {
            config
                .cache
                .as_deref()
                .and_then(|cache| cache.get(&entry_id, key))
                .map(|hit| (hit, StoredSource::Cache))
        })?;
    let valid_status = hit.status() == MutantStatus::Killed
        || (hit.status() == MutantStatus::Survived && hit.retried);
    let valid_killer = hit.killed_by().is_none_or(|test| {
        facts.passing.contains_key(test) || extra.facts.passing.contains_key(test)
    });
    if !valid_status || !valid_killer {
        return None;
    }
    Some(OverlayOutcome {
        verdict: MutantVerdict::Settled(hit.verdict),
        covering_tests: covering_tests.to_vec(),
        cached: matches!(source, StoredSource::Cache),
        resumed: matches!(source, StoredSource::Journal),
        retried: hit.retried,
        patch_sha256: patch_sha256.to_owned(),
        cache_key: Some(key.to_owned()),
    })
}

fn budget_expired(config: &ScheduleConfig) -> bool {
    config
        .deadline
        .is_some_and(|deadline| config.clock.now() >= deadline)
}

fn fits_deadline(config: &ScheduleConfig, estimate_ms: u64) -> bool {
    let Some(deadline) = config.deadline else {
        return true;
    };
    let now = config.clock.now();
    if now >= deadline {
        return false;
    }
    now.checked_add(Duration::from_millis(estimate_ms))
        .is_some_and(|end| end <= deadline)
}

/// Hard wall-time cap for a request: the lesser of `attempt_cap` and the
/// remaining global time budget.
fn remaining_cap(config: &ScheduleConfig, attempt_cap: Duration) -> Duration {
    let budget = config
        .deadline
        .map(|deadline| deadline.saturating_duration_since(config.clock.now()));
    budget.map_or(attempt_cap, |rem| attempt_cap.min(rem))
}

fn interrupted_or_expired(config: &ScheduleConfig, fault: &LinkFault) -> bool {
    fallow_process::stop_requested()
        || (matches!(fault, LinkFault::Timeout) && budget_expired(config))
}

struct OverlayPhase<'a> {
    workers: usize,
    memo: &'a ControlMemo,
    facts: &'a DryRunFacts,
    extra: &'a ExtraBaseline,
    jobs: Mutex<VecDeque<OverlayJob<'a>>>,
    results: Mutex<Vec<(String, OverlayOutcome, Option<ScheduleFinding>)>>,
    fatal: Mutex<Option<ScheduleError>>,
    stop: AtomicBool,
    spawner: &'a dyn CompanionSpawner,
    config: &'a ScheduleConfig,
}

impl<'a> OverlayPhase<'a> {
    fn work(&self) {
        while let Some(job) = self.next_job() {
            if self.stop.load(Ordering::SeqCst)
                || fallow_process::stop_requested()
                || !fits_deadline(self.config, job.estimate_ms)
            {
                self.push(
                    job.overlay.key.clone(),
                    OverlayOutcome::pending(&job.overlay.patch_sha256, job.covering_tests),
                    None,
                );
                continue;
            }
            match self.execute_job(job) {
                Ok((key, outcome, finding)) => self.push(key, outcome, finding),
                Err(error) => {
                    self.fail(error);
                    break;
                }
            }
        }
    }

    fn next_job(&self) -> Option<OverlayJob<'a>> {
        self.jobs.lock().ok()?.pop_front()
    }

    fn push(&self, key: String, outcome: OverlayOutcome, finding: Option<ScheduleFinding>) {
        if let Ok(mut results) = self.results.lock() {
            results.push((key, outcome, finding));
        }
    }

    fn fail(&self, error: ScheduleError) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut fatal) = self.fatal.lock() {
            fatal.get_or_insert(error);
        }
    }

    fn execute_job(
        &self,
        job: OverlayJob<'a>,
    ) -> Result<(String, OverlayOutcome, Option<ScheduleFinding>), ScheduleError> {
        let watchdog = Duration::from_millis(job.watchdog_ms);
        let first = run_attempt(self.spawner, self.config, &job, watchdog, job.timeout_ms)?;
        match first {
            AttemptOutcome::Killed {
                killed_by,
                by_error,
            } => {
                let verdict = self.note_kill(&job, killed_by, &by_error)?;
                self.journal_final(&job, &verdict, false);
                Ok((
                    job.overlay.key.clone(),
                    OverlayOutcome {
                        verdict,
                        covering_tests: job.covering_tests,
                        cached: false,
                        resumed: false,
                        retried: false,
                        patch_sha256: job.overlay.patch_sha256.clone(),
                        cache_key: job.cache_key,
                    },
                    None,
                ))
            }
            AttemptOutcome::Survived => self.retry_survivor(job, watchdog),
            AttemptOutcome::Timeout => {
                let doubled_timeout = job.timeout_ms.saturating_mul(2);
                self.retry_timeout(job, watchdog.saturating_mul(2), doubled_timeout)
            }
            AttemptOutcome::Interrupted | AttemptOutcome::BudgetExpired => Ok((
                job.overlay.key.clone(),
                OverlayOutcome::pending(&job.overlay.patch_sha256, job.covering_tests),
                None,
            )),
            AttemptOutcome::RuntimeError(finding) => Ok((
                job.overlay.key.clone(),
                OverlayOutcome {
                    verdict: MutantVerdict::without_killer(MutantStatus::RuntimeError),
                    covering_tests: job.covering_tests,
                    cached: false,
                    resumed: false,
                    retried: false,
                    patch_sha256: job.overlay.patch_sha256.clone(),
                    cache_key: None,
                },
                Some(finding),
            )),
        }
    }

    /// The baseline test file of `test`.
    fn file_of(&self, test: &str) -> Option<&String> {
        self.facts
            .passing
            .get(test)
            .or_else(|| self.extra.facts.passing.get(test))
            .map(|(file, _)| file)
    }

    /// The verdict of a kill by `killed_by`. When its test threw an error, the
    /// kill needs a proof, and a check that is due dry-runs the test file with
    /// no edit. See [`super::error_proof`].
    fn note_kill(
        &self,
        job: &OverlayJob<'_>,
        killed_by: Option<String>,
        by_error: &KillErrors,
    ) -> Result<MutantVerdict, ScheduleError> {
        let mut others = Vec::new();
        let errors: Vec<(Killer, String)> = match by_error {
            KillErrors::None => {
                others.push(killed_by.clone().map_or(Killer::Run, Killer::Test));
                Vec::new()
            }
            KillErrors::Tests(tests) => tests
                .iter()
                .filter_map(|test| Some((Killer::Test(test.clone()), self.file_of(test)?.clone())))
                .collect(),
            KillErrors::OneOf(file) => vec![(Killer::OneOf(file.clone()), file.clone())],
            KillErrors::File(file) => file
                .as_ref()
                .filter(|file| job.test_files.contains(file))
                .map_or_else(|| job.test_files.iter().collect(), |file| vec![file])
                .into_iter()
                .map(|file| (Killer::File(file.clone()), file.clone()))
                .collect(),
        };
        let files: BTreeSet<String> = errors.iter().map(|(_, file)| file.clone()).collect();
        let kills = &self.memo.overlay_kills;
        let now = self.config.clock.now();
        let record = kills.note(
            AttemptKills { errors, others },
            (now, false),
            // The control run is a dry run of the whole file.
            |killer, file| {
                let facts = [self.facts, &self.extra.facts];
                facts
                    .map(|facts| facts.check_ms(killer, file, false))
                    .into_iter()
                    .sum()
            },
        );
        for file in files {
            if let Some(check) = kills.due(&file, now, self.workers) {
                self.check_kills(&[check])?;
            }
        }
        journal_settled(self.config, self.memo, kills);
        let killers = Killers {
            killed_by,
            ..Killers::default()
        };
        Ok(MutantVerdict::observed(
            MutantStatus::Killed,
            killers,
            KillState::Observed(record),
        ))
    }

    /// Checks each kill by an error that is still open after the last edit.
    fn check_open_kills(&self) -> Result<(), ScheduleError> {
        loop {
            let now = self.config.clock.now();
            let checks: Vec<FileCheck> =
                std::iter::from_fn(|| self.memo.overlay_kills.next_open(now, |_| true)).collect();
            if checks.is_empty() {
                return Ok(());
            }
            self.check_kills(&checks)?;
        }
    }

    /// Dry-runs the test files of `checks` with no edit. A killer that passes
    /// there proves its kills.
    fn check_kills(&self, checks: &[FileCheck]) -> Result<(), ScheduleError> {
        let files: Vec<String> = checks.iter().map(|check| check.file.clone()).collect();
        let dry = match unedited_dry_run(self.spawner, self.config, &files)? {
            UneditedDryRun::Done(dry) if !has_runner_fault(&dry.unhandled_errors) => Some(dry),
            _ => None,
        };
        if let Some(dry) = &dry {
            for facts in [self.facts, &self.extra.facts] {
                self.memo.note_contradictions(
                    (facts, self.config.clock.as_ref()),
                    CONTROL_RUN_FAILURE,
                    dry.tests
                        .iter()
                        .map(|test| (test.test_id.as_str(), test.status, test.message.as_deref())),
                );
            }
        }
        let now = (self.config.clock.now(), counts(self.config));
        for check in checks {
            self.memo.overlay_kills.end(check, now, |killer| {
                dry.as_ref()
                    .map_or(Proof::Open, |dry| unedited_proof(dry, &check.file, killer))
            });
        }
        Ok(())
    }

    fn retry_survivor(
        &self,
        job: OverlayJob<'a>,
        watchdog: Duration,
    ) -> Result<(String, OverlayOutcome, Option<ScheduleFinding>), ScheduleError> {
        if fallow_process::stop_requested() || !fits_deadline(self.config, job.estimate_ms) {
            return Ok((
                job.overlay.key.clone(),
                OverlayOutcome::pending(&job.overlay.patch_sha256, job.covering_tests),
                None,
            ));
        }
        let second = run_attempt(self.spawner, self.config, &job, watchdog, job.timeout_ms)?;
        let unkilled = MutantVerdict::without_killer;
        let (verdict, retried, finding, cache_key) = match second {
            AttemptOutcome::Survived => {
                let survived = unkilled(MutantStatus::Survived);
                self.journal_final(&job, &survived, true);
                (survived, true, None, job.cache_key)
            }
            // The kill shows that the runs disagree only when its test passes
            // with no edit.
            AttemptOutcome::Killed {
                killed_by,
                by_error,
            } => {
                let verdict = self.note_kill(&job, killed_by, &by_error)?.after_pass();
                (verdict, true, None, None)
            }
            AttemptOutcome::Timeout => (unkilled(MutantStatus::Flaky), true, None, None),
            AttemptOutcome::Interrupted | AttemptOutcome::BudgetExpired => {
                (unkilled(MutantStatus::Pending), false, None, None)
            }
            AttemptOutcome::RuntimeError(finding) => (
                unkilled(MutantStatus::RuntimeError),
                true,
                Some(finding),
                None,
            ),
        };
        Ok((
            job.overlay.key.clone(),
            OverlayOutcome {
                verdict,
                covering_tests: job.covering_tests,
                cached: false,
                resumed: false,
                retried,
                patch_sha256: job.overlay.patch_sha256.clone(),
                cache_key,
            },
            finding,
        ))
    }

    fn retry_timeout(
        &self,
        job: OverlayJob<'a>,
        doubled: Duration,
        doubled_timeout_ms: u64,
    ) -> Result<(String, OverlayOutcome, Option<ScheduleFinding>), ScheduleError> {
        if fallow_process::stop_requested() || !fits_deadline(self.config, job.estimate_ms) {
            return Ok((
                job.overlay.key.clone(),
                OverlayOutcome::pending(&job.overlay.patch_sha256, job.covering_tests),
                None,
            ));
        }
        let second = run_attempt(self.spawner, self.config, &job, doubled, doubled_timeout_ms)?;
        let unkilled = MutantVerdict::without_killer;
        let (verdict, retried, finding, cache_key) = match second {
            AttemptOutcome::Timeout => (unkilled(MutantStatus::Timeout), true, None, None),
            AttemptOutcome::Killed {
                killed_by,
                by_error,
            } => {
                let verdict = self.note_kill(&job, killed_by, &by_error)?;
                self.journal_final(&job, &verdict, true);
                (verdict, true, None, job.cache_key)
            }
            AttemptOutcome::Survived => (unkilled(MutantStatus::Flaky), true, None, None),
            AttemptOutcome::Interrupted | AttemptOutcome::BudgetExpired => {
                (unkilled(MutantStatus::Pending), false, None, None)
            }
            AttemptOutcome::RuntimeError(finding) => (
                unkilled(MutantStatus::RuntimeError),
                true,
                Some(finding),
                None,
            ),
        };
        Ok((
            job.overlay.key.clone(),
            OverlayOutcome {
                verdict,
                covering_tests: job.covering_tests,
                cached: false,
                resumed: false,
                retried,
                patch_sha256: job.overlay.patch_sha256.clone(),
                cache_key,
            },
            finding,
        ))
    }

    fn journal_final(&self, job: &OverlayJob<'_>, verdict: &MutantVerdict, retried: bool) {
        if let (Some(journal), Some(key)) = (&self.config.journal, &job.cache_key) {
            let run = FinalRun {
                duration_ms: None,
                retried,
            };
            let entry_id = overlay_entry_id(&job.overlay.patch_sha256);
            self.memo.overlay_kills.journal(
                journal.as_ref(),
                (&entry_id, key),
                verdict.clone(),
                run,
            );
        }
    }
}

/// Sanitized finding for an overlay fault. Never copies raw companion stderr or
/// remote error text into the persisted report, so authored source excerpts
/// cannot escape the run directory.
fn overlay_finding(mutant_id: &str, message: &'static str) -> ScheduleFinding {
    ScheduleFinding {
        code: "overlay-runtime-error",
        message: message.to_owned(),
        mutant_id: Some(mutant_id.to_owned()),
        stderr_tail: None,
    }
}

fn sanitized_fault_message(stage: &str, fault: &LinkFault) -> &'static str {
    match (stage, fault) {
        ("init", LinkFault::Timeout) => "overlay companion init timed out",
        ("init", LinkFault::Exited { .. }) => "overlay companion exited during init",
        ("init", LinkFault::Protocol(_)) => "overlay companion init protocol error",
        ("init", LinkFault::Remote(_)) => "overlay companion init returned an error",
        ("init", LinkFault::Io(_)) => "overlay companion init IO error",
        ("adopt", LinkFault::Timeout) => "overlay companion adopt timed out",
        ("adopt", LinkFault::Exited { .. }) => "overlay companion exited during adopt",
        ("adopt", LinkFault::Protocol(_)) => "overlay companion adopt protocol error",
        ("adopt", LinkFault::Remote(_)) => "overlay companion adopt returned an error",
        ("adopt", LinkFault::Io(_)) => "overlay companion adopt IO error",
        (_, LinkFault::Timeout) => "overlay companion timed out",
        (_, LinkFault::Exited { .. }) => "overlay companion exited before answering",
        (_, LinkFault::Protocol(_)) => "overlay companion protocol error",
        (_, LinkFault::Remote(_)) => "overlay companion returned an error",
        (_, LinkFault::Io(_)) => "overlay companion IO error",
    }
}

fn build_overlay_init(
    config: &ScheduleConfig,
    file: &str,
    overlay_rel: &str,
) -> super::super::protocol::InitRequest {
    let mut init = config.init.clone();
    init.path_map
        .insert(file.to_owned(), overlay_rel.to_owned());
    init.options.probe_only_files.retain(|path| path != file);
    init
}

fn fault_outcome(
    config: &ScheduleConfig,
    mutant_id: &str,
    stage: &str,
    fault: &LinkFault,
) -> AttemptOutcome {
    if fallow_process::stop_requested() {
        return AttemptOutcome::Interrupted;
    }
    if matches!(fault, LinkFault::Timeout) {
        if budget_expired(config) {
            return AttemptOutcome::BudgetExpired;
        }
        if stage == "dry_run" || stage == "run" {
            return AttemptOutcome::Timeout;
        }
    }
    AttemptOutcome::RuntimeError(overlay_finding(
        mutant_id,
        sanitized_fault_message(stage, fault),
    ))
}

fn execute_dry_run_attempt(
    link: &mut dyn CompanionLink,
    config: &ScheduleConfig,
    job: &OverlayJob<'_>,
    watchdog: Duration,
) -> AttemptOutcome {
    let request = Request::DryRun {
        test_files: job.test_files.clone(),
    };
    let dry_deadline = Instant::now().checked_add(remaining_cap(config, watchdog));
    match link.request_until(&request, watchdog, dry_deadline) {
        Ok(Response::DryRun(dry)) => classify_dry_run(job, &dry),
        Ok(_) => AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay dry_run gave no dry_run_result",
        )),
        Err(fault) => fault_outcome(config, &job.overlay.mutant_id, "dry_run", &fault),
    }
}

/// Runs an overlay attempt using `adopt` + `run` with `bail: true` when the
/// runner adopted the test index. Falls back to `dry_run` if `adopt` returns a
/// remote rejection while the companion stays alive.
fn execute_adopted_attempt(
    link: &mut dyn CompanionLink,
    config: &ScheduleConfig,
    job: &OverlayJob<'_>,
    adopted: &AdoptedOverlayPlan,
    watchdog: Duration,
    timeout_ms: u64,
) -> AttemptOutcome {
    let adopt_req = Request::Adopt(AdoptRequest {
        tests: adopted.adopt_tests.clone(),
    });
    let adopt_deadline = Instant::now().checked_add(remaining_cap(config, config.runner_timeout));
    match link.request_until(&adopt_req, config.runner_timeout, adopt_deadline) {
        Ok(Response::Adopted(_)) => {}
        Err(LinkFault::Remote(_)) => {
            return execute_dry_run_attempt(link, config, job, watchdog);
        }
        Ok(_) => {
            return AttemptOutcome::RuntimeError(overlay_finding(
                &job.overlay.mutant_id,
                "overlay adopt gave no adopted response",
            ));
        }
        Err(fault) => {
            return fault_outcome(config, &job.overlay.mutant_id, "adopt", &fault);
        }
    }
    let run_req = Request::Run(RunRequest {
        mutant_id: None,
        test_ids: adopted.ordered_test_ids.clone(),
        timeout_ms,
        loop_budget_ms: None,
        bail: true,
        worker_mode: None,
        confirm_reused_kills: false,
        shared_pass: SharedPass::Unconfirmed,
    });
    let run_deadline = Instant::now().checked_add(remaining_cap(config, watchdog));
    match link.request_until(&run_req, watchdog, run_deadline) {
        // When an overlay shifts positional task ids (for example `test.each`
        // over an imported array), the adapter flags `runtime_error` with no
        // unhandled runner error. Fall back to `dry_run` on the same companion
        // so tests match by fresh collected names rather than positional ids.
        Ok(Response::Run(run))
            if run.status == RunStatus::RuntimeError && run.unhandled_errors.is_empty() =>
        {
            execute_dry_run_attempt(link, config, job, watchdog)
        }
        Ok(Response::Run(run)) => classify_adopted_run(job, &run),
        Ok(_) => AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay run gave no run_result",
        )),
        Err(fault) => fault_outcome(config, &job.overlay.mutant_id, "run", &fault),
    }
}

/// Writes the overlay file, runs one companion process, shuts it down, and
/// removes the overlay file before returning.
fn run_attempt(
    spawner: &dyn CompanionSpawner,
    config: &ScheduleConfig,
    job: &OverlayJob<'_>,
    watchdog: Duration,
    timeout_ms: u64,
) -> Result<AttemptOutcome, ScheduleError> {
    let Some(patched_code) = job.overlay.render_patched() else {
        return Ok(AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay patch region is outside the source text",
        )));
    };
    let Ok(overlay_file) = OverlayFile::write(
        Path::new(&config.init.run_dir),
        job.overlay.index,
        &job.overlay.file,
        &patched_code,
    ) else {
        return Ok(AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "cannot write the whole-file overlay",
        )));
    };
    drop(patched_code);
    let mut link = match spawner.spawn() {
        Ok(link) => link,
        Err(SpawnFailure::Integrity(message)) => {
            drop(overlay_file);
            return Err(ScheduleError::Integrity(message));
        }
        Err(SpawnFailure::Fault(_)) => {
            drop(overlay_file);
            return Ok(if fallow_process::stop_requested() {
                AttemptOutcome::Interrupted
            } else {
                AttemptOutcome::RuntimeError(overlay_finding(
                    &job.overlay.mutant_id,
                    "overlay companion failed to start",
                ))
            });
        }
    };
    let init = build_overlay_init(config, &job.overlay.file, overlay_file.relative_path());
    let init_deadline = Instant::now().checked_add(remaining_cap(config, config.runner_timeout));
    let ready = match link.request_until(&Request::Init(init), config.runner_timeout, init_deadline)
    {
        Ok(Response::Ready(ready)) => ready,
        Ok(_) => {
            link.shutdown();
            drop(overlay_file);
            return Ok(AttemptOutcome::RuntimeError(overlay_finding(
                &job.overlay.mutant_id,
                "overlay companion init gave no ready",
            )));
        }
        Err(fault) => {
            link.shutdown();
            drop(overlay_file);
            return Ok(fault_outcome(
                config,
                &job.overlay.mutant_id,
                "init",
                &fault,
            ));
        }
    };
    if !config.runner.contains(&ready.runner_version) {
        link.shutdown();
        drop(overlay_file);
        return Err(version_error(&config.runner, &ready.runner_version));
    }
    let outcome = match &job.adopted {
        Some(adopted) => {
            execute_adopted_attempt(link.as_mut(), config, job, adopted, watchdog, timeout_ms)
        }
        None => execute_dry_run_attempt(link.as_mut(), config, job, watchdog),
    };
    link.shutdown();
    drop(overlay_file);
    Ok(outcome)
}

/// What `dry`, a dry run of `file` with no edit, shows about a kill by
/// `killer`. A test id that more than one test has does not name the same test in
/// each run. The kill then has a proof only when each test of the file passes.
fn unedited_proof(dry: &DryRunResult, file: &str, killer: &Killer) -> Proof {
    let fails_to_load = dry
        .unhandled_errors
        .iter()
        .any(|error| error.file.as_deref() == Some(file));
    if fails_to_load {
        return Proof::Failed;
    }
    let mut tests = dry.tests.iter().filter(|test| test.file == file);
    let is_ambiguous = match killer {
        Killer::Test(killer) => dry.duplicate_test_ids.contains(killer),
        Killer::OneOf(_) => true,
        Killer::File(_) | Killer::Run => false,
    };
    let status = match killer {
        _ if is_ambiguous => {
            tests
                .map(|test| test.status)
                .reduce(|all, status| match (all, status) {
                    (TestStatus::Fail, _) | (_, TestStatus::Fail) => TestStatus::Fail,
                    (TestStatus::Pass, TestStatus::Pass) => TestStatus::Pass,
                    _ => TestStatus::Skip,
                })
        }
        Killer::Test(killer) => tests
            .find(|test| test.test_id == *killer)
            .map(|test| test.status),
        Killer::OneOf(_) | Killer::File(_) | Killer::Run => tests.next().map(|_| TestStatus::Pass),
    };
    match status {
        Some(TestStatus::Pass) => Proof::Proven,
        Some(TestStatus::Fail) => Proof::Failed,
        _ => Proof::Open,
    }
}

/// True when any `unhandled_errors` entry indicates a runner/worker fault
/// rather than a file-attributed module-load failure.
fn has_runner_fault(errors: &[super::super::protocol::UnhandledError]) -> bool {
    errors.iter().any(|error| {
        super::classification::host_error(error)
            || error.file.is_none()
            || is_runner_signal_error(&error.message)
    })
}

fn run_has_host_failure(run: &RunResult) -> bool {
    run.status == RunStatus::HostFailure || has_runner_fault(&run.unhandled_errors)
}

/// The results of the covering tests in one run of an edit.
struct Tests<'t> {
    passed: FxHashSet<&'t str>,
    /// The failed tests with an error that is no assertion failure.
    errors: BTreeSet<&'t str>,
    /// The test with the smallest id that failed in another way. A timeout is no
    /// failure.
    other: Option<&'t str>,
    timed_out: bool,
}

impl<'t> Tests<'t> {
    /// Reads the id, the status and the failure kind of each test of `tests`
    /// that `expected` holds.
    fn of(
        expected: &FxHashSet<&str>,
        tests: impl Iterator<Item = (&'t str, TestStatus, Option<&'t str>)>,
    ) -> Self {
        let mut read = Self {
            passed: FxHashSet::default(),
            errors: BTreeSet::new(),
            other: None,
            timed_out: false,
        };
        for (test, status, kind) in tests.filter(|(test, ..)| expected.contains(test)) {
            match (status, kind) {
                (TestStatus::Fail, Some("timeout")) => read.timed_out = true,
                (TestStatus::Fail, Some("error")) => {
                    read.errors.insert(test);
                }
                (TestStatus::Fail, _) => {
                    read.other = Some(read.other.map_or(test, |other| other.min(test)));
                }
                (TestStatus::Pass, _) => {
                    read.passed.insert(test);
                }
                (TestStatus::Skip | TestStatus::Todo, _) => {}
            }
        }
        read
    }

    /// The kill of these results, when a test failed. A failed assertion needs
    /// no proof, so its test comes before each test that threw an error.
    /// `duplicate_file` gives the file of a test with an id that more than one
    /// test of the run has.
    fn kill(&self, duplicate_file: impl Fn(&str) -> Option<String>) -> Option<AttemptOutcome> {
        let (killed_by, by_error) = if let Some(other) = self.other {
            (Some(other), KillErrors::None)
        } else {
            let named: Vec<String> = self
                .errors
                .iter()
                .filter(|test| duplicate_file(test).is_none())
                .map(|&test| test.to_owned())
                .collect();
            let first = *self.errors.first()?;
            let killer = self
                .errors
                .iter()
                .copied()
                .find(|test| duplicate_file(test).is_none());
            match (killer, duplicate_file(first)) {
                (None, Some(file)) => (None, KillErrors::OneOf(file)),
                (killer, _) => (killer, KillErrors::Tests(named)),
            }
        };
        Some(AttemptOutcome::Killed {
            killed_by: killed_by.map(str::to_owned),
            by_error,
        })
    }
}

/// Classifies an adopted `run` result (with `mutant_id: None`, `bail: true`)
/// against the expected covering tests. Runner faults take precedence over
/// test failures so an unattributed worker crash never becomes a cached kill.
fn classify_adopted_run(job: &OverlayJob<'_>, run: &RunResult) -> AttemptOutcome {
    if run_has_host_failure(run) {
        return AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay test worker failed outside a test",
        ));
    }
    if run.status == RunStatus::RuntimeError {
        return AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay test run reported a runtime error",
        ));
    }
    let expected: FxHashSet<&str> = job.covering_tests.iter().map(String::as_str).collect();
    let tests = Tests::of(
        &expected,
        run.tests.iter().map(|test| {
            (
                test.test_id.as_str(),
                test.status,
                test.failure_kind.as_deref(),
            )
        }),
    );
    if let Some(kill) = tests.kill(|_| None) {
        return kill;
    }
    if let Some(error) = run.unhandled_errors.first() {
        return AttemptOutcome::Killed {
            killed_by: None,
            by_error: KillErrors::File(error.file.clone()),
        };
    }
    if tests.timed_out || run.status == RunStatus::Timeout {
        return AttemptOutcome::Timeout;
    }
    if run.status == RunStatus::Killed {
        return match run.killed_by.as_deref() {
            Some(killer) if expected.contains(killer) => AttemptOutcome::Killed {
                killed_by: Some(killer.to_owned()),
                by_error: KillErrors::None,
            },
            _ => AttemptOutcome::RuntimeError(overlay_finding(
                &job.overlay.mutant_id,
                "overlay test run reported a kill without a covering test",
            )),
        };
    }
    if run.status == RunStatus::Survived
        && job
            .covering_tests
            .iter()
            .all(|test| tests.passed.contains(test.as_str()))
    {
        AttemptOutcome::Survived
    } else {
        AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "the overlay run did not pass every covering test",
        ))
    }
}

/// True when an `unhandled_errors` entry reports a test-file worker killed by
/// an OS signal rather than a module-load or test exception.
fn is_runner_signal_error(message: &str) -> bool {
    message.starts_with("node:test ended on signal ")
}

/// Compares the overlay `dry_run` result against the passing baseline tests.
fn classify_dry_run(job: &OverlayJob<'_>, dry: &DryRunResult) -> AttemptOutcome {
    if has_runner_fault(&dry.unhandled_errors) {
        return AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "overlay test worker failed outside a test",
        ));
    }
    let expected: FxHashSet<&str> = job.covering_tests.iter().map(String::as_str).collect();
    let tests = Tests::of(
        &expected,
        dry.tests.iter().map(|test| {
            (
                test.test_id.as_str(),
                test.status,
                test.failure_kind.as_deref(),
            )
        }),
    );
    let duplicate_file = |id: &str| {
        let is_duplicate = dry.duplicate_test_ids.iter().any(|known| known == id);
        let mut tests = dry.tests.iter().filter(|_| is_duplicate);
        tests
            .find(|test| test.test_id == id)
            .map(|test| test.file.clone())
    };
    if let Some(kill) = tests.kill(duplicate_file) {
        return kill;
    }
    if let Some(error) = dry.unhandled_errors.first() {
        return AttemptOutcome::Killed {
            killed_by: None,
            by_error: KillErrors::File(error.file.clone()),
        };
    }
    if tests.timed_out {
        return AttemptOutcome::Timeout;
    }
    if job
        .covering_tests
        .iter()
        .all(|test| tests.passed.contains(test.as_str()))
    {
        AttemptOutcome::Survived
    } else {
        AttemptOutcome::RuntimeError(overlay_finding(
            &job.overlay.mutant_id,
            "the overlay run did not pass every covering test",
        ))
    }
}
