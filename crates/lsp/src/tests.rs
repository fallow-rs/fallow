use super::*;

use fallow_api::editor_duplicates::{CloneGroup, CloneInstance, DuplicationStats};
use fallow_api::editor_results::{
    BoundaryViolation, BoundaryViolationFinding, SecuritySeverity, UnusedExport,
    UnusedExportFinding, UnusedFile, UnusedFileFinding,
};
use serde_json::json;
use tower::{Service, ServiceExt};
use tower_lsp_server::jsonrpc::Request;

#[expect(
    clippy::too_many_arguments,
    reason = "test helper keeps analyze_project_root fixtures focused on expected behavior"
)]
fn analyze_project_root_for_test(
    project_root: &Path,
    config_path: Option<&Path>,
    duplication_options: Option<&LspDuplicationOptions>,
    production_override: Option<bool>,
    inline_complexity_enabled: bool,
    merged_results: &mut AnalysisResults,
    merged_duplication: &mut DuplicationReport,
    merged_inline_complexity: &mut Vec<InlineComplexityFinding>,
    config_messages: &mut Vec<(MessageType, String)>,
) -> Vec<config_patterns::UnmatchedConfigPattern> {
    let mut unmatched_config_patterns = Vec::new();
    let mut merged_analysis = EditorAnalysisOutput::new(
        std::mem::take(merged_results),
        std::mem::take(merged_duplication),
    );
    let cancellation = Arc::new(AtomicBool::new(false));
    let type_aware_sessions = Arc::new(StdMutex::new(FxHashMap::default()));
    let type_aware_changes = fallow_api::TypeAwareFileChanges::default();
    let mut package_scopes = Vec::new();
    let run_options = LspInitializationOptions {
        config_path: config_path.map(|path| path.to_string_lossy().into_owned()),
        production: production_override,
        ..LspInitializationOptions::default()
    };
    analyze_project_root(&mut ProjectRootAnalysisInput {
        project_root,
        run_options: &run_options,
        duplication_options,
        inline_complexity_enabled,
        type_aware_sessions: &type_aware_sessions,
        type_aware_changes: &type_aware_changes,
        cancellation: &cancellation,
        run_cancellation: &cancellation,
        changed_files: None,
        global_changed_since_requested: false,
        sessions: &Arc::default(),
        parse_work: &mut analysis::RunParseWork::default(),
        merged_analysis: &mut merged_analysis,
        merged_inline_complexity,
        config_messages,
        package_scopes: &mut package_scopes,
        unmatched_config_patterns: &mut unmatched_config_patterns,
    })
    .expect("project analysis succeeds");
    *merged_results = merged_analysis.results;
    *merged_duplication = merged_analysis.duplication;
    unmatched_config_patterns
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_sets_cancellation_flag() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    assert!(
        !backend.cancellation.load(Ordering::SeqCst),
        "cancellation flag must start cleared",
    );
    backend.shutdown().await.expect("shutdown returns Ok");
    assert!(
        backend.cancellation.load(Ordering::SeqCst),
        "shutdown must flip the cancellation flag so subsequent did_save short-circuits",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_analysis_short_circuits_after_shutdown() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(std::env::temp_dir());
    backend.shutdown().await.expect("shutdown returns Ok");
    backend.run_analysis().await;
    assert!(
        backend.analysis.read().await.is_none(),
        "analysis snapshot must stay None when run_analysis short-circuits on cancellation",
    );
}

fn write_analysis_failure_fixture(root: &Path, route_file_ignore_pattern: &str) -> PathBuf {
    let orphan = root.join("src/orphan.ts");
    std::fs::create_dir_all(orphan.parent().expect("orphan has parent")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "lsp-analysis-failure",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "@tanstack/react-router": "1.0.0",
    "@tanstack/router-plugin": "1.0.0"
  }
}"#,
    )
    .expect("write package");
    std::fs::write(root.join("src/index.ts"), "export const ready = 1;\n")
        .expect("write entry point");
    std::fs::write(&orphan, "export const orphan = 2;\n").expect("write orphan");
    std::fs::write(
        root.join("vite.config.ts"),
        format!(
            r#"import {{ tanstackRouter }} from "@tanstack/router-plugin/vite";
export default {{
  plugins: [tanstackRouter({{ routeFileIgnorePattern: "{route_file_ignore_pattern}" }})],
}};
"#
        ),
    )
    .expect("write Vite config");
    orphan
}

#[test]
fn blocking_analysis_surfaces_project_analysis_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    write_analysis_failure_fixture(&root, "^(?!layout\\.tsx$).+$");

    let result = run_blocking_analysis(&BlockingAnalysisInput {
        project_roots: vec![root.clone()],
        run_options: LspInitializationOptions::default(),
        duplication_options: None,
        inline_complexity_enabled: false,
        type_aware_sessions: Arc::new(StdMutex::new(FxHashMap::default())),
        type_aware_changes: fallow_api::TypeAwareFileChanges::default(),
        root: root.clone(),
        toplevel: Some(root.clone()),
        changed_since: None,
        cancellation: Arc::new(AtomicBool::new(false)),
        run_cancellation: Arc::new(AtomicBool::new(false)),
        sessions: Arc::default(),
    });

    let Err(error) = result else {
        panic!("invalid project analysis must not return a successful output");
    };
    let rendered = error.to_string();
    assert!(rendered.contains(&root.display().to_string()));
    assert!(rendered.contains("invalid plugin regex configuration"));
    assert!(rendered.contains("plugin 'tanstack-router'"));
    assert!(rendered.contains("exclude_segment_regexes"));
}

#[tokio::test(flavor = "current_thread")]
async fn failed_analysis_refresh_preserves_last_valid_snapshot_and_diagnostics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonicalize_for_lsp(dir.path());
    let orphan = write_analysis_failure_fixture(&root, "^__");
    let orphan_uri = Uri::from_file_path(&orphan).expect("orphan file URI");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root.clone());

    backend.run_analysis().await;

    assert!(
        backend
            .analysis
            .read()
            .await
            .as_ref()
            .is_some_and(|snapshot| snapshot
                .results
                .unused_files
                .iter()
                .any(|finding| finding.file.path == orphan)),
        "valid analysis must establish an unused-file snapshot"
    );
    assert!(
        backend
            .cached_diagnostics
            .read()
            .await
            .contains_key(&orphan_uri),
        "valid analysis must cache the orphan diagnostic"
    );
    assert!(
        backend
            .previous_diagnostic_uris
            .read()
            .await
            .contains(&orphan_uri),
        "valid analysis must record the published diagnostic URI"
    );

    write_analysis_failure_fixture(&root, "^(?!layout\\.tsx$).+$");
    // A real refresh always follows a workspace event that bumps the epoch;
    // without the bump the coalescing skip would make this re-run a no-op.
    backend.analysis_epoch.fetch_add(1, Ordering::SeqCst);
    backend.run_analysis().await;

    assert!(
        backend
            .analysis
            .read()
            .await
            .as_ref()
            .is_some_and(|snapshot| snapshot
                .results
                .unused_files
                .iter()
                .any(|finding| finding.file.path == orphan)),
        "failed refresh must preserve the last valid analysis snapshot"
    );
    assert!(
        backend
            .cached_diagnostics
            .read()
            .await
            .contains_key(&orphan_uri),
        "failed refresh must not clear the last valid diagnostics"
    );
    assert!(
        backend
            .previous_diagnostic_uris
            .read()
            .await
            .contains(&orphan_uri),
        "failed refresh must not clear the last published diagnostic URI"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_config_failure_preserves_last_valid_snapshot_and_diagnostics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonicalize_for_lsp(dir.path());
    let orphan = write_analysis_failure_fixture(&root, "^__");
    let orphan_uri = Uri::from_file_path(&orphan).expect("orphan file URI");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root.clone());
    backend.run_analysis().await;

    let invalid_config = root.join("invalid.fallow.jsonc");
    std::fs::write(&invalid_config, "{ invalid json").expect("write invalid config");
    backend.run_options.write().await.config_path = Some(path_text(&invalid_config));
    // A real config change bumps the epoch; without the bump the coalescing
    // skip would make this re-run a no-op.
    backend.analysis_epoch.fetch_add(1, Ordering::SeqCst);
    backend.run_analysis().await;

    assert!(
        backend
            .analysis
            .read()
            .await
            .as_ref()
            .is_some_and(|snapshot| snapshot
                .results
                .unused_files
                .iter()
                .any(|finding| finding.file.path == orphan)),
        "explicit config failure must preserve the last valid analysis snapshot"
    );
    assert!(
        backend
            .cached_diagnostics
            .read()
            .await
            .contains_key(&orphan_uri),
        "explicit config failure must preserve the last valid diagnostics"
    );
    assert!(
        backend
            .previous_diagnostic_uris
            .read()
            .await
            .contains(&orphan_uri),
        "explicit config failure must preserve the last published diagnostic URI"
    );
}

fn write_startup_analysis_fixture(root: &Path) -> PathBuf {
    let source = root.join("src/index.ts");
    std::fs::create_dir_all(source.parent().expect("source has parent")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-startup","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(&source, "export const ready = 1;\n").expect("write source");
    source
}

#[tokio::test(flavor = "current_thread")]
async fn initialized_does_not_run_startup_analysis_before_file_open() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    write_startup_analysis_fixture(&root);

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root);

    backend.initialized(InitializedParams {}).await;

    assert!(
        backend.analysis.read().await.is_none(),
        "initialized must not publish provisional startup results before any file is open",
    );
    assert!(
        !backend.startup_analysis_started.load(Ordering::SeqCst),
        "the first-open analysis gate must remain armed after initialized",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn first_did_open_runs_startup_analysis_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    let source = write_startup_analysis_fixture(&root);
    let uri = Uri::from_file_path(&source).expect("source file URI");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root);

    backend
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                uri.clone(),
                "typescript".to_string(),
                1,
                "export const ready = 1;\n".to_string(),
            ),
        })
        .await;

    assert!(
        backend.startup_analysis_started.load(Ordering::SeqCst),
        "the first file open must consume the startup analysis gate",
    );

    for _ in 0..50 {
        if backend.analysis.read().await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(
        backend.analysis.read().await.is_some(),
        "the first opened file must trigger the initial LSP analysis",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn did_save_returns_while_analysis_waits_behind_guard() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    let source = write_startup_analysis_fixture(&root);
    let uri = Uri::from_file_path(&source).expect("source file URI");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root);

    let guard = backend.analysis_guard.lock().await;
    let save_backend = backend.clone();
    let save_task = tokio::spawn(async move {
        save_backend
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier::new(uri),
                text: None,
            })
            .await;
    });

    tokio::time::timeout(Duration::from_secs(1), save_task)
        .await
        .expect(
            "didSave must return while the guard is held; awaiting the analysis \
             inline parks a dispatch slot for the whole run",
        )
        .expect("didSave handler completes");
    assert!(
        backend.analysis.read().await.is_none(),
        "analysis cannot publish while the guard is held",
    );
    assert_eq!(backend.analysis_epoch.load(Ordering::SeqCst), 1);

    drop(guard);
    for _ in 0..100 {
        if backend.analysis.read().await.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        backend.analysis.read().await.is_some(),
        "the spawned didSave analysis must run once the in-flight analysis releases the guard",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn analysis_burst_coalesces_into_single_run() {
    use futures::StreamExt;

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    let source = write_startup_analysis_fixture(&root);
    let uri = Uri::from_file_path(&source).expect("source file URI");

    let (service, mut socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root);

    for _ in 0..3 {
        backend
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier::new(uri.clone()),
                text: None,
            })
            .await;
    }

    // Drain server-to-client traffic (the socket channel is bounded, so the
    // analysis blocks on logging otherwise) while counting run announcements,
    // until the burst epoch completed and the stream has gone quiet.
    let mut runs = 0;
    loop {
        match tokio::time::timeout(Duration::from_millis(200), socket.next()).await {
            Ok(Some(message)) => {
                if message.method() == "window/logMessage"
                    && message.params().is_some_and(|params| {
                        params["message"] == json!("Running fallow analysis...")
                    })
                {
                    runs += 1;
                }
            }
            Ok(None) => break,
            Err(_) => {
                if backend.last_completed_epoch.load(Ordering::SeqCst) == 3 {
                    break;
                }
            }
        }
    }

    assert_eq!(
        runs, 1,
        "a burst of saves queued on the guard must coalesce into one analysis run",
    );
    assert_eq!(backend.analysis_epoch.load(Ordering::SeqCst), 3);
}

#[test]
fn type_aware_file_classification_covers_source_and_resolution_inputs() {
    for path in [
        "tsconfig.json",
        "tsconfig.app.json",
        "jsconfig.json",
        "package.json",
        "pnpm-lock.yaml",
        "fallow.toml",
        ".fallowrc.json",
        ".fallowrc.jsonc",
        ".fallow.toml",
        "src/framework.d.ts",
    ] {
        assert!(
            type_aware_resolution_file(Path::new(path)),
            "{path} must force a full semantic invalidation"
        );
    }
    for name in fallow_config::CONFIG_FILE_NAMES {
        assert!(
            type_aware_resolution_file(Path::new(name)),
            "{name} is a config file the loader reads, so it must invalidate the semantic session"
        );
    }
    for name in fallow_config::UNRECOGNIZED_CONFIG_FILE_NAMES {
        assert!(
            type_aware_resolution_file(Path::new(name)),
            "{name} is a near-miss config name, and configPath can name the JSON ones, so it must invalidate the semantic session"
        );
    }
    for path in ["src/index.ts", "src/view.tsx", "src/runtime.js"] {
        assert!(type_aware_source_file(Path::new(path)));
        assert!(!type_aware_resolution_file(Path::new(path)));
    }
    assert!(!type_aware_source_file(Path::new("README.md")));
}

#[test]
fn type_aware_change_queue_deduplicates_and_fails_closed_at_capacity() {
    let mut changes = fallow_api::TypeAwareFileChanges::default();
    record_type_aware_file_change(
        &mut changes,
        PathBuf::from("src/index.ts"),
        FileChangeType::CHANGED,
    );
    record_type_aware_file_change(
        &mut changes,
        PathBuf::from("src/index.ts"),
        FileChangeType::CHANGED,
    );
    assert_eq!(changes.changed, [PathBuf::from("src/index.ts")]);

    changes.changed = (0..MAX_PENDING_TYPE_AWARE_CHANGES)
        .map(|index| PathBuf::from(format!("src/file-{index}.ts")))
        .collect();
    record_type_aware_file_change(
        &mut changes,
        PathBuf::from("src/overflow.ts"),
        FileChangeType::CHANGED,
    );
    assert!(changes.invalidate_all);
    assert!(changes.changed.is_empty());
}

#[test]
fn failed_analysis_restores_semantic_changes_as_full_invalidation() {
    let pending = StdMutex::new(fallow_api::TypeAwareFileChanges {
        created: vec![PathBuf::from("src/newer.ts")],
        ..fallow_api::TypeAwareFileChanges::default()
    });
    let attempted = fallow_api::TypeAwareFileChanges {
        changed: vec![PathBuf::from("src/changed.ts")],
        ..fallow_api::TypeAwareFileChanges::default()
    };

    restore_failed_type_aware_changes(&pending, &attempted);

    let pending = pending.lock().expect("pending changes");
    assert!(pending.invalidate_all);
    assert!(pending.changed.is_empty());
    assert!(pending.created.is_empty());
    assert!(pending.deleted.is_empty());
    drop(pending);
}

#[test]
fn cancelled_analysis_requeues_unused_semantic_changes_incrementally() {
    let pending = StdMutex::new(fallow_api::TypeAwareFileChanges {
        changed: vec![PathBuf::from("src/shared.ts")],
        created: vec![PathBuf::from("src/newer.ts")],
        ..fallow_api::TypeAwareFileChanges::default()
    });
    let attempted = fallow_api::TypeAwareFileChanges {
        changed: vec![
            PathBuf::from("src/shared.ts"),
            PathBuf::from("src/changed.ts"),
        ],
        deleted: vec![PathBuf::from("src/removed.ts")],
        ..fallow_api::TypeAwareFileChanges::default()
    };

    requeue_unused_type_aware_changes(&pending, &attempted);

    let pending = pending.lock().expect("pending changes");
    assert!(!pending.invalidate_all);
    assert_eq!(
        pending.changed,
        [
            PathBuf::from("src/shared.ts"),
            PathBuf::from("src/changed.ts")
        ],
    );
    assert_eq!(pending.created, [PathBuf::from("src/newer.ts")]);
    assert_eq!(pending.deleted, [PathBuf::from("src/removed.ts")]);
    drop(pending);
}

#[test]
fn cancelled_analysis_requeue_fails_closed_past_capacity() {
    let pending = StdMutex::new(fallow_api::TypeAwareFileChanges {
        changed: (0..MAX_PENDING_TYPE_AWARE_CHANGES)
            .map(|index| PathBuf::from(format!("src/file-{index}.ts")))
            .collect(),
        ..fallow_api::TypeAwareFileChanges::default()
    });
    let attempted = fallow_api::TypeAwareFileChanges {
        changed: vec![PathBuf::from("src/overflow.ts")],
        ..fallow_api::TypeAwareFileChanges::default()
    };

    requeue_unused_type_aware_changes(&pending, &attempted);

    let pending = pending.lock().expect("pending changes");
    assert!(pending.invalidate_all);
    assert!(pending.changed.is_empty());
    drop(pending);
}

#[test]
fn only_a_cancel_before_any_root_finished_leaves_semantic_changes_unused() {
    let root = Path::new("/project");
    assert!(analysis::ProjectAnalysisError::cancelled(root).type_aware_changes_unused());
    assert!(
        !analysis::ProjectAnalysisError::cancelled(root)
            .after_earlier_roots()
            .type_aware_changes_unused(),
        "an earlier root may have run its type-aware pass with the changes",
    );
}

#[test]
fn diagnostic_issue_types_keep_user_order_and_labels() {
    let issue_types = diagnostic_issue_types();
    let codes: Vec<&str> = issue_types
        .iter()
        .map(|issue| issue.code.as_str())
        .collect();

    // Editors save code filters by these codes. A change to this list is a
    // change to the editor contract, so update it on purpose only.
    assert_eq!(
        codes,
        [
            "code-duplication",
            "unused-file",
            "unused-export",
            "unused-type",
            "private-type-leak",
            "unused-dependency",
            "unused-dev-dependency",
            "unused-optional-dependency",
            "unused-enum-member",
            "unused-class-member",
            "unused-protected-class-member",
            "namespace-escape",
            "test-only-export",
            "unused-namespace-member",
            "unused-store-member",
            "unresolved-import",
            "unlisted-dependency",
            "unlisted-binary",
            "duplicate-export",
            "duplicate-export-alias",
            "type-only-dependency",
            "test-only-dependency",
            "dev-dependency-in-production",
            "circular-dependency",
            "re-export-cycle",
            "package-cycle",
            "boundary-violation",
            "policy-violation",
            "invalid-client-export",
            "mixed-client-server-barrel",
            "misplaced-directive",
            "unprovided-inject",
            "unrendered-component",
            "unused-component-prop",
            "absent-component-prop",
            "constant-parameter",
            "unused-component-emit",
            "unused-component-input",
            "unused-component-output",
            "unused-svelte-event",
            "unused-server-action",
            "unused-load-data-key",
            "unused-effect-layer",
            "unused-tagged-error",
            "unproduced-catch-tag",
            "route-collision",
            "dynamic-segment-name-conflict",
            "stale-suppression",
            "unused-catalog-entry",
            "empty-catalog-group",
            "unresolved-catalog-reference",
            "unused-dependency-override",
            "misconfigured-dependency-override",
            "security-sink",
            "security-client-server-leak",
            "prop-drilling",
            "thin-wrapper",
            "duplicate-prop-shape",
        ]
    );
    assert_eq!(
        issue_types
            .iter()
            .find(|issue| issue.code == "test-only-dependency")
            .map(|issue| issue.label.as_str()),
        Some("Test-Only Dependencies")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn text_document_diagnostic_request_is_served() {
    let (mut service, _) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({"capabilities": {}}))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(initialize)
        .await
        .expect("initialize request should be handled")
        .expect("initialize request should return a response");
    assert!(response.is_ok());
    let result = response.result().expect("initialize response should be ok");
    assert_eq!(result["capabilities"].get("diagnosticProvider"), None);

    let diagnostics = Request::build("textDocument/diagnostic")
        .params(json!({
            "textDocument": {
                "uri": "file:///workspace/src/example.ts"
            },
            "identifier": "fallow"
        }))
        .id(2)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(diagnostics)
        .await
        .expect("diagnostic request should be handled")
        .expect("diagnostic request should return a response");

    assert!(
        response.is_ok(),
        "textDocument/diagnostic must not return method_not_found"
    );
    let result = response.result().expect("diagnostic response should be ok");
    assert_eq!(result["kind"], json!("full"));
    assert_eq!(result["items"], json!([]));
}

#[tokio::test(flavor = "current_thread")]
async fn initialize_advertises_pull_diagnostics_for_refreshable_clients() {
    let (mut service, _) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
                }
            }
        }))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(initialize)
        .await
        .expect("initialize request should be handled")
        .expect("initialize request should return a response");

    let result = response.result().expect("initialize response should be ok");
    assert_eq!(
        result["capabilities"]["diagnosticProvider"]["identifier"],
        json!("fallow")
    );
}

