#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

mod analysis;
#[doc(hidden)]
pub mod bench_support;
mod code_actions;
mod code_lens;
mod config_patterns;
mod diagnostic_filter;
mod diagnostics;
mod disk_fingerprints;
mod document_state;
mod hover;
mod initialization;
mod markdown;
mod path_utils;
mod position;
mod protocol;
mod publish;
mod run_inputs;
mod runtime;
mod schedule;
mod server_capabilities;
mod session_store;
mod stderr_log;

use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use ls_types::*;
use tokio::sync::RwLock;
use tower_lsp_server::jsonrpc::Result;
use tower_lsp_server::{Client, LanguageServer, LspService, Server};

fn type_aware_resolution_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.starts_with("tsconfig")
        || name.starts_with("jsconfig")
        || matches!(
            name,
            "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "bun.lock"
                | "bun.lockb"
        )
        || fallow_config::config_file_name(name)
        || name.ends_with(".d.ts")
}

fn type_aware_source_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}

fn invalidate_type_aware_changes(changes: &mut fallow_api::TypeAwareFileChanges) {
    changes.invalidate_all = true;
    changes.changed.clear();
    changes.created.clear();
    changes.deleted.clear();
}

fn type_aware_changes_pending(changes: &fallow_api::TypeAwareFileChanges) -> bool {
    changes.invalidate_all
        || !changes.changed.is_empty()
        || !changes.created.is_empty()
        || !changes.deleted.is_empty()
}

fn restore_failed_type_aware_changes(
    pending: &StdMutex<fallow_api::TypeAwareFileChanges>,
    attempted: &fallow_api::TypeAwareFileChanges,
) {
    if !type_aware_changes_pending(attempted) {
        return;
    }
    let mut pending = pending.lock().unwrap_or_else(|error| error.into_inner());
    invalidate_type_aware_changes(&mut pending);
}

/// Put the type-aware changes of a run that stopped before its type-aware
/// pass back into the pending set. The sidecar never saw them, so they stay
/// incremental, unless the merged set exceeds the queue capacity.
fn requeue_unused_type_aware_changes(
    pending: &StdMutex<fallow_api::TypeAwareFileChanges>,
    attempted: &fallow_api::TypeAwareFileChanges,
) {
    if !type_aware_changes_pending(attempted) {
        return;
    }
    merge_type_aware_changes(
        &mut pending.lock().unwrap_or_else(|error| error.into_inner()),
        attempted,
    );
}

fn merge_type_aware_changes(
    pending: &mut fallow_api::TypeAwareFileChanges,
    attempted: &fallow_api::TypeAwareFileChanges,
) {
    if attempted.invalidate_all {
        invalidate_type_aware_changes(pending);
        return;
    }
    if pending.invalidate_all {
        return;
    }
    for (source, target) in [
        (&attempted.changed, &mut pending.changed),
        (&attempted.created, &mut pending.created),
        (&attempted.deleted, &mut pending.deleted),
    ] {
        for path in source {
            if !target.contains(path) {
                target.push(path.clone());
            }
        }
    }
    let pending_count = pending.changed.len() + pending.created.len() + pending.deleted.len();
    if pending_count > MAX_PENDING_TYPE_AWARE_CHANGES {
        invalidate_type_aware_changes(pending);
    }
}

fn record_type_aware_file_change(
    changes: &mut fallow_api::TypeAwareFileChanges,
    path: PathBuf,
    change_type: FileChangeType,
) {
    if type_aware_resolution_file(&path) || !type_aware_source_file(&path) {
        invalidate_type_aware_changes(changes);
        return;
    }
    if changes.invalidate_all {
        return;
    }
    let pending_count = changes.changed.len() + changes.created.len() + changes.deleted.len();
    if pending_count >= MAX_PENDING_TYPE_AWARE_CHANGES {
        invalidate_type_aware_changes(changes);
        return;
    }
    let target = match change_type {
        FileChangeType::CREATED => &mut changes.created,
        FileChangeType::DELETED => &mut changes.deleted,
        _ => &mut changes.changed,
    };
    if !target.contains(&path) {
        target.push(path);
    }
}

use analysis::{
    BlockingAnalysisInput, BlockingAnalysisOutput, LspAnalysisSnapshot, ProjectAnalysisError,
    SharedSessionStore, run_blocking_analysis,
};
#[cfg(test)]
use analysis::{ProjectRootAnalysisInput, analyze_project_root};
#[cfg(test)]
use diagnostic_filter::filter_disabled_diagnostics;
use diagnostic_filter::{attach_changed_since_data, attach_package_changed_since_data};
#[cfg(test)]
use document_state::partition_document_snapshot;
use document_state::{
    DocumentState, Documents, RunEvidence, StartSnapshot, document_key, file_path as document_path,
};
#[cfg(test)]
use fallow_api::EditorAnalysisOutput;
#[cfg(test)]
use fallow_api::EditorAnalysisResults as AnalysisResults;
#[cfg(test)]
use fallow_api::EditorDuplicationReport as DuplicationReport;
#[cfg(test)]
use fallow_api::EditorInlineComplexityExceeded as InlineComplexityExceeded;
#[cfg(test)]
use fallow_api::EditorInlineComplexityFinding as InlineComplexityFinding;
use fallow_api::{package_baseline_statuses, resolve_git_toplevel};
#[cfg(test)]
use fallow_config::DetectionMode;
#[cfg(test)]
use fallow_config::DuplicatesConfig;
#[cfg(test)]
use initialization::LspTypeAwareOptions;
use initialization::{
    LspDuplicationOptions, LspInitializationOptions, invalid_initialization_options,
    parse_initialization_options,
};
use path_utils::canonicalize_for_lsp;
#[cfg(test)]
use protocol::analysis_complete_params_for_test;
#[cfg(test)]
use protocol::config_load_error_detail;
use protocol::{
    AnalysisComplete, AnalysisCompleteInput, IssueTypeInfo, analysis_complete_params,
    diagnostic_issue_types,
};
use publish::{
    DiagnosticCache, PlannedPublish, PublishContext, PullReport, plan_clears, plan_new_diagnostics,
};
use schedule::{RunOutcome, RunScheduler};
use server_capabilities::{
    build_server_capabilities, client_supports_watched_file_registration,
    client_supports_workspace_diagnostic_refresh,
};
use session_store::{SESSION_REUSE_ENV, session_input_file, session_reuse_allowed};

const WATCHED_FILES_REGISTRATION_ID: &str = "fallow-watched-files";
const WATCHED_FILES_METHOD: &str = "workspace/didChangeWatchedFiles";
const MAX_PENDING_TYPE_AWARE_CHANGES: usize = 2_048;
/// How long `shutdown` waits for the kept sessions to write their parse cache.
const SHUTDOWN_CACHE_FLUSH_GRACE: Duration = Duration::from_secs(1);
/// Resolution inputs with names that are not fixed session inputs.
const WATCHED_FILE_GLOBS: &[&str] = &[
    "**/*.d.ts",
    "**/{tsconfig*,jsconfig*}.json",
    "**/fallow-plugin-*.{toml,json,jsonc}",
    "**/.fallow/plugins/*.{toml,json,jsonc}",
];

/// Glob patterns registered for `workspace/didChangeWatchedFiles`.
///
/// Discovery, session invalidation and the config loader own the lists of inputs.
fn watched_file_globs() -> Vec<String> {
    let sources = format!("**/*.{{{}}}", fallow_api::SOURCE_EXTENSIONS.join(","));
    std::iter::once(sources)
        .chain(
            WATCHED_FILE_GLOBS
                .iter()
                .map(|pattern| (*pattern).to_string()),
        )
        .chain(
            session_store::SESSION_INPUT_FILE_NAMES
                .iter()
                .chain(fallow_config::CONFIG_FILE_NAMES)
                .chain(fallow_config::UNRECOGNIZED_CONFIG_FILE_NAMES)
                .map(|name| format!("**/{name}")),
        )
        .collect()
}

fn disabled_diagnostic_codes(options: &LspInitializationOptions) -> FxHashSet<String> {
    let muted_categories: FxHashSet<&str> = options
        .muted_categories
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect();

    fallow_types::issue_meta::diagnostic_issue_metas()
        .filter(|issue_type| {
            muted_categories.contains(issue_type.code)
                || issue_type.config_key.is_some_and(|config_key| {
                    options
                        .issue_types
                        .as_ref()
                        .and_then(|issue_types| issue_types.get(config_key))
                        == Some(&false)
                })
        })
        .map(|issue_type| issue_type.code.to_string())
        .collect()
}

