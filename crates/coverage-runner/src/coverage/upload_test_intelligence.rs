//! `fallow coverage upload-test-intelligence` - upload test timings, static
//! production reach, and optional mutation outcomes to Fallow Cloud.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_engine::module_graph::RetainedModuleGraph;
use fallow_engine::programmatic::{DeadCodeRetention, SessionDeadCode, run_dead_code};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::coverage::RunContext;
use crate::coverage::test_timings::{self, ParsedTestTiming};
use crate::coverage::upload_common::{
    self, UploadError, display_endpoint_url, format_count, to_posix_string,
};
use crate::report::colorize::Colorize as _;

const LOG_PREFIX: &str = "fallow coverage upload-test-intelligence";

/// Server batch and field limits enforced before upload.
const MAX_TEST_FILES: usize = 20_000;
const MAX_TOTAL_REACH_EDGES: usize = 200_000;
const MAX_TESTS_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_PATH_LEN: usize = 1024;
const MAX_DURATION_MS: f64 = 86_400_000.0;
const MAX_REACHED_FILES_PER_TEST: usize = 2_000;
const MAX_REACHED_FUNCTIONS_PER_TEST: usize = 5_000;
const MAX_FUNCTION_NAME_LEN: usize = 512;

/// Arguments for `fallow coverage upload-test-intelligence`.
#[derive(Clone, Default)]
pub struct UploadTestIntelligenceArgs {
    /// Path to CI test timing output (Vitest/Jest JSON, JUnit XML, or generic JSON).
    pub(crate) timings: PathBuf,
    /// Optional path to `fallow mutation --format json` output.
    pub(crate) mutation_report: Option<PathBuf>,
    /// Explicit API key. Overrides `$FALLOW_API_KEY`.
    pub(crate) api_key: Option<String>,
    /// Explicit API endpoint base. Overrides `$FALLOW_API_URL`.
    pub(crate) api_endpoint: Option<String>,
    /// Explicit repository identifier (`owner/repo`).
    pub(crate) repo: Option<String>,
    /// Explicit git commit SHA. Defaults to `git rev-parse HEAD`.
    pub(crate) commit_sha: Option<String>,
    /// Proceed even when the working tree has uncommitted changes.
    pub(crate) allow_dirty: bool,
    /// Print what would be uploaded without making any network request.
    pub(crate) dry_run: bool,
    /// Report transient transport and server errors as warnings and exit 0.
    pub(crate) ignore_upload_errors: bool,
}

impl fmt::Debug for UploadTestIntelligenceArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadTestIntelligenceArgs")
            .field("timings", &self.timings)
            .field("mutation_report", &self.mutation_report)
            .field("api_key", &self.api_key.as_ref().map(|_| "***"))
            .field("api_endpoint", &self.api_endpoint)
            .field("repo", &self.repo)
            .field("commit_sha", &self.commit_sha)
            .field("allow_dirty", &self.allow_dirty)
            .field("dry_run", &self.dry_run)
            .field("ignore_upload_errors", &self.ignore_upload_errors)
            .finish()
    }
}

/// Wire payload entry for one test file.
#[derive(Debug, Clone, Serialize, PartialEq)]
struct TestIntelligenceEntry {
    #[serde(rename = "testFile")]
    test_file: String,
    #[serde(rename = "durationMs")]
    duration_ms: f64,
    #[serde(rename = "testCount", skip_serializing_if = "Option::is_none")]
    test_count: Option<u64>,
    #[serde(rename = "reachedProductionFiles")]
    reached_production_files: Vec<String>,
    #[serde(
        rename = "reachedProductionFunctions",
        skip_serializing_if = "Option::is_none"
    )]
    reached_production_functions: Option<Vec<String>>,
    #[serde(rename = "mutantsKilled", skip_serializing_if = "Option::is_none")]
    mutants_killed: Option<u64>,
    #[serde(rename = "mutantsSurvived", skip_serializing_if = "Option::is_none")]
    mutants_survived: Option<u64>,
    #[serde(rename = "mutantsTotal", skip_serializing_if = "Option::is_none")]
    mutants_total: Option<u64>,
}

#[derive(Debug, Serialize)]
struct TestIntelligenceRequest<'a> {
    #[serde(rename = "gitSha")]
    git_sha: &'a str,
    tests: &'a [TestIntelligenceEntry],
}

