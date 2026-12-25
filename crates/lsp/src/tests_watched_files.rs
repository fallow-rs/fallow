use super::{
    DidChangeWatchedFilesParams, DidSaveTextDocumentParams, FallowLspServer, FileChangeType,
    FileEvent, LanguageServer, LspService, Ordering, Path, TextDocumentIdentifier, Uri,
    session_store, watched_file_globs,
};

#[test]
fn watched_file_globs_cover_every_discovered_source_extension() {
    let patterns: Vec<_> = watched_file_globs()
        .iter()
        .map(|glob| {
            fallow_config::extglob::ExtglobMatcher::new(glob, &[]).expect("valid watcher glob")
        })
        .collect();
    for extension in fallow_engine::discover::SOURCE_EXTENSIONS {
        let path = format!("src/example.{extension}");
        assert!(
            patterns.iter().any(|glob| glob.is_match(Path::new(&path))),
            "no watcher for {path}"
        );
    }
}

#[test]
fn watched_file_globs_cover_every_config_file_name() {
    let globs = watched_file_globs();

    for name in fallow_config::CONFIG_FILE_NAMES {
        let expected = format!("**/{name}");
        assert!(
            globs.contains(&expected),
            "{name} is a config file the loader reads, so the watcher must register {expected}: {globs:?}"
        );
    }
}

#[test]
fn watched_file_globs_cover_every_near_miss_config_file_name() {
    let globs = watched_file_globs();

    for name in fallow_config::UNRECOGNIZED_CONFIG_FILE_NAMES {
        let expected = format!("**/{name}");
        assert!(
            globs.contains(&expected),
            "a run reports a notice for {name}, so the watcher must register {expected}: {globs:?}"
        );
        assert!(
            session_store::session_input_file(Path::new(name)),
            "a created or removed {name} must load the kept sessions again"
        );
    }
}

#[test]
fn workspace_manifests_are_watched_session_inputs() {
    let globs = watched_file_globs();

    for name in ["pnpm-workspace.yaml", "deno.json", "deno.jsonc"] {
        let expected = format!("**/{name}");
        assert!(
            globs.contains(&expected),
            "workspace discovery reads {name}, so the watcher must register {expected}: {globs:?}"
        );
        assert!(
            session_store::session_input_file(Path::new(name)),
            "an edit to {name} must load the kept sessions again"
        );
    }
}

#[test]
fn gitignore_lockfiles_and_tsconfig_variants_are_watched_session_inputs() {
    let globs = watched_file_globs();
    let matchers: Vec<_> = globs
        .iter()
        .map(|glob| {
            fallow_config::extglob::ExtglobMatcher::new(glob, &[]).expect("valid watcher glob")
        })
        .collect();

    for path in [
        ".gitignore",
        "packages/web/.gitignore",
        "tsconfig.base.json",
        "tsconfig.app.jsonc",
        "jsconfig.json",
        "deno.lock",
        "npm-shrinkwrap.json",
        "nx.json",
        "packages/web/project.json",
    ] {
        assert!(
            matchers.iter().any(|glob| glob.is_match(Path::new(path))),
            "watcher globs must match {path}: {globs:?}"
        );
        assert!(
            session_store::session_input_file(Path::new(path)),
            "an edit to {path} must mark kept sessions stale"
        );
    }
}

#[test]
fn watched_file_globs_and_staleness_cover_pnpm_include_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\ninclude:\n  ./.config/pnpm/catalog.yaml: '*'\n",
    )
    .expect("write pnpm-workspace.yaml");

    let globs = super::watched_file_globs_for_root(Some(root));
    assert!(
        globs.contains(&"**/.config/pnpm/catalog.yaml".to_string()),
        "LSP watched globs must include declared pnpm include paths: {globs:?}"
    );
    assert!(
        session_store::is_pnpm_include_file(Some(root), &root.join(".config/pnpm/catalog.yaml")),
        "missing pnpm include file must still be recognized as a session input"
    );
    assert!(
        !session_store::is_pnpm_include_file(Some(root), &root.join(".config/pnpm/other.yaml")),
        "unrelated yaml file must not match"
    );
}

