use super::*;
use crate::coverage::upload_common::format_upload_error_message;
use crate::coverage::upload_inventory::UploadInventoryArgsFlags;
use crate::exit_codes::COVERAGE_UPLOAD_VALIDATION_EXIT_CODE as EXIT_VALIDATION;
use fallow_connect::http::parse_error_envelope;
use std::collections::BTreeSet;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn upload_inventory_args_debug_masks_api_key() {
    let args = UploadInventoryArgs {
        api_key: Some("fallow_live_secret_token_value".to_owned()),
        api_endpoint: Some("https://api.fallow.cloud".to_owned()),
        project_id: Some("acme/web".to_owned()),
        ..UploadInventoryArgs::default()
    };
    let formatted = format!("{args:?}");
    assert!(
        !formatted.contains("fallow_live_secret_token_value"),
        "api_key leaked through Debug: {formatted}"
    );
    assert!(
        formatted.contains("api_key: Some(\"***\")"),
        "expected explicit redaction marker, got: {formatted}"
    );
    let bare = UploadInventoryArgs::default();
    let formatted_bare = format!("{bare:?}");
    assert!(
        formatted_bare.contains("api_key: None"),
        "expected None for unset api_key, got: {formatted_bare}"
    );
}

#[test]
fn path_scope_rejects_invalid_exclude_glob() {
    let err = PathScope::compile(&[], &["[".to_owned()])
        .expect_err("invalid glob should be reported as validation");

    let UploadError::Validation(message) = err else {
        panic!("expected validation error, got {err:?}");
    };
    assert!(message.contains("invalid --exclude-paths"));
}

#[test]
fn collect_inventory_applies_path_prefix_and_excludes() {
    let project = project_with_one_function();
    let config = upload_common::load_resolved_config(project.path()).unwrap();
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();

    let functions = collect_inventory(&session, &include_all, Some("/app"));

    assert_eq!(functions.len(), 1);
    assert_eq!(functions[0].file_path, "/app/src/index.ts");
    assert_eq!(functions[0].identity.file, "src/index.ts");

    let exclude_src = PathScope::compile(&[], &["src/**".to_owned()]).unwrap();
    assert!(collect_inventory(&session, &exclude_src, Some("/app")).is_empty());
}

#[test]
fn normalize_path_prefix_rejects_empty() {
    assert!(matches!(
        normalize_path_prefix(Some("")),
        Err(UploadError::Validation(_))
    ));
    assert!(matches!(
        normalize_path_prefix(Some("   ")),
        Err(UploadError::Validation(_))
    ));
}

#[test]
fn normalize_path_prefix_rejects_backslash() {
    assert!(matches!(
        normalize_path_prefix(Some("\\app")),
        Err(UploadError::Validation(_))
    ));
    assert!(matches!(
        normalize_path_prefix(Some("/home\\runner")),
        Err(UploadError::Validation(_))
    ));
}

#[test]
fn normalize_path_prefix_rejects_relative() {
    assert!(matches!(
        normalize_path_prefix(Some("app")),
        Err(UploadError::Validation(_))
    ));
    assert!(matches!(
        normalize_path_prefix(Some("./app")),
        Err(UploadError::Validation(_))
    ));
}

#[test]
fn normalize_path_prefix_trims_trailing_slash_and_whitespace() {
    assert_eq!(
        normalize_path_prefix(Some("/app/")).unwrap(),
        Some("/app".to_owned())
    );
    assert_eq!(
        normalize_path_prefix(Some("  /workspace/  ")).unwrap(),
        Some("/workspace".to_owned())
    );
}

#[test]
fn normalize_path_prefix_none_stays_none() {
    assert_eq!(normalize_path_prefix(None).unwrap(), None);
}

#[test]
fn count_digits_matches_base10_length() {
    assert_eq!(count_digits(0), 1);
    assert_eq!(count_digits(1), 1);
    assert_eq!(count_digits(9), 1);
    assert_eq!(count_digits(10), 2);
    assert_eq!(count_digits(99), 2);
    assert_eq!(count_digits(100), 3);
    assert_eq!(count_digits(9_999), 4);
}

#[test]
fn extension_supported_handles_all_js_ts_variants() {
    for ext in ["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"] {
        let path = PathBuf::from(format!("a.{ext}"));
        assert!(extension_supported(&path), "missing support for .{ext}");
    }
}

#[test]
fn extension_supported_handles_component_files() {
    for ext in ["vue", "svelte", "astro"] {
        let path = PathBuf::from(format!("a.{ext}"));
        assert!(extension_supported(&path), "missing support for .{ext}");
    }
}

#[test]
fn extension_supported_rejects_files_without_scripts_to_walk() {
    for ext in ["md", "json", "css", "html", "mdx"] {
        let path = PathBuf::from(format!("a.{ext}"));
        assert!(!extension_supported(&path), ".{ext} must be skipped");
    }
}

#[test]
fn extension_supported_skips_typescript_declaration_files() {
    for name in [
        "types.d.ts",
        "client.d.ts",
        "Index.D.TS",
        "lib.d.mts",
        "a.d.cts",
        "b.d.tsx",
    ] {
        let path = PathBuf::from(name);
        assert!(
            !extension_supported(&path),
            "{name} should be skipped as a declaration file"
        );
    }
}

#[test]
fn extension_supported_still_accepts_non_declaration_ts() {
    for name in ["vite.config.ts", "file.weird.d.name.ts"] {
        let path = PathBuf::from(name);
        assert!(extension_supported(&path), "{name} should still be walked");
    }
}

#[test]
fn classify_upload_error_maps_400_payload_too_large_to_dedicated_exit() {
    let err = classify_upload_error(400, Some("payload_too_large"), "stub".to_owned())
        .expect_err("400 must error");
    assert!(matches!(err, UploadError::PayloadTooLarge(_)));
}

#[test]
fn classify_upload_error_maps_413_to_payload_too_large() {
    let err = classify_upload_error(413, None, "stub".to_owned()).expect_err("413 must error");
    assert!(matches!(err, UploadError::PayloadTooLarge(_)));
}