#[derive(Debug, Deserialize, Serialize)]
struct TestIntelligenceResponseData {
    #[serde(rename = "gitSha")]
    git_sha: String,
    #[serde(rename = "testCount")]
    test_count: u64,
    #[serde(rename = "totalDurationMs")]
    total_duration_ms: f64,
}

#[derive(Debug, Deserialize, Serialize)]
struct TestIntelligenceResponseEnvelope {
    data: TestIntelligenceResponseData,
}

/// Dispatch `fallow coverage upload-test-intelligence`.
pub(super) fn run(args: &UploadTestIntelligenceArgs, ctx: &RunContext<'_>) -> ExitCode {
    match run_inner(args, ctx, &|| ctx.upload_test_intelligence_run()) {
        Ok(code) => code,
        Err(err) => err.into_exit(LOG_PREFIX, args.ignore_upload_errors),
    }
}

fn run_inner(
    args: &UploadTestIntelligenceArgs,
    ctx: &RunContext<'_>,
    resolve: upload_common::UploadRun<'_>,
) -> Result<ExitCode, UploadError> {
    let repo = resolve_repo_id(args.repo.as_deref(), ctx.root).map_err(UploadError::Validation)?;
    let git_sha = upload_common::resolve_git_sha(args.commit_sha.as_deref(), ctx.root)
        .map_err(UploadError::Validation)?;
    let endpoint_override = args
        .api_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    upload_common::enforce_clean_worktree(
        LOG_PREFIX,
        "upload-test-intelligence",
        "the test reach graph comes",
        upload_common::WorktreeFlags {
            dry_run: args.dry_run,
            allow_dirty: args.allow_dirty,
            explicit_git_sha: args.commit_sha.is_some(),
        },
        ctx.root,
    )?;

    let run = resolve().map_err(UploadError::Validation)?;
    let (config, graph) = build_static_graph(&run)?;
    let known_files = fallow_engine::test_reach::graph_module_paths(&config, &graph);

    let parsed_timings = test_timings::parse_timings_file(&args.timings, ctx.root, &known_files)
        .map_err(UploadError::Validation)?;
    warn_unresolved_junit_entries(parsed_timings.unresolved_junit_entries);
    let timings = parsed_timings.entries;
    if timings.is_empty() {
        return Err(UploadError::Validation(
            "timings file contains no test entries; refusing to overwrite test intelligence with an empty report"
                .to_owned(),
        ));
    }

    let test_files: Vec<String> = timings.iter().map(|t| t.test_file.clone()).collect();
    let reach_map =
        fallow_engine::test_reach::compute_reached_production_files(&config, &graph, &test_files);

    let mutation_index = match args.mutation_report.as_deref() {
        Some(path) => {
            let idx = load_mutation_index(path, ctx.root)?;
            if idx.by_test_file.is_empty() {
                errln!(
                    "{LOG_PREFIX}: {}: mutation report contained no complete kill-matrix records; uploading without mutation scores (run `fallow mutation --kill-matrix --format json` to include per-test mutation data)",
                    "warning".yellow().bold(),
                );
            }
            Some(idx)
        }
        None => None,
    };

    let (entries, unmatched) = build_entries(timings, &reach_map, mutation_index.as_ref());
    warn_unmatched_timings(&unmatched);
    if entries.is_empty() {
        return Err(UploadError::Validation(format!(
            "none of the {} test files in the timings report matched the static module graph. \
             Check that paths are repo-relative to {} and not excluded by ignore rules.",
            unmatched.len(),
            ctx.root.display()
        )));
    }
    validate_entries(&entries)?;

    let payload = TestIntelligenceRequest {
        git_sha: &git_sha,
        tests: &entries,
    };

    if args.dry_run {
        return Ok(emit_dry_run(
            ctx,
            &repo,
            &git_sha,
            endpoint_override,
            &payload,
        ));
    }

    let api_key =
        upload_common::resolve_api_key(args.api_key.as_deref()).map_err(UploadError::Validation)?;
    let response = upload(&repo, endpoint_override, &api_key, &payload, ctx.output)?;
    if matches!(ctx.output, OutputFormat::Json) {
        return Ok(crate::report::emit_report_json(
            serde_json::to_value(&response)
                .map_err(|err| UploadError::ServerError(format!("serialize response: {err}")))?,
            "test intelligence upload JSON",
            ctx.json_style,
        ));
    }
    Ok(ExitCode::SUCCESS)
}

