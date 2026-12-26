//! How the server ties the results of a run to the open documents: the
//! disk reads at the start and the end of a run, the URI spelling of the
//! client, and the checks that a notification or a request makes against
//! the last run. See "Document identity" and "Document staleness" in
//! `docs/reference/lsp-internals.md`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use ls_types::{
    Diagnostic, DidChangeWatchedFilesRegistrationOptions, FileSystemWatcher, GlobPattern,
    MessageType, Registration, Uri,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::document_state::{self, DocumentState, Documents, RunEvidence, StartSnapshot};
use crate::session_store::{SESSION_REUSE_ENV, session_reuse_allowed};
use crate::{
    FallowLspServer, RootProblem, WATCHED_FILES_METHOD, WATCHED_FILES_REGISTRATION_ID, analysis,
    path_utils, watched_file_globs_for_root,
};

impl FallowLspServer {
    /// Register `workspace/didChangeWatchedFiles` detached so `initialized`
    /// returns immediately and stdin EOF never hangs waiting for a response.
    pub(super) fn spawn_watched_file_registration(&self) {
        let server = self.clone();
        tokio::spawn(async move {
            let root = server.root.read().await.clone();
            let watchers = watched_file_globs_for_root(root.as_deref())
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
            match server.client.register_capability(vec![registration]).await {
                Ok(()) => {
                    let reuse =
                        session_reuse_allowed(std::env::var(SESSION_REUSE_ENV).ok().as_deref());
                    // Invalidate any pre-registration `known_clean` flags and bump
                    // `disk_generation` before enabling watcher-dependent trust so
                    // saves made before registration cannot suppress disk reads.
                    let mut open_buffers = server.open_buffers.write().await;
                    let mut documents = server.documents.write().await;
                    server.disk_generation.fetch_add(1, Ordering::SeqCst);
                    for state in open_buffers.values_mut() {
                        state.known_clean = false;
                    }
                    for state in documents.values_mut() {
                        state.known_clean = false;
                    }
                    let (released, enabled) = {
                        let mut sessions = server.lock_sessions();
                        if server.cancellation.load(Ordering::SeqCst) {
                            drop(sessions);
                            (Vec::new(), false)
                        } else {
                            server
                                .watched_file_registration
                                .store(true, Ordering::SeqCst);
                            let released = sessions.set_enabled(reuse);
                            drop(sessions);
                            (released, true)
                        }
                    };
                    drop(documents);
                    drop(open_buffers);
                    analysis::flush_sessions(released);
                    if enabled
                        && server.prewarm.load(Ordering::SeqCst)
                        && !server.startup_analysis_started.load(Ordering::SeqCst)
                    {
                        server.spawn_prewarm().await;
                    }
                }
                Err(error) => {
                    // Without the events, a buffer that is marked as equal to
                    // the disk can be out of date, so each run reads the disk.
                    server
                        .watched_file_registration
                        .store(false, Ordering::SeqCst);
                    server
                        .client
                        .log_message(
                            MessageType::WARNING,
                            format!("could not register watched files: {error}"),
                        )
                        .await;
                }
            }
        });
    }
    /// Convert a client URI to the canonical physical document key used across
    /// all server maps (`documents`, `cached_diagnostics`, `RunEvidence`,
    /// `previous_diagnostic_uris`, and `client_spellings`).
    pub(super) async fn document_key(&self, uri: &Uri) -> Uri {
        let alias = self.root_alias.read().await;
        document_state::document_key_with_alias(uri, alias.as_ref())
    }

