//! Integration tests for opt-in per-function wall-time instrumentation:
//! sync and async self/total time, error and unhandled-rejection preservation,
//! cross-file sync stacks, sampling fast path, function shapes, source maps,
//! and scoping edge cases.

use std::process::Command;

use fallow_coverage_extensions::{
    ExtensionError, ExtensionOptions, WALL_TIME_VARIABLE, WallTimeOptions,
};
use oxc_coverage_instrument::InstrumentOptions;
use serde_json::Value;

use crate::common::{assert_reparses, eval_in_node_worker, instrument};

fn wall_time(sample_rate: f64) -> ExtensionOptions {
    ExtensionOptions::default().with_wall_time(Some(WallTimeOptions::new(sample_rate)))
}

fn instrumented(source: &str, filename: &str, options: &ExtensionOptions) -> String {
    let result = instrument(source, filename, options).expect("instrument");
    assert_reparses(&result.code, filename);
    result.code
}

/// Execute `code` followed by `driver` in an isolated `vm.Context` inside the
/// shared Node worker and parse the JSON it prints.
fn run_node(code: &str, driver: &str) -> Value {
    let script = format!("{code}\n;(async () => {{ {driver} }})()");
    let output = eval_in_node_worker(&script);
    assert!(output.ok, "node failed: {}", output.stderr);
    serde_json::from_str(&output.stdout).expect("driver prints JSON")
}

/// Spawn a fresh Node process for tests that observe process-level
/// `unhandledRejection` hooks.
fn run_node_isolated_process(code: &str, driver: &str) -> Value {
    let script = format!(
        "{code}\n;(async () => {{ {driver} }})().catch((error) => {{ console.error(error); process.exit(1); }});"
    );
    let output = Command::new("node")
        .arg("--input-type=commonjs")
        .arg("--eval")
        .arg(script)
        .output()
        .expect("node must be available");
    assert!(
        output.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("driver prints JSON")
}

/// The `fnMap` id string of the function named `name`.
fn fn_id(source: &str, filename: &str, options: &ExtensionOptions, name: &str) -> String {
    let result = instrument(source, filename, options).expect("instrument");
    result
        .coverage_map
        .fn_map
        .iter()
        .find(|(_, entry)| entry.name == name)
        .map_or_else(
            || panic!("no fnMap entry named {name}"),
            |(id, _)| id.clone(),
        )
}

const PRINT_STORE: &str = "console.log(JSON.stringify({ wt: globalThis.__fallow_wall_time__?.['wall_time.js'] ?? null, cov: globalThis.__coverage__?.['wall_time.js'] ?? null, keys: globalThis.__fallow_wall_time__ ? Object.keys(globalThis.__fallow_wall_time__) : [] }));";

const FAKE_CLOCK_HELPER: &str = "\
let __fakeNow = 1000;
globalThis.performance = { now() { return __fakeNow; } };
function busy(ms) { __fakeNow += ms; }
function wait(ms, value) { return new Promise((resolve) => setImmediate(() => { __fakeNow += ms; resolve(value); })); }
function waitReject(ms, err) { return new Promise((_, reject) => setImmediate(() => { __fakeNow += ms; reject(err); })); }";

fn assert_approx(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{label}: expected {expected}, got {actual}"
    );
}

#[test]
fn off_by_default_emits_no_wall_time_code() {
    let source = "function f(x) { return x + 1; }\nasync function g(x) { return await x; }";
    let default_result = instrument(source, "wall_time.js", &ExtensionOptions::default()).unwrap();
    let core_result =
        oxc_coverage_instrument::instrument(source, "wall_time.js", &InstrumentOptions::default())
            .unwrap();
    assert_eq!(default_result.code, core_result.code);
    assert_eq!(
        default_result.coverage_map_json(),
        core_result.coverage_map_json()
    );
    assert!(
        !default_result.code.contains("finally"),
        "{}",
        default_result.code
    );
    assert!(
        !default_result.code.contains(WALL_TIME_VARIABLE),
        "{}",
        default_result.code
    );
}

#[test]
fn rejects_invalid_sample_rates() {
    for bad in [
        0.0,
        -0.01,
        -1.0,
        1.01,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e-12,
    ] {
        let err = instrument(
            "function f() { return 1; }",
            "wall_time.js",
            &wall_time(bad),
        )
        .expect_err(&format!("rate {bad} must be rejected"));
        assert!(
            matches!(err, ExtensionError::InvalidWallTimeSampleRate(_)),
            "unexpected error for {bad}: {err}"
        );
    }
}

#[test]
fn records_sync_samples_total_self_and_max_without_altering_return_value() {
    let source = "function add(a, b) { return a + b; }";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "add");
    let data = run_node(
        &instrumented(source, "wall_time.js", &options),
        &format!(
            "let sum = 0; for (let i = 0; i < 10; i++) sum = add(sum, i); if (sum !== 45) throw new Error('sum ' + sum); {PRINT_STORE}"
        ),
    );
    let wt = &data["wt"];
    assert_eq!(wt["path"], "wall_time.js");
    assert_eq!(wt["hash"], data["cov"]["hash"]);
    assert_eq!(wt["sampleRate"], 1.0);
    assert_eq!(wt["sampleEvery"], 1);
    assert_eq!(data["keys"], serde_json::json!(["wall_time.js"]));
    let entry = &wt["f"][&id];
    assert_eq!(entry["samples"], 10);
    let total = entry["totalMs"].as_f64().unwrap();
    let self_ms = entry["selfMs"].as_f64().unwrap();
    let max_total = entry["maxTotalMs"].as_f64().unwrap();
    assert!(total >= 0.0);
    assert!(self_ms >= 0.0 && self_ms <= total);
    assert!(max_total >= 0.0 && max_total <= total + 1e-9);
}

#[test]
fn histogram_counts_each_call_in_its_log2_millisecond_bucket() {
    let source = "function work(ms) { busy(ms); }";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "work");
    // Each lower bound and the value just below it. The last two durations
    // catch a missing clamp: `ms * 4` does not fit in 32 bits for `2 ** 31`.
    let data = run_node(
        &format!("{FAKE_CLOCK_HELPER}\n{}", instrumented(source, "wall_time.js", &options)),
        &format!(
            "\
const cases = [[0, 0]];
for (let k = 1; k < 16; k++) {{
  const lower = 2 ** (k - 3);
  cases.push([lower - 1 / 64, k - 1], [lower, k]);
}}
cases.push([100000, 15], [2 ** 31, 15]);
const store = () => globalThis.__fallow_wall_time__['wall_time.js'].f['{id}'];
const expected = new Array(16).fill(0);
const wrong = [];
for (const [ms, bucket] of cases) {{
  work(ms);
  expected[bucket]++;
  if (JSON.stringify(store().histogram) !== JSON.stringify(expected)) {{
    wrong.push({{ ms, bucket, histogram: store().histogram ?? null }});
    break;
  }}
}}
console.log(JSON.stringify({{ wrong, isArray: Array.isArray(store().histogram), samples: store().samples, calls: cases.length }}));"
        ),
    );
    assert_eq!(data["wrong"], serde_json::json!([]));
    assert_eq!(
        data["isArray"], true,
        "consumers read the histogram as a plain array"
    );
    assert_eq!(data["samples"], data["calls"]);
}