#[test]
fn classify_upload_error_falls_back_to_validation_on_other_400_codes() {
    let err = classify_upload_error(400, Some("bad_request"), "stub".to_owned())
        .expect_err("400 must error");
    assert!(matches!(err, UploadError::Validation(_)));
    let err = classify_upload_error(400, None, "stub".to_owned())
        .expect_err("400 with no code must error");
    assert!(matches!(err, UploadError::Validation(_)));
}

#[test]
fn classify_upload_error_maps_auth_codes_to_auth_rejected() {
    for status in [401, 403] {
        let err = classify_upload_error(status, Some("unauthorized"), "stub".to_owned())
            .expect_err("auth status must error");
        assert!(
            matches!(err, UploadError::AuthRejected(_)),
            "status={status}"
        );
    }
}

#[test]
fn classify_upload_error_keeps_permanent_client_errors_out_of_server_error() {
    for status in [404, 409, 410, 422] {
        let err = classify_upload_error(status, None, "stub".to_owned())
            .expect_err("client error must error");
        assert!(matches!(err, UploadError::Validation(_)), "status={status}");
    }
}

#[test]
fn classify_upload_error_maps_timeout_and_rate_limit_to_server_error() {
    for status in [408, 429] {
        let err = classify_upload_error(status, None, "stub".to_owned())
            .expect_err("transient status must error");
        assert!(
            matches!(err, UploadError::ServerError(_)),
            "status={status}"
        );
    }
}

#[test]
fn classify_upload_error_maps_5xx_to_server_error() {
    for status in [500, 502, 503, 504] {
        let err =
            classify_upload_error(status, None, "stub".to_owned()).expect_err("5xx must error");
        assert!(
            matches!(err, UploadError::ServerError(_)),
            "status={status}"
        );
    }
}

#[test]
fn format_upload_error_message_uses_hint_for_known_code() {
    let envelope = parse_error_envelope(r#"{"code":"payload_too_large"}"#);
    let message = format_upload_error_message(
        "upload-inventory",
        400,
        "{}",
        Some("payload_too_large"),
        &envelope,
    );
    assert!(
        message.contains("200,000-function server limit"),
        "got: {message}"
    );
    assert!(message.contains("HTTP 400"));
    assert!(message.contains("code payload_too_large"));
}

#[test]
fn format_upload_error_message_falls_back_to_server_message() {
    let body = r#"{"code":"internal","message":"database timeout"}"#;
    let envelope = parse_error_envelope(body);
    let message =
        format_upload_error_message("upload-inventory", 500, body, Some("internal"), &envelope);
    assert!(message.starts_with("upload-inventory request failed with HTTP 500"));
    assert!(message.ends_with(": database timeout"));
}

#[test]
fn format_upload_error_message_handles_empty_body() {
    let envelope = parse_error_envelope("");
    let message = format_upload_error_message("upload-inventory", 502, "", None, &envelope);
    assert_eq!(message, "upload-inventory request failed with HTTP 502");
}

#[test]
fn format_upload_error_message_preserves_malformed_body() {
    let body = "gateway timeout";
    let envelope = parse_error_envelope(body);
    let message = format_upload_error_message("upload-inventory", 500, body, None, &envelope);
    assert!(message.contains("gateway timeout"));
    assert!(message.contains("malformed error envelope"));
}

use fallow_engine::git_fixture::fixture_git as run_git;

fn sample_entry() -> InventoryEntry {
    InventoryEntry {
        name: "render".to_owned(),
        line: 42,
        declaration_line: 42,
        start_column: 1,
        end_line: 50,
        end_column: 2,
        source_hash: Some("0123456789abcdef".to_owned()),
        is_callback: false,
        module_binding: None,
    }
}

#[test]
fn identity_stable_id_is_repo_relative_not_prefixed() {
    let func = InventoryFunction::from_entry(
        "/app/src/render.tsx",
        "src/render.tsx",
        sample_entry(),
        None,
    );
    assert_eq!(func.file_path, "/app/src/render.tsx");
    assert_eq!(func.identity.file, "src/render.tsx");
    assert_eq!(
        func.identity.stable_id,
        function_identity_id("src/render.tsx", "render", 42)
    );
}

#[test]
fn identity_stable_id_unchanged_by_path_prefix() {
    let with_prefix = InventoryFunction::from_entry(
        "/app/src/render.tsx",
        "src/render.tsx",
        sample_entry(),
        None,
    );
    let without_prefix =
        InventoryFunction::from_entry("src/render.tsx", "src/render.tsx", sample_entry(), None);
    assert_ne!(with_prefix.file_path, without_prefix.file_path);
    assert_eq!(
        with_prefix.identity.stable_id,
        without_prefix.identity.stable_id
    );
    assert_eq!(with_prefix.identity.file, without_prefix.identity.file);
}

#[test]
fn identity_matches_protocol_conformance_fixture() {
    assert_eq!(
        function_identity_id("src/render.tsx", "render", 42),
        "fallow:fn:cb4482d6aef7c79a"
    );
}

#[test]
fn inventory_function_emits_resolved_columns() {
    let func = InventoryFunction::from_entry("src/a.ts", "src/a.ts", sample_entry(), None);
    assert_eq!(func.identity.resolution, IdentityResolution::Resolved);
    assert_eq!(func.identity.start_column, Some(1));
    assert_eq!(func.identity.end_line, Some(50));
    assert_eq!(func.identity.end_column, Some(2));
    assert_eq!(
        func.identity.source_hash.as_deref(),
        Some("0123456789abcdef")
    );
}

#[test]
fn inventory_function_omits_complexity_when_unpaired() {
    let func = InventoryFunction::from_entry("src/a.ts", "src/a.ts", sample_entry(), None);
    assert_eq!(func.cyclomatic, None);
    assert_eq!(func.cognitive, None);
    // Optional + skip-if-none means the field is absent from the wire form,
    // so an older server and a non-complexity producer stay byte-compatible.
    let json = serde_json::to_string(&func).expect("serialize");
    assert!(
        !json.contains("cyclomatic"),
        "unpaired complexity must not appear on the wire: {json}"
    );
}

#[test]
fn complexity_populates_from_real_walk() {
    // Drive the actual walk+complexity pairing over a branchy function so a
    // regression in the source_hash join surfaces as a missing metric.
    let project = project_with_branchy_function();
    let config = upload_common::load_resolved_config(project.path()).unwrap();
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let functions = collect_inventory(&session, &include_all, None);
    let branchy = functions
        .iter()
        .find(|f| f.function_name == "branchy")
        .expect("branchy function present");
    let cyclomatic = branchy.cyclomatic.expect("cyclomatic populated from walk");
    assert!(
        cyclomatic >= 3,
        "branchy has multiple decision points, got cyclomatic {cyclomatic}"
    );
}

fn project_with_one_function() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"inv"}"#).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "export function boot() {\n  return 1;\n}\n",
    )
    .unwrap();
    dir
}

