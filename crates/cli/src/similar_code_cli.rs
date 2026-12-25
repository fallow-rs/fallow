//! CLI adapter for opt-in local similar-code discovery.

use std::fmt::Write as _;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use fallow_config::OutputFormat;
use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::SimilarCodeOptions;
use fallow_output::{
    SimilarCodeCacheClearOutput, SimilarCodeCacheClearSchemaVersion, SimilarCodeCompletionStatus,
    SimilarCodeDiagnosticDomain, SimilarCodeDomainOutcome, SimilarCodeInspectOutput,
    SimilarCodeOutput, SimilarCodeReviewOutput, SimilarCodeReviewedCandidate,
    SimilarCodeRuntimeCheck, SimilarCodeRuntimeCheckStatus, SimilarCodeStatusOutput,
    SimilarCodeStatusSchemaVersion, SimilarCodeVerdictMatch,
    serialize_similar_code_cache_clear_json_output, serialize_similar_code_inspect_json_output,
    serialize_similar_code_json_output, serialize_similar_code_review_json_output,
    serialize_similar_code_status_json_output,
};
use fallow_similar::{
    MAX_CANDIDATE_INPUT_BYTES, SimilarCodeInspectInput, inspect_similar_code_input,
    read_bounded_candidate_file, review_similar_code, similar_code_with_preloaded_diff,
};
use fallow_types::envelope::ToolVersion;

use crate::error::emit_error_with_style;
use crate::exit_codes::{ErrorExitCode, INVALID_INPUT, RESOURCE_UNAVAILABLE};
use crate::json_style::JsonStyle;

#[derive(Subcommand)]
pub enum SimilarCodeSubcommand {
    /// Check whether similar-code discovery and the pinned local model are ready without reading project source.
    Status,
    /// Download and verify the pinned local model after explicit confirmation.
    Setup {
        /// Confirm local setup of the pinned model.
        #[arg(long, required = true)]
        local: bool,
        /// Confirm without prompting. Required if stdin is not a terminal.
        #[arg(long)]
        yes: bool,
    },
    /// Inspect an unverified candidate with source excerpts for both functions.
    Inspect {
        /// Candidate ID from `fallow similar-code`.
        #[arg(value_name = "CANDIDATE_ID")]
        candidate_id: String,
        /// JSON output file from `fallow similar-code --format json` containing the candidate.
        #[arg(
            long,
            value_name = "PATH",
            required_unless_present = "candidate_snapshot_stdin",
            conflicts_with = "candidate_snapshot_stdin"
        )]
        candidates: Option<PathBuf>,
        /// Internal stdin handoff used by the MCP tool.
        #[arg(long, hide = true)]
        candidate_snapshot_stdin: bool,
    },
    /// Combine candidate JSON with a human or coding-agent verdict file.
    Review {
        /// JSON output file from `fallow similar-code --format json`.
        #[arg(long, value_name = "PATH")]
        candidates: PathBuf,
        /// Verdict JSON file to match against the candidates.
        #[arg(long, value_name = "PATH")]
        verdicts: PathBuf,
        /// Exit with an error if any candidate has no matching verdict.
        #[arg(long)]
        require_verdict_for_each_candidate: bool,
        /// Call both functions of each verdict with `behaviorally_equivalent: true` on their recorded inputs and report a contradiction. Runs project code and needs a `fallow mutation --record-args values` run.
        #[arg(long)]
        check_runtime: bool,
    },
    /// Manage the per-project vector cache without touching downloaded model files.
    Cache {
        #[command(subcommand)]
        subcommand: SimilarCodeCacheSubcommand,
    },
}

#[derive(Subcommand)]
pub enum SimilarCodeCacheSubcommand {
    /// Delete cached vectors for this project (requires `--yes`).
    Clear {
        /// Confirm deleting the cached vectors.
        #[arg(long)]
        yes: bool,
    },
}

fallow_types::flag_set! {
    /// Flags for [`SimilarCodeCliInput`].
    pub(crate) struct SimilarCodeCliInputFlags {
        ALLOW_REMOTE_EXTENDS,
        NO_CACHE,
        EXPLAIN,
        QUIET,
    }
}

pub struct SimilarCodeCliInput<'a> {
    pub(crate) root: &'a Path,
    pub(crate) config_path: Option<&'a Path>,
    pub(crate) flags: SimilarCodeCliInputFlags,
    pub(crate) threads: usize,
    pub(crate) changed_since: Option<&'a str>,
    pub(crate) diff_file: Option<&'a Path>,
    pub(crate) diff_index: Option<&'a fallow_output::DiffIndex>,
    pub(crate) workspace: Option<&'a [String]>,
    pub(crate) changed_workspaces: Option<&'a str>,
    pub(crate) output: OutputFormat,
    pub(crate) json_style: JsonStyle,
    pub(crate) threshold: Option<f64>,
    pub(crate) min_lines: Option<usize>,
    pub(crate) top: Option<usize>,
    pub(crate) files: Vec<PathBuf>,
    /// Positional `[PATH]` scope. A file scope narrows inference through
    /// `files`; a directory scope retains reported pairs touching the scope
    /// (the full corpus is still compared). `None` means whole-project scope.
    pub(crate) scope: Option<crate::scope_path::ScopePath>,
    pub(crate) subcommand: Option<SimilarCodeSubcommand>,
    /// The host of the run. `Some` makes the run resolve as the CLI.
    pub(crate) host: Option<fallow_config::HostInputs>,
}