#[cfg(windows)]
#[expect(
    clippy::too_many_lines,
    reason = "one protocol regression covers both supported LSP initialization shapes"
)]
#[tokio::test(flavor = "current_thread")]
async fn windows_initialization_publishes_uri_safe_diagnostics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().to_path_buf();
    let source_dir = root.join("src");
    let unused_file = source_dir.join("unused.ts");
    std::fs::create_dir_all(&source_dir).expect("create source dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"windows-lsp-uri","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(source_dir.join("index.ts"), "export const ready = 1;\n")
        .expect("write entry point");
    std::fs::write(&unused_file, "export const unused = 2;\n").expect("write unused file");

    let workspace_uri = Uri::from_file_path(&root).expect("workspace file URI");
    let (mut service, _) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "workspaceFolders": [{
                "uri": workspace_uri,
                "name": "windows-lsp-uri"
            }]
        }))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(initialize)
        .await
        .expect("initialize request should be handled")
        .expect("initialize request should return a response");
    assert!(
        response.is_ok(),
        "workspace-folder initialization must succeed"
    );

    let backend = service.inner();
    let stored_root = backend
        .root
        .read()
        .await
        .clone()
        .expect("workspace root should be stored");
    assert!(
        !stored_root.to_string_lossy().starts_with(r"\\?\"),
        "workspace root must not use a Windows verbatim path: {}",
        stored_root.display()
    );

    backend.run_analysis().await;
    let cached = backend.cached_diagnostics.read().await;
    let unused_uri = cached
        .iter()
        .find_map(|(uri, diagnostics)| {
            diagnostics
                .iter()
                .any(|diagnostic| {
                    matches!(
                        diagnostic.code.as_ref(),
                        Some(NumberOrString::String(code)) if code == "unused-file"
                    )
                })
                .then_some(uri.clone())
        })
        .expect("analysis should cache an unused-file diagnostic");
    drop(cached);

    let uri_text = unused_uri.to_string();
    let lowercase_uri = uri_text.to_ascii_lowercase();
    assert!(
        uri_text.starts_with("file:///"),
        "unexpected file URI: {uri_text}"
    );
    assert!(
        !uri_text.contains("file:////"),
        "unexpected file URI: {uri_text}"
    );
    assert!(
        !uri_text.contains(r"\\?\"),
        "unexpected file URI: {uri_text}"
    );
    assert!(
        !lowercase_uri.contains("%5c%5c%3f"),
        "unexpected encoded verbatim marker in file URI: {uri_text}"
    );
    assert_eq!(
        unused_uri
            .to_file_path()
            .expect("diagnostic URI should convert to a file path")
            .into_owned(),
        canonicalize_for_lsp(&unused_file),
        "diagnostic URI should round-trip to the unused file"
    );

    let legacy_uri = Uri::from_file_path(&root).expect("legacy root file URI");
    let (mut legacy_service, _) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "rootUri": legacy_uri
        }))
        .id(1)
        .finish();
    let response = legacy_service
        .ready()
        .await
        .expect("legacy service should be ready")
        .call(initialize)
        .await
        .expect("legacy initialize request should be handled")
        .expect("legacy initialize request should return a response");
    assert!(
        response.is_ok(),
        "legacy rootUri initialization must succeed"
    );
    let legacy_root = legacy_service
        .inner()
        .root
        .read()
        .await
        .clone()
        .expect("legacy root should be stored");
    assert!(
        !legacy_root.to_string_lossy().starts_with(r"\\?\"),
        "legacy root must not use a Windows verbatim path: {}",
        legacy_root.display()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fallow_issue_types_request_is_served() {
    let (mut service, _) = LspService::build(FallowLspServer::new)
        .custom_method("fallow/issueTypes", FallowLspServer::issue_types)
        .finish();

    let initialize = Request::build("initialize")
        .params(json!({"capabilities": {}}))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(initialize)
        .await
        .expect("initialize request should be handled")
        .expect("initialize request should return a response");
    assert!(response.is_ok());

    let issue_types = Request::build("fallow/issueTypes").id(2).finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(issue_types)
        .await
        .expect("custom request should be handled")
        .expect("custom request should return a response");

    assert!(
        response.is_ok(),
        "fallow/issueTypes must not return method_not_found"
    );
    let result = response
        .result()
        .expect("issue type response should be ok")
        .as_array()
        .expect("issue type response should be an array");
    assert_eq!(
        result.first().and_then(|v| v["code"].as_str()),
        Some("code-duplication")
    );
    assert!(
        result
            .iter()
            .any(|v| v["code"] == json!("test-only-dependency")
                && v["label"] == json!("Test-Only Dependencies")),
        "response should include every diagnostic code emitted by fallow-lsp"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fallow_refresh_diagnostics_request_is_served() {
    let (mut service, _) = LspService::build(FallowLspServer::new)
        .custom_method(
            "fallow/refreshDiagnostics",
            FallowLspServer::refresh_diagnostics,
        )
        .finish();

    let initialize = Request::build("initialize")
        .params(json!({"capabilities": {}}))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(initialize)
        .await
        .expect("initialize request should be handled")
        .expect("initialize request should return a response");
    assert!(response.is_ok());

    let refresh = Request::build("fallow/refreshDiagnostics").id(2).finish();
    let response = service
        .ready()
        .await
        .expect("service should be ready")
        .call(refresh)
        .await
        .expect("custom request should be handled")
        .expect("custom request should return a response");

    assert!(
        response.is_ok(),
        "fallow/refreshDiagnostics must not return method_not_found"
    );
}

/// The text of a path, as a client sends it in `configPath`.
fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn parse_initialization_options_reads_full_payload() {
    let opts = json!({
        "configPath": "config/fallow.json",
        "issueTypes": {
            "unused-exports": false
        },
        "mutedCategories": ["code-duplication", "unused-file"],
        "changedSince": "origin/main",
        "production": true,
        "duplication": {
            "mode": "semantic",
            "near": true,
            "minTokens": 64
        },
        "health": {
            "inlineComplexity": true
        },
        "typeAware": {
            "enabled": true,
            "projects": ["tsconfig.app.json", "tsconfig.test.json"],
            "require": "complete"
        },
        "prewarm": true,
        "futureClientOnly": true
    });

    let parsed = parse_initialization_options(Some(&opts));

    assert!(parsed.prewarm);
    assert!(!parse_initialization_options(Some(&json!({}))).prewarm);
    assert_eq!(parsed.config_path.as_deref(), Some("config/fallow.json"));
    assert_eq!(
        parsed
            .issue_types
            .as_ref()
            .and_then(|issue_types| issue_types.get("unused-exports")),
        Some(&false)
    );
    assert_eq!(
        parsed.muted_categories.as_deref(),
        Some(["code-duplication".to_string(), "unused-file".to_string()].as_slice())
    );
    assert_eq!(parsed.changed_since.as_deref(), Some("origin/main"));
    assert_eq!(parsed.production, Some(true));
    assert_eq!(
        parsed
            .duplication
            .as_ref()
            .and_then(|duplication| duplication.min_tokens),
        Some(64)
    );
    assert!(
        parsed
            .health
            .as_ref()
            .and_then(|health| health.inline_complexity)
            .unwrap_or(false)
    );
    assert_eq!(
        parsed.type_aware,
        Some(LspTypeAwareOptions {
            enabled: true,
            projects: vec![
                "tsconfig.app.json".to_string(),
                "tsconfig.test.json".to_string(),
            ],
            require: Some(fallow_config::TypeAwareRequire::Complete),
        })
    );
}

#[test]
fn parse_initialization_options_is_permissive_for_missing_or_malformed_payload() {
    assert_eq!(
        parse_initialization_options(None),
        LspInitializationOptions::default()
    );
    assert_eq!(
        parse_initialization_options(Some(&json!("not an object"))),
        LspInitializationOptions::default()
    );
    let malformed = parse_initialization_options(Some(&json!({
        "production": "on",
        "mutedCategories": "code-duplication",
        "health": {
            "inlineComplexity": "yes"
        }
    })));
    assert_eq!(malformed.production, None);
    assert_eq!(malformed.muted_categories, None);

    let parsed = parse_initialization_options(Some(&json!({
        "mutedCategories": [
            "code-duplication",
            7,
            null,
            "unused-export"
        ]
    })));
    assert_eq!(
        parsed.muted_categories.as_deref(),
        Some(["code-duplication".to_string(), "unused-export".to_string()].as_slice()),
        "malformed array entries must not discard valid category codes",
    );
}

#[test]
fn disabled_diagnostic_codes_union_issue_types_and_exact_muted_categories() {
    let options = LspInitializationOptions {
        issue_types: Some(std::collections::BTreeMap::from([
            ("unused-exports".to_string(), false),
            ("unused-files".to_string(), true),
        ])),
        muted_categories: Some(vec![
            "code-duplication".to_string(),
            "Code-Duplication".to_string(),
            "future-diagnostic".to_string(),
        ]),
        ..LspInitializationOptions::default()
    };

    let disabled = disabled_diagnostic_codes(&options);

    assert_eq!(
        disabled,
        FxHashSet::from_iter(["code-duplication".to_string(), "unused-export".to_string()]),
        "muted diagnostic codes and disabled issue-type keys form a validated union",
    );
}

#[test]
fn initialization_duplication_options_reads_vscode_payload() {
    let opts = json!({
        "duplication": {
            "mode": "semantic",
            "near": true,
            "threshold": 7.5,
            "minTokens": 64,
            "minLines": 8,
            "minOccurrences": 3,
            "skipLocal": true,
            "crossLanguage": true,
            "ignoreImports": true,
            "ignoreSymlinks": true
        }
    });

    let parsed = parse_initialization_options(Some(&opts))
        .duplication
        .expect("duplication options should parse");

    assert_eq!(parsed.mode, Some(DetectionMode::Semantic));
    assert_eq!(parsed.near, Some(true));
    assert_eq!(parsed.threshold, Some(7.5));
    assert_eq!(parsed.min_tokens, Some(64));
    assert_eq!(parsed.min_lines, Some(8));
    assert_eq!(parsed.min_occurrences, Some(3));
    assert_eq!(parsed.skip_local, Some(true));
    assert_eq!(parsed.cross_language, Some(true));
    assert_eq!(parsed.ignore_imports, Some(true));
    assert_eq!(parsed.ignore_symlinks, Some(true));
}

#[test]
fn lsp_duplication_options_override_project_config() {
    let project = DuplicatesConfig {
        mode: DetectionMode::Weak,
        near: true,
        min_tokens: 50,
        min_lines: 5,
        min_occurrences: 4,
        threshold: 2.0,
        skip_local: true,
        cross_language: false,
        ignore_imports: false,
        ignore_symlinks: false,
        ignore: vec!["generated/**".to_string()],
        ignored_clones: vec!["dup:12345678:2".to_string()],
        ..DuplicatesConfig::default()
    };
    let options = LspDuplicationOptions {
        mode: Some(DetectionMode::Semantic),
        near: Some(false),
        threshold: Some(10.0),
        min_tokens: Some(80),
        min_lines: Some(9),
        min_occurrences: Some(3),
        skip_local: Some(false),
        cross_language: Some(true),
        ignore_imports: Some(true),
        ignore_symlinks: Some(true),
    };

    let merged = project.merged(&options.inputs());

    assert_eq!(merged.mode, DetectionMode::Semantic);
    assert!(!merged.near);
    assert!((merged.threshold - 10.0).abs() < f64::EPSILON);
    assert_eq!(merged.min_tokens, 80);
    assert_eq!(merged.min_lines, 9);
    assert_eq!(merged.min_occurrences, 3);
    assert!(!merged.skip_local);
    assert!(merged.cross_language);
    assert!(merged.ignore_imports);
    assert!(merged.ignore_symlinks);
    assert_eq!(merged.ignore, vec!["generated/**".to_string()]);
    assert_eq!(merged.ignored_clones, vec!["dup:12345678:2".to_string()]);
}

#[test]
fn initialization_production_override_reads_boolean() {
    assert_eq!(
        parse_initialization_options(Some(&serde_json::json!({ "production": true }))).production,
        Some(true)
    );
    assert_eq!(
        parse_initialization_options(Some(&serde_json::json!({ "production": false }))).production,
        Some(false)
    );
}

#[test]
fn initialization_production_override_defers_when_absent_or_non_boolean() {
    assert_eq!(
        parse_initialization_options(Some(&serde_json::json!({}))).production,
        None
    );
    assert_eq!(
        parse_initialization_options(Some(&serde_json::json!({ "production": "on" }))).production,
        None
    );
}

#[test]
fn analyze_project_root_production_override_excludes_test_files() {
    // The project config does NOT set production. Production mode excludes
    // test files from discovery, so an unreferenced `*.test.ts` file is only
    // reported as an unused file when production is OFF. This pins the editor
    // `fallow.production` -> LSP parity contract: `"on"` (Some(true)) must
    // drop the test file the sidebar's `--production` run also drops; `"off"`
    // (Some(false)) and `"auto"` (None, project config defers to off) keep it
    // (issue #1055).
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-production-override","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(root.join("src/index.ts"), "export const used = 1;\n").expect("write index");
    std::fs::write(
        root.join("src/orphan.test.ts"),
        "export const orphanedHelper = 2;\n",
    )
    .expect("write test file");

    let test_file_reported = |production_override: Option<bool>| {
        let mut results = AnalysisResults::default();
        let mut duplication = DuplicationReport::default();
        let mut inline_complexity = Vec::new();
        let mut messages = Vec::new();
        analyze_project_root_for_test(
            root,
            None,
            None,
            production_override,
            false,
            &mut results,
            &mut duplication,
            &mut inline_complexity,
            &mut messages,
        );
        results
            .unused_files
            .iter()
            .any(|finding| finding.file.path.ends_with("orphan.test.ts"))
    };

    assert!(
        test_file_reported(None),
        "deferring to the project config keeps the test file in analysis"
    );
    assert!(
        !test_file_reported(Some(true)),
        "forcing production on excludes the test file from analysis"
    );
    assert!(
        test_file_reported(Some(false)),
        "forcing production off keeps the test file in analysis"
    );
}

#[test]
fn analyze_project_root_implicit_config_error_falls_back_to_default_session() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-config-fallback","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(root.join(".fallowrc.jsonc"), "{ invalid json").expect("write config");
    std::fs::write(root.join("src/index.ts"), "export const used = 1;\n").expect("write index");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 2;\n").expect("write orphan");

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    assert!(
        messages
            .iter()
            .any(|(kind, message)| *kind == MessageType::WARNING
                && message.contains("config error for")),
        "implicit config failure should be surfaced as a warning"
    );
    assert!(
        results
            .unused_files
            .iter()
            .any(|finding| finding.file.path.ends_with("orphan.ts")),
        "implicit config failure should still produce default-session diagnostics"
    );
}

/// Write a project with one `ignoreDependencies` glob that matches a declared
/// dependency, one that matches nothing, and one `ignoreFindings` pattern that
/// matches nothing. `config` names the config file and holds its text.
fn write_unmatched_pattern_project(root: &Path, config: (&str, &str)) {
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-config-patterns","private":true,"main":"src/index.ts",
            "dependencies":{"@acme/lib":"1.0.0"}}"#,
    )
    .expect("write package");
    std::fs::write(root.join(config.0), config.1).expect("write config");
    std::fs::write(
        root.join("src/index.ts"),
        "import '@acme/lib';\nexport const used = 1;\n",
    )
    .expect("write index");
    // `ignoreFindings` is compared with each finding, so the run needs one.
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 2;\n").expect("write orphan");
}

type LogMessages = Vec<(MessageType, String)>;

/// Analyze `root` and return the log messages and the config pattern
/// diagnostics of the run.
fn unmatched_patterns_of(root: &Path) -> (LogMessages, FxHashMap<Uri, Vec<Diagnostic>>) {
    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    let patterns = analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );
    let mut map = FxHashMap::default();
    config_patterns::push_diagnostics(&mut map, &patterns);
    (messages, map)
}

/// The config text at the range of a diagnostic.
fn text_at(content: &str, range: Range) -> String {
    let line = content
        .lines()
        .nth(range.start.line as usize)
        .expect("line");
    let utf16: Vec<u16> = line.encode_utf16().collect();
    String::from_utf16(&utf16[range.start.character as usize..range.end.character as usize])
        .expect("utf16 text")
}

#[test]
fn unmatched_config_patterns_are_diagnostics_on_the_config_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let config = "{\n  \"ignoreDependencies\": [\"@acme/*\", \"@acm/*\"],\n  \"ignoreFindings\": [\"src/hiden.ts\"]\n}\n";
    write_unmatched_pattern_project(root, (".fallowrc.json", config));

    let (messages, map) = unmatched_patterns_of(root);

    let config_path = dunce::canonicalize(root.join(".fallowrc.json")).expect("canonical");
    let uri = Uri::from_file_path(&config_path).expect("config uri");
    let diagnostics = map.get(&uri).expect("diagnostics on the config file");
    let mut located = diagnostics
        .iter()
        .map(|diagnostic| {
            (
                text_at(config, diagnostic.range),
                diagnostic.code.clone(),
                diagnostic.severity,
            )
        })
        .collect::<Vec<_>>();
    located.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        located,
        vec![
            (
                "\"@acm/*\"".to_string(),
                Some(NumberOrString::String(
                    "ignore-dependencies-glob-unmatched".to_string()
                )),
                Some(DiagnosticSeverity::INFORMATION),
            ),
            // `@acme/lib` is imported, so `@acme/*` matched it but hid
            // nothing (issue #3824).
            (
                "\"@acme/*\"".to_string(),
                Some(NumberOrString::String(
                    "ignore-dependencies-entry-redundant".to_string()
                )),
                Some(DiagnosticSeverity::INFORMATION),
            ),
            (
                "\"src/hiden.ts\"".to_string(),
                Some(NumberOrString::String(
                    "ignore-findings-pattern-unmatched".to_string()
                )),
                Some(DiagnosticSeverity::INFORMATION),
            ),
        ]
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.message.contains("so it has no effect")),
        "the message is the CLI entry text: {diagnostics:?}"
    );
    assert!(
        !messages
            .iter()
            .any(|(_, message)| message.contains("matched no")),
        "a located pattern is not logged: {messages:?}"
    );
}

#[test]
fn an_ineffective_override_rule_is_a_diagnostic_on_the_written_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let config = "{\n  \"overrides\": [\n    { \"files\": [\"tools/**\"], \"rules\": { \"dev-dependency-in-production\": \"off\" } }\n  ]\n}\n";
    write_unmatched_pattern_project(root, (".fallowrc.json", config));

    let (messages, map) = unmatched_patterns_of(root);

    let config_path = dunce::canonicalize(root.join(".fallowrc.json")).expect("canonical");
    let uri = Uri::from_file_path(&config_path).expect("config uri");
    let diagnostics = map.get(&uri).expect("diagnostics on the config file");
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.code
                == Some(NumberOrString::String(
                    "override-rule-ineffective".to_string(),
                ))
        })
        .unwrap_or_else(|| panic!("no entry: {diagnostics:?}"));
    assert_eq!(
        text_at(config, diagnostic.range),
        "\"dev-dependency-in-production\""
    );
    assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::INFORMATION));
    assert!(
        diagnostic
            .message
            .starts_with("overrides.rules.dev-dependencies-in-production has no effect"),
        "{}",
        diagnostic.message
    );
    assert!(
        !messages
            .iter()
            .any(|(_, message)| message.contains("overrides.rules")),
        "a located entry is not logged: {messages:?}"
    );
}

#[test]
fn an_unmatched_override_glob_is_a_diagnostic_on_the_glob() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let config = "{\n  \"overrides\": [\n    { \"files\": [\"src/**\", \"./vendor/missing.css\"], \"rules\": { \"unresolved-import\": \"off\" } }\n  ]\n}\n";
    write_unmatched_pattern_project(root, (".fallowrc.json", config));

    let (_, map) = unmatched_patterns_of(root);

    let config_path = dunce::canonicalize(root.join(".fallowrc.json")).expect("canonical");
    let uri = Uri::from_file_path(&config_path).expect("config uri");
    let diagnostics = map.get(&uri).expect("diagnostics on the config file");
    let found: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code
                == Some(NumberOrString::String(
                    "override-files-unmatched".to_string(),
                ))
        })
        .collect();
    assert_eq!(found.len(), 1, "{diagnostics:?}");
    assert_eq!(text_at(config, found[0].range), "\"./vendor/missing.css\"");
    assert!(
        found[0].message.contains("`ignoreUnresolvedImports`"),
        "{}",
        found[0].message
    );
}

#[tokio::test(flavor = "current_thread")]
async fn unlocated_config_patterns_are_logged_once_per_changed_set() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    let pattern = |text: &str| config_patterns::UnmatchedConfigPattern {
        code: "ignore-findings-pattern-unmatched",
        message: text.to_string(),
        project_root: PathBuf::from("/project"),
        location: None,
    };
    let first = [pattern("ignoreFindings pattern 'a/**' matched no finding")];
    let second = [pattern("ignoreFindings pattern 'b/**' matched no finding")];

    assert_eq!(backend.new_config_pattern_log_lines(&first).len(), 1);
    assert!(
        backend.new_config_pattern_log_lines(&first).is_empty(),
        "an unchanged set is not logged again"
    );
    assert_eq!(backend.new_config_pattern_log_lines(&second).len(), 1);
    assert!(backend.new_config_pattern_log_lines(&[]).is_empty());
    assert_eq!(
        backend.new_config_pattern_log_lines(&second).len(),
        1,
        "a set that comes back after a clean run is logged again"
    );
}

#[test]
fn unmatched_config_patterns_in_toml_and_an_extended_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let base = "ignoreFindings = [\n  \"src/hiden.ts\",\n]\n";
    std::fs::write(root.join("base.toml"), base).expect("write base");
    write_unmatched_pattern_project(
        root,
        (
            "fallow.toml",
            "extends = [\"./base.toml\"]\nignoreDependencies = [\"@acm/*\"]\n",
        ),
    );

    let (_, map) = unmatched_patterns_of(root);

    let base_uri =
        Uri::from_file_path(dunce::canonicalize(root.join("base.toml")).expect("canonical"))
            .expect("base uri");
    let base_diagnostics = map
        .get(&base_uri)
        .expect("the base file declares the pattern");
    assert_eq!(base_diagnostics.len(), 1);
    assert_eq!(text_at(base, base_diagnostics[0].range), "\"src/hiden.ts\"");
    let main_uri =
        Uri::from_file_path(dunce::canonicalize(root.join("fallow.toml")).expect("canonical"))
            .expect("main uri");
    assert_eq!(map.get(&main_uri).map(Vec::len), Some(1));
}