fn project_with_branchy_function() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"inv"}"#).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "export function branchy(x: number) {\n  if (x > 0) {\n    return 1;\n  } else if (x < 0) {\n    return -1;\n  }\n  return 0;\n}\n",
    )
    .unwrap();
    dir
}

/// Build a committed single-file git repo so `analyze_churn_cached` has real
/// history to read. Returns the temp dir; the committed file is `src/a.ts`.
fn git_repo_with_history() -> TempDir {
    let dir = tempfile::tempdir().expect("create temp repo");
    let root = dir.path();
    run_git(root, &["init", "-q"]);
    run_git(root, &["config", "commit.gpgsign", "false"]);
    run_git(root, &["config", "user.email", "review@example.com"]);
    run_git(root, &["config", "user.name", "Reviewer"]);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"inv"}"#).unwrap();
    std::fs::write(
        root.join("src/a.ts"),
        "export function one() {\n  return 1;\n}\n",
    )
    .unwrap();
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-qm", "first"]);
    std::fs::write(
        root.join("src/a.ts"),
        "export function one() {\n  return 2;\n}\n",
    )
    .unwrap();
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-qm", "second"]);
    dir
}

#[test]
fn churn_by_path_keys_match_prefixed_file_path() {
    let repo = git_repo_with_history();
    let config = upload_common::load_resolved_config(repo.path()).unwrap();
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let functions = collect_inventory(&session, &include_all, Some("/app"));
    let churn = collect_churn(&config, Some("/app"), &functions);
    // A committed, twice-edited file must appear keyed by the SAME prefixed
    // posix path the inventory functions carry, so the server can join them.
    let entry = churn
        .get("/app/src/a.ts")
        .expect("committed file present in churn map keyed by prefixed path");
    assert!(
        entry.commits.unwrap_or(0) >= 2,
        "two commits touched the file"
    );
    assert!(entry.author_count.unwrap_or(0) >= 1, "one author present");
    assert!(entry.last_commit_ts.is_some(), "recency timestamp present");
    assert!(entry.trend.is_some(), "trend present");
    // The prefixed inventory path and the churn key must use the same shape.
    let a_fn = functions
        .iter()
        .find(|f| f.file_path == "/app/src/a.ts")
        .expect("inventory function for src/a.ts");
    assert!(
        churn.contains_key(&a_fn.file_path),
        "inventory filePath {} must be a churn key",
        a_fn.file_path
    );
}

#[test]
fn churn_with_path_prefix_keeps_only_inventory_files() {
    let repo = git_repo_with_history();
    let root = repo.path();
    std::fs::write(root.join("README.md"), "# inv\n").unwrap();
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-qm", "docs"]);
    let config = upload_common::load_resolved_config(root).unwrap();
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let functions = collect_inventory(&session, &include_all, Some("/app"));
    let churn = collect_churn(&config, Some("/app"), &functions);
    let keys: Vec<&str> = churn.keys().map(String::as_str).collect();
    assert_eq!(keys, ["/app/src/a.ts"]);
}

#[test]
fn churn_is_empty_and_errorless_on_non_git_root() {
    // No `git init`: a plain directory must yield an empty churn map and no
    // error, so the enrichment degrades gracefully off a version-control
    // host.
    let project = project_with_one_function();
    let config = upload_common::load_resolved_config(project.path()).unwrap();
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let functions = collect_inventory(&session, &include_all, None);
    assert!(!functions.is_empty(), "fixture has an inventory function");
    let churn = collect_churn(&config, None, &functions);
    assert!(churn.is_empty(), "non-git root must produce empty churn");
}

#[test]
fn request_serializes_v2_version_and_churn_when_present() {
    let repo = git_repo_with_history();
    let config = upload_common::load_resolved_config(repo.path()).unwrap();
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let functions = collect_inventory(&session, &include_all, None);
    let churn_by_path = collect_churn(&config, None, &functions);
    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "deadbeef",
        functions: &functions,
        churn_by_path,
        ownership_by_path: BTreeMap::new(),
        caller_edges: BTreeMap::new(),
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize request");
    assert_eq!(json["version"], 2, "v2 version field present on the wire");
    assert_eq!(json["gitSha"], "deadbeef");
    assert!(
        json["churnByPath"].is_object(),
        "churnByPath present when git history exists"
    );
    let file_churn = &json["churnByPath"]["src/a.ts"];
    assert!(file_churn["commits"].is_number(), "commits emitted");
    assert!(
        file_churn["weightedCommits"].is_number(),
        "weightedCommits emitted"
    );
    assert!(file_churn["authorCount"].is_number(), "authorCount emitted");
    assert!(
        file_churn["lastCommitTs"].is_number(),
        "lastCommitTs emitted"
    );
    assert!(file_churn["trend"].is_string(), "trend emitted as a string");
}

