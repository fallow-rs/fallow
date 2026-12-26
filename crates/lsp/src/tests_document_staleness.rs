//! Diagnostics, pull reports, code lenses and hovers for a buffer whose
//! content differs from the content that a run read.
//!
//! The tests run the real analysis between two gates, so a test can change
//! a buffer or a file before the analysis reads the files and after it.

use super::*;

use serde_json::json;
use tower::{Service, ServiceExt};
use tower_lsp_server::jsonrpc::Request;

const GATE_LIMIT: Duration = Duration::from_secs(20);
const LIB_DISK: &str = "export const used = 1;\nexport const unusedOne = 2;\n";
const PREFIX: &str = "// one\n// two\n// three\n";
/// A log message that a test sends to learn that the client received every
/// earlier message.
const CLIENT_MARKER: &str = "staleness-test-marker";

/// A server that runs the real analysis between two gates. The test holds a
/// run before the analysis reads any file (`started` / `release_start`) and
/// after the analysis has read every file (`analyzed` / `release_end`).
struct GatedServer {
    service: LspService<FallowLspServer>,
    publishes: Arc<StdMutex<Vec<serde_json::Value>>>,
    started: tokio::sync::mpsc::UnboundedReceiver<()>,
    analyzed: tokio::sync::mpsc::UnboundedReceiver<bool>,
    release_start: std::sync::mpsc::Sender<()>,
    release_end: std::sync::mpsc::Sender<()>,
    /// The runs that reached the runner so far.
    runs_started: Arc<std::sync::atomic::AtomicUsize>,
    /// Signals that the client received [`CLIENT_MARKER`].
    marker_seen: tokio::sync::mpsc::UnboundedReceiver<()>,
    _dir: tempfile::TempDir,
    index: PathBuf,
    lib: PathBuf,
}