#[test]
fn analyze_project_root_applies_lsp_duplication_options() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-dupes-options","private":true,"main":"src/a.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        r#"{"duplicates":{"minTokens":5,"minLines":1,"minOccurrences":2}}"#,
    )
    .expect("write config");
    let source = r"
            export const calculate = (input: number): number => {
                const doubled = input * 2;
                const incremented = doubled + 1;
                return incremented;
            };
        ";
    std::fs::write(root.join("src/a.ts"), source).expect("write a");
    std::fs::write(root.join("src/b.ts"), source).expect("write b");

    let mut baseline_results = AnalysisResults::default();
    let mut baseline_duplication = DuplicationReport::default();
    let mut baseline_inline_complexity = Vec::new();
    let mut baseline_messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut baseline_results,
        &mut baseline_duplication,
        &mut baseline_inline_complexity,
        &mut baseline_messages,
    );

    assert!(
        baseline_duplication.stats.clone_groups > 0,
        "fixture should produce pair-only duplicate findings"
    );

    let mut filtered_results = AnalysisResults::default();
    let mut filtered_duplication = DuplicationReport::default();
    let mut filtered_inline_complexity = Vec::new();
    let mut filtered_messages = Vec::new();
    let options = LspDuplicationOptions {
        min_occurrences: Some(3),
        ..LspDuplicationOptions::default()
    };
    analyze_project_root_for_test(
        root,
        None,
        Some(&options),
        None,
        false,
        &mut filtered_results,
        &mut filtered_duplication,
        &mut filtered_inline_complexity,
        &mut filtered_messages,
    );

    assert_eq!(filtered_duplication.stats.clone_groups, 0);
}

#[cfg(unix)]
fn lsp_symlink_clone_groups(project_ignores: bool, override_value: Option<bool>) -> usize {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-dupes-symlinks","private":true,"main":"src/real.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        format!(
            r#"{{"duplicates":{{"minTokens":5,"minLines":1,"ignoreSymlinks":{project_ignores}}}}}"#
        ),
    )
    .expect("write config");
    std::fs::write(
        src.join("real.ts"),
        r"
            export const calculate = (input: number): number => {
                const doubled = input * 2;
                const incremented = doubled + 1;
                return incremented;
            };
        ",
    )
    .expect("write real");
    std::os::unix::fs::symlink("real.ts", src.join("link.ts")).expect("create symlink");

    let options = LspDuplicationOptions {
        ignore_symlinks: override_value,
        ..LspDuplicationOptions::default()
    };
    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        Some(&options),
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );
    duplication.stats.clone_groups
}

#[cfg(unix)]
#[test]
fn analyze_project_root_applies_lsp_ignore_symlinks_override() {
    assert!(
        lsp_symlink_clone_groups(false, None) > 0,
        "the symlinked file duplicates the real file by default"
    );
    assert_eq!(
        lsp_symlink_clone_groups(false, Some(true)),
        0,
        "ignoreSymlinks: true drops the symlinked instance"
    );
    assert_eq!(
        lsp_symlink_clone_groups(true, None),
        0,
        "an unset override keeps the project config"
    );
    assert!(
        lsp_symlink_clone_groups(true, Some(false)) > 0,
        "ignoreSymlinks: false overrides the project config"
    );
}

fn write_inline_complexity_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-inline-complexity","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        r#"{"health":{"maxCyclomatic":2,"maxCognitive":2}}"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("src/index.ts"),
        r#"
export function choose(value: number): string {
  if (value > 10) {
    return "large";
  }
  if (value > 5) {
    return "medium";
  }
  return "small";
}
"#,
    )
    .expect("write source");
}

#[test]
fn analyze_project_root_keeps_inline_complexity_off_by_default() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_inline_complexity_fixture(root);

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();

    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    assert!(
        inline_complexity.is_empty(),
        "default LSP analysis must not emit inline complexity lenses"
    );
}

#[test]
fn analyze_project_root_collects_opt_in_inline_complexity() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = &dunce::canonicalize(dir.path()).expect("canonical root");
    write_inline_complexity_fixture(root);

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();

    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        true,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    let finding = inline_complexity
        .iter()
        .find(|finding| finding.name == "choose")
        .expect("complex function should produce an inline lens finding");
    assert_eq!(finding.path, root.join("src/index.ts"));
    assert_eq!(finding.line, 2);
    assert_eq!(finding.col, 7);
    assert_eq!(finding.exceeded, InlineComplexityExceeded::Cyclomatic);
    assert!(finding.cyclomatic > 2);
}

/// A `health.thresholdOverrides` entry that raises the ceilings for
/// `src/index.ts` above the complexity of `choose` removes its code lens, as
/// it removes the health finding.
#[test]
fn analyze_project_root_applies_health_threshold_overrides_to_inline_complexity() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_inline_complexity_fixture(root);
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        r#"{"health":{"maxCyclomatic":2,"maxCognitive":2,"thresholdOverrides":[{"files":["src/index.ts"],"maxCyclomatic":50,"maxCognitive":50}]}}"#,
    )
    .expect("write config");

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();

    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        true,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    assert!(
        messages.iter().all(|(kind, _)| *kind == MessageType::INFO),
        "the config with thresholdOverrides must load without a warning: {messages:?}"
    );
    let names: Vec<&str> = inline_complexity
        .iter()
        .map(|finding| finding.name.as_str())
        .collect();
    assert!(
        !names.contains(&"choose"),
        "the override raises the ceilings for src/index.ts, so `choose` gets no lens: {names:?}"
    );
}

/// Collect the inline complexity lenses of `root` with the LSP opt-in on.
fn inline_complexity_names(root: &Path) -> Vec<(String, PathBuf)> {
    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        true,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );
    assert!(
        messages.iter().all(|(kind, _)| *kind == MessageType::INFO),
        "the config must load without a warning: {messages:?}"
    );
    inline_complexity
        .into_iter()
        .map(|finding| (finding.name, finding.path))
        .collect()
}

/// The `complexity-*` rules decide if a complexity finding is reported, so a
/// kind set to `off` shows no lens, as the CLI shows no finding.
#[test]
fn analyze_project_root_drops_inline_complexity_when_the_rules_are_off() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_inline_complexity_fixture(root);
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        r#"{"health":{"maxCyclomatic":2,"maxCognitive":2},"rules":{"complexity-cyclomatic":"off","complexity-cognitive":"off"}}"#,
    )
    .expect("write config");

    let names = inline_complexity_names(root);
    assert!(
        names.iter().all(|(name, _)| name != "choose"),
        "every contributing kind is off, so `choose` gets no lens: {names:?}"
    );
}

/// An `overrides[].rules` entry that sets the kinds `off` for one directory
/// removes the lens there and keeps it elsewhere.
#[test]
fn analyze_project_root_applies_rule_overrides_to_inline_complexity() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = &dunce::canonicalize(dir.path()).expect("canonical root");
    write_inline_complexity_fixture(root);
    let source = std::fs::read_to_string(root.join("src/index.ts")).expect("read source");
    std::fs::create_dir_all(root.join("src/legacy")).expect("create legacy dir");
    std::fs::write(
        root.join("src/legacy/old.ts"),
        source.replace("choose", "legacyChoose"),
    )
    .expect("write legacy source");
    std::fs::write(
        root.join("src/index.ts"),
        format!("import {{ legacyChoose }} from './legacy/old';\nlegacyChoose(1);\n{source}"),
    )
    .expect("write index");
    std::fs::write(
        root.join(".fallowrc.jsonc"),
        r#"{"health":{"maxCyclomatic":2,"maxCognitive":2},"overrides":[{"files":["src/legacy/**"],"rules":{"complexity-cyclomatic":"off","complexity-cognitive":"off"}}]}"#,
    )
    .expect("write config");

    let names = inline_complexity_names(root);
    assert!(
        names
            .iter()
            .any(|(name, path)| name == "choose" && *path == root.join("src/index.ts")),
        "the override does not cover src/index.ts, so `choose` keeps its lens: {names:?}"
    );
    assert!(
        names.iter().all(|(name, _)| name != "legacyChoose"),
        "the override sets the kinds off for src/legacy, so `legacyChoose` gets no lens: {names:?}"
    );
}

#[test]
fn find_project_roots_returns_only_workspace_root() {
    // A monorepo with two workspace packages must still yield exactly one
    // analysis root: the workspace root. The single root pass already walks
    // the whole tree and is workspace-aware, so the LSP no longer re-runs
    // the pipeline per sub-package (issue #971).
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\n",
    )
    .expect("write pnpm-workspace");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"monorepo","private":true,"workspaces":["packages/*"]}"#,
    )
    .expect("write root package");
    for pkg in ["a", "b"] {
        let pkg_dir = root.join("packages").join(pkg);
        std::fs::create_dir_all(&pkg_dir).expect("create package dir");
        std::fs::write(
            pkg_dir.join("package.json"),
            format!(r#"{{"name":"@monorepo/{pkg}","main":"index.ts"}}"#),
        )
        .expect("write package");
    }

    // Sanity: the fixture really does have discoverable workspace packages,
    // so a single returned root proves the per-package loop is gone (not
    // that discovery found nothing).
    assert_eq!(
        fallow_config::discover_workspaces(root).len(),
        2,
        "fixture should expose two workspace packages"
    );

    let roots = find_project_roots(root);
    assert_eq!(roots.len(), 1, "LSP analyzes exactly one root per run");
    let expected = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    assert_eq!(roots[0], expected, "the single root is the workspace root");
}

fn make_diagnostic() -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 5,
            },
        },
        severity: Some(DiagnosticSeverity::HINT),
        code: Some(NumberOrString::String("unused-export".to_string())),
        source: Some("fallow".to_string()),
        message: "Export 'helper' is unused".to_string(),
        ..Default::default()
    }
}

/// Whether a `publishDiagnostics` params payload carries a `security-sink`
/// coded diagnostic. Extracted to keep the delivery test's loop flat.
fn pushed_diagnostics_have_security_sink(params: &serde_json::Value) -> bool {
    params["diagnostics"]
        .as_array()
        .is_some_and(|items| items.iter().any(|d| d["code"] == json!("security-sink")))
}

#[test]
fn attach_changed_since_data_sets_payload_when_active() {
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let uri = "file:///a.ts".parse::<Uri>().unwrap();
    map.insert(uri.clone(), vec![make_diagnostic(), make_diagnostic()]);

    attach_changed_since_data(&mut map, Some("fallow-baseline"));

    let diags = &map[&uri];
    for d in diags {
        assert_eq!(
            d.data,
            Some(serde_json::json!({ "changedSince": "fallow-baseline" })),
            "every diagnostic must carry data.changedSince when filter is active"
        );
    }
}

#[test]
fn attach_changed_since_data_noop_when_filter_absent() {
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let uri = "file:///a.ts".parse::<Uri>().unwrap();
    map.insert(uri.clone(), vec![make_diagnostic()]);

    attach_changed_since_data(&mut map, None);

    assert!(
        map[&uri][0].data.is_none(),
        "unfiltered runs must not stamp data.changedSince"
    );
}

use fallow_api::git_fixture::fixture_git as git;