pub fn run(mut input: SimilarCodeCliInput<'_>) -> ExitCode {
    if !matches!(input.output, OutputFormat::Human | OutputFormat::Json) {
        return failure(
            "`fallow similar-code` supports only human and json output; it is advisory and has no SARIF or CI gate",
            INVALID_INPUT,
            input.output,
            input.json_style,
        );
    }
    if input.subcommand.is_none() {
        match validate_and_normalize_cli_files(input.root, &input.files) {
            Ok(normalized_files) => input.files = normalized_files,
            Err(error) => return programmatic_failure(&error, input.output, input.json_style),
        }
    }
    let similar_code_options = options(&input);
    match input.subcommand {
        Some(SimilarCodeSubcommand::Status) => run_status(input.output, input.json_style),
        Some(SimilarCodeSubcommand::Setup { local: _, yes }) => run_setup(
            yes,
            input.flags.contains(SimilarCodeCliInputFlags::QUIET),
            input.output,
            input.json_style,
        ),
        Some(SimilarCodeSubcommand::Inspect {
            candidate_id,
            candidates,
            candidate_snapshot_stdin,
        }) => {
            match inspect_candidate(
                similar_code_options.analysis,
                &candidate_id,
                candidates.as_deref(),
                candidate_snapshot_stdin,
            ) {
                Ok(output) => emit_inspect(output, input.output, input.json_style),
                Err(error) => programmatic_failure(&error, input.output, input.json_style),
            }
        }
        Some(SimilarCodeSubcommand::Review {
            candidates,
            verdicts,
            require_verdict_for_each_candidate,
            check_runtime,
        }) => run_review(
            &candidates,
            &verdicts,
            require_verdict_for_each_candidate,
            check_runtime.then_some(&similar_code_options.analysis),
            input.output,
            input.json_style,
        ),
        Some(SimilarCodeSubcommand::Cache { subcommand }) => match subcommand {
            SimilarCodeCacheSubcommand::Clear { yes } => run_cache_clear(
                input.root,
                input.config_path,
                input
                    .flags
                    .contains(SimilarCodeCliInputFlags::ALLOW_REMOTE_EXTENDS),
                yes,
                input.output,
                input.json_style,
            ),
        },
        None => {
            if !input.flags.contains(SimilarCodeCliInputFlags::QUIET) {
                if input.flags.contains(SimilarCodeCliInputFlags::NO_CACHE) {
                    errln!(
                        "fallow: similar-code inference runs locally and offline. This uncached run may take minutes."
                    );
                } else {
                    errln!(
                        "fallow: similar-code inference runs locally and offline. The first run may take minutes; subsequent runs reuse the user-local project cache."
                    );
                }
            }
            let directory = input
                .scope
                .as_ref()
                .filter(|scope| scope.is_dir)
                .map(|scope| scope_relative_to_root(scope, input.root))
                // The project root is the full scope.
                .filter(|directory| !directory.as_os_str().is_empty());
            match similar_code_with_preloaded_diff(
                &similar_code_options,
                input.diff_index,
                directory.as_deref(),
            ) {
                Ok(output) => emit_discovery(output, input.output, input.json_style),
                Err(error) => programmatic_failure(&error, input.output, input.json_style),
            }
        }
    }
}

fn inspect_candidate(
    analysis: AnalysisOptions,
    candidate_id: &str,
    candidates: Option<&Path>,
    candidate_snapshot_stdin: bool,
) -> Result<SimilarCodeInspectOutput, fallow_output::ProgrammaticError> {
    if let Some(path) = candidates {
        return inspect_similar_code_input(
            analysis,
            candidate_id,
            SimilarCodeInspectInput::Candidates(path),
        );
    }
    if !candidate_snapshot_stdin {
        return Err(
            fallow_output::ProgrammaticError::new("inspect requires --candidates", 2)
                .with_code("FALLOW_SIMILAR_CODE_CANDIDATE_INPUT_INVALID")
                .with_context("similarCode.candidates"),
        );
    }
    let mut snapshot_json = Vec::new();
    std::io::stdin()
        .take(MAX_CANDIDATE_INPUT_BYTES + 1)
        .read_to_end(&mut snapshot_json)
        .map_err(|error| {
            fallow_output::ProgrammaticError::new(
                format!("failed to read candidate snapshot from stdin: {error}"),
                2,
            )
            .with_code("FALLOW_SIMILAR_CODE_CANDIDATE_INPUT_INVALID")
            .with_context("similarCode.candidates")
        })?;
    inspect_similar_code_input(
        analysis,
        candidate_id,
        SimilarCodeInspectInput::Snapshot(&snapshot_json),
    )
}

fn read_bounded_verdict_file(path: &Path) -> Result<Vec<u8>, fallow_output::ProgrammaticError> {
    let file = std::fs::File::open(path).map_err(|error| {
        review_file_error(format!(
            "failed to read similar-code verdict input {}: {error}",
            path.display()
        ))
    })?;
    let metadata = file.metadata().map_err(|error| {
        review_file_error(format!(
            "failed to inspect similar-code verdict input {}: {error}",
            path.display()
        ))
    })?;
    if metadata.len() > MAX_CANDIDATE_INPUT_BYTES {
        return Err(review_file_error(
            "similar-code verdict input exceeded the 16 MiB limit",
        ));
    }

    let mut bytes = Vec::new();
    file.take(MAX_CANDIDATE_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            review_file_error(format!(
                "failed to read similar-code verdict input {}: {error}",
                path.display()
            ))
        })?;
    if bytes.len() as u64 > MAX_CANDIDATE_INPUT_BYTES {
        return Err(review_file_error(
            "similar-code verdict input exceeded the 16 MiB limit",
        ));
    }
    Ok(bytes)
}

fn review_file_error(message: impl Into<String>) -> fallow_output::ProgrammaticError {
    fallow_output::ProgrammaticError::new(message, 2)
        .with_code("FALLOW_SIMILAR_CODE_REVIEW_INVALID")
        .with_context("similarCode.review")
}

fn options(input: &SimilarCodeCliInput<'_>) -> SimilarCodeOptions {
    let mut files = input.files.clone();
    if let Some(scope) = input.scope.as_ref().filter(|scope| !scope.is_dir) {
        files.push(scope_relative_to_root(scope, input.root));
    }
    SimilarCodeOptions {
        analysis: AnalysisOptions {
            root: Some(input.root.to_path_buf()),
            config_path: input.config_path.map(Path::to_path_buf),
            allow_remote_extends: input
                .flags
                .contains(SimilarCodeCliInputFlags::ALLOW_REMOTE_EXTENDS),
            no_cache: input.flags.contains(SimilarCodeCliInputFlags::NO_CACHE),
            threads: Some(input.threads),
            diff_file: input.diff_file.map(Path::to_path_buf),
            changed_since: input.changed_since.map(str::to_owned),
            workspace: input.workspace.map(<[String]>::to_vec),
            changed_workspaces: input.changed_workspaces.map(str::to_owned),
            explain: input.flags.contains(SimilarCodeCliInputFlags::EXPLAIN),
            host: input.host.clone(),
            ..AnalysisOptions::default()
        },
        threshold: input.threshold,
        min_lines: input.min_lines,
        top: input.top,
        files,
        adapter_provider_path: None,
    }
}

/// The scope target relative to the project root. A scope that was given
/// through another spelling of the root starts with the canonical root.
fn scope_relative_to_root(scope: &crate::scope_path::ScopePath, root: &Path) -> PathBuf {
    let absolute = &scope.absolute;
    absolute
        .strip_prefix(dunce::simplified(root))
        .map(Path::to_path_buf)
        .or_else(|error| {
            dunce::canonicalize(root)
                .ok()
                .and_then(|root| absolute.strip_prefix(root).ok().map(Path::to_path_buf))
                .ok_or(error)
        })
        // An absolute path matches no root-relative source, so the scope
        // stays closed.
        .unwrap_or_else(|_| absolute.clone())
}

