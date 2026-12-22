//! Header selection for human mutation reports based on execution and cache evidence.

use fallow_output::{AuthoredMutantStatus, MutantResult, MutantStatus, MutationReport};

const fn is_executed_mutant(mutant: &MutantResult) -> bool {
    matches!(
        mutant.status,
        MutantStatus::Killed
            | MutantStatus::Timeout
            | MutantStatus::Survived
            | MutantStatus::RuntimeError
            | MutantStatus::Flaky
            | MutantStatus::CompileError
            | MutantStatus::NotKilledByTarget
    ) && !mutant.rejected_before_tests
}

const fn is_executed_authored_status(status: AuthoredMutantStatus) -> bool {
    matches!(
        status,
        AuthoredMutantStatus::Killed
            | AuthoredMutantStatus::Timeout
            | AuthoredMutantStatus::Survived
            | AuthoredMutantStatus::RuntimeError
            | AuthoredMutantStatus::Flaky
            | AuthoredMutantStatus::NotKilledByTarget
    )
}

fn count_executed_with(report: &MutationReport, pred: fn(&MutantResult) -> bool) -> usize {
    report
        .mutants
        .iter()
        .filter(|m| pred(m) && is_executed_mutant(m))
        .count()
}

fn worker_run_count(report: &MutationReport) -> usize {
    report
        .runner
        .as_ref()
        .and_then(|r| r.worker_modes.as_ref())
        .map_or(0, |m| m.isolated.runs + m.shared.runs + m.reused.runs)
}

struct ExecutionCounts {
    tested: usize,
    authored_executed: usize,
    cache_hits: usize,
    cache_stored: usize,
    dry_run_hits: usize,
    dry_run_misses: usize,
    dry_run_stored: usize,
    resumed_hits: usize,
    operator_reused: usize,
    worker_runs: usize,
    baseline_failures: usize,
}

impl ExecutionCounts {
    fn from_report(report: &MutationReport) -> Self {
        let tested = report.summary.counts.executed();
        let (cache_hits, cache_stored, dry_run_hits, dry_run_misses, dry_run_stored) =
            report.cache.as_ref().map_or((0, 0, 0, 0, 0), |c| {
                (
                    c.hits,
                    c.stored,
                    c.dry_run_hits,
                    c.dry_run_misses,
                    c.dry_run_stored,
                )
            });
        let resumed_hits = report.resume.as_ref().map_or(0, |r| r.reused);
        let carried_executed = count_executed_with(report, |m| m.carried);
        let cached_flag_executed = count_executed_with(report, |m| m.cached);
        let resumed_flag_executed = count_executed_with(report, |m| m.resumed);
        let authored_executed = report.authored.as_ref().map_or(0, |a| {
            a.mutants
                .iter()
                .filter(|m| is_executed_authored_status(m.status))
                .count()
        });
        let operator_cached = if authored_executed == 0 {
            cache_hits.max(cached_flag_executed)
        } else if cached_flag_executed > 0 {
            cached_flag_executed
        } else {
            cache_hits.min(tested)
        };
        let operator_reused = operator_cached
            .saturating_add(resumed_hits.max(resumed_flag_executed))
            .saturating_add(carried_executed);
        Self {
            tested,
            authored_executed,
            cache_hits,
            cache_stored,
            dry_run_hits,
            dry_run_misses,
            dry_run_stored,
            resumed_hits,
            operator_reused,
            worker_runs: worker_run_count(report),
            baseline_failures: report.baseline_failures.len(),
        }
    }

    const fn total_executed(&self) -> usize {
        self.tested.saturating_add(self.authored_executed)
    }

    const fn authored_executed_now(&self, has_recheck: bool) -> bool {
        // Authored entries do not carry per-entry `cached` or `carried` flags, so
        // an authored execution is certain only when recheck and resume are absent
        // and total executed mutants exceed cache hits.
        !has_recheck
            && self.resumed_hits == 0
            && self.authored_executed > 0
            && self.total_executed() > self.cache_hits
    }

    const fn ran_tests(&self, has_recheck: bool) -> bool {
        self.tested > self.operator_reused
            || self.authored_executed_now(has_recheck)
            || self.cache_stored > 0
            || self.dry_run_misses > 0
            || self.dry_run_stored > 0
            || self.worker_runs > 0
            || self.baseline_failures > 0
    }

    const fn all_from_cache(&self, has_recheck_or_carried: bool) -> bool {
        !has_recheck_or_carried
            && self.resumed_hits == 0
            && self.total_executed() <= self.cache_hits
            && (self.cache_hits > 0 || self.dry_run_hits > 0)
    }
}

/// Selects the header line for a mutation run from execution and cache evidence.
pub(super) fn run_header(report: &MutationReport) -> &'static str {
    let counts = ExecutionCounts::from_report(report);
    let has_recheck = report.recheck.is_some();
    let has_carried = report.mutants.iter().any(|m| m.carried)
        || report.recheck.as_ref().is_some_and(|r| r.carried > 0);
    if counts.ran_tests(has_recheck) {
        "Mutation testing (ran the project tests)\n"
    } else if counts.all_from_cache(has_recheck || has_carried) {
        "Mutation testing (all results from cache)\n"
    } else if report.runner.is_some()
        || counts.resumed_hits > 0
        || has_carried
        || has_recheck
        || counts.authored_executed > 0
    {
        "Mutation testing\n"
    } else {
        "Mutation testing (no test ran)\n"
    }
}
