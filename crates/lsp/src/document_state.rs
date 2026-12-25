//! Open documents, and what one analysis run proves about the content that
//! it read.
//!
//! The analysis reads files from disk. Its results belong to a document only
//! when the buffer of the document has the content that the analysis read.
//! [`RunEvidence::content`] gives the hash of that content, and every
//! surface that puts a position of a run onto a buffer compares it with
//! [`DocumentState::content_hash`]: publishing, pull diagnostics, code
//! actions, code lens and hover. See "Diagnostic metadata and document
//! staleness" in `docs/reference/lsp-internals.md`.

use std::path::{Path, PathBuf};

use fallow_types::source_fingerprint::SourceFingerprint;
use ls_types::Uri;
use rustc_hash::FxHashMap;

/// Mapping between the client's logical workspace root spelling and the
/// canonical physical root that the analysis engine walks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRootAlias {
    logical: PathBuf,
    physical: PathBuf,
}

impl WorkspaceRootAlias {
    /// Build an alias when the client's workspace spelling differs from the
    /// resolved physical root.
    #[must_use]
    pub fn new(logical: PathBuf, physical: PathBuf) -> Option<Self> {
        let logical = normalize_path_spelling(logical);
        if logical == physical {
            return None;
        }
        Some(Self { logical, physical })
    }

    /// The client's logical workspace root path.
    #[must_use]
    pub fn logical(&self) -> &Path {
        &self.logical
    }

    /// The pinned canonical physical workspace root path.
    #[must_use]
    pub fn physical(&self) -> &Path {
        &self.physical
    }

    /// Rewrite a path under the logical workspace root to the corresponding
    /// path under the physical workspace root.
    ///
    /// Rejects relative segments that could traverse outside the workspace
    /// root, such as `..`.
    #[must_use]
    pub fn to_physical(&self, path: &Path) -> Option<PathBuf> {
        let relative = path.strip_prefix(&self.logical).ok()?;
        let mut mapped = self.physical.clone();
        for component in relative.components() {
            match component {
                std::path::Component::Normal(part) => mapped.push(part),
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => return None,
            }
        }
        Some(mapped)
    }

    /// Rewrite a path under the physical workspace root to the corresponding
    /// path under the client's logical workspace root.
    ///
    /// Rejects relative segments that could traverse outside the workspace
    /// root, such as `..`.
    #[must_use]
    pub fn to_logical(&self, path: &Path) -> Option<PathBuf> {
        let relative = path.strip_prefix(&self.physical).ok()?;
        let mut mapped = self.logical.clone();
        for component in relative.components() {
            match component {
                std::path::Component::Normal(part) => mapped.push(part),
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => return None,
            }
        }
        Some(mapped)
    }
}

/// Map a physical document key to the client's logical workspace URI when the
/// key names a path under the pinned physical workspace root.
#[must_use]
pub fn logical_uri_with_alias(key: &Uri, alias: Option<&WorkspaceRootAlias>) -> Uri {
    let Some(alias) = alias else {
        return key.clone();
    };
    let Some(path) = file_path(key) else {
        return key.clone();
    };
    let Some(logical) = alias.to_logical(&path) else {
        return key.clone();
    };
    Uri::from_file_path(logical).unwrap_or_else(|| key.clone())
}

/// Map a physical document key to the outbound URI for the client:
/// 1. the client's recorded open-document URI spelling when present, else
/// 2. the pinned logical workspace root for descendants of the physical root,
/// 3. the physical key itself.
#[must_use]
pub fn outbound_uri(
    key: &Uri,
    spellings: &FxHashMap<Uri, Uri>,
    alias: Option<&WorkspaceRootAlias>,
) -> Uri {
    spellings
        .get(key)
        .cloned()
        .unwrap_or_else(|| logical_uri_with_alias(key, alias))
}