#[test]
fn histogram_never_throws_into_the_instrumented_function() {
    let options = wall_time(1.0);
    // Output of an instrumenter without histograms can share the store entry.
    let source = "function work(ms) { busy(ms); return 42; }";
    let code = instrumented(source, "wall_time.js", &options);
    let id = fn_id(source, "wall_time.js", &options, "work");
    let data = run_node(
        &format!("{FAKE_CLOCK_HELPER}\n{code}"),
        &format!(
            "\
const f = globalThis.__fallow_wall_time__['wall_time.js'].f;
f['{id}'] = {{ samples: 1, totalMs: 6, selfMs: 6, maxTotalMs: 6 }};
const result = work(6);
console.log(JSON.stringify({{ result, entry: f['{id}'] }}));"
        ),
    );
    assert_eq!(data["result"], 42);
    assert_eq!(data["entry"]["samples"], 2);
    assert_eq!(
        data["entry"]["histogram"],
        serde_json::json!([0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
    );

    // A module binding named `Math` can shadow the global one without `clz32`.
    let data = run_node(
        &format!(
            "{FAKE_CLOCK_HELPER}\nconst work = (function (Math) {{\n{code}\nreturn work;\n}})({{ floor: (v) => v | 0, random: () => 0 }});"
        ),
        &format!(
            "\
const results = [work(0.25), work(6), work(4095)];
console.log(JSON.stringify({{ results, histogram: globalThis.__fallow_wall_time__['wall_time.js'].f['{id}'].histogram }}));"
        ),
    );
    assert_eq!(data["results"], serde_json::json!([42, 42, 42]));
    assert_eq!(
        data["histogram"],
        serde_json::json!([0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0])
    );
}

#[test]
fn sync_nested_calls_subtract_child_time_from_parent_self_time() {
    let source = "\
function inner() { busy(25); return 1; }
function outer() { busy(10); const v = inner(); busy(10); return v + 1; }";
    let options = wall_time(1.0);
    let inner_id = fn_id(source, "wall_time.js", &options, "inner");
    let outer_id = fn_id(source, "wall_time.js", &options, "outer");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("if (outer() !== 2) throw new Error('ret'); {PRINT_STORE}"),
    );
    let inner = &data["wt"]["f"][&inner_id];
    let outer = &data["wt"]["f"][&outer_id];
    assert_eq!(inner["samples"], 1);
    assert_eq!(outer["samples"], 1);
    assert_approx(inner["totalMs"].as_f64().unwrap(), 25.0, "inner total");
    assert_approx(inner["selfMs"].as_f64().unwrap(), 25.0, "inner self");
    assert_approx(outer["totalMs"].as_f64().unwrap(), 45.0, "outer total");
    assert_approx(outer["selfMs"].as_f64().unwrap(), 20.0, "outer self");
}

#[test]
fn cross_file_nested_calls_subtract_child_time_across_modules() {
    let file_b = "function childWork() { busy(25); return 7; }";
    let file_a = "function parentWork() { busy(10); return childWork() + 1; }";
    let options = wall_time(1.0);
    let child_id = fn_id(file_b, "fileB.js", &options, "childWork");
    let parent_id = fn_id(file_a, "fileA.js", &options, "parentWork");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}\n{}",
        instrumented(file_b, "fileB.js", &options),
        instrumented(file_a, "fileA.js", &options),
    );
    let data = run_node(
        &code,
        "if (parentWork() !== 8) throw new Error('ret'); console.log(JSON.stringify({ keys: Object.keys(globalThis.__fallow_wall_time__).sort(), a: globalThis.__fallow_wall_time__['fileA.js'], b: globalThis.__fallow_wall_time__['fileB.js'] }));",
    );
    assert_eq!(data["keys"], serde_json::json!(["fileA.js", "fileB.js"]));
    assert_approx(
        data["b"]["f"][&child_id]["totalMs"].as_f64().unwrap(),
        25.0,
        "child total",
    );
    assert_approx(
        data["a"]["f"][&parent_id]["totalMs"].as_f64().unwrap(),
        35.0,
        "parent total",
    );
    assert_approx(
        data["a"]["f"][&parent_id]["selfMs"].as_f64().unwrap(),
        10.0,
        "parent self",
    );
}

#[test]
fn sync_throw_records_time_preserves_error_and_keeps_stack_balanced() {
    let source = "\
function boom(err) { busy(15); throw err; }
function caller(err) { busy(10); return boom(err); }
function after() { busy(15); return 42; }";
    let options = wall_time(1.0);
    let boom_id = fn_id(source, "wall_time.js", &options, "boom");
    let caller_id = fn_id(source, "wall_time.js", &options, "caller");
    let after_id = fn_id(source, "wall_time.js", &options, "after");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "const sentinel = new RangeError('bad'); let caught = null; try {{ caller(sentinel); }} catch (e) {{ caught = e; }} if (caught !== sentinel) throw new Error('error identity altered'); if (after() !== 42) throw new Error('after'); {PRINT_STORE}"
        ),
    );
    let boom = &data["wt"]["f"][&boom_id];
    let caller = &data["wt"]["f"][&caller_id];
    let after = &data["wt"]["f"][&after_id];
    assert_eq!(boom["samples"], 1);
    assert_eq!(caller["samples"], 1);
    assert_eq!(after["samples"], 1);
    assert_approx(boom["totalMs"].as_f64().unwrap(), 15.0, "boom total");
    assert_approx(caller["totalMs"].as_f64().unwrap(), 25.0, "caller total");
    assert_approx(caller["selfMs"].as_f64().unwrap(), 10.0, "caller self");
    assert_approx(after["selfMs"].as_f64().unwrap(), 15.0, "after self");
}

#[test]
fn async_await_measures_total_wall_time_and_excludes_awaited_idle_from_self_time() {
    let source = "\
async function work() {
  busy(10);
  await wait(40);
  busy(10);
  return 'done';
}";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "work");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("const v = await work(); if (v !== 'done') throw new Error(v); {PRINT_STORE}"),
    );
    let entry = &data["wt"]["f"][&id];
    assert_eq!(entry["samples"], 1);
    assert_approx(entry["totalMs"].as_f64().unwrap(), 60.0, "async total");
    assert_approx(entry["selfMs"].as_f64().unwrap(), 20.0, "async self");
}

