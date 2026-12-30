#[cfg(unix)]
use super::tests::run;
use super::tests::{host_with_spent_budget, server_binary};
use super::*;
use crate::tools::code_mode::{DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS};

#[cfg(unix)]
#[test]
fn snippet_process_clears_parent_environment() {
    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
        "parent test process must have CARGO_MANIFEST_DIR set"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let env_dump = dir.path().join("env.txt");
    let ready =
        format!(r#"{{"kind":"ready","protocol":{PROTOCOL_VERSION},"version":"{BUILD_VERSION}"}}"#);
    let done = r#"{"kind":"done","ok":true,"output":"done"}"#;
    let script = format!(
        "env > '{}'; printf '%s\\n' '{ready}'; read start; printf '%s\\n' '{done}'",
        env_dump.display()
    );
    let worker = CodeModeWorker::with_args(PathBuf::from("/bin/sh"), &["-c", &script]);
    run(&worker, "return 1;", MAX_TIMEOUT_MS, dir.path()).expect("snippet");
    let dumped = std::fs::read_to_string(&env_dump).expect("read env dump");
    let names: Vec<&str> = dumped
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .collect();
    for forbidden in ["CARGO_MANIFEST_DIR", "FALLOW_API_KEY", "HOME"] {
        assert!(
            !names.contains(&forbidden),
            "worker process must not inherit `{forbidden}` (present keys: {names:?})"
        );
    }
}

#[test]
fn host_call_to_outside_cargo_root_returns_scope_refusal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let allowed = dir.path().join("allowed");
    let outside_cargo = dir.path().join("outside-cargo");
    let inside_cargo = allowed.join("rust-member");
    std::fs::create_dir_all(&allowed).expect("allowed dir");
    std::fs::create_dir_all(&outside_cargo).expect("outside cargo dir");
    std::fs::create_dir_all(&inside_cargo).expect("inside cargo dir");
    std::fs::write(allowed.join("package.json"), r#"{"name":"allowed"}"#).expect("pkg");
    std::fs::write(outside_cargo.join("Cargo.toml"), "[workspace]\n")
        .expect("outside cargo manifest");
    std::fs::write(inside_cargo.join("Cargo.toml"), "[workspace]\n")
        .expect("inside cargo manifest");

    let scope = RootScope::for_listed(Some(std::slice::from_ref(&allowed)), &allowed);
    let tools = ServerScope::all();
    let access = HostAccess {
        roots: &scope,
        tools: &tools,
        allow_remote_extends: false,
    };
    let worker = CodeModeWorker::server_binary(server_binary());

    let single_code = format!(
        "return fallow.run('analyze', {{ root: {root:?} }});",
        root = outside_cargo.to_string_lossy(),
    );
    let single_err = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: single_code,
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        &allowed,
        access,
    )
    .expect_err("outside Cargo folder must be refused");
    assert!(
        single_err.contains("FALLOW_MCP_ROOT_OUTSIDE_SCOPE"),
        "expected root-scope refusal, got: {single_err}"
    );
    assert!(
        !single_err.contains("FALLOW_RUST_UNSUPPORTED_TOOL"),
        "must not leak Rust-workspace check before scope refusal: {single_err}"
    );

    let batch_code = format!(
        "return fallow.all([{{ tool: 'analyze', params: {{ root: {root:?} }} }}]);",
        root = outside_cargo.to_string_lossy(),
    );
    let batch_out = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: batch_code,
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        &allowed,
        access,
    )
    .expect("fallow.all returns per-element errors");
    assert!(
        batch_out.contains("FALLOW_MCP_ROOT_OUTSIDE_SCOPE"),
        "expected root-scope refusal in batch, got: {batch_out}"
    );
    assert!(
        !batch_out.contains("FALLOW_RUST_UNSUPPORTED_TOOL"),
        "must not leak Rust-workspace check in batch: {batch_out}"
    );

    let inside_code = format!(
        "return fallow.run('analyze', {{ root: {root:?} }});",
        root = inside_cargo.to_string_lossy(),
    );
    let inside_err = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: inside_code,
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        &allowed,
        access,
    )
    .expect_err("in-scope Cargo folder must still fail closed");
    assert!(
        inside_err.contains("FALLOW_RUST_UNSUPPORTED_TOOL"),
        "expected Rust-workspace refusal for in-scope Cargo dir, got: {inside_err}"
    );
}