fn write_source(dir: &Path, name: &str, content: &str) -> Uri {
    let path = dir.join(name);
    std::fs::write(&path, content).expect("write source");
    Uri::from_file_path(&path).expect("file uri")
}

async fn send_watched(backend: &FallowLspServer, uri: &Uri, typ: FileChangeType) {
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(uri.clone(), typ)],
        })
        .await;
}

fn epoch(backend: &FallowLspServer) -> u64 {
    backend.analysis_epoch.load(Ordering::SeqCst)
}

fn quiet_backend() -> (LspService<FallowLspServer>, tower_lsp_server::ClientSocket) {
    let (service, socket) = LspService::build(FallowLspServer::new).finish();
    // No run starts at once, so the test reads the epoch of the events only.
    service
        .inner()
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    (service, socket)
}

// A watcher that keeps reporting a file whose content does not change made
// each report start a new run, so the server never came to rest (#5278).
#[tokio::test(flavor = "current_thread")]
async fn repeated_watched_events_for_unchanged_content_start_one_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = quiet_backend();
    let backend = service.inner();
    let uri = write_source(dir.path(), ".fallowrc.json", "{}\n");

    let before = epoch(backend);
    for _ in 0..5 {
        send_watched(backend, &uri, FileChangeType::CHANGED).await;
    }
    assert_eq!(
        epoch(backend),
        before + 1,
        "only the first event is a change"
    );
}

// One editor save sends `didSave` and then a watched-file event for the same
// content. The second event cancelled the run of the first one.
#[tokio::test(flavor = "current_thread")]
async fn the_watched_event_of_a_save_starts_no_second_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = quiet_backend();
    let backend = service.inner();
    let uri = write_source(dir.path(), "a.ts", "export const a = 1;\n");

    let before = epoch(backend);
    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            text: None,
        })
        .await;
    send_watched(backend, &uri, FileChangeType::CHANGED).await;
    assert_eq!(epoch(backend), before + 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_watched_event_with_new_content_starts_a_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = quiet_backend();
    let backend = service.inner();
    let uri = write_source(dir.path(), "a.ts", "export const a = 1;\n");
    send_watched(backend, &uri, FileChangeType::CHANGED).await;

    let before = epoch(backend);
    write_source(dir.path(), "a.ts", "export const a = 2;\n");
    send_watched(backend, &uri, FileChangeType::CHANGED).await;
    assert_eq!(epoch(backend), before + 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_deleted_and_created_file_starts_a_run_each_time() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = quiet_backend();
    let backend = service.inner();
    let uri = write_source(dir.path(), "a.ts", "export const a = 1;\n");
    send_watched(backend, &uri, FileChangeType::CHANGED).await;

    let before = epoch(backend);
    std::fs::remove_file(dir.path().join("a.ts")).expect("remove");
    send_watched(backend, &uri, FileChangeType::DELETED).await;
    write_source(dir.path(), "a.ts", "export const a = 1;\n");
    send_watched(backend, &uri, FileChangeType::CREATED).await;
    assert_eq!(epoch(backend), before + 2);
}

// A client can report one event for a deleted directory and none for its
// files. A file created again with its old content must still start a run.
#[tokio::test(flavor = "current_thread")]
async fn a_created_file_with_known_content_starts_a_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join("src")).expect("src dir");
    let (service, _socket) = quiet_backend();
    let backend = service.inner();
    let uri = write_source(&dir.path().join("src"), "a.ts", "export const a = 1;\n");
    send_watched(backend, &uri, FileChangeType::CHANGED).await;

    let before = epoch(backend);
    send_watched(backend, &uri, FileChangeType::CREATED).await;
    assert_eq!(epoch(backend), before + 1);

    send_watched(backend, &uri, FileChangeType::CHANGED).await;
    assert_eq!(
        epoch(backend),
        before + 1,
        "the created event records the file"
    );

    let src = Uri::from_file_path(dir.path().join("src")).expect("dir uri");
    send_watched(backend, &src, FileChangeType::DELETED).await;
    send_watched(backend, &uri, FileChangeType::CHANGED).await;
    assert_eq!(
        epoch(backend),
        before + 3,
        "the directory delete forgets the record of its files",
    );
}

