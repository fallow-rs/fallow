//! How the server ties the results of a run to the open documents: the
//! disk reads at the start and the end of a run, the URI spelling of the
//! client, and the checks that a notification or a request makes against
//! the last run. See "Document identity" and "Document staleness" in
//! `docs/reference/lsp-internals.md`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use ls_types::{Diagnostic, Uri};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::FallowLspServer;
use crate::document_state::{self, RunEvidence, StartSnapshot};

impl FallowLspServer {
    /// Convert a client URI to the canonical physical document key used across
    /// all server maps (`documents`, `cached_diagnostics`, `RunEvidence`,
    /// `previous_diagnostic_uris`, and `client_spellings`).
    pub(super) async fn document_key(&self, uri: &Uri) -> Uri {
        let alias = self.root_alias.read().await;
        document_state::document_key_with_alias(uri, alias.as_ref())
    }

    /// Record the resolved physical workspace root together with the client's
    /// logical spelling when they differ.
    pub(super) async fn set_workspace_root(&self, logical: Option<PathBuf>, physical: PathBuf) {
        *self.root_alias.write().await = logical
            .and_then(|spelled| document_state::WorkspaceRootAlias::new(spelled, physical.clone()));
        *self.root.write().await = Some(physical);
    }

    /// Whether the last run read the content with the hash `buffer` for the
    /// document `key`.
    pub(super) async fn last_run_read(&self, key: &Uri, buffer: u64) -> bool {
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
    pub(super) async fn diagnostics_are_for_other_content(&self, key: &Uri, buffer: u64) -> bool {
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
    pub(super) async fn adopt_client_spelling(
        &self,
        key: &Uri,
        uri: &Uri,
        version: i32,
        buffer: u64,
    ) {
        let previous = {
            let mut spellings = self.client_spellings.write().await;
            let previous = spellings.get(key).unwrap_or(key).clone();
            if previous == *uri {
                return;
            }
            if uri == key {
                spellings.remove(key);
            } else {
                spellings.insert(key.clone(), uri.clone());
            }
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
        if let Some(diagnostics) = cached
            && !self.client_pulls.load(Ordering::SeqCst)
        {
            self.client
                .publish_diagnostics(uri.clone(), diagnostics, Some(version))
                .await;
        }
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
        diagnostics: Vec<Diagnostic>,
        version: Option<i32>,
    ) {
        let spellings = self.client_spellings.read().await;
        let uri = spellings.get(key).unwrap_or(key).clone();
        self.client
            .publish_diagnostics(uri, diagnostics, version)
            .await;
        drop(spellings);
    }

    /// Drop the spelling of a closed document without diagnostics: the
    /// client holds nothing under it, so a later message can use the key.
    pub(super) async fn forget_unused_spelling(&self, key: &Uri) {
        if self.cached_diagnostics.read().await.contains(key)
            || self.previous_diagnostic_uris.read().await.contains(key)
        {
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

    /// Whether the buffer of the document `key` has the content that the
    /// run of `evidence` read. A document that is not open has no buffer
    /// that can differ from the file.
    pub(super) async fn run_read_buffer(&self, evidence: &RunEvidence, key: &Uri) -> bool {
        self.documents
            .read()
            .await
            .get(key)
            .is_none_or(|document| evidence.proves(key, document))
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
