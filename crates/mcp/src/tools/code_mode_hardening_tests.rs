use super::code_mode_rust::execute_code_mode_off_rust;
use super::*;

#[test]
fn oversized_code_is_rejected_before_runtime() {
    let output = execute_code_mode_off_rust(
        "fallow".to_string(),
        CodeExecuteParams {
            code: "x".repeat(MAX_CODE_BYTES + 1),
            root: None,
            timeout_ms: Some(1_000),
            max_output_bytes: Some(10_000),
        },
        None,
    )
    .expect_err("oversized snippets should be rejected");

    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(json["ok"].as_bool(), Some(false));
    assert!(
        json["error"]
            .as_str()
            .is_some_and(|error| error.contains("exceeded 20000 bytes"))
    );
    assert_eq!(json["calls"].as_array().map(Vec::len), Some(0));
}

#[test]
fn dispatch_host_call_rejects_oversized_in_process_result() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let err = dispatch_host_call(
        "/definitely/not/fallow",
        CodeModeTool::FallowExplain,
        serde_json::json!({ "rule": "unused-export" }),
        deadline,
        None,
        32,
    )
    .expect_err("in-process result above max_output_bytes must be rejected");
    assert_eq!(err, "code mode host output exceeded 32 bytes");
}

#[test]
fn default_root_is_injected_into_object_params() {
    let params = merge_default_root(r#"{"sections":["files"]}"#, Some("/tmp/project")).unwrap();
    assert_eq!(params["root"], "/tmp/project");
    assert_eq!(params["sections"][0], "files");
}

#[test]
fn explicit_root_wins_over_default_root() {
    let params = merge_default_root(r#"{"root":"/tmp/other"}"#, Some("/tmp/project")).unwrap();
    assert_eq!(params["root"], "/tmp/other");
}

#[test]
fn non_object_params_are_rejected() {
    let err = merge_default_root("[]", Some("/tmp/project")).unwrap_err();
    assert!(err.contains("params must be an object"));
}
