//! `fallow similar-code review --check-runtime`: the opt-in flag adds the
//! settings of the check and keeps the review and its exit code.

use std::fs;

use super::common::run_fallow_raw;

/// A complete discovery document with no candidates.
const EMPTY_CANDIDATES: &str = r#"{
  "kind": "similar-code",
  "schema_version": "1",
  "version": "0.0.0",
  "elapsed_ms": 0,
  "generation": {
    "extraction_semantics_version": 1,
    "embedding_semantics_version": 2,
    "provider": {"provider": "official-local-companion", "companion_version": "0.0.0", "protocol_version": 2, "source_left_machine": false},
    "model": {"model_id": "m", "revision": "r", "artifact_sha256": "0000000000000000000000000000000000000000000000000000000000000000", "license": "Apache-2.0", "dimensions": 768},
    "parameters": {"dtype": "f32", "pooling": "mean", "normalized": true, "batch_size": 8, "max_tokens": 1024, "parameter_sha256": "0000000000000000000000000000000000000000000000000000000000000000"},
    "scope": {"active": false, "paths": []},
    "threshold": 0.8,
    "min_lines": 3
  },
  "candidates": [],
  "completion": {
    "status": "complete",
    "phases": [],
    "limits": {"max_files": 1, "max_functions": 1, "max_source_bytes": 1, "max_function_bytes": 1, "max_batch_size": 1, "max_vector_bytes": 1, "max_comparisons": 1, "max_candidates": 1, "max_neighbors_per_function": 1, "timeout_ms": 1},
    "skips": [],
    "cache": {"status": "disabled", "hits": 0, "misses": 0, "writes": 0, "invalid_entries": 0},
    "provider_inference_ms": 0
  },
  "diagnostics": []
}"#;

#[test]
fn check_runtime_adds_its_settings_and_keeps_the_review_and_the_exit_code() {
    let dir = tempfile::tempdir().expect("temp dir");
    let candidates = dir.path().join("candidates.json");
    let verdicts = dir.path().join("verdicts.json");
    fs::write(&candidates, EMPTY_CANDIDATES).expect("candidates");
    fs::write(&verdicts, r#"{"schema_version":"1","verdicts":[]}"#).expect("verdicts");
    let review = |extra: &[&str]| {
        let mut args = vec![
            "similar-code",
            "review",
            "--candidates",
            candidates.to_str().expect("utf-8"),
            "--verdicts",
            verdicts.to_str().expect("utf-8"),
            "--format",
            "json",
            "--quiet",
        ];
        args.extend_from_slice(extra);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 0, "{}", output.stderr);
        serde_json::from_str::<serde_json::Value>(&output.stdout).expect("json")
    };

    let plain = review(&[]);
    assert!(plain.get("runtime_check").is_none(), "{plain}");

    let checked = review(&["--check-runtime"]);
    assert_eq!(
        checked["runtime_check"]["calls_per_function"], 4,
        "{checked}"
    );
    assert_eq!(checked["runtime_check"]["seed"], 1);
    assert_eq!(checked["runtime_check"]["confirmation_seed"], 2);
    assert_eq!(checked["candidates"], serde_json::json!([]));
}