    /// Record the resolved physical workspace root together with the client's
    /// logical spelling when they differ, migrating any documents and spellings
    /// opened while the root was still pending.
    pub(super) async fn set_workspace_root(&self, logical: Option<PathBuf>, physical: PathBuf) {
        let alias = logical
            .and_then(|spelled| document_state::WorkspaceRootAlias::new(spelled, physical.clone()));
        *self.root_alias.write().await = alias.clone();
        *self.root.write().await = Some(physical);

        let Some(alias) = alias else {
            return;
        };

        // Global lock order: open_buffers -> documents -> client_spellings.
        let open_buffers = self.open_buffers.read().await;
        let mut documents = self.documents.write().await;
        let mut spellings = self.client_spellings.write().await;

        let previous_documents = std::mem::take(&mut *documents);
        let previous_spellings = std::mem::take(&mut *spellings);

        for (old_key, spelling) in previous_spellings {
            let new_key = document_state::document_key_with_alias(&old_key, Some(&alias));
            let default_uri = document_state::logical_uri_with_alias(&new_key, Some(&alias));
            if spelling != default_uri {
                spellings.insert(new_key, spelling);
            }
        }

        if open_buffers.is_empty() {
            for (old_key, state) in previous_documents {
                let new_key = document_state::document_key_with_alias(&old_key, Some(&alias));
                let default_uri = document_state::logical_uri_with_alias(&new_key, Some(&alias));
                if old_key != default_uri && !spellings.contains_key(&new_key) {
                    spellings.insert(new_key.clone(), old_key);
                }
                documents.insert(new_key, state);
            }
        } else {
            let mut affected_keys: FxHashSet<Uri> = FxHashSet::default();
            for client_uri in open_buffers.keys() {
                let new_key = document_state::document_key_with_alias(client_uri, Some(&alias));
                let default_uri = document_state::logical_uri_with_alias(&new_key, Some(&alias));
                if *client_uri != default_uri && !spellings.contains_key(&new_key) {
                    spellings.insert(new_key.clone(), client_uri.clone());
                }
                affected_keys.insert(new_key);
            }
            for key in affected_keys {
                sync_key_state(
                    &key,
                    &open_buffers,
                    &mut documents,
                    &spellings,
                    Some(&alias),
                );
            }
        }
        drop(spellings);
        drop(documents);
        drop(open_buffers);
    }

    /// Return a moved-root error message if a pinned logical workspace symlink
    /// no longer resolves to the pinned physical root.
    pub(super) async fn workspace_alias_moved_reason(&self) -> Option<String> {
        let alias = self.root_alias.read().await.clone()?;
        tokio::task::spawn_blocking(move || {
            path_utils::moved_alias_reason(alias.logical(), alias.physical())
        })
        .await
        .ok()
        .flatten()
    }

    /// Drop stale cached analysis results and clear published diagnostics when
    /// the workspace root has moved or its symlink has been retargeted.
    pub(super) async fn invalidate_for_moved_root(&self) {
        self.analysis.write().await.take();
        self.publish_collected_diagnostics(
            FxHashMap::default(),
            &RunEvidence::content_independent(),
        )
        .await;
    }

    /// Verify that a symlinked workspace root still resolves to its pinned
    /// physical target. When it has been retargeted, invalidate stale cached
    /// results, report the problem once, and return `false`.
    pub(super) async fn ensure_workspace_alias_intact(&self) -> bool {
        let Some(message) = self.workspace_alias_moved_reason().await else {
            return true;
        };
        self.invalidate_for_moved_root().await;
        self.report_root_problem(RootProblem {
            message,
            show: false,
        })
        .await;
        false
    }

    /// Record an opened or changed buffer under its exact client URI spelling
    /// and update the canonical key view without clobbering concurrent opens
    /// under another spelling of the same file.
    async fn upsert_open_buffer(&self, uri: &Uri, version: i32, text: String) -> (Uri, u64) {
        let alias = self.root_alias.read().await.clone();
        let key = document_state::document_key_with_alias(uri, alias.as_ref());
        let document = DocumentState::new(version, text);
        let buffer = document.content_hash;
        {
            let mut open_buffers = self.open_buffers.write().await;
            let mut documents = self.documents.write().await;
            let spellings = self.client_spellings.read().await;
            open_buffers.insert(uri.clone(), document);
            sync_key_state(
                &key,
                &open_buffers,
                &mut documents,
                &spellings,
                alias.as_ref(),
            );
            drop(spellings);
            drop(documents);
            drop(open_buffers);
        }
        (key, buffer)
    }

    /// Handle `textDocument/didOpen`: record the buffer, adopt its client URI
    /// spelling, clear pull-client pushes, and start analysis when needed.
    pub(super) async fn handle_did_open(&self, uri: Uri, version: i32, text: String) {
        let (key, buffer) = self.upsert_open_buffer(&uri, version, text).await;
        self.adopt_client_spelling(&key, &uri, version, buffer)
            .await;

        if self.client_pulls.load(Ordering::SeqCst) {
            self.client
                .publish_diagnostics(uri, vec![], Some(version))
                .await;
            self.spawn_diagnostic_refresh();
        }

        if !self.startup_analysis_started.swap(true, Ordering::SeqCst) {
            self.spawn_analysis();
        } else if self.diagnostics_are_for_other_content(&key, buffer).await {
            // The last run did not prove the content of this file, for
            // example because the file changed just before the run. A run
            // with the document open reads its disk content at the start.
            self.note_workspace_event();
        }
    }