impl GatedServer {
    /// `lib_rel` is the path of the library module below the root, and
    /// `index_imports` the names that `src/index.ts` imports from it.
    async fn new(lib_rel: &str, index_imports: &str, capabilities: serde_json::Value) -> Self {
        use futures::StreamExt;

        let dir = tempfile::tempdir().expect("temp dir");
        // The server canonicalizes its root with `dunce`, which gives
        // `C:\...` on Windows. `std::fs::canonicalize` gives `\\?\C:\...`,
        // and the URIs of that spelling name no file of the run.
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        let index = root.join("src/index.ts");
        let lib = root.join(lib_rel);
        std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"staleness","private":true,"main":"src/index.ts"}"#,
        )
        .unwrap();
        std::fs::write(&lib, LIB_DISK).unwrap();
        let index_path = index.clone();
        let lib_path = lib.clone();
        let write_index = move |imports: &str| {
            let spec = lib_path
                .strip_prefix(index_path.parent().unwrap())
                .unwrap()
                .with_extension("");
            std::fs::write(
                &index_path,
                format!(
                    "import {{ {imports} }} from './{}';\nconsole.log({imports});\n",
                    spec.display()
                ),
            )
            .unwrap();
        };
        write_index(index_imports);

        let (started_tx, started) = tokio::sync::mpsc::unbounded_channel();
        let (analyzed_tx, analyzed) = tokio::sync::mpsc::unbounded_channel();
        let (release_start, start_rx) = std::sync::mpsc::channel::<()>();
        let (release_end, end_rx) = std::sync::mpsc::channel::<()>();
        let runs_started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runner_runs_started = Arc::clone(&runs_started);
        let start_rx = Arc::new(StdMutex::new(start_rx));
        let end_rx = Arc::new(StdMutex::new(end_rx));
        let (mut service, mut socket) = LspService::build(move |client| {
            let mut server = FallowLspServer::new(client);
            let started_tx = started_tx.clone();
            let analyzed_tx = analyzed_tx.clone();
            let start_rx = Arc::clone(&start_rx);
            let end_rx = Arc::clone(&end_rx);
            let runs_started = Arc::clone(&runner_runs_started);
            server.analysis_runner = Arc::new(move |input: &BlockingAnalysisInput| {
                runs_started.fetch_add(1, Ordering::SeqCst);
                let _ = started_tx.send(());
                let _ = start_rx.lock().unwrap().recv_timeout(GATE_LIMIT);
                let output = run_blocking_analysis(input);
                let _ = analyzed_tx.send(output.is_ok());
                let _ = end_rx.lock().unwrap().recv_timeout(GATE_LIMIT);
                output
            });
            server
        })
        .finish();
        let initialize = Request::build("initialize")
            .params(json!({ "capabilities": capabilities }))
            .id(1)
            .finish();
        service
            .ready()
            .await
            .unwrap()
            .call(initialize)
            .await
            .unwrap()
            .unwrap();
        *service.inner().root.write().await = Some(root);
        let publishes = Arc::new(StdMutex::new(Vec::new()));
        let sink = Arc::clone(&publishes);
        let (marker_tx, marker_seen) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(message) = socket.next().await {
                let params = message.params().cloned().unwrap_or_default();
                match message.method() {
                    "textDocument/publishDiagnostics" => sink.lock().unwrap().push(params),
                    "window/logMessage" if params["message"] == CLIENT_MARKER => {
                        let _ = marker_tx.send(());
                    }
                    _ => {}
                }
            }
        });
        Self {
            service,
            publishes,
            started,
            analyzed,
            release_start,
            release_end,
            runs_started,
            marker_seen,
            _dir: dir,
            index,
            lib,
        }
    }

    fn backend(&self) -> &FallowLspServer {
        self.service.inner()
    }

    fn write_index(&self, imports: &str) {
        let spec = self
            .lib
            .strip_prefix(self.index.parent().unwrap())
            .unwrap()
            .with_extension("");
        std::fs::write(
            &self.index,
            format!(
                "import {{ {imports} }} from './{}';\nconsole.log({imports});\n",
                spec.display()
            ),
        )
        .unwrap();
    }

    async fn open(&self, uri: &Uri, version: i32, text: &str) {
        self.backend()
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(
                    uri.clone(),
                    "typescript".to_string(),
                    version,
                    text.to_string(),
                ),
            })
            .await;
    }

    async fn change(&self, uri: &Uri, version: i32, text: &str) {
        self.backend()
            .did_change(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier::new(uri.clone(), version),
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: text.to_string(),
                }],
            })
            .await;
    }

    async fn close(&self, uri: &Uri) {
        self.backend()
            .did_close(DidCloseTextDocumentParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
            })
            .await;
    }

    async fn save(&self, path: &Path) {
        self.backend()
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier::new(Uri::from_file_path(path).unwrap()),
                text: None,
            })
            .await;
    }

    /// The run reached the runner: the snapshot is taken, no file is read.
    async fn run_started(&mut self) {
        tokio::time::timeout(GATE_LIMIT, self.started.recv())
            .await
            .expect("a run must start")
            .unwrap();
    }

    /// Let the analysis read the files. Returns whether it finished (false:
    /// cancelled or failed).
    async fn analyze(&mut self) -> bool {
        self.release_start.send(()).unwrap();
        tokio::time::timeout(GATE_LIMIT, self.analyzed.recv())
            .await
            .expect("the analysis must end")
            .unwrap()
    }

    /// Let the run publish, and wait until the client has its messages.
    ///
    /// The run holds the analysis slot until it has sent its messages. The
    /// slot is then free, or the next run holds it and reaches the runner.
    async fn publish(&mut self) {
        let runs_before = self.runs_started.load(Ordering::SeqCst);
        self.release_end.send(()).unwrap();
        tokio::time::timeout(GATE_LIMIT, async {
            while self.backend().analysis_guard.try_lock().is_err()
                && self.runs_started.load(Ordering::SeqCst) == runs_before
            {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the run must end");
        self.client_caught_up().await;
    }

    /// Wait until the client has every message that the server sent so far.
    async fn client_caught_up(&mut self) {
        self.backend()
            .client
            .log_message(MessageType::INFO, CLIENT_MARKER)
            .await;
        tokio::time::timeout(GATE_LIMIT, self.marker_seen.recv())
            .await
            .expect("the client must receive the marker")
            .unwrap();
    }

    async fn full_run(&mut self) -> bool {
        self.run_started().await;
        let finished = self.analyze().await;
        self.publish().await;
        finished
    }

    /// The URI of each publish for the library module, as the client got it.
    fn lib_publish_uris(&self) -> Vec<String> {
        self.publishes
            .lock()
            .unwrap()
            .iter()
            .filter_map(|params| params["uri"].as_str())
            .filter(|uri| {
                uri.parse::<Uri>()
                    .ok()
                    .and_then(|uri| uri.to_file_path().map(|path| path.into_owned()))
                    .is_some_and(|path| path == self.lib)
            })
            .map(str::to_string)
            .collect()
    }

    /// The start lines of the diagnostics of each publish for the library
    /// module, in order, with the published document version.
    fn lib_publishes(&self) -> Vec<(Option<i64>, Vec<u64>)> {
        let lib = self.lib.clone();
        self.publishes
            .lock()
            .unwrap()
            .iter()
            .filter(|params| {
                params["uri"]
                    .as_str()
                    .and_then(|uri| uri.parse::<Uri>().ok())
                    .and_then(|uri| uri.to_file_path().map(|path| path.into_owned()))
                    .is_some_and(|path| path == lib)
            })
            .map(|params| {
                (
                    params["version"].as_i64(),
                    params["diagnostics"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|d| d["range"]["start"]["line"].as_u64().unwrap())
                        .collect(),
                )
            })
            .collect()
    }
}

fn lib_uri(server: &GatedServer) -> Uri {
    Uri::from_file_path(&server.lib).unwrap()
}

/// The unused export of `LIB_DISK` is on line 1. With `PREFIX` above it, it
/// is on line 4.
const FINDING_LINE: u64 = 1;

/// The positive control of the tests below: a clean buffer gets the finding
/// with its version.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clean_buffer_gets_the_finding_with_its_version() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![(Some(1), vec![FINDING_LINE])]);
}

/// A client without watched files reports the deleted file only through the
/// close of its document.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_close_of_a_deleted_file_clears_its_diagnostics() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    std::fs::remove_file(&server.lib).unwrap();
    server.close(&uri).await;
    assert!(server.full_run().await);
    assert_eq!(
        server.lib_publishes(),
        vec![(Some(1), vec![FINDING_LINE]), (None, vec![])]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_close_of_a_file_on_disk_starts_no_run() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    let epoch = server.backend().analysis_epoch.load(Ordering::SeqCst);
    server.close(&uri).await;
    assert_eq!(
        server.backend().analysis_epoch.load(Ordering::SeqCst),
        epoch
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn buffer_edited_during_the_run_gets_no_publish() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    server.run_started().await;
    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert!(server.analyze().await);
    server.publish().await;
    assert_eq!(server.lib_publishes(), vec![]);
}

/// A client starts the version again on each open, so the reopened buffer
/// has the version of the buffer that the run saw.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn buffer_reopened_with_other_content_at_the_same_version_gets_no_publish() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    server.run_started().await;
    assert!(server.analyze().await);
    server.close(&uri).await;
    server.open(&uri, 1, &format!("{PREFIX}{LIB_DISK}")).await;
    server.publish().await;
    assert_eq!(server.lib_publishes(), vec![]);
}

/// The URI of the library module as a client spells it that does not encode
/// `(` and `)`: the `url` crate, and so Zed and Helix, leave them as they
/// are. `Uri::from_file_path` encodes them.
fn unencoded_lib_uri(server: &GatedServer) -> Uri {
    // Decode only the parentheses. Other characters of the temp path, such
    // as a space, must stay encoded in a valid URI.
    let uri: Uri = lib_uri(server)
        .as_str()
        .replace("%28", "(")
        .replace("%29", ")")
        .parse()
        .unwrap();
    assert_ne!(uri, lib_uri(server), "the two spellings must differ");
    uri
}

/// Without one document key, the run finds no open document for the URI of
/// its diagnostics and publishes onto the edited buffer (#6696).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edited_buffer_with_an_unencoded_uri_gets_no_publish() {
    let mut server = GatedServer::new("src/(group)/lib.ts", "used", json!({})).await;
    let client_uri = unencoded_lib_uri(&server);
    server.open(&client_uri, 1, LIB_DISK).await;
    server.run_started().await;
    server
        .change(&client_uri, 2, &format!("{PREFIX}{LIB_DISK}"))
        .await;
    assert!(server.analyze().await);
    server.publish().await;
    assert_eq!(server.lib_publishes(), vec![]);
}