fn run_status(output: OutputFormat, json_style: JsonStyle) -> ExitCode {
    match fallow_similar::similar_code::status() {
        Ok(status) => {
            if matches!(output, OutputFormat::Json) {
                return emit_status_json(status_output(status), json_style);
            }
            crate::report::sink::outln!("Similar-code local provider");
            crate::report::sink::outln!("  Companion: {}", status.sidecar_version);
            crate::report::sink::outln!("  Model: {} @ {}", status.model_id, status.model_revision);
            crate::report::sink::outln!("  License: {}", status.license);
            crate::report::sink::outln!(
                "  Ready: {}",
                if status.model_ready { "yes" } else { "no" }
            );
            crate::report::sink::outln!("  Analysis: local and offline");
            if let Some(problem) = status.problem {
                crate::report::sink::outln!("  Next: {problem}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => failure(&error, RESOURCE_UNAVAILABLE, output, json_style),
    }
}

fn normalize_cli_file_path(raw: &Path) -> Result<PathBuf, fallow_output::ProgrammaticError> {
    if raw.as_os_str().is_empty() {
        return Err(invalid_file_error("--file path must not be empty"));
    }
    let slash_normalized = raw.to_string_lossy().replace('\\', "/");
    let candidate = Path::new(&slash_normalized);
    if fallow_types::path_util::is_absolute_path_any_platform(candidate) || candidate.is_absolute()
    {
        return Err(invalid_file_error(
            "`file` paths must be project-root-relative and must not contain `..`",
        ));
    }
    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                return Err(invalid_file_error(
                    "`file` paths must be project-root-relative and must not contain `..`",
                ));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(invalid_file_error(format!(
            "--file path is a directory, expected a file: {}",
            raw.display()
        )));
    }
    Ok(normalized)
}

fn validate_and_normalize_cli_files(
    root: &Path,
    files: &[PathBuf],
) -> Result<Vec<PathBuf>, fallow_output::ProgrammaticError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let canonical_root = dunce::canonicalize(root).map_err(|error| {
        invalid_file_error(format!(
            "failed to resolve project root {}: {error}",
            root.display()
        ))
    })?;
    let mut normalized_files = Vec::with_capacity(files.len());
    for raw in files {
        let normalized = normalize_cli_file_path(raw)?;
        let resolved = root.join(&normalized);
        let metadata = std::fs::metadata(&resolved).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                invalid_file_error(format!("--file path does not exist: {}", raw.display()))
            } else {
                invalid_file_error(format!(
                    "--file path cannot be read: {} ({error})",
                    raw.display()
                ))
            }
        })?;
        if metadata.is_dir() {
            return Err(invalid_file_error(format!(
                "--file path is a directory, expected a file: {}",
                raw.display()
            )));
        }
        if !metadata.is_file() {
            return Err(invalid_file_error(format!(
                "--file path is not a regular file: {}",
                raw.display()
            )));
        }
        let canonical = dunce::canonicalize(&resolved).map_err(|error| {
            invalid_file_error(format!(
                "--file path cannot be resolved: {} ({error})",
                raw.display()
            ))
        })?;
        if !canonical.starts_with(&canonical_root) {
            return Err(invalid_file_error(format!(
                "--file path resolves outside the project root: {}",
                raw.display()
            )));
        }
        normalized_files.push(normalized);
    }
    Ok(normalized_files)
}

fn invalid_file_error(message: impl Into<String>) -> fallow_output::ProgrammaticError {
    fallow_output::ProgrammaticError::new(message, INVALID_INPUT.get())
        .with_code("FALLOW_INVALID_SIMILAR_CODE_FILE")
        .with_context("similarCode.files")
}

const fn should_emit_setup_progress(output: OutputFormat, quiet: bool) -> bool {
    !quiet && !matches!(output, OutputFormat::Json)
}

fn run_setup(yes: bool, quiet: bool, output: OutputFormat, json_style: JsonStyle) -> ExitCode {
    let download_bytes = fallow_similar::similar_code::model_download_bytes();
    let (model, revision, dimensions, license) = fallow_similar::similar_code::provider_identity();
    if !yes {
        if !std::io::stdin().is_terminal() {
            return failure(
                "non-interactive similar-code setup requires `--yes`; agents and MCP tools must not invoke setup",
                INVALID_INPUT,
                output,
                json_style,
            );
        }
        errln!("Fallow will download and verify a local model:");
        errln!("  Model: {model} @ {revision}");
        errln!("  License: {license}");
        errln!("  Dimensions: {dimensions}");
        errln!("  Download: {} MiB", download_bytes / (1024 * 1024));
        errln!("  Source analysis remains local and offline after setup.");
        errprint!("Type `yes` to continue: ");
        let _ = std::io::stderr().flush();
        let mut confirmation = String::new();
        if std::io::stdin().read_line(&mut confirmation).is_err() || confirmation.trim() != "yes" {
            return failure(
                "similar-code setup cancelled",
                INVALID_INPUT,
                output,
                json_style,
            );
        }
    }
    if should_emit_setup_progress(output, quiet) {
        errln!("Downloading and verifying pinned model artifacts. This may take several minutes.");
    }
    match fallow_similar::similar_code::setup_local() {
        Ok(status) => {
            if matches!(output, OutputFormat::Json) {
                return emit_status_json(status_output(status), json_style);
            }
            crate::report::sink::outln!("Similar-code model is ready and verified.");
            crate::report::sink::outln!(
                "Run `fallow similar-code` to discover unverified candidates."
            );
            ExitCode::SUCCESS
        }
        Err(error) => failure(&error, INVALID_INPUT, output, json_style),
    }
}