fn changed_since_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temp project");
    let root = temp.path();
    let src = root.join("src");
    std::fs::create_dir(&src).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-changed-since","type":"module","main":"src/index.ts"}"#,
    )
    .expect("package json");
    std::fs::write(src.join("index.ts"), "export const entry = 1;\n").expect("index source");
    std::fs::write(src.join("old.ts"), "export const oldUnused = 1;\n").expect("old source");
    let clone_body = "export function duplicate() {\n  const values = ['alpha', 'beta', 'gamma'];\n  return values.join(',');\n}\n";
    std::fs::write(src.join("dupe-a.ts"), clone_body).expect("dupe a");
    std::fs::write(src.join("dupe-b.ts"), clone_body).expect("dupe b");

    git(root, &["init"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    std::fs::write(src.join("changed.ts"), "export const changedUnused = 1;\n")
        .expect("changed source");

    temp
}

fn package_baseline_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temp project");
    let root = temp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-packages","private":true,"workspaces":["packages/*"]}"#,
    )
    .expect("root manifest");
    for name in ["web", "legacy", "other"] {
        let package = root.join("packages").join(name);
        std::fs::create_dir_all(package.join("src")).expect("package directory");
        std::fs::write(
            package.join("package.json"),
            format!(r#"{{"name":"{name}","main":"src/index.ts"}}"#),
        )
        .expect("package manifest");
        std::fs::write(
            package.join("src/index.ts"),
            "import { used } from './utils';\nused();\n",
        )
        .expect("entry");
        std::fs::write(
            package.join("src/utils.ts"),
            format!("export const used = () => 1;\nexport const unused_{name} = 1;\n"),
        )
        .expect("source");
    }
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    std::fs::write(
        root.join("packages/web/src/utils.ts"),
        "export const used = () => 2;\nexport const unused_web = 2;\n",
    )
    .expect("web change");
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "web change"]);
    std::fs::write(
        root.join("packages/legacy/src/utils.ts"),
        "export const used = () => 3;\nexport const unused_legacy = 3;\n",
    )
    .expect("legacy change");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"workspaces":{"changedSince":{"packages/web":"HEAD~1","packages/legacy":"HEAD"}}}"#,
    )
    .expect("config");
    temp
}

/// `initializationOptions.packageBaselines: false` turns the package map off,
/// as `--no-package-baselines` does on the CLI.
#[test]
fn package_baselines_false_keeps_every_package_in_full_scope() {
    let options = parse_initialization_options(Some(&json!({ "packageBaselines": false })));
    assert_eq!(options.package_baselines, Some(false));
    assert_eq!(
        parse_initialization_options(Some(&json!({}))).package_baselines,
        None
    );

    let temp = package_baseline_fixture();
    let root = temp.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"workspaces":{"changedSince":{"packages/other":"HEAD"}}}"#,
    )
    .expect("map the unchanged package");
    let mapped = run_blocking_analysis(&BlockingAnalysisInput {
        changed_since: None,
        ..changed_since_input(root, "HEAD", None)
    })
    .expect("package analysis succeeds");
    let opted_out = run_blocking_analysis(&BlockingAnalysisInput {
        changed_since: None,
        run_options: LspInitializationOptions {
            package_baselines: Some(false),
            ..LspInitializationOptions::default()
        },
        ..changed_since_input(root, "HEAD", None)
    })
    .expect("full-scope analysis succeeds");
    assert!(!mapped.package_scopes.is_empty());
    assert!(opted_out.package_scopes.is_empty());
    assert!(
        opted_out.analysis.results.unused_exports.len()
            > mapped.analysis.results.unused_exports.len(),
        "the opt-out reports the findings the map hid"
    );
}

#[test]
fn package_baselines_scope_lsp_results_and_stamp_each_document_ref() {
    let temp = package_baseline_fixture();
    let root = &dunce::canonicalize(temp.path()).expect("canonical root");
    let input = BlockingAnalysisInput {
        changed_since: None,
        ..changed_since_input(root, "HEAD", None)
    };
    let output = run_blocking_analysis(&input).expect("package analysis succeeds");
    assert_eq!(output.package_scopes.len(), 1);
    let paths = output
        .analysis
        .results
        .unused_exports
        .iter()
        .map(|finding| finding.export.path.to_string_lossy().replace('\\', "/"))
        .collect::<Vec<_>>();
    for name in ["web", "legacy", "other"] {
        assert!(
            paths
                .iter()
                .any(|path| path.ends_with(&format!("packages/{name}/src/utils.ts"))),
            "missing {name} finding: {paths:?}"
        );
    }
    let statuses = fallow_api::package_baseline_statuses(&output.package_scopes, root);
    assert_eq!(
        statuses,
        vec![
            fallow_api::PackageBaselineStatus {
                workspace_root: "packages/legacy".to_owned(),
                reference: "HEAD".to_owned(),
            },
            fallow_api::PackageBaselineStatus {
                workspace_root: "packages/web".to_owned(),
                reference: "HEAD~1".to_owned(),
            },
        ]
    );

    let mut diagnostics = FxHashMap::default();
    for name in ["web", "legacy", "other"] {
        let uri = Uri::from_file_path(root.join("packages").join(name).join("src/utils.ts"))
            .expect("source URI");
        diagnostics.insert(uri, vec![make_diagnostic()]);
    }
    diagnostic_filter::attach_package_changed_since_data(&mut diagnostics, &output.package_scopes);
    for (name, expected) in [
        ("web", Some("HEAD~1")),
        ("legacy", Some("HEAD")),
        ("other", None),
    ] {
        let uri = Uri::from_file_path(root.join("packages").join(name).join("src/utils.ts"))
            .expect("source URI");
        assert_eq!(
            diagnostics[&uri][0]
                .data
                .as_ref()
                .and_then(|data| data["changedSince"].as_str()),
            expected
        );
    }

    let dropped = run_blocking_analysis(&changed_since_input(root, "missing-ref", None))
        .expect("dropped global ref keeps full analysis");
    assert!(dropped.package_scopes.is_empty());
}

/// A package map that cannot apply keeps the editor useful: the project shows
/// its findings in full scope, and a warning says why.
#[test]
fn package_map_that_cannot_apply_warns_and_keeps_full_scope() {
    let temp = package_baseline_fixture();
    let root = temp.path();
    let package_input = BlockingAnalysisInput {
        changed_since: None,
        ..changed_since_input(root, "HEAD", None)
    };
    for (map, cause) in [
        (
            r#"{"workspaces":{"changedSince":{"packages/web":"missing-ref"}}}"#,
            "missing-ref",
        ),
        (
            r#"{"workspaces":{"changedSince":{"packages/wbe":"HEAD"}}}"#,
            "did you mean 'packages/web'?",
        ),
    ] {
        std::fs::write(root.join(".fallowrc.json"), map).expect("package map");
        let output = run_blocking_analysis(&package_input)
            .unwrap_or_else(|error| panic!("{map}: the analysis must continue: {error}"));
        assert!(output.package_scopes.is_empty(), "{map}");
        assert!(
            output.config_messages.iter().any(|(kind, message)| {
                *kind == MessageType::WARNING
                    && message.contains("workspaces.changedSince was ignored")
                    && message.contains(cause)
            }),
            "{map}: {:?}",
            output.config_messages
        );
        let legacy_findings = output
            .analysis
            .results
            .unused_exports
            .iter()
            .any(|finding| {
                finding
                    .export
                    .path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .contains("packages/legacy/")
            });
        assert!(legacy_findings, "{map}: full scope keeps every package");
    }

    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"workspaces":{"changedSince":{"packages/web":"missing-ref"}}}"#,
    )
    .expect("invalid config ref");
    let overridden = run_blocking_analysis(&changed_since_input(root, "HEAD", None))
        .expect("global ref overrides invalid package ref");
    assert!(overridden.package_scopes.is_empty());
    assert_eq!(overridden.applied_changed_since.as_deref(), Some("HEAD"));
}

fn changed_since_input(
    root: &Path,
    changed_since: &str,
    duplication_options: Option<LspDuplicationOptions>,
) -> BlockingAnalysisInput {
    BlockingAnalysisInput {
        project_roots: vec![root.to_path_buf()],
        run_options: LspInitializationOptions::default(),
        duplication_options,
        inline_complexity_enabled: false,
        type_aware_sessions: Arc::new(StdMutex::new(FxHashMap::default())),
        type_aware_changes: fallow_api::TypeAwareFileChanges::default(),
        root: root.to_path_buf(),
        toplevel: Some(root.to_path_buf()),
        changed_since: Some(changed_since.to_string()),
        cancellation: Arc::new(AtomicBool::new(false)),
        run_cancellation: Arc::new(AtomicBool::new(false)),
        sessions: Arc::default(),
    }
}

#[test]
fn run_blocking_analysis_retains_applied_changed_since_scope() {
    let temp = changed_since_fixture();
    let root = temp.path();

    let output = run_blocking_analysis(&changed_since_input(
        root,
        "HEAD",
        Some(LspDuplicationOptions {
            min_tokens: Some(1),
            min_lines: Some(1),
            ..LspDuplicationOptions::default()
        }),
    ))
    .expect("changed-since analysis succeeds");

    assert_eq!(output.applied_changed_since.as_deref(), Some("HEAD"));
    assert_eq!(
        output.changed_since_scope.as_ref(),
        Some(&protocol::ChangedSinceScopeStatus {
            requested_ref: "HEAD".to_string(),
            state: protocol::ChangedSinceScopeState::Applied,
            reason: None,
        }),
        "valid refs must retain applied scope for the completion notification"
    );
    assert!(
        output
            .analysis
            .results
            .unused_files
            .iter()
            .all(|finding| finding.file.path.ends_with("changed.ts")),
        "changedSince must exclude unchanged dead-code diagnostics"
    );
    assert!(
        output
            .analysis
            .duplication
            .clone_groups
            .iter()
            .all(|group| {
                group
                    .instances
                    .iter()
                    .any(|instance| instance.file.ends_with("changed.ts"))
            }),
        "changedSince must exclude clone groups that only touch unchanged files"
    );
}

/// `dup` is exported by `src/x.ts`, `src/y.ts` and `src/z.ts`, and
/// `ignoreFindings` matches `src/x.ts` and `src/y.ts`. The full run reports
/// the duplicate export, because `src/z.ts` is not ignored. After the commit,
/// only `src/x.ts` and `src/y.ts` change.
fn ignored_duplicate_export_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().expect("temp project");
    let root = temp.path();
    let src = root.join("src");
    std::fs::create_dir(&src).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-ignored-duplicate-export","type":"module","main":"src/index.ts"}"#,
    )
    .expect("package json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignoreFindings":["src/x.ts","src/y.ts"]}"#,
    )
    .expect("config");
    std::fs::write(
        src.join("index.ts"),
        "export * from \"./x\";\nexport * from \"./y\";\nexport * from \"./z\";\n",
    )
    .expect("index source");
    std::fs::write(src.join("x.ts"), "export const dup = 1;\n").expect("x source");
    std::fs::write(src.join("y.ts"), "export const dup = 1;\n").expect("y source");
    std::fs::write(src.join("z.ts"), "export const dup = 1;\n").expect("z source");

    git(root, &["init"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "commit.gpgsign", "false"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);

    std::fs::write(src.join("x.ts"), "export const dup = 2;\n").expect("change x");
    std::fs::write(src.join("y.ts"), "export const dup = 3;\n").expect("change y");
    temp
}

#[test]
fn run_blocking_analysis_hides_a_duplicate_export_that_only_ignored_owners_hold_after_the_scope() {
    let temp = ignored_duplicate_export_fixture();
    let root = temp.path();

    let full = run_blocking_analysis(&BlockingAnalysisInput {
        changed_since: None,
        ..changed_since_input(root, "HEAD", None)
    })
    .expect("full analysis succeeds");
    assert_eq!(
        full.analysis.results.duplicate_exports.len(),
        1,
        "the full run reports `dup`, because src/z.ts is not ignored"
    );

    let scoped = run_blocking_analysis(&changed_since_input(root, "HEAD", None))
        .expect("changed-since analysis succeeds");
    assert_eq!(
        scoped.applied_changed_since.as_deref(),
        Some("HEAD"),
        "the changed-since scope must apply"
    );
    let owners: Vec<Vec<PathBuf>> = scoped
        .analysis
        .results
        .duplicate_exports
        .iter()
        .map(|finding| {
            finding
                .export
                .locations
                .iter()
                .map(|location| location.path.clone())
                .collect()
        })
        .collect();
    assert!(
        owners.is_empty(),
        "after the scope only src/x.ts and src/y.ts hold `dup` and `ignoreFindings` \
         matches both, so the editor hides the finding as the CLI does: {owners:?}"
    );
}

#[test]
fn run_blocking_analysis_reports_dropped_changed_since_scope() {
    let temp = changed_since_fixture();
    let invalid = run_blocking_analysis(&changed_since_input(
        temp.path(),
        "definitely-not-a-ref",
        None,
    ))
    .expect("analysis with dropped changed-since ref succeeds");

    assert!(
        invalid.applied_changed_since.is_none(),
        "ignored changedSince refs must not be stamped on full-scope diagnostics"
    );
    assert!(
        invalid
            .changed_message
            .as_ref()
            .is_some_and(|(_, message)| message.contains("ignored")),
        "invalid refs should still report a warning message"
    );
    assert!(
        invalid
            .analysis
            .results
            .unused_files
            .iter()
            .any(|finding| finding.file.path.ends_with("old.ts")),
        "ignored changedSince refs must retain full-scope findings"
    );
    let completion = protocol::analysis_complete_params_with_scope_for_test(
        &invalid.analysis.results,
        &invalid.analysis.duplication,
        invalid.changed_since_scope.as_ref(),
    );
    assert_eq!(
        completion
            .changed_since_scope
            .as_ref()
            .map(|status| status.state),
        Some(protocol::ChangedSinceScopeState::Dropped),
        "invalid refs must report dropped scope in the completion notification"
    );
    assert!(
        completion
            .changed_since_scope
            .as_ref()
            .and_then(|status| status.reason.as_deref())
            .is_some_and(|reason| !reason.is_empty()),
        "dropped scope must include a concise reason"
    );
    let reason = completion
        .changed_since_scope
        .as_ref()
        .and_then(|status| status.reason.as_deref())
        .expect("dropped scope reason");
    assert_eq!(
        reason.lines().count(),
        1,
        "scope reason must stay on one line"
    );
    assert!(
        reason.chars().count() <= 160,
        "scope reason must remain concise for editor tooltips"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn analysis_complete_notification_reports_dropped_changed_since_scope() {
    use futures::StreamExt;

    let temp = changed_since_fixture();
    let root = temp.path();
    let invalid = run_blocking_analysis(&changed_since_input(root, "definitely-not-a-ref", None))
        .expect("analysis with dropped changed-since ref succeeds");

    let full_scope_issue_count = invalid.analysis.results.total_issues();
    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({"capabilities": {}}))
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
    let mut socket = socket;
    let receive_completion = async {
        loop {
            let next = tokio::time::timeout(Duration::from_millis(500), socket.next())
                .await
                .expect("analysisComplete notification must arrive within timeout")
                .expect("ClientSocket stream ended before analysisComplete");
            if next.method() == "fallow/analysisComplete" {
                break next;
            }
        }
    };
    let version_snapshot = VersionSnapshot::default();
    let apply_output = backend.apply_analysis_output(invalid, root, &version_snapshot);
    let ((), notification) = tokio::join!(apply_output, receive_completion);
    let params = notification
        .params()
        .expect("analysisComplete notification carries params");
    assert_eq!(
        params["changedSinceScope"]["requestedRef"],
        "definitely-not-a-ref"
    );
    assert_eq!(params["changedSinceScope"]["state"], "dropped");
    assert_eq!(params["totalIssues"], full_scope_issue_count);
}

#[test]
fn attach_changed_since_data_handles_empty_map() {
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    attach_changed_since_data(&mut map, Some("origin/main"));
    assert!(map.is_empty());
}

#[test]
fn attach_changed_since_data_merges_into_existing_object_data() {
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let uri = "file:///a.ts".parse::<Uri>().unwrap();
    let mut d = make_diagnostic();
    d.data = Some(serde_json::json!({ "resolveToken": "abc-123" }));
    map.insert(uri.clone(), vec![d]);

    attach_changed_since_data(&mut map, Some("fallow-baseline"));

    let merged = map[&uri][0].data.as_ref().unwrap();
    assert_eq!(merged["resolveToken"], "abc-123");
    assert_eq!(merged["changedSince"], "fallow-baseline");
}

#[test]
fn attach_changed_since_data_leaves_non_object_data_intact() {
    let mut map: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let uri = "file:///a.ts".parse::<Uri>().unwrap();
    let mut d = make_diagnostic();
    d.data = Some(serde_json::Value::String("custom-token".to_string()));
    map.insert(uri.clone(), vec![d]);

    attach_changed_since_data(&mut map, Some("fallow-baseline"));

    assert_eq!(
        map[&uri][0].data,
        Some(serde_json::Value::String("custom-token".to_string())),
        "non-object data must be preserved verbatim"
    );
}

#[test]
fn issue_type_mapping_codes_are_singular() {
    for issue_type in fallow_types::issue_meta::diagnostic_issue_metas() {
        let Some(config_key) = issue_type.config_key else {
            continue;
        };
        assert!(
            // `alias` is a singular word that ends in `s`.
            !issue_type.code.ends_with('s')
                || issue_type.code.ends_with("ss")
                || issue_type.code.ends_with("alias"),
            "Diagnostic code '{}' for config key '{config_key}' should be singular",
            issue_type.code
        );
    }
}

async fn install_document(backend: &FallowLspServer, uri: &Uri, version: i32, text: &str) {
    backend.documents.write().await.insert(
        uri.clone(),
        DocumentState::new(0, version, text.to_string()),
    );
}

fn snapshot_for(uri: &Uri, version: i32) -> VersionSnapshot {
    std::iter::once((
        uri.clone(),
        DocumentSnapshot {
            open_generation: 0,
            version,
            matches_disk: true,
        },
    ))
    .collect()
}

fn dirty_snapshot_for(uri: &Uri, version: i32) -> VersionSnapshot {
    std::iter::once((
        uri.clone(),
        DocumentSnapshot {
            open_generation: 0,
            version,
            matches_disk: false,
        },
    ))
    .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn publish_skips_uri_when_live_version_advanced_past_snapshot() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///stale.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);

    install_document(backend, &uri, 2, "v2").await;

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        !backend.cached_diagnostics.read().await.contains_key(&uri),
        "stale URI must not be cached: the diagnostics belong to the pre-edit document"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_emits_when_live_version_equals_snapshot() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///fresh.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    let cached_len = backend
        .cached_diagnostics
        .read()
        .await
        .get(&uri)
        .map(Vec::len);
    assert_eq!(
        cached_len,
        Some(1),
        "equal versions are not stale; publish must reach the cache"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_skips_uri_when_snapshot_buffer_differs_from_disk() {
    let temp = tempfile::tempdir().expect("tempdir should be created");
    let file_path = temp.path().join("dirty-at-start.ts");
    std::fs::write(&file_path, "export const disk = 1;\n").expect("fixture file should be written");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    let uri = Uri::from_file_path(&file_path).expect("temp path should convert to file URI");

    install_document(backend, &uri, 1, "export const buffer = 1;\n").await;
    let snapshot = dirty_snapshot_for(&uri, 1);

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        !backend.cached_diagnostics.read().await.contains_key(&uri),
        "same-version dirty buffers are stale because analysis read disk, not the open buffer"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_emits_when_uri_absent_from_snapshot_and_live() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///never-opened/package.json".parse::<Uri>().unwrap();
    let snapshot: VersionSnapshot = FxHashMap::default();

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        backend.cached_diagnostics.read().await.contains_key(&uri),
        "URIs absent from BOTH snapshot AND live documents must publish",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_skips_uri_when_opened_mid_run() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///opened-mid-run.ts".parse::<Uri>().unwrap();
    let snapshot: VersionSnapshot = FxHashMap::default();

    install_document(backend, &uri, 1, "v1").await;

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        !backend.cached_diagnostics.read().await.contains_key(&uri),
        "opened-mid-run URI must skip publish + cache update; analysis \
             did not see this buffer and we cannot version-stamp the publish",
    );
    assert!(
        backend.previous_diagnostic_uris.read().await.contains(&uri),
        "skipped opened-mid-run URI must still be tracked in new_uris \
             so the next-run stale-clearer does not fire an empty publish",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_caches_diagnostics_for_uri_opened_mid_run_when_buffer_matches_disk() {
    let temp = tempfile::tempdir().expect("tempdir should be created");
    let file_path = temp.path().join("opened-mid-run.ts");
    std::fs::write(&file_path, "export const value = 1;\n")
        .expect("fixture file should be written");

    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    let uri = Uri::from_file_path(&file_path).expect("temp path should convert to file URI");
    let snapshot: VersionSnapshot = FxHashMap::default();

    install_document(backend, &uri, 1, "export const value = 1;\n").await;

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        backend.cached_diagnostics.read().await.contains_key(&uri),
        "opened-mid-run URI should update the pull cache when the live buffer matches disk",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_skips_uri_when_closed_mid_run() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///closed.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);

    backend.documents.write().await.remove(&uri);

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        !backend.cached_diagnostics.read().await.contains_key(&uri),
        "closed-mid-run URI must skip publish + cache update"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_threads_snapshot_version_to_client() {
    use futures::StreamExt;

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({"capabilities": {}}))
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

    let uri = "file:///versioned.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 7, "v7").await;
    let snapshot = snapshot_for(&uri, 7);

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    let mut socket = socket;
    let request = loop {
        let next = tokio::time::timeout(Duration::from_millis(500), socket.next())
            .await
            .expect("publishDiagnostics notification must arrive within timeout")
            .expect("ClientSocket stream ended before yielding the notification");
        if next.method() == "textDocument/publishDiagnostics" {
            break next;
        }
    };

    let params = request
        .params()
        .expect("publishDiagnostics carries params on every call");
    assert_eq!(
        params["version"],
        serde_json::json!(7),
        "version slot must carry the snapshot version, not None",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_requests_workspace_diagnostic_refresh_when_client_pulls() {
    use futures::{SinkExt, StreamExt};
    use tower_lsp_server::jsonrpc::Response;

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let backend = service.inner();
    // Simulate a client that genuinely pulls so push-suppression engages.
    backend.client_pulls.store(true, Ordering::SeqCst);
    let uri = "file:///refresh.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);
    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);

    let mut socket = socket;
    let publish = backend.publish_collected_diagnostics(diags_by_file, &snapshot);
    let client = async {
        loop {
            let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
                .await
                .expect("server-to-client request must arrive within timeout")
                .expect("ClientSocket stream ended before workspace diagnostic refresh");
            assert_ne!(
                request.method(),
                "textDocument/publishDiagnostics",
                "refresh-capable clients use pull diagnostics only to avoid duplicate namespaces"
            );
            if request.method() != "workspace/diagnostic/refresh" {
                continue;
            }

            let id = request
                .id()
                .expect("workspace diagnostic refresh is a request")
                .clone();
            socket
                .send(Response::from_ok(id, json!(null)))
                .await
                .expect("refresh response should send");
            break;
        }
    };

    tokio::join!(publish, client);
}

#[tokio::test(flavor = "current_thread")]
async fn publish_pushes_unopened_file_diagnostics_when_client_pulls() {
    use futures::{SinkExt, StreamExt};
    use tower_lsp_server::jsonrpc::Response;

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let backend = service.inner();
    // Simulate a client that genuinely pulls so the refresh nudge fires.
    backend.client_pulls.store(true, Ordering::SeqCst);
    let uri = "file:///unopened.ts".parse::<Uri>().unwrap();
    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);

    let mut socket = socket;
    let snapshot = FxHashMap::default();
    let publish = backend.publish_collected_diagnostics(diags_by_file, &snapshot);
    let client = async {
        let mut saw_publish = false;
        loop {
            let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
                .await
                .expect("server-to-client request must arrive within timeout")
                .expect("ClientSocket stream ended before workspace diagnostic refresh");
            if request.method() == "textDocument/publishDiagnostics" {
                let params = request
                    .params()
                    .expect("publishDiagnostics carries params on every call");
                assert_eq!(params["uri"], json!(uri.to_string()));
                saw_publish = true;
                continue;
            }
            if request.method() != "workspace/diagnostic/refresh" {
                continue;
            }

            let id = request
                .id()
                .expect("workspace diagnostic refresh is a request")
                .clone();
            socket
                .send(Response::from_ok(id, json!(null)))
                .await
                .expect("refresh response should send");
            break;
        }
        assert!(saw_publish, "unopened files still need push diagnostics");
    };

    tokio::join!(publish, client);
}

#[tokio::test(flavor = "current_thread")]
async fn open_files_keep_push_when_client_never_pulls() {
    use futures::StreamExt;

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();

    // A refresh-capable client can advertise `workspace.diagnostics.refreshSupport`
    // without issuing `textDocument/diagnostic`. Suppressing open-file pushes
    // on the advertised capability blanked diagnostics for such clients; they
    // must keep push until they actually pull.
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let backend = service.inner();
    // `client_pulls` is intentionally NOT set: this client never pulls.
    let uri = "file:///never-pulled.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);
    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);

    let mut socket = socket;
    let publish = backend.publish_collected_diagnostics(diags_by_file, &snapshot);
    let client = async {
        let mut saw_open_file_push = false;
        loop {
            let Ok(Some(request)) =
                tokio::time::timeout(Duration::from_millis(500), socket.next()).await
            else {
                break; // stream idle: no further messages
            };
            assert_ne!(
                request.method(),
                "workspace/diagnostic/refresh",
                "a client that never pulls must not be asked to re-pull",
            );
            if request.method() == "textDocument/publishDiagnostics" {
                let params = request
                    .params()
                    .expect("publishDiagnostics carries params on every call");
                if params["uri"] == json!(uri.to_string())
                    && params["diagnostics"]
                        .as_array()
                        .is_some_and(|items| !items.is_empty())
                {
                    saw_open_file_push = true;
                }
            }
        }
        assert!(
            saw_open_file_push,
            "open-file diagnostics must still push when the client never pulls",
        );
    };

    tokio::join!(publish, client);
}

#[tokio::test(flavor = "current_thread")]
async fn security_diagnostics_push_when_client_never_pulls() {
    use futures::StreamExt;

    // The opt-in author-time security surface must reach a client that
    // advertises pull-diagnostics `refreshSupport` but never issues a
    // `textDocument/diagnostic` (fallow's own VS Code extension does
    // exactly this). Delivery keys on the OBSERVED pull, so the new
    // `security-sink` code rides the push path like any other. This locks
    // the exact path that silently blanked once (issue #891 / rec 4).
    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": { "diagnostics": { "refreshSupport": true } }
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

    let backend = service.inner();
    // `client_pulls` is intentionally NOT set: this client never pulls.
    let uri = "file:///render.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "doRender();").await;
    let snapshot = snapshot_for(&uri, 1);

    let finding = fallow_api::editor_results::SecurityFinding {
        finding_id: String::new(),
        stable_finding_id: None,
        stable_id_input: None,
        candidate: fallow_api::editor_results::SecurityCandidate::default(),
        taint_flow: None,
        attack_surface: None,
        kind: fallow_api::editor_results::SecurityFindingKind::TaintedSink,
        category: Some("dangerous-html".to_string()),
        cwe: Some(79),
        path: std::path::PathBuf::from("/render.ts"),
        line: 1,
        col: 0,
        evidence: "sink".to_string(),
        source_backed: false,
        source_read: None,
        severity: SecuritySeverity::Low,
        trace: vec![],
        actions: vec![],
        dead_code: None,
        reachability: None,
        runtime: None,
    };
    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    let mut position_mapper = crate::position::PositionMapper::default();
    diags_by_file.insert(
        uri.clone(),
        vec![crate::diagnostics::security::security_diagnostic(
            &finding,
            &mut position_mapper,
        )],
    );

    let mut socket = socket;
    let publish = backend.publish_collected_diagnostics(diags_by_file, &snapshot);
    let client = async {
        let mut saw_security_push = false;
        while let Ok(Some(request)) =
            tokio::time::timeout(Duration::from_millis(500), socket.next()).await
        {
            if request.method() != "textDocument/publishDiagnostics" {
                continue;
            }
            let params = request
                .params()
                .expect("publishDiagnostics carries params on every call");
            if params["uri"] == json!(uri.to_string())
                && pushed_diagnostics_have_security_sink(params)
            {
                saw_security_push = true;
            }
        }
        assert!(
            saw_security_push,
            "opt-in security diagnostics must push to a never-pulling client",
        );
    };

    tokio::join!(publish, client);
}

#[tokio::test(flavor = "current_thread")]
async fn did_open_clears_push_diagnostics_when_client_pulls() {
    use futures::{SinkExt, StreamExt};
    use tower_lsp_server::jsonrpc::Response;

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let uri = "file:///opened-after-push.ts".parse::<Uri>().unwrap();
    let backend = service.inner();
    // Simulate a client that already pulled so did_open clears + refreshes.
    backend.client_pulls.store(true, Ordering::SeqCst);
    let did_open = backend.did_open(DidOpenTextDocumentParams {
        text_document: TextDocumentItem::new(
            uri.clone(),
            "typescript".to_string(),
            3,
            "export const value = 1;".to_string(),
        ),
    });
    let client = async {
        let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
            .await
            .expect("publishDiagnostics clear must arrive within timeout")
            .expect("ClientSocket stream ended before yielding the clear");
        assert_eq!(request.method(), "textDocument/publishDiagnostics");
        let params = request
            .params()
            .expect("publishDiagnostics carries params on every call");
        assert_eq!(params["uri"], json!(uri.to_string()));
        assert_eq!(params["version"], json!(3));
        assert_eq!(params["diagnostics"], json!([]));

        let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
            .await
            .expect("workspace diagnostic refresh must arrive within timeout")
            .expect("ClientSocket stream ended before yielding the refresh");
        assert_eq!(request.method(), "workspace/diagnostic/refresh");
        let id = request
            .id()
            .expect("workspace diagnostic refresh is a request")
            .clone();
        socket
            .send(Response::from_ok(id, json!(null)))
            .await
            .expect("refresh response should send");
    };

    tokio::join!(did_open, client);

    assert!(backend.documents.read().await.contains_key(&uri));
}

#[tokio::test(flavor = "current_thread")]
async fn mid_run_first_pull_reclears_pushed_live_diagnostics() {
    use futures::StreamExt;

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let backend = service.inner();
    let uri = "file:///pull-race.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);
    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);

    // Park the publish loop between its push and its final pull re-check by
    // holding the lock clear_stale_diagnostics needs.
    let previous_uris_guard = backend.previous_diagnostic_uris.write().await;

    let publish_backend = backend.clone();
    let publish_task = tokio::spawn(async move {
        publish_backend
            .publish_collected_diagnostics(diags_by_file, &snapshot)
            .await;
    });

    let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
        .await
        .expect("the push must go out while the publish loop is parked")
        .expect("ClientSocket stream yields the push");
    assert_eq!(request.method(), "textDocument/publishDiagnostics");
    let params = request
        .params()
        .expect("publishDiagnostics carries params on every call");
    assert_eq!(params["uri"], json!(uri.to_string()));
    assert_eq!(params["diagnostics"].as_array().map(Vec::len), Some(1));

    // The first pull lands mid-run: the handler flips the flag and clears open
    // documents, but the push above was already emitted after that clear.
    backend.client_pulls.store(true, Ordering::SeqCst);
    drop(previous_uris_guard);

    publish_task.await.expect("publish task completes");

    let reclear = loop {
        let request = tokio::time::timeout(Duration::from_millis(500), socket.next())
            .await
            .expect("the re-clear must arrive after the mid-run pull transition")
            .expect("ClientSocket stream yields the re-clear");
        if request.method() == "textDocument/publishDiagnostics" {
            break request;
        }
    };
    let params = reclear
        .params()
        .expect("publishDiagnostics carries params on every call");
    assert_eq!(params["uri"], json!(uri.to_string()));
    assert_eq!(
        params["diagnostics"],
        json!([]),
        "a pull arriving mid-publish must re-clear the already-pushed diagnostics \
         so the push and pull namespaces do not double",
    );
    assert!(
        backend.cached_diagnostics.read().await.contains_key(&uri),
        "the pull cache must keep the diagnostics; only the push namespace is re-cleared",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn text_document_diagnostic_returns_cached_diagnostics_after_open_refresh() {
    let (mut service, _) = LspService::build(FallowLspServer::new).finish();

    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": {
                    "diagnostics": {
                        "refreshSupport": true
                    }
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

    let backend = service.inner();
    let uri = "file:///cached-after-open.ts".parse::<Uri>().unwrap();
    backend
        .cached_diagnostics
        .write()
        .await
        .insert(uri.clone(), None, vec![make_diagnostic()]);
    backend.documents.write().await.insert(
        uri.clone(),
        DocumentState::new(0, 1, "export const value = 1;".to_string()),
    );

    let diagnostics = Request::build("textDocument/diagnostic")
        .params(json!({
            "textDocument": {
                "uri": uri.to_string()
            },
            "identifier": "fallow"
        }))
        .id(2)
        .finish();
    let response = service.ready().await;
    let response = response
        .expect("service should be ready")
        .call(diagnostics)
        .await
        .expect("diagnostic request should be handled")
        .expect("diagnostic request should return a response");

    let result = response.result().expect("diagnostic response should be ok");
    assert_eq!(result["kind"], json!("full"));
    assert_eq!(result["items"].as_array().map(Vec::len), Some(1));
}

/// Write a JSON-RPC message with LSP `Content-Length` framing.
async fn write_lsp_message<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    value: &serde_json::Value,
) {
    use tokio::io::AsyncWriteExt;
    let body = serde_json::to_string(value).expect("serialize message");
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await
        .expect("write header");
    writer.write_all(body.as_bytes()).await.expect("write body");
    writer.flush().await.expect("flush");
}

/// Read one `Content-Length`-framed JSON-RPC message off the wire.
async fn read_lsp_message<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> serde_json::Value {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await.expect("read header line");
        assert_ne!(read, 0, "stream closed before a full message arrived");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            content_length = rest.trim().parse().expect("parse content-length");
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).await.expect("read body");
    serde_json::from_slice(&body).expect("parse json-rpc body")
}

/// Reply to a server-to-client request with an empty `result`.
async fn respond_ok<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, id: i64) {
    write_lsp_message(
        writer,
        &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
    )
    .await;
}

/// Drain messages until the response to `id` arrives, auto-acking any
/// server-to-client request seen along the way (e.g. `workspace/codeLens/refresh`),
/// which `tower-lsp-server` awaits a reply to before the analysis can finish.
async fn pump_to_response<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    id: i64,
) -> serde_json::Value {
    loop {
        let message = read_lsp_message(reader).await;
        let method = message.get("method").and_then(serde_json::Value::as_str);
        let message_id = message.get("id").and_then(serde_json::Value::as_i64);
        match (method, message_id) {
            (Some(_), Some(request_id)) => respond_ok(writer, request_id).await,
            (None, Some(response_id)) if response_id == id => return message,
            _ => {}
        }
    }
}

/// Drain messages until the server sends a request with `method`, auto-acking
/// every other server-to-client request. Returns the target request's `id`.
async fn pump_to_request<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    method: &str,
) -> i64 {
    loop {
        let message = read_lsp_message(reader).await;
        let msg_method = message.get("method").and_then(serde_json::Value::as_str);
        let Some(message_id) = message.get("id").and_then(serde_json::Value::as_i64) else {
            continue; // notification
        };
        if msg_method == Some(method) {
            return message_id;
        }
        if msg_method.is_some() {
            respond_ok(writer, message_id).await; // unrelated server-to-client request
        }
    }
}

// Exercises the REAL `Server::serve` loop + LSP codec over duplex byte
// streams (the stdin/stdout path), not the `ClientSocket` backend the other
// tests use. It responds to the server-to-client `workspace/diagnostic/refresh`
// request, proving the fire-and-forget refresh survives the wire round-trip
// once a client has actually pulled. Guards against the regression a codex
// smoke caught: a refresh that the backend-level tests see but that never
// reaches the real wire.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serve_emits_workspace_diagnostic_refresh_over_stdio_after_pull() {
    use tokio::io::BufReader;

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().canonicalize().expect("canonical root");
    write_inline_complexity_fixture(&root);
    // Build file URIs the cross-platform way (Windows drive letters / encoding),
    // matching how the server round-trips them via `to_file_path`.
    let root_uri = Uri::from_file_path(&root)
        .expect("root file uri")
        .to_string();
    let file_uri = Uri::from_file_path(root.join("src/index.ts"))
        .expect("file uri")
        .to_string();

    let (mut client_tx, server_rx) = tokio::io::duplex(64 * 1024);
    let (server_tx, client_rx) = tokio::io::duplex(64 * 1024);
    let mut reader = BufReader::new(client_rx);

    let (service, socket) = LspService::build(FallowLspServer::new).finish();
    let server = tokio::spawn(async move {
        Server::new(server_rx, server_tx, socket)
            .serve(service)
            .await;
    });

    let exchange = async {
        write_lsp_message(
            &mut client_tx,
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "rootUri": root_uri,
                    "capabilities": {
                        "workspace": { "diagnostics": { "refreshSupport": true } }
                    }
                }
            }),
        )
        .await;
        let init = pump_to_response(&mut reader, &mut client_tx, 1).await;
        assert!(
            init["result"]["capabilities"]["diagnosticProvider"].is_object(),
            "pull provider must be advertised to refresh-capable clients",
        );

        // Pull BEFORE `initialized` so the server registers a real pull
        // (state is already `Initialized` once the initialize response is sent).
        // The first analysis then runs pull-aware and must emit the refresh,
        // which keeps this to a single analysis and avoids racing the guard.
        write_lsp_message(
            &mut client_tx,
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/diagnostic",
                "params": {
                    "textDocument": { "uri": file_uri.clone() },
                    "identifier": "fallow"
                }
            }),
        )
        .await;
        assert_eq!(
            pump_to_response(&mut reader, &mut client_tx, 2).await["result"]["kind"],
            json!("full"),
        );

        // `initialized` alone must stay quiet; first `didOpen` triggers the
        // initial analysis. With the client already pulling, that analysis
        // must emit `workspace/diagnostic/refresh` over the real wire.
        write_lsp_message(
            &mut client_tx,
            &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        )
        .await;
        write_lsp_message(
                &mut client_tx,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didOpen",
                    "params": {
                        "textDocument": {
                            "uri": file_uri,
                            "languageId": "typescript",
                            "version": 1,
                            "text": "export function choose(value: number): string { return value > 0 ? \"yes\" : \"no\"; }\n"
                        }
                    }
                }),
            )
            .await;
        let refresh_id =
            pump_to_request(&mut reader, &mut client_tx, "workspace/diagnostic/refresh").await;
        respond_ok(&mut client_tx, refresh_id).await;
    };

    tokio::time::timeout(Duration::from_secs(30), exchange)
        .await
        .expect("server must emit workspace/diagnostic/refresh after a pull");

    drop(client_tx);
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
}

#[tokio::test(flavor = "current_thread")]
async fn stale_clearing_skips_uri_when_live_version_advanced() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///clearing.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot_v1 = snapshot_for(&uri, 1);

    let mut first_run: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    first_run.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(first_run, &snapshot_v1)
        .await;
    assert!(
        backend.cached_diagnostics.read().await.contains_key(&uri),
        "precondition: first run must seed the cache",
    );

    install_document(backend, &uri, 2, "v2").await;

    let empty: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    backend
        .publish_collected_diagnostics(empty, &snapshot_v1)
        .await;

    assert!(
        backend.cached_diagnostics.read().await.contains_key(&uri),
        "stale URI must NOT be evicted by the stale-clearing branch \
             when its live version has advanced past the snapshot"
    );
    assert!(
        backend.previous_diagnostic_uris.read().await.contains(&uri),
        "URI must remain tracked for the next-run stale-clearing pass",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn publish_inserts_skipped_uri_into_new_uris() {
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();

    let uri = "file:///tracked.ts".parse::<Uri>().unwrap();
    install_document(backend, &uri, 1, "v1").await;
    let snapshot = snapshot_for(&uri, 1);
    install_document(backend, &uri, 2, "v2").await;

    let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
    diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
    backend
        .publish_collected_diagnostics(diags_by_file, &snapshot)
        .await;

    assert!(
        backend.previous_diagnostic_uris.read().await.contains(&uri),
        "skipped stale URI must still be tracked in previous_diagnostic_uris",
    );
}

fn muted_analysis_output(source: &Path) -> BlockingAnalysisOutput {
    let results = AnalysisResults {
        unused_files: vec![UnusedFileFinding::with_actions(UnusedFile {
            path: source.to_path_buf(),
        })],
        unused_exports: vec![UnusedExportFinding::with_actions(UnusedExport {
            path: source.to_path_buf(),
            export_name: "unused".to_string(),
            is_type_only: false,
            line: 1,
            col: 13,
            span_start: 13,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        })],
        ..AnalysisResults::default()
    };
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![CloneInstance {
                is_symlink: false,
                file: source.to_path_buf(),
                start_line: 2,
                end_line: 2,
                start_col: 0,
                end_col: 27,
                fragment: "export const duplicate = 2;".to_string(),
                added: None,
            }],
            token_count: 5,
            line_count: 1,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        stats: DuplicationStats {
            clone_groups: 1,
            clone_instances: 1,
            ..DuplicationStats::default()
        },
        ..DuplicationReport::default()
    };
    BlockingAnalysisOutput {
        analysis: EditorAnalysisOutput::new(results, duplication),
        inline_complexity: Vec::new(),
        config_messages: Vec::new(),
        unmatched_config_patterns: Vec::new(),
        changed_message: None,
        applied_changed_since: None,
        changed_since_scope: None,
        package_scopes: Vec::new(),
        parse_work: analysis::RunParseWork::default(),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn initialization_mutes_the_same_diagnostics_for_push_and_pull() {
    use futures::StreamExt;

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "initializationOptions": {
                "issueTypes": {
                    "unused-exports": false,
                    "unused-files": true
                },
                "mutedCategories": [
                    "code-duplication",
                    "Code-Duplication",
                    "future-diagnostic",
                    7
                ]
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

    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonicalize_for_lsp(dir.path());
    let source = root.join("muted.ts");
    std::fs::write(
        &source,
        "export const unused = 1;\nexport const duplicate = 2;\n",
    )
    .expect("write source");
    let uri = Uri::from_file_path(&source).expect("source URI");
    let backend = service.inner();
    assert_eq!(
        *backend.disabled_diagnostic_codes.read().await,
        FxHashSet::from_iter(["code-duplication".to_string(), "unused-export".to_string()]),
    );

    let receive_protocol_output = async {
        let mut pushed = None;
        loop {
            let message = tokio::time::timeout(Duration::from_millis(500), socket.next())
                .await
                .expect("protocol output must arrive")
                .expect("client socket must stay open");
            match message.method() {
                "textDocument/publishDiagnostics" => pushed = Some(message),
                "fallow/analysisComplete" => break (pushed, message),
                _ => {}
            }
        }
    };
    let output = muted_analysis_output(&source);
    let version_snapshot = VersionSnapshot::default();
    let apply = backend.apply_analysis_output(output, &root, &version_snapshot);
    let ((), (pushed, completion)) = tokio::join!(apply, receive_protocol_output);

    let cached = backend.cached_diagnostics.read().await;
    assert_eq!(cached[&uri].len(), 1);
    assert!(matches!(
        cached[&uri][0].code.as_ref(),
        Some(NumberOrString::String(code)) if code == "unused-file"
    ));
    drop(cached);

    let pushed = pushed.expect("publishDiagnostics must precede analysisComplete");
    let params = pushed.params().expect("publishDiagnostics params");
    assert_eq!(params["diagnostics"].as_array().map(Vec::len), Some(1));
    assert_eq!(params["diagnostics"][0]["code"], "unused-file");
    let completion = completion.params().expect("analysisComplete params");
    assert_eq!(completion["unusedFiles"], 1);
    assert_eq!(completion["unusedExports"], 1);
    assert_eq!(completion["cloneGroups"], 1);

    let pull = Request::build("textDocument/diagnostic")
        .params(json!({
            "textDocument": { "uri": uri.to_string() },
            "identifier": "fallow"
        }))
        .id(2)
        .finish();
    let response = service
        .ready()
        .await
        .expect("service ready")
        .call(pull)
        .await
        .expect("diagnostic request")
        .expect("diagnostic response");
    let result = response.result().expect("pull result");
    assert_eq!(result["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["items"][0]["code"], "unused-file");
}

// -------------------------------------------------------------------------
// config_load_error_detail
// -------------------------------------------------------------------------

#[test]
fn config_load_error_detail_with_explicit_config_path() {
    let root = Path::new("/workspace/my-project");
    let config = Path::new("/workspace/my-project/fallow.json");
    let msg = config_load_error_detail(root, Some(config), "file not found");
    assert!(
        msg.contains("fallow.configPath"),
        "explicit config errors must mention fallow.configPath"
    );
    assert!(
        msg.contains("fallow.json"),
        "message must include the config path"
    );
    assert!(
        msg.contains("file not found"),
        "message must include the original error"
    );
    assert!(
        msg.contains("existing diagnostics remain unchanged"),
        "explicit-config failure must explain that the failed refresh preserves diagnostics"
    );
}

#[test]
fn config_load_error_detail_without_explicit_config_path() {
    let root = Path::new("/workspace/my-project");
    let msg = config_load_error_detail(root, None, "parse error");
    assert!(
        !msg.contains("fallow.configPath"),
        "implicit config errors must not mention fallow.configPath"
    );
    assert!(
        msg.contains("config error for"),
        "implicit config error must use the plain config-error prefix"
    );
    assert!(
        msg.contains("parse error"),
        "message must include the original error"
    );
}

// -------------------------------------------------------------------------
// filter_disabled_diagnostics
// -------------------------------------------------------------------------

fn make_diagnostic_with_code(code: &str) -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 5,
            },
        },
        code: Some(NumberOrString::String(code.to_string())),
        source: Some("fallow".to_string()),
        message: format!("Issue: {code}"),
        ..Default::default()
    }
}

fn make_diagnostic_with_numeric_code(code: i32) -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 5,
            },
        },
        code: Some(NumberOrString::Number(code)),
        source: Some("fallow".to_string()),
        message: "numeric code diagnostic".to_string(),
        ..Default::default()
    }
}

fn make_diagnostic_no_code() -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 5,
            },
        },
        code: None,
        source: Some("fallow".to_string()),
        message: "no code diagnostic".to_string(),
        ..Default::default()
    }
}

#[test]
fn filter_disabled_diagnostics_empty_disabled_set_passes_all() {
    let diags = vec![
        make_diagnostic_with_code("unused-export"),
        make_diagnostic_with_code("unused-file"),
    ];
    let disabled: FxHashSet<String> = FxHashSet::default();
    let result = filter_disabled_diagnostics(diags, &disabled);
    assert_eq!(
        result.len(),
        2,
        "empty disabled set must pass every diagnostic through"
    );
}

#[test]
fn filter_disabled_diagnostics_removes_matching_string_code() {
    let diags = vec![
        make_diagnostic_with_code("unused-export"),
        make_diagnostic_with_code("unused-file"),
    ];
    let disabled: FxHashSet<String> = std::iter::once("unused-export".to_string()).collect();
    let result = filter_disabled_diagnostics(diags, &disabled);
    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0]
            .code
            .as_ref()
            .and_then(|c| if let NumberOrString::String(s) = c {
                Some(s.as_str())
            } else {
                None
            }),
        Some("unused-file"),
        "only the non-disabled diagnostic must survive"
    );
}

#[test]
fn filter_disabled_diagnostics_keeps_numeric_codes_always() {
    let diags = vec![make_diagnostic_with_numeric_code(1001)];
    let disabled: FxHashSet<String> = std::iter::once("1001".to_string()).collect();
    let result = filter_disabled_diagnostics(diags, &disabled);
    assert_eq!(
        result.len(),
        1,
        "numeric-code diagnostics must never be filtered by string-keyed disabled set"
    );
}

#[test]
fn filter_disabled_diagnostics_keeps_codeless_diagnostics() {
    let diags = vec![make_diagnostic_no_code()];
    let disabled: FxHashSet<String> = std::iter::once("unused-export".to_string()).collect();
    let result = filter_disabled_diagnostics(diags, &disabled);
    assert_eq!(
        result.len(),
        1,
        "diagnostics without a code must always pass through"
    );
}

#[test]
fn filter_disabled_diagnostics_removes_all_disabled() {
    let diags = vec![
        make_diagnostic_with_code("unused-export"),
        make_diagnostic_with_code("unused-file"),
        make_diagnostic_with_code("circular-dependency"),
    ];
    let disabled: FxHashSet<String> = [
        "unused-export".to_string(),
        "unused-file".to_string(),
        "circular-dependency".to_string(),
    ]
    .into_iter()
    .collect();
    let result = filter_disabled_diagnostics(diags, &disabled);
    assert!(
        result.is_empty(),
        "all diagnostics disabled must yield an empty result"
    );
}

// -------------------------------------------------------------------------
// uri_is_stale
// -------------------------------------------------------------------------

fn make_doc(version: i32, text: &str) -> DocumentState {
    DocumentState::new(0, version, text.to_string())
}

fn clean_snapshot(uri: &Uri, version: i32) -> VersionSnapshot {
    std::iter::once((
        uri.clone(),
        DocumentSnapshot {
            open_generation: 0,
            version,
            matches_disk: true,
        },
    ))
    .collect()
}

fn dirty_snapshot(uri: &Uri, version: i32) -> VersionSnapshot {
    std::iter::once((
        uri.clone(),
        DocumentSnapshot {
            open_generation: 0,
            version,
            matches_disk: false,
        },
    ))
    .collect()
}

#[test]
fn uri_is_stale_same_version_and_clean_snapshot_is_not_stale() {
    let uri: Uri = "file:///a.ts".parse().unwrap();
    let snapshot = clean_snapshot(&uri, 5);
    let mut live: FxHashMap<Uri, DocumentState> = FxHashMap::default();
    live.insert(uri.clone(), make_doc(5, "content"));

    assert!(
        !uri_is_stale(&uri, &snapshot, &live),
        "same version + clean snapshot = not stale"
    );
}

#[test]
fn uri_is_stale_advanced_version_is_stale() {
    let uri: Uri = "file:///a.ts".parse().unwrap();
    let snapshot = clean_snapshot(&uri, 3);
    let mut live: FxHashMap<Uri, DocumentState> = FxHashMap::default();
    live.insert(uri.clone(), make_doc(4, "edited"));

    assert!(
        uri_is_stale(&uri, &snapshot, &live),
        "live version > snapshot version is stale (user edited mid-run)"
    );
}

#[test]
fn uri_is_stale_closed_mid_run_is_stale() {
    let uri: Uri = "file:///closed.ts".parse().unwrap();
    let snapshot = clean_snapshot(&uri, 1);
    let live: FxHashMap<Uri, DocumentState> = FxHashMap::default();

    assert!(
        uri_is_stale(&uri, &snapshot, &live),
        "URI in snapshot but absent from live documents is stale (closed mid-run)"
    );
}

#[test]
fn uri_is_stale_absent_from_both_is_not_stale() {
    let uri: Uri = "file:///package.json".parse().unwrap();
    let snapshot: VersionSnapshot = FxHashMap::default();
    let live: FxHashMap<Uri, DocumentState> = FxHashMap::default();

    assert!(
        !uri_is_stale(&uri, &snapshot, &live),
        "URI absent from both snapshot and live (e.g. package.json) must not be stale"
    );
}

#[test]
fn uri_is_stale_reopened_document_at_the_snapshot_version_is_stale() {
    let uri: Uri = "file:///reopened.ts".parse().unwrap();
    let snapshot = clean_snapshot(&uri, 2);
    let mut reopened = make_doc(2, "edited after reopen");
    reopened.open_generation = 1;
    let live: FxHashMap<Uri, DocumentState> = std::iter::once((uri.clone(), reopened)).collect();

    assert!(
        uri_is_stale(&uri, &snapshot, &live),
        "a buffer from a later open must not match the snapshot by version alone",
    );
}

#[test]
fn uri_is_stale_dirty_snapshot_is_stale() {
    let uri: Uri = "file:///dirty.ts".parse().unwrap();
    let snapshot = dirty_snapshot(&uri, 1);
    let mut live: FxHashMap<Uri, DocumentState> = FxHashMap::default();
    live.insert(uri.clone(), make_doc(1, "buffer content"));

    assert!(
        uri_is_stale(&uri, &snapshot, &live),
        "snapshot with matches_disk=false must be treated as stale"
    );
}

// -------------------------------------------------------------------------
// LspDuplicationOptions::inputs edge cases
// -------------------------------------------------------------------------

#[test]
fn lsp_duplication_options_min_occurrences_below_2_defers_to_config() {
    // The LSP clamps min_occurrences to >= 2; a value of 1 is nonsensical
    // for clone detection and must fall back to the project config value.
    let project = DuplicatesConfig {
        min_occurrences: 3,
        ..DuplicatesConfig::default()
    };
    let options = LspDuplicationOptions {
        min_occurrences: Some(1),
        ..LspDuplicationOptions::default()
    };

    let merged = project.merged(&options.inputs());
    assert_eq!(
        merged.min_occurrences, 3,
        "min_occurrences < 2 from LSP options must defer to the project config value"
    );
}

#[test]
fn lsp_duplication_options_all_none_preserves_project_config() {
    let project = DuplicatesConfig {
        mode: DetectionMode::Semantic,
        near: true,
        min_tokens: 99,
        min_lines: 7,
        min_occurrences: 4,
        threshold: 5.5,
        skip_local: true,
        cross_language: true,
        ignore_imports: true,
        ignore_symlinks: true,
        ..DuplicatesConfig::default()
    };
    let options = LspDuplicationOptions::default(); // all None

    let merged = project.merged(&options.inputs());
    assert_eq!(merged.mode, DetectionMode::Semantic);
    assert!(merged.near);
    assert_eq!(merged.min_tokens, 99);
    assert_eq!(merged.min_lines, 7);
    assert_eq!(merged.min_occurrences, 4);
    assert!((merged.threshold - 5.5).abs() < f64::EPSILON);
    assert!(merged.skip_local);
    assert!(merged.cross_language);
    assert!(merged.ignore_imports);
    assert!(merged.ignore_symlinks);
}

#[test]
fn lsp_duplication_ignore_symlinks_false_overrides_project_config() {
    let project = DuplicatesConfig {
        ignore_symlinks: true,
        ..DuplicatesConfig::default()
    };
    let options = LspDuplicationOptions {
        ignore_symlinks: Some(false),
        ..LspDuplicationOptions::default()
    };

    assert!(!project.merged(&options.inputs()).ignore_symlinks);
}

// -------------------------------------------------------------------------
// initialization_duplication_options edge cases
// -------------------------------------------------------------------------

#[test]
fn initialization_duplication_options_returns_none_for_absent_key() {
    let opts = serde_json::json!({});
    assert!(
        parse_initialization_options(Some(&opts))
            .duplication
            .is_none(),
        "missing 'duplication' key must yield None"
    );
}

#[test]
fn initialization_duplication_options_returns_default_for_empty_object() {
    let opts = serde_json::json!({ "duplication": {} });
    let parsed = parse_initialization_options(Some(&opts))
        .duplication
        .expect("empty duplication object must deserialize to default LspDuplicationOptions");
    assert_eq!(parsed, LspDuplicationOptions::default());
}

#[test]
fn initialization_duplication_options_partial_fields_are_none_when_absent() {
    let opts = serde_json::json!({ "duplication": { "minTokens": 32 } });
    let parsed = parse_initialization_options(Some(&opts))
        .duplication
        .expect("partial duplication object must deserialize");
    assert_eq!(parsed.min_tokens, Some(32));
    assert!(parsed.mode.is_none(), "unset 'mode' field must remain None");
    assert!(
        parsed.threshold.is_none(),
        "unset 'threshold' field must remain None"
    );
}

// -------------------------------------------------------------------------
// inline_complexity_enabled false path
// -------------------------------------------------------------------------

#[tokio::test(flavor = "current_thread")]
async fn initialize_applies_health_options_to_server_state() {
    for (options, enabled) in [
        (None, false),
        (Some(json!({})), false),
        (
            Some(json!({ "health": { "inlineComplexity": true } })),
            true,
        ),
        (
            Some(json!({ "health": { "inlineComplexity": false } })),
            false,
        ),
        (
            Some(json!({ "health": { "inlineComplexity": "yes" } })),
            false,
        ),
        (Some(json!({ "health": true })), false),
        (Some(json!({ "otherKey": true })), false),
    ] {
        let (mut service, _) = LspService::build(FallowLspServer::new).finish();
        let request = Request::build("initialize")
            .params(json!({ "capabilities": {}, "initializationOptions": options }))
            .id(1)
            .finish();
        let response = service
            .ready()
            .await
            .expect("ready")
            .call(request)
            .await
            .expect("initialize handled")
            .expect("response");
        assert!(response.is_ok(), "{options:?}");
        assert_eq!(
            *service.inner().inline_complexity_enabled.read().await,
            enabled,
            "{options:?}"
        );
    }
}

/// Write a project whose `.fallowrc.json` turns `unused-exports` and
/// `private-type-leaks` off for `src/ui/**` while both rules stay on
/// everywhere else. Both leaf modules are reachable from the entry point, so
/// each one carries an unused export plus a private type leak before rule
/// severities are applied.
fn write_override_rules_project(root: &Path) {
    std::fs::create_dir_all(root.join("src/ui")).expect("create ui dir");
    std::fs::create_dir_all(root.join("src/lib")).expect("create lib dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-override-rules","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
  "rules": { "unused-exports": "warn", "private-type-leaks": "warn" },
  "overrides": [
    {
      "files": ["src/ui/**"],
      "rules": { "unused-exports": "off", "private-type-leaks": "off" }
    }
  ]
}"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("src/index.ts"),
        "import { kitUsed } from './ui/kit';\nimport { libUsed } from './lib/util';\n\nexport const app = `${kitUsed}${libUsed}`;\n",
    )
    .expect("write index");
    std::fs::write(
        root.join("src/ui/kit.ts"),
        "type Props = { label: string };\n\nexport const kitUsed = 'kit';\n\nexport const Unused = (props: Props) => props.label;\n",
    )
    .expect("write kit");
    std::fs::write(
        root.join("src/lib/util.ts"),
        "type Internal = { id: string };\n\nexport const libUsed = 'lib';\n\nexport const alsoUnused = (value: Internal) => value.id;\n",
    )
    .expect("write util");
}

#[test]
fn analyze_project_root_honors_per_path_rule_overrides() {
    // Inline diagnostics must agree with `fallow dead-code` on per-path rule
    // severity: a file matching `overrides[].files` with a rule set to "off"
    // gets no squiggle for that rule, while files outside the override keep
    // theirs (issue #2621).
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_override_rules_project(root);

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    let diagnostics = crate::diagnostics::build_diagnostics(
        crate::diagnostics::DiagnosticInput::new(&results, &duplication, root),
    );
    let codes_for = |suffix: &str| -> Vec<String> {
        let mut codes = diagnostics
            .iter()
            .filter(|(uri, _)| uri.to_string().ends_with(suffix))
            .flat_map(|(_, published)| published.iter())
            .filter_map(|diagnostic| match diagnostic.code.as_ref() {
                Some(NumberOrString::String(code)) => Some(code.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        codes.sort();
        codes
    };

    let overridden = codes_for("/src/ui/kit.ts");
    assert!(
        !overridden
            .iter()
            .any(|code| code == "unused-export" || code == "private-type-leak"),
        "an overridden path must not publish rules the project config turns off: {overridden:?}"
    );

    let unaffected = codes_for("/src/lib/util.ts");
    assert!(
        unaffected.iter().any(|code| code == "unused-export"),
        "paths outside the override keep their unused-export diagnostic: {unaffected:?}"
    );
    assert!(
        unaffected.iter().any(|code| code == "private-type-leak"),
        "paths outside the override keep their private-type-leak diagnostic: {unaffected:?}"
    );
}

/// Drain server-to-client traffic until a `publishDiagnostics` notification for
/// `uri` carries (or no longer carries) an `unused-export` diagnostic. Returns
/// `false` when the stream ends or goes quiet first.
async fn wait_for_unused_export_diagnostic(
    socket: &mut tower_lsp_server::ClientSocket,
    uri: &str,
    expected: bool,
) -> bool {
    use futures::StreamExt;

    loop {
        let Ok(next) = tokio::time::timeout(Duration::from_secs(20), socket.next()).await else {
            return false;
        };
        let Some(message) = next else {
            return false;
        };
        if message.method() != "textDocument/publishDiagnostics" {
            continue;
        }
        let Some(params) = message.params() else {
            continue;
        };
        if params["uri"] != json!(uri) {
            continue;
        }
        let reported = params["diagnostics"].as_array().is_some_and(|diagnostics| {
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["code"] == json!("unused-export"))
        });
        if reported == expected {
            return true;
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn config_change_through_watched_files_republishes_diagnostics() {
    use futures::{SinkExt, StreamExt};
    use tower_lsp_server::jsonrpc::Response;

    let dir = tempfile::tempdir().expect("temp dir");
    let root = canonicalize_for_lsp(dir.path());
    std::fs::create_dir_all(root.join("src/ui")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"lsp-config-watch","private":true,"main":"src/index.ts"}"#,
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
    std::fs::write(&config, r#"{"rules":{"unused-exports":"warn"}}"#).expect("write config");

    let source_uri = Uri::from_file_path(&source).expect("source file URI");
    let config_uri = Uri::from_file_path(&config).expect("config file URI");
    let source_uri_text = source_uri.to_string();

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
    // Diagnostics only reach the client after the initialize handshake; log
    // messages do not, so a server set up by hand looks alive while every
    // publish is dropped. The client declares dynamic watched-file
    // registration, the capability an editor-agnostic client relies on.
    let initialize = Request::build("initialize")
        .params(json!({
            "capabilities": {
                "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": true } }
            },
            "rootUri": Uri::from_file_path(&root).expect("root URI").to_string(),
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

    // A client that registers no watcher of its own only reports the files this
    // registration names, so the patterns are read off the wire instead of from
    // the helper that builds them.
    let registered = async {
        loop {
            let request = tokio::time::timeout(Duration::from_secs(20), socket.next())
                .await
                .expect("the watched-file registration must arrive within timeout")
                .expect("ClientSocket stream ended before client/registerCapability");
            if request.method() != "client/registerCapability" {
                continue;
            }
            let id = request
                .id()
                .expect("registerCapability is a request")
                .clone();
            let params = request.params().cloned().unwrap_or_default();
            socket
                .send(Response::from_ok(id, json!(null)))
                .await
                .expect("registration response should send");
            break params;
        }
    };
    let ((), registration_params) =
        tokio::join!(backend.initialized(InitializedParams {}), registered);

    let registered_globs: Vec<String> = registration_params["registrations"]
        .as_array()
        .expect("registration params carry registrations")
        .iter()
        .filter(|registration| registration["method"] == json!("workspace/didChangeWatchedFiles"))
        .filter_map(|registration| registration["registerOptions"]["watchers"].as_array())
        .flatten()
        .filter_map(|watcher| watcher["globPattern"].as_str().map(str::to_string))
        .collect();
    for name in fallow_config::CONFIG_FILE_NAMES {
        let expected = format!("**/{name}");
        assert!(
            registered_globs.contains(&expected),
            "{name} is a config file the loader reads, so the client must be asked to watch {expected}: {registered_globs:?}"
        );
    }

    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(source_uri),
            text: None,
        })
        .await;
    assert!(
        wait_for_unused_export_diagnostic(&mut socket, &source_uri_text, true).await,
        "the first analysis must report the unused export before the override lands",
    );

    std::fs::write(
        &config,
        r#"{"rules":{"unused-exports":"warn"},"overrides":[{"files":["src/ui/**"],"rules":{"unused-exports":"off"}}]}"#,
    )
    .expect("rewrite config");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(config_uri, FileChangeType::CHANGED)],
        })
        .await;

    assert!(
        wait_for_unused_export_diagnostic(&mut socket, &source_uri_text, false).await,
        "a watched config change must re-publish diagnostics without the overridden finding",
    );
}