#[test]
fn in_process_host_call_enforces_max_output_bytes_before_returning() {
    let mut host = host_with_spent_budget();
    host.dispatched = 0;
    let params = serde_json::json!({ "rule": "unused-export" });
    let single_err = host
        .call("explain", params.clone(), 16)
        .expect_err("oversized in-process result must be rejected before returning");
    assert!(
        single_err.contains("code mode host output exceeded 16 bytes"),
        "unexpected error: {single_err}"
    );

    let outcomes = host.batch(
        vec![WireCall {
            tool: "explain".to_string(),
            params,
        }],
        16,
    );
    let batch_err = outcomes[0]
        .result
        .as_ref()
        .expect_err("oversized in-process batch result must be rejected");
    assert!(
        batch_err.contains("code mode host output exceeded 16 bytes"),
        "unexpected batch error: {batch_err}"
    );
}

#[test]
fn refused_single_host_calls_do_not_consume_dispatch_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let allowed = dir.path().join("allowed");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&allowed).expect("allowed dir");
    std::fs::create_dir_all(&outside).expect("outside dir");
    std::fs::write(allowed.join("package.json"), r#"{"name":"allowed"}"#).expect("pkg");

    let scope = RootScope::for_listed(Some(std::slice::from_ref(&allowed)), &allowed);
    let tools = ServerScope::all();
    let access = HostAccess {
        roots: &scope,
        tools: &tools,
        allow_remote_extends: false,
    };
    let worker = CodeModeWorker::server_binary(server_binary());

    let rules = [
        "unused-file",
        "unused-export",
        "unused-type",
        "unused-dependency",
        "unused-dev-dependency",
        "unused-enum-member",
        "unused-class-member",
        "circular-dependency",
    ];
    let single_code = format!(
        "const refused = [];\n\
         for (let i = 0; i < 2; i++) {{\n\
           try {{ fallow.run('analyze', {{ root: {outside:?} }}); }} catch (e) {{ refused.push(String(e)); }}\n\
         }}\n\
         const ok = {rules:?}.map((rule) => fallow.explain({{ rule }}).id);\n\
         return {{ refused: refused.length, ok: ok.length }};",
        outside = outside.to_string_lossy(),
    );
    let output = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: single_code,
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(200_000),
        },
        None,
        &allowed,
        access,
    )
    .expect("refused single calls must leave all 8 dispatch slots available");
    let envelope: serde_json::Value = serde_json::from_str(&output).expect("envelope");
    assert_eq!(envelope["result"]["refused"], 2, "{envelope}");
    assert_eq!(envelope["result"]["ok"], 8, "{envelope}");
}