#[test]
fn async_nested_sync_children_before_and_after_await_subtracted_from_self_time() {
    let source = "\
function beforeChild() { busy(20); return 1; }
function afterChild() { busy(20); return 2; }
async function asyncFlow() {
  const a = beforeChild();
  await wait(30);
  const b = afterChild();
  return a + b;
}
function syncCaller() {
  busy(10);
  return asyncFlow();
}";
    let options = wall_time(1.0);
    let flow_id = fn_id(source, "wall_time.js", &options, "asyncFlow");
    let caller_id = fn_id(source, "wall_time.js", &options, "syncCaller");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("const v = await syncCaller(); if (v !== 3) throw new Error(v); {PRINT_STORE}"),
    );
    let flow = &data["wt"]["f"][&flow_id];
    let caller = &data["wt"]["f"][&caller_id];
    assert_approx(flow["totalMs"].as_f64().unwrap(), 70.0, "flow total");
    assert_approx(flow["selfMs"].as_f64().unwrap(), 0.0, "flow self");
    assert_approx(
        caller["totalMs"].as_f64().unwrap(),
        80.0,
        "sync caller total",
    );
    assert_approx(caller["selfMs"].as_f64().unwrap(), 10.0, "sync caller self");
}

#[test]
fn concurrent_async_calls_do_not_interfere() {
    let source = "\
async function delay(ms, gate) {
  await gate;
  return ms;
}";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "delay");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "\
let r1, r2;
const p1 = new Promise((r) => {{ r1 = r; }});
const p2 = new Promise((r) => {{ r2 = r; }});
const d1 = delay(45, p1);
const d2 = delay(15, p2);
__fakeNow += 15;
r2();
await d2;
__fakeNow += 30;
r1();
const res = await Promise.all([d1, d2]);
if (res[0] !== 45 || res[1] !== 15) throw new Error('res');
{PRINT_STORE}"
        ),
    );
    let entry = &data["wt"]["f"][&id];
    assert_eq!(entry["samples"], 2);
    assert_approx(
        entry["maxTotalMs"].as_f64().unwrap(),
        45.0,
        "concurrent maxTotalMs",
    );
    assert_approx(
        entry["totalMs"].as_f64().unwrap(),
        60.0,
        "concurrent totalMs",
    );
    assert_approx(entry["selfMs"].as_f64().unwrap(), 0.0, "concurrent selfMs");
}

#[test]
fn async_rejections_preserve_reason_and_unhandled_rejection_semantics() {
    let source = "\
const failLater = (err) => waitReject(20, err);
async function awaitReject(err) { await failLater(err); }
async function relayReject(err) { return failLater(err); }";
    let options = wall_time(1.0);
    let await_id = fn_id(source, "wall_time.js", &options, "awaitReject");
    let relay_id = fn_id(source, "wall_time.js", &options, "relayReject");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node_isolated_process(
        &code,
        &format!(
            "\
const seen = [];
process.on('unhandledRejection', (reason) => {seen}.push(reason.message));
const e1 = new TypeError('caught-await');
try {{ await awaitReject(e1); throw new Error('must reject'); }} catch (e) {{ if (e !== e1) throw new Error('identity'); }}
const e2 = new SyntaxError('caught-relay');
try {{ await relayReject(e2); throw new Error('must reject'); }} catch (e) {{ if (e !== e2) throw new Error('identity'); }}
const e3 = new Error('unhandled-await');
const e4 = new Error('unhandled-relay');
awaitReject(e3);
await new Promise((r) => setImmediate(() => setImmediate(r)));
relayReject(e4);
await new Promise((r) => setImmediate(() => setImmediate(r)));
console.log(JSON.stringify({{ seen: seen.sort(), wt: globalThis.__fallow_wall_time__['wall_time.js'] }}));",
            seen = "seen"
        ),
    );
    assert_eq!(
        data["seen"],
        serde_json::json!(["unhandled-await", "unhandled-relay"])
    );
    let await_entry = &data["wt"]["f"][&await_id];
    let relay_entry = &data["wt"]["f"][&relay_id];
    assert_eq!(await_entry["samples"], 2);
    assert_eq!(relay_entry["samples"], 2);
    assert_approx(
        await_entry["totalMs"].as_f64().unwrap(),
        40.0,
        "awaitReject totalMs",
    );
    assert_approx(
        relay_entry["totalMs"].as_f64().unwrap(),
        40.0,
        "relayReject totalMs",
    );
}

#[test]
fn async_try_catch_and_return_inside_try_preserve_js_semantics() {
    let source = "\
const failLater = () => waitReject(20, new Error('nope'));
async function caughtAwait() {
  try {
    await failLater();
  } catch (e) {
    busy(15);
    return e.message;
  }
}
async function uncaughtReturnInTry() {
  try {
    return failLater();
  } catch (e) {
    return 'must-not-catch';
  }
}";
    let options = wall_time(1.0);
    let caught_id = fn_id(source, "wall_time.js", &options, "caughtAwait");
    let try_ret_id = fn_id(source, "wall_time.js", &options, "uncaughtReturnInTry");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "\
const a = await caughtAwait();
if (a !== 'nope') throw new Error('caughtAwait ' + a);
let rejected = false;
try {{ await uncaughtReturnInTry(); }} catch (e) {{ rejected = e.message === 'nope'; }}
if (!rejected) throw new Error('return inside try must not be caught locally');
{PRINT_STORE}"
        ),
    );
    let caught = &data["wt"]["f"][&caught_id];
    assert_eq!(caught["samples"], 1);
    assert_approx(caught["totalMs"].as_f64().unwrap(), 35.0, "caught total");
    assert_approx(caught["selfMs"].as_f64().unwrap(), 15.0, "caught self");

    let try_ret = &data["wt"]["f"][&try_ret_id];
    assert_eq!(try_ret["samples"], 1);
    assert_approx(try_ret["totalMs"].as_f64().unwrap(), 20.0, "try_ret total");
    assert_approx(try_ret["selfMs"].as_f64().unwrap(), 0.0, "try_ret self");
}

