//! Tests of the result of a snippet, the parameters of its host calls, the
//! accepted shapes of a snippet, and the text of each error.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::execute_code_mode;
use super::super::tests::run_snippet;
use crate::params::CodeExecuteParams;

fn error_text(json: &Value) -> &str {
    json["error"].as_str().unwrap_or_default()
}

fn succeeds(code: &str) -> Value {
    let (ok, json, _) = run_snippet(code, 200_000);
    assert!(ok, "`{code}` must succeed: {json}");
    json["result"].clone()
}

fn fails(code: &str) -> String {
    let (ok, json, _) = run_snippet(code, 200_000);
    assert!(!ok, "`{code}` must fail: {json}");
    assert_eq!(json["ok"], false);
    error_text(&json).to_owned()
}

/// Run `code` with a short time limit. Returns the error and the run time.
fn fails_within(code: &str, timeout_ms: u64) -> (String, Duration) {
    let root = tempfile::tempdir().expect("temp dir");
    let started = Instant::now();
    let output = execute_code_mode(
        "fallow".to_owned(),
        CodeExecuteParams {
            code: code.to_owned(),
            root: Some(root.path().to_string_lossy().into_owned()),
            timeout_ms: Some(timeout_ms),
            max_output_bytes: None,
        },
        None,
    )
    .expect_err("the snippet must fail");
    let json: Value = serde_json::from_str(&output).expect("a JSON envelope");
    (error_text(&json).to_owned(), started.elapsed())
}

// ---- result ---------------------------------------------------------------

#[test]
fn a_string_cut_inside_an_emoji_keeps_the_rest_of_the_result() {
    assert_eq!(
        succeeds(r#"return { rows: [1, 2, 3], msg: "fix \u{1F600} now".slice(0, 5) };"#),
        json!({ "rows": [1, 2, 3], "msg": "fix \u{FFFD}" })
    );
}

#[test]
fn only_lone_surrogates_are_replaced() {
    assert_eq!(
        succeeds(
            r#"return {
                low: "\uDE00x",
                reversed: "\uDE00\uD83D",
                pair: "\uD83D\uDE00",
                high_then_pair: "\uD83D\uD83D\uDE00",
                escaped_text: "\\ud83d",
                ["key\uD83D"]: 1
            };"#
        ),
        json!({
            "low": "\u{FFFD}x",
            "reversed": "\u{FFFD}\u{FFFD}",
            "pair": "\u{1F600}",
            "high_then_pair": "\u{FFFD}\u{1F600}",
            "escaped_text": "\\ud83d",
            "key\u{FFFD}": 1
        })
    );
}

#[test]
fn a_result_nested_too_deep_is_an_error() {
    let error = fails("let a = 1; for (let i = 0; i < 130; i++) a = [a]; return a;");
    assert!(error.contains("code mode result"), "{error}");
    assert!(error.contains("nest"), "{error}");
}

/// The response wraps the result in one more object. A result at the limit of
/// the parser must still give a response that a client can parse.
#[test]
fn each_accepted_nesting_depth_gives_a_response_that_parses() {
    for depth in 120..=130 {
        let code = format!("let a = 1; for (let i = 0; i < {depth}; i++) a = [a]; return a;");
        // `run_snippet` panics when the response does not parse.
        let (ok, json, _) = run_snippet(&code, 200_000);
        assert_eq!(ok, !json["result"].is_null(), "depth {depth}: {json}");
    }
}

// ---- host-call parameters -------------------------------------------------