#[test]
fn request_omits_churn_when_empty() {
    // A v2 request built off a non-git root must not emit `churnByPath` at
    // all, keeping the pre-enrichment wire shape for non-git uploads.
    let functions: Vec<InventoryFunction> = Vec::new();
    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "deadbeef",
        functions: &functions,
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges: BTreeMap::new(),
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize request");
    assert!(
        json.get("churnByPath").is_none(),
        "empty churn must be omitted from the wire"
    );
}

fn dry_run_args() -> UploadInventoryArgs {
    UploadInventoryArgs {
        project_id: Some("acme/web".to_owned()),
        git_sha: Some("abcdef1".to_owned()),
        api_endpoint: Some("http://localhost:3000".to_owned()),
        flags: UploadInventoryArgsFlags::ALLOW_DIRTY.with(UploadInventoryArgsFlags::DRY_RUN),

        ..UploadInventoryArgs::default()
    }
}

#[test]
fn run_dry_run_emits_inventory_and_exits_zero() {
    let project = project_with_one_function();
    // Explicit project_id + git_sha keep this env- and git-free.
    let code = run(&dry_run_args(), project.path(), &|| {
        crate::coverage::upload_common::test_run(project.path())
    });
    assert_eq!(code, ExitCode::SUCCESS);
}

#[test]
fn run_with_no_functions_is_a_validation_exit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name":"inv"}"#).unwrap();
    // Only a declaration file: the walker intentionally skips `*.d.ts`, so
    // the inventory is empty and run_inner returns a validation error.
    std::fs::write(
        root.join("src/types.d.ts"),
        "export declare const x: number;\n",
    )
    .unwrap();
    let code = run(&dry_run_args(), root, &|| {
        crate::coverage::upload_common::test_run(root)
    });
    assert_eq!(code, ExitCode::from(EXIT_VALIDATION));
}

fn entry(name: &str, line: u32, hash: &str) -> InventoryEntry {
    InventoryEntry {
        name: name.to_owned(),
        line,
        declaration_line: line,
        start_column: 1,
        end_line: line + 1,
        end_column: 2,
        source_hash: Some(hash.to_owned()),
        is_callback: false,
        module_binding: None,
    }
}

#[test]
fn attribute_caller_edges_matches_symbol_to_function_by_name() {
    let foo =
        InventoryFunction::from_entry("src/foo.ts", "src/foo.ts", entry("foo", 3, "h1"), None);
    let bar =
        InventoryFunction::from_entry("src/foo.ts", "src/foo.ts", entry("bar", 8, "h2"), None);
    let functions = vec![foo.clone(), bar.clone()];
    let edge = |importer: &str, symbol: &str| ImporterEdge {
        callee_file: "src/foo.ts".to_owned(),
        importer_file: importer.to_owned(),
        symbol: symbol.to_owned(),
    };
    let edges = vec![
        edge("src/a.ts", "foo"),
        edge("src/b.ts", "foo"),
        edge("src/c.ts", "missing"), // no function named "missing" -> ignored
        edge("src/d.ts", "*"),       // namespace import -> ignored
    ];

    let map = attribute_caller_edges(&functions, &edges);

    assert_eq!(map.truncated_functions, 0, "no fan-in reached the cap");
    let foo_sites = map
        .by_callee
        .get(&foo.identity.stable_id)
        .expect("foo has importer edges");
    assert_eq!(
        foo_sites
            .iter()
            .map(|s| s.file.as_str())
            .collect::<Vec<_>>(),
        vec!["src/a.ts", "src/b.ts"]
    );
    assert_eq!(foo_sites[0].symbols, vec!["foo".to_owned()]);
    // bar is never imported -> absent (never a placeholder entry).
    assert!(!map.by_callee.contains_key(&bar.identity.stable_id));
}

/// A callback that the walker names after the call that receives it
/// (`withRetry(async () => {})` gives the name `withRetry`) shares the name of
/// the exported function. No other file can import the callback, so an
/// import of `withRetry` must attribute only to the export.
#[test]
fn attribute_caller_edges_skips_callbacks_named_after_their_callee() {
    let source = "export const withRetry = async (task) => task();\n\
                  export const save = () => withRetry(async () => 1);\n\
                  export const load = () => withRetry(async () => 2);\n";
    let functions: Vec<InventoryFunction> =
        walk_instrumented_source(Path::new("src/retry.ts"), source)
            .0
            .into_iter()
            .map(|entry| InventoryFunction::from_entry("src/retry.ts", "src/retry.ts", entry, None))
            .collect();
    let same_name: Vec<&InventoryFunction> = functions
        .iter()
        .filter(|f| f.function_name == "withRetry")
        .collect();
    assert_eq!(same_name.len(), 3, "the export and two callbacks");
    let edge = ImporterEdge {
        callee_file: "src/retry.ts".to_owned(),
        importer_file: "src/client.ts".to_owned(),
        symbol: "withRetry".to_owned(),
    };

    let map = attribute_caller_edges(&functions, &[edge]);

    let export_id = &same_name[0].identity.stable_id;
    assert_eq!(same_name[0].line_number, 1);
    assert_eq!(
        map.by_callee.keys().collect::<Vec<_>>(),
        vec![export_id],
        "only the export gets the import edge"
    );
}

/// An import names the binding of an export, not the display name that the
/// walker gives a function.
#[test]
fn attribute_caller_edges_matches_the_module_binding() {
    let source = "export function g() {}\n\
                  Promise.resolve().then(function g() {});\n\
                  export const h = function inner() {};\n\
                  export default function one() {}\n\
                  const opts = { default() {}, save() {} };\n\
                  export { opts };\n";
    let functions: Vec<InventoryFunction> =
        walk_instrumented_source(Path::new("src/lib.ts"), source)
            .0
            .into_iter()
            .map(|entry| InventoryFunction::from_entry("src/lib.ts", "src/lib.ts", entry, None))
            .collect();
    let edges: Vec<ImporterEdge> = ["g", "h", "default", "save"]
        .into_iter()
        .map(|symbol| ImporterEdge {
            callee_file: "src/lib.ts".to_owned(),
            importer_file: "src/client.ts".to_owned(),
            symbol: symbol.to_owned(),
        })
        .collect();

    let map = attribute_caller_edges(&functions, &edges);

    let mut attributed: Vec<(&str, u32)> = functions
        .iter()
        .filter(|f| map.by_callee.contains_key(&f.identity.stable_id))
        .map(|f| (f.function_name.as_str(), f.line_number))
        .collect();
    attributed.sort_unstable();
    // `save` has no binding, so it matches by name. The method `default` and
    // the function expression `g` on line 2 get no edge.
    assert_eq!(
        attributed,
        vec![("g", 1), ("inner", 3), ("one", 4), ("save", 5)]
    );
}