#[test]
fn refused_batch_neighbor_does_not_shrink_admitted_output_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let allowed = dir.path().join("allowed");
    let inside_cargo = allowed.join("rust-member");
    std::fs::create_dir_all(&allowed).expect("allowed dir");
    std::fs::create_dir_all(&inside_cargo).expect("inside cargo dir");
    std::fs::write(allowed.join("package.json"), r#"{"name":"allowed"}"#).expect("pkg");
    std::fs::write(inside_cargo.join("Cargo.toml"), "[workspace]\n").expect("cargo");

    let scope = RootScope::for_listed(Some(std::slice::from_ref(&allowed)), &allowed);
    let tools = ServerScope::all();
    let access = HostAccess {
        roots: &scope,
        tools: &tools,
        allow_remote_extends: false,
    };
    let worker = CodeModeWorker::server_binary(server_binary());

    let probe = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: "return JSON.stringify(fallow.explain({ rule: 'unused-export' })).length;"
                .to_string(),
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        &allowed,
        access,
    )
    .expect("measure explain length");
    let explain_len = serde_json::from_str::<serde_json::Value>(&probe).expect("probe")["result"]
        .as_u64()
        .expect("len") as usize;
    let tight_cap = explain_len + 64;
    assert!(tight_cap / 2 < explain_len);

    let batch_code = format!(
        "const res = fallow.all([\n\
           {{ tool: 'analyze', params: {{ root: {cargo:?} }} }},\n\
           {{ tool: 'explain', params: {{ rule: 'unused-export' }} }}\n\
         ]);\n\
         return {{ refusedOk: res[0].ok, explainOk: res[1].ok, id: res[1].value?.id }};",
        cargo = inside_cargo.to_string_lossy(),
    );
    let batch_out = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: batch_code,
            root: Some(allowed.to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(tight_cap),
        },
        None,
        &allowed,
        access,
    )
    .expect("admitted neighbor must receive full output budget after neighbor refusal");
    let batch_json: serde_json::Value = serde_json::from_str(&batch_out).expect("batch json");
    assert_eq!(batch_json["result"]["refusedOk"], false, "{batch_json}");
    assert_eq!(batch_json["result"]["explainOk"], true, "{batch_json}");
    assert_eq!(
        batch_json["result"]["id"], "fallow/unused-export",
        "{batch_json}"
    );
}

#[test]
fn code_mode_refuses_allow_remote_extends_without_server_opt_in() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("package.json"), r#"{"name":"remote-gate"}"#).expect("pkg");
    let scope = RootScope::for_listed(Some(&[dir.path().to_path_buf()]), dir.path());
    let tools = ServerScope::all();
    let access = HostAccess {
        roots: &scope,
        tools: &tools,
        allow_remote_extends: false,
    };
    let worker = CodeModeWorker::server_binary(server_binary());

    let single_err = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: "return fallow.analyze({ kind: 'dead-code', allow_remote_extends: true });"
                .to_string(),
            root: Some(dir.path().to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        dir.path(),
        access,
    )
    .expect_err("allow_remote_extends must be refused when server opt-in is off");
    assert!(
        single_err.contains(crate::root_scope::REMOTE_EXTENDS_DISABLED_CODE),
        "{single_err}"
    );

    let batch_out = execute_isolated_in(
        Some(&worker),
        "fallow".to_string(),
        CodeExecuteParams {
            code: "return fallow.all([{ tool: 'analyze', params: { kind: 'dead-code', allow_remote_extends: true } }]);"
                .to_string(),
            root: Some(dir.path().to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        None,
        dir.path(),
        access,
    )
    .expect("fallow.all returns per-element errors");
    assert!(
        batch_out.contains(crate::root_scope::REMOTE_EXTENDS_DISABLED_CODE),
        "{batch_out}"
    );
}

#[tokio::test]
async fn code_mode_concurrency_cap_bounds_parallel_calls() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("package.json"), r#"{"name":"cm-cap"}"#).expect("pkg");
    let root = Some(dir.path().to_string_lossy().into_owned());
    let concurrency = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let worker = CodeModeWorker::server_binary(server_binary());

    // Hold the sole shared permit (as a direct analysis call or another
    // code_execute call would) and verify a waiting code_execute respects its
    // timeout without starting a snippet.
    let held_permit = std::sync::Arc::clone(&concurrency)
        .acquire_owned()
        .await
        .expect("acquire permit");
    let timed_out = run_code_mode_isolated_limited(CodeModeRun {
        concurrency: std::sync::Arc::clone(&concurrency),
        worker: Some(worker.clone()),
        binary: "fallow".to_string(),
        params: CodeExecuteParams {
            code: "return 42;".to_string(),
            root: root.clone(),
            timeout_ms: Some(80),
            max_output_bytes: Some(100_000),
        },
        request: None,
        roots: RootScope::Any,
        tools: ServerScope::all(),
        allow_remote_extends: false,
    })
    .await
    .expect("structured timeout result")
    .expect_err("must time out while shared semaphore is saturated");
    assert!(timed_out.contains("timed out"), "{timed_out}");

    // Also verify cancellation while waiting on the shared permit stops at once.
    let token = CancellationToken::new();
    let cancel_token = token.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        cancel_token.cancel();
    });
    let cancelled = run_code_mode_isolated_limited(CodeModeRun {
        concurrency: std::sync::Arc::clone(&concurrency),
        worker: Some(worker.clone()),
        binary: "fallow".to_string(),
        params: CodeExecuteParams {
            code: "return 42;".to_string(),
            root: root.clone(),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        request: Some(token),
        roots: RootScope::Any,
        tools: ServerScope::all(),
        allow_remote_extends: false,
    })
    .await
    .expect("structured cancel result")
    .expect_err("must cancel while waiting for shared permit");
    canceller.await.expect("canceller");
    assert!(cancelled.contains("cancelled"), "{cancelled}");

    // Release the permit and run two concurrent code_execute calls through the
    // 1-permit limiter: both must complete cleanly in turn.
    drop(held_permit);
    let make_call = |value: u32| {
        run_code_mode_isolated_limited(CodeModeRun {
            concurrency: std::sync::Arc::clone(&concurrency),
            worker: Some(worker.clone()),
            binary: "fallow".to_string(),
            params: CodeExecuteParams {
                code: format!("return {value};"),
                root: root.clone(),
                timeout_ms: Some(MAX_TIMEOUT_MS),
                max_output_bytes: Some(100_000),
            },
            request: None,
            roots: RootScope::Any,
            tools: ServerScope::all(),
            allow_remote_extends: false,
        })
    };
    let (first, second) = tokio::join!(make_call(1), make_call(2));
    let first: serde_json::Value =
        serde_json::from_str(&first.expect("first ok").expect("first snippet ok")).unwrap();
    let second: serde_json::Value =
        serde_json::from_str(&second.expect("second ok").expect("second snippet ok")).unwrap();
    assert_eq!(first["result"], 1);
    assert_eq!(second["result"], 2);
}