#[test]
fn each_form_of_a_non_finite_parameter_is_rejected() {
    for value in [
        "new Number(NaN)",
        "{ toJSON() { return NaN; } }",
        "{ valueOf() { return 1; }, toJSON() { return new Number(Infinity); } }",
    ] {
        for code in [
            format!(
                r#"return fallow.run("analyze", {{ kind: "duplication", threshold: {value} }});"#
            ),
            format!(r#"return fallow.analyze({{ kind: "duplication", threshold: {value} }});"#),
            format!(
                r#"return fallow.all([{{ tool: "analyze", params: {{ kind: "duplication", threshold: {value} }} }}]);"#
            ),
        ] {
            let error = fails(&code);
            assert!(error.contains("non-finite number"), "`{code}`: {error}");
            assert!(error.contains("threshold"), "`{code}`: {error}");
        }
    }
}

#[test]
fn a_parameter_getter_is_read_one_time() {
    let error = fails(
        r#"
        let reads = 0;
        const params = { kind: "duplication", get threshold() { return ++reads === 1 ? NaN : 5; } };
        return fallow.analyze(params);
        "#,
    );
    assert!(error.contains("non-finite number"), "{error}");

    let error = fails(
        r#"
        let reads = 0;
        const params = { get kind() { reads += 1; return "not-a-kind"; } };
        try { fallow.analyze(params); } catch {}
        throw new Error("reads: " + reads);
        "#,
    );
    assert_eq!(error, "reads: 1");
}

#[test]
fn a_non_finite_number_below_the_old_depth_limit_is_rejected() {
    let error = fails(
        "let q = { value: NaN }; for (let i = 0; i < 80; i++) q = { q }; return fallow.analyze(q);",
    );
    assert!(error.contains("non-finite number"), "{error}");
}

#[test]
fn a_parameter_error_names_the_place_of_the_number() {
    let error = fails(
        r#"return fallow.all([{ tool: "audit" }, { tool: "analyze", params: { list: [1, NaN] } }]);"#,
    );
    assert!(error.contains("`[1].params.list[1]`"), "{error}");
}

#[test]
fn a_snippet_cannot_replace_the_parameter_check() {
    let error = fails(
        r#"
        JSON.stringify = () => "{}";
        Number.isFinite = () => true;
        Reflect.apply = () => true;
        String.prototype.slice = () => "";
        return fallow.analyze({ kind: "duplication", threshold: NaN });
        "#,
    );
    assert!(error.contains("non-finite number"), "{error}");
}

#[test]
fn a_parameter_object_that_repeats_its_children_stops_at_the_value_limit() {
    let snippet = |call: &str| {
        format!("let q = {{}}; for (let i = 0; i < 60; i++) q = {{ a: q, b: q }}; return {call};")
    };
    for call in [
        "fallow.analyze(q)",
        r#"fallow.all([{ tool: "analyze", params: q }])"#,
    ] {
        let (error, elapsed) = fails_within(&snippet(call), 30_000);
        assert!(error.contains("more than"), "{call}: {error}");
        assert!(
            elapsed < Duration::from_secs(10),
            "{call} took {elapsed:?}, so the limit did not stop it"
        );
    }
}

#[test]
fn a_host_call_inside_a_parameter_getter_gives_a_clear_error() {
    for code in [
        r#"return fallow.run("explain", { get issue_type() { return fallow.run("explain", {}); } });"#,
        r"return fallow.explain({ toJSON() { return fallow.all([]); } });",
        r#"return fallow.all([{ tool: "explain", get params() { return fallow.explain({}); } }]);"#,
    ] {
        let error = fails(code);
        assert!(!error.contains("borrow"), "`{code}`: {error}");
        assert!(
            error.contains("while fallow reads the parameters"),
            "`{code}`: {error}"
        );
    }
}

#[test]
fn a_host_call_works_after_a_refused_nested_call() {
    let error = fails(
        r#"
        try { fallow.explain({ get a() { return fallow.explain({}); } }); } catch {}
        return fallow.run("no-such-tool", {});
        "#,
    );
    assert!(error.contains("no-such-tool"), "{error}");
}

// ---- snippet shapes -------------------------------------------------------

#[test]
fn a_body_can_start_with_a_function_or_a_parenthesis() {
    for (code, expected) in [
        ("function f() { return 1; }\nreturn f();", json!(1)),
        ("(() => 1)();\nreturn 2;", json!(2)),
        ("async function g() {}\nreturn 3;", json!(3)),
        (
            "functionName();\nfunction functionName() {}\nreturn 4;",
            json!(4),
        ),
        (
            "(function () {})();\nreturn root === undefined;",
            json!(false),
        ),
    ] {
        let root = tempfile::tempdir().expect("temp dir");
        let output = execute_code_mode(
            "fallow".to_owned(),
            CodeExecuteParams {
                code: code.to_owned(),
                root: Some(root.path().to_string_lossy().into_owned()),
                timeout_ms: None,
                max_output_bytes: None,
            },
            None,
        )
        .unwrap_or_else(|error| panic!("`{code}` must succeed: {error}"));
        let json: Value = serde_json::from_str(&output).expect("a JSON envelope");
        assert_eq!(json["result"], expected, "`{code}`");
    }
}

#[test]
fn a_function_expression_still_gets_the_host_api() {
    for code in [
        "({ fallow }) => typeof fallow.run",
        "({ fallow }) => typeof fallow.run;",
        "({ fallow }) => typeof fallow.run // the API",
        "function main({ fallow }) { return typeof fallow.run; }",
        "function ({ fallow }) { return typeof fallow.run; }",
    ] {
        assert_eq!(succeeds(code), json!("function"), "`{code}`");
    }
}

/// The parse of the first form must not run the snippet, or a snippet that is
/// valid in the second form only would run twice.
#[test]
fn a_snippet_runs_one_time() {
    let error = fails("(() => { throw new Error('ran'); })();\nreturn 1;");
    assert_eq!(error, "ran");
}

#[test]
fn a_syntax_error_in_a_body_names_the_error_of_the_body() {
    let error = fails("function f() { return 1; }\nreturn f(;");
    assert!(!error.contains("'return'"), "{error}");
}

// ---- thrown values and timeouts -------------------------------------------

#[test]
fn an_endless_getter_of_a_thrown_value_is_a_timeout() {
    for code in [
        "throw { get value() { for (;;) {} } };",
        "const e = new Error('x'); Object.defineProperty(e, 'message', { get() { for (;;) {} } }); throw e;",
    ] {
        let (error, _) = fails_within(code, 300);
        assert_eq!(error, "code mode execution timed out", "`{code}`");
    }
}

#[test]
fn a_parameter_getter_that_never_ends_is_a_timeout() {
    for call in [
        "fallow.analyze({ get kind() { for (;;) {} } })",
        "fallow.all([{ get tool() { for (;;) {} } }])",
    ] {
        let (error, _) = fails_within(&format!("return {call};"), 300);
        assert_eq!(error, "code mode execution timed out", "{call}");
    }
}

#[test]
fn a_getter_that_throws_reports_its_own_error() {
    for code in [
        "throw { get value() { throw new Error('inner'); } };",
        "return fallow.analyze({ get kind() { throw new Error('inner'); } });",
        "return fallow.all([{ get tool() { throw new Error('inner'); } }]);",
    ] {
        let error = fails(code);
        assert!(error.contains("inner"), "`{code}`: {error}");
    }
}

#[test]
fn a_thrown_message_cut_inside_an_emoji_is_kept() {
    let error = fails(r#"throw new Error("bad \u{1F600}".slice(0, 5));"#);
    assert_eq!(error, "bad \u{FFFD}");
}

// ---- refusal --------------------------------------------------------------

#[test]
fn an_empty_snippet_is_refused_before_it_starts() {
    for code in ["", " \n\t"] {
        let (error, _) = fails_within(code, 1_000);
        assert_eq!(error, "code mode snippet must not be empty", "{code:?}");
    }
}
