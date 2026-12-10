//! Building and prioritizing mutant execution jobs from dry-run facts.

use std::collections::BTreeSet;

use fallow_output::MutantStatus;

use super::super::RetryScope;
use super::dry_facts::{DryRunFacts, covering_tests};
use super::issues::static_map_miss_issue;
use super::retry_set::{
    confirmation_tests, fastest_first, narrow_key, retry_extra_ms, whole_files,
};
use super::split;
use super::stored::{job_key, record_stored};
use super::targets::job_targets;
use super::window::{loop_budget_ms, scaled_ms, timeout_ms};
use super::{Job, JobContext, MutantOutcome, ScheduleOutcome, SchedulePlan, ScheduledMutant};

/// Records a mutant that gets no job and returns true for it: a mutant with
/// no covering test is `no_coverage`. Target mode runs only the mutants that
/// a target test covers, so each other mutant is `pruned`. Neither uses a
/// place inside the limit.
fn record_unrun(
    context: &JobContext<'_>,
    mutant: &ScheduledMutant,
    tests: &BTreeSet<String>,
    static_mutant: bool,
    outcome: &mut ScheduleOutcome,
) -> bool {
    let result = if tests.is_empty() {
        MutantOutcome {
            static_mutant,
            ..MutantOutcome::no_coverage()
        }
    } else if context
        .targets
        .is_some_and(|targets| !tests.iter().any(|test| targets.contains(test)))
    {
        MutantOutcome {
            status: MutantStatus::Pruned,
            covering_tests: tests.iter().cloned().collect(),
            static_mutant,
            ..MutantOutcome::no_coverage()
        }
    } else {
        return false;
    };
    outcome.results.insert(mutant.id.clone(), result);
    true
}

/// Where a mutant of [`build_jobs`] comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JobSource {
    /// Inside the `--max-mutants` limit.
    Planned,
    /// After the limit. It runs only to fill the place of an uncovered
    /// planned mutant.
    Pending,
    /// Statically `no_coverage`. It runs only on a dry-run hit, outside the
    /// limit.
    Unreached,
}

/// Builds the job of each covered mutant. A mutant with a cached result gets
/// that result and no job. The `--max-mutants` limit counts the covered
/// mutants only: an uncovered planned mutant leaves its place to the next
/// covered pending mutant in rank order. The regular jobs run by diff
/// membership and operator priority tier first, then cheapest covering tests
/// first within each priority group so a time budget settles behavioral gaps
/// before literal and logger noise while still running cheaper tests first
/// inside each tier (issue #5501, #6141). The sort is stable, so equal costs
/// keep the rank order. Static mutants stay last.
pub(super) fn build_jobs(
    plan: &SchedulePlan,
    facts: &DryRunFacts,
    context: &JobContext<'_>,
    outcome: &mut ScheduleOutcome,
) -> Vec<Job> {
    let (dry_files, ready) = (context.dry_files, context.ready);
    let caps = ready.capabilities;
    let mut regular = Vec::new();
    let mut statics = Vec::new();
    // Without pending mutants the limit cut nothing, so each planned mutant
    // is inside it. With pending mutants the limit is the planned count.
    let limit = plan.limited_count();
    let mut covered = 0;
    let planned = plan
        .mutants
        .iter()
        .map(|mutant| (mutant, JobSource::Planned));
    let pending = plan
        .pending
        .iter()
        .map(|mutant| (mutant, JobSource::Pending));
    let unreached = plan
        .unreached
        .iter()
        .map(|mutant| (mutant, JobSource::Unreached));
    for (mutant, source) in planned.chain(pending).chain(unreached) {
        if source == JobSource::Pending && covered >= limit {
            continue;
        }
        let map_miss = source == JobSource::Unreached;
        let static_mutant = facts.static_ids.contains(&mutant.id);
        let hit = static_mutant || facts.covering.contains_key(&mutant.id);
        if map_miss && !hit {
            continue;
        }
        let mut tests = covering_tests(plan, facts, dry_files, mutant, static_mutant, map_miss);
        if !caps.test_filter {
            tests = whole_files(facts, &tests);
        }
        if record_unrun(context, mutant, &tests, static_mutant, outcome) {
            continue;
        }
        match source {
            JobSource::Planned => covered += usize::from(!plan.limit_exempt.contains(&mutant.id)),
            JobSource::Pending => {
                covered += 1;
                outcome.promoted.push(mutant.id.clone());
            }
            JobSource::Unreached => {}
        }
        if map_miss {
            outcome.issues.push(static_map_miss_issue(mutant));
        }
        let confirmation = (!context.collects_evidence() && !static_mutant && caps.test_filter)
            .then(|| confirmation_tests(facts, &tests))
            .flatten();
        let narrowed = context.retry_scope == RetryScope::Covering && confirmation.is_some();
        let confirmation = confirmation.filter(|_| !narrowed);
        let (tests, total) = fastest_first(facts, tests);
        let retry_extra_ms = confirmation
            .as_ref()
            .map_or(0, |(_, retry_total)| retry_extra_ms(*retry_total, total));
        let confirmation = confirmation.map(|(set, _)| set);
        let setup = facts.setup_of(&tests);
        let test_files = split::files_of(facts, &tests);
        let targets = job_targets(context, &tests);
        let cache_key = job_key(context, mutant, (&tests, &targets), &test_files)
            .map(|key| narrow_key(key, narrowed));
        if record_stored(
            (context, facts),
            cache_key.as_ref(),
            mutant,
            &tests,
            static_mutant,
            outcome,
        ) {
            continue;
        }
        let job = build_job(
            mutant.id.clone(),
            facts,
            tests,
            targets,
            total,
            setup,
            static_mutant,
            test_files,
            cache_key,
            confirmation,
            retry_extra_ms,
        );
        if static_mutant {
            statics.push(job);
        } else {
            regular.push(((!mutant.in_diff, mutant.priority_tier), total, job));
        }
    }
    regular.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
    });
    let mut jobs: Vec<Job> = regular.into_iter().map(|(_, _, job)| job).collect();
    jobs.extend(statics);
    jobs
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal job builder factored out of build_jobs"
)]
fn build_job(
    id: String,
    facts: &DryRunFacts,
    tests: Vec<String>,
    targets: Vec<String>,
    total: f64,
    setup: f64,
    static_mutant: bool,
    test_files: Vec<String>,
    cache_key: Option<String>,
    confirmation: Option<(Vec<String>, u64)>,
    retry_extra_ms: u64,
) -> Job {
    let timeout = timeout_ms(total);
    Job {
        id,
        loop_settles: facts.measured(&tests),
        tests,
        targets,
        timeout_ms: timeout,
        loop_budget_ms: loop_budget_ms(timeout),
        setup_ms: scaled_ms(setup),
        static_mutant,
        test_files,
        cache_key,
        confirmation,
        first_tests: Vec::new(),
        retry_extra_ms,
        estimate_ms: scaled_ms(total + setup),
        part: None,
        watchdog_retry: false,
        load_widened_from: None,
        error_kill_retry: false,
        partial_stages: false,
    }
}