/// Map a physical document key to the outbound URI for navigation targets
/// (code-lens references and diagnostic `relatedInformation`).
///
/// Uses the client's active open-document URI spelling only while the document
/// is open; closed documents always map to the pinned logical workspace root
/// even when a previous spelling is still retained to clear published
/// diagnostics.
#[must_use]
pub fn navigation_uri(
    key: &Uri,
    open_documents: &Documents,
    spellings: &FxHashMap<Uri, Uri>,
    alias: Option<&WorkspaceRootAlias>,
) -> Uri {
    if open_documents.contains_key(key)
        && let Some(spelling) = spellings.get(key)
    {
        return spelling.clone();
    }
    logical_uri_with_alias(key, alias)
}

/// Remap `related_information[].location.uri` on every diagnostic in `items`
/// using [`navigation_uri`].
pub fn remap_related_information_uris(
    items: &mut [ls_types::Diagnostic],
    open_documents: &Documents,
    spellings: &FxHashMap<Uri, Uri>,
    alias: Option<&WorkspaceRootAlias>,
) {
    for diagnostic in items {
        let Some(related) = diagnostic.related_information.as_mut() else {
            continue;
        };
        for info in related {
            info.location.uri =
                navigation_uri(&info.location.uri, open_documents, spellings, alias);
        }
    }
}

fn normalize_path_spelling(path: PathBuf) -> PathBuf {
    Uri::from_file_path(&path)
        .and_then(|uri| file_path(&uri))
        .unwrap_or(path)
}

/// The key of a document in every map of the server.
///
/// A client can spell the URI of a file in more than one valid way: with or
/// without percent-encoding for characters such as `(`, `+` and `@`, on
/// Windows with either case of the drive letter, or through a symlinked
/// workspace root. `Uri` compares as a string, so the server keys its maps by
/// the one spelling that [`Uri::from_file_path`] gives for the physical path
/// of the file. The diagnostics of a run use the same function. A URI without
/// a file path is its own key.
pub fn document_key_with_alias(uri: &Uri, alias: Option<&WorkspaceRootAlias>) -> Uri {
    let Some(path) = file_path(uri) else {
        return uri.clone();
    };
    let path = normalize_path_spelling(path);
    let mapped = alias
        .and_then(|alias| alias.to_physical(&path))
        .unwrap_or(path);
    Uri::from_file_path(mapped).unwrap_or_else(|| uri.clone())
}

/// The key of a document when no workspace root alias applies.
#[cfg(test)]
fn document_key(uri: &Uri) -> Uri {
    document_key_with_alias(uri, None)
}

/// The path of a `file` URI. Another scheme, such as `untitled` or `git`,
/// can carry the path of a file that it does not name.
pub fn file_path(uri: &Uri) -> Option<PathBuf> {
    if !uri.scheme().as_str().eq_ignore_ascii_case("file") {
        return None;
    }
    uri.to_file_path().map(std::borrow::Cow::into_owned)
}

/// The hash of the text of a buffer, comparable with the hashes of a run.
pub fn buffer_hash(text: &str) -> u64 {
    crate::editor::editor_source_hash(text)
}

/// The hash of the content of the file at `path`, as the analysis hashes a
/// source that it parses. `None` when the file is not readable UTF-8 text.
pub fn disk_hash(path: &Path) -> Option<u64> {
    fallow_engine::project_text::read_regular_text(path)
        .ok()
        .map(|text| buffer_hash(&text))
}

/// One open document: the last text that the client sent for it.
#[derive(Debug, Clone)]
pub struct DocumentState {
    pub version: i32,
    pub text: String,
    /// [`buffer_hash`] of `text`.
    pub content_hash: u64,
    /// The buffer is known to equal the file on disk: the client saved this
    /// version, or a disk read confirmed it. An edit makes a new state with
    /// the flag off, and a watched-file event for the document clears it.
    /// Only a client that registered a file watcher sends that event, so
    /// only for such a client does a run skip the read of the file.
    pub known_clean: bool,
}

impl DocumentState {
    /// A buffer that is not known to equal the file on disk.
    pub fn new(version: i32, text: String) -> Self {
        Self {
            version,
            content_hash: buffer_hash(&text),
            text,
            known_clean: false,
        }
    }
}

/// The open documents, by [`document_key_with_alias`].
pub type Documents = FxHashMap<Uri, DocumentState>;

