//! Decisions that require a second worker or a control without the mutant.

use super::super::protocol::{RunWorkerMode, SwitchVisit};
use super::classification::AttemptEvidence;
use super::kill::{KillBasis, KillRecord, KillState, Killer};
use super::*;
use crate::mutation::scheduler::AttemptFlags;
use crate::mutation::scheduler::JobFlags;

pub(super) struct Dispatch {
    pub(super) attempt: Attempt,
    pub(super) load_kill: bool,
    pub(super) has_error_killer: bool,
    pub(super) loop_rest: Vec<String>,
    pub(super) errors: error_proof::RunErrors,
}

struct Observation {
    evidence: AttemptEvidence,
    result: Option<RunResult>,
    stderr: Option<String>,
}

impl Job {
    /// What confirms a pass of this job in a process of more test files.
    /// `retried` is true when a survivor of the run can get a retry.
    pub(super) const fn shared_pass(&self, retried: bool) -> SharedPass {
        if self.flags.contains(JobFlags::ISOLATE_PASSING_BATCHES) {
            SharedPass::IsolatedNow
        } else if retried && self.flags.contains(JobFlags::SHARE_PROCESS) {
            SharedPass::IsolatedInRetry
        } else {
            SharedPass::Unconfirmed
        }
    }
}

impl Worker<'_> {
    fn observe(
        &mut self,
        job: &Job,
        tests: &[String],
        bail: bool,
        mode: worker_checks::RunMode,
    ) -> Observation {
        // A reused worker can screen the tests, confirm the deciding file,
        // then repeat the whole set if that file passes alone. When the
        // budget cannot fit all three, go straight to isolated workers.
        let mut watchdog_ms = job.watchdog_ms();
        let mut mode = mode;
        if mode.mode == Some(RunWorkerMode::Reused)
            && job.shared_pass(bail) == SharedPass::IsolatedInRetry
        {
            let confirmation = watchdog_ms.saturating_mul(3);
            if self.config.deadline.is_none_or(|at| {
                at.saturating_duration_since(self.config.clock.now())
                    >= Duration::from_millis(confirmation)
            }) {
                watchdog_ms = confirmation;
            } else {
                mode = worker_checks::RunMode::ISOLATED;
            }
        }
        let request = Request::Run(RunRequest {
            mutant_id: Some(job.id.clone()),
            test_ids: tests.to_vec(),
            timeout_ms: job.timeout_ms,
            loop_budget_ms: Some(job.loop_budget_ms),
            bail,
            worker_mode: mode.mode,
            confirm_reused_kills: mode.confirm_reused_kills,
            // A survivor of the isolated retry of a host failure is final.
            shared_pass: job.shared_pass(bail && mode.mode != Some(RunWorkerMode::Isolated)),
        });
        let reply = self
            .link
            .as_mut()
            .map(|link| link.request(&request, Duration::from_millis(watchdog_ms)));
        let mut stderr = None;
        let evidence = match reply {
            Some(Ok(Response::Run(result))) => {
                self.note_repeated(&result);
                let evidence = self.memo.modes.classified(job, tests, &result);
                if matches!(evidence, AttemptEvidence::Fault(_)) {
                    self.reset();
                }
                return Observation {
                    evidence,
                    result: Some(result),
                    stderr,
                };
            }
            Some(Err(LinkFault::Timeout)) => {
                self.memo.load.note(self.config.clock.now());
                AttemptEvidence::ClockTimeout {
                    watchdog_ms: Some(watchdog_ms),
                }
            }
            Some(Err(fault)) => {
                stderr = fault.stderr_tail().map(str::to_owned);
                AttemptEvidence::Fault(fault.to_string())
            }
            _ => AttemptEvidence::Fault("run gave no run_result".to_owned()),
        };
        self.reset();
        Observation {
            evidence,
            result: None,
            stderr,
        }
    }

    /// The control must run every test of the failed request. A restart can drop tests.
    pub(super) fn passes_control(
        &mut self,
        job: &Job,
        tests: &[String],
        caps: Capabilities,
    ) -> Result<bool, ScheduleError> {
        if reserve::expired(self.config) || fallow_process::stop_requested() {
            return Ok(false);
        }
        let (outcome, ran) = self.control_run_in(tests, job, caps, false)?;
        Ok(matches!(outcome, ControlOutcome::Passed) && ran == tests)
    }

    fn isolated_retry(
        &mut self,
        job: &Job,
        tests: &[String],
        bail: bool,
        caps: Capabilities,
    ) -> Result<Observation, ScheduleError> {
        if !caps.hot_switch
            || (job.flags.contains(JobFlags::STATIC_MUTANT) && !caps.fresh_modules_per_run)
        {
            self.reload();
            match self.ensure_for(job, caps).map(|_| ()) {
                Err(EnsureError::Fatal(error)) => return Err(error),
                Ok(()) if tests.iter().all(|test| self.known_tests.contains(test)) => {}
                _ => {
                    return Ok(Observation {
                        evidence: AttemptEvidence::Fault(
                            "The isolated worker could not run the requested tests.".to_owned(),
                        ),
                        result: None,
                        stderr: None,
                    });
                }
            }
        }
        let retry = worker_checks::RunMode {
            mode: Some(RunWorkerMode::Isolated),
            confirm_reused_kills: false,
        };
        Ok(self.observe(job, tests, bail, retry))
    }

    pub(super) fn dispatch_run(
        &mut self,
        job: &Job,
        tests: &[String],
        bail: bool,
        worker_mode: worker_checks::RunMode,
        caps: Capabilities,
    ) -> Result<Dispatch, ScheduleError> {
        let mut run = self.observe(job, tests, bail, worker_mode);
        let mut host_retry = None;
        if matches!(run.evidence, AttemptEvidence::HostFailure) && !reserve::expired(self.config) {
            let mut first = host_failure(job);
            first.duration_ms = run.result.as_ref().and_then(|r| round_ms(r.duration_ms));
            host_retry = Some(Box::new(attempt_record(&first)));
            run = self.isolated_retry(job, tests, bail, caps)?;
        }
        let load_kill = matches!(run.evidence, AttemptEvidence::LoadError)
            && run.result.as_ref().is_some_and(|r| r.tests_executed == 0);
        let mut attempt = match run.evidence {
            AttemptEvidence::HostFailure
                if host_retry.is_some() && self.passes_control(job, tests, caps)? =>
            {
                killed(None, Some(MutantFailureKind::Crash))
            }
            AttemptEvidence::HostFailure => host_failure(job),
            AttemptEvidence::Fault(message) => Attempt::runtime_error(job, message, run.stderr),
            AttemptEvidence::TestFailed { killer, kind } => killed(Some(killer), kind),
            AttemptEvidence::LoadError => killed(None, Some(MutantFailureKind::Error)),
            AttemptEvidence::AllPassed {
                switch: SwitchVisit::Visited | SwitchVisit::Absent | SwitchVisit::Unknown,
            } => Attempt::decided(MutantStatus::Survived, None, None),
            AttemptEvidence::LoopTimeout => Attempt::decided(MutantStatus::Timeout, None, None),
            AttemptEvidence::ClockTimeout { watchdog_ms } => {
                let base = Attempt::decided(MutantStatus::Timeout, None, watchdog_ms);
                Attempt {
                    flags: base
                        .flags
                        .with_value(AttemptFlags::NO_RESULT, watchdog_ms.is_some()),
                    ..base
                }
            }
        };
        attempt.host_retry = host_retry;
        let mut rest = Vec::new();
        let mut has_error_killer = false;
        let mut errors = error_proof::RunErrors::default();
        if let Some(result) = run.result {
            if bail && attempt.status == MutantStatus::Timeout {
                rest = loop_rest::unrun_after_loop(tests, &result);
            }
            attempt = Attempt::of_run(job, tests, &result, attempt, bail);
            has_error_killer = error_kill::has_error_killer(&result, &attempt, bail);
            errors = error_proof::RunErrors::of(&result);
            self.note_slow_run(job, &attempt);
        }
        Ok(Dispatch {
            attempt,
            load_kill,
            has_error_killer,
            loop_rest: rest,
            errors,
        })
    }
}

/// A kill whose failure is no thrown error needs no later control run.
fn killed(killer: Option<String>, kind: Option<MutantFailureKind>) -> Attempt {
    let mut record = KillRecord::new();
    if kind != Some(MutantFailureKind::Error) {
        record.add(
            killer.clone().map_or(Killer::Run, Killer::Test),
            KillBasis::Direct,
        );
    }
    Attempt {
        failure_kind: kind,
        kill: KillState::Observed(record),
        ..Attempt::decided(MutantStatus::Killed, killer, None)
    }
}

fn host_failure(job: &Job) -> Attempt {
    let mut attempt = Attempt::runtime_error(
        job,
        "The test worker failed outside a test.".to_owned(),
        None,
    );
    if let Some(finding) = &mut attempt.finding {
        finding.code = "runner-host-failure";
    }
    attempt.flags = attempt.flags.with(AttemptFlags::SETTLED);
    attempt
}