/// The blocking analysis of one run. The server uses
/// [`run_blocking_analysis`]. Tests swap in a runner that they control.
type AnalysisRunner = Arc<
    dyn Fn(
            &BlockingAnalysisInput,
        ) -> std::result::Result<BlockingAnalysisOutput, ProjectAnalysisError>
        + Send
        + Sync,
>;

/// The result of one blocking analysis, with the state the run started from.
struct CompletedRun<'a> {
    result: std::result::Result<
        std::result::Result<BlockingAnalysisOutput, ProjectAnalysisError>,
        tokio::task::JoinError,
    >,
    root: &'a Path,
    /// The disk content of the open documents when the run started.
    start: StartSnapshot,
    /// Wall-clock time before `start` was read, in nanoseconds.
    started_ns: u64,
    analysis_epoch: u64,
    attempted_type_aware_changes: &'a fallow_api::TypeAwareFileChanges,
}

/// Why an analysis skips the workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RootProblem {
    message: String,
    /// Whether the client shows the problem to the user, and does not only
    /// log it.
    show: bool,
}

#[derive(Clone)]
struct FallowLspServer {
    client: Client,
    root: Arc<RwLock<Option<PathBuf>>>,
    /// The spelling of a workspace folder that did not exist at initialize.
    /// The first analysis after the folder appears validates and resolves
    /// it. See `analysis_root`.
    pending_root: Arc<RwLock<Option<PathBuf>>>,
    /// Why the root validation refused a folder that appeared after
    /// initialize. Each later analysis skips the run with this reason.
    refused_root: Arc<RwLock<Option<RootProblem>>>,
    /// The last root problem that the server reported, so that each problem
    /// is reported once per change and not on each save.
    reported_root_problem: Arc<std::sync::Mutex<Option<RootProblem>>>,
    analysis: Arc<RwLock<Option<LspAnalysisSnapshot>>>,
    previous_diagnostic_uris: Arc<RwLock<FxHashSet<Uri>>>,
    analysis_guard: Arc<tokio::sync::Mutex<()>>,
    /// Monotonic workspace event generation. A run records the epoch it
    /// started at, so a queued run can see that a finished run already
    /// covers the current epoch.
    analysis_epoch: Arc<AtomicU64>,
    /// Watched-file event generation. It changes only while the documents
    /// write lock is held, so a run that compares it under that lock sees
    /// every event that cleared a `known_clean` flag.
    disk_generation: Arc<AtomicU64>,
    /// Epoch of the last successfully applied analysis. `run_analysis` skips
    /// the run when the current epoch already completed, so a burst of
    /// workspace events queued on `analysis_guard` coalesces into one
    /// analysis instead of N serialized full runs. Starts at `u64::MAX`
    /// ("no epoch completed") so the epoch-0 startup analysis is never
    /// skipped.
    last_completed_epoch: Arc<AtomicU64>,
    /// The open documents, by `document_state::document_key`, tracked from
    /// `did_open` / `did_change` / `did_close`. A run, a pull request, a
    /// code action, a code lens and a hover compare the content hash of a
    /// document with the content that the last run read. See "Diagnostic
    /// metadata and document staleness" in `docs/reference/lsp-internals.md`.
    documents: Arc<RwLock<Documents>>,
    /// Guards the first automatic analysis. Startup `initialized` is too early
    /// for VS Code and VS Codium, which can show provisional counts before open
    /// documents and project state are ready. The first open or save runs the
    /// initial analysis instead.
    startup_analysis_started: Arc<AtomicBool>,
    /// Diagnostic codes suppressed by `initializationOptions.issueTypes` or
    /// `initializationOptions.mutedCategories`.
    disabled_diagnostic_codes: Arc<RwLock<FxHashSet<String>>>,
    /// Optional git ref from `initializationOptions.changedSince`. When set,
    /// analysis results and duplication reports are scoped to files changed
    /// since this ref, mirroring the CLI's `--changed-since`.
    changed_since: Arc<RwLock<Option<String>>>,
    /// The initialization options that give the run inputs of each project
    /// root: `configPath`, `allowRemoteExtends`, `production` and
    /// `packageBaselines`. See `run_inputs::run_inputs`.
    run_options: Arc<RwLock<LspInitializationOptions>>,
    /// Optional duplication overrides from `initializationOptions.duplication`.
    /// VS Code sends these so live diagnostics match the sidebar CLI run.
    duplication_options: Arc<RwLock<Option<LspDuplicationOptions>>>,
    /// Whether the client opted in to heuristic complexity code lenses.
    inline_complexity_enabled: Arc<RwLock<bool>>,
    type_aware_sessions: Arc<StdMutex<FxHashMap<PathBuf, fallow_api::TypeAwareSession>>>,
    /// Project sessions kept between runs. See `session_store.rs`.
    editor_sessions: SharedSessionStore,
    /// `initializationOptions.prewarm`: parse the project at `initialized`.
    prewarm: Arc<AtomicBool>,
    pending_type_aware_changes: Arc<StdMutex<fallow_api::TypeAwareFileChanges>>,
    /// The last known content of saved and watched files. See
    /// `disk_fingerprints.rs`.
    disk_fingerprints: Arc<StdMutex<disk_fingerprints::DiskFingerprints>>,
    /// The skipped watched-file events since the last log line about them.
    skipped_event_log: Arc<StdMutex<disk_fingerprints::SkippedEventLog>>,
    /// Canonical git toplevel for the workspace `root`, resolved on first
    /// analysis run and reused thereafter. Cached so we do not pay for an
    /// extra `git rev-parse --show-toplevel` subprocess on every save.
    /// `None` means "not resolved yet"; `Some(Err)` is not stored, callers
    /// fall back to the workspace root and the existing per-call git error
    /// surfacing in `try_get_changed_files`.
    ///
    /// Assumption: the workspace `root` is immutable for the lifetime of
    /// the LSP instance. All mainstream LSP clients (VS Code, Helix,
    /// Neovim) restart the server on workspace folder change, so the
    /// cache cannot serve stale data in practice. If a future client
    /// reuses the server across workspace switches via
    /// `workspace/didChangeWorkspaceFolders`, that handler must clear
    /// this cache (and `self.root`) to avoid stale path joins.
    git_toplevel: Arc<RwLock<Option<PathBuf>>>,
    /// Cached diagnostics for pull-model support (textDocument/diagnostic)
    cached_diagnostics: Arc<RwLock<DiagnosticCache>>,
    /// Set to `true` the first time the client issues a `textDocument/diagnostic`
    /// request. This is the only reliable signal that a client genuinely
    /// consumes pull diagnostics. Advertising `workspace.diagnostics.refreshSupport`
    /// is NOT sufficient: refresh-capable clients can still choose not to pull
    /// for a given document. Keying push-suppression on the advertised capability
    /// silently blanked open-file diagnostics for such clients. Push-suppression,
    /// the `did_open` push clear, and the `workspace/diagnostic/refresh` nudge
    /// therefore all key on THIS flag so push-only clients keep receiving
    /// open-file diagnostics.
    client_pulls: Arc<AtomicBool>,
    /// Whether the client reports file changes: it accepts dynamic
    /// watched-file registration, and the registration did not fail.
    watched_file_registration: Arc<AtomicBool>,
    /// Set by `shutdown()`. `run_analysis` checks this at the top and
    /// before publishing diagnostics so a closing client does not receive
    /// spurious post-shutdown publishes. The 250ms grace on the
    /// `analysis_guard` in `shutdown()` lets the current `spawn_blocking`
    /// settle, but does NOT interrupt rayon work already in flight; that
    /// work runs to completion on the blocking thread pool and its
    /// results are dropped. See issue #477.
    cancellation: Arc<AtomicBool>,
    /// Debounce and cancellation state of the analysis runs. See
    /// `schedule.rs`.
    scheduler: Arc<StdMutex<RunScheduler>>,
    /// A debounce task waits for the scheduler deadline. One at a time.
    debounce_armed: Arc<AtomicBool>,
    #[cfg(test)]
    debounce_tasks: Arc<DebounceTaskCount>,
    /// The log lines of the last run for config patterns without a location
    /// in a config file. A run logs them only when they changed, so an
    /// unchanged config does not repeat them on every analysis.
    logged_config_patterns: Arc<StdMutex<Vec<String>>>,
    /// Set when the server logged that `requireConfigFile` stops the runs, so
    /// later skips do not repeat the line. A run clears it.
    logged_missing_config: Arc<AtomicBool>,
    analysis_runner: AnalysisRunner,
}

