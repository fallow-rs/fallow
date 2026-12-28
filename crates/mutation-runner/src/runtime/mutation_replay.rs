//! [`replay_mutation`]: one export of a source file, called with one input
//! on the original and on one mutant, through the replay request of the
//! runner companion (replay contract 1).

use std::path::Path;
use std::time::{Duration, Instant};

use fallow_engine::mutation::{
    MutantId, MutationError, MutationOptions, Operator, ServerFnBinding, SourceKind,
    export_containing,
};
use fallow_output::{
    MutationReplayCall, MutationReplayInput, MutationReplayInputSource, MutationReplayOutput,
    MutationReplayVerdict,
};

use super::mutation::{
    DEFAULT_RUNNER_TIMEOUT, Planned, ProgrammaticResult, init_options, millis, mutation_error,
    plan_for, runtime_error,
};
use super::mutation_worktree::guard_cache_dir;
use crate::mutation::authored_run_dir::{AuthoredRunDir, write_authored_run_dir};
use crate::mutation::companion::{COMPANION_FILES, install};
use crate::mutation::discovery::discover_runtime;
use crate::mutation::ignore_cache_dir;
use crate::mutation::manifest::manifest;
use crate::mutation::protocol::{
    InitRequest, LinkFault, Ready, ReplayRequest, ReplayResult, Request, Response,
};
use crate::mutation::recorded_args;
use crate::mutation::replay::{check_calls, output_outcome, output_side, verdict};
use crate::mutation::run_dir::{RunFile, write_run_dir};
use crate::mutation::runner_version::runner_version_help;
use crate::mutation::scheduler::RUNNER_VERSION_CODE;
use crate::mutation::transport::{CompanionLink, CompanionSpawner, ProcessSpawner, SpawnFailure};
use crate::mutation::{
    MutationReplayOptions, MutationRunOptions, MutationRunScope, RecordArgsMode,
};

/// The most recorded inputs that one replay of a mutant runs. A
/// `reverted-change` replay runs each stored input instead.
pub(super) const MAX_RECORDED_INPUTS: usize = 3;
/// The calls of each side. Three calls show a value that changes from one
/// call to the next, for example from a clock that the replay does not fix.
const CALLS_PER_SIDE: u32 = 3;
/// The default time limit of one call.
const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest time limit of one call. The companion refuses a longer one.
const MAX_CALL_TIMEOUT: Duration = Duration::from_mins(10);
/// The fixed `Date.now()` of each call: 2026-01-01T00:00:00Z.
pub(super) const REPLAY_CLOCK_MS: i64 = 1_767_225_600_000;
/// The seed of `Math.random` in each call.
pub(super) const REPLAY_SEED: i64 = 1;
/// The time of the worker start, the setup files and the module load of one
/// replay call, on top of its call timeout.
const REPLAY_CALL_MARGIN: Duration = Duration::from_secs(20);
/// The time of the replay request outside the calls. The wall limit of the
/// whole request is the sum, so a call that blocks its worker cannot stop
/// the command.
const REPLAY_REQUEST_MARGIN: Duration = Duration::from_secs(30);

/// The wall limit of one replay request: each call with its margin, and the
/// margin of the request.
pub(super) fn wall_limit(call_timeout: Duration) -> Duration {
    (call_timeout + REPLAY_CALL_MARGIN) * (2 * CALLS_PER_SIDE) + REPLAY_REQUEST_MARGIN
}

/// The facts of the mutant that the replay needs.
struct Target {
    instrumented: String,
    export: Result<String, String>,
}

fn replay_error(message: impl Into<String>) -> crate::ProgrammaticError {
    mutation_error("FALLOW_MUTATION_REPLAY_FAILED", message).with_context("mutation.replay")
}

/// A known operator can produce a mutant that another operator would
/// hide as a duplicate. The span filter preserves the ID in either set.
fn instrument_passes(
    operator: Option<Operator>,
    span: (u32, u32),
    mutant_id: &str,
    server_fn_imports: std::collections::BTreeMap<(String, String), ServerFnBinding>,
) -> impl Iterator<Item = MutationOptions> {
    let requested = std::collections::BTreeSet::from([MutantId(mutant_id.to_owned())]);
    operator
        .into_iter()
        .map(|op| vec![op])
        .chain(std::iter::once_with(|| Operator::ALL.to_vec()))
        .map(move |operators| MutationOptions {
            operators,
            ranges: Some(vec![span]),
            requested: requested.clone(),
            server_fn_imports: server_fn_imports.clone(),
            ..MutationOptions::default()
        })
}