async fn init_dynamic_watcher_server()
-> (LspService<FallowLspServer>, tower_lsp_server::ClientSocket) {
    use tower::{Service, ServiceExt};
    use tower_lsp_server::jsonrpc::Request;

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(serde_json::json!({
            "capabilities": {
                "workspace": {
                    "didChangeWatchedFiles": { "dynamicRegistration": true }
                }
            }
        }))
        .id(1)
        .finish();
    service
        .ready()
        .await
        .expect("service ready")
        .call(initialize)
        .await
        .expect("initialize call")
        .expect("initialize response");
    (service, socket)
}

#[tokio::test(flavor = "current_thread")]
async fn watched_file_registration_delayed_response_does_not_block_or_assume_freshness() {
    use futures::{SinkExt, StreamExt};
    use ls_types::InitializedParams;
    use tower_lsp_server::jsonrpc::Response;

    let (service, mut socket) = init_dynamic_watcher_server().await;
    let backend = service.inner();

    // Before registration completes, clean-buffer trust and session reuse stay off.
    assert!(!backend.watched_file_registration.load(Ordering::SeqCst));
    assert!(!backend.lock_sessions().is_enabled());

    // `initialized` must return immediately without awaiting client/registerCapability.
    tokio::time::timeout(
        std::time::Duration::from_millis(500),
        backend.initialized(InitializedParams {}),
    )
    .await
    .expect("initialized must not block on client/registerCapability");

    // Read the outbound registration request while still withholding the response.
    let request = loop {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
            .await
            .expect("registerCapability request must arrive")
            .expect("client socket open");
        if message.method() == "client/registerCapability" {
            break message;
        }
    };

    // Still unanswered: watcher-dependent assumptions must remain off.
    assert!(!backend.watched_file_registration.load(Ordering::SeqCst));
    assert!(!backend.lock_sessions().is_enabled());

    // Delayed success enables both clean-buffer trust and session reuse.
    let id = request.id().expect("registerCapability has id").clone();
    socket
        .send(Response::from_ok(id, serde_json::json!(null)))
        .await
        .expect("send ok response");

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !backend.watched_file_registration.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("watched_file_registration should flip true after response");
    assert!(backend.lock_sessions().is_enabled());
}

#[tokio::test(flavor = "current_thread")]
async fn watched_file_registration_rejection_logs_warning_and_keeps_reuse_off() {
    use futures::{SinkExt, StreamExt};
    use ls_types::InitializedParams;
    use tower_lsp_server::jsonrpc::{Error, Response};

    let (service, mut socket) = init_dynamic_watcher_server().await;
    let backend = service.inner();
    backend.initialized(InitializedParams {}).await;

    let request = loop {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
            .await
            .expect("registerCapability request must arrive")
            .expect("client socket open");
        if message.method() == "client/registerCapability" {
            break message;
        }
    };

    let id = request.id().expect("registerCapability has id").clone();
    socket
        .send(Response::from_error(id, Error::method_not_found()))
        .await
        .expect("send error response");

    let mut saw_warning = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        let Ok(Some(message)) =
            tokio::time::timeout(std::time::Duration::from_millis(200), socket.next()).await
        else {
            break;
        };
        if message.method() == "window/logMessage"
            && message
                .params()
                .and_then(|params| params.get("message"))
                .and_then(serde_json::Value::as_str)
                .is_some_and(|text| text.contains("could not register watched files"))
        {
            saw_warning = true;
            break;
        }
    }

    assert!(saw_warning, "rejection must log a warning message");
    assert!(!backend.watched_file_registration.load(Ordering::SeqCst));
    assert!(!backend.lock_sessions().is_enabled());
}

const CYCLE_A_DISK: &str = "import { b } from './b';\nexport const a = b;\n";