impl LanguageServer for FallowLspServer {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        let root = params
            .workspace_folders
            .as_deref()
            .and_then(|fs| fs.first())
            .and_then(|f| f.uri.to_file_path().map(|path| path.into_owned()))
            .or_else(|| {
                #[expect(
                    deprecated,
                    reason = "root_uri remains a fallback for legacy LSP clients"
                )]
                params
                    .root_uri
                    .and_then(|u| u.to_file_path().map(|path| path.into_owned()))
            });
        match root.as_deref().map(path_utils::resolve_folder) {
            Some(path_utils::FolderRoot::Valid(path)) => *self.root.write().await = Some(path),
            Some(path_utils::FolderRoot::Absent) => *self.pending_root.write().await = root,
            Some(path_utils::FolderRoot::Refused(message)) => {
                let message = format!("fallow does not analyze this workspace: {message}");
                self.client
                    .log_message(MessageType::ERROR, message.clone())
                    .await;
                self.client.show_message(MessageType::ERROR, message).await;
            }
            None => {}
        }

        if let Some(opts) = &params.initialization_options {
            let parsed_options = parse_initialization_options(Some(opts));
            for name in invalid_initialization_options(Some(opts)) {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!(
                            "the `{name}` initialization option does not parse and has no effect"
                        ),
                    )
                    .await;
            }
            *self.disabled_diagnostic_codes.write().await =
                disabled_diagnostic_codes(&parsed_options);

            if let Some(git_ref) = parsed_options.changed_since.as_deref() {
                let trimmed = git_ref.trim();
                *self.changed_since.write().await = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                };
            }

            *self.run_options.write().await = parsed_options.clone();
            *self.duplication_options.write().await = parsed_options.duplication;
            *self.inline_complexity_enabled.write().await = parsed_options
                .health
                .and_then(|health| health.inline_complexity)
                .unwrap_or(false);
            self.prewarm.store(parsed_options.prewarm, Ordering::SeqCst);
        }

        let advertise_pull_diagnostics =
            client_supports_workspace_diagnostic_refresh(&params.capabilities);
        let watched_file_registration =
            client_supports_watched_file_registration(&params.capabilities);
        self.watched_file_registration
            .store(watched_file_registration, Ordering::SeqCst);
        // A kept session learns about a changed config input only through
        // watched-file events, so reuse needs a client that sends them.
        let reuse = watched_file_registration
            && session_reuse_allowed(std::env::var(SESSION_REUSE_ENV).ok().as_deref());
        let released = self.lock_sessions().set_enabled(reuse);
        analysis::flush_sessions(released);

        Ok(InitializeResult {
            capabilities: build_server_capabilities(advertise_pull_diagnostics),
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        if self.watched_file_registration.load(Ordering::SeqCst) {
            let watchers = watched_file_globs()
                .into_iter()
                .map(|pattern| FileSystemWatcher {
                    glob_pattern: GlobPattern::String(pattern),
                    kind: None,
                })
                .collect();
            let options = DidChangeWatchedFilesRegistrationOptions { watchers };
            let registration = Registration {
                id: WATCHED_FILES_REGISTRATION_ID.to_string(),
                method: WATCHED_FILES_METHOD.to_string(),
                register_options: serde_json::to_value(options).ok(),
            };
            if let Err(error) = self.client.register_capability(vec![registration]).await {
                // Without the events, a buffer that is marked as equal to the
                // disk can be out of date, so each run reads the disk.
                self.watched_file_registration
                    .store(false, Ordering::SeqCst);
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!("could not register watched files: {error}"),
                    )
                    .await;
            }
        }
        self.client
            .log_message(MessageType::INFO, "fallow LSP server initialized")
            .await;
        if self.prewarm.load(Ordering::SeqCst) {
            self.spawn_prewarm().await;
        }
    }

    /// Cooperative shutdown.
    ///
    /// Sets the `cancellation` flag so any in-flight `run_analysis`
    /// short-circuits before publishing diagnostics, and awaits the
    /// `analysis_guard` for up to 250ms so a freshly-started blocking
    /// task can settle. NOTE: `tokio::task::spawn_blocking` is not
    /// interruptible; rayon work already running on the blocking thread
    /// pool continues to natural completion and its results are dropped.
    /// Active type-aware sidecars are terminated before the grace wait so
    /// semantic analysis does not keep the editor process alive.
    /// The grace is for quiescence, not for cancellation. See issue #477.
    async fn shutdown(&self) -> Result<()> {
        self.cancellation.store(true, Ordering::SeqCst);
        self.lock_scheduler().cancel_running();
        fallow_api::terminate_active_type_aware_sidecars();
        let _ = tokio::time::timeout(Duration::from_millis(250), self.analysis_guard.lock()).await;
        fallow_api::terminate_active_type_aware_sidecars();
        if let Ok(mut sessions) = self.type_aware_sessions.try_lock() {
            sessions.clear();
        }
        // Kept sessions hold parses that the persisted cache does not have
        // yet. The write is atomic, so an exit during it loses only the
        // update, never the cache file.
        // Turning reuse off also makes a run that is still in flight write
        // its own session to the cache instead of putting it back.
        let kept = self.lock_sessions().set_enabled(false);
        let flush = tokio::task::spawn_blocking(move || analysis::flush_sessions(kept));
        let _ = tokio::time::timeout(SHUTDOWN_CACHE_FLUSH_GRACE, flush).await;
        Ok(())
    }

    /// Pull-model diagnostic handler (`textDocument/diagnostic`, LSP 3.17).
    ///
    /// Returns the cached diagnostics of the document when they were
    /// computed for the content of its buffer, with a `resultId`. See
    /// `DiagnosticCache::pull` for the `unchanged` report and for a buffer
    /// with other content.
    async fn diagnostic(
        &self,
        params: DocumentDiagnosticParams,
    ) -> Result<DocumentDiagnosticReportResult> {
        let key = document_key(&params.text_document.uri);

        // The first pull request proves this client genuinely consumes pull
        // diagnostics. On that transition, clear any push-model
        // diagnostics emitted for open documents during startup (before the
        // first pull) so they do not double with the pull namespace in clients
        // like Neovim that surface both. The client re-pulls each open buffer,
        // so the pull namespace stays authoritative.
        if !self.client_pulls.swap(true, Ordering::SeqCst) {
            let open_uris: Vec<Uri> = self
                .documents
                .read()
                .await
                .values()
                .map(|document| document.client_uri.clone())
                .collect();
            for open_uri in open_uris {
                self.client
                    .publish_diagnostics(open_uri, vec![], None)
                    .await;
            }
        }

        let buffer = self
            .documents
            .read()
            .await
            .get(&key)
            .map(|document| document.content_hash);
        let report = self.cached_diagnostics.read().await.pull(
            &key,
            buffer,
            params.previous_result_id.as_deref(),
        );
        Ok(DocumentDiagnosticReportResult::Report(match report {
            PullReport::Full { result_id, items } => {
                DocumentDiagnosticReport::Full(RelatedFullDocumentDiagnosticReport {
                    related_documents: None,
                    full_document_diagnostic_report: FullDocumentDiagnosticReport {
                        result_id,
                        items,
                    },
                })
            }
            PullReport::Unchanged { result_id } => {
                DocumentDiagnosticReport::Unchanged(RelatedUnchangedDocumentDiagnosticReport {
                    related_documents: None,
                    unchanged_document_diagnostic_report: UnchangedDocumentDiagnosticReport {
                        result_id,
                    },
                })
            }
        }))
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let key = document_key(&params.text_document.uri);
        self.mark_document_saved(&key).await;
        if let Some(path) = document_path(&key) {
            // A save always starts a run. The record lets the watched-file
            // event of the same save start none.
            self.record_disk_contents(vec![path.clone()]).await;
            if session_input_file(&path) {
                self.lock_sessions().mark_stale();
            }
            let mut changes = self
                .pending_type_aware_changes
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            record_type_aware_file_change(&mut changes, path, FileChangeType::CHANGED);
        }
        self.startup_analysis_started.store(true, Ordering::SeqCst);
        self.note_workspace_event();
    }

    async fn did_change_configuration(&self, _: DidChangeConfigurationParams) {
        self.lock_sessions().mark_stale();
        {
            let mut changes = self
                .pending_type_aware_changes
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            invalidate_type_aware_changes(&mut changes);
        }
        self.note_workspace_event();
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let changes = self.changed_content_events(params.changes).await;
        if changes.is_empty() {
            return;
        }
        self.mark_documents_changed_on_disk(changes.iter().map(|change| document_key(&change.uri)))
            .await;
        {
            let mut pending = self
                .pending_type_aware_changes
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for change in changes {
                let Some(path) = change.uri.to_file_path() else {
                    continue;
                };
                if session_input_file(&path) {
                    self.lock_sessions().mark_stale();
                }
                record_type_aware_file_change(&mut pending, path.into_owned(), change.typ);
            }
        }
        self.note_workspace_event();
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let TextDocumentItem {
            uri, version, text, ..
        } = params.text_document;
        self.documents.write().await.insert(
            document_key(&uri),
            DocumentState::new(uri.clone(), version, text),
        );

        if self.client_pulls.load(Ordering::SeqCst) {
            self.client
                .publish_diagnostics(uri, vec![], Some(version))
                .await;
            self.spawn_diagnostic_refresh();
        }

        if !self.startup_analysis_started.swap(true, Ordering::SeqCst) {
            self.spawn_analysis();
        }
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        if let Some(change) = params.content_changes.into_iter().last() {
            let uri = params.text_document.uri;
            self.documents.write().await.insert(
                document_key(&uri),
                DocumentState::new(uri, params.text_document.version, change.text),
            );
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let key = document_key(&params.text_document.uri);
        self.documents.write().await.remove(&key);
        // For a pull client, `didOpen` and the first pull cleared the push
        // diagnostics of an open document, and a closed document gets only
        // pushes. The next run must push its diagnostics again.
        self.cached_diagnostics.write().await.forget_push(&key);
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "RwLock guard scope is intentional"
    )]
    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let analysis = self.analysis.read().await;
        let Some(analysis) = analysis.as_ref() else {
            return Ok(None);
        };

        // The client spelling goes into the edits. The key gives the path as
        // the analysis reports it.
        let uri = &params.text_document.uri;
        let key = document_key(uri);
        let Some(file_path) = document_path(&key) else {
            return Ok(None);
        };

        let file_content = self.code_action_file_content(&key, &file_path).await;
        let file_lines: Vec<&str> = file_content.lines().collect();
        let root = self.root.read().await.clone();

        let mut input = code_actions::CodeActionInput::new(
            &analysis.results,
            root.as_deref(),
            &file_path,
            uri,
            &params.range,
            code_actions::DocumentText::new(&file_content, &file_lines),
        );
        // An action that takes its position from the last run needs a
        // buffer with the content that the run read.
        if self
            .documents
            .read()
            .await
            .get(&key)
            .is_some_and(|document| analysis.evidence.proves(&key, document))
        {
            input = input.with_current_source(&file_content);
        }
        Ok(code_actions::build_code_action_response(input))
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "RwLock guard scope is intentional"
    )]
    async fn code_lens(&self, params: CodeLensParams) -> Result<Option<Vec<CodeLens>>> {
        let analysis = self.analysis.read().await;
        let Some(analysis) = analysis.as_ref() else {
            return Ok(None);
        };

        let key = document_key(&params.text_document.uri);
        let Some(file_path) = document_path(&key) else {
            return Ok(None);
        };
        // A lens sits on a line of the last run.
        if !self.run_read_buffer(&analysis.evidence, &key).await {
            return Ok(None);
        }

        let lenses = code_lens::build_code_lenses(code_lens::CodeLensInput::new(
            &analysis.results,
            &analysis.inline_complexity,
            &file_path,
            &params.text_document.uri,
        ));

        if lenses.is_empty() {
            Ok(None)
        } else {
            Ok(Some(lenses))
        }
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "RwLock guard scope is intentional"
    )]
    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        let analysis = self.analysis.read().await;
        let Some(analysis) = analysis.as_ref() else {
            return Ok(None);
        };

        let key = document_key(&params.text_document_position_params.text_document.uri);
        let Some(file_path) = document_path(&key) else {
            return Ok(None);
        };
        // A hover matches the position against a line of the last run.
        if !self.run_read_buffer(&analysis.evidence, &key).await {
            return Ok(None);
        }

        let position = params.text_document_position_params.position;

        Ok(hover::build_hover(hover::HoverInput::new(
            &analysis.results,
            &analysis.duplication,
            &file_path,
            position,
        )))
    }
}

