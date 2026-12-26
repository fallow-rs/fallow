//! Wire types of the mutation runner protocol and the decoder of response
//! lines (`protocol.md` sections 3 and 4).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer};

/// The `options` of an `init` request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InitOptions {
    /// The test files of the adapter. Empty makes the adapter find its test
    /// files. The `bun-test` and `node-test` adapters leave out a listed file
    /// that does not exist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub test_files: Vec<String>,
    /// The test files of the static map, as root-relative paths. A runner
    /// that discovers its test files with glob patterns adds each file that
    /// its default patterns match outside a dot directory. The patterns do
    /// not match a path in a dot directory, such as `.github/`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_test_files: Vec<String>,
    /// Extra environment variables for the runner.
    pub env: BTreeMap<String, String>,
    /// The Node flags for each test process of the `node:test` runner. A
    /// flag with a value is two entries.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub node_args: Vec<String>,
    /// The names of the Vitest projects that the run uses. Empty uses each
    /// project.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// The root-relative files of the `path_map` whose copies have only the
    /// entry probes of a reach selection. The run reads no loaded path of
    /// them, so the Vitest adapter can serve their copies from its transform
    /// cache.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub probe_only_files: Vec<String>,
}

/// The body of an `init` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InitRequest {
    pub root: String,
    pub runner: String,
    pub config_path: Option<String>,
    pub run_dir: String,
    pub path_map: BTreeMap<String, String>,
    pub options: InitOptions,
}

/// The body of a `run` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunRequest {
    /// The mutant to activate. `None` sends `null`: a control run of the
    /// tests with no active mutant.
    pub mutant_id: Option<String>,
    pub test_ids: Vec<String>,
    pub timeout_ms: u64,
    /// The test CPU time in ms after which the companion ends a test that
    /// still evaluates instrumented code, and reports it as a timeout. It
    /// stops a synchronous endless loop that blocks the test worker before
    /// the watchdog fires. `None` sends no field: the run has no loop check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loop_budget_ms: Option<u64>,
    pub bail: bool,
    /// The worker mode that a `check_workers` request proved for these
    /// tests. `None` sends no field: each test file gets its own worker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker_mode: Option<RunWorkerMode>,
    /// Confirm a detection in a reused worker process in an isolated worker
    /// when the process already ran an earlier request, even for the same
    /// module set. Set when the check proved a strict superset of this run's
    /// test files, because repeating the subset alone was not checked.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub confirm_reused_kills: bool,
    /// What confirms a pass of a process of more than one test file.
    #[serde(flatten)]
    pub shared_pass: SharedPass,
}

/// What confirms a pass of a process of more than one test file with the
/// mutant active. An earlier file can leave global state that hides a kill in
/// a later file (issue #6280).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedPass {
    /// Nothing confirms it. Sends no field.
    Unconfirmed,
    /// The companion runs each of these files again in a process of its own,
    /// and these runs decide. Sends `isolate_passing_batches`. A runner that
    /// runs each file alone ignores it.
    IsolatedNow,
    /// A retry of the survivor runs each file alone. A companion that runs
    /// each file alone otherwise can then use one process for the files. Sends
    /// `share_process`.
    IsolatedInRetry,
}

impl Serialize for SharedPass {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let field = match self {
            Self::Unconfirmed => None,
            Self::IsolatedNow => Some("isolate_passing_batches"),
            Self::IsolatedInRetry => Some("share_process"),
        };
        serializer.collect_map(field.map(|name| (name, true)))
    }
}

/// The body of a `check_workers` request: run `test_ids` with no active
/// mutant in one shared worker, and give the worker mode that later runs of
/// these tests can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckWorkersRequest {
    pub test_ids: Vec<String>,
    /// The timeout of each test in one round of the check.
    pub timeout_ms: u64,
}

/// The body of a `replay` request (replay contract 1): call `export` of
/// `file` with `args` on the original and on `mutant_id`, `calls` times each,
/// in turns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayRequest {
    /// The root-relative source file. It must be in the `path_map`.
    pub file: String,
    pub export: String,
    pub mutant_id: String,
    /// The arguments in the replay encoding.
    pub args: Vec<serde_json::Value>,
    pub calls: u32,
    pub call_timeout_ms: u64,
    /// The fixed value of `Date.now()` in each call.
    pub clock_ms: i64,
    /// The seed of `Math.random` in each call.
    pub seed: i64,
}