/// Collect the server-to-client messages until the stream is quiet, as
/// `(method, params)` pairs.
async fn drain_client_messages(
    socket: &mut tower_lsp_server::ClientSocket,
) -> Vec<(String, serde_json::Value)> {
    use futures::StreamExt;

    let mut messages = Vec::new();
    while let Ok(Some(message)) =
        tokio::time::timeout(Duration::from_millis(100), socket.next()).await
    {
        messages.push((
            message.method().to_string(),
            message.params().cloned().unwrap_or_default(),
        ));
    }
    messages
}

fn count_method(messages: &[(String, serde_json::Value)], method: &str) -> usize {
    messages.iter().filter(|(name, _)| name == method).count()
}

async fn initialized_backend(
    capabilities: serde_json::Value,
) -> (LspService<FallowLspServer>, tower_lsp_server::ClientSocket) {
    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let initialize = Request::build("initialize")
        .params(json!({ "capabilities": capabilities }))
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
async fn unchanged_diagnostics_are_not_published_again() {
    let (service, mut socket) = initialized_backend(json!({})).await;
    let backend = service.inner();
    let uri = "file:///unchanged.ts".parse::<Uri>().unwrap();
    let run = || {
        let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
        diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
        diags_by_file
    };

    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    let first = drain_client_messages(&mut socket).await;
    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    let second = drain_client_messages(&mut socket).await;

    assert_eq!(count_method(&first, "textDocument/publishDiagnostics"), 1);
    assert_eq!(
        count_method(&second, "textDocument/publishDiagnostics"),
        0,
        "a run with the same diagnostics and version must not publish again",
    );
    assert!(backend.cached_diagnostics.read().await.contains_key(&uri));
}

#[tokio::test(flavor = "current_thread")]
async fn same_diagnostics_publish_again_for_a_new_document_version() {
    let (service, mut socket) = initialized_backend(json!({})).await;
    let backend = service.inner();
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("versioned.ts");
    std::fs::write(&path, "v1").expect("write source");
    let uri = Uri::from_file_path(&path).expect("source file URI");
    let run = || {
        let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
        diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
        diags_by_file
    };

    install_document(backend, &uri, 1, "v1").await;
    backend
        .publish_collected_diagnostics(run(), &snapshot_for(&uri, 1))
        .await;
    let first = drain_client_messages(&mut socket).await;
    install_document(backend, &uri, 2, "v1").await;
    backend
        .publish_collected_diagnostics(run(), &snapshot_for(&uri, 2))
        .await;
    let second = drain_client_messages(&mut socket).await;

    assert_eq!(count_method(&first, "textDocument/publishDiagnostics"), 1);
    let versions: Vec<&serde_json::Value> = second
        .iter()
        .filter(|(method, _)| method == "textDocument/publishDiagnostics")
        .map(|(_, params)| &params["version"])
        .collect();
    assert_eq!(
        versions,
        vec![&json!(2)],
        "a new document version must publish even when the diagnostics are equal",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn pull_refresh_is_skipped_when_no_diagnostics_changed() {
    let (service, mut socket) = initialized_backend(json!({
        "workspace": { "diagnostics": { "refreshSupport": true } }
    }))
    .await;
    let backend = service.inner();
    backend.client_pulls.store(true, Ordering::SeqCst);
    let uri = "file:///pulled.ts".parse::<Uri>().unwrap();
    let run = || {
        let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
        diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
        diags_by_file
    };

    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    let first = drain_client_messages(&mut socket).await;
    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    let second = drain_client_messages(&mut socket).await;

    assert_eq!(count_method(&first, "workspace/diagnostic/refresh"), 1);
    assert_eq!(
        count_method(&second, "workspace/diagnostic/refresh"),
        0,
        "a run that changed nothing must not ask a pull client to pull again",
    );
}

fn pushed_finding_counts(messages: &[(String, serde_json::Value)], uri: &Uri) -> Vec<usize> {
    messages
        .iter()
        .filter(|(method, params)| {
            method == "textDocument/publishDiagnostics" && params["uri"] == json!(uri.to_string())
        })
        .map(|(_, params)| params["diagnostics"].as_array().map_or(0, Vec::len))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn pull_client_gets_diagnostics_pushed_again_after_open_and_close() {
    use futures::StreamExt;

    let (service, mut socket) = initialized_backend(json!({
        "workspace": { "diagnostics": { "refreshSupport": true } }
    }))
    .await;
    let backend = service.inner();
    backend.client_pulls.store(true, Ordering::SeqCst);
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    // Read the client socket in the background: each server message waits
    // for the client to take it.
    let received = Arc::new(StdMutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    tokio::spawn(async move {
        while let Some(message) = socket.next().await {
            sink.lock().unwrap().push((
                message.method().to_string(),
                message.params().cloned().unwrap_or_default(),
            ));
        }
    });
    let uri = "file:///opened-then-closed.ts".parse::<Uri>().unwrap();
    let run = || {
        let mut diags_by_file: FxHashMap<Uri, Vec<Diagnostic>> = FxHashMap::default();
        diags_by_file.insert(uri.clone(), vec![make_diagnostic()]);
        diags_by_file
    };

    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    open_document(backend, &uri, 1, "export const value = 1;").await;
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
        })
        .await;
    backend
        .publish_collected_diagnostics(run(), &VersionSnapshot::default())
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let messages = received.lock().unwrap().clone();

    assert_eq!(
        pushed_finding_counts(&messages, &uri),
        vec![1, 0, 1],
        "didOpen clears the push namespace, so a closed file must get its findings pushed again",
    );
}

fn write_open_document_fixture(root: &Path, name: &str, text: &str) -> Uri {
    let path = root.join(name);
    std::fs::write(&path, text).expect("write source");
    Uri::from_file_path(&path).expect("source file URI")
}

async fn open_document(backend: &FallowLspServer, uri: &Uri, version: i32, text: &str) {
    backend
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

async fn save_document(backend: &FallowLspServer, uri: &Uri) {
    backend
        .did_save(DidSaveTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
            text: None,
        })
        .await;
}

async fn pending_disk_reads(backend: &FallowLspServer) -> usize {
    partition_document_snapshot(&*backend.documents.read().await)
        .1
        .len()
}

#[tokio::test(flavor = "current_thread")]
async fn saved_documents_need_no_disk_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let first = write_open_document_fixture(dir.path(), "first.ts", "export const a = 1;\n");
    let second = write_open_document_fixture(dir.path(), "second.ts", "export const b = 1;\n");
    open_document(backend, &first, 1, "export const a = 1;\n").await;
    open_document(backend, &second, 1, "export const b = 1;\n").await;
    assert_eq!(
        pending_disk_reads(backend).await,
        2,
        "an opened buffer is not proven clean"
    );

    for uri in [&first, &second] {
        save_document(backend, uri).await;
    }

    assert_eq!(
        pending_disk_reads(backend).await,
        0,
        "a saved buffer equals the file on disk, so a run reads no file for it",
    );
    let snapshot = backend.snapshot_document_versions().await;
    assert!(snapshot.values().all(|state| state.matches_disk));
}

#[tokio::test(flavor = "current_thread")]
async fn edit_or_watched_change_after_save_needs_a_disk_read_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let edited = write_open_document_fixture(dir.path(), "edited.ts", "export const a = 1;\n");
    let touched = write_open_document_fixture(dir.path(), "touched.ts", "export const b = 1;\n");
    open_document(backend, &edited, 1, "export const a = 1;\n").await;
    open_document(backend, &touched, 1, "export const b = 1;\n").await;
    save_document(backend, &edited).await;
    save_document(backend, &touched).await;

    backend
        .did_change(DidChangeTextDocumentParams {
            text_document: VersionedTextDocumentIdentifier::new(edited.clone(), 2),
            content_changes: vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: "export const a = 2;\n".to_string(),
            }],
        })
        .await;
    write_open_document_fixture(dir.path(), "touched.ts", "export const b = 2;\n");
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(touched.clone(), FileChangeType::CHANGED)],
        })
        .await;

    assert_eq!(pending_disk_reads(backend).await, 2);
    let snapshot = backend.snapshot_document_versions().await;
    assert!(
        !snapshot[&edited].matches_disk,
        "the edited buffer differs from disk"
    );
    assert!(
        !snapshot[&touched].matches_disk,
        "another tool changed the file under the buffer",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn watched_event_without_a_content_change_keeps_the_saved_buffer_proven() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let touched = write_open_document_fixture(dir.path(), "touched.ts", "export const b = 1;\n");
    open_document(backend, &touched, 1, "export const b = 1;\n").await;
    save_document(backend, &touched).await;
    backend
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(touched.clone(), FileChangeType::CHANGED)],
        })
        .await;

    assert_eq!(pending_disk_reads(backend).await, 0);
    assert!(backend.snapshot_document_versions().await[&touched].matches_disk);
}