    /// Handle `textDocument/didChange`: update the buffer and re-run if the
    /// buffer now matches what the last run read.
    pub(super) async fn handle_did_change(&self, uri: &Uri, version: i32, text: String) {
        let (key, buffer) = self.upsert_open_buffer(uri, version, text).await;
        if self.last_run_read(&key, buffer).await
            && self.diagnostics_are_for_other_content(&key, buffer).await
        {
            // The buffer differed from the file when the last run published,
            // so the document did not get the results of that run, and now has
            // the content that the run read again. Nothing else starts a run
            // for a buffer that equals the file.
            self.note_workspace_event();
        }
    }

    /// Remove `uri` from open buffers and keep client spellings and push cache
    /// consistent for any remaining open spelling of the same file.
    pub(super) async fn handle_did_close(&self, uri: &Uri) {
        let alias = self.root_alias.read().await.clone();
        let key = document_state::document_key_with_alias(uri, alias.as_ref());
        let remaining = {
            let mut open_buffers = self.open_buffers.write().await;
            let mut documents = self.documents.write().await;
            let spellings = self.client_spellings.read().await;
            open_buffers.remove(uri);
            let remaining = sync_key_state(
                &key,
                &open_buffers,
                &mut documents,
                &spellings,
                alias.as_ref(),
            );
            drop(spellings);
            drop(documents);
            drop(open_buffers);
            remaining
        };
        if let Some(remaining_uri) = remaining {
            let remaining_state = self.open_buffers.read().await.get(&remaining_uri).cloned();
            if let Some(remaining) = remaining_state {
                self.adopt_client_spelling(
                    &key,
                    &remaining_uri,
                    remaining.version,
                    remaining.content_hash,
                )
                .await;
            }
            return;
        }
        self.forget_unused_spelling(&key).await;
        // For a pull client, `didOpen` and the first pull cleared the push
        // diagnostics of an open document, and a closed document gets only
        // pushes. The next run must push its diagnostics again.
        self.cached_diagnostics.write().await.forget_push(&key);
        if self.has_diagnostics_of_a_deleted_file(&key).await {
            // The editor closes the tab of a deleted file, and a client
            // without watched files sends no other event for it. The run
            // clears the diagnostics.
            self.note_workspace_event();
        }
    }

    /// Whether the server holds diagnostics for `key` and its file is gone.
    async fn has_diagnostics_of_a_deleted_file(&self, key: &Uri) -> bool {
        let is_listed = self.previous_diagnostic_uris.read().await.contains(key);
        if !is_listed && !self.cached_diagnostics.read().await.contains(key) {
            return false;
        }
        let Some(path) = document_state::file_path(key) else {
            return false;
        };
        tokio::task::spawn_blocking(move || matches!(path.try_exists(), Ok(false)))
            .await
            .unwrap_or(false)
    }

    /// Read the open buffer for `uri`, preferring the exact client URI spelling
    /// when concurrent opens exist and falling back to the canonical `key`.
    pub(super) async fn document_for_request(&self, uri: &Uri, key: &Uri) -> Option<DocumentState> {
        let exact = self.open_buffers.read().await.get(uri).cloned();
        if exact.is_some() {
            return exact;
        }
        self.documents.read().await.get(key).cloned()
    }