/// The client gets its own spelling back, for a push and for a pull (#6696).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clean_buffer_with_an_unencoded_uri_gets_its_finding_under_the_client_spelling() {
    let mut server = GatedServer::new("src/(group)/lib.ts", "used", json!({})).await;
    let client_uri = unencoded_lib_uri(&server);
    server.open(&client_uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);

    assert_eq!(server.lib_publishes(), vec![(Some(1), vec![FINDING_LINE])]);
    assert_eq!(
        server.lib_publish_uris(),
        vec![client_uri.as_str().to_string()],
        "a client may not recognise another spelling of its document"
    );
    assert_eq!(
        pull(&server, &client_uri, None).await,
        Pulled::Full(Some("0-1".to_string()), vec![1])
    );
    assert!(hover_on_finding(&server, &client_uri).await);
}

#[derive(Debug, PartialEq)]
enum Pulled {
    /// The `resultId` and the start line of each diagnostic.
    Full(Option<String>, Vec<u32>),
    Unchanged(String),
}

async fn pull(server: &GatedServer, uri: &Uri, previous_result_id: Option<&str>) -> Pulled {
    let report = server
        .backend()
        .diagnostic(DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            identifier: None,
            previous_result_id: previous_result_id.map(str::to_string),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .unwrap();
    match report {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
            let report = full.full_document_diagnostic_report;
            Pulled::Full(
                report.result_id,
                report.items.iter().map(|d| d.range.start.line).collect(),
            )
        }
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Unchanged(unchanged)) => {
            Pulled::Unchanged(unchanged.unchanged_document_diagnostic_report.result_id)
        }
        DocumentDiagnosticReportResult::Partial(_) => panic!("a report is expected"),
    }
}