/// The disk content of each document that was open when a run started, by
/// document key. `None` is a file that the server could not read.
pub type StartSnapshot = FxHashMap<Uri, Option<u64>>;

/// What the server read before a run started.
#[derive(Debug, Clone, Default)]
pub struct RunStart {
    /// The disk content of each open document.
    pub open: StartSnapshot,
    /// The disk content of each file that is not open and that the previous
    /// run read without a parse, by document key. The same content after
    /// the run proves that the file did not change during the run, on a
    /// file system without usable timestamps too.
    pub closed: StartSnapshot,
    /// Wall-clock time before the reads, in nanoseconds: a file whose
    /// timestamps are settled before this time did not change since.
    pub started_ns: u64,
}

/// Read the files of `keys`, for [`RunStart::closed`]. This does blocking
/// I/O.
pub fn read_closed(keys: Vec<Uri>) -> StartSnapshot {
    keys.into_iter()
        .map(|key| {
            let disk = file_path(&key).and_then(|path| disk_hash(&path));
            (key, disk)
        })
        .collect()
}

/// An open document whose disk content a run must read.
pub struct PendingDiskCheck {
    key: Uri,
    /// The hash of the buffer when the run started.
    buffer: u64,
}

/// A disk read for one open document.
pub struct DiskCheck {
    pub key: Uri,
    /// The hash of the buffer when the run started.
    pub buffer: u64,
    pub disk: Option<u64>,
}

/// Snapshot the documents whose disk content is known, and list the others,
/// which need a disk read. The caller does the reads with [`check_disk`]
/// after it drops the documents lock.
///
/// `trust_known_clean` is false for a client without a file watcher. Such a
/// client does not report that another tool rewrote a file, so the server
/// reads the file of each open document for every run.
pub fn partition_document_snapshot(
    documents: &Documents,
    trust_known_clean: bool,
) -> (StartSnapshot, Vec<PendingDiskCheck>) {
    let mut snapshot = StartSnapshot::default();
    let mut checks = Vec::new();
    for (key, state) in documents {
        if trust_known_clean && state.known_clean {
            snapshot.insert(key.clone(), Some(state.content_hash));
        } else {
            checks.push(PendingDiskCheck {
                key: key.clone(),
                buffer: state.content_hash,
            });
        }
    }
    (snapshot, checks)
}

/// Read the file of each pending document. This does blocking I/O.
pub fn check_disk(checks: Vec<PendingDiskCheck>) -> Vec<DiskCheck> {
    checks
        .into_iter()
        .map(|check| DiskCheck {
            disk: file_path(&check.key).and_then(|path| disk_hash(&path)),
            key: check.key,
            buffer: check.buffer,
        })
        .collect()
}

/// A disk read after a run, for a file that the analysis did not parse.
#[derive(Debug, Clone, Copy)]
struct EndRead {
    hash: u64,
    /// The timestamps of the file are older than the start of the run by the
    /// settle window, so no write changed the file during the run.
    settled_before_run: bool,
}

/// What one run proves about the content that it read.
///
/// The analysis parses each source file once and records the hash of the
/// content that it parsed. That hash is the proof for a source file. A file
/// that the analysis reads without a parse, such as a `package.json` or a
/// config file, has no such hash. For these files the server reads the disk
/// after the run, and accepts that content only when the file did not change
/// during the run: the disk had the same content when the run started, or
/// the timestamps of the file are settled before the start of the run. The
/// server reads the start content of each open document, and of each file
/// that the previous run read without a parse.
#[derive(Debug, Clone, Default)]
pub struct RunEvidence {
    start: StartSnapshot,
    /// See [`RunStart::closed`].
    closed_start: StartSnapshot,
    /// The content hash of each file that the analysis parsed.
    parsed: FxHashMap<PathBuf, u64>,
    end: FxHashMap<Uri, EndRead>,
    /// Wall-clock time before the start snapshot, in nanoseconds.
    started_ns: u64,
    /// The results do not depend on the content of any file.
    content_independent: bool,
}