fn run_review(
    candidates: &Path,
    verdicts: &Path,
    require_all: bool,
    runtime_check: Option<&AnalysisOptions>,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    let candidate_json = match read_bounded_candidate_file(candidates) {
        Ok(bytes) => bytes,
        Err(error) => {
            return failure(
                &error.message,
                ErrorExitCode::passthrough(error.exit_code),
                output,
                json_style,
            );
        }
    };
    let verdict_json = match read_bounded_verdict_file(verdicts) {
        Ok(bytes) => bytes,
        Err(error) => {
            return failure(
                &error.message,
                ErrorExitCode::passthrough(error.exit_code),
                output,
                json_style,
            );
        }
    };
    #[cfg(not(feature = "mutation"))]
    if runtime_check.is_some() {
        return crate::error::emit_input_error_with_style(
            "--check-runtime requires a build with --features mutation",
            output,
            json_style,
        );
    }
    let reviewed = review_similar_code(&candidate_json, &verdict_json, require_all);
    #[cfg(feature = "mutation")]
    let reviewed = reviewed.map(|mut review| {
        if let Some(analysis) = runtime_check {
            fallow_mutation_runner::check_similar_code_review_runtime(&mut review, analysis);
        }
        review
    });
    match reviewed {
        Ok(review) => emit_review(review, output, json_style),
        Err(error) => failure(
            &error.message,
            ErrorExitCode::passthrough(error.exit_code),
            output,
            json_style,
        ),
    }
}

fn run_cache_clear(
    root: &Path,
    config_path: Option<&Path>,
    allow_remote_extends: bool,
    yes: bool,
    output: OutputFormat,
    json_style: JsonStyle,
) -> ExitCode {
    if !yes {
        return failure(
            "`fallow similar-code cache clear` requires `--yes`; downloaded model artifacts are not removed",
            INVALID_INPUT,
            output,
            json_style,
        );
    }
    match fallow_similar::similar_code::clear_project_cache(root, config_path, allow_remote_extends)
    {
        Ok(removed) => {
            if matches!(output, OutputFormat::Json) {
                let result = SimilarCodeCacheClearOutput {
                    schema_version: SimilarCodeCacheClearSchemaVersion::V1,
                    version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
                    removed,
                    model_removed: false,
                };
                match serialize_similar_code_cache_clear_json_output(result) {
                    Ok(value) => emit_json(value, json_style),
                    Err(error) => failure(
                        &format!("failed to serialize similar-code cache output: {error}"),
                        INVALID_INPUT,
                        output,
                        json_style,
                    ),
                }
            } else {
                crate::report::sink::outln!(
                    "Similar-code vector cache {}. The local model was not removed.",
                    if removed {
                        "cleared"
                    } else {
                        "was already empty"
                    }
                );
                ExitCode::SUCCESS
            }
        }
        Err(error) => programmatic_failure(&error, output, json_style),
    }
}

fn status_output(
    status: fallow_similar::similar_code::SimilarCodeProviderStatus,
) -> SimilarCodeStatusOutput {
    SimilarCodeStatusOutput {
        schema_version: SimilarCodeStatusSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        protocol_version: status.protocol_version,
        embedding_semantics_version: status.embedding_semantics_version,
        companion_version: status.sidecar_version,
        model_ready: status.model_ready,
        model_id: status.model_id,
        model_revision: status.model_revision,
        dimensions: u32::try_from(status.dimensions).unwrap_or(u32::MAX),
        max_tokens: u32::try_from(status.max_tokens).unwrap_or(u32::MAX),
        license: status.license,
        cache_dir: status.cache_dir,
        download_bytes: status.download_bytes,
        analysis_offline: status.analysis_offline,
        integrity_verified: status.integrity_verified,
        problem: status.problem,
        downloaded: status.downloaded,
    }
}

fn emit_status_json(output: SimilarCodeStatusOutput, style: JsonStyle) -> ExitCode {
    match serialize_similar_code_status_json_output(output) {
        Ok(value) => emit_json(value, style),
        Err(error) => failure(
            &format!("failed to serialize similar-code status output: {error}"),
            INVALID_INPUT,
            OutputFormat::Json,
            style,
        ),
    }
}

fn emit_discovery(output: SimilarCodeOutput, format: OutputFormat, style: JsonStyle) -> ExitCode {
    crate::run_facts::observe(|facts| facts.note_result_count(output.candidates.len()));
    if matches!(format, OutputFormat::Json) {
        return match serialize_similar_code_json_output(output) {
            Ok(value) => emit_json(value, style),
            Err(error) => failure(
                &format!("failed to serialize similar-code output: {error}"),
                INVALID_INPUT,
                format,
                style,
            ),
        };
    }
    crate::report::sink::outln!("Similar-code candidates (unverified)");
    crate::report::sink::outln!(
        "Model score is cosine similarity, not a probability or refactor verdict."
    );
    if output.candidates.is_empty() {
        if output.completion.status == SimilarCodeCompletionStatus::Complete {
            crate::report::sink::outln!("No candidates met the configured threshold.");
        } else {
            crate::report::sink::outln!(
                "No candidates were returned, but the run was partial. Inspect completion in JSON before concluding absence."
            );
        }
    }
    for candidate in &output.candidates {
        crate::report::sink::outln!("");
        crate::report::sink::textln!(
            "{}  score {:.4}  {:?}",
            candidate.candidate_id,
            candidate.similarity,
            candidate.similarity_band
        );
        crate::report::sink::textln!(
            "  {}:{}  {}",
            candidate.left.path,
            candidate.left.start_line,
            candidate.left.name
        );
        crate::report::sink::textln!(
            "  {}:{}  {}",
            candidate.right.path,
            candidate.right.start_line,
            candidate.right.name
        );
        crate::report::sink::textln!("  Inspect: {}", inspect_command(&candidate.candidate_id));
    }
    crate::report::sink::outln!("");
    if output.completion.status == SimilarCodeCompletionStatus::Complete {
        crate::report::sink::outln!("Completion: Complete");
    } else {
        crate::report::sink::outln!(
            "Completion: Partial (use --format json to inspect skipped work)"
        );
    }
    crate::report::sink::outln!(
        "Cache: {:?} ({} hits, {} misses, {} writes)",
        output.completion.cache.status,
        output.completion.cache.hits,
        output.completion.cache.misses,
        output.completion.cache.writes
    );
    for diagnostic in output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.domain == SimilarCodeDiagnosticDomain::Cache)
    {
        crate::report::sink::textln!("Cache advisory: {}", diagnostic.message);
    }
    ExitCode::SUCCESS
}

fn inspect_command(candidate_id: &str) -> String {
    let arguments = [
        "fallow".to_owned(),
        "similar-code".to_owned(),
        "inspect".to_owned(),
        render_cli_argument(candidate_id),
        "--candidates".to_owned(),
        "similar-code.json".to_owned(),
    ];
    arguments.join(" ")
}

/// Quotes one argument of a suggested command for the current shell.
pub fn render_cli_argument(argument: &str) -> String {
    if !argument.is_empty()
        && argument
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_./:-".contains(&byte))
    {
        return argument.to_owned();
    }

    #[cfg(windows)]
    return render_powershell_argument(argument);

    #[cfg(not(windows))]
    render_posix_argument(argument)
}