/// Whether a hover on the line of the finding of `LIB_DISK` shows a finding.
async fn hover_on_finding(server: &GatedServer, uri: &Uri) -> bool {
    server
        .backend()
        .hover(HoverParams {
            text_document_position_params: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(uri.clone()),
                Position::new(1, 14),
            ),
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
        .await
        .unwrap()
        .is_some()
}

/// A pull never gets the ranges of other content as the result for the
/// buffer (#6697). A client that holds the result keeps it, as a push
/// client keeps the last publish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_for_an_edited_buffer_does_not_return_the_ranges_of_the_saved_file() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    let first = pull(&server, &uri, None).await;
    assert_eq!(first, Pulled::Full(Some("0-1".to_string()), vec![1]));
    assert_eq!(
        pull(&server, &uri, Some("0-1")).await,
        Pulled::Unchanged("0-1".to_string())
    );

    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert_eq!(
        pull(&server, &uri, None).await,
        Pulled::Full(None, vec![]),
        "line 1 of the edited buffer is a comment"
    );
    assert_eq!(
        pull(&server, &uri, Some("0-1")).await,
        Pulled::Unchanged("0-1".to_string()),
        "the client keeps the result that it holds"
    );

    server.change(&uri, 3, LIB_DISK).await;
    assert_eq!(
        pull(&server, &uri, None).await,
        Pulled::Full(Some("0-1".to_string()), vec![1]),
        "the buffer has the content of the result again"
    );
}

