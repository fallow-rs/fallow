//! Decide which diagnostics one analysis run sends to the client.
//!
//! The server and the save-to-publish lab bench share these functions, so the
//! bench counts the same publishes that an editor receives. The functions
//! update the pull cache and return the messages to send. They do not send
//! anything, so they hold no lock across an `await`.

use std::ops::Index;

use ls_types::{Diagnostic, Uri};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::diagnostic_filter::filter_disabled_diagnostics;
use crate::document_state::{Documents, RunEvidence, uri_is_stale};

/// The last diagnostics of each document, by document key, with the
/// document version they went out with and the content they belong to. Pull
/// requests read it, and a run compares against it to skip documents whose
/// diagnostics did not change.
#[derive(Debug, Default)]
pub struct DiagnosticCache {
    entries: FxHashMap<Uri, CachedDiagnostics>,
    /// The revision of the last changed diagnostic list.
    revisions: u64,
    /// Part of every `resultId`. A new generation makes every `resultId`
    /// that a client holds unknown to the server.
    generation: u64,
}

#[derive(Debug)]
struct CachedDiagnostics {
    version: Option<i32>,
    /// The hash of the file content that the diagnostics were computed for.
    /// `None` when the run did not prove one content.
    content: Option<u64>,
    /// Changes when the diagnostic list changes. It is the `resultId` of a
    /// pull report.
    revision: u64,
    diagnostics: Vec<Diagnostic>,
    /// The push namespace of the client holds these diagnostics. The server
    /// clears that namespace for an open document of a pull client, so the
    /// entry can be current for pulls but not for pushes.
    pushed: bool,
}

/// What a `textDocument/diagnostic` request gets.
#[derive(Debug, PartialEq, Eq)]
pub enum PullReport {
    /// The diagnostics of the document, with the `resultId` when the server
    /// has a result for the buffer.
    Full {
        result_id: Option<String>,
        items: Vec<Diagnostic>,
    },
    /// The client keeps the result with this `resultId`.
    Unchanged { result_id: String },
}

/// The `resultId` of a document without a cache entry: no finding.
const NO_FINDINGS_REVISION: u64 = 0;

impl DiagnosticCache {
    #[cfg(test)]
    pub(crate) fn get(&self, key: &Uri) -> Option<&Vec<Diagnostic>> {
        self.entries.get(key).map(|entry| &entry.diagnostics)
    }

    #[cfg(test)]
    pub(crate) fn contains_key(&self, key: &Uri) -> bool {
        self.entries.contains_key(key)
    }

    /// Store the diagnostics of `key`. The revision changes only when the
    /// diagnostic list changes, so a pull client that holds the same list
    /// gets an `unchanged` report.
    pub fn insert(
        &mut self,
        key: Uri,
        version: Option<i32>,
        content: Option<u64>,
        diagnostics: Vec<Diagnostic>,
    ) {
        let revision = match self.entries.get(&key) {
            Some(entry) if entry.diagnostics == diagnostics => entry.revision,
            _ => {
                self.revisions += 1;
                self.revisions
            }
        };
        self.entries.insert(
            key,
            CachedDiagnostics {
                version,
                content,
                revision,
                diagnostics,
                pushed: true,
            },
        );
    }

    /// The client may no longer hold the pushed diagnostics for `key`. The
    /// entry stays for pull requests, but the next run sends it again.
    pub fn forget_push(&mut self, key: &Uri) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.pushed = false;
        }
    }

    pub fn remove(&mut self, key: &Uri) {
        self.entries.remove(key);
    }

    /// Answer the next pull of every document with a full report.
    ///
    /// A client can change what it shows for the same server result, for
    /// example with a filter on diagnostic codes. It applies the change to a
    /// full report only, because an `unchanged` report carries no
    /// diagnostics.
    pub const fn invalidate_result_ids(&mut self) {
        self.generation += 1;
    }

    /// Whether the cache has diagnostics for `key`.
    pub fn contains(&self, key: &Uri) -> bool {
        self.entries.contains_key(key)
    }

    /// The cached diagnostics of `key`, when they were computed for the
    /// content with the hash `content`.
    pub fn diagnostics_for(&self, key: &Uri, content: u64) -> Option<&[Diagnostic]> {
        self.entries
            .get(key)
            .filter(|entry| entry.content == Some(content))
            .map(|entry| entry.diagnostics.as_slice())
    }

    #[cfg(all(test, windows))]
    pub fn iter(&self) -> impl Iterator<Item = (&Uri, &Vec<Diagnostic>)> {
        self.entries
            .iter()
            .map(|(uri, entry)| (uri, &entry.diagnostics))
    }

    /// Whether `key` already went out with these diagnostics, this version
    /// and this content.
    fn holds(
        &self,
        key: &Uri,
        version: Option<i32>,
        content: Option<u64>,
        diagnostics: &[Diagnostic],
    ) -> bool {
        self.entries.get(key).is_some_and(|entry| {
            entry.pushed
                && entry.version == version
                && entry.content == content
                && entry.diagnostics.as_slice() == diagnostics
        })
    }

    /// Answer a pull request for `key`.
    ///
    /// `buffer` is the content hash of the open document, or `None` when the
    /// client did not open it. `previous_result_id` is the `resultId` that
    /// the client holds.
    ///
    /// The cached diagnostics are the result for the buffer when they were
    /// computed for its content, and for a document that is not open. The
    /// client then gets them, or an `unchanged` report when it holds them
    /// already. A document without an entry has no finding.
    ///
    /// When the buffer has other content, the server has no range that is
    /// valid for it. A client that holds the cached diagnostic list, under
    /// any generation, keeps it, as a push client keeps the last published
    /// diagnostics while the user edits. Any other client gets an empty report without a `resultId`,
    /// as a push client gets no publish for a buffer that no run has read.
    pub fn pull(
        &self,
        key: &Uri,
        buffer: Option<u64>,
        previous_result_id: Option<&str>,
    ) -> PullReport {
        let entry = self.entries.get(key);
        let revision = entry.map_or(NO_FINDINGS_REVISION, |entry| entry.revision);
        let result_id = format!("{}-{revision}", self.generation);
        let current =
            entry.is_none_or(|entry| buffer.is_none_or(|hash| entry.content == Some(hash)));
        if previous_result_id == Some(result_id.as_str()) {
            return PullReport::Unchanged { result_id };
        }
        if let Some(previous) = previous_result_id
            && !current
            && previous
                .rsplit_once('-')
                .is_some_and(|(_, held)| held == revision.to_string())
        {
            // The client holds the diagnostic list of the entry under an
            // older generation. It keeps the list and its `resultId`, so
            // the first pull for a buffer with the content of the entry
            // gets a full report.
            return PullReport::Unchanged {
                result_id: previous.to_string(),
            };
        }
        if current {
            PullReport::Full {
                result_id: Some(result_id),
                items: entry.map_or_else(Vec::new, |entry| entry.diagnostics.clone()),
            }
        } else {
            PullReport::Full {
                result_id: None,
                items: Vec::new(),
            }
        }
    }
}