#[tokio::test(flavor = "current_thread")]
async fn a_confirmed_disk_match_is_not_read_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let uri = write_open_document_fixture(dir.path(), "opened.ts", "export const a = 1;\n");
    open_document(backend, &uri, 1, "export const a = 1;\n").await;

    let first = backend.snapshot_document_versions().await;
    assert!(first[&uri].matches_disk);

    assert_eq!(
        pending_disk_reads(backend).await,
        0,
        "one read that confirms the match is enough for this document version",
    );
}

#[tokio::test(flavor = "current_thread")]
async fn watched_change_after_the_disk_reads_keeps_the_buffer_unproven() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let uri = write_open_document_fixture(dir.path(), "watched.ts", "export const a = 1;\n");
    open_document(backend, &uri, 1, "export const a = 1;\n").await;

    let (mut snapshot, checks, generation) = backend.partition_documents().await;
    let checked = document_state::check_disk(checks);
    // The watched-file handler clears the flag before the run takes the
    // documents lock to record its reads, which are now older than the disk.
    backend
        .mark_documents_changed_on_disk(std::iter::once(&uri))
        .await;
    backend
        .remember_disk_matches(checked, generation, &mut snapshot)
        .await;

    assert!(
        !backend.documents.read().await[&uri].known_clean,
        "a read older than a watched-file event must not mark the buffer clean",
    );
    assert_eq!(pending_disk_reads(backend).await, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn disk_read_of_a_closed_buffer_does_not_mark_its_reopen_clean() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    backend
        .startup_analysis_started
        .store(true, Ordering::SeqCst);
    let uri = write_open_document_fixture(dir.path(), "reopened.ts", "export const a = 1;\n");
    open_document(backend, &uri, 1, "export const a = 1;\n").await;

    let (mut snapshot, checks, generation) = backend.partition_documents().await;
    let checked = document_state::check_disk(checks);
    backend
        .did_close(DidCloseTextDocumentParams {
            text_document: TextDocumentIdentifier::new(uri.clone()),
        })
        .await;
    open_document(backend, &uri, 1, "export const edited = 2;\n").await;
    backend
        .remember_disk_matches(checked, generation, &mut snapshot)
        .await;

    assert!(
        !backend.documents.read().await[&uri].known_clean,
        "a disk match of the closed buffer must not mark the reopened buffer clean",
    );
}

const RUNNER_RELEASE_LIMIT: Duration = Duration::from_secs(5);

/// An analysis runner that each test step starts and releases by hand. It
/// checks the run token after the release, the way the engine checks it at a
/// stage boundary.
struct GatedRunner {
    started: tokio::sync::mpsc::UnboundedSender<fallow_api::TypeAwareFileChanges>,
    release: StdMutex<std::sync::mpsc::Receiver<()>>,
    reached_analyze: std::sync::atomic::AtomicUsize,
    source: PathBuf,
}

struct GatedServer {
    service: LspService<FallowLspServer>,
    gate: Arc<GatedRunner>,
    started: tokio::sync::mpsc::UnboundedReceiver<fallow_api::TypeAwareFileChanges>,
    release: std::sync::mpsc::Sender<()>,
    publishes: Arc<std::sync::atomic::AtomicUsize>,
    _dir: tempfile::TempDir,
    source: PathBuf,
}