#[test]
fn non_async_promise_return_measures_settlement_and_ignores_lazy_thenables_and_shadowed_promise() {
    let source = "\
function returnsPromise() {
  return wait(25, 99);
}
function returnsLazyThenable() {
  let invoked = 0;
  return {
    then(res) { invoked++; res(1); },
    get invoked() { return invoked; }
  };
}
function shadowsPromise(Promise) {
  return Promise + 1;
}";
    let options = wall_time(1.0);
    let promise_id = fn_id(source, "wall_time.js", &options, "returnsPromise");
    let lazy_id = fn_id(source, "wall_time.js", &options, "returnsLazyThenable");
    let shadow_id = fn_id(source, "wall_time.js", &options, "shadowsPromise");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "\
const p = returnsPromise();
if (!(p instanceof Promise)) throw new Error('must return Promise');
if (await p !== 99) throw new Error('val');
const builder = returnsLazyThenable();
if (builder.invoked !== 0) throw new Error('lazy thenable must not be invoked');
if (shadowsPromise(41) !== 42) throw new Error('shadowed Promise');
{PRINT_STORE}"
        ),
    );
    let p_entry = &data["wt"]["f"][&promise_id];
    assert_eq!(p_entry["samples"], 1);
    assert_approx(
        p_entry["totalMs"].as_f64().unwrap(),
        25.0,
        "returnsPromise total",
    );
    assert_approx(
        p_entry["selfMs"].as_f64().unwrap(),
        0.0,
        "returnsPromise self",
    );
    assert_eq!(data["wt"]["f"][&lazy_id]["samples"], 1);
    assert_eq!(data["wt"]["f"][&shadow_id]["samples"], 1);
}

#[test]
fn preserves_this_arguments_super_new_target_directives_and_all_function_shapes() {
    let source = "\
class Base {
  constructor(v) { this.base = v; this.targetName = new.target.name; }
  describe() { return this.base; }
}
class Sub extends Base {
  constructor(v) { super(v); this.sub = v * 2; }
  get value() { return this.sub; }
  set value(v) { this.sub = v; }
  fact(k) { return k <= 1 ? 1 : k * this.fact(k - 1); }
}
const exprFn = function namedExpr(x) { 'use strict'; return x + 1; };
const concise = (x) => x * 3;
const blockArrow = (x) => { return x + 4; };
const asyncConcise = async () => new Promise((r) => setImmediate(() => { __fakeNow += 20; r(7); }));
function argCount() { return arguments.length; }
function strictDirective() { 'use strict'; return this; }";
    let options = wall_time(1.0);
    let async_concise_id = fn_id(source, "wall_time.js", &options, "asyncConcise");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "\
const s = new Sub(5);
if (s.base !== 5 || s.targetName !== 'Sub' || s.describe() !== 5) throw new Error('class');
if (s.value !== 10) throw new Error('getter');
s.value = 12;
if (s.value !== 12) throw new Error('setter');
if (s.fact(5) !== 120) throw new Error('recursion');
if (exprFn(2) !== 3) throw new Error('exprFn');
if (concise(4) !== 12) throw new Error('concise');
if (blockArrow(4) !== 8) throw new Error('blockArrow');
if (await asyncConcise() !== 7) throw new Error('asyncConcise');
if (argCount(1, 2, 3) !== 3) throw new Error('arguments');
if (strictDirective() !== undefined) throw new Error('function-level use strict lost');
{PRINT_STORE}"
        ),
    );
    let async_entry = &data["wt"]["f"][&async_concise_id];
    assert_eq!(async_entry["samples"], 1);
    assert_approx(
        async_entry["totalMs"].as_f64().unwrap(),
        20.0,
        "asyncConcise total",
    );
    let total_samples: u64 = data["wt"]["f"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v["samples"].as_u64().unwrap())
        .sum();
    // Base ctor(1) + describe(1) + Sub ctor(1) + getter(2) + setter(1) + fact(5) +
    // exprFn(1) + concise(1) + blockArrow(1) + asyncConcise(1) + inner promise executor(1) +
    // setTimeout arrow(1) + argCount(1) + strictDirective(1) = 19
    assert!(
        total_samples >= 17,
        "expected all wrapped functions recorded, got {total_samples}"
    );
}

#[test]
fn skips_generators_and_ignored_functions() {
    let source = "\
function* gen() { yield 1; yield 2; }
async function* agen() { yield 3; }
/* istanbul ignore next */
function ignored() { return 4; }";
    let code = instrumented(source, "wall_time.js", &wall_time(1.0));
    assert!(
        !code.contains("finally"),
        "generators and ignored functions must not wrap: {code}"
    );
}

#[test]
fn for_await_records_total_time_without_corrupting_sync_stack() {
    let source = "\
function processChunk(x) { busy(10); return x * 2; }
async function consume() {
  async function* src() {
    await wait(15);
    yield 1;
    await wait(15);
    yield 2;
  }
  let sum = 0;
  for await (const x of src()) {
    sum += processChunk(x);
  }
  return sum;
}
function checkAfter() { busy(15); return 1; }";
    let options = wall_time(1.0);
    let consume_id = fn_id(source, "wall_time.js", &options, "consume");
    let chunk_id = fn_id(source, "wall_time.js", &options, "processChunk");
    let after_id = fn_id(source, "wall_time.js", &options, "checkAfter");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("if (await consume() !== 6) throw new Error('sum'); checkAfter(); {PRINT_STORE}"),
    );
    let consume = &data["wt"]["f"][&consume_id];
    let chunk = &data["wt"]["f"][&chunk_id];
    let after = &data["wt"]["f"][&after_id];
    assert_eq!(consume["samples"], 1);
    assert_approx(consume["totalMs"].as_f64().unwrap(), 50.0, "consume total");
    assert_approx(consume["selfMs"].as_f64().unwrap(), 0.0, "consume self");
    assert_eq!(chunk["samples"], 2);
    assert_approx(chunk["selfMs"].as_f64().unwrap(), 20.0, "chunk self");
    assert_eq!(after["samples"], 1);
    assert_approx(after["selfMs"].as_f64().unwrap(), 15.0, "after self");
}

#[test]
fn sampling_rate_samples_expected_fraction_and_skips_clock_on_unsampled_calls() {
    let source = "function tick(x) { return x + 1; }";
    let options = wall_time(0.1);
    let id = fn_id(source, "wall_time.js", &options, "tick");
    let code = instrumented(source, "wall_time.js", &options);
    let data = run_node(
        &format!(
            "let clockCalls = 0; let fakeNow = 100; const origPerf = globalThis.performance; globalThis.performance = {{ now() {{ clockCalls++; fakeNow += 0.5; return fakeNow; }} }};\n{code}"
        ),
        "for (let i = 0; i < 1000; i++) tick(i); globalThis.performance = origPerf; console.log(JSON.stringify({ clockCalls, wt: globalThis.__fallow_wall_time__['wall_time.js'] }));",
    );
    let wt = &data["wt"];
    assert_eq!(wt["sampleRate"], 0.1);
    assert_eq!(wt["sampleEvery"], 10);
    assert_eq!(wt["f"][&id]["samples"], 100);
    // Exactly 2 performance.now() reads per sampled call (start + end), 0 on the 900 unsampled calls.
    assert_eq!(data["clockCalls"], 200);
    assert!((wt["f"][&id]["totalMs"].as_f64().unwrap() - 50.0).abs() < 1e-6);
    assert!((wt["f"][&id]["selfMs"].as_f64().unwrap() - 50.0).abs() < 1e-6);
}