#[cfg(any(test, not(windows)))]
fn render_posix_argument(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "'\"'\"'"))
}

#[cfg(any(test, windows))]
fn render_powershell_argument(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "''"))
}

fn emit_inspect(
    output: SimilarCodeInspectOutput,
    format: OutputFormat,
    style: JsonStyle,
) -> ExitCode {
    crate::run_facts::observe(|facts| facts.note_result_count(1));
    if matches!(format, OutputFormat::Json) {
        return match serialize_similar_code_inspect_json_output(output) {
            Ok(value) => emit_json(value, style),
            Err(error) => failure(
                &format!("failed to serialize similar-code inspect output: {error}"),
                INVALID_INPUT,
                format,
                style,
            ),
        };
    }
    crate::report::sink::outln!("Similar-code inspection (still unverified)");
    crate::report::sink::textln!(
        "{}  score {:.4}",
        output.candidate.candidate_id,
        output.candidate.similarity
    );
    crate::report::sink::outln!();
    crate::report::sink::textln!(
        "{}:{}  {}",
        output.candidate.left.path,
        output.candidate.left.start_line,
        output.candidate.left.name
    );
    if let Some(source) = output.packet.left.source_window {
        for line in source.lines() {
            crate::report::sink::textln!("{line}");
        }
    }
    crate::report::sink::outln!();
    crate::report::sink::textln!(
        "{}:{}  {}",
        output.candidate.right.path,
        output.candidate.right.start_line,
        output.candidate.right.name
    );
    if let Some(source) = output.packet.right.source_window {
        for line in source.lines() {
            crate::report::sink::textln!("{line}");
        }
    }
    crate::report::sink::outln!(
        "\nDecide candidate_worthy, behaviorally_equivalent, and refactor_safe separately."
    );
    ExitCode::SUCCESS
}

fn emit_review(
    output: SimilarCodeReviewOutput,
    format: OutputFormat,
    style: JsonStyle,
) -> ExitCode {
    crate::run_facts::observe(|facts| facts.note_result_count(output.candidates.len()));
    if matches!(format, OutputFormat::Json) {
        return match serialize_similar_code_review_json_output(output) {
            Ok(value) => emit_json(value, style),
            Err(error) => failure(
                &format!("failed to serialize similar-code review output: {error}"),
                INVALID_INPUT,
                format,
                style,
            ),
        };
    }
    for line in render_human_review(&output).lines() {
        crate::report::sink::textln!("{line}");
    }
    ExitCode::SUCCESS
}

fn render_human_review(output: &SimilarCodeReviewOutput) -> String {
    let mut rendered = String::from("Similar-code review\n");
    if output.candidates.is_empty() {
        rendered.push_str("\nNo candidates to review.\n");
    }
    for reviewed in &output.candidates {
        render_reviewed_candidate(&mut rendered, reviewed);
    }

    let total = output.candidates.len();
    let matched = output
        .candidates
        .iter()
        .filter(|candidate| candidate.verdict.is_some())
        .count();
    rendered.push_str(&review_summary(total, matched, output.completion.status));
    rendered
}

fn review_summary(total: usize, matched: usize, completion: SimilarCodeCompletionStatus) -> String {
    let unmatched = total.saturating_sub(matched);
    let candidate_noun = if total == 1 {
        "candidate"
    } else {
        "candidates"
    };
    let verdict_noun = if matched == 1 { "verdict" } else { "verdicts" };
    let unmatched_noun = if unmatched == 1 {
        "candidate"
    } else {
        "candidates"
    };
    let mut summary = String::new();
    let _ = writeln!(
        summary,
        "\nReviewed: {total} {candidate_noun}, {matched} matched {verdict_noun}, {unmatched} unmatched {unmatched_noun}"
    );
    let completion = match completion {
        SimilarCodeCompletionStatus::Complete => "complete",
        SimilarCodeCompletionStatus::Partial => "partial",
    };
    let _ = writeln!(summary, "Source completion: {completion}");
    summary
}

fn render_reviewed_candidate(rendered: &mut String, reviewed: &SimilarCodeReviewedCandidate) {
    let candidate = &reviewed.candidate;
    let verdict = reviewed.verdict.as_ref();
    let candidate_worthy = verdict.and_then(|value| value.candidate_worthy);
    let behaviorally_equivalent = verdict.and_then(|value| value.behaviorally_equivalent);
    let refactor_safe = verdict.and_then(|value| value.refactor_safe);
    let rationale = verdict.map_or("no safely matched verdict", |value| {
        value.rationale.as_str()
    });

    let _ = writeln!(
        rendered,
        "\n{}:{} {}",
        fallow_output::display_text(&candidate.left.path),
        candidate.left.start_line,
        fallow_output::display_text(&candidate.left.name)
    );
    let _ = writeln!(
        rendered,
        "  <-> {}:{} {}",
        fallow_output::display_text(&candidate.right.path),
        candidate.right.start_line,
        fallow_output::display_text(&candidate.right.name)
    );
    let _ = writeln!(
        rendered,
        "  Match: {}",
        verdict_match_label(reviewed.verdict_match)
    );
    let _ = writeln!(
        rendered,
        "  Candidate worthy: {}",
        judgment_label(candidate_worthy)
    );
    let _ = writeln!(
        rendered,
        "  Behaviorally equivalent: {}",
        judgment_label(behaviorally_equivalent)
    );
    let _ = writeln!(
        rendered,
        "  Refactor safe: {}",
        judgment_label(refactor_safe)
    );
    let _ = writeln!(rendered, "  Outcome: {}", outcome_label(reviewed.outcome));
    let _ = writeln!(
        rendered,
        "  Rationale: {}",
        fallow_output::display_text(rationale)
    );
    if let Some(check) = &reviewed.runtime_check {
        render_runtime_check(rendered, check);
    }
}