#[test]
fn attribute_caller_edges_dedups_repeated_importer_symbol() {
    let foo =
        InventoryFunction::from_entry("src/foo.ts", "src/foo.ts", entry("foo", 1, "h1"), None);
    let edge = ImporterEdge {
        callee_file: "src/foo.ts".to_owned(),
        importer_file: "src/a.ts".to_owned(),
        symbol: "foo".to_owned(),
    };
    let map = attribute_caller_edges(std::slice::from_ref(&foo), &[edge.clone(), edge]);
    let sites = map
        .by_callee
        .get(&foo.identity.stable_id)
        .expect("foo edges");
    assert_eq!(sites.len(), 1, "same importer+symbol collapses to one site");
    assert_eq!(sites[0].symbols, vec!["foo".to_owned()]);
}

/// Fixture project with a known call graph: `src/math.ts` exports a branchy
/// `classify` plus an unimported `unused`, and two modules import
/// `classify`. Deliberately small and fully deterministic so the expected
/// edge list and complexity numbers can be asserted exactly.
fn project_with_known_call_graph() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"inv","type":"module"}"#,
    )
    .expect("write package");
    // cyclomatic 3 (1 + two `if`), cognitive 2 (two flat `if` statements).
    std::fs::write(
        root.join("src/math.ts"),
        "export function classify(x: number) {\n  if (x > 0) {\n    return 1;\n  }\n  if (x < 0) {\n    return -1;\n  }\n  return 0;\n}\n\nexport function unused() {\n  return 0;\n}\n",
    )
    .expect("write callee");
    std::fs::write(
        root.join("src/first.ts"),
        "import { classify } from './math';\nclassify(1);\n",
    )
    .expect("write first importer");
    std::fs::write(
        root.join("src/second.ts"),
        "import { classify } from './math';\nclassify(-1);\n",
    )
    .expect("write second importer");
    dir
}

