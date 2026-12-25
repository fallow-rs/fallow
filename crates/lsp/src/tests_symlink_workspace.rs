//! Workspace identity when the client opens a workspace through a directory
//! symlink: push diagnostics, pull diagnostics, hover, code actions, code
//! lenses, `didClose`, file deletion, retargeted symlinks, pending roots, and
//! concurrent logical/physical opens.

#![cfg(unix)]

use super::*;

use futures::StreamExt;
use serde_json::json;
use tower::{Service, ServiceExt};
use tower_lsp_server::jsonrpc::Request;

const LIB_SOURCE: &str = "export const usedExport = 1;\nexport const unusedExport = 2;\n";
const ORPHAN_SOURCE: &str = "export const orphanValue = 3;\n";

struct SymlinkFixture {
    _dir: tempfile::TempDir,
    base: PathBuf,
    physical_root: PathBuf,
    logical_root: PathBuf,
    logical_lib_uri: Uri,
    physical_lib_uri: Uri,
    logical_orphan_uri: Uri,
    physical_orphan_uri: Uri,
    service: LspService<FallowLspServer>,
    publishes: Arc<StdMutex<Vec<serde_json::Value>>>,
    complete_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
}

async fn setup_symlink_fixture(refresh_support: bool) -> SymlinkFixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = canonicalize_for_lsp(dir.path());
    let physical_root = base.join("real-workspace");
    let logical_root = base.join("link-workspace");
    std::fs::create_dir_all(physical_root.join("src")).expect("create src dir");
    std::os::unix::fs::symlink(&physical_root, &logical_root).expect("create workspace symlink");

    write_sample_project(&physical_root);

    let logical_root_uri = Uri::from_file_path(&logical_root).expect("logical root URI");
    let logical_lib_uri =
        Uri::from_file_path(logical_root.join("src/lib.ts")).expect("logical lib URI");
    let physical_lib_uri =
        Uri::from_file_path(physical_root.join("src/lib.ts")).expect("physical lib URI");
    let logical_orphan_uri =
        Uri::from_file_path(logical_root.join("src/orphan.ts")).expect("logical orphan URI");
    let physical_orphan_uri =
        Uri::from_file_path(physical_root.join("src/orphan.ts")).expect("physical orphan URI");

    let (mut service, publishes, complete_rx) = start_test_service();
    // A reference lens carries its document URI only for a client that lists
    // the command.
    let mut capabilities = json!({
        "experimental": { "commands": { "commands": ["fallow.showReferences"] } }
    });
    if refresh_support {
        capabilities["workspace"] = json!({ "diagnostics": { "refreshSupport": true } });
    }
    initialize_with_folder(
        &mut service,
        &logical_root_uri,
        "link-workspace",
        capabilities,
    )
    .await;

    SymlinkFixture {
        _dir: dir,
        base,
        physical_root,
        logical_root,
        logical_lib_uri,
        physical_lib_uri,
        logical_orphan_uri,
        physical_orphan_uri,
        service,
        publishes,
        complete_rx,
    }
}

fn write_sample_project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-symlink","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedExport } from './lib';\nconsole.log(usedExport);\n",
    )
    .expect("write index.ts");
    std::fs::write(root.join("src/lib.ts"), LIB_SOURCE).expect("write lib.ts");
    std::fs::write(root.join("src/orphan.ts"), ORPHAN_SOURCE).expect("write orphan.ts");
}

fn start_test_service() -> (
    LspService<FallowLspServer>,
    Arc<StdMutex<Vec<serde_json::Value>>>,
    tokio::sync::mpsc::UnboundedReceiver<()>,
) {
    let (service, mut socket) = LspService::build(FallowLspServer::new).finish();
    let publishes = Arc::new(StdMutex::new(Vec::<serde_json::Value>::new()));
    let publishes_sink = Arc::clone(&publishes);
    let (complete_tx, complete_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(message) = socket.next().await {
            let params = message.params().cloned().unwrap_or_default();
            match message.method() {
                "textDocument/publishDiagnostics" => {
                    publishes_sink.lock().expect("publishes lock").push(params);
                }
                "fallow/analysisComplete" => {
                    let _ = complete_tx.send(());
                }
                _ => {}
            }
        }
    });
    (service, publishes, complete_rx)
}