fn warn_unresolved_junit_entries(count: usize) {
    if count == 0 {
        return;
    }
    let noun = if count == 1 { "entry" } else { "entries" };
    errln!(
        "{LOG_PREFIX}: {}: skipped {} JUnit {noun} without a resolvable file path (enable file attributes in your JUnit reporter, such as `addFileAttribute: \"true\"`)",
        "warning".yellow().bold(),
        format_count(count),
    );
}

fn warn_unmatched_timings(unmatched: &[String]) {
    if unmatched.is_empty() {
        return;
    }
    let noun = if unmatched.len() == 1 {
        "entry"
    } else {
        "entries"
    };
    let sample = unmatched
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    errln!(
        "{LOG_PREFIX}: {}: skipped {} timing {noun} not found in the static module graph (e.g. {sample})",
        "warning".yellow().bold(),
        format_count(unmatched.len()),
    );
}

fn resolve_repo_id(explicit: Option<&str>, root: &Path) -> Result<String, String> {
    if explicit.is_some() {
        return upload_common::resolve_project_id(explicit, root);
    }
    if let Ok(fallow_repo) = std::env::var("FALLOW_REPO") {
        let trimmed = fallow_repo.trim();
        if !trimmed.is_empty() {
            return upload_common::resolve_project_id(Some(trimmed), root);
        }
    }
    upload_common::resolve_project_id(None, root)
}

fn build_static_graph(
    run: &fallow_engine::resolved_run::ResolvedRun,
) -> Result<(ResolvedConfig, RetainedModuleGraph), UploadError> {
    let dead_code = upload_common::dead_code(run)?;
    let config = dead_code.config().clone();
    let session = dead_code.open_session();
    let artifacts = run_dead_code(SessionDeadCode {
        session: &session,
        retention: DeadCodeRetention::Graph,
    })
    .map_err(|err| UploadError::Validation(format!("static graph analysis failed: {err}")))?;
    let Some(graph) = artifacts.graph else {
        return Err(UploadError::Validation(
            "static analysis did not retain the module graph".to_owned(),
        ));
    };
    Ok((config, graph))
}

/// Aggregated mutation outcomes for a single test file from complete kill-matrix records.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct MutationCounts {
    killed: u64,
    survived: u64,
    total: u64,
}

/// Indexed mutation outcomes keyed by test file from complete kill-matrix mutants only.
#[derive(Debug, Default)]
struct MutationIndex {
    by_test_file: FxHashMap<String, MutationCounts>,
}

#[derive(Debug, Deserialize)]
struct RawMutationKillMatrix {
    #[serde(default)]
    target_mode: Option<serde_json::Value>,
    #[serde(default)]
    targets: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RawMutationReport {
    #[serde(default)]
    kill_matrix: Option<RawMutationKillMatrix>,
    mutants: Vec<RawMutant>,
}

#[derive(Debug, Deserialize)]
struct RawMutant {
    status: String,
    #[serde(default)]
    killed_by: Option<String>,
    #[serde(default)]
    killing_tests: Vec<String>,
    #[serde(default)]
    covering_tests: Vec<String>,
    #[serde(default)]
    kill_matrix_complete: bool,
}

fn load_mutation_index(path: &Path, root: &Path) -> Result<MutationIndex, UploadError> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        UploadError::Validation(format!(
            "failed to read mutation report {}: {err}",
            path.display()
        ))
    })?;
    parse_mutation_index(&raw, root).map_err(UploadError::Validation)
}

fn parse_mutation_index(content: &str, root: &Path) -> Result<MutationIndex, String> {
    let report: RawMutationReport = serde_json::from_str(content)
        .map_err(|err| format!("failed to parse mutation report JSON: {err}"))?;
    if report
        .kill_matrix
        .as_ref()
        .is_some_and(|km| km.target_mode.is_some() || km.targets.is_some())
    {
        return Err(
            "mutation report was generated in target mode (`--kill-matrix-for`), where \
             non-target covering tests stop on first kill and cannot be attributed accurately. \
             Re-run `fallow mutation --kill-matrix --format json` without `--kill-matrix-for`."
                .to_owned(),
        );
    }
    let mut index = MutationIndex::default();

    for mutant in &report.mutants {
        if !mutant.kill_matrix_complete {
            continue;
        }
        if !matches!(mutant.status.as_str(), "killed" | "survived") {
            continue;
        }
        record_direct_test_attribution(mutant, root, &mut index.by_test_file);
    }

    Ok(index)
}