/// One test of an `adopt` request: its id and the index entry that its
/// dry run gave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdoptedTest {
    pub test_id: String,
    pub index: serde_json::Value,
}

/// The body of an `adopt` request: the tests that the companion can run
/// without a dry run of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdoptRequest {
    pub tests: Vec<AdoptedTest>,
}

/// One request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Init(InitRequest),
    DryRun {
        test_files: Vec<String>,
    },
    /// Runs the dry-run test files again with the recorder on, and gives the
    /// recorded arguments of the wrapped exports. Its test results count for
    /// nothing.
    Record {
        test_files: Vec<String>,
    },
    /// Gives the companion index entries of tests from the dry run of
    /// another companion, so that it can run them with no dry run.
    Adopt(AdoptRequest),
    /// Decides the worker mode of later runs of a set of tests.
    CheckWorkers(CheckWorkersRequest),
    Run(RunRequest),
    /// Asks which of the test files only an unselected Vitest project lists.
    /// The scheduler sends it when `init` selects projects and the runner
    /// does not list some static test files.
    ListUnselected {
        test_files: Vec<String>,
    },
    Reload,
    Replay(ReplayRequest),
    Shutdown,
}

impl Request {
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Init(_) => "init",
            Self::DryRun { .. } => "dry_run",
            Self::Adopt(_) => "adopt",
            Self::CheckWorkers(_) => "check_workers",
            Self::Run(_) => "run",
            Self::ListUnselected { .. } => "list_unselected",
            Self::Reload => "reload",
            Self::Replay(_) => "replay",
            Self::Record { .. } => "record",
            Self::Shutdown => "shutdown",
        }
    }

    /// The response type that answers the request. `None` for `shutdown`.
    pub const fn response_type(&self) -> Option<&'static str> {
        match self {
            Self::Init(_) => Some("ready"),
            Self::DryRun { .. } => Some("dry_run_result"),
            Self::Adopt(_) => Some("adopted"),
            Self::CheckWorkers(_) => Some("workers_checked"),
            Self::Run(_) => Some("run_result"),
            Self::ListUnselected { .. } => Some("unselected_listed"),
            Self::Reload => Some("reloaded"),
            Self::Replay(_) => Some("replay_result"),
            Self::Record { .. } => Some("record_result"),
            Self::Shutdown => None,
        }
    }

    /// The JSON line of the request, with no line break.
    pub fn to_line(&self, version: u32, id: u64) -> String {
        let mut object = serde_json::Map::new();
        object.insert("v".to_owned(), version.into());
        object.insert("id".to_owned(), id.into());
        object.insert("type".to_owned(), self.type_name().into());
        let body = match self {
            Self::Init(body) => serde_json::to_value(body),
            Self::DryRun { test_files }
            | Self::Record { test_files }
            | Self::ListUnselected { test_files } => {
                Ok(serde_json::json!({ "test_files": test_files }))
            }
            Self::Adopt(body) => serde_json::to_value(body),
            Self::CheckWorkers(body) => serde_json::to_value(body),
            Self::Run(body) => serde_json::to_value(body),
            Self::Replay(body) => serde_json::to_value(body),
            Self::Reload | Self::Shutdown => Ok(serde_json::Value::Null),
        };
        if let Ok(serde_json::Value::Object(fields)) = body {
            object.extend(fields);
        }
        serde_json::Value::Object(object).to_string()
    }
}

