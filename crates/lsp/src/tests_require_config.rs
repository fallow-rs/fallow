//! `initializationOptions.requireConfigFile`: the server publishes nothing for
//! a workspace without a fallow config file, and starts to publish when one
//! appears.

use super::*;

use futures::StreamExt;
use serde_json::json;
use tower::{Service, ServiceExt};
use tower_lsp_server::jsonrpc::Request;

/// The first of the two signals that the test waits for.
#[derive(Debug, PartialEq, Eq)]
enum Signal {
    /// A `publishDiagnostics` for the watched URI with an `unused-export`.
    Finding,
    /// A `publishDiagnostics` for the watched URI with no `unused-export`.
    NoFinding,
    /// A log message that names `requireConfigFile`.
    SkipLog,
    /// The stream went quiet or ended.
    Quiet,
}

async fn next_signal(socket: &mut tower_lsp_server::ClientSocket, uri: &str) -> Signal {
    loop {
        let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(20), socket.next()).await
        else {
            return Signal::Quiet;
        };
        let params = message.params().cloned().unwrap_or_default();
        match message.method() {
            "window/logMessage"
                if params["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("requireConfigFile")) =>
            {
                return Signal::SkipLog;
            }
            "textDocument/publishDiagnostics" if params["uri"] == json!(uri) => {
                let reported = params["diagnostics"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["code"] == json!("unused-export"))
                });
                return if reported {
                    Signal::Finding
                } else {
                    Signal::NoFinding
                };
            }
            _ => {}
        }
    }
}

async fn next_analysis_complete_total(
    socket: &mut tower_lsp_server::ClientSocket,
) -> Option<usize> {
    loop {
        let Ok(Some(message)) = tokio::time::timeout(Duration::from_secs(20), socket.next()).await
        else {
            return None;
        };
        if message.method() == "fallow/analysisComplete" {
            let params: protocol::AnalysisCompleteParams =
                serde_json::from_value(message.params().cloned().unwrap_or_default())
                    .expect("analysisComplete params parse");
            return Some(params.total_findings);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn require_config_file_publishes_only_while_a_config_file_exists() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonicalize_for_lsp(dir.path());
    std::fs::create_dir_all(root.join("src/ui")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-require-config","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join("src/index.ts"),
        "import './ui/kit';\nexport const entry = 1;\nconsole.log(entry);\n",
    )
    .expect("write entry");
    let source = root.join("src/ui/kit.ts");
    std::fs::write(&source, "export const uiDead = 1;\n").expect("write source");
    let config = root.join(".fallowrc.json");

    let source_uri = Uri::from_file_path(&source).expect("source file URI");
    let config_uri = Uri::from_file_path(&config).expect("config file URI");
    let source_uri_text = source_uri.to_string();

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "rootUri": Uri::from_file_path(&root).expect("root URI").to_string(),
            "initializationOptions": { "requireConfigFile": true },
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
    let backend = service.inner();
    backend.initialized(InitializedParams {}).await;

    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(source_uri),
            text: None,
        })
        .await;
    assert_eq!(
        next_signal(&mut socket, &source_uri_text).await,
        Signal::SkipLog,
        "without a config file the server must log the skip and publish no finding",
    );

    std::fs::write(&config, "{}").expect("write config");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(config_uri.clone(), FileChangeType::CREATED)],
        })
        .await;
    assert_eq!(
        next_signal(&mut socket, &source_uri_text).await,
        Signal::Finding,
        "a created config file must start the analysis",
    );

    std::fs::remove_file(&config).expect("remove config");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(config_uri, FileChangeType::DELETED)],
        })
        .await;
    assert_eq!(
        next_signal(&mut socket, &source_uri_text).await,
        Signal::NoFinding,
        "a deleted config file must clear the published findings",
    );
    assert_eq!(
        next_analysis_complete_total(&mut socket).await,
        Some(0),
        "a client summary of the cleared run must drop to zero",
    );
    assert!(
        backend.analysis.read().await.is_none(),
        "hover and code lens must not read the results of the cleared run",
    );
}

#[test]
fn config_requirement_accepts_an_explicit_config_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let off = LspInitializationOptions::default();
    let required = LspInitializationOptions {
        require_config_file: true,
        ..LspInitializationOptions::default()
    };
    let explicit = LspInitializationOptions {
        config_path: Some("config/fallow.json".to_owned()),
        ..required.clone()
    };
    assert!(config_requirement_met(&off, dir.path()));
    assert!(!config_requirement_met(&required, dir.path()));
    assert!(config_requirement_met(&explicit, dir.path()));
    std::fs::write(dir.path().join("fallow.toml"), "").expect("write config");
    assert!(config_requirement_met(&required, dir.path()));
}