#[test]
fn falls_back_to_date_now_when_performance_is_unavailable() {
    let source = "function work(x) { return x * 2; }";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "work");
    let code = instrumented(source, "wall_time.js", &options);
    let data = run_node(
        "",
        &format!(
            "const g = {{}}; const fn = new Function('globalThis', 'performance', {code_json} + '\\nreturn work(21);'); const ret = fn(g, undefined); if (ret !== 42) throw new Error('ret'); console.log(JSON.stringify(g.__fallow_wall_time__['wall_time.js']));",
            code_json = serde_json::to_string(&code).unwrap()
        ),
    );
    assert_eq!(data["f"][&id]["samples"], 1);
    assert!(data["f"][&id]["totalMs"].as_f64().unwrap() >= 0.0);
}

#[test]
fn source_map_preserves_original_line_numbers_with_wall_time() {
    let source = "\
function alpha(x) {
  const doubled = x * 2;
  return doubled + 1;
}

async function beta(y) {
  const v = await Promise.resolve(y);
  return v + 3;
}
";
    let options = InstrumentOptions::default().with_source_map(true);
    let result =
        fallow_coverage_extensions::instrument(source, "lines.js", &options, &wall_time(1.0))
            .expect("instrument");
    assert_reparses(&result.code, "lines.js");
    let sm_json = result.source_map.expect("source map");
    let sm = oxc_sourcemap::SourceMap::from_json_string(&sm_json).expect("valid source map");
    let lookup_table = sm.generate_lookup_table();

    let lookup_original_line = |needle: &str| -> u32 {
        let gen_line = result
            .code
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("missing {needle:?} in:\n{}", result.code));
        let gen_col = result
            .code
            .lines()
            .nth(gen_line)
            .unwrap()
            .find(needle)
            .unwrap();
        let token = sm
            .lookup_token(
                &lookup_table,
                u32::try_from(gen_line).unwrap(),
                u32::try_from(gen_col).unwrap(),
            )
            .unwrap_or_else(|| panic!("no mapping for {needle:?}"));
        token.get_src_line() + 1
    };

    assert_eq!(lookup_original_line("const doubled ="), 2);
    assert_eq!(lookup_original_line("doubled + 1"), 3);
    assert_eq!(lookup_original_line("Promise.resolve"), 7);
    assert_eq!(lookup_original_line("v + 3"), 8);
}

#[test]
fn avoids_collisions_with_user_bindings_matching_wall_time_suffixes() {
    let baseline = instrument("function f() { return 1; }", "collide.js", &wall_time(1.0)).unwrap();
    let cov_prefix = baseline
        .code
        .split("function ")
        .nth(1)
        .unwrap()
        .split('(')
        .next()
        .unwrap()
        .to_string();
    let source = format!(
        "const {cov_prefix}_t = 10; const {cov_prefix}_cd = 20; function f() {{ return {cov_prefix}_t + {cov_prefix}_cd; }}"
    );
    let code = instrumented(&source, "collide.js", &wall_time(1.0));
    let data = run_node(
        &code,
        "if (f() !== 30) throw new Error('collision'); console.log(JSON.stringify(globalThis.__fallow_wall_time__['collide.js'].f['0']));",
    );
    assert_eq!(data["samples"], 1);
}

/// A helper suffix that is not reserved lets the coverage function keep a
/// name for which the program already declares `<name><suffix>`. The helper
/// then declares the binding of the program a second time.
#[test]
fn every_wall_time_helper_binding_is_reserved() {
    let source = "async function g() { await 1; } function f() { return g(); }";
    let baseline = instrument(source, "reserve.js", &wall_time(1.0)).unwrap();
    let cov_fn = |code: &str| {
        code.split("function ")
            .nth(1)
            .unwrap()
            .split('(')
            .next()
            .unwrap()
            .to_string()
    };
    let base = cov_fn(&baseline.code);

    // Every name that the output builds from the coverage function name.
    let suffixes: std::collections::BTreeSet<String> = baseline
        .code
        .split(base.as_str())
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect()
        })
        .filter(|suffix: &String| !suffix.is_empty())
        .collect();
    for helper in ["_clz", "_cd", "_rec", "_t"] {
        assert!(
            suffixes.contains(helper),
            "the scan finds `{helper}` in {suffixes:?}"
        );
    }

    for suffix in &suffixes {
        let colliding = format!("const {base}{suffix} = 1; {source}");
        let result = instrument(&colliding, "reserve.js", &wall_time(1.0)).unwrap();
        assert_ne!(
            cov_fn(&result.code),
            base,
            "the program declares `{base}{suffix}`, so the coverage function needs another name"
        );
    }
}

#[test]
fn the_helpers_take_no_comment_of_the_source() {
    // The printer finds the comments of a node by the id of the node. The
    // helpers come from a second parse, so their ids need new values.
    let source = "const first = 1;\n".to_owned()
        + &"/* note */ function f() { return /* note */ first; }\n".repeat(20);
    let code = instrumented(&source, "wall_time.js", &wall_time(1.0));
    let (setup, program) = code
        .split_once("const first = ")
        .expect("the program is printed");
    assert!(
        !setup.contains("/* note */"),
        "a helper has a comment of the source: {setup}"
    );
    assert_eq!(program.matches("/* note */").count(), 40);
}

#[test]
fn monotonic_counters_and_reset_contract() {
    let source = "function ping() { return 1; }";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "ping");
    let data = run_node(
        &instrumented(source, "wall_time.js", &options),
        &format!(
            "\
ping();
const wt = globalThis.__fallow_wall_time__['wall_time.js'];
const s1 = wt.f['{id}'].samples;
ping();
const s2 = wt.f['{id}'].samples;
wt.f = {{}};
ping();
const s3 = wt.f['{id}'].samples;
console.log(JSON.stringify({{ s1, s2, s3 }}));"
        ),
    );
    assert_eq!(data["s1"], 1);
    assert_eq!(data["s2"], 2);
    assert_eq!(data["s3"], 1);
}