/// A hover and a code lens put a line of the last run onto the buffer
/// (#6702).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hover_and_code_lens_need_the_content_that_the_run_read() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    assert!(hover_on_finding(&server, &uri).await);
    assert!(code_lens_count(&server, &uri).await > 0);

    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert!(
        !hover_on_finding(&server, &uri).await,
        "line 1 of the edited buffer is a comment"
    );
    assert_eq!(code_lens_count(&server, &uri).await, 0);

    server.change(&uri, 3, LIB_DISK).await;
    assert!(hover_on_finding(&server, &uri).await);
    assert!(code_lens_count(&server, &uri).await > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_code_lens_requests_and_edits_stay_consistent() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);

    let backend = server.backend();
    let requests = std::iter::repeat_with(|| {
        let uri = uri.clone();
        async move {
            backend
                .code_lens(CodeLensParams {
                    text_document: TextDocumentIdentifier::new(uri),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                })
                .await
                .expect("code_lens succeeds")
        }
    })
    .take(8);
    let results = futures::future::join_all(requests).await;
    let first = results[0].as_ref().expect("expected non-empty lenses");
    assert!(!first.is_empty());
    for response in &results[1..] {
        assert_eq!(response.as_ref(), Some(first));
    }

    // Editing invalidates code lenses until the buffer matches the last run again.
    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert_eq!(code_lens_count(&server, &uri).await, 0);

    server.change(&uri, 3, LIB_DISK).await;
    assert_eq!(code_lens_count(&server, &uri).await, first.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_lens_drops_stale_result_when_document_changes_during_spawn_blocking() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = StdMutex::new(Some(entered_tx));
    let release_rx = StdMutex::new(release_rx);
    *server.backend().code_lens_build_hook.lock().unwrap() = Some(Box::new(move || {
        let tx = entered_tx.lock().unwrap().take();
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        let _ = release_rx.lock().unwrap().recv_timeout(GATE_LIMIT);
    }));

    let backend = server.backend();
    let uri_for_lens = uri.clone();
    let lens_fut = async {
        backend
            .code_lens(CodeLensParams {
                text_document: TextDocumentIdentifier::new(uri_for_lens),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            })
            .await
            .expect("code_lens succeeds")
    };
    let edit_fut = async {
        tokio::time::timeout(GATE_LIMIT, entered_rx)
            .await
            .expect("code_lens should enter spawn_blocking")
            .expect("entered channel open");

        // Overlapping edit arrives while spawn_blocking is building lenses for version 1.
        backend
            .did_change(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier::new(uri.clone(), 2),
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: format!("{PREFIX}{LIB_DISK}"),
                }],
            })
            .await;
        let _ = release_tx.send(());
    };

    let (lenses, ()) = tokio::join!(lens_fut, edit_fut);
    assert!(
        lenses.is_none(),
        "stale code lenses computed before an overlapping edit must be dropped: {lenses:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_lens_drops_stale_result_when_analysis_snapshot_changes_during_spawn_blocking() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    // Close the document so this also verifies closed-document snapshot validation.
    server
        .backend()
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
        })
        .await;

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = StdMutex::new(Some(entered_tx));
    let release_rx = StdMutex::new(release_rx);
    *server.backend().code_lens_build_hook.lock().unwrap() = Some(Box::new(move || {
        let tx = entered_tx.lock().unwrap().take();
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        let _ = release_rx.lock().unwrap().recv_timeout(GATE_LIMIT);
    }));

    let backend = server.backend();
    let uri_for_lens = uri.clone();
    let lens_fut = async {
        backend
            .code_lens(CodeLensParams {
                text_document: TextDocumentIdentifier::new(uri_for_lens),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            })
            .await
            .expect("code_lens succeeds")
    };
    let update_fut = async {
        tokio::time::timeout(GATE_LIMIT, entered_rx)
            .await
            .expect("code_lens should enter spawn_blocking")
            .expect("entered channel open");

        // Publish a newer analysis snapshot while spawn_blocking is building lenses.
        *backend.analysis.write().await = Some(LspAnalysisSnapshot::new(
            crate::editor::EditorAnalysisResults::default(),
            crate::editor::EditorDuplicationReport::default(),
            Vec::new(),
        ));
        let _ = release_tx.send(());
    };

    let (lenses, ()) = tokio::join!(lens_fut, update_fut);
    assert!(
        lenses.is_none(),
        "stale code lenses computed before an intervening analysis snapshot must be dropped: {lenses:?}"
    );
}

async fn code_lens_count(server: &GatedServer, uri: &Uri) -> usize {
    server
        .backend()
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .unwrap()
        .map_or(0, |lenses| lenses.len())
}

/// The buffer has the content that the analysis read, at a higher version
/// than at the start of the run. `didChange` starts no run, so without this
/// publish the file shows no finding until the next save (#6698).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edit_and_undo_during_the_run_gets_the_finding_with_the_new_version() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    server.run_started().await;
    server.change(&uri, 2, &format!("x{LIB_DISK}")).await;
    server.change(&uri, 3, LIB_DISK).await;
    assert!(server.analyze().await);
    server.publish().await;
    assert_eq!(server.lib_publishes(), vec![(Some(3), vec![FINDING_LINE])]);
}