    /// Build an owned Code Lens snapshot for `uri` under short async read locks.
    ///
    /// Returns `None` when analysis is absent, the buffer no longer matches
    /// the last analyzed content, or the file has no Code Lens candidates.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "RwLock guards stay scoped to snapshot extraction before spawn_blocking"
    )]
    pub(super) async fn code_lens_snapshot(
        &self,
        uri: &Uri,
    ) -> Option<(crate::code_lens::CodeLensSnapshot, Uri, Option<i32>, u64)> {
        let key = self.document_key(uri).await;
        let file_path = crate::document_path(&key)?;
        let analysis = self.analysis.read().await;
        let analysis = analysis.as_ref()?;
        let snapshot_id = analysis.snapshot_id;
        // A lens sits on a line of the last run.
        let open_document = self.document_for_request(uri, &key).await;
        if let Some(document) = &open_document
            && !analysis.evidence.proves(&key, document)
        {
            return None;
        }
        let expected_version = open_document.as_ref().map(|doc| doc.version);
        let alias = self.root_alias.read().await.clone();
        let documents = self.documents.read().await;
        let spellings = self.client_spellings.read().await;
        let commands = *self.client_lens_commands.read().await;
        let snapshot = crate::code_lens::CodeLensSnapshot::from_input(
            crate::code_lens::CodeLensInput::new(
                &analysis.results,
                &analysis.inline_complexity,
                &file_path,
                uri,
            )
            .with_uri_mapping(alias.as_ref(), &documents, &spellings)
            .with_commands(commands),
            open_document.map(|doc| doc.text),
        );
        (!snapshot.is_empty()).then_some((snapshot, key, expected_version, snapshot_id))
    }

    /// Re-verify after `spawn_blocking` completes that the published analysis
    /// snapshot identity and open document version have not changed.
    #[expect(
        clippy::significant_drop_tightening,
        reason = "analysis read guard validates both snapshot identity and document evidence"
    )]
    pub(super) async fn code_lens_snapshot_still_current(
        &self,
        uri: &Uri,
        key: &Uri,
        expected_version: Option<i32>,
        expected_snapshot_id: u64,
    ) -> bool {
        let analysis = self.analysis.read().await;
        let Some(analysis) = analysis.as_ref() else {
            return false;
        };
        if analysis.snapshot_id != expected_snapshot_id {
            return false;
        }
        let current = self.document_for_request(uri, key).await;
        if current.as_ref().map(|doc| doc.version) != expected_version {
            return false;
        }
        if let Some(document) = &current {
            return analysis.evidence.proves(key, document);
        }
        true
    }

    /// Whether the buffer for `uri` (or `key`) has the content that the run of
    /// `evidence` read. A document that is not open has no buffer that can
    /// differ from the file.
    pub(super) async fn run_read_buffer_for_uri(
        &self,
        evidence: &RunEvidence,
        uri: &Uri,
        key: &Uri,
    ) -> bool {
        self.document_for_request(uri, key)
            .await
            .is_none_or(|document| evidence.proves(key, &document))
    }

    /// The client saved the document at `uri`, so its buffer equals the file
    /// on disk.
    pub(super) async fn mark_document_saved(&self, uri: &Uri, key: &Uri) {
        let alias = self.root_alias.read().await.clone();
        let mut open_buffers = self.open_buffers.write().await;
        let mut documents = self.documents.write().await;
        let spellings = self.client_spellings.read().await;
        if let Some(state) = open_buffers.get_mut(uri) {
            state.known_clean = true;
            sync_key_state(
                key,
                &open_buffers,
                &mut documents,
                &spellings,
                alias.as_ref(),
            );
        } else if let Some(state) = documents.get_mut(key) {
            state.known_clean = true;
        }
        drop(spellings);
        drop(documents);
        drop(open_buffers);
    }

    /// The files of these document keys changed on disk, so open buffers for
    /// them are no longer known to match.
    pub(super) async fn mark_documents_changed_on_disk(&self, keys: impl Iterator<Item = Uri>) {
        let alias = self.root_alias.read().await.clone();
        let changed_keys: FxHashSet<Uri> = keys.collect();
        let mut open_buffers = self.open_buffers.write().await;
        let mut documents = self.documents.write().await;
        self.disk_generation.fetch_add(1, Ordering::SeqCst);
        for (uri, state) in open_buffers.iter_mut() {
            let key = document_state::document_key_with_alias(uri, alias.as_ref());
            if changed_keys.contains(&key) {
                state.known_clean = false;
            }
        }
        drop(open_buffers);
        for key in &changed_keys {
            if let Some(state) = documents.get_mut(key) {
                state.known_clean = false;
            }
        }
        drop(documents);
    }

    /// Whether the last run read the content with the hash `buffer` for the
    /// document `key`.
    async fn last_run_read(&self, key: &Uri, buffer: u64) -> bool {
        self.analysis
            .read()
            .await
            .as_ref()
            .is_some_and(|analysis| analysis.evidence.content(key) == Some(buffer))
    }

    /// Whether the server has diagnostics for the document `key`, or
    /// withheld diagnostics from it, and they do not belong to the content
    /// with the hash `buffer`. A pull request gets no diagnostics for such
    /// a buffer.
    async fn diagnostics_are_for_other_content(&self, key: &Uri, buffer: u64) -> bool {
        {
            let cache = self.cached_diagnostics.read().await;
            if cache.diagnostics_for(key, buffer).is_some() {
                return false;
            }
            if cache.contains(key) {
                return true;
            }
        }
        self.previous_diagnostic_uris.read().await.contains(key)
    }

    /// Use the URI spelling `uri` of the client for every later message
    /// about the document `key`.
    ///
    /// The diagnostics that the client holds under another spelling are
    /// cleared, because a client that keys diagnostics by the URI string
    /// would keep them as a second set. A push client gets them again under
    /// its own spelling: at once when they belong to the content of the
    /// buffer, else from the next run.
    async fn adopt_client_spelling(&self, key: &Uri, uri: &Uri, version: i32, buffer: u64) {
        let alias = self.root_alias.read().await.clone();
        let default_uri = document_state::logical_uri_with_alias(key, alias.as_ref());
        let previous = {
            let open_buffers = self.open_buffers.read().await;
            let mut documents = self.documents.write().await;
            let mut spellings = self.client_spellings.write().await;
            let previous = spellings
                .get(key)
                .cloned()
                .unwrap_or_else(|| default_uri.clone());
            if previous == *uri {
                sync_key_state(
                    key,
                    &open_buffers,
                    &mut documents,
                    &spellings,
                    alias.as_ref(),
                );
                drop(spellings);
                drop(documents);
                drop(open_buffers);
                return;
            }
            if *uri == default_uri {
                spellings.remove(key);
            } else {
                spellings.insert(key.clone(), uri.clone());
            }
            sync_key_state(
                key,
                &open_buffers,
                &mut documents,
                &spellings,
                alias.as_ref(),
            );
            drop(spellings);
            drop(documents);
            drop(open_buffers);
            previous
        };
        let cached = {
            let mut cache = self.cached_diagnostics.write().await;
            if !cache.contains(key) {
                return;
            }
            let cached = cache
                .diagnostics_for(key, buffer)
                .map(<[Diagnostic]>::to_vec);
            cache.forget_push(key);
            cached
        };
        self.client
            .publish_diagnostics(previous, vec![], None)
            .await;
        if let Some(mut diagnostics) = cached
            && !self.client_pulls.load(Ordering::SeqCst)
        {
            self.remap_related_uris(&mut diagnostics).await;
            self.client
                .publish_diagnostics(uri.clone(), diagnostics, Some(version))
                .await;
        }
    }

    /// Remap `related_information[].location.uri` on delivered diagnostics
    /// using live open spellings or the pinned logical workspace root.
    pub(super) async fn remap_related_uris(&self, items: &mut [Diagnostic]) {
        let alias = self.root_alias.read().await.clone();
        let documents = self.documents.read().await;
        let spellings = self.client_spellings.read().await;
        document_state::remap_related_information_uris(
            items,
            &documents,
            &spellings,
            alias.as_ref(),
        );
        drop(spellings);
        drop(documents);
    }

    /// Send the diagnostics of the document `key` under the URI spelling of
    /// the client.
    ///
    /// The spelling is read when the message goes out, and
    /// [`Self::adopt_client_spelling`] waits for the send. So its clear of
    /// the old spelling follows every message under that spelling.
    pub(super) async fn publish_to_client(
        &self,
        key: &Uri,
        mut diagnostics: Vec<Diagnostic>,
        version: Option<i32>,
    ) {
        let alias = self.root_alias.read().await.clone();
        let documents = self.documents.read().await;
        let spellings = self.client_spellings.read().await;
        let uri = document_state::outbound_uri(key, &spellings, alias.as_ref());
        document_state::remap_related_information_uris(
            &mut diagnostics,
            &documents,
            &spellings,
            alias.as_ref(),
        );
        drop(documents);
        self.client
            .publish_diagnostics(uri, diagnostics, version)
            .await;
        drop(spellings);
    }

    /// Drop the spelling of a closed document without diagnostics: the
    /// client holds nothing under it, so a later message can use the key.
    ///
    /// Each check drops its lock before the next one. The order is the one of
    /// the methods that hold two of these locks: `previous_diagnostic_uris`
    /// first, then `documents` or `cached_diagnostics`.
    pub(super) async fn forget_unused_spelling(&self, key: &Uri) {
        let has_previous = self.previous_diagnostic_uris.read().await.contains(key);
        let is_open = self.documents.read().await.contains_key(key);
        let is_cached = self.cached_diagnostics.read().await.contains(key);
        if has_previous || is_open || is_cached {
            return;
        }
        self.client_spellings.write().await.remove(key);
    }

    /// Whether an open document has the content that the last run read and
    /// lacks the results of that run. Its buffer had other content when the
    /// run published, and the user restored it before the run stored its
    /// evidence, so no `didChange` saw that evidence.
    pub(super) async fn open_document_lacks_last_run(&self) -> bool {
        let open: Vec<(Uri, u64)> = self
            .documents
            .read()
            .await
            .iter()
            .map(|(key, document)| (key.clone(), document.content_hash))
            .collect();
        for (key, buffer) in open {
            if self.last_run_read(&key, buffer).await
                && self.diagnostics_are_for_other_content(&key, buffer).await
            {
                return true;
            }
        }
        false
    }

    /// The disk content of every open document at the start of a run, for
    /// the staleness check of the run.
    ///
    /// A document that is known to equal the disk needs no file read, for a
    /// client that reports file changes. The other documents are read on the
    /// blocking pool after the documents lock is dropped, and a confirmed
    /// match is remembered for that buffer.
    pub(super) async fn snapshot_documents(&self) -> StartSnapshot {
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

    /// The disk content of each file with diagnostics that is not open and
    /// that the last run read without a parse, such as a `package.json`.
    /// See `RunStart::closed`.
    pub(super) async fn snapshot_closed_unparsed_files(&self) -> StartSnapshot {
        let candidates: Vec<Uri> = {
            let previous = self.previous_diagnostic_uris.read().await;
            let documents = self.documents.read().await;
            previous
                .iter()
                .filter(|key| !documents.contains_key(*key))
                .cloned()
                .collect()
        };
        let keys: Vec<Uri> = match self.analysis.read().await.as_ref() {
            Some(analysis) => candidates
                .into_iter()
                .filter(|key| !analysis.evidence.parsed_file(key))
                .collect(),
            None => Vec::new(),
        };
        if keys.is_empty() {
            return StartSnapshot::default();
        }
        tokio::task::spawn_blocking(move || document_state::read_closed(keys))
            .await
            .unwrap_or_default()
    }

    /// Split the open documents into documents with a known disk content
    /// and pending disk reads, with the disk generation at that moment.
    pub(super) async fn partition_documents(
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
    pub(super) async fn remember_disk_matches(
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

    /// Complete the evidence of a run with a disk read of each file that
    /// the analysis did not parse and that the publish decides on: a file
    /// with diagnostics now or in the previous run, and each open document.
    pub(super) async fn run_evidence(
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
}

/// Recompute the canonical `documents[key]` entry from all open client URI
/// spellings that map to `key`, preferring the active outbound URI spelling so
/// evidence, document version, and outbound URI always come from the same
/// buffer. Returns one remaining open client URI when at least one spelling
/// for `key` is still open.
fn sync_key_state(
    key: &Uri,
    open_buffers: &FxHashMap<Uri, DocumentState>,
    documents: &mut Documents,
    spellings: &crate::publish::ClientSpellings,
    alias: Option<&document_state::WorkspaceRootAlias>,
) -> Option<Uri> {
    let mut matching: Vec<(&Uri, &DocumentState)> = open_buffers
        .iter()
        .filter(|(uri, _)| document_state::document_key_with_alias(uri, alias) == *key)
        .collect();
    if matching.is_empty() {
        documents.remove(key);
        return None;
    }
    matching.sort_by(|(a, _), (b, _)| a.as_str().cmp(b.as_str()));
    let active_uri = document_state::outbound_uri(key, spellings, alias);
    let chosen = matching
        .iter()
        .find(|(uri, _)| **uri == active_uri)
        .copied()
        .unwrap_or(matching[0]);
    let chosen_uri = chosen.0.clone();
    let mut merged = chosen.1.clone();
    if matching.len() > 1 {
        let all_same_content = matching
            .iter()
            .all(|(_, state)| state.content_hash == merged.content_hash);
        merged.known_clean =
            all_same_content && matching.iter().all(|(_, state)| state.known_clean);
    }
    documents.insert(key.clone(), merged);
    Some(chosen_uri)
}