/// The capabilities of an adapter. A flag that `ready` does not state is
/// false (fail-closed rule 4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The protocol defines separate fields for these values"
)]
pub struct Capabilities {
    pub per_test_attribution: bool,
    pub test_filter: bool,
    pub hot_switch: bool,
    pub bail: bool,
    pub fresh_modules_per_run: bool,
    pub batch_mutants: bool,
    /// The adapter answers a `replay` request.
    pub replay: bool,
    /// The adapter answers a `record` request.
    pub record: bool,
    /// The adapter answers an `adopt` request: a companion can run a test
    /// from the dry run of another companion of the same run.
    pub adopt: bool,
    /// The adapter answers a `check_workers` request and reads the
    /// `worker_mode` of a `run` request.
    pub worker_check: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Ready {
    pub runner_version: String,
    pub runtime_version: String,
    #[serde(default)]
    pub test_files: Vec<String>,
    #[serde(default)]
    pub capabilities: Capabilities,
    /// Facts of the runner setup, for example `typecheck-not-run`.
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestStatus {
    Pass,
    Fail,
    Skip,
    Todo,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DryTest {
    pub test_id: String,
    pub file: String,
    #[serde(default)]
    pub duration_ms: Option<f64>,
    pub status: TestStatus,
    /// How a failed test failed: `assertion`, `error` or `timeout`. An older
    /// companion leaves it out.
    #[serde(default)]
    pub failure_kind: Option<String>,
    /// The first error of a failed test, in the shape of
    /// [`RunTest::message`]. An older companion leaves it out.
    #[serde(default)]
    pub message: Option<String>,
    /// The entry of the test in the test index of the companion, opaque to
    /// the API. An `adopt` request gives it to another companion of the run.
    /// Only an adapter with the `adopt` capability sends it.
    #[serde(default)]
    pub index: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorOrigin {
    Module,
    Unhandled,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UnhandledError {
    #[serde(default)]
    pub origin: Option<ErrorOrigin>,
    pub message: String,
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DryRunResult {
    pub tests: Vec<DryTest>,
    #[serde(default)]
    pub hits: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub static_hits: Vec<String>,
    #[serde(default)]
    pub file_hits: Option<BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub unhandled_errors: Vec<UnhandledError>,
    #[serde(default)]
    pub unloaded_paths: Vec<String>,
    /// The setup time of each test file outside its tests, in milliseconds:
    /// module load and suite hooks such as `beforeAll` (section 8).
    #[serde(default)]
    pub file_setup_ms: BTreeMap<String, f64>,
    /// The ids of tests that share a full name with another test of the same
    /// file, in sorted order. The companion keeps the first id as it is and
    /// numbers the others (`name (2)`) in report order, so the evidence of
    /// these ids is not reliable. An older companion leaves it out.
    #[serde(default)]
    pub duplicate_test_ids: Vec<String>,
    /// The test files whose reach probes are not complete, in sorted order.
    /// A Node child process of such a file ended without its hits, for
    /// example after a signal. Reach selection keeps these files. An older
    /// companion leaves it out.
    #[serde(default)]
    pub incomplete_files: Vec<String>,
}

/// The body of an `adopted` response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Adopted {
    /// The count of tests that the companion added to its index.
    pub tests: usize,
}

/// The body of a `workers_checked` response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct WorkersChecked {
    /// The mode that later runs of the checked tests can use.
    pub worker_mode: RunWorkerMode,
}

/// The body of a `record_result` response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecordResult {
    #[serde(default)]
    pub recorded_args: Vec<RecordedFunction>,
    #[serde(default)]
    pub duration_ms: u64,
}

/// The arguments that a recording dry run gives for one exported function.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecordedFunction {
    /// `<root-relative file>#<export name>`.
    pub key: String,
    /// The distinct inputs, each an argument list in the replay encoding.
    #[serde(default)]
    pub inputs: Vec<Vec<serde_json::Value>>,
    /// The calls whose arguments cannot be replayed, by reason.
    #[serde(default)]
    pub not_replayable: Vec<RecordRefusal>,
}

/// The count of calls of one reason that a recording dry run did not keep.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecordRefusal {
    pub reason: String,
    pub count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Killed,
    Survived,
    Timeout,
    RuntimeError,
    HostFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchVisit {
    Visited,
    Absent,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RunTest {
    pub test_id: String,
    pub status: TestStatus,
    /// How a failed test failed: `assertion`, `error` or `timeout`. An older
    /// companion leaves it out.
    #[serde(default)]
    pub failure_kind: Option<String>,
    /// The first error of a failed test: its message and the stack frames
    /// of the project, bounded in size. An older companion leaves it out.
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RunResult {
    #[serde(default)]
    pub switch_visit: Option<SwitchVisit>,
    /// The mutant of the request. `None` for a control run.
    #[serde(default)]
    pub mutant_id: Option<String>,
    pub status: RunStatus,
    #[serde(default)]
    pub killed_by: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<f64>,
    pub tests_executed: usize,
    #[serde(default)]
    pub tests: Vec<RunTest>,
    #[serde(default)]
    pub unhandled_errors: Vec<UnhandledError>,
    /// True when the loop budget of the request decided a `timeout` status:
    /// the first failing test still evaluated instrumented code after the
    /// budget.
    #[serde(default)]
    pub loop_timeout: bool,
    /// How the companion used worker processes for the run. A runner that
    /// has one mode leaves it out.
    #[serde(default)]
    pub worker_mode: Option<RunWorkerMode>,
    /// Each individual runner execution when the companion repeated the run
    /// inside one request (for example an isolated confirmation run after a
    /// reused-worker kill). Empty when the request executed once.
    #[serde(default)]
    pub(super) worker_runs: Vec<WorkerRun>,
    /// True when a process of more than one test file passed and the status
    /// comes from the runs of each file alone that `isolate_passing_batches`
    /// asked for.
    #[serde(default)]
    pub isolated_after_pass: bool,
    /// True when a `survived` status comes from a process that
    /// `share_process` allowed. A run of each file alone must confirm it.
    #[serde(default)]
    pub shared_process: bool,
}

/// One runner execution inside a `run` request that repeated the tests.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub(super) struct WorkerRun {
    pub(super) worker_mode: RunWorkerMode,
    pub(super) duration_ms: f64,
}

impl RunResult {
    /// The longest individual execution duration in `worker_runs`, or `None`
    /// when the request executed once.
    pub(super) fn max_worker_run_ms(&self) -> Option<f64> {
        self.worker_runs
            .iter()
            .map(|run| run.duration_ms)
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .reduce(f64::max)
    }

    /// A survived `RunResult` with empty lists and no timing, for test fixtures.
    #[cfg(test)]
    pub(super) const fn empty() -> Self {
        Self {
            switch_visit: None,
            mutant_id: None,
            status: RunStatus::Survived,
            killed_by: None,
            duration_ms: None,
            tests_executed: 0,
            tests: Vec::new(),
            unhandled_errors: Vec::new(),
            loop_timeout: false,
            worker_mode: None,
            worker_runs: Vec::new(),
            isolated_after_pass: false,
            shared_process: false,
        }
    }
}

/// How a run used worker processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunWorkerMode {
    /// Each test file of the run had a new worker.
    Isolated,
    /// The test files of the run shared one new worker.
    Shared,
    /// The test files shared one worker process that an earlier run kept.
    Reused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadMethod {
    Invalidate,
    Noop,
    RestartRequired,
}

/// The body of an `unselected_listed` response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UnselectedListed {
    /// The requested test files that only an unselected project lists.
    pub test_files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Reloaded {
    pub method: ReloadMethod,
}

/// The body of an `error` response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

/// The side of one replay call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplaySide {
    Original,
    Mutant,
}

/// The outcome of one replay call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayOutcome {
    Returned,
    Threw,
    TimedOut,
    NotCallable,
}

/// One replay call record.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReplayCall {
    pub side: ReplaySide,
    pub index: u32,
    pub outcome: ReplayOutcome,
    /// The returned or thrown value in the replay encoding. `null` for a
    /// call that timed out.
    #[serde(default)]
    pub value: serde_json::Value,
    /// A short text of the value for people.
    #[serde(default)]
    pub text: String,
    /// True when the load of the module threw, so the export did not run.
    /// The outcome is then `threw`.
    #[serde(default)]
    pub load_failed: bool,
}