fn record_direct_test_attribution(
    mutant: &RawMutant,
    root: &Path,
    by_test_file: &mut FxHashMap<String, MutationCounts>,
) {
    let killers = collect_test_files(
        mutant.killed_by.iter().chain(mutant.killing_tests.iter()),
        root,
    );
    let mut covered = collect_test_files(mutant.covering_tests.iter(), root);
    covered.extend(killers.iter().cloned());

    for test_file in covered {
        let counts = by_test_file.entry(test_file.clone()).or_default();
        counts.total += 1;
        if killers.contains(&test_file) {
            counts.killed += 1;
        } else {
            counts.survived += 1;
        }
    }
}

fn collect_test_files<'a>(
    ids: impl IntoIterator<Item = &'a String>,
    root: &Path,
) -> FxHashSet<String> {
    ids.into_iter()
        .filter_map(|id| extract_test_file_from_id(id, root))
        .collect()
}

/// Extract a repo-relative test file path from a mutation runner test ID such
/// as `src/foo.test.ts::suite > test name` or `src/foo.test.ts > test name`.
fn extract_test_file_from_id(test_id: &str, root: &Path) -> Option<String> {
    let trimmed = test_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = trimmed
        .split_once("::")
        .map(|(head, _)| head)
        .or_else(|| trimmed.split_once(" > ").map(|(head, _)| head))
        .unwrap_or(trimmed)
        .trim();
    if candidate.is_empty() {
        return None;
    }
    Some(normalize_repo_path(candidate, root))
}

fn normalize_repo_path(raw: &str, root: &Path) -> String {
    let normalized = test_timings::normalize_test_path(raw, root);
    to_posix_string(Path::new(&normalized))
}

fn build_entries(
    timings: Vec<ParsedTestTiming>,
    reach_map: &FxHashMap<String, Vec<String>>,
    mutation_index: Option<&MutationIndex>,
) -> (Vec<TestIntelligenceEntry>, Vec<String>) {
    let mut entries = Vec::with_capacity(timings.len());
    let mut unmatched = Vec::new();

    for timing in timings {
        let Some(reached) = reach_map.get(&timing.test_file) else {
            unmatched.push(timing.test_file);
            continue;
        };
        let mutation_counts = mutation_index
            .and_then(|idx| idx.by_test_file.get(&timing.test_file).copied())
            .filter(|counts| counts.total > 0);
        entries.push(TestIntelligenceEntry {
            test_file: timing.test_file,
            duration_ms: timing.duration_ms,
            test_count: timing.test_count,
            reached_production_files: reached.clone(),
            reached_production_functions: timing.reached_production_functions,
            mutants_killed: mutation_counts.map(|c| c.killed),
            mutants_survived: mutation_counts.map(|c| c.survived),
            mutants_total: mutation_counts.map(|c| c.total),
        });
    }

    (entries, unmatched)
}

fn validate_entries(entries: &[TestIntelligenceEntry]) -> Result<(), UploadError> {
    if entries.len() > MAX_TEST_FILES {
        return Err(UploadError::PayloadTooLarge(format!(
            "test intelligence has {} test files, exceeds the server limit of {MAX_TEST_FILES}",
            entries.len()
        )));
    }

    let mut seen_files: FxHashSet<&str> = FxHashSet::default();
    let mut total_reach_edges: usize = 0;

    for entry in entries {
        validate_single_entry(entry, &mut seen_files)?;
        total_reach_edges = total_reach_edges
            .saturating_add(entry.reached_production_files.len())
            .saturating_add(
                entry
                    .reached_production_functions
                    .as_ref()
                    .map_or(0, Vec::len),
            );
    }

    if total_reach_edges > MAX_TOTAL_REACH_EDGES {
        return Err(UploadError::PayloadTooLarge(format!(
            "test intelligence has {total_reach_edges} total reach edges, exceeds the server limit of {MAX_TOTAL_REACH_EDGES}"
        )));
    }

    let serialized_bytes = serde_json::to_vec(entries)
        .map_err(|err| UploadError::Validation(format!("failed to serialize tests: {err}")))?
        .len();
    if serialized_bytes > MAX_TESTS_JSON_BYTES {
        return Err(UploadError::PayloadTooLarge(format!(
            "serialized tests JSON is {serialized_bytes} bytes, exceeds the server limit of {MAX_TESTS_JSON_BYTES} bytes"
        )));
    }

    Ok(())
}