#[test]
fn fixture_call_graph_round_trips_through_the_blob() {
    let project = project_with_known_call_graph();
    let config = upload_common::load_resolved_config(project.path()).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let include_all = PathScope::compile(&[], &[]).unwrap();
    let mut functions = collect_inventory(&session, &include_all, None);
    let (caller_edges, _) = collect_graph_context(&session, &include_all, &mut functions);
    let caller_edge_limits = caller_edges.limits();
    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION_WITH_CALLERS,
        git_sha: "deadbeef",
        functions: &functions,
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges: caller_edges.by_callee,
        caller_edge_limits,
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize request");

    assert_eq!(json["version"], 3);

    // Complexity travels per function with the exact numbers the health
    // pass computes for this fixture.
    let classify = json["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["functionName"] == "classify")
        .expect("classify present");
    assert_eq!(classify["cyclomatic"], 3, "1 + two if statements");
    assert_eq!(classify["cognitive"], 2, "two flat if statements");
    let classify_stable_id = classify["identity"]["stable_id"]
        .as_str()
        .expect("stable_id present")
        .to_owned();

    // The edge list is keyed by the callee stable_id and lists both
    // importers, in deterministic path order.
    let sites = json["callerEdges"][&classify_stable_id]
        .as_array()
        .expect("classify has importer edges");
    let files: Vec<&str> = sites
        .iter()
        .map(|site| site["file"].as_str().expect("file"))
        .collect();
    assert_eq!(files, vec!["src/first.ts", "src/second.ts"]);
    assert_eq!(sites[0]["symbols"][0], "classify");

    // An exported-but-unimported function gets no entry at all, never a
    // placeholder with zero sites.
    let unused = json["functions"]
        .as_array()
        .expect("functions array")
        .iter()
        .find(|f| f["functionName"] == "unused")
        .expect("unused present");
    let unused_stable_id = unused["identity"]["stable_id"]
        .as_str()
        .expect("stable_id present");
    assert!(json["callerEdges"].get(unused_stable_id).is_none());

    // Blob header carries the size guard so a reader can interpret fan-in.
    assert_eq!(
        json["callerEdgeLimits"]["maxSitesPerFunction"],
        MAX_CALLER_SITES_PER_FN
    );
    assert_eq!(
        json["callerEdgeLimits"]["maxSymbolsPerSite"],
        MAX_SYMBOLS_PER_CALLER_SITE
    );
    assert_eq!(json["callerEdgeLimits"]["truncatedFunctions"], 0);
}

#[test]
fn caller_edge_fan_in_is_capped_and_reported_in_the_header() {
    let callee = InventoryFunction::from_entry(
        "src/barrel.ts",
        "src/barrel.ts",
        entry("widely_used", 1, "h1"),
        None,
    );
    let over_cap = MAX_CALLER_SITES_PER_FN + 7;
    let edges: Vec<ImporterEdge> = (0..over_cap)
        .map(|index| ImporterEdge {
            callee_file: "src/barrel.ts".to_owned(),
            importer_file: format!("src/importer-{index:04}.ts"),
            symbol: "widely_used".to_owned(),
        })
        .collect();

    let attributed = attribute_caller_edges(std::slice::from_ref(&callee), &edges);

    let sites = attributed
        .by_callee
        .get(&callee.identity.stable_id)
        .expect("callee edges");
    assert_eq!(sites.len(), MAX_CALLER_SITES_PER_FN, "fan-in is capped");
    assert_eq!(attributed.truncated_functions, 1);
    let limits = attributed.limits().expect("limits present with edges");
    assert_eq!(
        limits.max_sites_per_function,
        u32::try_from(MAX_CALLER_SITES_PER_FN).unwrap()
    );
    assert_eq!(limits.truncated_functions, 1);
}

#[test]
fn caller_edge_fan_in_exactly_at_the_cap_is_not_reported_as_truncated() {
    let callee = InventoryFunction::from_entry(
        "src/barrel.ts",
        "src/barrel.ts",
        entry("widely_used", 1, "h1"),
        None,
    );
    let edges: Vec<ImporterEdge> = (0..MAX_CALLER_SITES_PER_FN)
        .map(|index| ImporterEdge {
            callee_file: "src/barrel.ts".to_owned(),
            importer_file: format!("src/importer-{index:04}.ts"),
            symbol: "widely_used".to_owned(),
        })
        .collect();

    let attributed = attribute_caller_edges(std::slice::from_ref(&callee), &edges);

    assert_eq!(
        attributed
            .by_callee
            .get(&callee.identity.stable_id)
            .expect("callee edges")
            .len(),
        MAX_CALLER_SITES_PER_FN
    );
    assert_eq!(
        attributed.truncated_functions, 0,
        "a fan-in that exactly fills the cap lost nothing"
    );
}

#[test]
fn caller_edge_limits_are_absent_without_caller_edges() {
    // A v1/v2 body (no caller edges) must not grow a header field: an older
    // server validates the pre-enrichment shape byte for byte.
    assert!(CallerEdges::default().limits().is_none());
    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "abc",
        functions: &[],
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges: BTreeMap::new(),
        caller_edge_limits: CallerEdges::default().limits(),
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize");
    assert!(json.get("callerEdgeLimits").is_none());
    assert!(json.get("callerEdges").is_none());
}

#[test]
fn caller_edges_serialize_as_camel_case_and_skip_when_empty() {
    let empty = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "abc",
        functions: &[],
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges: BTreeMap::new(),
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let value = serde_json::to_value(&empty).expect("serialize empty");
    assert!(
        value.get("callerEdges").is_none(),
        "empty caller edges must be omitted, got: {value}"
    );

    let mut caller_edges = BTreeMap::new();
    caller_edges.insert(
        "sid1".to_owned(),
        vec![CallerSitePayload {
            file: "src/a.ts".to_owned(),
            symbols: vec!["foo".to_owned()],
        }],
    );
    let populated = InventoryRequest {
        version: INVENTORY_BLOB_VERSION_WITH_CALLERS,
        git_sha: "abc",
        functions: &[],
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges,
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let value = serde_json::to_value(&populated).expect("serialize populated");
    assert_eq!(value["callerEdges"]["sid1"][0]["file"], "src/a.ts");
    assert_eq!(value["callerEdges"]["sid1"][0]["symbols"][0], "foo");
    assert_eq!(value["version"], 3);
}

#[test]
fn path_scope_rejects_invalid_include_glob() {
    let err = PathScope::compile(&["[".to_owned()], &[])
        .expect_err("invalid glob should be reported as validation");

    let UploadError::Validation(message) = err else {
        panic!("expected validation error, got {err:?}");
    };
    assert!(message.contains("invalid --include-paths"));
}

/// Next.js project with an API route and an admin page that both import
/// `classify`, plus a test file that imports it too.
fn project_with_scoped_routes() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let files = [
        (
            "package.json",
            r#"{"name":"inv","dependencies":{"next":"15.0.0","react":"19.0.0"}}"#,
        ),
        (
            "lib/math.ts",
            "export function classify(x: number) {\n  return x > 0 ? 1 : 0;\n}\n",
        ),
        (
            "lib/math.test.ts",
            "import { classify } from './math';\nexport function check() {\n  return classify(3);\n}\n",
        ),
        (
            "app/api/users/route.ts",
            "import { classify } from '../../../lib/math';\nexport function GET() {\n  return classify(1);\n}\n",
        ),
        (
            "app/admin/page.tsx",
            "import { classify } from '../../lib/math';\nexport default function Page() {\n  return classify(2);\n}\n",
        ),
    ];
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, content).expect("write fixture file");
    }
    dir
}

/// The files of the functions, of the importers of `classify`, and of the
/// routes, plus whether every `routeIds` entry names an uploaded route.
struct ScopedUpload {
    function_files: BTreeSet<String>,
    caller_files: Vec<String>,
    route_files: Vec<String>,
    route_ids_resolve: bool,
}

fn scoped_upload(root: &Path, include: &[&str], exclude: &[&str]) -> ScopedUpload {
    let owned = |globs: &[&str]| globs.iter().map(|g| (*g).to_owned()).collect::<Vec<_>>();
    let scope = PathScope::compile(&owned(include), &owned(exclude)).expect("scope compiles");
    let config = upload_common::load_resolved_config(root).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let mut functions = collect_inventory(&session, &scope, None);
    let (caller_edges, routes) = collect_graph_context(&session, &scope, &mut functions);
    let classify = functions
        .iter()
        .find(|f| f.function_name == "classify")
        .expect("classify is in scope");
    let caller_files = caller_edges
        .by_callee
        .get(&classify.identity.stable_id)
        .map_or_default(|sites| sites.iter().map(|s| s.file.clone()).collect());
    let route_ids: BTreeSet<&str> = routes.routes.iter().map(|r| r.id.as_str()).collect();
    ScopedUpload {
        function_files: functions.iter().map(|f| f.identity.file.clone()).collect(),
        caller_files,
        route_files: routes.routes.iter().map(|r| r.file.clone()).collect(),
        route_ids_resolve: functions
            .iter()
            .flat_map(|f| &f.route_ids)
            .all(|id| route_ids.contains(id.as_str())),
    }
}

