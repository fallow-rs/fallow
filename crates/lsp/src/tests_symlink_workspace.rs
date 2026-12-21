//! Workspace identity when the client opens a workspace through a directory
//! symlink: push diagnostics, pull diagnostics, hover, code actions, code
//! lenses, `didClose`, and file deletion.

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
    physical_root: PathBuf,
    logical_lib_uri: Uri,
    physical_lib_uri: Uri,
    logical_orphan_uri: Uri,
    physical_orphan_uri: Uri,
    service: LspService<FallowLspServer>,
    publishes: Arc<StdMutex<Vec<serde_json::Value>>>,
    complete_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
}

async fn setup_symlink_fixture() -> SymlinkFixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = canonicalize_for_lsp(dir.path());
    let physical_root = base.join("real-workspace");
    let logical_root = base.join("link-workspace");
    std::fs::create_dir_all(physical_root.join("src")).expect("create src dir");
    std::os::unix::fs::symlink(&physical_root, &logical_root).expect("create workspace symlink");

    std::fs::write(
        physical_root.join("package.json"),
        r#"{"name":"lsp-symlink","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        physical_root.join("src/index.ts"),
        "import { usedExport } from './lib';\nconsole.log(usedExport);\n",
    )
    .expect("write index.ts");
    std::fs::write(physical_root.join("src/lib.ts"), LIB_SOURCE).expect("write lib.ts");
    std::fs::write(physical_root.join("src/orphan.ts"), ORPHAN_SOURCE).expect("write orphan.ts");

    let logical_root_uri = Uri::from_file_path(&logical_root).expect("logical root URI");
    let logical_lib_uri =
        Uri::from_file_path(logical_root.join("src/lib.ts")).expect("logical lib URI");
    let physical_lib_uri =
        Uri::from_file_path(physical_root.join("src/lib.ts")).expect("physical lib URI");
    let logical_orphan_uri =
        Uri::from_file_path(logical_root.join("src/orphan.ts")).expect("logical orphan URI");
    let physical_orphan_uri =
        Uri::from_file_path(physical_root.join("src/orphan.ts")).expect("physical orphan URI");

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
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

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": { "refreshSupport": true }
                }
            },
            "workspaceFolders": [{
                "uri": logical_root_uri.as_str(),
                "name": "link-workspace"
            }]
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

    SymlinkFixture {
        _dir: dir,
        physical_root,
        logical_lib_uri,
        physical_lib_uri,
        logical_orphan_uri,
        physical_orphan_uri,
        service,
        publishes,
        complete_rx,
    }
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

async fn assert_hover_and_lenses(
    backend: &FallowLspServer,
    logical_lib_uri: &Uri,
    physical_lib_uri: &Uri,
) {
    let hover_pos = Position::new(1, 13);
    let logical_hover = backend
        .hover(HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier::new(logical_lib_uri.clone()),
                position: hover_pos,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
        .await
        .expect("logical hover ok")
        .expect("logical hover should find unusedExport");
    let physical_hover = backend
        .hover(HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier::new(physical_lib_uri.clone()),
                position: hover_pos,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        })
        .await
        .expect("physical hover ok")
        .expect("physical hover should find unusedExport");
    assert_eq!(logical_hover, physical_hover);

    let logical_lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(logical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("logical code_lens ok")
        .expect("logical code_lens should return export usage lens");
    let physical_lenses = backend
        .code_lens(CodeLensParams {
            text_document: TextDocumentIdentifier::new(physical_lib_uri.clone()),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("physical code_lens ok")
        .expect("physical code_lens should return export usage lens");
    assert_eq!(logical_lenses.len(), physical_lenses.len());
    assert!(
        lens_has_usage_for_uri(&logical_lenses, logical_lib_uri),
        "logical code lens should carry logical request URI: {logical_lenses:?}"
    );
    assert!(
        lens_has_usage_for_uri(&physical_lenses, physical_lib_uri),
        "physical code lens should carry physical request URI: {physical_lenses:?}"
    );
}

async fn assert_code_actions(
    backend: &FallowLspServer,
    logical_lib_uri: &Uri,
    physical_lib_uri: &Uri,
    logical_orphan_uri: &Uri,
) {
    let unused_export_range = Range::new(Position::new(1, 0), Position::new(1, 20));
    for request_uri in [logical_lib_uri, physical_lib_uri] {
        let actions = backend
            .code_action(CodeActionParams {
                text_document: TextDocumentIdentifier::new(request_uri.clone()),
                range: unused_export_range,
                context: CodeActionContext::default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            })
            .await
            .expect("code_action ok")
            .expect("code_action should offer remove export");
        let targets = edit_target_uris(&actions);
        assert!(!targets.is_empty());
        assert!(
            targets.iter().all(|uri| uri == request_uri),
            "code action edits must target request URI {}: {targets:?}",
            request_uri.as_str()
        );
    }

    let orphan_actions = backend
        .code_action(CodeActionParams {
            text_document: TextDocumentIdentifier::new(logical_orphan_uri.clone()),
            range: Range::new(Position::new(0, 0), Position::new(0, 10)),
            context: CodeActionContext::default(),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        })
        .await
        .expect("logical orphan code_action ok")
        .expect("logical orphan code_action should offer delete file");
    assert_eq!(
        edit_target_uris(&orphan_actions),
        vec![logical_orphan_uri.clone()]
    );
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
async fn symlinked_workspace_preserves_push_pull_hover_actions_lenses_close_and_delete() {
    let mut fixture = setup_symlink_fixture().await;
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

    assert_hover_and_lenses(backend, &fixture.logical_lib_uri, &fixture.physical_lib_uri).await;
    assert_code_actions(
        backend,
        &fixture.logical_lib_uri,
        &fixture.physical_lib_uri,
        &fixture.logical_orphan_uri,
    )
    .await;

    let logical_lib_pull = pull_diagnostics(backend, &fixture.logical_lib_uri).await;
    let physical_lib_pull = pull_diagnostics(backend, &fixture.physical_lib_uri).await;
    assert!(
        logical_lib_pull
            .iter()
            .any(|d| d.code == Some(NumberOrString::String("unused-export".to_string()))),
        "logical pull should contain unused-export: {logical_lib_pull:?}"
    );
    assert_eq!(logical_lib_pull, physical_lib_pull);

    let logical_orphan_pull = pull_diagnostics(backend, &fixture.logical_orphan_uri).await;
    assert!(
        logical_orphan_pull
            .iter()
            .any(|d| d.code == Some(NumberOrString::String("unused-file".to_string()))),
        "logical orphan pull should contain unused-file: {logical_orphan_pull:?}"
    );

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

    let _ = take_publishes(&fixture.publishes);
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

    let after_delete_pull = pull_diagnostics(backend, &fixture.logical_orphan_uri).await;
    assert!(
        after_delete_pull.is_empty(),
        "post-delete pull should be empty: {after_delete_pull:?}"
    );
}