fn validate_single_entry<'a>(
    entry: &'a TestIntelligenceEntry,
    seen_files: &mut FxHashSet<&'a str>,
) -> Result<(), UploadError> {
    validate_clean_string(&entry.test_file, MAX_PATH_LEN, "testFile")?;
    if !seen_files.insert(&entry.test_file) {
        return Err(UploadError::Validation(format!(
            "duplicate testFile in upload: {}",
            entry.test_file
        )));
    }
    if !entry.duration_ms.is_finite()
        || entry.duration_ms < 0.0
        || entry.duration_ms > MAX_DURATION_MS
    {
        return Err(UploadError::Validation(format!(
            "durationMs for {} must be between 0 and {MAX_DURATION_MS}, got {}",
            entry.test_file, entry.duration_ms
        )));
    }
    validate_reached_files(entry)?;
    validate_reached_functions(entry)?;
    validate_mutation_fields(entry)?;
    Ok(())
}

fn validate_reached_files(entry: &TestIntelligenceEntry) -> Result<(), UploadError> {
    if entry.reached_production_files.len() > MAX_REACHED_FILES_PER_TEST {
        return Err(UploadError::PayloadTooLarge(format!(
            "{} reaches {} production files, exceeds the per-test limit of {MAX_REACHED_FILES_PER_TEST}",
            entry.test_file,
            entry.reached_production_files.len()
        )));
    }
    for path in &entry.reached_production_files {
        validate_clean_string(path, MAX_PATH_LEN, "reachedProductionFiles entry")?;
    }
    Ok(())
}

fn validate_reached_functions(entry: &TestIntelligenceEntry) -> Result<(), UploadError> {
    let Some(funcs) = entry.reached_production_functions.as_ref() else {
        return Ok(());
    };
    if funcs.len() > MAX_REACHED_FUNCTIONS_PER_TEST {
        return Err(UploadError::PayloadTooLarge(format!(
            "{} reaches {} production functions, exceeds the per-test limit of {MAX_REACHED_FUNCTIONS_PER_TEST}",
            entry.test_file,
            funcs.len()
        )));
    }
    for func in funcs {
        validate_clean_string(
            func,
            MAX_FUNCTION_NAME_LEN,
            "reachedProductionFunctions entry",
        )?;
    }
    Ok(())
}

fn validate_clean_string(value: &str, max_len: usize, label: &str) -> Result<(), UploadError> {
    let char_len = value.chars().count();
    if char_len == 0 || char_len > max_len {
        return Err(UploadError::Validation(format!(
            "{label} must be 1..={max_len} chars, got length {char_len}"
        )));
    }
    if value.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(UploadError::Validation(format!(
            "{label} contains control characters"
        )));
    }
    Ok(())
}

fn validate_mutation_fields(entry: &TestIntelligenceEntry) -> Result<(), UploadError> {
    if let (Some(killed), Some(survived), Some(total)) = (
        entry.mutants_killed,
        entry.mutants_survived,
        entry.mutants_total,
    ) && killed.saturating_add(survived) > total
    {
        return Err(UploadError::Validation(format!(
            "mutation counts for {} are invalid: killed ({killed}) + survived ({survived}) > total ({total})",
            entry.test_file
        )));
    }
    Ok(())
}

fn upload(
    repo: &str,
    endpoint_override: Option<&str>,
    api_key: &str,
    payload: &TestIntelligenceRequest<'_>,
    output: OutputFormat,
) -> Result<TestIntelligenceResponseEnvelope, UploadError> {
    let url = upload_common::endpoint_url(endpoint_override, repo, "test-intelligence");
    if !matches!(output, OutputFormat::Json) {
        fallow_output::stdoutln!(
            "{LOG_PREFIX}: uploading {} tests for {repo} @ {}",
            format_count(payload.tests.len()),
            payload.git_sha,
        );
    }

    let response: TestIntelligenceResponseEnvelope = upload_common::upload(
        upload_common::UploadKind::TestIntelligence,
        &url,
        api_key,
        payload,
        None,
        classify_upload_error,
    )?;

    if !matches!(output, OutputFormat::Json) {
        let count = usize::try_from(response.data.test_count).unwrap_or(usize::MAX);
        fallow_output::stdoutln!(
            "{LOG_PREFIX}: {} · {} tests stored ({:.1} ms total) @ {}",
            "ok".green().bold(),
            format_count(count),
            response.data.total_duration_ms,
            response.data.git_sha,
        );
        fallow_output::stdoutln!(
            "  -> Test intelligence stored. View the dashboard: {}",
            upload_common::dashboard_repo_url(repo)
        );
    }
    Ok(response)
}

