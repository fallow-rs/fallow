//! [`validate_mutation_laws`]: the calibration and the case verdicts of each
//! law of a law document.
//!
//! Each call uses the replay request of the runner companion (replay
//! contract 1). A call on the unchanged code uses a mutant id that no file
//! holds, so both sides of the request call the unchanged code. A call on a
//! challenge mutant reads the mutant side only.

use std::path::{Path, PathBuf};
use std::time::Duration;

use fallow_engine::mutation::{
    AuthoredBinding, AuthoredRejection, AuthoredRequest, instrument_authored,
};
use fallow_output::{
    MutationLawCalibrationStatus, MutationLawCaseVerdict, MutationLawResult, MutationLawsOutput,
    MutationLawsParameters, MutationLawsSchemaVersion, MutationLawsSummary,
};
use fallow_types::envelope::ToolVersion;
use rustc_hash::FxHashMap;

use super::mutation::{Planned, ProgrammaticResult, millis, plan_for};
use super::mutation_replay::{
    REPLAY_CLOCK_MS, REPLAY_SEED, start_authored_replay_companion, start_replay_companion,
};
use super::mutation_worktree::{guard_cache_dir, take_worktree_snapshot};
use crate::mutation::authored_run_dir::AuthoredRunDir;
use crate::mutation::laws::{
    Caller, Clocks, Fixed, Law, Observed, calibrate, challenge_result, check_case_verdict,
    laws_error, not_checked, parse_laws,
};
use crate::mutation::protocol::{
    LinkFault, ReplayCall, ReplayOutcome, ReplayRequest, ReplaySide, Request, Response,
};
use crate::mutation::replay::{canonical, check_calls};
use crate::mutation::run_dir::RunFile;
use crate::mutation::transport::CompanionLink;
use crate::mutation::{MutationLawsOptions, MutationRunOptions, MutationRunScope};

/// The calls of each side of one replay request.
const CALLS_PER_SIDE: u32 = 3;
/// The time limit of one call.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The mutant id of a call on the unchanged code. No file of the run
/// directory holds a mutant with this id, so it activates nothing.
const NO_MUTANT: &str = "mutation-laws-unchanged";
/// The time of the worker start and the module load of one call, on top of
/// its call timeout.
const CALL_MARGIN: Duration = Duration::from_secs(20);
/// The time of one replay request outside its calls.
const REQUEST_MARGIN: Duration = Duration::from_secs(30);

/// The clock and the seed of the first observation of each case.
const FIRST: Fixed = Fixed {
    clock_ms: REPLAY_CLOCK_MS,
    seed: REPLAY_SEED,
};
/// The clock and the seed of the repeat of a violation: one day later, and
/// the next seed. A value that reads the clock or `Math.random` changes
/// here, so it cannot give a violation.
const CONFIRMATION: Fixed = Fixed {
    clock_ms: REPLAY_CLOCK_MS + 86_400_000,
    seed: REPLAY_SEED + 1,
};

const CLOCKS: Clocks = Clocks {
    first: FIRST,
    confirmation: CONFIRMATION,
};

fn parameters() -> MutationLawsParameters {
    MutationLawsParameters {
        calls_per_side: CALLS_PER_SIDE,
        call_timeout_ms: millis(CALL_TIMEOUT),
        clock_ms: FIRST.clock_ms,
        seed: FIRST.seed,
        confirmation_clock_ms: CONFIRMATION.clock_ms,
        confirmation_seed: CONFIRMATION.seed,
    }
}

fn wall_limit() -> Duration {
    (CALL_TIMEOUT + CALL_MARGIN) * (2 * CALLS_PER_SIDE) + REQUEST_MARGIN
}