#[test]
fn excluded_files_are_not_callers_or_routes() {
    let project = project_with_scoped_routes();
    let all = scoped_upload(project.path(), &[], &[]);
    assert_eq!(
        all.caller_files,
        vec![
            "app/admin/page.tsx",
            "app/api/users/route.ts",
            "lib/math.test.ts"
        ],
        "without a scope every importer is a caller"
    );
    assert_eq!(all.route_files.len(), 2);

    let scoped = scoped_upload(project.path(), &[], &["app/admin/**", "**/*.test.ts"]);
    assert_eq!(scoped.caller_files, vec!["app/api/users/route.ts"]);
    assert_eq!(scoped.route_files, vec!["app/api/users/route.ts"]);
    assert!(
        scoped.route_ids_resolve,
        "routeIds name only uploaded routes"
    );
}

#[test]
fn include_paths_scope_functions_callers_and_routes() {
    let project = project_with_scoped_routes();
    let scoped = scoped_upload(project.path(), &["app/api/**", "lib/math.ts"], &[]);
    assert_eq!(
        scoped.function_files,
        BTreeSet::from([
            "app/api/users/route.ts".to_owned(),
            "lib/math.ts".to_owned()
        ])
    );
    assert_eq!(scoped.caller_files, vec!["app/api/users/route.ts"]);
    assert_eq!(scoped.route_files, vec!["app/api/users/route.ts"]);
    assert!(scoped.route_ids_resolve);

    // An exclude wins over an include.
    let narrowed = scoped_upload(project.path(), &["app/**", "lib/**"], &["app/admin/**"]);
    assert!(!narrowed.function_files.contains("app/admin/page.tsx"));
    assert!(narrowed.function_files.contains("lib/math.test.ts"));
    assert_eq!(
        narrowed.caller_files,
        vec!["app/api/users/route.ts", "lib/math.test.ts"]
    );
    assert_eq!(narrowed.route_files, vec!["app/api/users/route.ts"]);
}

/// The in-scope route keeps its id on `classify`, also when the scope drops
/// another route that reaches the same function.
#[test]
fn in_scope_function_keeps_only_in_scope_route_ids() {
    let project = project_with_scoped_routes();
    let config = upload_common::load_resolved_config(project.path()).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let scope = PathScope::compile(&[], &["app/admin/**".to_owned()]).expect("scope");
    let mut functions = collect_inventory(&session, &scope, None);
    let (_, routes) = collect_graph_context(&session, &scope, &mut functions);
    let classify = functions
        .iter()
        .find(|f| f.function_name == "classify")
        .expect("classify");
    assert_eq!(routes.routes.len(), 1);
    assert_eq!(classify.route_ids, vec![routes.routes[0].id.clone()]);
}

/// A route in scope reaches a function through an excluded file: the route id
/// stays on the function, and the excluded file is no caller.
#[test]
fn route_reach_passes_through_an_excluded_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let files = [
        (
            "package.json",
            r#"{"name":"inv","dependencies":{"next":"15.0.0","react":"19.0.0"}}"#,
        ),
        (
            "lib/math.ts",
            "export function classify(x: number) {\n  return x > 0 ? 1 : 0;\n}\n",
        ),
        (
            "vendor/bridge.ts",
            "import { classify } from '../lib/math';\nexport function bridge() {\n  return classify(1);\n}\n",
        ),
        (
            "app/api/users/route.ts",
            "import { bridge } from '../../../vendor/bridge';\nexport function GET() {\n  return bridge();\n}\n",
        ),
    ];
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, content).expect("write fixture file");
    }
    let scoped = scoped_upload(root, &[], &["vendor/**"]);
    assert!(!scoped.function_files.contains("vendor/bridge.ts"));
    assert!(
        scoped.caller_files.is_empty(),
        "the only importer is excluded"
    );
    assert_eq!(scoped.route_files, vec!["app/api/users/route.ts"]);

    let config = upload_common::load_resolved_config(root).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config).expect("session");
    let scope = PathScope::compile(&[], &["vendor/**".to_owned()]).expect("scope");
    let mut functions = collect_inventory(&session, &scope, None);
    let (_, routes) = collect_graph_context(&session, &scope, &mut functions);
    let classify = functions
        .iter()
        .find(|f| f.function_name == "classify")
        .expect("classify");
    assert_eq!(classify.route_ids, vec![routes.routes[0].id.clone()]);
}

#[test]
fn include_paths_follow_the_config_glob_rules() {
    let scope = PathScope::compile(&["src/*.ts".to_owned()], &[]).expect("scope");
    assert!(scope.contains("src/a.ts"));
    assert!(!scope.contains("src/private/a.ts"), "* stays in one folder");

    let dotted = PathScope::compile(&["./src/**".to_owned()], &[]).expect("scope");
    assert!(dotted.contains("src/a.ts"), "a leading ./ is accepted");

    // Excludes keep the older rule, where `*` also crosses folders.
    let exclude = PathScope::compile(&[], &["src/*.ts".to_owned()]).expect("scope");
    assert!(!exclude.contains("src/private/a.ts"));
}

fn project_with_codeowners(codeowners_rel: &str, codeowners_body: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let files = [
        ("package.json", r#"{"name":"inv"}"#),
        (
            "src/owned.ts",
            "export function ownedOne() { return 1; }\nexport function ownedTwo() { return 2; }\n",
        ),
        ("src/multi.ts", "export function multi() { return 3; }\n"),
        (
            "src/generated/auto.ts",
            "export function generated() { return 4; }\n",
        ),
        (
            "other/unowned.ts",
            "export function unowned() { return 5; }\n",
        ),
        (codeowners_rel, codeowners_body),
    ];
    for (rel, content) in files {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, content).expect("write fixture file");
    }
    dir
}