impl RunEvidence {
    /// The evidence of a run that started with the reads `start`, and
    /// parsed the files in `parsed`.
    pub fn new(start: RunStart, parsed: FxHashMap<PathBuf, u64>) -> Self {
        Self {
            start: start.open,
            closed_start: start.closed,
            parsed,
            end: FxHashMap::default(),
            started_ns: start.started_ns,
            content_independent: false,
        }
    }

    /// The evidence of a result that holds for any content, such as the
    /// withdrawal of every finding. No document is stale for it.
    pub fn content_independent() -> Self {
        Self {
            content_independent: true,
            ..Self::default()
        }
    }

    /// Whether the analysis parsed the file of `key`.
    pub fn parsed_file(&self, key: &Uri) -> bool {
        file_path(key).is_some_and(|path| self.parsed.contains_key(&path))
    }

    /// Read the files of `keys` that the analysis did not parse. This does
    /// blocking I/O. Call it after the analysis and before
    /// [`Self::content`].
    pub fn read_unparsed<'a>(&mut self, keys: impl Iterator<Item = &'a Uri>) {
        self.read_unparsed_with(keys, disk_hash, |path| {
            std::fs::metadata(path)
                .ok()
                .map(|metadata| SourceFingerprint::from_metadata(&metadata))
        });
    }

    pub(super) fn read_unparsed_with<'a>(
        &mut self,
        keys: impl Iterator<Item = &'a Uri>,
        hash_file: impl Fn(&Path) -> Option<u64>,
        fingerprint: impl Fn(&Path) -> Option<SourceFingerprint>,
    ) {
        for key in keys {
            if self.end.contains_key(key) {
                continue;
            }
            let Some(path) = file_path(key) else {
                continue;
            };
            if self.parsed.contains_key(&path) {
                continue;
            }
            if let Some(hash) = hash_file(&path) {
                // A write between reads must leave an unsettled timestamp.
                // Older timestamps cannot vouch for newer content.
                let settled_before_run = fingerprint(&path)
                    .is_some_and(|stamp| stamp.is_settled_before(self.started_ns));
                self.end.insert(
                    key.clone(),
                    EndRead {
                        hash,
                        settled_before_run,
                    },
                );
            }
        }
    }

    /// The hash of the content of the file of `key` that the results of the
    /// run belong to. `None` when the run does not prove one content: the
    /// file changed during the run, or the server could not read it.
    pub fn content(&self, key: &Uri) -> Option<u64> {
        let start = self.start.get(key);
        let unchanged_since_start = |hash: u64| start.is_none_or(|start| *start == Some(hash));
        let parsed = file_path(key).and_then(|path| self.parsed.get(&path).copied());
        if let Some(hash) = parsed {
            return unchanged_since_start(hash).then_some(hash);
        }
        let end = self.end.get(key)?;
        let unchanged = match start.or_else(|| self.closed_start.get(key)) {
            Some(start) => *start == Some(end.hash),
            None => end.settled_before_run,
        };
        unchanged.then_some(end.hash)
    }

    /// Whether the results of the run belong to the buffer `document` of
    /// `key`.
    pub fn proves(&self, key: &Uri, document: &DocumentState) -> bool {
        self.content_independent || self.content(key) == Some(document.content_hash)
    }

    /// Evidence that the run read `text` for `key`.
    #[cfg(test)]
    pub(crate) fn for_text(key: &Uri, text: &str) -> Self {
        let hash = buffer_hash(text);
        let mut evidence = Self::default();
        evidence.start.insert(key.clone(), Some(hash));
        evidence.end.insert(
            key.clone(),
            EndRead {
                hash,
                settled_before_run: true,
            },
        );
        evidence
    }

    /// Evidence of a run that parsed `text` for the file of `key`, which was
    /// not open when the run started.
    #[cfg(test)]
    pub(crate) fn for_parsed_text(key: &Uri, text: &str) -> Self {
        let mut evidence = Self::default();
        evidence
            .parsed
            .insert(file_path(key).expect("a file URI"), buffer_hash(text));
        evidence
    }
}