impl Index<&Uri> for DiagnosticCache {
    type Output = Vec<Diagnostic>;

    fn index(&self, uri: &Uri) -> &Self::Output {
        &self.entries[uri].diagnostics
    }
}

/// Per-run inputs that decide whether a document is fresh enough to publish.
pub struct PublishContext<'a> {
    pub disabled: &'a FxHashSet<String>,
    pub evidence: &'a RunEvidence,
    pub live_documents: &'a Documents,
}

/// The URI spelling that the client last opened each document with, by
/// document key, for the spellings that differ from the key.
///
/// A client can key its diagnostics by the URI string. Such a client shows
/// the diagnostics of two spellings of one file as two sets, so the server
/// sends every message about a file under one spelling: the one of the
/// client, also after the client closed the document. The server looks the
/// spelling up when it sends a message, so a message never uses a spelling
/// that a `didOpen` replaced.
pub type ClientSpellings = FxHashMap<Uri, Uri>;

impl PublishContext<'_> {
    /// The publish of `diagnostics` for the document `key`, with the version
    /// of the open document when the client has it open.
    fn planned(&self, key: &Uri, diagnostics: Vec<Diagnostic>) -> PlannedPublish {
        let live = self.live_documents.get(key);
        PlannedPublish {
            key: key.clone(),
            diagnostics,
            version: live.map(|document| document.version),
            is_live: live.is_some(),
        }
    }
}

/// One `textDocument/publishDiagnostics` message that a run may send.
pub struct PlannedPublish {
    /// The document key. The sender replaces it with the URI spelling of the
    /// client, see [`ClientSpellings`].
    pub key: Uri,
    pub diagnostics: Vec<Diagnostic>,
    /// The version of the open document. Its buffer has the content that
    /// the diagnostics were computed for.
    pub version: Option<i32>,
    /// The client has the document open. A pull client reads open documents
    /// from the cache, so the server does not push them.
    pub is_live: bool,
}

/// The publishes for the URIs that have findings in this run.
pub struct NewDiagnosticsPlan {
    pub publishes: Vec<PlannedPublish>,
    /// Every document key with findings in this run, stale or not. The clear
    /// step and the next run use it.
    pub new_uris: FxHashSet<Uri>,
}

/// Put the fresh diagnostics of this run into `cache` and return the
/// publishes. `diagnostics_by_file` is keyed by document key. A stale
/// document keeps its last valid cache entry and gets no publish. A document
/// whose diagnostics, version and content equal the cache entry also gets no
/// publish: the client already has them.
pub fn plan_new_diagnostics(
    cache: &mut DiagnosticCache,
    diagnostics_by_file: FxHashMap<Uri, Vec<Diagnostic>>,
    context: &PublishContext<'_>,
) -> NewDiagnosticsPlan {
    let mut new_uris = FxHashSet::default();
    let mut publishes = Vec::with_capacity(diagnostics_by_file.len());
    for (key, diagnostics) in diagnostics_by_file {
        new_uris.insert(key.clone());
        if uri_is_stale(&key, context.evidence, context.live_documents) {
            continue;
        }
        let filtered = filter_disabled_diagnostics(diagnostics, context.disabled);
        let planned = context.planned(&key, filtered);
        let content = context.evidence.content(&key);
        if cache.holds(&key, planned.version, content, &planned.diagnostics) {
            continue;
        }
        cache.insert(key, planned.version, content, planned.diagnostics.clone());
        publishes.push(planned);
    }
    NewDiagnosticsPlan {
        publishes,
        new_uris,
    }
}

/// Remove the documents that had findings in the previous run but have none
/// now, and return an empty publish for each. A stale document keeps its
/// diagnostics: it goes back into `new_uris`, so the next run checks it
/// again.
pub fn plan_clears(
    cache: &mut DiagnosticCache,
    previous_uris: &FxHashSet<Uri>,
    new_uris: &mut FxHashSet<Uri>,
    context: &PublishContext<'_>,
) -> Vec<PlannedPublish> {
    let mut clears = Vec::new();
    for old_key in previous_uris {
        if new_uris.contains(old_key) {
            continue;
        }
        if uri_is_stale(old_key, context.evidence, context.live_documents) {
            new_uris.insert(old_key.clone());
            continue;
        }
        cache.remove(old_key);
        clears.push(context.planned(old_key, Vec::new()));
    }
    clears
}