/// The body of a `replay_result` response.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReplayResult {
    pub calls: Vec<ReplayCall>,
    #[serde(default)]
    pub duration_ms: u64,
}

/// One per-file progress notification emitted by the companion during `dry_run`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DryRunProgress {
    /// The root-relative path of the completed test file.
    pub file: String,
    /// The 1-based count of completed test files in this `dry_run` request.
    pub completed: usize,
    /// The total count of test files in this `dry_run` request.
    pub total: usize,
}

/// One decoded response.
#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Ready(Ready),
    DryRun(DryRunResult),
    Adopted(Adopted),
    WorkersChecked(WorkersChecked),
    Run(RunResult),
    Reloaded(Reloaded),
    Replay(ReplayResult),
    Record(RecordResult),
    UnselectedListed(UnselectedListed),
}

/// One decoded protocol message for an open request: either the final
/// [`Response`] or an intermediate [`DryRunProgress`] notification.
#[derive(Debug, Clone, PartialEq)]
pub enum ResponseMessage {
    Final(Response),
    DryRunProgress(DryRunProgress),
}

/// Why a companion exchange failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkFault {
    /// The watchdog fired. The companion tree is killed.
    Timeout,
    /// The companion exited before its response.
    Exited { stderr_tail: String },
    /// A line broke a fail-closed rule. The companion is killed.
    Protocol(String),
    /// The companion answered with an `error` response.
    Remote(RemoteError),
    /// The companion could not start or its pipes failed.
    Io(String),
}