#[test]
fn ownership_by_path_auto_discovers_and_omits_unowned_or_negated_files() {
    let project = project_with_codeowners(
        ".github/CODEOWNERS",
        "\
/src/ @team-core # primary team
/src/multi.ts @Alice @bob @alice # case-insensitive dedup
!/src/generated/
/other/unowned.ts
",
    );
    let config = upload_common::load_resolved_config(project.path()).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let scope = PathScope::compile(&[], &[]).expect("scope");
    let functions = collect_inventory(&session, &scope, None);

    let ownership = collect_ownership(&config, &functions);

    assert_eq!(
        ownership.get("src/owned.ts"),
        Some(&FileOwnershipPayload { owner_count: 1 })
    );
    assert_eq!(
        ownership.get("src/multi.ts"),
        Some(&FileOwnershipPayload { owner_count: 2 })
    );
    assert!(
        !ownership.contains_key("src/generated/auto.ts"),
        "GitLab negation must omit the file instead of emitting 0"
    );
    assert!(
        !ownership.contains_key("other/unowned.ts"),
        "ownerless rule must omit the file instead of emitting 0"
    );

    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "deadbeef",
        functions: &functions,
        churn_by_path: BTreeMap::new(),
        ownership_by_path: ownership,
        caller_edges: BTreeMap::new(),
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize request");
    assert_eq!(
        json["ownershipByPath"],
        serde_json::json!({
            "src/multi.ts": { "ownerCount": 2 },
            "src/owned.ts": { "ownerCount": 1 },
        })
    );
}

#[test]
fn ownership_by_path_uses_path_prefix_and_respects_scope() {
    let project = project_with_codeowners(
        ".github/CODEOWNERS",
        "/src/ @team-a @team-b\n/other/ @team-c\n",
    );
    let config = upload_common::load_resolved_config(project.path()).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let scope =
        PathScope::compile(&["src/**".to_owned()], &["src/multi.ts".to_owned()]).expect("scope");
    let functions = collect_inventory(&session, &scope, Some("/app"));

    let ownership = collect_ownership(&config, &functions);

    let keys: Vec<&str> = ownership.keys().map(String::as_str).collect();
    assert_eq!(keys, ["/app/src/generated/auto.ts", "/app/src/owned.ts"]);
    assert_eq!(
        ownership.get("/app/src/owned.ts"),
        Some(&FileOwnershipPayload { owner_count: 2 })
    );
}

#[test]
fn ownership_by_path_uses_configured_codeowners_path() {
    let project = project_with_codeowners("custom/OWNERS", "* @owner-a @owner-b\n");
    std::fs::write(
        project.path().join(".fallowrc.json"),
        r#"{"codeowners": "custom/OWNERS"}"#,
    )
    .expect("write config");
    let config = upload_common::load_resolved_config(project.path()).expect("config loads");
    let session = AnalysisSession::from_resolved_config(config.clone()).expect("session");
    let scope = PathScope::compile(&[], &[]).expect("scope");
    let functions = collect_inventory(&session, &scope, None);

    let ownership = collect_ownership(&config, &functions);
    assert_eq!(
        ownership.get("src/owned.ts"),
        Some(&FileOwnershipPayload { owner_count: 2 })
    );
}

#[test]
fn ownership_by_path_degrades_gracefully_when_missing_or_malformed() {
    let scope = PathScope::compile(&[], &[]).expect("scope");

    // Absent auto-discovered CODEOWNERS omits `ownershipByPath`.
    let no_owners = project_with_one_function();
    let no_owners_cfg = upload_common::load_resolved_config(no_owners.path()).expect("config");
    let no_owners_session =
        AnalysisSession::from_resolved_config(no_owners_cfg.clone()).expect("session");
    let no_owners_fns = collect_inventory(&no_owners_session, &scope, None);
    assert!(collect_ownership(&no_owners_cfg, &no_owners_fns).is_empty());

    // Missing configured `codeowners` path warns and still prepares the upload.
    let missing_cfg = project_with_one_function();
    std::fs::write(
        missing_cfg.path().join(".fallowrc.json"),
        r#"{"codeowners": "does-not-exist/CODEOWNERS"}"#,
    )
    .expect("write config");
    let prepared_missing = prepare_inventory_upload(&dry_run_args(), missing_cfg.path(), &|| {
        crate::coverage::upload_common::test_run(missing_cfg.path())
    })
    .expect("missing configured CODEOWNERS must not fail upload");
    assert!(prepared_missing.ownership_by_path.is_empty());

    // Malformed CODEOWNERS warns and still prepares the upload.
    let malformed = project_with_codeowners(
        ".github/CODEOWNERS",
        &format!("{} @owner\n", "*a".repeat(33)),
    );
    let prepared_malformed = prepare_inventory_upload(&dry_run_args(), malformed.path(), &|| {
        crate::coverage::upload_common::test_run(malformed.path())
    })
    .expect("malformed CODEOWNERS must not fail upload");
    assert!(prepared_malformed.ownership_by_path.is_empty());
}

#[test]
fn ownership_by_path_clamps_owner_count_to_server_bound() {
    let owners = (0..=MAX_OWNERS_PER_FILE)
        .map(|i| format!("@owner-{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let codeowners = CodeOwners::parse(&format!("* {owners}\n")).expect("parse");
    let func = InventoryFunction::from_entry("src/a.ts", "src/a.ts", sample_entry(), None);
    let ownership = ownership_to_payload(&codeowners, &[func]);
    assert_eq!(
        ownership.get("src/a.ts"),
        Some(&FileOwnershipPayload {
            owner_count: MAX_OWNERS_PER_FILE,
        })
    );
}

#[test]
fn request_omits_ownership_by_path_when_empty() {
    let request = InventoryRequest {
        version: INVENTORY_BLOB_VERSION,
        git_sha: "deadbeef",
        functions: &[],
        churn_by_path: BTreeMap::new(),
        ownership_by_path: BTreeMap::new(),
        caller_edges: BTreeMap::new(),
        caller_edge_limits: None,
        routes: &[],
        route_limits: None,
    };
    let json = serde_json::to_value(&request).expect("serialize request");
    assert!(
        json.get("ownershipByPath").is_none(),
        "empty ownershipByPath must be omitted from the wire"
    );
}