/// The export of the function of `mutant`, or the reason why none fits.
fn export_of(
    source: &str,
    kind: SourceKind,
    options: &MutationReplayOptions,
    function: Option<&fallow_engine::mutation::FunctionRef>,
) -> Result<String, String> {
    match (&options.export, function) {
        (Some(export), _) => Ok(export.clone()),
        (None, Some(function)) => export_containing(source, kind, function.span).ok_or_else(|| {
            format!(
                "no callable export holds the function {}; pass --export to call an export of the file that runs it",
                function
                    .name
                    .as_deref()
                    .map_or_else(|| "of the mutant".to_owned(), |name| format!("`{name}`"))
            )
        }),
        (None, None) => Err(
            "the mutant is in top-level code; pass --export to call an export of the file that reads it"
                .to_owned(),
        ),
    }
}

/// Instruments `source` until a pass gives `mutant_id` at its span, and
/// finds the export to call.
fn find_target(
    source: &str,
    options: &MutationReplayOptions,
    server_fn_imports: &std::collections::BTreeMap<(String, String), ServerFnBinding>,
) -> ProgrammaticResult<Option<Target>> {
    let file = options.file.as_str();
    let Some(kind) = SourceKind::from_path(file) else {
        return Ok(None);
    };
    for request in instrument_passes(
        options.operator,
        options.span,
        &options.mutant_id,
        server_fn_imports.clone(),
    ) {
        let instrumented = match fallow_engine::mutation::instrument_source(source, file, &request)
        {
            Some(Ok(instrumented)) => instrumented,
            Some(Err(MutationError::Parse { messages })) => {
                return Err(replay_error(format!(
                    "`{file}` does not parse: {}",
                    messages.join("; ")
                )));
            }
            Some(Err(error)) => {
                return Err(replay_error(format!(
                    "cannot instrument `{file}`: {error:?}"
                )));
            }
            None => return Ok(None),
        };
        let Some(mutant) = instrumented
            .mutants
            .iter()
            .find(|mutant| mutant.id.as_str() == options.mutant_id && mutant.span == options.span)
        else {
            continue;
        };
        let export = export_of(source, kind, options, mutant.enclosing_function.as_ref());
        return Ok(Some(Target {
            instrumented: instrumented.code,
            export,
        }));
    }
    Err(mutation_error(
        "FALLOW_MUTATION_UNKNOWN_MUTANT",
        format!(
            "the current `{file}` gives no mutant `{}` at bytes {}..{}",
            options.mutant_id, options.span.0, options.span.1
        ),
    )
    .with_context("mutation.mutantId")
    .with_help(
        "a mutant id changes when its source changes; run `fallow mutation` again for new ids",
    ))
}

/// An output with no call, for a replay that did not run or did not end.
fn without_calls(
    input: &MutationReplayInput,
    export: Option<String>,
    verdict: MutationReplayVerdict,
    reason: String,
    call_timeout: Duration,
) -> ProgrammaticResult<MutationReplayOutput> {
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    Ok(MutationReplayOutput {
        contract_version: manifest.replay.contract_version,
        verdict,
        reason: Some(reason),
        export,
        input: input.clone(),
        inputs_checked: 0,
        calls_per_side: CALLS_PER_SIDE,
        call_timeout_ms: millis(call_timeout),
        clock_ms: REPLAY_CLOCK_MS,
        seed: REPLAY_SEED,
        calls: Vec::new(),
        duration_ms: 0,
    })
}

/// Sends `init` and checks the runner version and the replay capability.
fn start(
    link: &mut Box<dyn CompanionLink>,
    init: InitRequest,
    runner_name: &str,
    timeout: Duration,
) -> ProgrammaticResult<()> {
    let ready = start_runner(link, init, runner_name, timeout, |fault| {
        link_error("init", fault)
    })?;
    if !ready.capabilities.replay {
        return Err(mutation_error(
            "FALLOW_MUTATION_REPLAY_UNSUPPORTED",
            format!("the {runner_name} runner has no replay"),
        )
        .with_context("mutation.replay")
        .with_help("replay supports the Vitest and node:test runners"));
    }
    Ok(())
}

/// Sends `init` and checks that the companion runs a supported version of
/// the runner. `fault_error` gives the error of a link fault at `init`.
pub(super) fn start_runner(
    link: &mut Box<dyn CompanionLink>,
    init: InitRequest,
    runner_name: &str,
    timeout: Duration,
    fault_error: impl FnOnce(&LinkFault) -> crate::ProgrammaticError,
) -> ProgrammaticResult<Ready> {
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    let range = manifest.runner(runner_name).ok_or_else(|| {
        mutation_error(
            "FALLOW_MUTATION_PROTOCOL_INVALID",
            format!("the protocol manifest has no `{runner_name}` runner"),
        )
    })?;
    let ready = match link.request(&Request::Init(init), timeout) {
        Ok(Response::Ready(ready)) => ready,
        Ok(_) => return Err(replay_error("the companion answered init with no ready")),
        // The companion checks the runtime version of `node-test` and
        // `bun-test` itself, and refuses it at `init` before any `ready`.
        Err(LinkFault::Remote(error)) if error.code == RUNNER_VERSION_CODE => {
            return Err(
                mutation_error("FALLOW_MUTATION_RUNNER_UNSUPPORTED", error.message)
                    .with_help(runner_version_help(range)),
            );
        }
        Err(fault) => return Err(fault_error(&fault)),
    };
    if !range.contains(&ready.runner_version) {
        return Err(mutation_error(
            "FALLOW_MUTATION_RUNNER_UNSUPPORTED",
            format!(
                "{} {} is not supported; the supported range is >={} <{}",
                range.package, ready.runner_version, range.min_version, range.max_version_exclusive
            ),
        )
        .with_help(runner_version_help(range)));
    }
    Ok(ready)
}