/// Another tool rewrites an open, unchanged file, and the editor does not
/// reload the buffer. The client registers no file watcher
/// (`capabilities: {}`), so no event reports the rewrite (#6699).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_rewritten_under_a_buffer_of_a_client_without_a_file_watcher_gets_no_publish() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![(Some(1), vec![FINDING_LINE])]);

    std::fs::write(&server.lib, format!("{PREFIX}{LIB_DISK}")).unwrap();
    server.save(&server.index.clone()).await;
    assert!(server.full_run().await);

    assert_eq!(
        server.lib_publishes(),
        vec![(Some(1), vec![FINDING_LINE])],
        "the buffer still has two lines, and the file has the export on line 4",
    );
}

/// The rewrite lands after the start of the run and before the analysis
/// reads the file. The watched-file event arrives after the publish, and
/// its run must not keep a wrong publish in place (#6700).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_rewritten_between_the_start_of_the_run_and_its_read_gets_no_publish() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);

    server.save(&server.index.clone()).await;
    server.run_started().await;
    std::fs::write(&server.lib, format!("{PREFIX}{LIB_DISK}")).unwrap();
    assert!(server.analyze().await);
    server.publish().await;
    server
        .backend()
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(uri.clone(), FileChangeType::CHANGED)],
        })
        .await;
    assert!(server.full_run().await);

    assert_eq!(
        server.lib_publishes(),
        vec![(Some(1), vec![FINDING_LINE])],
        "the buffer still has two lines",
    );
}

/// A file is opened, edited and saved while a run that already read the old
/// file is in flight. The run is the one after a cancelled run, which the
/// save cannot cancel. The buffer equals the disk at publish time, but the
/// run read other content (#6701).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_opened_edited_and_saved_during_the_run_waits_for_the_run_of_the_save() {
    let mut server = GatedServer::new("src/lib.ts", "used, unusedOne", json!({})).await;
    let uri = lib_uri(&server);
    let index = server.index.clone();

    server.save(&index).await;
    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![], "every export is used");

    // The user drops one import and saves, twice in a row.
    server.write_index("used");
    server.save(&index).await;
    server.run_started().await;
    server.save(&index).await;
    let finished = server.analyze().await;
    server.publish().await;
    assert!(!finished, "the second save cancels the run");

    server.run_started().await;
    assert!(server.analyze().await);
    // The analysis has read the library module with two lines. Now the user
    // opens it, adds three lines at the top and saves.
    server.open(&uri, 1, LIB_DISK).await;
    let edited = format!("{PREFIX}{LIB_DISK}");
    server.change(&uri, 2, &edited).await;
    std::fs::write(&server.lib, &edited).unwrap();
    server.save(&server.lib.clone()).await;
    server.publish().await;
    assert_eq!(
        server.lib_publishes(),
        vec![],
        "the run read the file before the edit"
    );

    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![(Some(2), vec![4])]);
}

/// A client changes its filter on diagnostic codes and asks for a refresh.
/// It filters a full report only, so an `unchanged` report would leave the
/// old filter on the screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_after_a_refresh_request_gets_a_full_report() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    assert!(server.full_run().await);
    assert_eq!(
        pull(&server, &uri, Some("0-1")).await,
        Pulled::Unchanged("0-1".to_string())
    );

    server.backend().refresh_diagnostics().await.unwrap();
    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert_eq!(
        pull(&server, &uri, Some("0-1")).await,
        Pulled::Unchanged("0-1".to_string()),
        "the server has no range for the edited buffer, so the client keeps its result"
    );

    server.change(&uri, 3, LIB_DISK).await;
    assert_eq!(
        pull(&server, &uri, Some("0-1")).await,
        Pulled::Full(Some("1-1".to_string()), vec![1])
    );
    assert_eq!(
        pull(&server, &uri, Some("1-1")).await,
        Pulled::Unchanged("1-1".to_string())
    );
}

/// The buffer differs from the file when the run publishes, and the user
/// restores it afterwards. No save and no file event follows, so the change
/// itself starts the run that gives the document its finding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn buffer_restored_after_the_publish_gets_the_finding_from_a_new_run() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    server.run_started().await;
    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert!(server.analyze().await);
    server.publish().await;
    assert_eq!(server.lib_publishes(), vec![]);

    server.change(&uri, 3, LIB_DISK).await;
    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![(Some(3), vec![FINDING_LINE])]);
}