impl FallowLspServer {
    fn new(client: Client) -> Self {
        Self {
            client,
            root: Arc::new(RwLock::new(None)),
            pending_root: Arc::new(RwLock::new(None)),
            refused_root: Arc::new(RwLock::new(None)),
            reported_root_problem: Arc::new(std::sync::Mutex::new(None)),
            analysis: Arc::new(RwLock::new(None)),
            previous_diagnostic_uris: Arc::new(RwLock::new(FxHashSet::default())),
            analysis_guard: Arc::new(tokio::sync::Mutex::new(())),
            analysis_epoch: Arc::new(AtomicU64::new(0)),
            disk_generation: Arc::new(AtomicU64::new(0)),
            last_completed_epoch: Arc::new(AtomicU64::new(u64::MAX)),
            documents: Arc::new(RwLock::new(FxHashMap::default())),
            startup_analysis_started: Arc::new(AtomicBool::new(false)),
            disabled_diagnostic_codes: Arc::new(RwLock::new(FxHashSet::default())),
            changed_since: Arc::new(RwLock::new(None)),
            run_options: Arc::default(),
            duplication_options: Arc::new(RwLock::new(None)),
            inline_complexity_enabled: Arc::new(RwLock::new(false)),
            type_aware_sessions: Arc::new(StdMutex::new(FxHashMap::default())),
            editor_sessions: Arc::default(),
            prewarm: Arc::new(AtomicBool::new(false)),
            pending_type_aware_changes: Arc::new(StdMutex::new(
                fallow_api::TypeAwareFileChanges::default(),
            )),
            disk_fingerprints: Arc::default(),
            skipped_event_log: Arc::default(),
            git_toplevel: Arc::new(RwLock::new(None)),
            cached_diagnostics: Arc::new(RwLock::new(DiagnosticCache::default())),
            client_pulls: Arc::new(AtomicBool::new(false)),
            watched_file_registration: Arc::new(AtomicBool::new(false)),
            cancellation: Arc::new(AtomicBool::new(false)),
            scheduler: Arc::new(StdMutex::new(RunScheduler::default())),
            debounce_armed: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            debounce_tasks: Arc::default(),
            logged_config_patterns: Arc::default(),
            logged_missing_config: Arc::new(AtomicBool::new(false)),
            analysis_runner: Arc::new(run_blocking_analysis),
        }
    }

    /// Whether the buffer of the document `key` has the content that the
    /// run of `evidence` read. A document that is not open has no buffer
    /// that can differ from the file.
    async fn run_read_buffer(&self, evidence: &RunEvidence, key: &Uri) -> bool {
        self.documents
            .read()
            .await
            .get(key)
            .is_none_or(|document| evidence.proves(key, document))
    }

    async fn code_action_file_content(&self, key: &Uri, file_path: &Path) -> String {
        let documents = self.documents.read().await;
        documents.get(key).map_or_else(
            || crate::position::read_document_text(file_path).unwrap_or_default(),
            |state| state.text.clone(),
        )
    }