fn same_result_with_and_without_wall_time(source: &str, driver: &str) {
    let plain = run_node(
        &instrumented(source, "wall_time.js", &ExtensionOptions::default()),
        driver,
    );
    let timed = run_node(
        &instrumented(source, "wall_time.js", &wall_time(1.0)),
        driver,
    );
    assert_eq!(plain, timed, "wall-time changed the result of {source}");
}

#[test]
fn keeps_conflicting_hoisted_function_declarations_intact() {
    same_result_with_and_without_wall_time(
        "function f() { var x = 1; function x() {} return typeof x; }",
        "console.log(JSON.stringify(f()));",
    );
    same_result_with_and_without_wall_time(
        "function f(c) { function x() {} if (c) { for (var x of [1]) {} } return typeof x; }",
        "console.log(JSON.stringify([f(true), f(false)]));",
    );
    same_result_with_and_without_wall_time(
        "'use strict'; function f() { function x() { return 1; } function x() { return 2; } return x(); }",
        "console.log(JSON.stringify(f()));",
    );
    same_result_with_and_without_wall_time(
        "function f(a) { var r = typeof arguments[0]; function a() {} return [r, typeof a]; }",
        "console.log(JSON.stringify(f(1)));",
    );
    same_result_with_and_without_wall_time(
        "const f = (a) => { function a() {} return typeof a; };",
        "console.log(JSON.stringify(f(1)));",
    );
    // Sloppy Annex B nested block function declaration hoisting
    same_result_with_and_without_wall_time(
        "function f() { function x() { return 1; } { function x() { return 2; } } return x(); }",
        "console.log(JSON.stringify(f()));",
    );
    // Direct eval introducing a `var` with the same name as a top-level function declaration
    same_result_with_and_without_wall_time(
        "function f() { function x() { return 1; } eval('var x = 2'); return x; }",
        "console.log(JSON.stringify(f()));",
    );
}

#[test]
fn non_async_promise_rejection_preserves_unhandled_rejection_and_subclasses() {
    let source = "\
class CustomPromise extends Promise {
  tag() { return 'custom'; }
}
function rejectNative(err) {
  return waitReject(15, err);
}
function returnSubclass() {
  return new CustomPromise((resolve) => setImmediate(() => { __fakeNow += 10; resolve(7); }));
}";
    let options = wall_time(1.0);
    let reject_id = fn_id(source, "wall_time.js", &options, "rejectNative");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node_isolated_process(
        &code,
        "\
const unhandled = [];
process.on('unhandledRejection', (reason) => unhandled.push(reason.message));
const sub = returnSubclass();
if (!(sub instanceof CustomPromise) || sub.tag() !== 'custom') throw new Error('subclass lost');
const val = await sub;
if (val !== 7) throw new Error('sub val');
rejectNative(new Error('sync-unhandled'));
await new Promise((r) => setImmediate(() => setImmediate(r)));
console.log(JSON.stringify({ unhandled, wt: globalThis.__fallow_wall_time__['wall_time.js'] }));",
    );
    assert_eq!(data["unhandled"], serde_json::json!(["sync-unhandled"]));
    let entry = &data["wt"]["f"][&reject_id];
    assert_eq!(entry["samples"], 1);
    assert_approx(
        entry["totalMs"].as_f64().unwrap(),
        15.0,
        "rejectNative total",
    );
}

#[test]
fn async_thenables_inside_and_outside_try_are_never_double_invoked_or_misrouted() {
    let source = "\
async function statefulOutsideTry() {
  let reads = 0;
  let calls = 0;
  return {
    get then() {
      reads++;
      return (resolve) => { calls++; resolve({ reads, calls }); };
    }
  };
}
async function statefulInsideTry() {
  let calls = 0;
  try {
    return { then(resolve) { calls++; resolve(calls); } };
  } catch {
    return -1;
  }
}
async function throwingThenGetterInsideTry() {
  try {
    return { get then() { throw new Error('getter-boom'); } };
  } catch {
    return 'wrongly-caught';
  }
}";
    let options = wall_time(1.0);
    let data = run_node(
        &instrumented(source, "wall_time.js", &options),
        "\
const out = await statefulOutsideTry();
const inside = await statefulInsideTry();
let getterErr = null;
try { await throwingThenGetterInsideTry(); } catch (e) { getterErr = e.message; }
console.log(JSON.stringify({ out, inside, getterErr }));",
    );
    assert_eq!(
        data["out"]["reads"], 1,
        "outside-try then getter must run once: {data}"
    );
    assert_eq!(
        data["out"]["calls"], 1,
        "outside-try then must run once: {data}"
    );
    assert_eq!(data["inside"], 1, "inside-try then must run once: {data}");
    assert_eq!(
        data["getterErr"], "getter-boom",
        "throwing then getter must reject, not enter catch"
    );
}

#[test]
fn await_in_class_extends_and_computed_key_pauses_async_frame() {
    let source = "\
const sleep = (ms, v) => wait(ms, v);
async function makeClass() {
  const C = class extends (await sleep(25, class Base {})) {
    [await sleep(25, 'm')]() { return 1; }
  };
  return new C().m();
}";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "makeClass");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("if (await makeClass() !== 1) throw new Error('res'); {PRINT_STORE}"),
    );
    let entry = &data["wt"]["f"][&id];
    assert_eq!(entry["samples"], 1);
    assert_approx(entry["totalMs"].as_f64().unwrap(), 50.0, "makeClass total");
    assert_approx(entry["selfMs"].as_f64().unwrap(), 0.0, "makeClass self");
}

#[test]
fn return_inside_try_finally_includes_finally_work_and_respects_overrides() {
    let source = "\
const sleep = (ms, v) => wait(ms, v);
function syncWithFinally(x) {
  try {
    return x;
  } finally {
    busy(25);
  }
}
async function asyncWithFinallyAwait(x) {
  try {
    return x;
  } finally {
    await sleep(30, 0);
  }
}
async function asyncFinallyOverride() {
  try {
    return sleep(40, 'discarded');
  } finally {
    return 'override';
  }
}";
    let options = wall_time(1.0);
    let sync_id = fn_id(source, "wall_time.js", &options, "syncWithFinally");
    let async_id = fn_id(source, "wall_time.js", &options, "asyncWithFinallyAwait");
    let override_id = fn_id(source, "wall_time.js", &options, "asyncFinallyOverride");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "\
if (syncWithFinally(1) !== 1) throw new Error('sync');
if (await asyncWithFinallyAwait(2) !== 2) throw new Error('async');
if (await asyncFinallyOverride() !== 'override') throw new Error('override');
await new Promise((r) => setImmediate(r));
{PRINT_STORE}"
        ),
    );
    let sync_entry = &data["wt"]["f"][&sync_id];
    assert_approx(
        sync_entry["totalMs"].as_f64().unwrap(),
        25.0,
        "syncWithFinally total",
    );
    assert_approx(
        sync_entry["selfMs"].as_f64().unwrap(),
        25.0,
        "syncWithFinally self",
    );

    let async_entry = &data["wt"]["f"][&async_id];
    assert_approx(
        async_entry["totalMs"].as_f64().unwrap(),
        30.0,
        "asyncWithFinallyAwait total",
    );
    assert_approx(
        async_entry["selfMs"].as_f64().unwrap(),
        0.0,
        "asyncWithFinallyAwait self",
    );

    let override_entry = &data["wt"]["f"][&override_id];
    assert_eq!(override_entry["samples"], 1);
    assert_approx(
        override_entry["totalMs"].as_f64().unwrap(),
        0.0,
        "asyncFinallyOverride total",
    );
}