fn classify_upload_error(
    status: u16,
    _code: Option<&str>,
    message: String,
) -> Result<(), UploadError> {
    match status {
        413 => Err(UploadError::PayloadTooLarge(message)),
        400 => Err(UploadError::Validation(message)),
        401 | 403 => Err(UploadError::AuthRejected(message)),
        _ if upload_common::is_transient_status(status) => Err(UploadError::ServerError(message)),
        _ => Err(UploadError::Validation(message)),
    }
}

fn emit_dry_run(
    ctx: &RunContext<'_>,
    repo: &str,
    git_sha: &str,
    endpoint_override: Option<&str>,
    payload: &TestIntelligenceRequest<'_>,
) -> ExitCode {
    if matches!(ctx.output, OutputFormat::Json) {
        return match serde_json::to_value(payload) {
            Ok(val) => crate::report::emit_report_json(
                val,
                "test intelligence dry-run JSON",
                ctx.json_style,
            ),
            Err(err) => {
                errln!(
                    "{LOG_PREFIX}: {}: failed to serialize JSON: {err}",
                    "error".red().bold()
                );
                ExitCode::from(10)
            }
        };
    }

    let decoded_url = display_endpoint_url(endpoint_override, repo, "test-intelligence");
    let total_duration_ms: f64 = payload.tests.iter().map(|t| t.duration_ms).sum();
    let total_reach: usize = payload
        .tests
        .iter()
        .map(|t| t.reached_production_files.len())
        .sum();
    let with_mutation = payload
        .tests
        .iter()
        .filter(|t| t.mutants_total.is_some())
        .count();

    fallow_output::stdoutln!("{LOG_PREFIX} {}", "(dry run)".bright_black());
    fallow_output::stdoutln!("  repo:           {repo}");
    fallow_output::stdoutln!("  git-sha:        {git_sha}");
    fallow_output::stdoutln!("  tests:          {}", format_count(payload.tests.len()));
    fallow_output::stdoutln!("  total-duration: {total_duration_ms:.1} ms");
    fallow_output::stdoutln!("  reach-edges:    {}", format_count(total_reach));
    fallow_output::stdoutln!("  with-mutation:  {}", format_count(with_mutation));
    fallow_output::stdoutln!("  endpoint:       {decoded_url}");
    fallow_output::stdoutln!("");

    let shown = payload.tests.len().min(5);
    fallow_output::stdoutln!(
        "first {shown} of {} tests:",
        format_count(payload.tests.len())
    );
    for entry in payload.tests.iter().take(shown) {
        fallow_output::stdoutln!(
            "  {}  {:.1} ms  ({} prod files)",
            entry.test_file,
            entry.duration_ms,
            entry.reached_production_files.len()
        );
    }
    if payload.tests.len() > shown {
        fallow_output::stdoutln!(
            "  ... and {} more",
            format_count(payload.tests.len().saturating_sub(shown))
        );
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry(test_file: &str, duration_ms: f64) -> TestIntelligenceEntry {
        TestIntelligenceEntry {
            test_file: test_file.to_owned(),
            duration_ms,
            test_count: Some(3),
            reached_production_files: vec!["src/a.ts".to_owned()],
            reached_production_functions: None,
            mutants_killed: None,
            mutants_survived: None,
            mutants_total: None,
        }
    }

    #[test]
    fn debug_masks_api_key() {
        let args = UploadTestIntelligenceArgs {
            api_key: Some("fallow_live_super_secret".to_owned()),
            ..UploadTestIntelligenceArgs::default()
        };
        let rendered = format!("{args:?}");
        assert!(!rendered.contains("fallow_live_super_secret"));
        assert!(rendered.contains("api_key: Some(\"***\")"));
    }

    #[test]
    fn mutation_join_requires_complete_kill_matrix_and_skips_timeouts_and_incomplete() {
        let root = Path::new("/repo");
        let report_json = r#"{
            "mutants": [
                {
                    "status": "killed",
                    "killed_by": "src/complete.test.ts::adds numbers",
                    "killing_tests": ["src/complete.test.ts::adds numbers"],
                    "covering_tests": ["src/complete.test.ts::adds numbers", "src/other.test.ts::slow"],
                    "kill_matrix_complete": true
                },
                {
                    "status": "survived",
                    "killing_tests": [],
                    "covering_tests": ["src/complete.test.ts::adds numbers"],
                    "kill_matrix_complete": true
                },
                {
                    "status": "killed",
                    "killed_by": "src/incomplete.test.ts::fast",
                    "killing_tests": ["src/incomplete.test.ts::fast"],
                    "covering_tests": ["src/incomplete.test.ts::fast", "src/incomplete_slow.test.ts::slow"],
                    "kill_matrix_complete": false
                },
                {
                    "status": "timeout",
                    "killing_tests": [],
                    "covering_tests": ["src/timeout.test.ts::hangs"],
                    "kill_matrix_complete": true
                }
            ]
        }"#;
        let idx = parse_mutation_index(report_json, root).expect("parse mutation report");

        let timings = vec![
            ParsedTestTiming {
                test_file: "src/complete.test.ts".to_owned(),
                duration_ms: 100.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
            ParsedTestTiming {
                test_file: "src/other.test.ts".to_owned(),
                duration_ms: 200.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
            ParsedTestTiming {
                test_file: "src/incomplete.test.ts".to_owned(),
                duration_ms: 50.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
            ParsedTestTiming {
                test_file: "src/timeout.test.ts".to_owned(),
                duration_ms: 500.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
        ];
        let mut reach_map = FxHashMap::default();
        for t in &timings {
            reach_map.insert(t.test_file.clone(), vec!["src/a.ts".to_owned()]);
        }

        let (entries, unmatched) = build_entries(timings, &reach_map, Some(&idx));
        assert!(unmatched.is_empty());

        // Complete kill-matrix test: 1 killed, 1 survived, 2 total.
        assert_eq!(entries[0].mutants_killed, Some(1));
        assert_eq!(entries[0].mutants_survived, Some(1));
        assert_eq!(entries[0].mutants_total, Some(2));

        // Second test in complete kill matrix: ran and did not kill -> 0 killed, 1 survived, 1 total.
        assert_eq!(entries[1].mutants_killed, Some(0));
        assert_eq!(entries[1].mutants_survived, Some(1));
        assert_eq!(entries[1].mutants_total, Some(1));

        // Incomplete kill-matrix mutant is ignored -> stays None (never collapsed to 0).
        assert_eq!(entries[2].mutants_killed, None);
        assert_eq!(entries[2].mutants_survived, None);
        assert_eq!(entries[2].mutants_total, None);

        // Timeout is not credited as a kill -> stays None.
        assert_eq!(entries[3].mutants_killed, None);
        assert_eq!(entries[3].mutants_survived, None);
        assert_eq!(entries[3].mutants_total, None);
    }

    #[test]
    fn mutation_report_rejects_json_without_mutants_field() {
        let root = Path::new("/repo");
        assert!(parse_mutation_index(r#"{"name":"package"}"#, root).is_err());
    }

    #[test]
    fn mutation_report_rejects_kill_matrix_for_target_mode() {
        let root = Path::new("/repo");
        let target_mode_json = r#"{
            "kill_matrix": {
                "status": "complete",
                "target_mode": "target-first",
                "targets": [{"target": "src/a.test.ts"}]
            },
            "mutants": [
                {
                    "status": "killed",
                    "killed_by": "src/a.test.ts::t1",
                    "killing_tests": ["src/a.test.ts::t1"],
                    "covering_tests": ["src/a.test.ts::t1", "src/b.test.ts::t2"],
                    "kill_matrix_complete": true
                }
            ]
        }"#;
        let err = parse_mutation_index(target_mode_json, root)
            .expect_err("target-mode kill-matrix report must be rejected");
        assert!(
            err.contains("--kill-matrix-for"),
            "error should name --kill-matrix-for: {err}"
        );
    }

    #[test]
    fn build_entries_skips_unmatched_and_preserves_in_graph_zero_reach() {
        let timings = vec![
            ParsedTestTiming {
                test_file: "src/in-graph-zero.test.ts".to_owned(),
                duration_ms: 10.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
            ParsedTestTiming {
                test_file: "other-checkout/missing.test.ts".to_owned(),
                duration_ms: 20.0,
                test_count: Some(1),
                reached_production_functions: None,
            },
        ];
        let mut reach_map = FxHashMap::default();
        reach_map.insert("src/in-graph-zero.test.ts".to_owned(), Vec::new());

        let (entries, unmatched) = build_entries(timings, &reach_map, None);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].test_file, "src/in-graph-zero.test.ts");
        assert!(entries[0].reached_production_files.is_empty());
        assert_eq!(unmatched, vec!["other-checkout/missing.test.ts".to_owned()]);
    }

    #[test]
    fn validate_entries_enforces_field_and_batch_limits() {
        assert!(validate_entries(&[sample_entry("src/a.test.ts", 10.0)]).is_ok());

        // Control char in testFile rejected.
        let bad_ctrl = sample_entry("src/a\x07.test.ts", 10.0);
        assert!(matches!(
            validate_entries(&[bad_ctrl]),
            Err(UploadError::Validation(_))
        ));

        // Control char or over-length in reachedProductionFiles rejected.
        let mut bad_reached = sample_entry("src/a.test.ts", 10.0);
        bad_reached.reached_production_files = vec!["src/bad\x1f.ts".to_owned()];
        assert!(matches!(
            validate_entries(&[bad_reached]),
            Err(UploadError::Validation(_))
        ));
        let mut long_reached = sample_entry("src/a.test.ts", 10.0);
        long_reached.reached_production_files = vec!["a".repeat(MAX_PATH_LEN + 1)];
        assert!(matches!(
            validate_entries(&[long_reached]),
            Err(UploadError::Validation(_))
        ));

        // Control char in reachedProductionFunctions rejected.
        let mut bad_fn = sample_entry("src/a.test.ts", 10.0);
        bad_fn.reached_production_functions = Some(vec!["src/a.ts::fn\x7f".to_owned()]);
        assert!(matches!(
            validate_entries(&[bad_fn]),
            Err(UploadError::Validation(_))
        ));

        // Out-of-range durationMs rejected.
        let bad_dur = sample_entry("src/a.test.ts", MAX_DURATION_MS + 1.0);
        assert!(matches!(
            validate_entries(&[bad_dur]),
            Err(UploadError::Validation(_))
        ));

        // Duplicate testFile rejected.
        assert!(matches!(
            validate_entries(&[
                sample_entry("src/a.test.ts", 10.0),
                sample_entry("src/a.test.ts", 20.0)
            ]),
            Err(UploadError::Validation(_))
        ));

        // Invalid mutation sum rejected.
        let mut bad_mut = sample_entry("src/a.test.ts", 10.0);
        bad_mut.mutants_killed = Some(5);
        bad_mut.mutants_survived = Some(6);
        bad_mut.mutants_total = Some(10);
        assert!(matches!(
            validate_entries(&[bad_mut]),
            Err(UploadError::Validation(_))
        ));

        // Per-test reached files cap rejected as PayloadTooLarge.
        let mut too_many_files = sample_entry("src/a.test.ts", 10.0);
        too_many_files.reached_production_files = (0..=MAX_REACHED_FILES_PER_TEST)
            .map(|i| format!("src/f{i}.ts"))
            .collect();
        assert!(matches!(
            validate_entries(&[too_many_files]),
            Err(UploadError::PayloadTooLarge(_))
        ));

        // 300 multibyte Unicode characters (600 UTF-8 bytes) satisfy the 300-char limit.
        let mut unicode_fn = sample_entry("src/a.test.ts", 10.0);
        unicode_fn.reached_production_functions = Some(vec!["é".repeat(MAX_FUNCTION_NAME_LEN)]);
        assert!(validate_entries(&[unicode_fn]).is_ok());
    }

    #[test]
    fn classify_upload_error_maps_statuses() {
        assert!(matches!(
            classify_upload_error(413, None, "too large".to_owned()),
            Err(UploadError::PayloadTooLarge(_))
        ));
        assert!(matches!(
            classify_upload_error(400, None, "bad".to_owned()),
            Err(UploadError::Validation(_))
        ));
        assert!(matches!(
            classify_upload_error(401, None, "unauth".to_owned()),
            Err(UploadError::AuthRejected(_))
        ));
        assert!(matches!(
            classify_upload_error(503, None, "unavailable".to_owned()),
            Err(UploadError::ServerError(_))
        ));
    }
}