/// The real path of the root-relative `relative`, and that real path
/// relative to the real root with forward slashes. Two document paths of
/// one file, for example through a symbolic link, give the same key. A path
/// that does not exist or whose real path is outside the root is an error
/// of the document.
fn contained(
    root: &Path,
    law: &str,
    field: &str,
    relative: &str,
) -> ProgrammaticResult<(PathBuf, String)> {
    let real = dunce::canonicalize(root.join(relative)).map_err(|_| {
        laws_error(format!(
            "law `{law}`: `{field}` `{relative}` does not exist"
        ))
    })?;
    let real_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let key = real
        .strip_prefix(&real_root)
        .ok()
        .filter(|_| real.is_file())
        .map(|inside| {
            inside
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .ok_or_else(|| {
            laws_error(format!(
                "law `{law}`: `{field}` `{relative}` must be a file inside the project root"
            ))
        })?;
    Ok((real, key))
}

/// The text of a file without a byte order mark, and its bytes.
fn read_text(law: &str, path: &Path, relative: &str) -> ProgrammaticResult<(String, Vec<u8>)> {
    let bytes = std::fs::read(path)
        .map_err(|error| laws_error(format!("law `{law}`: cannot read `{relative}`: {error}")))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| laws_error(format!("law `{law}`: `{relative}` is not UTF-8 text")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).to_owned();
    Ok((text, bytes))
}

/// The files of the run directory by their real root-relative path, the
/// real root-relative path of each law target by law id, and the mutant id
/// of each challenge entry by its document id.
struct RunFiles {
    files: Vec<(String, String)>,
    targets: FxHashMap<String, String>,
    mutants: FxHashMap<String, String>,
}

/// Reads each target file, and instruments each challenge file with its
/// authored edits only. An edit that does not bind is an error of the
/// document, before any call runs.
fn run_files(root: &Path, laws: &[Law]) -> ProgrammaticResult<RunFiles> {
    let mut files: FxHashMap<String, String> = FxHashMap::default();
    let mut targets = FxHashMap::default();
    let mut edits: FxHashMap<String, (String, PathBuf, Vec<AuthoredRequest>)> =
        FxHashMap::default();
    for law in laws {
        let (real, key) = contained(root, &law.id, "target.file", &law.file)?;
        if !files.contains_key(&key) {
            let (text, _) = read_text(&law.id, &real, &law.file)?;
            files.insert(key.clone(), text);
        }
        targets.insert(law.id.clone(), key);
        for entry in &law.challenge {
            let (real, key) = contained(root, &law.id, "challenge.source", &entry.source)?;
            edits
                .entry(key.clone())
                .or_insert_with(|| (law.id.clone(), real, Vec::new()))
                .2
                .push(AuthoredRequest {
                    key: entry.id.clone(),
                    file: key,
                    find: entry.find.clone(),
                    replace: entry.replace.clone(),
                    source_sha256: None,
                });
        }
    }
    let mut mutants = FxHashMap::default();
    let mut edited: Vec<_> = edits.into_iter().collect();
    edited.sort_by(|left, right| left.0.cmp(&right.0));
    for (path, (law, real, requests)) in edited {
        let (text, bytes) = read_text(&law, &real, &path)?;
        let (instrumented, outcomes) = instrument_authored(&text, &bytes, &path, &requests)
            .ok_or_else(|| {
                laws_error(format!(
                    "law `{law}`: the challenge file `{path}` is not a script file"
                ))
            })?
            .map_err(|error| {
                laws_error(format!(
                    "law `{law}`: cannot instrument the challenge file `{path}`: {error:?}"
                ))
            })?;
        for outcome in outcomes {
            let rejection = match outcome.binding {
                AuthoredBinding::Switch(id) => {
                    mutants.insert(outcome.key, id.as_str().to_owned());
                    continue;
                }
                AuthoredBinding::Overlay(_) => AuthoredRejection::NotSwitchable,
                AuthoredBinding::Rejected(rejection) => rejection,
            };
            return Err(laws_error(format!(
                "the challenge `{}` gives no mutant in `{path}`: {}",
                outcome.key,
                serde_json::to_value(rejection)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default()
            )));
        }
        files.insert(path, instrumented.code);
    }
    let mut files: Vec<(String, String)> = files.into_iter().collect();
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(RunFiles {
        files,
        targets,
        mutants,
    })
}

/// True for the record of a replay process that ended before its call gave
/// a result.
fn is_process_exit(call: &ReplayCall) -> bool {
    call.value
        .get("$replay")
        .and_then(serde_json::Value::as_str)
        == Some("exit")
}

/// The observation of the calls of one request. A call on a mutant reads
/// the mutant side only. Each read call must give the same outcome and the
/// same value.
fn observation(calls: &[ReplayCall], export: &str, mutant: bool) -> Observed {
    let calls: Vec<&ReplayCall> = calls
        .iter()
        .filter(|call| !mutant || call.side == ReplaySide::Mutant)
        .collect();
    if let Some(call) = calls.iter().find(|call| call.load_failed) {
        return Observed::Error(format!("its module did not load ({})", call.text));
    }
    if calls.iter().any(|call| is_process_exit(call)) {
        return Observed::Error("the replay process ended before the call returned".to_owned());
    }
    if calls
        .iter()
        .any(|call| call.outcome == ReplayOutcome::NotCallable)
    {
        return Observed::Error(format!("the export `{export}` is not a function"));
    }
    if calls
        .iter()
        .any(|call| call.outcome == ReplayOutcome::TimedOut)
    {
        return Observed::Error("a call did not end before the call timeout".to_owned());
    }
    if let Some(call) = calls
        .iter()
        .find(|call| call.outcome == ReplayOutcome::Threw)
    {
        return Observed::Error(format!("`{export}` threw: {}", call.text));
    }
    let Some(first) = calls.first() else {
        return Observed::Error("the companion gave no call record".to_owned());
    };
    let key = |call: &ReplayCall| (call.outcome, canonical(&call.value));
    if calls.iter().any(|call| key(call) != key(first)) {
        return Observed::Unstable(format!(
            "the calls of `{export}` gave different results; a value that the call does not fix (for example crypto random values or the network) can cause this"
        ));
    }
    Observed::Value(first.value.clone())
}

/// Calls the exports of one law through a runner companion. A companion
/// that a wall-limit timeout or a fault stopped is gone, so the next call
/// starts a new one.
struct LinkCaller<'a> {
    planned: &'a Planned,
    options: &'a MutationLawsOptions,
    files: &'a [(String, String)],
    /// True when `files` hold the text of a challenge entry.
    authored: bool,
    link: Option<Box<dyn CompanionLink>>,
    /// The run directory of `link`. It holds the authored text of the
    /// challenge, so it goes when the companion ends.
    run_dir: Option<AuthoredRunDir>,
    /// Why a new companion did not start. The command then stops, because
    /// no later call can run.
    start_error: Option<crate::ProgrammaticError>,
    /// The module of the law that the calls run, as a key of `files`.
    file: String,
}

impl LinkCaller<'_> {
    fn link(&mut self) -> ProgrammaticResult<&mut Box<dyn CompanionLink>> {
        if self.link.is_none() {
            let files: Vec<RunFile<'_>> = self
                .files
                .iter()
                .map(|(path, code)| RunFile { path, code })
                .collect();
            // The directory of an ended companion goes before a new one.
            self.run_dir = None;
            let runtime = self.options.runtime.as_deref();
            let timeout = self.options.runner_timeout;
            let link = if self.authored {
                let (link, run_dir) =
                    start_authored_replay_companion(self.planned, runtime, timeout, &files)?;
                self.run_dir = Some(run_dir);
                link
            } else {
                start_replay_companion(self.planned, runtime, timeout, &files)?
            };
            self.link = Some(link);
        }
        self.link
            .as_mut()
            .ok_or_else(|| laws_error("the replay companion did not start"))
    }

    fn shutdown(&mut self) {
        if let Some(mut link) = self.link.take() {
            link.shutdown();
        }
        self.run_dir = None;
    }
}