impl std::fmt::Display for LinkFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "the companion did not answer before the watchdog"),
            Self::Exited { .. } => write!(f, "the companion exited before its response"),
            Self::Protocol(message) => write!(f, "protocol violation: {message}"),
            Self::Remote(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Io(message) => write!(f, "{message}"),
        }
    }
}

impl LinkFault {
    /// The stderr tail of the fault, when the companion exited.
    pub fn stderr_tail(&self) -> Option<&str> {
        match self {
            Self::Exited { stderr_tail } if !stderr_tail.is_empty() => Some(stderr_tail),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct Header {
    v: serde_json::Value,
    id: serde_json::Value,
    #[serde(rename = "type")]
    kind: String,
}

/// Decodes one response or progress line for the open request with `id`.
///
/// Fail-closed rules of `protocol.md` section 4: a line that is not JSON, has
/// another `v`, an unknown or unexpected `type`, or another `id` is a
/// [`LinkFault::Protocol`]. An `error` response with the open `id` or a null
/// `id` is a [`LinkFault::Remote`]. A `dry_run_progress` message is accepted
/// only while awaiting `dry_run_result`, and must carry a non-empty `file`
/// with `1 <= completed <= total`.
pub fn decode_message(
    line: &str,
    version: u32,
    id: u64,
    expected_type: &str,
) -> Result<ResponseMessage, LinkFault> {
    let value: serde_json::Value = serde_json::from_str(line)
        .map_err(|error| LinkFault::Protocol(format!("a response line is not JSON: {error}")))?;
    let header = Header::deserialize(&value).map_err(|error| {
        LinkFault::Protocol(format!("a response line has no v, id or type: {error}"))
    })?;
    if header.v.as_u64() != Some(u64::from(version)) {
        return Err(LinkFault::Protocol(format!(
            "a response has protocol version {}, expected {version}",
            header.v
        )));
    }
    if header.kind == "error" {
        if !(header.id.is_null() || header.id.as_u64() == Some(id)) {
            return Err(LinkFault::Protocol(format!(
                "an error response has id {}, expected {id}",
                header.id
            )));
        }
        let error = value
            .get("error")
            .and_then(|error| RemoteError::deserialize(error).ok())
            .ok_or_else(|| LinkFault::Protocol("an error response has no error body".to_owned()))?;
        return Err(LinkFault::Remote(error));
    }
    if header.id.as_u64() != Some(id) {
        return Err(LinkFault::Protocol(format!(
            "a response has id {}, expected {id}",
            header.id
        )));
    }
    if header.kind == "dry_run_progress" && expected_type == "dry_run_result" {
        let progress: DryRunProgress = Deserialize::deserialize(&value).map_err(|error| {
            LinkFault::Protocol(format!(
                "a `dry_run_progress` notification does not parse: {error}"
            ))
        })?;
        if progress.file.is_empty()
            || progress.completed == 0
            || progress.completed > progress.total
        {
            return Err(LinkFault::Protocol(format!(
                "a `dry_run_progress` notification has invalid bounds: completed {} of {} for {:?}",
                progress.completed, progress.total, progress.file
            )));
        }
        return Ok(ResponseMessage::DryRunProgress(progress));
    }
    if header.kind != expected_type {
        return Err(LinkFault::Protocol(format!(
            "a response has type `{}`, expected `{expected_type}`",
            header.kind
        )));
    }
    let body = |error: serde_json::Error| {
        LinkFault::Protocol(format!(
            "a `{expected_type}` response does not parse: {error}"
        ))
    };
    let response = match expected_type {
        "ready" => Response::Ready(Deserialize::deserialize(&value).map_err(body)?),
        "dry_run_result" => Response::DryRun(Deserialize::deserialize(&value).map_err(body)?),
        "adopted" => Response::Adopted(Deserialize::deserialize(&value).map_err(body)?),
        "workers_checked" => {
            Response::WorkersChecked(Deserialize::deserialize(&value).map_err(body)?)
        }
        "run_result" => Response::Run(Deserialize::deserialize(&value).map_err(body)?),
        "reloaded" => Response::Reloaded(Deserialize::deserialize(&value).map_err(body)?),
        "replay_result" => Response::Replay(Deserialize::deserialize(&value).map_err(body)?),
        "record_result" => Response::Record(Deserialize::deserialize(&value).map_err(body)?),
        "unselected_listed" => {
            Response::UnselectedListed(Deserialize::deserialize(&value).map_err(body)?)
        }
        other => {
            return Err(LinkFault::Protocol(format!(
                "no response type `{other}` exists"
            )));
        }
    };
    Ok(ResponseMessage::Final(response))
}

/// Decodes one final response line for the open request with `id`.
#[cfg(test)]
fn decode_response(
    line: &str,
    version: u32,
    id: u64,
    expected_type: &str,
) -> Result<Response, LinkFault> {
    match decode_message(line, version, id, expected_type)? {
        ResponseMessage::Final(response) => Ok(response),
        ResponseMessage::DryRunProgress(_) => Err(LinkFault::Protocol(format!(
            "a response has type `dry_run_progress`, expected `{expected_type}`"
        ))),
    }
}

#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
#[cfg(test)]
mod tests {
    use super::*;

    const RUN_RESULT: &str = r#"{"v":1,"id":3,"type":"run_result","mutant_id":"m1","status":"killed","killed_by":"t::a","duration_ms":41,"tests_executed":1,"tests":[{"test_id":"t::a","status":"fail","failure_kind":"assertion"}]}"#;

    fn protocol_error(result: Result<Response, LinkFault>) -> String {
        match result {
            Err(LinkFault::Protocol(message)) => message,
            other => panic!("expected a protocol fault, got {other:?}"),
        }
    }

    #[test]
    fn a_replay_result_decodes_with_each_outcome() {
        let line = r#"{"v":1,"id":4,"type":"replay_result","duration_ms":12,"calls":[{"side":"original","index":1,"outcome":"returned","value":5,"text":"5"},{"side":"mutant","index":1,"outcome":"timed_out","value":null,"text":"timed out"}]}"#;
        let Response::Replay(result) = decode_response(line, 1, 4, "replay_result").unwrap() else {
            panic!("expected a replay result");
        };
        assert_eq!(result.calls.len(), 2);
        assert_eq!(result.calls[0].side, ReplaySide::Original);
        assert_eq!(result.calls[0].value, serde_json::json!(5));
        assert_eq!(result.calls[1].outcome, ReplayOutcome::TimedOut);
    }

    #[test]
    fn a_replay_request_line_has_every_field() {
        let request = Request::Replay(ReplayRequest {
            file: "src/a.ts".to_owned(),
            export: "add".to_owned(),
            mutant_id: "m1".to_owned(),
            args: vec![serde_json::json!(1)],
            calls: 3,
            call_timeout_ms: 2000,
            clock_ms: 1,
            seed: 2,
        });
        let line: serde_json::Value = serde_json::from_str(&request.to_line(1, 9)).unwrap();
        assert_eq!(line["type"], "replay");
        assert_eq!(line["export"], "add");
        assert_eq!(line["args"], serde_json::json!([1]));
        assert_eq!(request.response_type(), Some("replay_result"));
    }

    #[test]
    fn a_matching_run_result_decodes() {
        let Response::Run(result) = decode_response(RUN_RESULT, 1, 3, "run_result").unwrap() else {
            panic!("expected a run result");
        };
        assert_eq!(result.mutant_id.as_deref(), Some("m1"));
        assert_eq!(result.status, RunStatus::Killed);
        assert_eq!(result.killed_by.as_deref(), Some("t::a"));
        assert_eq!(result.tests_executed, 1);
        assert_eq!(result.tests[0].status, TestStatus::Fail);
        assert_eq!(result.tests[0].failure_kind.as_deref(), Some("assertion"));
        assert_eq!(
            result.tests[0].message, None,
            "an older companion sends no message"
        );
    }

    #[test]
    fn a_dry_run_result_keeps_the_error_of_a_failed_test_and_accepts_an_older_companion() {
        let line = r#"{"v":1,"id":2,"type":"dry_run_result","tests":[{"test_id":"t::a","file":"t","status":"fail","failure_kind":"assertion","message":"AssertionError: expected 1 to be 2\n    at t:3:5"},{"test_id":"t::b","file":"t","status":"fail"}]}"#;
        let Response::DryRun(result) = decode_response(line, 1, 2, "dry_run_result").unwrap()
        else {
            panic!("expected a dry run result");
        };
        assert_eq!(result.tests[0].failure_kind.as_deref(), Some("assertion"));
        assert_eq!(
            result.tests[0].message.as_deref(),
            Some("AssertionError: expected 1 to be 2\n    at t:3:5")
        );
        assert_eq!(
            (
                result.tests[1].failure_kind.as_deref(),
                result.tests[1].message.as_deref()
            ),
            (None, None),
            "an older companion sends no failure fields"
        );
    }

    #[test]
    fn a_run_result_keeps_the_error_of_a_failed_test() {
        let line = RUN_RESULT.replace(
            r#""failure_kind":"assertion""#,
            r#""failure_kind":"assertion","message":"AssertionError: expected 1 to be 2""#,
        );
        let Response::Run(result) = decode_response(&line, 1, 3, "run_result").unwrap() else {
            panic!("expected a run result");
        };
        assert_eq!(
            result.tests[0].message.as_deref(),
            Some("AssertionError: expected 1 to be 2")
        );
    }

    #[test]
    fn rule_2_a_line_that_is_not_json_is_a_protocol_fault() {
        let message = protocol_error(decode_response("vitest says hi", 1, 3, "run_result"));
        assert!(message.contains("not JSON"), "{message}");
    }

    #[test]
    fn rule_2_another_wire_version_is_a_protocol_fault() {
        let line = RUN_RESULT.replace(r#""v":1"#, r#""v":2"#);
        let message = protocol_error(decode_response(&line, 1, 3, "run_result"));
        assert!(message.contains("protocol version 2"), "{message}");
    }

    #[test]
    fn rule_2_an_unexpected_type_is_a_protocol_fault() {
        let line = RUN_RESULT.replace("run_result", "dry_run_result");
        let message = protocol_error(decode_response(&line, 1, 3, "run_result"));
        assert!(message.contains("type `dry_run_result`"), "{message}");
    }

    #[test]
    fn dry_run_progress_decodes_only_for_dry_run_with_valid_bounds() {
        let valid = r#"{"v":1,"id":2,"type":"dry_run_progress","file":"test/a.test.ts","completed":1,"total":3}"#;
        assert_eq!(
            decode_message(valid, 1, 2, "dry_run_result").unwrap(),
            ResponseMessage::DryRunProgress(DryRunProgress {
                file: "test/a.test.ts".to_owned(),
                completed: 1,
                total: 3,
            })
        );
        let wrong_request = decode_message(valid, 1, 2, "run_result").unwrap_err();
        assert!(
            matches!(wrong_request, LinkFault::Protocol(_)),
            "{wrong_request:?}"
        );
        for invalid in [
            r#"{"v":1,"id":2,"type":"dry_run_progress","file":"","completed":1,"total":3}"#,
            r#"{"v":1,"id":2,"type":"dry_run_progress","file":"a.test.ts","completed":0,"total":3}"#,
            r#"{"v":1,"id":2,"type":"dry_run_progress","file":"a.test.ts","completed":4,"total":3}"#,
        ] {
            let fault = decode_message(invalid, 1, 2, "dry_run_result").unwrap_err();
            assert!(
                matches!(fault, LinkFault::Protocol(_)),
                "{invalid}: {fault:?}"
            );
        }
    }

    #[test]
    fn rule_3_another_id_is_a_protocol_fault() {
        let message = protocol_error(decode_response(RUN_RESULT, 1, 4, "run_result"));
        assert!(message.contains("expected 4"), "{message}");
    }

    #[test]
    fn an_unknown_run_status_is_a_protocol_fault_not_a_survivor() {
        let line = RUN_RESULT.replace(r#""status":"killed""#, r#""status":"maybe""#);
        let message = protocol_error(decode_response(&line, 1, 3, "run_result"));
        assert!(message.contains("does not parse"), "{message}");
    }

    #[test]
    fn an_error_response_is_a_remote_fault_for_the_open_id_or_a_null_id() {
        for id in ["3", "null"] {
            let line = format!(
                r#"{{"v":1,"id":{id},"type":"error","error":{{"code":"runner-load-failed","message":"cannot import vitest/node","retryable":false}}}}"#
            );
            assert_eq!(
                decode_response(&line, 1, 3, "ready"),
                Err(LinkFault::Remote(RemoteError {
                    code: "runner-load-failed".to_owned(),
                    message: "cannot import vitest/node".to_owned(),
                    retryable: false,
                }))
            );
        }
        let other = r#"{"v":1,"id":9,"type":"error","error":{"code":"internal","message":"x","retryable":true}}"#;
        assert!(matches!(
            decode_response(other, 1, 3, "ready"),
            Err(LinkFault::Protocol(_))
        ));
    }

    #[test]
    fn rule_4_a_capability_that_ready_does_not_state_is_false() {
        let line = r#"{"v":1,"id":1,"type":"ready","runner_version":"5.0.4","runtime_version":"v24.20.0","test_files":["a.test.ts"],"capabilities":{"per_test_attribution":true,"hot_switch":true}}"#;
        let Response::Ready(ready) = decode_response(line, 1, 1, "ready").unwrap() else {
            panic!("expected ready");
        };
        assert!(ready.capabilities.per_test_attribution);
        assert!(ready.capabilities.hot_switch);
        assert!(!ready.capabilities.bail);
        assert!(!ready.capabilities.fresh_modules_per_run);
        assert!(!ready.capabilities.test_filter);
        assert!(ready.notes.is_empty(), "notes default to none");

        let line = r#"{"v":1,"id":1,"type":"ready","runner_version":"5.0.4","runtime_version":"v24.20.0","notes":["typecheck-not-run"]}"#;
        let Response::Ready(ready) = decode_response(line, 1, 1, "ready").unwrap() else {
            panic!("expected ready");
        };
        assert_eq!(ready.notes, vec!["typecheck-not-run".to_owned()]);
    }

    #[test]
    fn a_request_line_carries_version_id_type_and_the_body() {
        let line = Request::Run(RunRequest {
            mutant_id: Some("m1".to_owned()),
            test_ids: vec!["t::a".to_owned()],
            timeout_ms: 6500,
            loop_budget_ms: Some(650),
            bail: true,
            worker_mode: None,
            confirm_reused_kills: false,
            shared_pass: SharedPass::Unconfirmed,
        })
        .to_line(1, 3);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
            serde_json::json!({"v":1,"id":3,"type":"run","mutant_id":"m1","test_ids":["t::a"],"timeout_ms":6500,"loop_budget_ms":650,"bail":true})
        );
        let control = Request::Run(RunRequest {
            mutant_id: None,
            test_ids: vec!["t::a".to_owned()],
            timeout_ms: 6500,
            loop_budget_ms: None,
            bail: true,
            worker_mode: None,
            confirm_reused_kills: false,
            shared_pass: SharedPass::Unconfirmed,
        })
        .to_line(1, 4);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&control).unwrap(),
            serde_json::json!({"v":1,"id":4,"type":"run","mutant_id":null,"test_ids":["t::a"],"timeout_ms":6500,"bail":true})
        );
        for (shared_pass, fields) in [
            (SharedPass::Unconfirmed, serde_json::json!({})),
            (
                SharedPass::IsolatedNow,
                serde_json::json!({"isolate_passing_batches":true}),
            ),
            (
                SharedPass::IsolatedInRetry,
                serde_json::json!({"share_process":true}),
            ),
        ] {
            assert_eq!(serde_json::to_value(shared_pass).unwrap(), fields);
        }
        let shutdown = Request::Shutdown.to_line(1, 5);
        assert!(!shutdown.contains('\n'));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&shutdown).unwrap(),
            serde_json::json!({"v":1,"id":5,"type":"shutdown"})
        );
    }
}