async fn setup_late_registration_cycle_server() -> (
    tempfile::TempDir,
    LspService<FallowLspServer>,
    tower_lsp_server::ClientSocket,
    Uri,
    Uri,
) {
    use ls_types::InitializedParams;
    use tower::{Service, ServiceExt};
    use tower_lsp_server::jsonrpc::Request;

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"late-reg","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(root.join("src/a.ts"), CYCLE_A_DISK).expect("write a.ts");
    std::fs::write(
        root.join("src/b.ts"),
        "import { a } from './a';\nexport const b = a;\n",
    )
    .expect("write b.ts");
    std::fs::write(
        root.join("src/index.ts"),
        "import { a } from './a';\nexport const main = a;\n",
    )
    .expect("write index.ts");

    let root_uri = Uri::from_file_path(&root).expect("root URI");
    let a_uri = Uri::from_file_path(root.join("src/a.ts")).expect("a.ts URI");
    let index_uri = Uri::from_file_path(root.join("src/index.ts")).expect("index.ts URI");

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(serde_json::json!({
            "rootUri": root_uri.as_str(),
            "capabilities": {
                "workspace": {
                    "didChangeWatchedFiles": { "dynamicRegistration": true },
                    "diagnostics": { "refreshSupport": true }
                }
            }
        }))
        .id(1)
        .finish();
    service
        .ready()
        .await
        .expect("service ready")
        .call(initialize)
        .await
        .expect("initialize call")
        .expect("initialize response");
    service.inner().initialized(InitializedParams {}).await;
    (dir, service, socket, a_uri, index_uri)
}

#[tokio::test(flavor = "current_thread")]
async fn late_watched_file_registration_invalidates_pre_registration_known_clean() {
    use futures::{SinkExt, StreamExt};
    use ls_types::{
        DidChangeTextDocumentParams, DidOpenTextDocumentParams, TextDocumentContentChangeEvent,
        TextDocumentItem, VersionedTextDocumentIdentifier,
    };
    use tower_lsp_server::jsonrpc::Response;

    let (_dir, service, mut socket, a_uri, index_uri) =
        setup_late_registration_cycle_server().await;
    let backend = service.inner();

    let reg_request = loop {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
            .await
            .expect("registerCapability must arrive")
            .expect("socket open");
        if message.method() == "client/registerCapability" {
            break message;
        }
    };

    backend
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                a_uri.clone(),
                "typescript".to_string(),
                1,
                "export const a = 1;\n".to_string(),
            ),
        })
        .await;
    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(a_uri.clone()),
            text: None,
        })
        .await;

    let (complete_tx, mut complete_rx) = tokio::sync::mpsc::unbounded_channel();
    let reg_id = reg_request.id().expect("registerCapability id").clone();
    socket
        .send(Response::from_ok(reg_id, serde_json::json!(null)))
        .await
        .expect("ack registerCapability");
    tokio::spawn(async move {
        while let Some(message) = socket.next().await {
            if message.method() == "fallow/analysisComplete" {
                let _ = complete_tx.send(());
            } else if let Some(id) = message.id() {
                let _ = socket
                    .send(Response::from_ok(id.clone(), serde_json::json!(null)))
                    .await;
            }
        }
    });

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !backend.watched_file_registration.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("watched_file_registration must flip true");

    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), complete_rx.recv()).await;
    while complete_rx.try_recv().is_ok() {}

    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(index_uri),
            text: None,
        })
        .await;
    tokio::time::timeout(std::time::Duration::from_secs(15), complete_rx.recv())
        .await
        .expect("post-registration analysis must complete")
        .expect("channel open");

    backend
        .did_change(DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier::new(a_uri.clone(), 2),
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: CYCLE_A_DISK.to_string(),
            }],
        })
        .await;
    tokio::time::timeout(std::time::Duration::from_secs(15), complete_rx.recv())
        .await
        .expect("didChange to disk content must trigger recovery analysis")
        .expect("channel open");

    let items = pull_full_diagnostics(backend, a_uri).await;
    assert!(
        items.iter().any(|d| d.code
            == Some(ls_types::NumberOrString::String(
                "circular-dependency".into()
            ))),
        "recovery analysis must surface circular-dependency, got: {items:?}"
    );
}

async fn pull_full_diagnostics(backend: &FallowLspServer, uri: Uri) -> Vec<ls_types::Diagnostic> {
    use ls_types::{
        DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
        PartialResultParams, WorkDoneProgressParams,
    };

    let report = backend
        .diagnostic(DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier::new(uri),
            identifier: None,
            previous_result_id: None,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("pull diagnostic ok");
    match report {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
            full.full_document_diagnostic_report.items
        }
        other => panic!("expected full report, got {other:?}"),
    }
}