impl Caller for LinkCaller<'_> {
    fn call(
        &mut self,
        export: &str,
        args: &[serde_json::Value],
        active: Option<&str>,
        fixed: Fixed,
    ) -> Observed {
        let request = ReplayRequest {
            file: self.file.clone(),
            export: export.to_owned(),
            mutant_id: active.unwrap_or(NO_MUTANT).to_owned(),
            args: args.to_vec(),
            calls: CALLS_PER_SIDE,
            call_timeout_ms: millis(CALL_TIMEOUT),
            clock_ms: fixed.clock_ms,
            seed: fixed.seed,
        };
        if self.start_error.is_some() {
            return Observed::Error("the replay companion did not start".to_owned());
        }
        let link = match self.link() {
            Ok(link) => link,
            Err(error) => {
                let observed = Observed::Error(format!(
                    "the replay companion did not start: {}",
                    error.message
                ));
                self.start_error = Some(error);
                return observed;
            }
        };
        let observed = match link.request(&Request::Replay(request), wall_limit()) {
            Ok(Response::Replay(result)) => match check_calls(&result.calls, CALLS_PER_SIDE) {
                Ok(()) => return observation(&result.calls, export, active.is_some()),
                Err(message) => Observed::Error(message),
            },
            Ok(_) => {
                Observed::Error("the companion answered replay with another response".to_owned())
            }
            Err(LinkFault::Timeout) => Observed::Error(format!(
                "the calls did not end in their wall limit of {}s",
                wall_limit().as_secs()
            )),
            Err(fault) => Observed::Error(format!("the replay companion failed: {fault}")),
        };
        self.shutdown();
        observed
    }
}

/// The result of one law.
fn law_result(law: &Law, caller: &mut LinkCaller<'_>, run: &RunFiles) -> MutationLawResult {
    if let Some(file) = run.targets.get(&law.id) {
        caller.file.clone_from(file);
    }
    let mutants = &run.mutants;
    let calibration = calibrate(law, caller, FIRST);
    let passed = calibration.status == MutationLawCalibrationStatus::Passed;
    let cases = if passed {
        law.cases
            .iter()
            .map(|case| check_case_verdict(law, case, caller, CLOCKS))
            .collect()
    } else {
        not_checked(law)
    };
    let challenge = if passed {
        law.challenge
            .iter()
            .filter_map(|entry| {
                let mutant = mutants.get(&entry.id)?;
                Some(challenge_result(
                    law,
                    (&entry.id, mutant),
                    &cases,
                    caller,
                    CLOCKS,
                ))
            })
            .collect()
    } else {
        Vec::new()
    };
    MutationLawResult {
        id: law.id.clone(),
        target_file: law.file.clone(),
        export: law.export.clone(),
        predicate: law.predicate.kind(),
        calibration,
        cases,
        challenge,
    }
}