/// The user restores the buffer after the run decided on its publishes and
/// before the run stored its evidence, so `didChange` compares with the run
/// before. The run itself then finds the document that lacks its results.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_finds_the_open_document_that_lacks_its_results() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let uri = lib_uri(&server);
    server.open(&uri, 1, LIB_DISK).await;
    server.run_started().await;
    server.change(&uri, 2, &format!("{PREFIX}{LIB_DISK}")).await;
    assert!(server.analyze().await);
    server.publish().await;
    assert!(!server.backend().open_document_lacks_last_run().await);

    // The state after a restore that no `didChange` handler compared with
    // the evidence of this run.
    server
        .backend()
        .documents
        .write()
        .await
        .insert(uri.clone(), DocumentState::new(3, LIB_DISK.to_string()));
    assert!(server.backend().open_document_lacks_last_run().await);
}

/// A client that keys diagnostics by the URI string holds the diagnostics
/// of a closed file under the spelling of the server. When it opens the
/// file under its own spelling, the server moves them there and keeps that
/// spelling after the close (#6696).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnostics_of_a_file_move_to_the_spelling_that_the_client_opens_it_with() {
    let mut server = GatedServer::new("src/(group)/lib.ts", "used", json!({})).await;
    let key = lib_uri(&server).as_str().to_string();
    let client_uri = unencoded_lib_uri(&server);
    let spelled = client_uri.as_str().to_string();
    let index = server.index.clone();

    server.save(&index).await;
    assert!(server.full_run().await);
    assert_eq!(server.lib_publishes(), vec![(None, vec![FINDING_LINE])]);
    assert_eq!(server.lib_publish_uris(), vec![key.clone()]);

    server.open(&client_uri, 1, LIB_DISK).await;
    server.client_caught_up().await;
    assert_eq!(
        server.lib_publishes(),
        vec![
            (None, vec![FINDING_LINE]),
            (None, vec![]),
            (Some(1), vec![FINDING_LINE])
        ]
    );
    assert_eq!(
        server.lib_publish_uris(),
        vec![key.clone(), key.clone(), spelled.clone()]
    );

    server.close(&client_uri).await;
    server.save(&index).await;
    assert!(server.full_run().await);
    assert_eq!(
        server.lib_publish_uris(),
        vec![key.clone(), key, spelled.clone(), spelled],
        "the closed file keeps the spelling of the client"
    );
    assert_eq!(
        server.lib_publishes().last(),
        Some(&(None, vec![FINDING_LINE]))
    );
}

const MANIFEST: &str = r#"{
  "name": "staleness",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "left-pad": "1.0.0"
  }
}
"#;
/// The line of `left-pad` in [`MANIFEST`], which no module imports.
const MANIFEST_FINDING_LINE: u32 = 5;

/// The analysis reads a `package.json` without a parse, so a run has no
/// content hash for it. A run that cannot prove the content of the file
/// gives a pull for the opened document no diagnostics, and the open starts
/// a run that can.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_for_a_manifest_opened_after_the_run_gets_its_finding() {
    let mut server = GatedServer::new("src/lib.ts", "used", json!({})).await;
    let manifest = server
        .index
        .parent()
        .unwrap()
        .with_file_name("package.json");
    // Written a moment before the run: the timestamps of the file do not
    // show that it was unchanged during the run.
    std::fs::write(&manifest, MANIFEST).unwrap();
    let uri = Uri::from_file_path(&manifest).unwrap();
    let index = server.index.clone();
    let lib = lib_uri(&server);

    server.save(&index).await;
    assert!(server.full_run().await);
    // The first pull makes the client a pull client.
    pull(&server, &lib, None).await;

    server.open(&uri, 1, MANIFEST).await;
    assert_eq!(pull(&server, &uri, None).await, Pulled::Full(None, vec![]));
    assert!(server.full_run().await);
    let Pulled::Full(Some(_), lines) = pull(&server, &uri, None).await else {
        panic!("a result for the buffer is expected");
    };
    assert_eq!(lines, vec![MANIFEST_FINDING_LINE]);

    // The next run reads the closed file before and after the analysis,
    // so its result is ready when the client opens the document again.
    server.close(&uri).await;
    server.save(&index).await;
    assert!(server.full_run().await);
    server.open(&uri, 2, MANIFEST).await;
    let Pulled::Full(Some(_), lines) = pull(&server, &uri, None).await else {
        panic!("a result for the buffer is expected");
    };
    assert_eq!(lines, vec![MANIFEST_FINDING_LINE]);
}