/// Decide whether the results of a run are stale for the document of `key`.
///
/// - An open document is stale unless its buffer has the content that the
///   run read ([`RunEvidence::proves`]). The version does not count: a
///   buffer that the user edited and restored during the run has the content
///   that the analysis read.
/// - A document that was open when the run started and is closed now is
///   stale: the next run publishes for the closed file.
/// - A file that was never open is not stale. Its diagnostics describe the
///   file on disk, for example a `package.json` with an unlisted dependency.
pub fn uri_is_stale(key: &Uri, evidence: &RunEvidence, live_documents: &Documents) -> bool {
    match live_documents.get(key) {
        Some(document) => !evidence.proves(key, document),
        None => !evidence.content_independent && evidence.start.contains_key(key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_order_mark_on_disk_matches_buffer_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("module.ts");
        std::fs::write(&path, "\u{feff}export const helper = 1;\n").unwrap();
        let disk = disk_hash(&path);
        assert_eq!(disk, Some(buffer_hash("export const helper = 1;\n")));
        assert_eq!(
            disk,
            Some(buffer_hash("\u{feff}export const helper = 1;\n"))
        );
        assert_ne!(disk, Some(buffer_hash("export const other = 1;\n")));
    }

    /// A path without a drive letter is relative on Windows, so each
    /// platform needs its own absolute path.
    #[cfg(not(windows))]
    const SPELLINGS: [&str; 3] = [
        "file:///work/app/%28group%29/%2Bpage.ts",
        "file:///work/app/(group)/+page.ts",
        "/work/app/(group)/+page.ts",
    ];
    #[cfg(windows)]
    const SPELLINGS: [&str; 3] = [
        "file:///C%3A/work/app/%28group%29/%2Bpage.ts",
        "file:///C:/work/app/(group)/+page.ts",
        r"C:\work\app\(group)\+page.ts",
    ];

    #[test]
    fn every_valid_spelling_of_a_file_uri_has_one_key() {
        let [encoded, plain, path] = SPELLINGS;
        let encoded: Uri = encoded.parse().unwrap();
        let plain: Uri = plain.parse().unwrap();
        assert_eq!(document_key(&plain), encoded);
        assert_eq!(document_key(&encoded), encoded);
        assert_eq!(
            Uri::from_file_path(path).unwrap(),
            encoded,
            "the diagnostics of a run use the key spelling"
        );
    }

    #[test]
    fn a_uri_of_another_scheme_keeps_its_own_key() {
        let untitled: Uri = "untitled:/work/app/page.ts".parse().unwrap();
        assert_eq!(document_key(&untitled), untitled);
        assert_eq!(file_path(&untitled), None);
    }

    /// VS Code spells the drive letter in lower case, and the diagnostics of
    /// a run use the upper case of `Uri::from_file_path`.
    #[cfg(windows)]
    #[test]
    fn both_cases_of_a_drive_letter_have_one_key() {
        let lower: Uri = "file:///c%3A/work/page.ts".parse().unwrap();
        let upper: Uri = "file:///C%3A/work/page.ts".parse().unwrap();
        let unencoded: Uri = "file:///c:/work/page.ts".parse().unwrap();
        assert_eq!(document_key(&lower), upper);
        assert_eq!(document_key(&unencoded), upper);
        assert_eq!(
            Uri::from_file_path(r"C:\work\page.ts").unwrap(),
            upper,
            "the diagnostics of a run use the key spelling"
        );
        assert_eq!(
            file_path(&document_key(&lower)).unwrap(),
            std::path::PathBuf::from(r"C:\work\page.ts"),
            "the key gives the path that the analysis reports"
        );
    }

    fn open(key: &Uri, text: &str) -> Documents {
        std::iter::once((key.clone(), DocumentState::new(1, text.to_string()))).collect()
    }

    #[test]
    fn a_parsed_file_is_proven_by_the_hash_of_its_parse() {
        let key: Uri = "file:///work/a.ts".parse().unwrap();
        let evidence = RunEvidence::for_parsed_text(&key, "read");
        assert!(!uri_is_stale(&key, &evidence, &open(&key, "read")));
        assert!(uri_is_stale(&key, &evidence, &open(&key, "edited")));
    }

    #[test]
    fn a_parsed_file_that_changed_since_the_start_of_the_run_is_stale() {
        let key: Uri = "file:///work/a.ts".parse().unwrap();
        let mut evidence = RunEvidence::for_parsed_text(&key, "read");
        evidence
            .start
            .insert(key.clone(), Some(buffer_hash("before")));
        assert!(
            uri_is_stale(&key, &evidence, &open(&key, "read")),
            "another pass of the run can have read the earlier content"
        );
    }

    #[test]
    fn an_unparsed_file_needs_a_settled_file_or_the_same_content_at_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        std::fs::write(&path, "{}").unwrap();
        let key = Uri::from_file_path(&path).unwrap();
        let documents = open(&key, "{}");

        // The file was written a moment ago, so its timestamps are not
        // settled before a run that starts now.
        let started_ns = fallow_types::source_fingerprint::now_ns();
        let mut opened_during_run = RunEvidence::new(
            RunStart {
                started_ns,
                ..RunStart::default()
            },
            FxHashMap::default(),
        );
        opened_during_run.read_unparsed(std::iter::once(&key));
        assert!(uri_is_stale(&key, &opened_during_run, &documents));

        let read_at_start =
            || -> StartSnapshot { std::iter::once((key.clone(), disk_hash(&path))).collect() };
        let mut open_at_start = RunEvidence::new(
            RunStart {
                open: read_at_start(),
                started_ns,
                ..RunStart::default()
            },
            FxHashMap::default(),
        );
        open_at_start.read_unparsed(std::iter::once(&key));
        assert!(!uri_is_stale(&key, &open_at_start, &documents));
        assert!(uri_is_stale(&key, &open_at_start, &open(&key, "{ }")));

        // Not open at the start, and read at the start because the previous
        // run reported it: the run proves the content for a document that
        // the client opens later.
        let mut closed_at_start = RunEvidence::new(
            RunStart {
                closed: read_at_start(),
                started_ns,
                ..RunStart::default()
            },
            FxHashMap::default(),
        );
        closed_at_start.read_unparsed(std::iter::once(&key));
        assert!(!uri_is_stale(&key, &closed_at_start, &documents));
        assert!(!uri_is_stale(&key, &closed_at_start, &Documents::default()));
    }

    #[test]
    fn a_document_closed_during_the_run_is_stale_and_a_file_never_opened_is_not() {
        let key: Uri = "file:///work/a.ts".parse().unwrap();
        let none = Documents::default();
        assert!(uri_is_stale(&key, &RunEvidence::for_text(&key, "x"), &none));
        assert!(!uri_is_stale(&key, &RunEvidence::default(), &none));
    }

    #[cfg(not(windows))]
    #[test]
    fn workspace_root_alias_maps_logical_uris_and_blocks_traversal() {
        let alias = WorkspaceRootAlias::new(
            PathBuf::from("/tmp/link-ws"),
            PathBuf::from("/private/tmp/real-ws"),
        )
        .expect("distinct roots produce an alias");

        assert_eq!(
            WorkspaceRootAlias::new(
                PathBuf::from("/private/tmp/real-ws"),
                PathBuf::from("/private/tmp/real-ws"),
            ),
            None
        );

        let logical: Uri = "file:///tmp/link-ws/src/(group)/+page.ts".parse().unwrap();
        let physical: Uri = "file:///private/tmp/real-ws/src/%28group%29/%2Bpage.ts"
            .parse()
            .unwrap();
        assert_eq!(document_key_with_alias(&logical, Some(&alias)), physical);
        assert_eq!(document_key_with_alias(&physical, Some(&alias)), physical);

        // Paths outside the logical root stay untouched.
        let outside: Uri = "file:///tmp/other/src/a.ts".parse().unwrap();
        assert_eq!(document_key_with_alias(&outside, Some(&alias)), outside);

        // Path traversal past the logical root must not rewrite under the physical root.
        assert_eq!(
            alias.to_physical(Path::new("/tmp/link-ws/../secret.ts")),
            None
        );
        assert_eq!(
            alias.to_physical(Path::new("/tmp/link-ws/src/../../secret.ts")),
            None
        );
    }
}