fn summary(laws: &[MutationLawResult]) -> MutationLawsSummary {
    let cases = laws.iter().flat_map(|law| &law.cases);
    let count = |verdict: MutationLawCaseVerdict| {
        cases.clone().filter(|case| case.verdict == verdict).count()
    };
    let total = cases.clone().count();
    let holds = count(MutationLawCaseVerdict::Holds);
    let violated = count(MutationLawCaseVerdict::Violated);
    MutationLawsSummary {
        laws: laws.len(),
        calibration_failed: laws
            .iter()
            .filter(|law| law.calibration.status == MutationLawCalibrationStatus::Failed)
            .count(),
        cases: total,
        holds,
        violated,
        not_decided: total - holds - violated,
    }
}

/// Checks each law of a law document and gives its result.
///
/// For each law, the calibration runs first: the law must hold on the
/// calibration case and reject the wrong value in place of the right value.
/// Only then does each case get a verdict, and each authored mutant of the
/// law a result. Each observation calls the export 3 times on each side of
/// a replay request, in fresh workers with a fixed clock and a fixed seed of
/// `Math.random`. A violation must repeat with a second clock and seed.
///
/// # Errors
///
/// Returns `FALLOW_MUTATION_LAWS_INVALID` (exit 2) for an invalid document,
/// a target or challenge file that does not exist or leaves the root, or a
/// challenge entry that gives no mutant, before any call runs. Returns a
/// runner error when the test runner cannot be selected.
pub fn validate_mutation_laws(
    options: &MutationLawsOptions,
) -> ProgrammaticResult<MutationLawsOutput> {
    let laws = parse_laws(&options.document)?;
    let mut targets: Vec<PathBuf> = laws.iter().map(|law| PathBuf::from(&law.file)).collect();
    targets.sort();
    targets.dedup();
    let run_options = MutationRunOptions {
        analysis: options.analysis.clone(),
        scope: MutationRunScope::Paths(targets),
        runtime: options.runtime.clone(),
        runner_config: options.runner_config.clone(),
        runner_projects: options.runner_projects.clone(),
        allow_dirty: true,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&run_options, guard_cache_dir)?;
    let root = planned.resolved.root().to_path_buf();
    let run = run_files(&root, &laws)?;
    let start = take_worktree_snapshot(&root, &planned.cache_dir, &[], None)?;
    let mut caller = LinkCaller {
        planned: &planned,
        options,
        files: &run.files,
        authored: !run.mutants.is_empty(),
        link: None,
        run_dir: None,
        start_error: None,
        file: String::new(),
    };
    caller.link()?;
    let results: Vec<MutationLawResult> = laws
        .iter()
        .map(|law| law_result(law, &mut caller, &run))
        .collect();
    caller.shutdown();
    if let Some(error) = caller.start_error {
        return Err(error);
    }
    let changed_paths = match &start {
        Some(start) => take_worktree_snapshot(&root, &planned.cache_dir, &[], Some(start))?
            .map(|end| start.changed_paths(&end))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(MutationLawsOutput {
        schema_version: MutationLawsSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        parameters: parameters(),
        changed_paths,
        summary: summary(&results),
        laws: results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(records: &[(&str, &str, serde_json::Value)]) -> Vec<ReplayCall> {
        records
            .iter()
            .enumerate()
            .map(|(index, (side, outcome, value))| {
                serde_json::from_value(serde_json::json!({
                    "side": side, "index": index, "outcome": outcome, "value": value, "text": "TypeError: boom"
                }))
                .expect("a call record")
            })
            .collect()
    }

    #[test]
    fn a_mix_of_returned_and_thrown_calls_is_an_error() {
        let records = calls(&[
            ("original", "returned", serde_json::json!(1)),
            (
                "original",
                "threw",
                serde_json::json!({ "$replay": "error" }),
            ),
            ("mutant", "returned", serde_json::json!(1)),
        ]);
        assert_eq!(
            observation(&records, "ratio", false),
            Observed::Error("`ratio` threw: TypeError: boom".to_owned())
        );
        assert_eq!(
            observation(&records, "ratio", true),
            Observed::Value(serde_json::json!(1))
        );
    }

    #[test]
    fn different_returned_values_are_unstable() {
        let records = calls(&[
            ("original", "returned", serde_json::json!(1)),
            ("mutant", "returned", serde_json::json!(2)),
        ]);
        assert!(matches!(
            observation(&records, "ratio", false),
            Observed::Unstable(_)
        ));
    }
}