    #[expect(
        clippy::unused_async,
        reason = "tower-lsp-server custom_method handlers are async methods"
    )]
    async fn issue_types(&self) -> Result<Vec<IssueTypeInfo>> {
        Ok(diagnostic_issue_types())
    }

    /// Re-drive `workspace/diagnostic/refresh` on demand.
    ///
    /// The editor's mute toggle changes only the client-side diagnostic filter
    /// (no server round-trip), so open-file pull diagnostics never re-render
    /// until the next edit. The client-side re-pull (`triggerPullDiagnosticRefresh`)
    /// is gated per document by `getProvider(document)`, which can silently
    /// match nothing; the server-driven refresh fires every registered provider
    /// via `getAllProviders()`, the SAME path proven to re-render after analysis
    /// and on `did_open`. Routing the un-hide through here makes revealing
    /// findings reliable, not best-effort (discussion #287).
    ///
    /// No-op for push-only clients: without pull diagnostics the editor
    /// re-publishes the push collection from its own cache, so a
    /// `workspace/diagnostic/refresh` would do nothing useful.
    #[expect(
        clippy::unused_async,
        reason = "tower-lsp-server custom_method handlers are async methods"
    )]
    async fn refresh_diagnostics(&self) -> Result<()> {
        if self.client_pulls.load(Ordering::SeqCst) {
            self.spawn_diagnostic_refresh();
        }
        Ok(())
    }

    /// Run an analysis without blocking the triggering notification handler.
    ///
    /// tower-lsp-server dispatches requests and notifications through one
    /// small concurrency-limited pool, so awaiting a full workspace analysis
    /// inline parks a dispatch slot for the whole run; a burst of workspace
    /// events would exhaust the pool and freeze `didChange`, hover, code
    /// actions, and shutdown behind serialized analyses. `analysis_guard`
    /// still prevents overlapping runs and `last_completed_epoch` coalesces
    /// queued runs whose epoch already completed.
    fn spawn_analysis(&self) {
        let server = self.clone();
        tokio::spawn(async move {
            server.run_analysis().await;
        });
    }

    /// Parse the project in the background so the first run starts warm.
    ///
    /// The prewarm takes the analysis slot before this returns, so every run
    /// waits for it and then reuses its sessions. It publishes nothing and
    /// leaves the startup gate armed: the first open still starts the first
    /// run, for the reason on `startup_analysis_started`. It runs only when
    /// sessions are kept and the workspace root has a `package.json`.
    async fn spawn_prewarm(&self) {
        let slot = Arc::clone(&self.analysis_guard).lock_owned().await;
        let root = match self.analysis_root().await {
            Ok(Some(root)) => root,
            Ok(None) => return,
            Err(problem) => {
                self.report_root_problem(problem).await;
                return;
            }
        };
        let run_options = self.run_options.read().await.clone();
        if !self.lock_sessions().is_enabled()
            || !root.join("package.json").is_file()
            || !config_requirement_met(&run_options, &root)
        {
            return;
        }
        let input = analysis::PrewarmInput {
            project_roots: find_project_roots(&root),
            run_options,
            inline_complexity_enabled: *self.inline_complexity_enabled.read().await,
            cancellation: Arc::clone(&self.cancellation),
            sessions: Arc::clone(&self.editor_sessions),
        };
        let client = self.client.clone();
        tokio::spawn(async move {
            let kept = tokio::task::spawn_blocking(move || analysis::prewarm_sessions(&input))
                .await
                .unwrap_or(0);
            drop(slot);
            client
                .log_message(
                    MessageType::INFO,
                    format!("fallow prewarmed {kept} project session(s)"),
                )
                .await;
        });
    }

    fn lock_sessions(&self) -> std::sync::MutexGuard<'_, session_store::EditorSessionStore> {
        self.editor_sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_scheduler(&self) -> std::sync::MutexGuard<'_, RunScheduler> {
        self.scheduler
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// A save, watched-file change or configuration change arrived. Bump the
    /// epoch, let the scheduler cancel a superseded run, and make sure a
    /// debounce task waits for the next run.
    fn note_workspace_event(&self) {
        {
            // One lock for both steps, so a run that starts in between
            // cannot cover the new epoch while missing the pending event.
            let mut scheduler = self.lock_scheduler();
            self.analysis_epoch.fetch_add(1, Ordering::SeqCst);
            scheduler.record_event(tokio::time::Instant::now());
        }
        self.spawn_debounced_analysis();
    }

    /// Start a task that runs the analysis at the scheduler deadline, unless
    /// such a task already waits.
    fn spawn_debounced_analysis(&self) {
        if self.debounce_armed.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(test)]
        self.debounce_tasks.enter();
        let server = self.clone();
        tokio::spawn(async move {
            server.debounce_then_run().await;
            #[cfg(test)]
            server.debounce_tasks.leave();
        });
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "the guard moves into the run, which holds it until the run ends"
    )]
    async fn debounce_then_run(&self) {
        loop {
            let deadline = self.lock_scheduler().run_deadline();
            match deadline {
                Some(deadline) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep_until(deadline).await;
                }
                Some(_) => {
                    let guard = self.analysis_guard.lock().await;
                    // An event while this task waited for the guard moved the
                    // deadline, so the debounce applies again.
                    if self
                        .lock_scheduler()
                        .run_deadline()
                        .is_some_and(|deadline| tokio::time::Instant::now() < deadline)
                    {
                        drop(guard);
                        continue;
                    }
                    // Disarm only while this task holds the guard: an event
                    // before this point is covered by this run, and an event
                    // after it arms one new task, which waits for this run.
                    self.debounce_armed.store(false, Ordering::SeqCst);
                    self.run_analysis_locked(guard).await;
                    return;
                }
                None => {
                    self.debounce_armed.store(false, Ordering::SeqCst);
                    // An event between the check above and the disarm saw the
                    // task as armed and did not start one.
                    let pending = self.lock_scheduler().run_deadline().is_some();
                    if !pending || self.debounce_armed.swap(true, Ordering::SeqCst) {
                        return;
                    }
                }
            }
        }
    }

    /// Resolve the canonical git toplevel for `root`, populating the cache
    /// on first call. Returns `None` if the workspace is not in a git
    /// repository or git is unavailable; callers should fall back to
    /// treating the workspace root as the toplevel for path joining.
    ///
    /// On the first successful resolution, emits a one-line WARN log when
    /// the toplevel differs from `root`. Doing the warning here (instead
    /// of on every `run_analysis`) means the user sees the message exactly
    /// once per LSP session in monorepo subdirectory workspaces. Without
    /// this gating the Output panel would fill with the same line every
    /// 500ms while the user works.
    async fn resolved_git_toplevel(&self, root: &Path) -> Option<PathBuf> {
        let cached = self.git_toplevel.read().await.clone();
        if let Some(t) = cached {
            return Some(t);
        }
        match resolve_git_toplevel(root) {
            Ok(t) => {
                if t.as_path() != root {
                    self.client
                        .log_message(
                            MessageType::WARNING,
                            format!(
                                "fallow workspace root ({}) is a subdirectory of git toplevel ({}). \
                                 Diagnostics for files outside the workspace are not produced; the \
                                 changedSince filter joins paths against the toplevel.",
                                root.display(),
                                t.display()
                            ),
                        )
                        .await;
                }
                *self.git_toplevel.write().await = Some(t.clone());
                Some(t)
            }
            Err(_) => None,
        }
    }

    /// The root of the next analysis, or why the analysis must skip it.
    /// The caller holds `analysis_guard`, so the run uses the real path that
    /// this call just resolved.
    ///
    /// A folder that did not exist at initialize is validated and resolved
    /// once it exists, as at initialize. While it does not exist, there is
    /// no root and the analysis does not run. A resolved root must still
    /// resolve to the same path (see `path_utils::moved_root_reason`).
    async fn analysis_root(&self) -> std::result::Result<Option<PathBuf>, RootProblem> {
        let refused = self.refused_root.read().await.clone();
        if let Some(problem) = refused {
            return Err(problem);
        }
        let pending = self.pending_root.read().await.clone();
        if let Some(spelled) = pending {
            match path_utils::resolve_folder(&spelled) {
                path_utils::FolderRoot::Absent => return Ok(None),
                path_utils::FolderRoot::Valid(root) => {
                    *self.root.write().await = Some(root.clone());
                    *self.pending_root.write().await = None;
                    self.clear_root_problem();
                    return Ok(Some(root));
                }
                path_utils::FolderRoot::Refused(message) => {
                    let problem = RootProblem {
                        message: format!("fallow does not analyze this workspace: {message}"),
                        show: true,
                    };
                    *self.root.write().await = None;
                    *self.pending_root.write().await = None;
                    *self.refused_root.write().await = Some(problem.clone());
                    return Err(problem);
                }
            }
        }
        let Some(root) = self.root.read().await.clone() else {
            return Ok(None);
        };
        match path_utils::moved_root_reason(&root) {
            None => {
                self.clear_root_problem();
                Ok(Some(root))
            }
            Some(message) => Err(RootProblem {
                message,
                show: false,
            }),
        }
    }

    /// Clear the published findings and the kept results while
    /// `requireConfigFile` stops the runs. A client with a summary of the
    /// cleared results gets an empty `fallow/analysisComplete`. The first
    /// skip logs the reason.
    async fn withdraw_for_missing_config(&self) {
        // No finding stays, whatever the content of a buffer is.
        self.publish_collected_diagnostics(
            FxHashMap::default(),
            &RunEvidence::content_independent(),
        )
        .await;
        if self.analysis.write().await.take().is_some() {
            let empty = analysis_complete_params(AnalysisCompleteInput::new(
                &fallow_api::EditorAnalysisResults::default(),
                &fallow_api::EditorDuplicationReport::default(),
            ));
            self.client
                .send_notification::<AnalysisComplete>(empty)
                .await;
            self.spawn_code_lens_refresh();
        }
        if !self.logged_missing_config.swap(true, Ordering::SeqCst) {
            self.client
                .log_message(
                    MessageType::INFO,
                    "fallow publishes no diagnostics: `requireConfigFile` is on and the \
                     workspace has no fallow config file",
                )
                .await;
        }
    }

    /// Report `problem` to the client, unless it is the last problem that
    /// the server reported.
    async fn report_root_problem(&self, problem: RootProblem) {
        {
            let mut reported = self
                .reported_root_problem
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if reported.as_ref() == Some(&problem) {
                return;
            }
            *reported = Some(problem.clone());
        }
        if problem.show {
            self.client
                .show_message(MessageType::ERROR, problem.message.clone())
                .await;
        }
        self.client
            .log_message(MessageType::ERROR, problem.message)
            .await;
    }

    /// Forget the last reported root problem, so that the next problem is
    /// reported again.
    fn clear_root_problem(&self) {
        *self
            .reported_root_problem
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    async fn run_analysis(&self) {
        if self.cancellation.load(Ordering::SeqCst) {
            return;
        }

        self.run_analysis_locked(self.analysis_guard.lock().await)
            .await;
    }

    async fn run_analysis_locked(&self, _guard: tokio::sync::MutexGuard<'_, ()>) {
        if self.cancellation.load(Ordering::SeqCst) {
            return;
        }

        let root = match self.analysis_root().await {
            Ok(Some(root)) => root,
            Ok(None) => return,
            Err(problem) => {
                self.lock_scheduler().clear_pending();
                self.report_root_problem(problem).await;
                return;
            }
        };

        let run_options = self.run_options.read().await.clone();
        if !config_requirement_met(&run_options, &root) {
            self.lock_scheduler().clear_pending();
            self.withdraw_for_missing_config().await;
            return;
        }
        self.logged_missing_config.store(false, Ordering::SeqCst);

        let (analysis_epoch, run_cancellation) = {
            let mut scheduler = self.lock_scheduler();
            let analysis_epoch = self.analysis_epoch.load(Ordering::SeqCst);
            if self.last_completed_epoch.load(Ordering::SeqCst) == analysis_epoch {
                scheduler.clear_pending();
                return;
            }
            (analysis_epoch, scheduler.start_run())
        };

        // Taken before the disk reads of the snapshot: a file whose
        // timestamps are settled before this time did not change since.
        let started_ns = fallow_types::source_fingerprint::now_ns();
        let start = self.snapshot_documents().await;

        self.client
            .log_message(MessageType::INFO, "Running fallow analysis...")
            .await;

        let project_roots = find_project_roots(&root);

        self.client
            .log_message(MessageType::INFO, "Analyzing workspace root")
            .await;

        let changed_since = self.changed_since.read().await.clone();
        let duplication_options = self.duplication_options.read().await.clone();
        let inline_complexity_enabled = *self.inline_complexity_enabled.read().await;
        let type_aware_sessions = Arc::clone(&self.type_aware_sessions);
        let type_aware_changes = {
            let mut pending = self
                .pending_type_aware_changes
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            std::mem::take(&mut *pending)
        };
        let attempted_type_aware_changes = type_aware_changes.clone();

        let resolved_toplevel = self.resolved_git_toplevel(&root).await;
        let blocking_root = root.clone();
        let blocking_toplevel = resolved_toplevel.clone();
        let cancellation = Arc::clone(&self.cancellation);
        let runner = Arc::clone(&self.analysis_runner);
        let sessions = Arc::clone(&self.editor_sessions);

        let join_result = tokio::task::spawn_blocking(move || {
            let input = BlockingAnalysisInput {
                project_roots,
                run_options,
                duplication_options,
                inline_complexity_enabled,
                type_aware_sessions,
                type_aware_changes,
                root: blocking_root,
                toplevel: blocking_toplevel,
                changed_since,
                cancellation,
                run_cancellation,
                sessions,
            };
            runner(&input)
        })
        .await;

        let outcome = self
            .complete_run(CompletedRun {
                result: join_result,
                root: &root,
                start,
                started_ns,
                analysis_epoch,
                attempted_type_aware_changes: &attempted_type_aware_changes,
            })
            .await;
        self.lock_scheduler().finish_run(outcome);
    }

    /// Publish a finished run, or report a cancelled or failed one. A run
    /// that did not finish returns its type-aware changes to the pending set:
    /// as they were when no type-aware pass used them, else as a full
    /// invalidation.
    async fn complete_run(&self, run: CompletedRun<'_>) -> RunOutcome {
        let (level, message, outcome) = match run.result {
            // A finished run publishes even when newer events arrived during
            // it. The staleness check for each document keeps its results off
            // buffers that do not have the content that the run read, and the
            // newer events have their own run. Without this, autosave faster than the analysis
            // would discard every run.
            Ok(Ok(output)) => {
                self.apply_analysis_output(output, run.root, run.start, run.started_ns)
                    .await;
                self.last_completed_epoch
                    .store(run.analysis_epoch, Ordering::SeqCst);
                return RunOutcome::Published;
            }
            Ok(Err(error)) if error.is_cancelled() => {
                if error.type_aware_changes_unused() {
                    requeue_unused_type_aware_changes(
                        &self.pending_type_aware_changes,
                        run.attempted_type_aware_changes,
                    );
                } else {
                    restore_failed_type_aware_changes(
                        &self.pending_type_aware_changes,
                        run.attempted_type_aware_changes,
                    );
                }
                (
                    MessageType::INFO,
                    "Cancelled a fallow analysis that a newer workspace event superseded"
                        .to_string(),
                    RunOutcome::Cancelled,
                )
            }
            Ok(Err(error)) => {
                restore_failed_type_aware_changes(
                    &self.pending_type_aware_changes,
                    run.attempted_type_aware_changes,
                );
                (
                    MessageType::ERROR,
                    format!("Analysis failed: {error}"),
                    RunOutcome::Failed,
                )
            }
            Err(error) => {
                restore_failed_type_aware_changes(
                    &self.pending_type_aware_changes,
                    run.attempted_type_aware_changes,
                );
                (
                    MessageType::ERROR,
                    format!("Analysis failed: {error}"),
                    RunOutcome::Failed,
                )
            }
        };
        self.client.log_message(level, message).await;
        outcome
    }

    /// The disk content of every open document at the start of a run, for
    /// the staleness check of the run.
    ///
    /// A document that is known to equal the disk needs no file read, for a
    /// client that reports file changes. The other documents are read on the
    /// blocking pool after the documents lock is dropped, and a confirmed
    /// match is remembered for that buffer.
    async fn snapshot_documents(&self) -> StartSnapshot {
        let (mut snapshot, checks, generation) = self.partition_documents().await;
        if checks.is_empty() {
            return snapshot;
        }
        let checked = tokio::task::spawn_blocking(move || document_state::check_disk(checks))
            .await
            .unwrap_or_default();
        self.remember_disk_matches(checked, generation, &mut snapshot)
            .await;
        snapshot
    }

    /// Split the open documents into documents with a known disk content
    /// and pending disk reads, with the disk generation at that moment.
    async fn partition_documents(
        &self,
    ) -> (StartSnapshot, Vec<document_state::PendingDiskCheck>, u64) {
        let documents = self.documents.read().await;
        let (snapshot, checks) = document_state::partition_document_snapshot(
            &documents,
            self.watched_file_registration.load(Ordering::SeqCst),
        );
        let generation = self.disk_generation.load(Ordering::SeqCst);
        drop(documents);
        (snapshot, checks, generation)
    }

    /// Add the disk reads to `snapshot`, and mark a document clean when its
    /// buffer still has the content that matched the disk and no
    /// watched-file event arrived after `generation_before_reads`.
    async fn remember_disk_matches(
        &self,
        checked: Vec<document_state::DiskCheck>,
        generation_before_reads: u64,
        snapshot: &mut StartSnapshot,
    ) {
        let mut documents = self.documents.write().await;
        let reads_are_current =
            self.disk_generation.load(Ordering::SeqCst) == generation_before_reads;
        for check in checked {
            if reads_are_current
                && check.disk == Some(check.buffer)
                && let Some(live) = documents.get_mut(&check.key)
                && live.content_hash == check.buffer
            {
                live.known_clean = true;
            }
            snapshot.insert(check.key, check.disk);
        }
        drop(documents);
    }

    /// Record the current content of `paths`. Returns for each path whether
    /// the content differs from the last record.
    async fn record_disk_contents(&self, paths: Vec<PathBuf>) -> Vec<bool> {
        let count = paths.len();
        let read_number = self
            .disk_fingerprints
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .begin_read();
        // The reads run without the store lock, so an event handler that
        // takes the lock never waits for disk reads.
        let Ok(read) = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .map(|path| {
                    let fingerprint = disk_fingerprints::read_fingerprint(&path);
                    (path, fingerprint)
                })
                .collect::<Vec<_>>()
        })
        .await
        else {
            return vec![true; count];
        };
        let mut store = self
            .disk_fingerprints
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        read.into_iter()
            .map(|(path, fingerprint)| store.update(&path, fingerprint, read_number))
            .collect()
    }

    /// Keep the watched-file events that change a file. A changed event for
    /// the same content as the last record starts no run. A created or
    /// deleted file, and a file that the server cannot read, always count.
    async fn changed_content_events(&self, events: Vec<FileEvent>) -> Vec<FileEvent> {
        let compare = events.len() <= disk_fingerprints::MAX_COMPARED_EVENTS;
        let mut compared = Vec::new();
        {
            let mut store = self
                .disk_fingerprints
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if compare {
                for (index, event) in events.iter().enumerate() {
                    let Some(path) = event.uri.to_file_path() else {
                        continue;
                    };
                    // A created file always counts, and its content is the
                    // record for the next changed event.
                    if event.typ != FileChangeType::CHANGED {
                        store.forget(&path);
                    }
                    if event.typ != FileChangeType::DELETED {
                        compared.push((index, path.into_owned()));
                    }
                }
            } else {
                // A large batch, such as a branch switch, counts as a change.
                store.clear();
            }
        }
        let (indexes, paths): (Vec<usize>, Vec<PathBuf>) = compared.into_iter().unzip();
        let unchanged_indexes: FxHashSet<usize> = indexes
            .into_iter()
            .zip(self.record_disk_contents(paths).await)
            .filter_map(|(index, changed)| {
                (!changed && events[index].typ == FileChangeType::CHANGED).then_some(index)
            })
            .collect();
        let unchanged = unchanged_indexes.len();
        let kept: Vec<FileEvent> = events
            .into_iter()
            .enumerate()
            .filter_map(|(index, event)| (!unchanged_indexes.contains(&index)).then_some(event))
            .collect();
        self.log_watched_events(&kept, unchanged).await;
        kept
    }

    /// Name the files whose events start a run, so a trace shows the source
    /// of a run, and count the skipped events.
    async fn log_watched_events(&self, changed: &[FileEvent], unchanged: usize) {
        const NAMED_FILES: usize = 3;
        let root = self.root.read().await.clone();
        let names: Vec<String> = changed
            .iter()
            .take(NAMED_FILES)
            .map(|event| match event.uri.to_file_path() {
                Some(path) => root
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(&path)
                    .display()
                    .to_string(),
                None => event.uri.as_str().to_string(),
            })
            .collect();
        let mut parts = Vec::new();
        if !names.is_empty() {
            let more = changed.len().saturating_sub(NAMED_FILES);
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            parts.push(format!(
                "Files changed on disk: {}{suffix}",
                names.join(", ")
            ));
        }
        let skipped = self
            .skipped_event_log
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .note(unchanged, std::time::Instant::now());
        if let Some(skipped) = skipped {
            parts.push(format!(
                "Skipped {skipped} watched-file event(s) without a content change"
            ));
        }
        let message = parts.join(". ");
        if !message.is_empty() {
            // The event handler does not wait for the client to read the log.
            let client = self.client.clone();
            tokio::spawn(async move { client.log_message(MessageType::LOG, message).await });
        }
    }

    /// The client saved the document `key`, so its buffer equals the file
    /// on disk.
    async fn mark_document_saved(&self, key: &Uri) {
        if let Some(state) = self.documents.write().await.get_mut(key) {
            state.known_clean = true;
        }
    }

    /// The files of these document keys changed on disk, so an open buffer
    /// for one of them is no longer known to match.
    async fn mark_documents_changed_on_disk(&self, keys: impl Iterator<Item = Uri>) {
        let mut documents = self.documents.write().await;
        self.disk_generation.fetch_add(1, Ordering::SeqCst);
        for key in keys {
            if let Some(state) = documents.get_mut(&key) {
                state.known_clean = false;
            }
        }
    }

    /// Publish diagnostics and cache the results from a completed analysis,
    /// logging config / changed-since messages and firing the completion
    /// notification + code-lens refresh.
    async fn apply_analysis_output(
        &self,
        output: BlockingAnalysisOutput,
        root: &Path,
        start: StartSnapshot,
        started_ns: u64,
    ) {
        if self.cancellation.load(Ordering::SeqCst) {
            return;
        }

        for (level, msg) in output.config_messages {
            self.client.log_message(level, msg).await;
        }

        if let Some((level, msg)) = output.changed_message {
            self.client.log_message(level, msg).await;
        }

        for line in self.new_config_pattern_log_lines(&output.unmatched_config_patterns) {
            self.client.log_message(MessageType::WARNING, line).await;
        }

        let mut all_diagnostics =
            diagnostics::build_diagnostics(diagnostics::DiagnosticInput::new(
                &output.analysis.results,
                &output.analysis.duplication,
                root,
            ));
        attach_changed_since_data(
            &mut all_diagnostics,
            output.applied_changed_since.as_deref(),
        );
        attach_package_changed_since_data(&mut all_diagnostics, &output.package_scopes);
        // After the `changedSince` stamp: a config pattern is not a finding in
        // a changed file, so the scope does not apply to it.
        config_patterns::push_diagnostics(&mut all_diagnostics, &output.unmatched_config_patterns);
        let evidence = self
            .run_evidence(
                RunEvidence::new(start, output.source_hashes, started_ns),
                &all_diagnostics,
            )
            .await;
        self.publish_collected_diagnostics(all_diagnostics, &evidence)
            .await;

        let package_baselines = package_baseline_statuses(&output.package_scopes, root);
        let complete_params = analysis_complete_params(
            AnalysisCompleteInput::new(&output.analysis.results, &output.analysis.duplication)
                .with_changed_since_scope(output.changed_since_scope.as_ref())
                .with_package_baselines(&package_baselines),
        );
        *self.analysis.write().await = Some(
            LspAnalysisSnapshot::new(
                output.analysis.results,
                output.analysis.duplication,
                output.inline_complexity,
            )
            .with_evidence(evidence),
        );

        self.client
            .send_notification::<AnalysisComplete>(complete_params)
            .await;

        self.spawn_code_lens_refresh();

        self.client
            .log_message(MessageType::INFO, "Analysis complete")
            .await;
    }

    /// The log lines for unlocated config patterns, or nothing when the run
    /// has the same lines as the last run that logged.
    fn new_config_pattern_log_lines(
        &self,
        patterns: &[config_patterns::UnmatchedConfigPattern],
    ) -> Vec<String> {
        let lines = config_patterns::unlocated_log_lines(patterns);
        let mut logged = self
            .logged_config_patterns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *logged == lines {
            return Vec::new();
        }
        logged.clone_from(&lines);
        lines
    }

    /// Complete the evidence of a run with a disk read of each file that
    /// the analysis did not parse and that the publish decides on: a file
    /// with diagnostics now or in the previous run, and each open document.
    async fn run_evidence(
        &self,
        mut evidence: RunEvidence,
        diagnostics_by_file: &FxHashMap<Uri, Vec<Diagnostic>>,
    ) -> RunEvidence {
        let previous = self.previous_diagnostic_uris.read().await;
        let documents = self.documents.read().await;
        let unparsed: Vec<Uri> = diagnostics_by_file
            .keys()
            .chain(previous.iter())
            .chain(documents.keys())
            .collect::<FxHashSet<&Uri>>()
            .into_iter()
            .filter(|key| !evidence.parsed_file(key))
            .cloned()
            .collect();
        drop(documents);
        drop(previous);
        if unparsed.is_empty() {
            return evidence;
        }
        tokio::task::spawn_blocking(move || {
            evidence.read_unparsed(unparsed.iter());
            evidence
        })
        .await
        .unwrap_or_default()
    }

    /// Publish the diagnostics of a run. `diagnostics_by_file` is keyed by
    /// document key, which is the URI that `Uri::from_file_path` gives.
    async fn publish_collected_diagnostics(
        &self,
        diagnostics_by_file: FxHashMap<Uri, Vec<Diagnostic>>,
        evidence: &RunEvidence,
    ) {
        let disabled = self.disabled_diagnostic_codes.read().await.clone();

        let live_documents: Documents = self.documents.read().await.clone();
        let context = PublishContext {
            disabled: &disabled,
            evidence,
            live_documents: &live_documents,
        };

        // One cache lock for the whole run. The plan owns the messages, so no
        // lock is held while they go out.
        let plan = {
            let mut cache = self.cached_diagnostics.write().await;
            plan_new_diagnostics(&mut cache, diagnostics_by_file, &context)
        };
        let mut new_uris = plan.new_uris;
        let changed_uris = plan.publishes.len();

        // Live-document URIs pushed while the client had not pulled yet. The
        // first-pull transition clears push diagnostics for open documents,
        // but a pull landing mid-loop cannot clear pushes emitted after its
        // clear; those URIs are re-cleared below once the flip is observed.
        let mut pushed_live_uris: Vec<Uri> = Vec::new();
        for planned in plan.publishes {
            let has_findings = !planned.diagnostics.is_empty();
            if let Some(uri) = self.push_planned(planned).await
                && has_findings
            {
                pushed_live_uris.push(uri);
            }
        }

        let clears = {
            let previous_uris = self.previous_diagnostic_uris.read().await;
            let mut cache = self.cached_diagnostics.write().await;
            plan_clears(&mut cache, &previous_uris, &mut new_uris, &context)
        };
        let cache_changed = changed_uris > 0 || !clears.is_empty();
        for planned in clears {
            self.push_planned(planned).await;
        }

        *self.previous_diagnostic_uris.write().await = new_uris;

        // A pull client re-pulls on the refresh. When no cache entry changed,
        // what it holds is still current, so the refresh is skipped.
        if cache_changed && self.client_pulls.load(Ordering::SeqCst) {
            // The first pull landed mid-loop: its open-document clear ran
            // before some pushes above, so those would otherwise double with
            // the pull namespace forever (subsequent runs skip live-document
            // pushes and clears). Re-clear only the push namespace; the pull
            // cache stays authoritative.
            for uri in pushed_live_uris {
                self.client.publish_diagnostics(uri, vec![], None).await;
            }
            self.spawn_diagnostic_refresh();
        }
    }

    /// Push one planned publish unless a pull client reads it from the cache.
    /// Returns the URI when the push went to an open document.
    ///
    /// `client_pulls` is read again for each message: the first
    /// `textDocument/diagnostic` request can arrive while a run publishes,
    /// and it moves the client into pull mode mid-run.
    async fn push_planned(&self, planned: PlannedPublish) -> Option<Uri> {
        if self.client_pulls.load(Ordering::SeqCst) && planned.is_live {
            return None;
        }
        let live_uri = planned.is_live.then(|| planned.uri.clone());
        self.client
            .publish_diagnostics(planned.uri, planned.diagnostics, planned.version)
            .await;
        live_uri
    }

    /// Fire `workspace/diagnostic/refresh` without blocking on the client's
    /// response. The refresh is a server-to-client request that
    /// `tower-lsp-server` resolves only once the client replies; awaiting it
    /// inline would let a slow or unresponsive client stall `run_analysis`
    /// (which holds `analysis_guard`) and delay the `fallow/analysisComplete`
    /// signal. Spawning keeps the request on the wire while decoupling analysis
    /// throughput from client responsiveness.
    fn spawn_diagnostic_refresh(&self) {
        let client = self.client.clone();
        tokio::spawn(async move {
            let _ = client.workspace_diagnostic_refresh().await;
        });
    }

    /// Fire `workspace/codeLens/refresh` detached, for the same reason as
    /// [`Self::spawn_diagnostic_refresh`]: it is a server-to-client request whose
    /// reply must not gate `run_analysis` completion.
    fn spawn_code_lens_refresh(&self) {
        let client = self.client.clone();
        tokio::spawn(async move {
            let _ = client.code_lens_refresh().await;
        });
    }
}