impl GatedServer {
    async fn new() -> Self {
        use futures::StreamExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().canonicalize().expect("canonical root");
        let source = write_startup_analysis_fixture(&root);
        let (started_tx, started) = tokio::sync::mpsc::unbounded_channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let gate = Arc::new(GatedRunner {
            started: started_tx,
            release: StdMutex::new(release_rx),
            reached_analyze: std::sync::atomic::AtomicUsize::new(0),
            source: source.clone(),
        });
        let runner_gate = Arc::clone(&gate);
        let (mut service, mut socket) = LspService::build(move |client| {
            let mut server = FallowLspServer::new(client);
            let gate = Arc::clone(&runner_gate);
            server.analysis_runner = Arc::new(move |input: &BlockingAnalysisInput| {
                let _ = gate.started.send(input.type_aware_changes.clone());
                // A real-time limit: a test that never releases this run
                // fails on its assertions instead of hanging, because the
                // paused clock does not advance while this blocking call runs.
                let _ = gate
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(RUNNER_RELEASE_LIMIT);
                if input.run_cancellation.load(Ordering::SeqCst) {
                    return Err(analysis::ProjectAnalysisError::cancelled(&input.root));
                }
                gate.reached_analyze.fetch_add(1, Ordering::SeqCst);
                Ok(muted_analysis_output(&gate.source))
            });
            server
        })
        .finish();
        // The client drops server messages until the server is initialized.
        let initialize = Request::build("initialize")
            .params(json!({ "capabilities": {} }))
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
        *service.inner().root.write().await = Some(root);
        let publishes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&publishes);
        tokio::spawn(async move {
            while let Some(message) = socket.next().await {
                if message.method() == "textDocument/publishDiagnostics" {
                    counter.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        Self {
            service,
            gate,
            started,
            release,
            publishes,
            _dir: dir,
            source,
        }
    }

    fn backend(&self) -> &FallowLspServer {
        self.service.inner()
    }

    async fn save(&self) {
        self.backend()
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier::new(
                    Uri::from_file_path(&self.source).expect("source file URI"),
                ),
                text: None,
            })
            .await;
    }

    /// Wait for the next run to reach the runner. Returns its type-aware
    /// changes.
    async fn next_run(&mut self) -> fallow_api::TypeAwareFileChanges {
        tokio::time::timeout(Duration::from_secs(30), self.started.recv())
            .await
            .expect("a run must start")
            .expect("runner channel open")
    }

    fn release_run(&self) {
        self.release.send(()).expect("runner waits for release");
    }

    async fn wait_for_completed_epoch(&self, epoch: u64) {
        for _ in 0..600 {
            if self.backend().last_completed_epoch.load(Ordering::SeqCst) == epoch {
                // Let the socket drain task count the messages of the run.
                tokio::time::sleep(Duration::from_millis(100)).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("epoch {epoch} never completed");
    }
}

// Unix only: other platforms expose no inode change time, so a kept
// session parses again on every save and the parse counts differ.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn back_to_back_saves_during_a_run_reach_analyze_once() {
    let mut server = GatedServer::new().await;

    server.save().await;
    server.next_run().await;
    for _ in 0..3 {
        server.save().await;
    }
    server.release_run();
    let restored_changes = server.next_run().await;
    server.release_run();
    server.wait_for_completed_epoch(4).await;

    assert_eq!(
        server.gate.reached_analyze.load(Ordering::SeqCst),
        1,
        "the superseded run must stop before analyze, so only the last run reaches it",
    );
    assert!(
        !restored_changes.invalidate_all,
        "a run cancelled before the type-aware pass keeps the changes incremental",
    );
    assert_eq!(
        restored_changes.changed,
        [server.source.clone()],
        "a cancelled run returns its type-aware changes to the pending set",
    );
    assert!(server.publishes.load(Ordering::SeqCst) >= 1);
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn run_after_a_cancelled_run_finishes_and_publishes() {
    let mut server = GatedServer::new().await;

    server.save().await;
    server.next_run().await;
    server.save().await;
    server.release_run();

    server.next_run().await;
    server.save().await;
    server.release_run();
    server.wait_for_completed_epoch(2).await;
    let published_by_superseded_run = server.publishes.load(Ordering::SeqCst);

    server.next_run().await;
    server.release_run();
    server.wait_for_completed_epoch(3).await;

    assert!(
        published_by_superseded_run >= 1,
        "a finished run publishes even when a newer save arrived during it",
    );
    assert_eq!(server.gate.reached_analyze.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn saves_within_the_debounce_start_one_run() {
    let mut server = GatedServer::new().await;

    for _ in 0..5 {
        server.save().await;
        tokio::time::sleep(schedule::DEBOUNCE / 4).await;
    }
    server.next_run().await;
    server.release_run();
    server.wait_for_completed_epoch(5).await;

    assert!(
        server.started.try_recv().is_err(),
        "the burst must start exactly one run",
    );
    assert_eq!(server.gate.reached_analyze.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn saves_behind_a_held_guard_keep_one_debounce_task() {
    let mut server = GatedServer::new().await;

    let guard = server.backend().analysis_guard.lock().await;
    for _ in 0..10 {
        server.save().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert_eq!(
        server.backend().debounce_tasks.peak.load(Ordering::SeqCst),
        1,
        "saves while a run holds the guard must not add debounce tasks",
    );
    drop(guard);
    server.next_run().await;
    server.release_run();
    server.wait_for_completed_epoch(10).await;
    assert!(
        server.started.try_recv().is_err(),
        "the saves behind the guard must start one run",
    );

    server.save().await;
    server.next_run().await;
    server.release_run();
    server.wait_for_completed_epoch(11).await;
    assert_eq!(
        server.backend().debounce_tasks.peak.load(Ordering::SeqCst),
        1
    );
    assert_eq!(
        server.backend().debounce_tasks.live.load(Ordering::SeqCst),
        0
    );
}

/// A server with the real analysis that reports the parse work of each run.
struct ParseWorkServer {
    service: LspService<FallowLspServer>,
    runs: tokio::sync::mpsc::UnboundedReceiver<analysis::RunParseWork>,
    _dir: tempfile::TempDir,
    root: PathBuf,
    source: PathBuf,
}

impl ParseWorkServer {
    async fn new(capabilities: serde_json::Value) -> Self {
        Self::with_options(capabilities, json!({}), true).await
    }

    async fn with_options(
        capabilities: serde_json::Value,
        initialization_options: serde_json::Value,
        with_manifest: bool,
    ) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().canonicalize().expect("canonical root");
        let source = write_startup_analysis_fixture(&root);
        if !with_manifest {
            std::fs::remove_file(root.join("package.json")).expect("remove the manifest");
        }
        let (runs_tx, runs) = tokio::sync::mpsc::unbounded_channel();
        let (mut service, mut socket) = LspService::build(move |client| {
            let mut server = FallowLspServer::new(client);
            server.analysis_runner = Arc::new(move |input: &BlockingAnalysisInput| {
                let output = run_blocking_analysis(input);
                if let Ok(output) = &output {
                    let _ = runs_tx.send(output.parse_work);
                }
                output
            });
            server
        })
        .finish();
        let initialize = Request::build("initialize")
            .params(json!({
                "capabilities": capabilities,
                "rootUri": Uri::from_file_path(&root).expect("root URI").to_string(),
                "initializationOptions": initialization_options,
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
        // The server waits on its client channel, so the test reads it and
        // answers each request, such as the watched-file registration.
        tokio::spawn(async move {
            use futures::{SinkExt, StreamExt};
            while let Some(message) = socket.next().await {
                if let Some(id) = message.id() {
                    let response =
                        tower_lsp_server::jsonrpc::Response::from_ok(id.clone(), json!(null));
                    let _ = socket.send(response).await;
                }
            }
        });
        Self {
            service,
            runs,
            _dir: dir,
            root,
            source,
        }
    }

    fn backend(&self) -> &FallowLspServer {
        self.service.inner()
    }

    async fn save(&mut self, path: &Path) -> analysis::RunParseWork {
        self.backend()
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier::new(
                    Uri::from_file_path(path).expect("file URI"),
                ),
                text: None,
            })
            .await;
        self.next_run().await
    }

    async fn next_run(&mut self) -> analysis::RunParseWork {
        tokio::time::timeout(Duration::from_secs(30), self.runs.recv())
            .await
            .expect("a run must finish")
            .expect("runner channel open")
    }
}

fn reporting_client() -> serde_json::Value {
    json!({ "workspace": { "didChangeWatchedFiles": { "dynamicRegistration": true } } })
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_that_reports_file_changes_keeps_the_project_session() {
    let mut server = ParseWorkServer::new(reporting_client()).await;
    let source = server.source.clone();

    let first = server.save(&source).await;
    std::fs::write(&source, "export const ready = 2;\nexport const more = 1;\n")
        .expect("edit the source");
    let second = server.save(&source).await;

    assert_eq!(first.sessions_loaded, 1);
    assert_eq!(
        (
            second.sessions_loaded,
            second.parse.modules_parsed,
            second.parse.disk_cache_hits
        ),
        (0, 1, 0),
        "the second save reuses the session and parses only the saved file"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_changed_config_input_loads_the_project_session_again() {
    let mut server = ParseWorkServer::new(reporting_client()).await;
    let source = server.source.clone();
    let manifest = server.root.join("package.json");
    server.save(&source).await;

    std::fs::write(
        &manifest,
        r#"{"name":"lsp-startup","private":true,"main":"src/index.ts","dependencies":{}}"#,
    )
    .expect("edit the manifest");
    server
        .backend()
        .did_change_watched_files(DidChangeWatchedFilesParams {
            changes: vec![FileEvent::new(
                Uri::from_file_path(&manifest).expect("manifest URI"),
                FileChangeType::CHANGED,
            )],
        })
        .await;
    let after_manifest = server.next_run().await;
    let after_source = server.save(&source).await;
    server
        .backend()
        .did_change_configuration(DidChangeConfigurationParams {
            settings: serde_json::Value::Null,
        })
        .await;
    let after_settings = server.next_run().await;

    assert_eq!(
        after_manifest.sessions_loaded, 1,
        "a manifest change reloads the config"
    );
    assert_eq!(
        after_source.sessions_loaded, 0,
        "a source save keeps the reloaded session"
    );
    assert_eq!(
        after_settings.sessions_loaded, 1,
        "a settings change reloads the config"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_edit_to_an_extended_config_loads_the_project_session_again() {
    let mut server = ParseWorkServer::new(reporting_client()).await;
    let source = server.source.clone();
    let base = server.root.join("base.json");
    std::fs::write(
        server.root.join(".fallowrc.json"),
        r#"{"extends":"./base.json"}"#,
    )
    .expect("write the config");
    std::fs::write(&base, r#"{"rules":{"unused-exports":"warn"}}"#).expect("write the base");
    server.save(&source).await;

    std::fs::write(&base, r#"{"rules":{"unused-exports":"off"}}"#).expect("edit the base");
    let after_base = server.save(&base).await;
    let after_source = server.save(&source).await;

    assert_eq!(
        after_base.sessions_loaded, 1,
        "an edit to an extends target reloads the config"
    );
    assert_eq!(
        after_source.sessions_loaded, 0,
        "a source save keeps the reloaded session"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_edit_to_the_config_path_file_loads_the_project_session_again() {
    let mut server = ParseWorkServer::new(reporting_client()).await;
    let source = server.source.clone();
    let custom = server.root.join("cfg/custom.json");
    std::fs::create_dir_all(custom.parent().expect("config dir")).expect("create config dir");
    std::fs::write(&custom, r#"{"rules":{"unused-exports":"warn"}}"#).expect("write the config");
    server.backend().run_options.write().await.config_path = Some(path_text(&custom));
    server.save(&source).await;

    std::fs::write(&custom, r#"{"rules":{"unused-exports":"off"}}"#).expect("edit the config");
    let after_config = server.save(&source).await;

    assert_eq!(
        after_config.sessions_loaded, 1,
        "an edit to the configPath file reloads the config, also without an event for it"
    );
}

/// Save the source once, run `edit`, and save the source again. Returns
/// whether the second run loaded the project session again.
async fn source_save_after(edit: impl FnOnce(&Path), setup: impl FnOnce(&Path)) -> bool {
    let mut server = ParseWorkServer::new(reporting_client()).await;
    let source = server.source.clone();
    setup(&server.root);
    server.save(&source).await;

    edit(&server.root);
    let after_edit = server.save(&source).await;
    let after_source = server.save(&source).await;
    assert_eq!(
        after_source.sessions_loaded, 0,
        "a source save keeps the reloaded session"
    );
    after_edit.sessions_loaded == 1
}

#[tokio::test(flavor = "current_thread")]
async fn an_edit_to_a_plugin_file_loads_the_project_session_again() {
    let plugin = Path::new(".fallow/plugins/entries.json");
    let reloaded = source_save_after(
        |root| {
            std::fs::write(root.join(plugin), r#"{"name":"entries","entryPoints":[]}"#)
                .expect("edit the plugin");
        },
        |root| {
            std::fs::create_dir_all(root.join(".fallow/plugins")).expect("plugin dir");
            std::fs::write(
                root.join(plugin),
                r#"{"name":"entries","entryPoints":["src/entry.ts"]}"#,
            )
            .expect("write the plugin");
        },
    )
    .await;

    assert!(reloaded, "an edit to a plugin file reloads the config");
}

#[tokio::test(flavor = "current_thread")]
async fn a_new_root_plugin_file_loads_the_project_session_again() {
    let reloaded = source_save_after(
        |root| {
            std::fs::write(
                root.join("fallow-plugin-entries.json"),
                r#"{"name":"entries","entryPoints":["src/entry.ts"]}"#,
            )
            .expect("create the plugin");
        },
        |_| {},
    )
    .await;

    assert!(reloaded, "a new root plugin file reloads the config");
}

#[tokio::test(flavor = "current_thread")]
async fn an_edit_to_a_rule_pack_loads_the_project_session_again() {
    let pack = |message: &str| {
        format!(
            r#"{{"version":1,"name":"team","rules":[{{"id":"no-moment","kind":"banned-import","specifiers":["moment"],"message":"{message}"}}]}}"#
        )
    };
    let reloaded = source_save_after(
        |root| {
            std::fs::write(root.join("policy/team.json"), pack("Use date-fns now."))
                .expect("edit the pack");
        },
        |root| {
            std::fs::create_dir_all(root.join("policy")).expect("pack dir");
            std::fs::write(root.join("policy/team.json"), pack("Use date-fns."))
                .expect("write the pack");
            std::fs::write(
                root.join(".fallowrc.json"),
                r#"{"rulePacks":["policy/team.json"]}"#,
            )
            .expect("write the config");
        },
    )
    .await;

    assert!(reloaded, "an edit to a rule pack reloads the config");
}

#[tokio::test(flavor = "current_thread")]
async fn a_new_auto_discovered_zone_loads_the_project_session_again() {
    let reloaded = source_save_after(
        |root| {
            std::fs::create_dir_all(root.join("src/features/billing")).expect("new zone");
        },
        |root| {
            std::fs::create_dir_all(root.join("src/features/auth")).expect("zone");
            std::fs::write(
                root.join(".fallowrc.json"),
                r#"{"boundaries":{"zones":[{"name":"features","patterns":[],"autoDiscover":["src/features"]}],"rules":[]}}"#,
            )
            .expect("write the config");
        },
    )
    .await;

    assert!(
        reloaded,
        "a new auto-discovered zone folder reloads the config"
    );
}

#[test]
fn plugin_files_are_watched_session_inputs() {
    let globs = watched_file_globs();

    for (path, glob) in [
        (
            "fallow-plugin-entries.toml",
            "**/fallow-plugin-*.{toml,json,jsonc}",
        ),
        (
            ".fallow/plugins/entries.jsonc",
            "**/.fallow/plugins/*.{toml,json,jsonc}",
        ),
    ] {
        assert!(globs.contains(&glob.to_string()), "{glob}: {globs:?}");
        assert!(
            session_store::session_input_file(Path::new(path)),
            "an edit to {path} must load the kept sessions again"
        );
    }
    assert!(!session_store::session_input_file(Path::new(
        ".fallow/cache.bin"
    )));
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_without_file_change_reports_loads_a_session_per_run() {
    let mut server = ParseWorkServer::new(json!({})).await;
    let source = server.source.clone();

    server.save(&source).await;
    let second = server.save(&source).await;

    assert_eq!(
        second.sessions_loaded, 1,
        "without watched-file events a kept session would miss config changes"
    );
}

fn prewarm_options() -> serde_json::Value {
    json!({ "prewarm": true })
}

#[cfg(unix)]
async fn open_source(server: &ParseWorkServer) {
    server
        .backend()
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(
                Uri::from_file_path(&server.source).expect("source file URI"),
                "typescript".to_string(),
                1,
                "export const ready = 1;\n".to_string(),
            ),
        })
        .await;
}

async fn wait_for_prewarm(server: &ParseWorkServer) {
    let _run_slot = tokio::time::timeout(
        Duration::from_secs(30),
        server.backend().analysis_guard.lock(),
    )
    .await
    .expect("the prewarm must finish");
}

// Unix only: other platforms expose no inode change time, so a kept
// session parses again on every save and the parse counts differ.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn prewarm_parses_the_project_before_the_first_open() {
    let mut server =
        ParseWorkServer::with_options(reporting_client(), prewarm_options(), true).await;
    server.backend().initialized(InitializedParams {}).await;

    open_source(&server).await;
    let first = server.next_run().await;

    assert_eq!(
        (
            first.sessions_loaded,
            first.parse.modules_parsed,
            first.parse.disk_cache_hits
        ),
        (0, 0, 0),
        "the first run starts from the prewarmed session"
    );
    assert!(first.parse.modules_reused > 0);
}

#[tokio::test(flavor = "current_thread")]
async fn prewarm_publishes_nothing_and_keeps_the_startup_gate() {
    let server = ParseWorkServer::with_options(reporting_client(), prewarm_options(), true).await;
    server.backend().initialized(InitializedParams {}).await;
    wait_for_prewarm(&server).await;

    assert_eq!(server.backend().lock_sessions().kept_session_count(), 1);
    assert!(server.backend().analysis.read().await.is_none());
    assert!(
        !server
            .backend()
            .startup_analysis_started
            .load(Ordering::SeqCst),
        "the first open still starts the startup run"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn prewarm_is_off_by_default_and_needs_a_manifest() {
    let off = ParseWorkServer::new(reporting_client()).await;
    off.backend().initialized(InitializedParams {}).await;
    wait_for_prewarm(&off).await;
    let without_manifest =
        ParseWorkServer::with_options(reporting_client(), prewarm_options(), false).await;
    without_manifest
        .backend()
        .initialized(InitializedParams {})
        .await;
    wait_for_prewarm(&without_manifest).await;

    assert_eq!(off.backend().lock_sessions().kept_session_count(), 0);
    assert_eq!(
        without_manifest
            .backend()
            .lock_sessions()
            .kept_session_count(),
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_shutdown_during_the_prewarm_keeps_no_session() {
    let server = ParseWorkServer::with_options(reporting_client(), prewarm_options(), true).await;
    server.backend().cancellation.store(true, Ordering::SeqCst);
    server.backend().initialized(InitializedParams {}).await;
    wait_for_prewarm(&server).await;

    assert_eq!(server.backend().lock_sessions().kept_session_count(), 0);
}

#[test]
fn analyzed_dead_code_diagnostics_carry_the_stamped_finding_id() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"finding-id-lsp","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './utils';\nconsole.log(used);\n",
    )
    .expect("write index");
    std::fs::write(
        root.join("src/utils.ts"),
        "export const used = 1;\nexport const unusedHelper = 2;\n",
    )
    .expect("write utils");

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    let finding = results
        .unused_exports
        .iter()
        .find(|f| f.export.export_name == "unusedHelper")
        .expect("unusedHelper is reported");
    let stamped = finding
        .finding_id
        .as_deref()
        .expect("the engine stamps a finding_id");
    assert!(stamped.starts_with("dc1:unused-export:"), "{stamped}");

    let diagnostics = crate::diagnostics::build_diagnostics(
        crate::diagnostics::DiagnosticInput::new(&results, &duplication, root),
    );
    let published = diagnostics
        .values()
        .flatten()
        .find(|d| d.message == "Export 'unusedHelper' is unused")
        .expect("unusedHelper diagnostic is published");
    assert_eq!(
        published
            .data
            .as_ref()
            .and_then(|data| data["findingId"].as_str()),
        Some(stamped),
    );
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create fixture dir");
    for entry in std::fs::read_dir(from).expect("read fixture dir") {
        let entry = entry.expect("fixture entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("fixture entry type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy fixture file");
        }
    }
}

type FindingIds = fn(&AnalysisResults) -> Vec<Option<String>>;

/// The component health hints carry the `finding_id` of the JSON finding, so
/// the editor and `--format json` name one finding with one id.
#[test]
fn component_health_hints_carry_the_json_finding_id() {
    let fixtures = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tests/fixtures");
    let cases: [(&str, FindingIds); 3] = [
        ("prop-drilling", |r| {
            r.prop_drilling_chains
                .iter()
                .map(|f| f.finding_id.clone())
                .collect()
        }),
        ("thin-wrapper", |r| {
            r.thin_wrappers
                .iter()
                .map(|f| f.finding_id.clone())
                .collect()
        }),
        ("duplicate-prop-shape", |r| {
            r.duplicate_prop_shapes
                .iter()
                .map(|f| f.finding_id.clone())
                .collect()
        }),
    ];

    for (code, ids_of) in cases {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        copy_dir(&fixtures.join(code), root);
        std::fs::write(
            root.join(".fallowrc.json"),
            format!(r#"{{"rules":{{"{code}":"warn"}}}}"#),
        )
        .expect("write config");

        let mut results = AnalysisResults::default();
        let mut duplication = DuplicationReport::default();
        let mut inline_complexity = Vec::new();
        let mut messages = Vec::new();
        analyze_project_root_for_test(
            root,
            None,
            None,
            None,
            false,
            &mut results,
            &mut duplication,
            &mut inline_complexity,
            &mut messages,
        );

        let mut stamped: Vec<String> = ids_of(&results)
            .into_iter()
            .map(|id| id.unwrap_or_else(|| panic!("`{code}` finding has no finding_id")))
            .collect();
        assert!(
            !stamped.is_empty(),
            "the fixture reports no `{code}` finding"
        );
        let json_text = serde_json::to_value(&results)
            .expect("serialize results")
            .to_string();
        for id in &stamped {
            assert!(
                id.starts_with(&format!("dc1:{code}:")),
                "unexpected `{code}` id {id}"
            );
            assert!(json_text.contains(id.as_str()), "JSON output lacks {id}");
        }

        let diagnostics = crate::diagnostics::build_diagnostics(
            crate::diagnostics::DiagnosticInput::new(&results, &duplication, root),
        );
        let mut published: Vec<String> = diagnostics
            .values()
            .flatten()
            .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == code))
            .map(|d| {
                d.data
                    .as_ref()
                    .and_then(|data| data["findingId"].as_str())
                    .unwrap_or_else(|| panic!("`{code}` diagnostic has no data.findingId"))
                    .to_string()
            })
            .collect();
        stamped.sort();
        published.sort();
        assert_eq!(published, stamped, "`{code}` hints and JSON ids diverge");
    }
}

/// The security id that `fallow security --format json` reports for the
/// `eval` candidate below: the FNV-1a 64 digest of
/// `security/code-injection:src/index.ts:2:9`.
const CLI_SECURITY_FINDING_ID: &str = "0cf02d65349bc7dc";

#[test]
fn analyzed_security_diagnostics_carry_the_cli_finding_id() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"finding-id-security-lsp","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"security-sink":"warn"}}"#,
    )
    .expect("write config");
    std::fs::write(
        root.join("src/index.ts"),
        "export function evaluate(userInput: string): unknown {\n  return eval(userInput);\n}\n",
    )
    .expect("write index");

    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    let mut inline_complexity = Vec::new();
    let mut messages = Vec::new();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut inline_complexity,
        &mut messages,
    );

    let finding = results
        .security_findings
        .iter()
        .find(|f| f.category.as_deref() == Some("code-injection"))
        .expect("the eval candidate is reported");
    assert_eq!(finding.finding_id, CLI_SECURITY_FINDING_ID);

    let diagnostics = crate::diagnostics::build_diagnostics(
        crate::diagnostics::DiagnosticInput::new(&results, &duplication, root),
    );
    let published = diagnostics
        .values()
        .flatten()
        .find(|d| {
            d.code
                == Some(ls_types::NumberOrString::String(
                    "security-sink".to_string(),
                ))
        })
        .expect("the security diagnostic is published");
    let data = published
        .data
        .as_ref()
        .expect("security diagnostic has data");
    assert_eq!(data["findingId"].as_str(), Some(CLI_SECURITY_FINDING_ID));
    assert_eq!(
        data["security"]["category"].as_str(),
        Some("code-injection"),
        "findingId merges into the existing data object",
    );
}

#[test]
fn absent_component_prop_editor_analysis_severity_and_live_suppression() {
    let project = tempfile::tempdir().expect("project");
    let root = &dunce::canonicalize(project.path()).expect("canonical root");
    let card = root.join("Card.tsx");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fixture","private":true,"dependencies":{"react":"19.0.0"}}"#,
    )
    .expect("package");
    std::fs::write(
        root.join("App.tsx"),
        "import {Card} from './Card'; export const App = () => <Card />;\n",
    )
    .expect("caller");
    std::fs::write(&card, "export const Card = ({highlight}: {highlight?: boolean}) => <div>{highlight && <b>Featured</b>}</div>;\n").expect("component");
    let analyze = || {
        let mut results = AnalysisResults::default();
        let mut duplication = DuplicationReport::default();
        let mut complexity = Vec::new();
        let mut messages = Vec::new();
        analyze_project_root_for_test(
            root,
            None,
            None,
            None,
            false,
            &mut results,
            &mut duplication,
            &mut complexity,
            &mut messages,
        );
        (results, duplication)
    };
    std::fs::write(root.join(".fallowrc.json"), r#"{"entry":["App.tsx"]}"#).expect("config");
    assert!(analyze().0.absent_component_props.is_empty());
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["App.tsx"],"rules":{"absent-component-props":"error"}}"#,
    )
    .expect("config");
    let (results, duplication) = analyze();
    assert_eq!(results.absent_component_props.len(), 1);
    let map = crate::diagnostics::build_diagnostics(crate::diagnostics::DiagnosticInput::new(
        &results,
        &duplication,
        root,
    ));
    let uri = Uri::from_file_path(&card).expect("uri");
    let diagnostic = map
        .get(&uri)
        .expect("candidate declaration diagnostics")
        .iter()
        .find(|diagnostic| {
            diagnostic.code == Some(NumberOrString::String("absent-component-prop".to_string()))
        })
        .expect("candidate diagnostic");
    assert_eq!(diagnostic.severity, Some(DiagnosticSeverity::ERROR));
    assert!(diagnostic.tags.is_none());
    assert_eq!(
        diagnostic
            .related_information
            .as_ref()
            .expect("callers")
            .len(),
        1
    );
    let text = std::fs::read_to_string(&card).expect("live source");
    let lines: Vec<_> = text.lines().collect();
    let actions = crate::code_actions::build_code_action_response(
        crate::code_actions::CodeActionInput::new(
            &results,
            Some(root),
            &card,
            &uri,
            &diagnostic.range,
            crate::code_actions::DocumentText::new(&text, &lines),
        )
        .with_current_absent_prop_source(&text),
    )
    .expect("actions");
    assert_eq!(actions.len(), 1, "candidate has suppression only");
    let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
        panic!("expected suppression action");
    };
    assert!(action.title.starts_with("Dismiss optional prop review"));
    let edits = &action
        .edit
        .as_ref()
        .expect("edit")
        .changes
        .as_ref()
        .expect("changes")[&uri];
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].range.start, edits[0].range.end);
    std::fs::write(&card, format!("{}{text}", edits[0].new_text))
        .expect("apply additive suppression");
    assert!(
        analyze().0.absent_component_props.is_empty(),
        "suppression must be honored by shared analysis"
    );
}

const ABSENT_PROP_FRAMEWORK_CASES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "react",
        "tsx",
        "import {Card} from './Card'; export const App=()=> <Card />;",
        "export function Card({flag=false}: {\nflag?:boolean\n}) {return <p>{flag ? 'yes' : 'no'}</p>}",
        "Card",
    ),
    (
        "vue",
        "vue",
        "<script setup lang='ts'>import Card from './Card.vue';</script><template><Card /></template>",
        "<script setup lang='ts'>\nconst {flag=false}=defineProps<{\nflag?:boolean\n}>();\n</script><template><p>{{flag ? 'yes' : 'no'}}</p></template>",
        "Card",
    ),
    (
        "svelte",
        "svelte",
        "<script lang='ts'>import Card from './Card.svelte';</script><Card />",
        "<script lang='ts'>\nlet {flag=false}:{\nflag?:boolean\n}=$props();\n</script><p>{flag ? 'yes' : 'no'}</p>",
        "Card",
    ),
    (
        "astro",
        "astro",
        "---\nimport Card from './Card.astro';\n---\n<Card />",
        "---\ninterface Props {\nflag?:boolean\n}\nconst {flag=false}=Astro.props;\n---\n<p>{flag ? 'yes' : 'no'}</p>",
        "Card",
    ),
    (
        "@angular/core",
        "ts",
        "import {Component} from '@angular/core'; import {Card} from './Card'; @Component({selector:'app-root',imports:[Card],template:`<app-card />`}) export class App {}",
        "import {Component,Input} from '@angular/core';\n@Component({selector:'app-card',template:`{{flag}}`}) export class Card {\n@Input() flag?:boolean;\n}",
        "Card",
    ),
    (
        "lit",
        "ts",
        "import {html} from 'lit'; import './Card'; export const view=html`<x-card></x-card>`;",
        "import {LitElement,html} from 'lit'; import {customElement,property} from 'lit/decorators.js';\n@customElement('x-card') export class Card extends LitElement {\n@property({type:Boolean}) flag?:boolean;\nrender(){return html`<p>${this.flag}</p>`;}\n}",
        "Card",
    ),
    (
        "@glimmer/component",
        "gts",
        "import Card from './Card'; <template><Card /></template>",
        "import Component from '@glimmer/component';\ninterface Signature {Args:{\nflag?:boolean\n}}\nexport default class Card extends Component<Signature> { <template><p>{{@flag}}</p></template> }",
        "Card",
    ),
];

#[test]
fn absent_prop_framework_code_comments_roundtrip_through_shared_analysis() {
    for &(dependency, extension, caller, source, name) in ABSENT_PROP_FRAMEWORK_CASES {
        let project = tempfile::tempdir().expect("project");
        let root = &dunce::canonicalize(project.path()).expect("canonical root");
        let entry = format!("App.{extension}");
        let card = root.join(format!("{name}.{extension}"));
        std::fs::write(
            root.join("package.json"),
            json!({"name":"fixture","private":true,"dependencies":{dependency:"*"}}).to_string(),
        )
        .expect("package");
        std::fs::write(
            root.join(".fallowrc.json"),
            json!({"entry":[entry],"rules":{"absent-component-props":"warn"}}).to_string(),
        )
        .expect("config");
        std::fs::write(root.join(&entry), caller).expect("caller");
        std::fs::write(&card, source).expect("component");
        let analyze = || {
            let mut results = AnalysisResults::default();
            analyze_project_root_for_test(
                root,
                None,
                None,
                None,
                false,
                &mut results,
                &mut DuplicationReport::default(),
                &mut Vec::new(),
                &mut Vec::new(),
            );
            results
        };
        let results = analyze();
        let finding = results
            .absent_component_props
            .iter()
            .find(|finding| finding.prop.prop_name == "flag")
            .unwrap_or_else(|| {
                panic!(
                    "positive control for {dependency}: {:?}",
                    results.absent_component_props
                )
            });
        let mut mapper = crate::position::PositionMapper::default();
        let diagnostic =
            crate::diagnostics::absent_props::absent_prop_diagnostic(finding, &mut mapper)
                .expect("candidate");
        let uri = Uri::from_file_path(&card).expect("uri");
        let actions = crate::code_actions::build_suppress_absent_prop_actions(
            &results,
            &card,
            &uri,
            &diagnostic.range,
            source,
        );
        assert_eq!(actions.len(), 1, "{dependency}");
        let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
            panic!("action")
        };
        let edits = &action
            .edit
            .as_ref()
            .expect("edit")
            .changes
            .as_ref()
            .expect("changes")[&uri];
        let anchor = edits[0].range.start.line as usize;
        let offset: usize = source
            .split_inclusive('\n')
            .take(anchor)
            .map(str::len)
            .sum();
        let suppressed = format!(
            "{}{}{}",
            &source[..offset],
            edits[0].new_text,
            &source[offset..]
        );
        std::fs::write(&card, suppressed).expect("apply framework comment");
        assert!(
            analyze().absent_component_props.is_empty(),
            "{dependency} suppression must affect shared detector"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn absent_prop_actions_require_the_saved_analysed_document_version() {
    let project = tempfile::tempdir().expect("project");
    let root = &dunce::canonicalize(project.path()).expect("canonical root");
    let card = root.join("Card.tsx");
    let source = "export function Card({highlight=false}: {\n  /*😀*/highlight?:boolean\n}) {return <p>{highlight ? 'yes' : 'no'}</p>}\n";
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fixture","private":true,"dependencies":{"react":"*"}}"#,
    )
    .expect("package");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["App.tsx"],"rules":{"absent-component-props":"warn"}}"#,
    )
    .expect("config");
    std::fs::write(
        root.join("App.tsx"),
        "import {Card} from './Card'; export const App=()=> <Card />;",
    )
    .expect("caller");
    std::fs::write(&card, source).expect("saved valid component");
    let mut results = AnalysisResults::default();
    let mut duplication = DuplicationReport::default();
    analyze_project_root_for_test(
        root,
        None,
        None,
        None,
        false,
        &mut results,
        &mut duplication,
        &mut Vec::new(),
        &mut Vec::new(),
    );
    let finding = results
        .absent_component_props
        .first()
        .expect("positive shared analysis");
    let diagnostic = crate::diagnostics::absent_props::absent_prop_diagnostic(
        finding,
        &mut crate::position::PositionMapper::default(),
    )
    .expect("candidate");
    let uri = Uri::from_file_path(&card).expect("uri");
    let (service, _) = LspService::build(FallowLspServer::new).finish();
    let backend = service.inner();
    *backend.root.write().await = Some(root.clone());
    *backend.analysis.write().await = Some(
        analysis::LspAnalysisSnapshot::new(results, duplication, vec![])
            .with_document_versions(snapshot_for(&uri, 7)),
    );
    install_document(backend, &uri, 7, source).await;
    let request = || {
        serde_json::from_value::<CodeActionParams>(json!({"textDocument":{"uri":uri.to_string()},"range":diagnostic.range,"context":{"diagnostics":[]}})).expect("request")
    };
    let actions = backend
        .code_action(request())
        .await
        .expect("response")
        .expect("candidate action");
    assert_eq!(actions.len(), 1);
    let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
        panic!("action")
    };
    assert_eq!(
        action.diagnostics.as_ref().expect("linked diagnostic")[0]
            .range
            .start
            .character,
        8
    );
    for live in [
        "const description = `\n  /*😀*/highlight\n`;\n",
        "/*\n  😀    highlight\n*/\n",
    ] {
        install_document(backend, &uri, 8, live).await;
        assert!(
            backend
                .code_action(request())
                .await
                .expect("unsaved response")
                .is_none()
        );
        std::fs::write(&card, live).expect("save changed same-name source");
        assert!(
            backend
                .code_action(request())
                .await
                .expect("saved stale response")
                .is_none()
        );
    }
    std::fs::write(&card, source).expect("restore saved declaration");
    install_document(backend, &uri, 8, source).await;
    assert!(
        backend
            .code_action(request())
            .await
            .expect("newer version")
            .is_none()
    );
}

#[path = "tests_capabilities.rs"]
mod capabilities;

/// A workspace folder below a committed link that leaves the git checkout
/// must not become the analysis root.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn initialize_refuses_a_workspace_folder_below_a_link_that_leaves_the_checkout() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fallow_api::git_fixture::fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(outside.join("app")).expect("outside dir");
    std::os::unix::fs::symlink(&outside, repo.join("packages")).expect("link");
    fallow_api::git_fixture::fixture_git(&repo, &["add", "packages"]);
    fallow_api::git_fixture::fixture_git(&repo, &["commit", "-q", "-m", "link"]);
    let folder = repo.join("packages").join("app");
    let uri = Uri::from_file_path(&folder).expect("file uri");

    use futures::StreamExt;

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
    // The server waits until the client reads each message it sends.
    let reader = tokio::spawn(async move {
        let mut methods = Vec::new();
        while let Some(message) = socket.next().await {
            methods.push(message.method().to_string());
            if methods.iter().any(|method| method == "window/showMessage") {
                break;
            }
        }
        methods
    });
    let request = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "workspaceFolders": [{ "uri": uri.as_str(), "name": "app" }],
        }))
        .id(1)
        .finish();
    let response = service
        .ready()
        .await
        .expect("ready")
        .call(request)
        .await
        .expect("initialize handled")
        .expect("response");
    assert!(response.is_ok());
    assert_eq!(*service.inner().root.read().await, None);
    let methods = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .expect("the server reports the refusal")
        .expect("reader task");
    assert!(methods.iter().any(|method| method == "window/showMessage"));
}

/// A workspace folder that does not exist at initialize gives no analysis
/// root. Once the folder exists, the next analysis resolves its spelling
/// instead of treating the folder as moved.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn analysis_root_resolves_a_folder_that_appears_after_initialize() {
    use futures::StreamExt;

    let temp = tempfile::tempdir().expect("tempdir");
    let real = temp.path().join("real");
    std::fs::create_dir_all(&real).expect("real dir");
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).expect("alias link");
    let spelled = alias.join("project");
    let uri = Uri::from_file_path(&spelled).expect("file uri");

    let (mut service, mut socket) = LspService::build(FallowLspServer::new).finish();
    tokio::spawn(async move { while socket.next().await.is_some() {} });
    let request = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "workspaceFolders": [{ "uri": uri.as_str(), "name": "project" }],
        }))
        .id(1)
        .finish();
    service
        .ready()
        .await
        .expect("ready")
        .call(request)
        .await
        .expect("initialize handled")
        .expect("response");
    let backend = service.inner();
    assert_eq!(backend.analysis_root().await, Ok(None));
    assert_eq!(*backend.root.read().await, None);

    std::fs::create_dir(real.join("project")).expect("create folder");
    // The stored spelling is not the real path, so a moved-root check on it
    // alone would skip every later analysis.
    assert!(path_utils::moved_root_reason(&spelled).is_some());
    let resolved = dunce::canonicalize(real.join("project")).unwrap();
    assert_eq!(backend.analysis_root().await, Ok(Some(resolved.clone())));
    assert_eq!(*backend.root.read().await, Some(resolved));
}