async fn initialize_with_folder(
    service: &mut LspService<FallowLspServer>,
    folder_uri: &Uri,
    name: &str,
    capabilities: serde_json::Value,
) {
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": capabilities,
            "workspaceFolders": [{ "uri": folder_uri.as_str(), "name": name }]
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
}

async fn wait_for_analysis_complete(rx: &mut tokio::sync::mpsc::UnboundedReceiver<()>) {
    tokio::time::timeout(Duration::from_secs(20), rx.recv())
        .await
        .expect("timed out waiting for analysisComplete")
        .expect("socket closed before analysisComplete");
}

fn take_publishes(publishes: &Arc<StdMutex<Vec<serde_json::Value>>>) -> Vec<serde_json::Value> {
    std::mem::take(&mut *publishes.lock().expect("publishes lock"))
}

fn pull_items(report: DocumentDiagnosticReportResult) -> Vec<Diagnostic> {
    match report {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
            full.full_document_diagnostic_report.items
        }
        other => panic!("expected full pull diagnostic report, got {other:?}"),
    }
}

fn edit_target_uris(actions: &[CodeActionOrCommand]) -> Vec<Uri> {
    let mut uris = Vec::new();
    for item in actions {
        let CodeActionOrCommand::CodeAction(action) = item else {
            continue;
        };
        let Some(edit) = &action.edit else {
            continue;
        };
        if let Some(changes) = &edit.changes {
            uris.extend(changes.keys().cloned());
        }
        if let Some(DocumentChanges::Operations(ops)) = &edit.document_changes {
            for op in ops {
                if let DocumentChangeOperation::Op(ResourceOp::Delete(delete)) = op {
                    uris.push(delete.uri.clone());
                }
            }
        }
    }
    uris
}

fn lens_has_usage_for_uri(lenses: &[CodeLens], expected_uri: &Uri) -> bool {
    lenses.iter().any(|lens| {
        lens.command.as_ref().is_some_and(|cmd| {
            cmd.title == "imported by 1 file"
                && cmd
                    .arguments
                    .as_ref()
                    .and_then(|args| args.first())
                    .and_then(serde_json::Value::as_str)
                    == Some(expected_uri.as_str())
        })
    })
}

async fn open_ts_document(backend: &FallowLspServer, uri: &Uri, text: &str) {
    backend
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: uri.clone(),
                language_id: "typescript".to_string(),
                version: 1,
                text: text.to_string(),
            },
        })
        .await;
}

async fn pull_diagnostics(backend: &FallowLspServer, uri: &Uri) -> Vec<Diagnostic> {
    pull_items(
        backend
            .diagnostic(DocumentDiagnosticParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
                identifier: None,
                previous_result_id: None,
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            })
            .await
            .expect("pull diagnostic ok"),
    )
}

