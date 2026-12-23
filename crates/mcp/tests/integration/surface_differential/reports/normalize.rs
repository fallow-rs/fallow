//! The only measurements that vary are `elapsed_ms` at the root and in
//! `dead_code`, or in `architecture` when that section holds the shared analysis,
//! plus `_meta.type_aware.elapsed_ms` and its three phase times.
//! A CLI process also assigns `_meta.telemetry.analysis_run_id`. Inspect
//! nests separate reports under `evidence.{dead_code,security,trace_file,
//! impact_closure}.data`. Symbol inspections also attach the run id to
//! `evidence.{trace_export,symbol_chain}.data`.

use serde_json::{Value, json};

pub(super) fn report(mut value: Value) -> Value {
    normalize_run(&mut value);
    for path in [
        "/dead_code",
        "/architecture",
        "/evidence/dead_code/data",
        "/evidence/security/data",
        "/evidence/trace_file/data",
        "/evidence/impact_closure/data",
    ] {
        if let Some(run) = value.pointer_mut(path) {
            normalize_run(run);
        }
    }
    for path in ["/evidence/trace_export/data", "/evidence/symbol_chain/data"] {
        if let Some(run) = value.pointer_mut(path) {
            normalize_telemetry(run);
        }
    }
    // MCP omits static documentation prose from `_meta` because MCP serves
    // `explain` and `fallow://` resources. Strip the same keys before comparing
    // CLI reports with MCP and Node reports.
    normalize_static_meta(&mut value);
    value
}

const STATIC_META_KEYS: &[&str] = &[
    "docs",
    "field_definitions",
    "metrics",
    "rules",
    "feature_flags",
];
const NESTED_META_SECTIONS: &[&str] = &[
    "dead_code",
    "duplication",
    "health",
    "architecture",
    "security",
];

fn normalize_static_meta(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    if let Some(meta) = obj.get_mut("_meta").and_then(Value::as_object_mut) {
        for key in STATIC_META_KEYS {
            meta.remove(*key);
        }
        for section in NESTED_META_SECTIONS {
            if let Some(nested) = meta.get_mut(*section).and_then(Value::as_object_mut) {
                for key in STATIC_META_KEYS {
                    nested.remove(*key);
                }
                if nested.is_empty() {
                    meta.remove(*section);
                }
            }
        }
        if meta.is_empty() {
            obj.remove("_meta");
        }
    }
    for (key, child) in obj.iter_mut() {
        if key != "_meta" {
            normalize_static_meta(child);
        }
    }
}

fn normalize_run(run: &mut Value) {
    for path in [
        "/elapsed_ms",
        "/_meta/type_aware/elapsed_ms",
        "/_meta/type_aware/phase_timings_ms/project_setup",
        "/_meta/type_aware/phase_timings_ms/diagnostics",
        "/_meta/type_aware/phase_timings_ms/symbol_scan",
    ] {
        if let Some(ms) = run.pointer_mut(path) {
            assert!(ms.is_number(), "{path}: {ms}");
            *ms = json!(0);
        }
    }
    normalize_telemetry(run);
}

fn normalize_telemetry(run: &mut Value) {
    if let Some(telemetry) = run
        .pointer_mut("/_meta/telemetry")
        .and_then(Value::as_object_mut)
        && let Some(id) = telemetry.remove("analysis_run_id")
    {
        assert!(id.is_string());
        if telemetry.is_empty() {
            let meta = run["_meta"].as_object_mut().unwrap();
            meta.remove("telemetry");
            if meta.is_empty() {
                run.as_object_mut().unwrap().remove("_meta");
            }
        }
    }
}

// JSON has one number type. Node and Code Mode print an integral 2.0 as 2. Compare
// those spellings without rounding integers through a floating point value.
pub(super) fn equal_js(path: &str, expected: &Value, actual: &Value) {
    match (expected, actual) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                let child = format!("{path}/{key}");
                equal_js(
                    &child,
                    value,
                    b.get(key).unwrap_or_else(|| panic!("{child} missing")),
                );
            }
            for key in b.keys() {
                assert!(a.contains_key(key), "{path}/{key} unexpected");
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (index, (left, right)) in a.iter().zip(b).enumerate() {
                equal_js(&format!("{path}/{index}"), left, right);
            }
        }
        (Value::Number(a), Value::Number(b)) => assert_eq!(
            a.to_string().trim_end_matches(".0"),
            b.to_string().trim_end_matches(".0"),
            "{path}"
        ),
        _ => assert_eq!(expected, actual, "{path}"),
    }
}