/// The helpers run before the program body and read the global object. The
/// clock also reads it after the program body gave `globalThis` its own value.
#[test]
fn a_program_can_declare_global_this() {
    for declaration in [
        "const globalThis = 42;",
        "var globalThis = 42;",
        "function globalThis() {}",
    ] {
        for directive in ["", "'use strict';\n"] {
            let source = format!("{directive}function f() {{ return 'ok'; }}\n{declaration}");
            let code = instrumented(&source, "wall_time.js", &wall_time(1.0));
            let result = run_node(
                &format!("{code}\nconst realGlobal = this;"),
                "const value = f(); const file = realGlobal.__fallow_wall_time__['wall_time.js']; \
                 console.log(JSON.stringify([value, Object.values(file.f)[0].samples]));",
            );
            assert_eq!(
                result,
                serde_json::json!(["ok", 1]),
                "{directive}{declaration}"
            );
        }
    }
}

/// Every global of the host that the helpers read, except the names of the
/// global object, which [`a_program_can_declare_global_this`] covers.
const HELPER_GLOBALS: [&str; 8] = [
    "Object",
    "Promise",
    "Symbol",
    "Math",
    "Date",
    "Float64Array",
    "Int32Array",
    "performance",
];

/// The helpers run before the program body, so a declaration of the program
/// is in its temporal dead zone, is `undefined`, or is a function.
#[test]
fn a_program_can_declare_the_globals_of_the_helpers() {
    for name in HELPER_GLOBALS {
        for declaration in [
            format!("const {name} = 42;"),
            format!("class {name} {{}}"),
            format!("var {name} = 42;"),
            format!("function {name}() {{}}"),
        ] {
            let source = format!("{declaration}\nasync function f() {{ return await 'ok'; }}");
            let code = instrumented(&source, "wall_time.js", &wall_time(1.0));
            let driver = "const value = await f(); \
                 const file = globalThis.__fallow_wall_time__['wall_time.js']; \
                 console.log(JSON.stringify([value, Object.values(file.f)[0].samples]));";
            // A module or a CommonJS file has a scope of its own. The wrapper
            // gives the same scope, and a `var` in it starts as `undefined`.
            let wrapped = format!("const f = (function () {{ {code}\nreturn f; }})();");
            assert_eq!(
                run_node(&wrapped, driver),
                serde_json::json!(["ok", 1]),
                "{declaration}"
            );

            // In a script, a `var` or a function replaces the global.
            let driver = "const value = await f(); let samples = 0; \
                 const { f: counts } = globalThis.__fallow_wall_time__['wall_time.js']; \
                 for (const id in counts) samples += counts[id].samples; \
                 console.log(`[\"${value}\", ${samples}]`);";
            assert_eq!(
                run_node(&code, driver),
                serde_json::json!(["ok", 1]),
                "{declaration}"
            );
        }
    }
}

/// The helpers grow the shared stack after the program gave its `var` a value.
#[test]
fn a_program_var_does_not_break_the_growth_of_the_stack() {
    same_result_with_and_without_wall_time(
        "var Float64Array = 42; function f(n) { return n === 0 ? 'ok' : f(n - 1); }",
        "console.log(JSON.stringify(f(600)));",
    );
}

#[test]
fn a_returned_object_keeps_its_identity_and_runs_no_trap() {
    let throwing = "{ get(t, k) { throw new Error('get ' + String(k)); } }";
    let forward =
        "{ get(t, k) { const v = t[k]; return typeof v === 'function' ? v.bind(t) : v; } }";
    for value in [
        &format!("new Proxy({{}}, {throwing})"),
        &format!("new Proxy(Promise.resolve(1), {forward})"),
        "(() => { const { proxy, revoke } = Proxy.revocable({}, {}); revoke(); return proxy; })()",
        "Object.create(Promise.prototype)",
        "{ get constructor() { throw new Error('getter'); } }",
        "Object.assign(Promise.resolve(1), { cancel() {} })",
        "Object.assign(Promise.resolve(1), { [Symbol('tag')]: 1 })",
    ] {
        same_result_with_and_without_wall_time(
            &format!("const value = {value}; function f() {{ return value; }}"),
            "console.log(JSON.stringify(f() === value));",
        );
    }
    // The language reads `then` of a value that an `async` function returns
    // once, and it runs no `has` trap.
    same_result_with_and_without_wall_time(
        "async function f() { return new Proxy({}, { has() { throw new Error('has'); } }); }",
        "console.log(JSON.stringify(typeof await f()));",
    );
    same_result_with_and_without_wall_time(
        "let reads = 0; async function f() { return new Proxy({}, { get(t, k) { if (k === 'then' && ++reads > 1) throw new Error('second read'); return undefined; } }); }",
        "console.log(JSON.stringify([typeof await f(), reads]));",
    );
}

/// A `return` in an `async` function calls the `then` that a promise has. An
/// `await` of the same promise can ignore it.
#[test]
fn an_async_return_uses_the_then_of_the_value() {
    for value in [
        "Object.assign(Promise.resolve('internal'), { then(resolve) { resolve('own'); } })",
        "Object.setPrototypeOf(Promise.resolve('internal'), { constructor: Promise, then(resolve) { resolve('inherited'); } })",
        "new Proxy({ then(resolve) { resolve(traps); } }, { getPrototypeOf() { traps++; return null; } })",
        "{ get then() { if (++reads > 1) throw new Error('second read'); } }",
    ] {
        same_result_with_and_without_wall_time(
            &format!("let traps = 0, reads = 0; async function f() {{ return {value}; }}"),
            "const value = await f().then((v) => typeof v === 'object' ? 'object' : v, (e) => e.message); \
             console.log(JSON.stringify([value, traps, reads]));",
        );
    }
}