fn link_error(stage: &str, fault: &LinkFault) -> crate::ProgrammaticError {
    let error = replay_error(format!("the replay companion failed at {stage}: {fault}"));
    match fault.stderr_tail() {
        Some(tail) => error.with_help(format!("companion stderr:\n{}", tail.trim_end())),
        None => error,
    }
}

/// The source of the file of the mutant, without a byte order mark.
fn read_source(root: &Path, file: &str) -> ProgrammaticResult<String> {
    let bytes = std::fs::read(root.join(file))
        .map_err(|error| replay_error(format!("cannot read `{file}`: {error}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| replay_error(format!("`{file}` is not UTF-8 text")))?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map_or_else(|| text.clone(), str::to_owned))
}

/// Writes the run directory with the instrumented file, starts the
/// companion, and sends `init`.
fn start_companion(
    planned: &Planned,
    options: &MutationReplayOptions,
    instrumented: &str,
) -> ProgrammaticResult<Box<dyn CompanionLink>> {
    let files = [RunFile {
        path: &options.file,
        code: instrumented,
    }];
    start_replay_companion(
        planned,
        options.runtime.as_deref(),
        options.runner_timeout,
        &files,
    )
}

/// Writes the run directory with `files`, starts the companion, and sends
/// `init`. A replay can call an export of each file in the run directory.
pub(super) fn start_replay_companion(
    planned: &Planned,
    runtime: Option<&Path>,
    runner_timeout: Option<Duration>,
    files: &[RunFile<'_>],
) -> ProgrammaticResult<Box<dyn CompanionLink>> {
    start_replay_in(planned, runtime, runner_timeout, files, None)
}

/// Like [`start_replay_companion`] for `files` that hold authored text. The
/// run directory is an authored run directory, and the guard removes it.
pub(super) fn start_authored_replay_companion(
    planned: &Planned,
    runtime: Option<&Path>,
    runner_timeout: Option<Duration>,
    files: &[RunFile<'_>],
) -> ProgrammaticResult<(Box<dyn CompanionLink>, AuthoredRunDir)> {
    let mut guard = None;
    let link = start_replay_in(planned, runtime, runner_timeout, files, Some(&mut guard))?;
    let guard = guard.ok_or_else(|| replay_error("the authored run directory is missing"))?;
    Ok((link, guard))
}

/// Starts the replay companion. With `authored`, the run directory is an
/// authored run directory, and its guard goes to `authored`.
fn start_replay_in(
    planned: &Planned,
    runtime: Option<&Path>,
    runner_timeout: Option<Duration>,
    files: &[RunFile<'_>],
    authored: Option<&mut Option<AuthoredRunDir>>,
) -> ProgrammaticResult<Box<dyn CompanionLink>> {
    let manifest = manifest()
        .map_err(|message| mutation_error("FALLOW_MUTATION_PROTOCOL_INVALID", message))?;
    let runner = planned.runner;
    let runtime = discover_runtime(runtime, runner.runtimes())
        .map_err(|message| runtime_error(runner, message))?;
    let cache_error =
        |message: String| mutation_error("FALLOW_MUTATION_CACHE_WRITE_FAILED", message);
    ignore_cache_dir(&planned.cache_dir).map_err(|error| cache_error(error.to_string()))?;
    let mutation_cache = planned.cache_dir.join("mutation");
    let companion = install(&mutation_cache, COMPANION_FILES)
        .map_err(|message| mutation_error("FALLOW_MUTATION_COMPANION_INTEGRITY", message))?;
    let run_dir = match authored {
        None => write_run_dir(&mutation_cache, files, Some(&companion)),
        Some(slot) => {
            write_authored_run_dir(&mutation_cache, files, Some(&companion)).map(|(dir, guard)| {
                *slot = Some(guard);
                dir
            })
        }
    }
    .map_err(cache_error)?;
    let root = planned.resolved.root().to_path_buf();
    let init = InitRequest {
        root: root.to_string_lossy().into_owned(),
        runner: runner.name().to_owned(),
        config_path: planned.runner_config.clone(),
        run_dir: run_dir.dir.to_string_lossy().into_owned(),
        path_map: run_dir.path_map,
        options: init_options(
            runner,
            &root,
            &planned.plan.test_files,
            &planned.runner_projects,
        ),
    };
    let spawner = ProcessSpawner {
        runtime: runtime.path,
        companion,
        root,
        wire_version: manifest.wire_protocol_version,
        session_token_env: manifest.session_token_env.clone(),
    };
    let mut link = spawner.spawn().map_err(|failure| match failure {
        SpawnFailure::Integrity(message) => {
            mutation_error("FALLOW_MUTATION_COMPANION_INTEGRITY", message)
        }
        SpawnFailure::Fault(fault) => link_error("start", &fault),
    })?;
    let runner_timeout = runner_timeout.unwrap_or(DEFAULT_RUNNER_TIMEOUT);
    if let Err(error) = start(&mut link, init, runner.name(), runner_timeout) {
        link.shutdown();
        return Err(error);
    }
    Ok(link)
}

/// The reason of a verdict that needs one.
fn verdict_reason(verdict: MutationReplayVerdict, export: &str) -> Option<String> {
    match verdict {
        MutationReplayVerdict::NotCallable => Some(format!("the export `{export}` is not a function")),
        MutationReplayVerdict::Timeout => {
            Some("a call did not end before the call timeout".to_owned())
        }
        MutationReplayVerdict::Unstable => Some(
            "the calls of one side gave different results; a value that the replay does not fix (for example crypto random values or the network) can cause this".to_owned(),
        ),
        _ => None,
    }
}

/// The output of one replayed input, and whether a module load threw in a
/// call. The export did not run in such a call, so its result compares no
/// behavior. The output contract has no field for it.
pub(super) struct Replayed {
    pub output: MutationReplayOutput,
    pub load_failed: bool,
}

/// The output of a replay result that keeps the contract.
fn completed(
    input: &MutationReplayInput,
    export: String,
    result: ReplayResult,
    call_timeout: Duration,
) -> ProgrammaticResult<Replayed> {
    check_calls(&result.calls, CALLS_PER_SIDE).map_err(replay_error)?;
    let load_failed = result.calls.iter().any(|call| call.load_failed);
    let verdict = verdict(&result.calls);
    let mut output = without_calls(input, Some(export), verdict, String::new(), call_timeout)?;
    output.reason = verdict_reason(verdict, output.export.as_deref().unwrap_or_default());
    output.duration_ms = result.duration_ms;
    output.calls = result
        .calls
        .into_iter()
        .map(|call| MutationReplayCall {
            side: output_side(call.side),
            index: call.index,
            outcome: output_outcome(call.outcome),
            value: call.value,
            text: call.text,
        })
        .collect();
    Ok(Replayed {
        output,
        load_failed,
    })
}

/// Calls one export of a source file with one input on the original and on
/// one mutant, three times each, in turns, and gives the verdict. It runs
/// project code: the module of the file and each module that it imports.
///
/// Each call runs in its own worker with a fresh module instance, a clock
/// that starts at a fixed time and a fixed seed of `Math.random`. The whole
/// request has a wall limit. The
/// verdict is never `equivalent`: equal results give `no_witness_found`.
///
/// # Errors
///
/// Returns an error when the file does not give the mutant, the runtime or
/// the runner is missing, the runner has no replay, or the companion fails.
pub fn replay_mutation(
    options: &MutationReplayOptions,
) -> ProgrammaticResult<MutationReplayOutput> {
    let call_timeout = options.call_timeout.unwrap_or(DEFAULT_CALL_TIMEOUT);
    if call_timeout > MAX_CALL_TIMEOUT || call_timeout < Duration::from_millis(1) {
        return Err(mutation_error(
            "FALLOW_INVALID_MUTATION_OPTIONS",
            "the replay call timeout must be from 1ms to 10m",
        )
        .with_context("mutation.replay.callTimeout"));
    }
    let run_options = MutationRunOptions {
        analysis: options.analysis.clone(),
        scope: MutationRunScope::Paths(vec![options.file.clone().into()]),
        runtime: options.runtime.clone(),
        runner_config: options.runner_config.clone(),
        runner_projects: options.runner_projects.clone(),
        allow_dirty: true,
        ..MutationRunOptions::default()
    };
    let planned = plan_for(&run_options, guard_cache_dir)?;
    let source = read_source(planned.resolved.root(), &options.file)?;
    let unknown = MutationReplayInput {
        source: if options.args.is_some() {
            MutationReplayInputSource::Argument
        } else {
            MutationReplayInputSource::Recorded
        },
        input_id: None,
        args: options.args.clone().unwrap_or_default(),
    };
    let not_replayable = |export: Option<String>, reason: String| {
        without_calls(
            &unknown,
            export,
            MutationReplayVerdict::NotReplayable,
            reason,
            call_timeout,
        )
    };
    let empty_imports = std::collections::BTreeMap::new();
    let server_fn_imports = planned
        .plan
        .server_fn_imports
        .get(&options.file)
        .unwrap_or(&empty_imports);
    let Some(target) = find_target(&source, options, server_fn_imports)? else {
        return not_replayable(
            None,
            "a component file has no module exports to call".to_owned(),
        );
    };
    let export = match target.export {
        Ok(export) => export,
        Err(reason) => return not_replayable(None, reason),
    };
    let inputs = match input_list(&planned.cache_dir, options, &export) {
        Ok(inputs) => inputs,
        Err(reason) => return not_replayable(Some(export), reason),
    };
    let mut link = start_companion(&planned, options, &target.instrumented)?;
    let replay_target = ReplayTarget {
        file: &options.file,
        mutant_id: &options.mutant_id,
        export: &export,
    };
    let output = replay_inputs(&mut link, &replay_target, &inputs, call_timeout, false);
    link.shutdown();
    output
}

/// Replays `inputs` on an open companion, up to the first input that ends
/// the search, and gives the result with `inputs_checked` and the rule 3
/// reason of "no witness found". No clock ends the list early, so the
/// result depends only on the inputs and the verdict of each call.
///
/// With `reverted_change`, the mutant side is a base body spliced into the
/// head file. An input whose module load threw, or whose base body reads a
/// name that the head file removed, compares no behavior of the base
/// revision. Such an input is `unstable`, so it is no witness and the
/// search goes on to the next input.
pub(super) fn replay_inputs(
    link: &mut Box<dyn CompanionLink>,
    target: &ReplayTarget<'_>,
    inputs: &[MutationReplayInput],
    call_timeout: Duration,
    reverted_change: bool,
) -> ProgrammaticResult<MutationReplayOutput> {
    let mut outputs = Vec::new();
    for input in inputs {
        let Replayed {
            mut output,
            load_failed,
        } = replay_one(link, target, input, call_timeout)?;
        if reverted_change && let Some(reason) = splice_fault(&output, load_failed) {
            output.verdict = MutationReplayVerdict::Unstable;
            output.reason = Some(reason.to_owned());
        }
        let stop = ends_search(output.verdict);
        outputs.push(output);
        if stop {
            break;
        }
    }
    let checked = u32::try_from(outputs.len()).unwrap_or(u32::MAX);
    let mut output = pick_output(outputs).ok_or_else(|| replay_error("the replay has no input"))?;
    output.inputs_checked = checked;
    if output.verdict == MutationReplayVerdict::NoWitnessFound {
        output.reason = Some(no_witness_reason(&output));
    }
    Ok(output)
}

/// Why a `reverted-change` replay of one input compares no behavior of the
/// base revision, or `None` when it does.
pub(super) fn splice_fault(
    output: &MutationReplayOutput,
    load_failed: bool,
) -> Option<&'static str> {
    if load_failed {
        return Some("the module load threw, so the export did not run");
    }
    (output.verdict == MutationReplayVerdict::Witness
        && super::mutation_divergence::base_body_reads_a_removed_name(output))
    .then_some("the base body reads a name that the head file no longer declares")
}

/// True when the replay of the next input cannot change the result: a
/// witness, a call that hangs (the companion is gone), or an export that is
/// no function. An unstable input says nothing about the next input.
const fn ends_search(verdict: MutationReplayVerdict) -> bool {
    matches!(
        verdict,
        MutationReplayVerdict::Witness
            | MutationReplayVerdict::Timeout
            | MutationReplayVerdict::NotCallable
    )
}

/// The output of a replay of several inputs: the last one, unless it shows
/// no witness and an earlier input was unstable. An unstable input is then
/// the result, because it can hide a difference.
fn pick_output(outputs: Vec<MutationReplayOutput>) -> Option<MutationReplayOutput> {
    let unstable = outputs
        .iter()
        .position(|output| output.verdict == MutationReplayVerdict::Unstable);
    let last_is_plain = outputs
        .last()
        .is_some_and(|output| output.verdict == MutationReplayVerdict::NoWitnessFound);
    match (unstable, last_is_plain) {
        (Some(index), true) => outputs.into_iter().nth(index),
        _ => outputs.into_iter().last(),
    }
}

/// The wording of rule 3: the inputs, where they come from, and the calls.
fn no_witness_reason(output: &MutationReplayOutput) -> String {
    let inputs = output.inputs_checked;
    let noun = if inputs == 1 { "input" } else { "inputs" };
    let source = match output.input.source {
        MutationReplayInputSource::Argument => "--args",
        MutationReplayInputSource::Recorded => "recorded",
    };
    format!(
        "no witness found ({inputs} {noun}, {source}, {} calls of each side)",
        output.calls_per_side
    )
}

/// The inputs of the replay: the `--args` value, or the first recorded
/// inputs of the export. The error is the reason why none can run.
fn input_list(
    cache_dir: &Path,
    options: &MutationReplayOptions,
    export: &str,
) -> Result<Vec<MutationReplayInput>, String> {
    if let Some(args) = &options.args {
        return Ok(vec![MutationReplayInput {
            source: MutationReplayInputSource::Argument,
            input_id: None,
            args: args.clone(),
        }]);
    }
    recorded_inputs(cache_dir, &options.file, export, MAX_RECORDED_INPUTS)
}

/// Up to `limit` recorded inputs of `file#export` with their values, in
/// recording order. The error is the reason why none can run.
pub(super) fn recorded_inputs(
    cache_dir: &Path,
    file: &str,
    export: &str,
    limit: usize,
) -> Result<Vec<MutationReplayInput>, String> {
    let key = format!("{file}#{export}");
    let hint = "run `fallow mutation --record-args values` for this code, or pass --args";
    let Some(stored) = recorded_args::load(cache_dir, &key, recorded_args::now_secs()) else {
        return Err(format!(
            "no recorded input of `{export}` in the last 7 days; {hint}"
        ));
    };
    if stored.mode != RecordArgsMode::Values {
        return Err(format!(
            "the recording of `{export}` keeps argument types only; {hint}"
        ));
    }
    let inputs: Vec<MutationReplayInput> = stored
        .inputs
        .into_iter()
        .filter_map(|input| {
            Some(MutationReplayInput {
                source: MutationReplayInputSource::Recorded,
                input_id: Some(input.input_id),
                args: input.args?,
            })
        })
        .take(limit)
        .collect();
    if inputs.is_empty() {
        let reasons: Vec<String> = stored
            .not_replayable
            .iter()
            .map(|refusal| format!("{} ({})", refusal.reason, refusal.count))
            .collect();
        let detail = if reasons.is_empty() {
            "no call of the dry run reached it".to_owned()
        } else {
            format!("the calls were not replayable: {}", reasons.join(", "))
        };
        return Err(format!(
            "no recorded input of `{export}` can run: {detail}; {hint}"
        ));
    }
    Ok(inputs)
}

/// The mutant and the export of one replay.
pub(super) struct ReplayTarget<'a> {
    pub file: &'a str,
    pub mutant_id: &'a str,
    pub export: &'a str,
}

/// Replays one input on an open companion. A wall-limit timeout gives the
/// verdict `timeout`, and the companion is then gone.
pub(super) fn replay_one(
    link: &mut Box<dyn CompanionLink>,
    target: &ReplayTarget<'_>,
    input: &MutationReplayInput,
    call_timeout: Duration,
) -> ProgrammaticResult<Replayed> {
    let export = target.export;
    let request = ReplayRequest {
        file: target.file.to_owned(),
        export: export.to_owned(),
        mutant_id: target.mutant_id.to_owned(),
        args: input.args.clone(),
        calls: CALLS_PER_SIDE,
        call_timeout_ms: millis(call_timeout),
        clock_ms: REPLAY_CLOCK_MS,
        seed: REPLAY_SEED,
    };
    let wall_limit = wall_limit(call_timeout);
    let started = Instant::now();
    match link.request(&Request::Replay(request), wall_limit) {
        Ok(Response::Replay(result)) => completed(input, export.to_owned(), result, call_timeout),
        Ok(_) => Err(replay_error(
            "the companion answered replay with another response",
        )),
        Err(LinkFault::Timeout) => {
            let mut output = without_calls(
                input,
                Some(export.to_owned()),
                MutationReplayVerdict::Timeout,
                format!(
                    "the replay did not end in its wall limit of {}s; the module load, the original or the mutant can block the worker, and a longer --call-timeout gives more time",
                    wall_limit.as_secs()
                ),
                call_timeout,
            )?;
            output.duration_ms = millis(started.elapsed());
            Ok(Replayed {
                output,
                load_failed: false,
            })
        }
        Err(fault) => Err(link_error("replay", &fault)),
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests expect to keep the setup short")]
mod tests {
    use super::*;

    const TWINS: &str =
        "export const first = (a, b) => a + b;\nexport const second = (a, b) => a + b;\n";

    fn span_of_nth(source: &str, needle: &str, nth: usize) -> (u32, u32) {
        let start = source.match_indices(needle).nth(nth).expect("needle").0;
        let start = u32::try_from(start).expect("small");
        (start, start + u32::try_from(needle.len()).expect("small"))
    }

    /// The id that a run scoped to `span` gives the mutant of that span.
    fn scoped_id(span: (u32, u32)) -> String {
        let options = MutationOptions {
            operators: Operator::ALL.to_vec(),
            ranges: Some(vec![span]),
            record_exports: false,
            observe: false,
            ..MutationOptions::default()
        };
        let instrumented = fallow_engine::mutation::instrument_source(TWINS, "src/a.js", &options)
            .expect("layout")
            .expect("instrumented");
        instrumented
            .mutants
            .iter()
            .find(|mutant| mutant.span == span)
            .expect("the scoped mutant")
            .id
            .to_string()
    }

    #[test]
    fn a_mutant_id_that_a_twin_shares_replays_the_mutant_at_its_own_span() {
        let second = span_of_nth(TWINS, "a + b", 1);
        let options = MutationReplayOptions {
            file: "src/a.js".to_owned(),
            mutant_id: scoped_id(second),
            span: second,
            ..MutationReplayOptions::default()
        };
        let target = find_target(TWINS, &options, &std::collections::BTreeMap::new())
            .expect("no error")
            .expect("a target");
        assert_eq!(target.export.as_deref(), Ok("second"));
        assert!(target.instrumented.contains(&options.mutant_id));
    }

    #[test]
    fn the_wall_limit_leaves_room_for_the_per_call_limits_of_the_companion() {
        // The Vitest adapter gives each call its call timeout and 10 seconds
        // as the test timeout, and node:test gives it 5 seconds more. Each
        // call also starts a worker before its test timeout runs.
        const COMPANION_CALL_MARGIN: Duration = Duration::from_secs(10);
        for call_timeout in [
            Duration::from_millis(1),
            DEFAULT_CALL_TIMEOUT,
            MAX_CALL_TIMEOUT,
        ] {
            let calls = (call_timeout + COMPANION_CALL_MARGIN) * (2 * CALLS_PER_SIDE);
            assert!(wall_limit(call_timeout) >= calls + Duration::from_secs(60));
        }
    }

    fn output(verdict: MutationReplayVerdict, id: &str) -> MutationReplayOutput {
        let input = MutationReplayInput {
            source: MutationReplayInputSource::Recorded,
            input_id: Some(id.to_owned()),
            args: Vec::new(),
        };
        without_calls(
            &input,
            Some("f".to_owned()),
            verdict,
            String::new(),
            DEFAULT_CALL_TIMEOUT,
        )
        .expect("output")
    }

    #[test]
    fn an_unstable_input_does_not_end_the_search_and_stays_the_result_without_a_witness() {
        use MutationReplayVerdict::{NoWitnessFound, Unstable, Witness};
        assert!(!ends_search(Unstable));
        assert!(!ends_search(NoWitnessFound));
        assert!(ends_search(Witness));
        let picked = pick_output(vec![output(Unstable, "a"), output(Witness, "b")]).expect("one");
        assert_eq!(picked.verdict, Witness);
        let picked =
            pick_output(vec![output(Unstable, "a"), output(NoWitnessFound, "b")]).expect("one");
        assert_eq!(picked.verdict, Unstable);
        assert_eq!(picked.input.input_id.as_deref(), Some("a"));
    }

    /// A link that answers each request with one `error` response.
    struct RemoteErrorLink(crate::mutation::protocol::RemoteError);

    impl CompanionLink for RemoteErrorLink {
        fn request(&mut self, _: &Request, _: Duration) -> Result<Response, LinkFault> {
            Err(LinkFault::Remote(self.0.clone()))
        }

        fn shutdown(&mut self) {}
    }

    #[test]
    fn a_runner_version_refusal_at_init_is_an_unsupported_runner_with_the_install_step() {
        let message = "node:test of Node.js 22.22.0 is not supported; the supported range is >=22.23.0 <27.0.0";
        let mut link: Box<dyn CompanionLink> =
            Box::new(RemoteErrorLink(crate::mutation::protocol::RemoteError {
                code: "runner-version".to_owned(),
                message: message.to_owned(),
                retryable: false,
            }));
        let init = InitRequest {
            root: "/project".to_owned(),
            runner: "node-test".to_owned(),
            config_path: None,
            run_dir: "/cache/run".to_owned(),
            path_map: std::collections::BTreeMap::new(),
            options: crate::mutation::protocol::InitOptions::default(),
        };
        let error =
            start(&mut link, init, "node-test", Duration::from_secs(1)).expect_err("a refusal");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_RUNNER_UNSUPPORTED")
        );
        assert_eq!(error.message, message);
        assert_eq!(
            error.help.as_deref(),
            Some(
                "install node 22.23.0 or a later version below 27.0.0; a node 22.x release from 22.23.0 is in the range"
            )
        );
    }

    #[test]
    fn an_id_at_another_span_is_an_unknown_mutant() {
        let second = span_of_nth(TWINS, "a + b", 1);
        let options = MutationReplayOptions {
            file: "src/a.js".to_owned(),
            mutant_id: scoped_id(second),
            span: (0, 1),
            ..MutationReplayOptions::default()
        };
        let error = find_target(TWINS, &options, &std::collections::BTreeMap::new())
            .err()
            .expect("an error");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNKNOWN_MUTANT")
        );
    }

    #[test]
    fn replay_target_preserves_imported_server_fn_builder_chain() {
        let source = concat!(
            "import { base } from './base';\n",
            "export const echo = base().validator(z.string().trim()).handler(({ data }) => data);\n",
        );
        let server_fn_imports = std::collections::BTreeMap::from([(
            ("./base".to_owned(), "base".to_owned()),
            ServerFnBinding::Builder,
        )]);
        let trim_span = span_of_nth(source, ".trim()", 0);
        let scoped = fallow_engine::mutation::instrument_source(
            source,
            "src/echo.functions.ts",
            &MutationOptions {
                operators: vec![Operator::RemovedChainLink],
                ranges: Some(vec![trim_span]),
                server_fn_imports: server_fn_imports.clone(),
                ..MutationOptions::default()
            },
        )
        .expect("layout")
        .expect("instrumented");
        let mutant = scoped
            .mutants
            .iter()
            .find(|m| m.span == trim_span)
            .expect("trim mutant");
        let options = MutationReplayOptions {
            file: "src/echo.functions.ts".to_owned(),
            mutant_id: mutant.id.to_string(),
            span: trim_span,
            operator: Some(Operator::RemovedChainLink),
            ..MutationReplayOptions::default()
        };
        let target = find_target(source, &options, &server_fn_imports)
            .expect("no error")
            .expect("target");
        assert!(target.instrumented.contains(&options.mutant_id));
        assert!(
            target.instrumented.contains("base().validator("),
            "builder receiver must stay unswitched in replay:\n{}",
            target.instrumented
        );
        assert!(
            target
                .instrumented
                .contains(").handler(({ data }) => data);"),
            "handler link must stay unswitched in replay:\n{}",
            target.instrumented
        );
    }

    /// A link that answers each replay from its first argument: `1` makes the
    /// base body read a removed name, `2` gives two stable, different values.
    struct ScriptedLink;

    impl CompanionLink for ScriptedLink {
        fn request(&mut self, request: &Request, _: Duration) -> Result<Response, LinkFault> {
            use crate::mutation::protocol::{ReplayCall, ReplayOutcome, ReplaySide};
            let Request::Replay(replay) = request else {
                panic!("only replay requests");
            };
            let removed = replay.args.first() == Some(&serde_json::json!(1));
            let call = |side, index| {
                let (outcome, value) = match (side, removed) {
                    (ReplaySide::Original, _) => (ReplayOutcome::Returned, serde_json::json!(6)),
                    (ReplaySide::Mutant, true) => (
                        ReplayOutcome::Threw,
                        serde_json::json!({
                            "$replay": "error",
                            "name": "ReferenceError",
                            "message": "FACTOR is not defined",
                        }),
                    ),
                    (ReplaySide::Mutant, false) => (ReplayOutcome::Returned, serde_json::json!(4)),
                };
                ReplayCall {
                    side,
                    index,
                    outcome,
                    text: value.to_string(),
                    value,
                    load_failed: false,
                }
            };
            let calls = (1..=CALLS_PER_SIDE)
                .flat_map(|index| {
                    [
                        call(ReplaySide::Original, index),
                        call(ReplaySide::Mutant, index),
                    ]
                })
                .collect();
            Ok(Response::Replay(ReplayResult {
                calls,
                duration_ms: 0,
            }))
        }

        fn shutdown(&mut self) {}
    }

    #[test]
    fn a_reverted_change_search_passes_an_input_that_reads_a_removed_name() {
        let input = |id: &str, arg: i64| MutationReplayInput {
            source: MutationReplayInputSource::Recorded,
            input_id: Some(id.to_owned()),
            args: vec![serde_json::json!(arg)],
        };
        let inputs = [input("removed", 1), input("real", 2)];
        let target = ReplayTarget {
            file: "src/a.ts",
            mutant_id: "m1",
            export: "f",
        };
        let mut link: Box<dyn CompanionLink> = Box::new(ScriptedLink);
        let output = replay_inputs(&mut link, &target, &inputs, DEFAULT_CALL_TIMEOUT, true)
            .expect("the replay runs");
        assert_eq!(output.verdict, MutationReplayVerdict::Witness);
        assert_eq!(output.input.input_id.as_deref(), Some("real"));
        assert_eq!(output.inputs_checked, 2);

        let only_removed =
            replay_inputs(&mut link, &target, &inputs[..1], DEFAULT_CALL_TIMEOUT, true)
                .expect("the replay runs");
        assert_eq!(
            only_removed.verdict,
            MutationReplayVerdict::Unstable,
            "the throw of the base body in the head file is no witness"
        );

        let any_mutant = replay_inputs(&mut link, &target, &inputs, DEFAULT_CALL_TIMEOUT, false)
            .expect("the replay runs");
        assert_eq!(
            any_mutant.input.input_id.as_deref(),
            Some("removed"),
            "for another operator the throw of the mutant is a witness"
        );
    }
}