fn render_runtime_check(rendered: &mut String, check: &SimilarCodeRuntimeCheck) {
    let status = match check.status {
        SimilarCodeRuntimeCheckStatus::Contradicted => "contradicted",
        SimilarCodeRuntimeCheckStatus::NoContradictionFound => "no contradiction found",
        SimilarCodeRuntimeCheckStatus::Unstable => "unstable",
        SimilarCodeRuntimeCheckStatus::Timeout => "timeout",
        SimilarCodeRuntimeCheckStatus::NotChecked => "not checked",
    };
    // The reason of `no-contradiction-found` starts with the status and
    // holds the counts, so it replaces the status line.
    if let (SimilarCodeRuntimeCheckStatus::NoContradictionFound, Some(reason)) =
        (check.status, &check.reason)
    {
        let _ = writeln!(
            rendered,
            "  Runtime check: {}",
            fallow_output::display_text(reason)
        );
        return;
    }
    let _ = writeln!(rendered, "  Runtime check: {status}");
    if let (Some(input_id), Some(left), Some(right)) = (&check.input_id, &check.left, &check.right)
    {
        let _ = writeln!(
            rendered,
            "    Input {}",
            fallow_output::display_text(input_id)
        );
        let _ = writeln!(
            rendered,
            "    Left:  {}",
            fallow_output::display_text(&left.text)
        );
        let _ = writeln!(
            rendered,
            "    Right: {}",
            fallow_output::display_text(&right.text)
        );
    }
    if let Some(reason) = &check.reason {
        let _ = writeln!(rendered, "    {}", fallow_output::display_text(reason));
    }
}

const fn judgment_label(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

const fn verdict_match_label(value: SimilarCodeVerdictMatch) -> &'static str {
    match value {
        SimilarCodeVerdictMatch::CandidateId => "candidate-id",
        SimilarCodeVerdictMatch::ReviewKey => "review-key",
        SimilarCodeVerdictMatch::Unverified => "unverified",
        SimilarCodeVerdictMatch::AmbiguousReviewKey => "ambiguous-review-key",
    }
}

const fn outcome_label(value: SimilarCodeDomainOutcome) -> &'static str {
    match value {
        SimilarCodeDomainOutcome::SameResponsibility => "same-responsibility",
        SimilarCodeDomainOutcome::RelatedButDistinct => "related-but-distinct",
        SimilarCodeDomainOutcome::IntentionalDuplication => "intentional-duplication",
        SimilarCodeDomainOutcome::Unrelated => "unrelated",
        SimilarCodeDomainOutcome::NeedsHumanReview => "needs-human-review",
    }
}

fn emit_json(value: serde_json::Value, style: JsonStyle) -> ExitCode {
    match style.serialize_report(value) {
        Ok(json) => {
            crate::report::sink::outln!("{json}");
            ExitCode::SUCCESS
        }
        Err(error) => failure(
            &format!("failed to serialize similar-code JSON: {error}"),
            INVALID_INPUT,
            OutputFormat::Json,
            style,
        ),
    }
}

fn failure(message: &str, code: ErrorExitCode, output: OutputFormat, style: JsonStyle) -> ExitCode {
    emit_error_with_style(message, code, output, style)
}

/// Emit a similar-code API failure with its stable code and remediation hint
/// intact, instead of collapsing the three fields into one message string.
fn programmatic_failure(
    error: &fallow_output::ProgrammaticError,
    output: OutputFormat,
    style: JsonStyle,
) -> ExitCode {
    crate::error::emit_programmatic_error(error, output, style)
}

#[cfg(test)]
mod tests {
    use crate::similar_code_cli::SimilarCodeCliInputFlags;
    use fallow_output::{
        MutationReplayOutcome, SimilarCodeDomainOutcome, SimilarCodeEnrichmentAvailability,
        SimilarCodeEnrichmentState, SimilarCodeLocation, SimilarCodeReviewedCandidate,
        SimilarCodeRuntimeCheck, SimilarCodeRuntimeCheckStatus, SimilarCodeRuntimeSide,
        SimilarCodeSimilarityBand, SimilarCodeVerdict, SimilarCodeVerdictMatch,
        SimilarCodeVerificationStatus,
    };

    use super::{
        MAX_CANDIDATE_INPUT_BYTES, inspect_command, read_bounded_candidate_file,
        read_bounded_verdict_file, render_posix_argument, render_powershell_argument,
        render_reviewed_candidate, review_summary, scope_relative_to_root,
    };

    #[test]
    fn similar_code_cli_resolves_as_cli_surface() {
        let input = super::SimilarCodeCliInput {
            root: std::path::Path::new("/repo"),
            config_path: None,
            flags: SimilarCodeCliInputFlags::NO_CACHE.with(SimilarCodeCliInputFlags::QUIET),
            threads: 1,
            changed_since: None,
            diff_file: None,
            diff_index: None,
            workspace: None,
            changed_workspaces: None,
            output: fallow_config::OutputFormat::Json,
            json_style: crate::json_style::JsonStyle::default(),
            threshold: None,
            min_lines: None,
            top: None,
            files: Vec::new(),
            scope: None,
            subcommand: None,
            host: Some(crate::run_inputs::cli_host(None)),
        };
        let surface = super::options(&input)
            .analysis
            .host
            .map(|host| host.surface);
        assert_eq!(surface, Some(fallow_config::Surface::Cli));
    }

    fn reviewed_candidate(
        verdict: Option<SimilarCodeVerdict>,
        verdict_match: SimilarCodeVerdictMatch,
        outcome: SimilarCodeDomainOutcome,
    ) -> SimilarCodeReviewedCandidate {
        let location = |path: &str, line: u32, name: &str| SimilarCodeLocation {
            path: path.to_owned(),
            name: name.to_owned(),
            start_line: line,
            start_column: 1,
            end_line: line + 2,
            end_column: 2,
            source_sha256: "a".repeat(64),
        };
        SimilarCodeReviewedCandidate {
            candidate: fallow_output::SimilarCodeCandidate {
                candidate_id: "similar-code:candidate:v1:test".to_owned(),
                review_key: "similar-code:review:v1:test".to_owned(),
                left: location("src/left.ts", 12, "normalizeLeft"),
                right: location("src/right.ts", 34, "normalizeRight"),
                similarity: 0.91,
                similarity_band: SimilarCodeSimilarityBand::High,
                verification_status: SimilarCodeVerificationStatus::Unverified,
                enrichment: SimilarCodeEnrichmentAvailability {
                    graph_relationship: SimilarCodeEnrichmentState::NotRequested,
                    entry_point_reachability: SimilarCodeEnrichmentState::NotRequested,
                    callers: SimilarCodeEnrichmentState::NotRequested,
                    callees: SimilarCodeEnrichmentState::NotRequested,
                    ownership: SimilarCodeEnrichmentState::NotRequested,
                    churn: SimilarCodeEnrichmentState::NotRequested,
                    tests: SimilarCodeEnrichmentState::NotRequested,
                    deterministic_clone_coverage: SimilarCodeEnrichmentState::NotRequested,
                    runtime: SimilarCodeEnrichmentState::NotRequested,
                },
                actions: Vec::new(),
            },
            verdict,
            verdict_match,
            outcome,
            runtime_check: None,
        }
    }