/// The methods and texts of the messages that the server sends, read from
/// the client socket of `service`.
#[cfg(unix)]
fn record_messages(
    socket: tower_lsp_server::ClientSocket,
) -> std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>> {
    use futures::StreamExt;

    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = std::sync::Arc::clone(&messages);
    let mut socket = socket;
    tokio::spawn(async move {
        while let Some(message) = socket.next().await {
            let params = message
                .params()
                .map_or_else(String::new, ToString::to_string);
            sink.lock()
                .unwrap()
                .push((message.method().to_string(), params));
        }
    });
    messages
}

#[cfg(unix)]
async fn initialize_with_folder(
    service: &mut LspService<FallowLspServer>,
    folder: &std::path::Path,
) {
    let uri = Uri::from_file_path(folder).expect("file uri");
    let request = Request::build("initialize")
        .params(json!({
            "capabilities": {},
            "workspaceFolders": [{ "uri": uri.as_str(), "name": "project" }],
        }))
        .id(1)
        .finish();
    service
        .ready()
        .await
        .expect("ready")
        .call(request)
        .await
        .expect("initialize handled")
        .expect("response");
}

/// How many recorded messages have `method` and a text with `needle`.
///
/// The recorder task stores the messages on its own schedule, so this waits
/// until at least `expected` messages match, up to a timeout. Then it lets
/// the recorder take each message that is already sent, so a surplus
/// message is in the count too.
#[cfg(unix)]
async fn count_messages(
    messages: &std::sync::Mutex<Vec<(String, String)>>,
    method: &str,
    needle: &str,
    expected: usize,
) -> usize {
    const TIMEOUT: Duration = Duration::from_secs(10);
    const POLL: Duration = Duration::from_millis(5);
    const SETTLE_YIELDS: usize = 16;
    let count = || {
        messages
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, params)| name == method && params.contains(needle))
            .count()
    };
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while count() < expected && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(POLL).await;
    }
    for _ in 0..SETTLE_YIELDS {
        tokio::task::yield_now().await;
    }
    count()
}

/// A folder that appears after initialize below a committed link that
/// leaves the checkout stays refused. The user sees the refusal once, also
/// when the prewarm resolves the folder first.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn a_late_folder_refusal_is_shown_once_and_kept() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    fallow_api::git_fixture::fixture_git(&repo, &["init", "-q", "-b", "main"]);
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(&outside).expect("outside dir");
    std::os::unix::fs::symlink(&outside, repo.join("packages")).expect("link");
    fallow_api::git_fixture::fixture_git(&repo, &["add", "packages"]);
    fallow_api::git_fixture::fixture_git(&repo, &["commit", "-q", "-m", "link"]);
    let folder = repo.join("packages").join("app");

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let messages = record_messages(socket);
    initialize_with_folder(&mut service, &folder).await;
    let backend = service.inner();
    assert_eq!(backend.analysis_root().await, Ok(None));

    std::fs::create_dir(outside.join("app")).expect("create folder");
    backend.spawn_prewarm().await;
    let refused = backend.analysis_root().await;
    assert!(
        matches!(&refused, Err(problem) if problem.message.contains("outside the checkout")),
        "got: {refused:?}"
    );
    backend.run_analysis().await;
    backend.run_analysis().await;

    let shown = count_messages(&messages, "window/showMessage", "outside the checkout", 1).await;
    assert_eq!(shown, 1);
}

/// A root that a link replaces is logged once per change, not on each run.
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn a_moved_root_is_logged_once_per_change() {
    let temp = tempfile::tempdir().expect("tempdir");
    let base = dunce::canonicalize(temp.path()).unwrap();
    let root = base.join("project");
    std::fs::create_dir(&root).expect("root");
    let elsewhere = base.join("elsewhere");
    std::fs::create_dir(&elsewhere).expect("other dir");

    let (mut service, socket) = LspService::build(FallowLspServer::new).finish();
    let messages = record_messages(socket);
    initialize_with_folder(&mut service, &root).await;
    let backend = service.inner();

    std::fs::remove_dir(&root).expect("remove root");
    std::os::unix::fs::symlink(&elsewhere, &root).expect("link root");
    backend.run_analysis().await;
    backend.run_analysis().await;
    assert_eq!(
        count_messages(&messages, "window/logMessage", "now resolves to", 1).await,
        1
    );

    std::fs::remove_file(&root).expect("remove link");
    std::fs::create_dir(&root).expect("root again");
    assert_eq!(backend.analysis_root().await, Ok(Some(root.clone())));
    std::fs::remove_dir(&root).expect("remove root");
    std::os::unix::fs::symlink(&elsewhere, &root).expect("link root again");
    backend.run_analysis().await;
    assert_eq!(
        count_messages(&messages, "window/logMessage", "now resolves to", 2).await,
        2
    );
}