/// Run the bundled LSP server over stdio and return the process exit code.
///
/// The standalone `fallow-lsp` binary and the multicall `fallow lsp-server`
/// subcommand both delegate here, so the runtime construction, stdio wiring,
/// and version-probe semantics stay identical regardless of entry point. A
/// dedicated multi-threaded runtime is built here (rather than via
/// `#[tokio::main]`) so the synchronous CLI can call this without an ambient
/// async context.
pub fn run_stdio_server() -> std::process::ExitCode {
    // Honor `--version` / `-V` / `-v` before starting the stdio server. Without
    // this the server reads stdin, hits EOF, and exits silently, so a version
    // probe (the VS Code extension's binary-skew check) gets no output. Match
    // the CLI's clap output shape (`<bin> <version>`) so consumers can parse it.
    // The multicall entry passes argv as `fallow lsp-server --version`, which
    // still matches here because the scan skips only the program name.
    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V" || arg == "-v")
    {
        #[expect(
            clippy::print_stdout,
            reason = "version query writes to stdout by design"
        )]
        {
            println!("fallow-lsp {}", env!("CARGO_PKG_VERSION"));
        }
        return std::process::ExitCode::SUCCESS;
    }

    let runtime = match runtime::build_server_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            #[expect(
                clippy::print_stderr,
                reason = "startup failure diagnostic writes to stderr by design"
            )]
            {
                eprintln!("fallow-lsp: failed to start tokio runtime: {error}");
            }
            return std::process::ExitCode::FAILURE;
        }
    };

    runtime.block_on(serve_stdio());
    std::process::ExitCode::SUCCESS
}