    #[test]
    fn inspect_command_requires_the_original_candidate_document() {
        assert_eq!(
            inspect_command("similar-code:candidate:v1:abc"),
            "fallow similar-code inspect similar-code:candidate:v1:abc --candidates similar-code.json"
        );
    }

    #[test]
    fn candidate_file_is_rejected_before_oversized_allocation() {
        let temp = tempfile::tempdir().expect("temporary candidate directory");
        let path = temp.path().join("similar-code.json");
        let file = std::fs::File::create(&path).expect("candidate fixture");
        file.set_len(MAX_CANDIDATE_INPUT_BYTES + 1)
            .expect("oversized sparse candidate fixture");

        let error = read_bounded_candidate_file(&path).expect_err("oversized input must fail");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_SIMILAR_CODE_CANDIDATE_INPUT_INVALID")
        );
        assert!(error.message.contains("16 MiB limit"));
    }

    #[test]
    fn verdict_file_is_rejected_before_oversized_allocation() {
        let temp = tempfile::tempdir().expect("temporary verdict directory");
        let path = temp.path().join("verdicts.json");
        let file = std::fs::File::create(&path).expect("verdict fixture");
        file.set_len(MAX_CANDIDATE_INPUT_BYTES + 1)
            .expect("oversized sparse verdict fixture");

        let error = read_bounded_verdict_file(&path).expect_err("oversized input must fail");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_SIMILAR_CODE_REVIEW_INVALID")
        );
        assert_eq!(error.context.as_deref(), Some("similarCode.review"));
        assert!(
            error
                .message
                .contains("verdict input exceeded the 16 MiB limit")
        );
    }

    #[test]
    fn inspect_command_quotes_untrusted_candidate_identity() {
        let command = inspect_command("similar-code:candidate:v1:$(touch marker)");
        assert!(command.contains("'similar-code:candidate:v1:$(touch marker)'"));
        assert!(!command.contains("--threshold"));
        assert!(!command.contains("--file"));
    }

    #[test]
    fn posix_cli_arguments_prevent_shell_substitution() {
        assert_eq!(
            render_posix_argument("src/$(touch marker).ts"),
            "'src/$(touch marker).ts'"
        );
        assert_eq!(
            render_posix_argument("src/`touch marker`.ts"),
            "'src/`touch marker`.ts'"
        );
        assert_eq!(render_posix_argument("src/$VAR.ts"), "'src/$VAR.ts'");
        assert_eq!(
            render_posix_argument("src/\"quoted\".ts"),
            "'src/\"quoted\".ts'"
        );
        assert_eq!(render_posix_argument("src/it's.ts"), "'src/it'\"'\"'s.ts'");
        assert_eq!(
            render_posix_argument("src/line\nbreak.ts"),
            "'src/line\nbreak.ts'"
        );
    }

    #[test]
    fn powershell_cli_arguments_prevent_shell_substitution() {
        assert_eq!(
            render_powershell_argument("src/$(touch marker).ts"),
            "'src/$(touch marker).ts'"
        );
        assert_eq!(
            render_powershell_argument("src/`touch marker`.ts"),
            "'src/`touch marker`.ts'"
        );
        assert_eq!(render_powershell_argument("src/$VAR.ts"), "'src/$VAR.ts'");
        assert_eq!(
            render_powershell_argument("src/\"quoted\".ts"),
            "'src/\"quoted\".ts'"
        );
        assert_eq!(render_powershell_argument("src/it's.ts"), "'src/it''s.ts'");
        assert_eq!(
            render_powershell_argument("src/line\nbreak.ts"),
            "'src/line\nbreak.ts'"
        );
    }

    #[test]
    fn human_review_block_shows_locations_match_axes_outcome_and_rationale() {
        let verdict = SimilarCodeVerdict {
            candidate_id: "similar-code:candidate:v1:test".to_owned(),
            review_key: "similar-code:review:v1:test".to_owned(),
            candidate_worthy: Some(true),
            behaviorally_equivalent: Some(false),
            refactor_safe: Some(false),
            outcome: SimilarCodeDomainOutcome::RelatedButDistinct,
            rationale: "Same intent, different edge-case behavior.".to_owned(),
        };
        let reviewed = reviewed_candidate(
            Some(verdict),
            SimilarCodeVerdictMatch::CandidateId,
            SimilarCodeDomainOutcome::RelatedButDistinct,
        );
        let mut output = String::new();
        render_reviewed_candidate(&mut output, &reviewed);

        assert_eq!(
            output,
            "\nsrc/left.ts:12 normalizeLeft\n  <-> src/right.ts:34 normalizeRight\n  Match: candidate-id\n  Candidate worthy: yes\n  Behaviorally equivalent: no\n  Refactor safe: no\n  Outcome: related-but-distinct\n  Rationale: Same intent, different edge-case behavior.\n"
        );
    }

    #[test]
    fn human_review_block_renders_unmatched_judgments_as_unknown() {
        let reviewed = reviewed_candidate(
            None,
            SimilarCodeVerdictMatch::AmbiguousReviewKey,
            SimilarCodeDomainOutcome::NeedsHumanReview,
        );
        let mut output = String::new();
        render_reviewed_candidate(&mut output, &reviewed);

        assert!(output.contains("Match: ambiguous-review-key"));
        assert!(output.contains("Candidate worthy: unknown"));
        assert!(output.contains("Behaviorally equivalent: unknown"));
        assert!(output.contains("Refactor safe: unknown"));
        assert!(output.contains("Outcome: needs-human-review"));
        assert!(output.contains("Rationale: no safely matched verdict"));
    }

    #[test]
    fn human_review_block_shows_the_runtime_check_with_both_results_of_a_contradiction() {
        let mut reviewed = reviewed_candidate(
            None,
            SimilarCodeVerdictMatch::CandidateId,
            SimilarCodeDomainOutcome::SameResponsibility,
        );
        let side = |text: &str| SimilarCodeRuntimeSide {
            outcome: MutationReplayOutcome::Returned,
            text: text.to_owned(),
        };
        reviewed.runtime_check = Some(SimilarCodeRuntimeCheck {
            status: SimilarCodeRuntimeCheckStatus::Contradicted,
            inputs_checked: 1,
            input_id: Some("a1b2c3d4e5f6".to_owned()),
            left: Some(side("-2")),
            right: Some(side("-3")),
            reason: None,
        });
        let mut output = String::new();
        render_reviewed_candidate(&mut output, &reviewed);
        assert!(
            output.ends_with(
                "  Runtime check: contradicted\n    Input a1b2c3d4e5f6\n    Left:  -2\n    Right: -3\n"
            ),
            "{output}"
        );

        reviewed.runtime_check = Some(SimilarCodeRuntimeCheck {
            status: SimilarCodeRuntimeCheckStatus::NoContradictionFound,
            inputs_checked: 2,
            input_id: None,
            left: None,
            right: None,
            reason: Some(
                "no contradiction found (2 recorded inputs, 4 calls of each function)".to_owned(),
            ),
        });
        let mut output = String::new();
        render_reviewed_candidate(&mut output, &reviewed);
        assert!(
            output.ends_with(
                "  Runtime check: no contradiction found (2 recorded inputs, 4 calls of each function)\n"
            ),
            "{output}"
        );

        reviewed.runtime_check = Some(SimilarCodeRuntimeCheck {
            status: SimilarCodeRuntimeCheckStatus::Contradicted,
            inputs_checked: 1,
            input_id: Some("a1\n::error::id".to_owned()),
            left: Some(side("x\n::error::left")),
            right: Some(side("y\n::error::right")),
            reason: Some("r\n::error::reason".to_owned()),
        });
        let mut output = String::new();
        render_reviewed_candidate(&mut output, &reviewed);
        for line in output.lines() {
            assert!(
                !line.trim_start().starts_with("::error::"),
                "embedded newline escaped onto its own line: {output}"
            );
        }
        assert!(output.contains(r"Left:  x\n::error::left"), "{output}");
        assert!(output.contains(r"Right: y\n::error::right"), "{output}");
        assert!(output.contains(r"    r\n::error::reason"), "{output}");
    }

    #[test]
    fn review_summary_pluralizes_and_reports_source_completion() {
        assert_eq!(
            review_summary(1, 1, fallow_output::SimilarCodeCompletionStatus::Complete),
            "\nReviewed: 1 candidate, 1 matched verdict, 0 unmatched candidates\nSource completion: complete\n"
        );
        assert_eq!(
            review_summary(2, 1, fallow_output::SimilarCodeCompletionStatus::Partial),
            "\nReviewed: 2 candidates, 1 matched verdict, 1 unmatched candidate\nSource completion: partial\n"
        );
    }

    #[test]
    fn a_scope_is_relative_to_each_spelling_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let canonical = dunce::canonicalize(dir.path()).expect("canonical root");
        let scope = |absolute| crate::scope_path::ScopePath {
            absolute,
            is_dir: true,
        };
        for absolute in [dir.path().join("src/api"), canonical.join("src/api")] {
            assert_eq!(
                scope_relative_to_root(&scope(absolute), dir.path()),
                std::path::Path::new("src/api")
            );
        }
        std::fs::create_dir_all(canonical.join("src/api")).expect("api folder");
        std::fs::create_dir_all(canonical.join("src/lib")).expect("lib folder");
        for (path, expected) in [("src/api/../lib", "src/lib"), ("src/..", "")] {
            let resolved =
                crate::scope_path::resolve_scope_path(dir.path(), std::path::Path::new(path))
                    .expect("scope resolves");
            assert_eq!(
                scope_relative_to_root(&resolved, dir.path()),
                std::path::Path::new(expected)
            );
        }
        let outside = canonical.with_file_name("outside");
        assert_eq!(
            scope_relative_to_root(&scope(outside.clone()), dir.path()),
            outside,
            "a scope outside the root matches no source"
        );
    }

    #[test]
    fn validate_cli_files_normalizes_separators_and_rejects_invalid_or_escaped_paths() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("src")).expect("src dir");
        std::fs::write(project.join("src/a.ts"), "export const a = 1;\n").expect("src/a.ts");

        let normalized = super::validate_and_normalize_cli_files(
            &project,
            &[
                std::path::PathBuf::from("src/a.ts"),
                std::path::PathBuf::from("./src/a.ts"),
                std::path::PathBuf::from(r"src\a.ts"),
            ],
        )
        .expect("normalized existing files must pass");
        assert_eq!(
            normalized,
            vec![
                std::path::PathBuf::from("src/a.ts"),
                std::path::PathBuf::from("src/a.ts"),
                std::path::PathBuf::from("src/a.ts"),
            ]
        );

        let missing = super::validate_and_normalize_cli_files(
            &project,
            &[std::path::PathBuf::from("src/nope.ts")],
        )
        .expect_err("missing file must fail");
        assert_eq!(
            missing.code.as_deref(),
            Some("FALLOW_INVALID_SIMILAR_CODE_FILE")
        );
        assert_eq!(missing.exit_code, 2);
        assert!(
            missing.message.contains("does not exist"),
            "{}",
            missing.message
        );

        let directory =
            super::validate_and_normalize_cli_files(&project, &[std::path::PathBuf::from("src")])
                .expect_err("directory must fail");
        assert_eq!(
            directory.code.as_deref(),
            Some("FALLOW_INVALID_SIMILAR_CODE_FILE")
        );
        assert_eq!(directory.exit_code, 2);
        assert!(
            directory.message.contains("directory"),
            "{}",
            directory.message
        );

        #[cfg(unix)]
        {
            let outside = dir.path().join("outside.ts");
            std::fs::write(&outside, "export const secret = 1;\n").expect("outside file");
            let link = project.join("escaped.ts");
            std::os::unix::fs::symlink(&outside, &link).expect("symlink");
            let escaped = super::validate_and_normalize_cli_files(
                &project,
                &[std::path::PathBuf::from("escaped.ts")],
            )
            .expect_err("symlink targeting outside root must fail");
            assert_eq!(
                escaped.code.as_deref(),
                Some("FALLOW_INVALID_SIMILAR_CODE_FILE")
            );
            assert_eq!(escaped.exit_code, 2);
            assert!(
                escaped.message.contains("outside the project root"),
                "{}",
                escaped.message
            );
        }
    }

    #[test]
    fn setup_progress_is_suppressed_for_quiet_or_json() {
        assert!(super::should_emit_setup_progress(
            fallow_config::OutputFormat::Human,
            false
        ));
        assert!(!super::should_emit_setup_progress(
            fallow_config::OutputFormat::Human,
            true
        ));
        assert!(!super::should_emit_setup_progress(
            fallow_config::OutputFormat::Json,
            false
        ));
        assert!(!super::should_emit_setup_progress(
            fallow_config::OutputFormat::Json,
            true
        ));
    }
}