async fn hover_at(
    backend: &FallowLspServer,
    uri: &Uri,
    line: u32,
    character: u32,
) -> Option<Hover> {
    backend
        .hover(HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
                position: Position::new(line, character),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
        .await
        .expect("hover ok")
}

async fn code_actions_on_line(
    backend: &FallowLspServer,
    uri: &Uri,
    line: u32,
) -> Option<CodeActionResponse> {
    backend
        .code_action(CodeActionParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            range: Range::new(Position::new(line, 0), Position::new(line, 20)),
            context: CodeActionContext::default(),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("code_action ok")
}

fn assert_initial_pushes(
    publishes: &[serde_json::Value],
    logical_lib_uri: &Uri,
    physical_lib_uri: &Uri,
    logical_orphan_uri: &Uri,
) {
    let lib_push = publishes
        .iter()
        .find(|p| p["uri"] == json!(logical_lib_uri.as_str()))
        .expect("expected push diagnostics under logical lib URI");
    assert!(
        lib_push["diagnostics"]
            .as_array()
            .is_some_and(|items| items.iter().any(|d| d["code"] == json!("unused-export"))),
        "logical lib push should contain unused-export: {lib_push}"
    );
    assert!(
        !publishes
            .iter()
            .any(|p| p["uri"] == json!(physical_lib_uri.as_str())),
        "open document should not be pushed under physical URI"
    );

    let orphan_push = publishes
        .iter()
        .find(|p| p["uri"] == json!(logical_orphan_uri.as_str()))
        .expect("expected push diagnostics under logical orphan URI");
    assert!(
        orphan_push["diagnostics"]
            .as_array()
            .is_some_and(|items| items.iter().any(|d| d["code"] == json!("unused-file"))),
        "logical orphan push should contain unused-file: {orphan_push}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn symlinked_workspace_preserves_push_pull_hover_actions_and_lenses() {
    let mut fixture = setup_symlink_fixture(true).await;
    let backend = fixture.service.inner();

    open_ts_document(backend, &fixture.logical_lib_uri, LIB_SOURCE).await;
    open_ts_document(backend, &fixture.logical_orphan_uri, ORPHAN_SOURCE).await;

    wait_for_analysis_complete(&mut fixture.complete_rx).await;
    let initial_publishes = take_publishes(&fixture.publishes);
    assert_initial_pushes(
        &initial_publishes,
        &fixture.logical_lib_uri,
        &fixture.physical_lib_uri,
        &fixture.logical_orphan_uri,
    );

    let logical_hover = hover_at(backend, &fixture.logical_lib_uri, 1, 13)
        .await
        .expect("logical hover should find unusedExport");
    let physical_hover = hover_at(backend, &fixture.physical_lib_uri, 1, 13)
        .await
        .expect("physical hover should find unusedExport");
    assert_eq!(logical_hover, physical_hover);

    let logical_lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("logical code_lens ok")
        .expect("logical code_lens should return export usage lens");
    let physical_lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(fixture.physical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("physical code_lens ok")
        .expect("physical code_lens should return export usage lens");
    assert_eq!(logical_lenses.len(), physical_lenses.len());
    assert!(lens_has_usage_for_uri(
        &logical_lenses,
        &fixture.logical_lib_uri
    ));
    assert!(lens_has_usage_for_uri(
        &physical_lenses,
        &fixture.physical_lib_uri
    ));

    for request_uri in [&fixture.logical_lib_uri, &fixture.physical_lib_uri] {
        let actions = code_actions_on_line(backend, request_uri, 1)
            .await
            .expect("code_action should offer remove export");
        let targets = edit_target_uris(&actions);
        assert!(!targets.is_empty());
        assert!(targets.iter().all(|uri| uri == request_uri));
    }

    let orphan_actions = code_actions_on_line(backend, &fixture.logical_orphan_uri, 0)
        .await
        .expect("logical orphan code_action should offer delete file");
    assert_eq!(
        edit_target_uris(&orphan_actions),
        vec![fixture.logical_orphan_uri.clone()]
    );

    let logical_lib_pull = pull_diagnostics(backend, &fixture.logical_lib_uri).await;
    let physical_lib_pull = pull_diagnostics(backend, &fixture.physical_lib_uri).await;
    assert!(
        logical_lib_pull
            .iter()
            .any(|d| d.code == Some(NumberOrString::String("unused-export".to_string())))
    );
    assert_eq!(logical_lib_pull, physical_lib_pull);
}

#[tokio::test(flavor = "current_thread")]
async fn symlinked_workspace_clears_diagnostics_on_close_and_delete() {
    let mut fixture = setup_symlink_fixture(false).await;
    let backend = fixture.service.inner();

    open_ts_document(backend, &fixture.logical_orphan_uri, ORPHAN_SOURCE).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;
    let initial_publishes = take_publishes(&fixture.publishes);
    assert!(initial_publishes.iter().any(|p| {
        p["uri"] == json!(fixture.logical_orphan_uri.as_str())
            && p["diagnostics"]
                .as_array()
                .is_some_and(|items| items.iter().any(|d| d["code"] == json!("unused-file")))
    }));

    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_orphan_uri.clone()),
        })
        .await;
    assert!(
        !backend
            .documents
            .read()
            .await
            .contains_key(&fixture.physical_orphan_uri),
        "didClose with logical URI must remove the open document"
    );

    std::fs::remove_file(fixture.physical_root.join("src/orphan.ts")).expect("delete orphan.ts");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent {
                uri: fixture.logical_orphan_uri.clone(),
                typ: FileChangeType::DELETED,
            }],
        })
        .await;

    wait_for_analysis_complete(&mut fixture.complete_rx).await;
    let after_delete_publishes = take_publishes(&fixture.publishes);
    assert!(
        after_delete_publishes.iter().any(|p| {
            p["uri"] == json!(fixture.logical_orphan_uri.as_str())
                && p["diagnostics"]
                    .as_array()
                    .is_some_and(std::vec::Vec::is_empty)
        }),
        "deleting a closed file must clear diagnostics under its logical URI: {after_delete_publishes:?}"
    );
    assert!(
        !backend
            .client_spellings
            .read()
            .await
            .contains_key(&fixture.physical_orphan_uri),
        "clearing a closed file should drop its remembered client spelling"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn retargeted_workspace_symlink_refuses_code_actions_and_invalidates_stale_results() {
    let mut fixture = setup_symlink_fixture(true).await;
    let backend = fixture.service.inner();

    open_ts_document(backend, &fixture.logical_orphan_uri, ORPHAN_SOURCE).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    assert!(
        code_actions_on_line(backend, &fixture.logical_orphan_uri, 0)
            .await
            .is_some(),
        "DeleteFile action should be offered before retargeting"
    );

    // Retarget the symlink to a second workspace while the original physical
    // workspace still exists on disk.
    let other_workspace = fixture.base.join("other-workspace");
    write_sample_project(&other_workspace);
    std::fs::remove_file(&fixture.logical_root).expect("remove original symlink");
    std::os::unix::fs::symlink(&other_workspace, &fixture.logical_root)
        .expect("retarget workspace symlink");

    assert_eq!(
        code_actions_on_line(backend, &fixture.logical_orphan_uri, 0).await,
        None,
        "retargeted symlink must refuse DeleteFile and all edits"
    );
    assert!(
        backend.analysis.read().await.is_none(),
        "retargeted symlink must invalidate stale cached analysis"
    );
    assert_eq!(
        hover_at(backend, &fixture.logical_lib_uri, 1, 13).await,
        None
    );
    assert!(
        pull_diagnostics(backend, &fixture.logical_orphan_uri)
            .await
            .is_empty()
    );

    let err = backend
        .analysis_root()
        .await
        .expect_err("analysis_root must reject retargeted symlink");
    assert!(
        err.message.contains("restart the server"),
        "expected restart guidance, got: {}",
        err.message
    );
}

#[tokio::test(flavor = "current_thread")]
async fn pending_symlink_root_migrates_open_documents_and_spellings_when_resolved() {
    let temp = tempfile::tempdir().expect("tempdir");
    let base = canonicalize_for_lsp(temp.path());
    let real = base.join("real");
    std::fs::create_dir_all(&real).expect("real dir");
    let alias = base.join("alias");
    std::os::unix::fs::symlink(&real, &alias).expect("alias symlink");

    let logical_root = alias.join("project");
    let physical_root = real.join("project");
    let logical_root_uri = Uri::from_file_path(&logical_root).expect("logical root URI");
    let logical_lib_uri =
        Uri::from_file_path(logical_root.join("src/lib.ts")).expect("logical lib URI");
    let physical_lib_uri =
        Uri::from_file_path(physical_root.join("src/lib.ts")).expect("physical lib URI");

    let (mut service, publishes, mut complete_rx) = start_test_service();
    initialize_with_folder(&mut service, &logical_root_uri, "project", json!({})).await;
    let backend = service.inner();

    // Open the document before the workspace folder exists on disk.
    open_ts_document(backend, &logical_lib_uri, LIB_SOURCE).await;
    assert_eq!(*backend.root.read().await, None);

    // Create the folder and trigger analysis.
    write_sample_project(&physical_root);
    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(logical_lib_uri.clone()),
            text: None,
        })
        .await;
    wait_for_analysis_complete(&mut complete_rx).await;

    let emitted = take_publishes(&publishes);
    assert!(
        emitted.iter().any(|p| {
            p["uri"] == json!(logical_lib_uri.as_str())
                && p["diagnostics"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|d| d["code"] == json!("unused-export")))
        }),
        "migrated open document must receive push diagnostics under logical URI: {emitted:?}"
    );
    assert!(
        backend
            .documents
            .read()
            .await
            .contains_key(&physical_lib_uri),
        "open document should be migrated to the physical key"
    );

    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(logical_lib_uri),
        })
        .await;
    assert!(
        !backend
            .documents
            .read()
            .await
            .contains_key(&physical_lib_uri),
        "didClose with logical URI must remove the migrated open document"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_logical_and_physical_opens_keep_independent_buffers() {
    let mut fixture = setup_symlink_fixture(true).await;
    let backend = fixture.service.inner();

    // Open the logical URI matching disk, and wait for analysis.
    open_ts_document(backend, &fixture.logical_lib_uri, LIB_SOURCE).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    // Concurrently open the physical URI with divergent edited text.
    let edited_physical = format!("// local edit\n{LIB_SOURCE}");
    open_ts_document(backend, &fixture.physical_lib_uri, &edited_physical).await;

    assert!(
        hover_at(backend, &fixture.logical_lib_uri, 1, 13)
            .await
            .is_some(),
        "logical buffer still matches disk and should keep hover"
    );
    assert_eq!(
        hover_at(backend, &fixture.physical_lib_uri, 1, 13).await,
        None,
        "divergent physical buffer must not get stale hover"
    );

    let logical_actions = code_actions_on_line(backend, &fixture.logical_lib_uri, 1)
        .await
        .expect("logical buffer should still get remove-export action");
    assert!(
        edit_target_uris(&logical_actions)
            .iter()
            .all(|uri| uri == &fixture.logical_lib_uri)
    );

    // Closing the physical URI must leave the logical URI open and intact.
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(fixture.physical_lib_uri.clone()),
        })
        .await;
    assert!(
        backend
            .documents
            .read()
            .await
            .contains_key(&fixture.physical_lib_uri),
        "closing physical URI must keep the canonical key open while logical URI is open"
    );
    assert!(
        hover_at(backend, &fixture.logical_lib_uri, 1, 13)
            .await
            .is_some()
    );

    // Closing the logical URI removes the final open buffer.
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_lib_uri.clone()),
        })
        .await;
    assert!(
        !backend
            .documents
            .read()
            .await
            .contains_key(&fixture.physical_lib_uri),
        "closing the last open spelling must remove the canonical key"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn symlinked_workspace_maps_unopened_publishes_clears_and_code_lens_targets_to_logical_uris()
{
    let mut fixture = setup_symlink_fixture(false).await;
    let backend = fixture.service.inner();
    let logical_index_uri =
        Uri::from_file_path(fixture.logical_root.join("src/index.ts")).expect("logical index URI");
    let physical_index_uri = Uri::from_file_path(fixture.physical_root.join("src/index.ts"))
        .expect("physical index URI");

    // Open only lib.ts; keep orphan.ts and index.ts closed.
    open_ts_document(backend, &fixture.logical_lib_uri, LIB_SOURCE).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    let initial_publishes = take_publishes(&fixture.publishes);
    assert!(
        initial_publishes.iter().any(|p| {
            p["uri"] == json!(fixture.logical_orphan_uri.as_str())
                && p["diagnostics"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|d| d["code"] == json!("unused-file")))
        }),
        "unopened orphan.ts must be published under its logical URI: {initial_publishes:?}"
    );
    assert!(
        !initial_publishes
            .iter()
            .any(|p| p["uri"] == json!(fixture.physical_orphan_uri.as_str())),
        "unopened orphan.ts must not be published under its physical URI: {initial_publishes:?}"
    );

    // Code lens reference target for unopened src/index.ts must use its logical URI.
    let lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("code_lens ok")
        .expect("expected export usage lens");
    let ref_uris: Vec<&str> = lenses
        .iter()
        .filter_map(|lens| lens.command.as_ref())
        .filter_map(|cmd| cmd.arguments.as_ref())
        .filter_map(|args| args.get(2))
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(|loc| loc.get("uri").and_then(serde_json::Value::as_str))
        .collect();
    assert_eq!(ref_uris, vec![logical_index_uri.as_str()]);

    // Explicitly opening src/index.ts under its physical URI uses that open spelling.
    let index_source =
        std::fs::read_to_string(fixture.physical_root.join("src/index.ts")).expect("read index.ts");
    open_ts_document(backend, &physical_index_uri, &index_source).await;
    let lenses_with_physical_open = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("code_lens ok")
        .expect("expected export usage lens");
    let ref_uris_with_physical_open: Vec<&str> = lenses_with_physical_open
        .iter()
        .filter_map(|lens| lens.command.as_ref())
        .filter_map(|cmd| cmd.arguments.as_ref())
        .filter_map(|args| args.get(2))
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(|loc| loc.get("uri").and_then(serde_json::Value::as_str))
        .collect();
    assert_eq!(
        ref_uris_with_physical_open,
        vec![physical_index_uri.as_str()]
    );

    // Deleting unopened orphan.ts must clear diagnostics under its logical URI.
    std::fs::remove_file(fixture.physical_root.join("src/orphan.ts")).expect("delete orphan.ts");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent {
                uri: fixture.logical_orphan_uri.clone(),
                typ: FileChangeType::DELETED,
            }],
        })
        .await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    let after_delete = take_publishes(&fixture.publishes);
    assert!(
        after_delete.iter().any(|p| {
            p["uri"] == json!(fixture.logical_orphan_uri.as_str())
                && p["diagnostics"]
                    .as_array()
                    .is_some_and(std::vec::Vec::is_empty)
        }),
        "deleting unopened orphan.ts must clear diagnostics under logical URI: {after_delete:?}"
    );
    assert!(
        !after_delete
            .iter()
            .any(|p| p["uri"] == json!(fixture.physical_orphan_uri.as_str())),
        "deleting unopened orphan.ts must not emit physical URI clears: {after_delete:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dual_open_physical_and_logical_does_not_publish_physical_version_to_logical_uri() {
    // Use "actual" < "logical" so the physical URI sorts before the logical URI.
    let dir = tempfile::tempdir().expect("temp dir");
    let base = canonicalize_for_lsp(dir.path());
    let physical_root = base.join("actual");
    let logical_root = base.join("logical");
    write_sample_project(&physical_root);
    std::os::unix::fs::symlink(&physical_root, &logical_root).expect("create symlink");

    let logical_root_uri = Uri::from_file_path(&logical_root).expect("logical root URI");
    let physical_lib_uri =
        Uri::from_file_path(physical_root.join("src/lib.ts")).expect("physical lib URI");
    let logical_lib_uri =
        Uri::from_file_path(logical_root.join("src/lib.ts")).expect("logical lib URI");

    let (mut service, publishes, mut complete_rx) = start_test_service();
    initialize_with_folder(&mut service, &logical_root_uri, "logical", json!({})).await;
    let backend = service.inner();

    // Open physical at v2 matching disk, then open logical at v7 with edits.
    backend
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: physical_lib_uri.clone(),
                language_id: "typescript".to_string(),
                version: 2,
                text: LIB_SOURCE.to_string(),
            },
        })
        .await;
    wait_for_analysis_complete(&mut complete_rx).await;
    let _ = take_publishes(&publishes);

    backend
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem {
                uri: logical_lib_uri.clone(),
                language_id: "typescript".to_string(),
                version: 7,
                text: format!("// unsaved edit\n{LIB_SOURCE}"),
            },
        })
        .await;
    let _ = take_publishes(&publishes);

    // Saving physical must NOT push physical v2's version/diagnostics onto logical v7.
    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(physical_lib_uri),
            text: None,
        })
        .await;
    wait_for_analysis_complete(&mut complete_rx).await;

    let emitted = take_publishes(&publishes);
    assert!(
        !emitted.iter().any(|p| {
            p["uri"] == json!(logical_lib_uri.as_str())
                && (p["version"] == json!(2)
                    || p["diagnostics"]
                        .as_array()
                        .is_some_and(|items| !items.is_empty()))
        }),
        "must not push physical v2 diagnostics onto edited logical v7: {emitted:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn closed_buffer_code_lens_uses_logical_workspace_uri_even_when_diagnostics_retained() {
    let mut fixture = setup_symlink_fixture(false).await;
    let backend = fixture.service.inner();
    let logical_consumer_uri = Uri::from_file_path(fixture.logical_root.join("src/consumer.ts"))
        .expect("logical consumer URI");
    let physical_consumer_uri = Uri::from_file_path(fixture.physical_root.join("src/consumer.ts"))
        .expect("physical consumer URI");

    // consumer.ts imports usedExport from lib.ts AND has its own unused export
    // so diagnostics (and its diagnostic-clearing spelling) stay retained after close.
    let consumer_source = "import { usedExport } from './lib';\nexport const usedByIndex = usedExport;\nexport const extraUnused = 1;\n";
    std::fs::write(
        fixture.physical_root.join("src/consumer.ts"),
        consumer_source,
    )
    .expect("write consumer.ts");
    std::fs::write(
        fixture.physical_root.join("src/index.ts"),
        "import { usedByIndex } from './consumer';\nconsole.log(usedByIndex);\n",
    )
    .expect("write index.ts");

    open_ts_document(backend, &fixture.logical_lib_uri, LIB_SOURCE).await;
    open_ts_document(backend, &logical_consumer_uri, consumer_source).await;
    open_ts_document(backend, &physical_consumer_uri, consumer_source).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    // Close logical then physical while diagnostics on consumer.ts are retained.
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(logical_consumer_uri.clone()),
        })
        .await;
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(physical_consumer_uri.clone()),
        })
        .await;
    assert_eq!(
        backend
            .client_spellings
            .read()
            .await
            .get(&physical_consumer_uri),
        Some(&physical_consumer_uri),
        "retained diagnostic-clearing spelling should still be present for closed consumer.ts"
    );

    let lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(fixture.logical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("code_lens ok")
        .expect("expected export usage lens");
    let ref_uris: Vec<&str> = lenses
        .iter()
        .filter_map(|lens| lens.command.as_ref())
        .filter_map(|cmd| cmd.arguments.as_ref())
        .filter_map(|args| args.get(2))
        .filter_map(serde_json::Value::as_array)
        .flatten()
        .filter_map(|loc| loc.get("uri").and_then(serde_json::Value::as_str))
        .collect();
    assert_eq!(
        ref_uris,
        vec![logical_consumer_uri.as_str()],
        "closed buffer navigation must use logical workspace URI, not retained diagnostic-clear spelling"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn circular_dependency_related_information_maps_uris_on_push_and_pull() {
    let mut fixture = setup_symlink_fixture(true).await;
    let backend = fixture.service.inner();

    let cycle_a = "import { b } from './cycle_b';\nexport const a = b;\n";
    let cycle_b = "import { a } from './cycle_a';\nexport const b = a;\n";
    std::fs::write(fixture.physical_root.join("src/cycle_a.ts"), cycle_a).expect("write cycle_a");
    std::fs::write(fixture.physical_root.join("src/cycle_b.ts"), cycle_b).expect("write cycle_b");
    std::fs::write(
        fixture.physical_root.join("src/index.ts"),
        "import { a } from './cycle_a';\nconsole.log(a);\n",
    )
    .expect("write index.ts");

    let logical_a_uri =
        Uri::from_file_path(fixture.logical_root.join("src/cycle_a.ts")).expect("logical a URI");
    let logical_b_uri =
        Uri::from_file_path(fixture.logical_root.join("src/cycle_b.ts")).expect("logical b URI");

    // Open only cycle_a.ts; leave cycle_b.ts closed.
    open_ts_document(backend, &logical_a_uri, cycle_a).await;
    wait_for_analysis_complete(&mut fixture.complete_rx).await;

    let pushed = take_publishes(&fixture.publishes);
    let pushed_a = pushed
        .iter()
        .find(|p| p["uri"] == json!(logical_a_uri.as_str()))
        .expect("expected push diagnostics for cycle_a");
    let pushed_related_uris: Vec<&str> = pushed_a["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .filter(|d| d["code"] == json!("circular-dependency"))
        .filter_map(|d| d["relatedInformation"].as_array())
        .flatten()
        .filter_map(|info| info["location"]["uri"].as_str())
        .collect();
    assert_eq!(
        pushed_related_uris,
        vec![logical_b_uri.as_str()],
        "push relatedInformation must map to logical workspace URI: {pushed_a}"
    );

    let pulled_a = pull_diagnostics(backend, &logical_a_uri).await;
    let pulled_related_uris: Vec<&str> = pulled_a
        .iter()
        .filter(|d| d.code == Some(NumberOrString::String("circular-dependency".to_string())))
        .filter_map(|d| d.related_information.as_ref())
        .flatten()
        .map(|info| info.location.uri.as_str())
        .collect();
    assert_eq!(
        pulled_related_uris,
        vec![logical_b_uri.as_str()],
        "pull relatedInformation must map to logical workspace URI: {pulled_a:?}"
    );
}