/// Serve the language server over stdin/stdout until the client closes the
/// stream. Split out of [`run_stdio_server`] so runtime construction stays
/// synchronous.
async fn serve_stdio() {
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    // The builder alone keeps INFO and above. The target filter decides.
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .finish()
        .with(stderr_log::stderr_log_filter(
            std::env::var("RUST_LOG").ok().as_deref(),
        ))
        .init();

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::build(FallowLspServer::new)
        .custom_method("fallow/issueTypes", FallowLspServer::issue_types)
        .custom_method(
            "fallow/refreshDiagnostics",
            FallowLspServer::refresh_diagnostics,
        )
        .finish();

    Server::new(stdin, stdout, socket).serve(service).await;
}

/// Whether `options` let the server analyze `root`. With
/// `requireConfigFile`, the root needs a `configPath` or a config file that
/// config discovery finds from the root.
fn config_requirement_met(options: &LspInitializationOptions, root: &Path) -> bool {
    !options.require_config_file
        || options
            .config_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty())
        || fallow_api::find_config_file(root).is_some()
}

/// Resolve the single analysis root for an LSP run: the canonicalized
/// workspace root.
///
/// The LSP analyzes the workspace root ONCE over the whole tree, matching the
/// CLI (`fallow dead-code` loads one config via `find_and_load(root)` and runs one
/// `analyze_full` pass). `analyze_full` is already workspace-aware: it discovers
/// every workspace package and runs `run_workspace_fast` per package for plugin
/// and script detection, so a single root pass covers all sub-package source
/// files, all per-package plugin configs, and full cross-package reachability.
///
/// The root is canonicalized so it agrees with the canonical `git_toplevel`
/// used by the `--changed-since` filter; otherwise file paths in
/// `AnalysisResults` and the changed-files set start from different prefixes
/// for the same files (e.g. `/tmp/x` vs `/private/tmp/x` on macOS) and the
/// filter silently drops everything.
///
/// Earlier revisions returned the workspace root plus every sub-package and
/// re-ran the entire pipeline per root (issue #971). That re-walked overlapping
/// files once per root, and analyzing a sub-package in isolation lost
/// cross-package reachability, surfacing false-positive `unused-export`
/// findings the root pass resolves. Single-root removes both and keeps the LSP
/// in agreement with the CLI. A `Vec` is returned (always length one) so the
/// caller's accumulate-then-publish structure stays uniform.
fn find_project_roots(workspace_root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let root = canonicalize_for_lsp(workspace_root);
    vec![root]
}

/// The debounce tasks alive now, and the most that were alive at one time.
#[cfg(test)]
#[derive(Debug, Default)]
struct DebounceTaskCount {
    live: std::sync::atomic::AtomicUsize,
    peak: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl DebounceTaskCount {
    fn enter(&self) {
        let live = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(live, Ordering::SeqCst);
    }

    fn leave(&self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "tests_byte_order_mark.rs"]
mod byte_order_mark_tests;

#[cfg(test)]
#[path = "tests_clone_columns.rs"]
mod clone_columns_tests;

#[cfg(test)]
#[path = "tests_production_rules.rs"]
mod production_rules_tests;

#[cfg(test)]
#[path = "tests_watched_files.rs"]
mod watched_files_tests;

#[cfg(test)]
#[path = "tests_document_staleness.rs"]
mod document_staleness_tests;

#[cfg(test)]
#[path = "tests_require_config.rs"]
mod require_config_tests;