#[test]
fn a_program_can_replace_performance_after_the_setup() {
    for replacement in [
        "undefined",
        "{}",
        "{ now: null }",
        "{ now() { return 10; } }",
        "{ get now() { throw new Error('now'); } }",
    ] {
        same_result_with_and_without_wall_time(
            &format!("function f() {{ return 1; }} globalThis.performance = {replacement};"),
            "console.log(JSON.stringify(f()));",
        );
    }
}

/// The function of an `if` with no block assigns the function-scoped name. The
/// hint keeps the counters from adding the block.
#[test]
fn keeps_a_function_declaration_of_an_if_arm_intact() {
    for arms in [
        "if (true) function x() { return 2; }",
        "if (false); else function x() { return 2; }",
    ] {
        same_result_with_and_without_wall_time(
            &format!(
                "function f() {{ function x() {{ return 1; }} /* istanbul ignore next */ {arms} return x(); }}"
            ),
            "console.log(JSON.stringify(f()));",
        );
    }
}

/// An initializer gives the name of its variable to an anonymous function. The
/// type syntax hides the function until a later step removes it.
#[test]
fn a_returned_function_with_type_syntax_does_not_move_to_a_variable() {
    for value in [
        "(() => 1) as F",
        "(function () {}) satisfies F",
        "(class {})!",
        "<F>(() => 1)",
    ] {
        for keyword in ["function", "async function"] {
            let source = format!("{keyword} f() {{ return {value}; }}");
            let code = instrumented(&source, "wall_time.ts", &wall_time(1.0));
            assert!(!code.contains("_r = "), "{source}\n{code}");
        }
    }
}

#[test]
fn a_returned_class_with_a_static_then_method_measures_until_settlement() {
    let source = "\
async function f() {
  return class C { static then(resolve) { setImmediate(() => { busy(25); resolve(1); }); } };
}";
    let options = wall_time(1.0);
    let id = fn_id(source, "wall_time.js", &options, "f");
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!("if (await f() !== 1) throw new Error('value'); {PRINT_STORE}"),
    );
    assert_approx(
        data["wt"]["f"][&id]["totalMs"].as_f64().unwrap(),
        25.0,
        "f total",
    );
}

/// Leaving a `for...of` loop closes its iterator, and leaving the scope of a
/// `using` declaration disposes the resource. Neither waits for the settlement
/// of the returned promise.
#[test]
fn an_async_return_does_not_delay_the_cleanup_of_iterators_and_resources() {
    let prelude = "\
const log = [];
const later = (value) => new Promise((resolve) => setImmediate(() => { log.push('settled'); resolve(value); }));
const resource = () => ({
  [Symbol.dispose]() { log.push('cleanup'); },
  async [Symbol.asyncDispose]() { log.push('cleanup'); },
});
function* items() { try { yield 1; } finally { log.push('cleanup'); } }
async function* asyncItems() { try { yield 1; } finally { log.push('cleanup'); } }";
    for body in [
        "for (const x of items()) return later(x);",
        "for await (const x of asyncItems()) return later(x);",
        "using r = resource(); return later(1);",
        "await using r = resource(); return later(1);",
        "if (true) { using r = resource(); return later(1); }",
        "for (using r of [resource()]) return later(1);",
        "for (using r = resource(); ; ) return later(1);",
        "try { return later(1); } finally { log.push('cleanup'); }",
    ] {
        same_result_with_and_without_wall_time(
            &format!("{prelude}\nasync function f() {{ {body} }}"),
            "const value = await f(); if (log[0] !== 'cleanup') throw new Error(log.join()); \
             console.log(JSON.stringify([value, log]));",
        );
    }
}

/// A `return` in a `finally` block does not change the value of the `return`
/// that waits for that block, and a `finally` block can cancel a `return`.
#[test]
fn an_async_return_keeps_its_value_when_a_finally_block_overrides_a_return() {
    for (body, expected) in [
        (
            "try { return p(1); } finally { a: try { return p(2); } finally { break a; } }",
            "1",
        ),
        ("a: try { return p(1); } finally { break a; }", "null"),
        ("try { return p(1); } finally { return p(2); }", "2"),
        (
            "try { for (const x of closeThrows) return p(1); } catch { return p(3); }",
            "3",
        ),
    ] {
        let source = format!(
            "const p = async (value) => value;\n\
             const closeThrows = {{ [Symbol.iterator]: () => ({{ next: () => ({{ value: 1, done: false }}), return() {{ throw new Error('close'); }} }}) }};\n\
             async function f() {{ {body} }}"
        );
        let code = instrumented(&source, "wall_time.js", &wall_time(1.0));
        let value = run_node(&code, "console.log(JSON.stringify(await f() ?? null));");
        assert_eq!(value.to_string(), expected, "{body}");
    }
}

#[test]
fn a_return_measures_its_cleanup_and_its_settlement() {
    let source = "\
function* items() { try { yield 1; } finally { busy(15); } }
async function* asyncItems() { try { yield 1; } finally { await wait(30); } }
const thenable = { then(resolve) { setImmediate(() => { busy(35); resolve(1); }); } };
async function loopPromise() { for (const x of [1]) return wait(25, x); }
async function loopValue(value) { for (const x of items()) return value; }
async function loopThenable() { for (const x of [1]) return thenable; }
async function asyncLoop() { for await (const x of asyncItems()) return Promise.resolve(x); }
async function tryFinally() { try { return wait(25, 1); } finally { busy(15); } }
function syncResource() {
  using r = { [Symbol.dispose]() { busy(15); } };
  return r;
}
function returnBeforeResource() {
  if (true) return wait(25, 1);
  using r = null;
}";
    let options = wall_time(1.0);
    let code = format!(
        "{FAKE_CLOCK_HELPER}\n{}",
        instrumented(source, "wall_time.js", &options)
    );
    let data = run_node(
        &code,
        &format!(
            "for (const f of [loopPromise, loopThenable, asyncLoop, tryFinally, returnBeforeResource]) \
             if (await f() !== 1) throw new Error(f.name); \
             await loopValue(1); syncResource(); {PRINT_STORE}"
        ),
    );
    for (name, total, own) in [
        ("loopPromise", 25.0, 0.0),
        ("loopValue", 15.0, 15.0),
        ("loopThenable", 35.0, 0.0),
        ("asyncLoop", 30.0, 0.0),
        ("tryFinally", 40.0, 15.0),
        ("syncResource", 15.0, 0.0),
        ("returnBeforeResource", 25.0, 0.0),
    ] {
        let entry = &data["wt"]["f"][&fn_id(source, "wall_time.js", &options, name)];
        assert_approx(
            entry["totalMs"].as_f64().unwrap(),
            total,
            &format!("{name} total"),
        );
        assert_approx(
            entry["selfMs"].as_f64().unwrap(),
            own,
            &format!("{name} self"),
        );
    }
}