/// The snippet process gets only the time that the wait for the permit left.
/// Its envelope reports that limit. A slow machine lowers the value, but only a
/// stall of more than 24 seconds takes it to the default limit.
#[tokio::test]
async fn code_mode_wait_and_execution_share_one_deadline() {
    const HOLD: Duration = Duration::from_millis(500);

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("package.json"), r#"{"name":"cm-deadline"}"#).expect("pkg");
    let concurrency = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let permit = std::sync::Arc::clone(&concurrency)
        .acquire_owned()
        .await
        .expect("acquire permit");
    let call = run_code_mode_isolated_limited(CodeModeRun {
        concurrency,
        worker: Some(CodeModeWorker::server_binary(server_binary())),
        binary: "fallow".to_string(),
        params: CodeExecuteParams {
            code: "return 1;".to_string(),
            root: Some(dir.path().to_string_lossy().into_owned()),
            timeout_ms: Some(MAX_TIMEOUT_MS),
            max_output_bytes: Some(100_000),
        },
        request: None,
        roots: RootScope::Any,
        tools: ServerScope::all(),
        allow_remote_extends: false,
    });
    let release = async move {
        tokio::time::sleep(HOLD).await;
        drop(permit);
    };
    // `biased` polls the call first, so its deadline starts before the hold.
    let (output, ()) = tokio::join!(biased; call, release);
    let output = output
        .expect("structured result")
        .expect("the snippet must complete");
    let envelope: serde_json::Value = serde_json::from_str(&output).expect("envelope");
    let snippet_limit = envelope["limits"]["timeout_ms"]
        .as_u64()
        .expect("snippet time limit");
    let hold_ms = u64::try_from(HOLD.as_millis()).expect("hold in milliseconds");
    assert!(
        snippet_limit <= MAX_TIMEOUT_MS - hold_ms,
        "the wait must reduce the time of the snippet, got {snippet_limit} ms"
    );
    // Without a limit from the server, the snippet process uses the default.
    assert!(
        snippet_limit > DEFAULT_TIMEOUT_MS,
        "the snippet process must get the limit of the call, got {snippet_limit} ms"
    );
}
