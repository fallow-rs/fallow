use fallow_types::extract::{FunctionComplexity, FunctionSplitFacts, compute_line_offsets};
use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

fn analyze(source: &str) -> Vec<FunctionComplexity> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::tsx()).parse();
    let line_offsets = compute_line_offsets(source);
    crate::complexity::compute_complexity(&parsed.program, source, &line_offsets)
}

fn facts(units: &[FunctionComplexity], name: &str) -> FunctionSplitFacts {
    let unit = units
        .iter()
        .find(|unit| unit.name == name && unit.split_facts.is_some())
        .unwrap_or_else(|| panic!("no split facts for `{name}`"));
    unit.split_facts.as_deref().cloned().expect("split facts")
}

fn has_facts(units: &[FunctionComplexity], name: &str) -> bool {
    units
        .iter()
        .any(|unit| unit.name == name && unit.split_facts.is_some())
}

/// Nested loops and conditions: cognitive 1 + 2 + 3 + 4 = 10.
const NESTED: &str = "
function parse(items) {
    for (const item of items) {
        if (item.ok) {
            for (const part of item.parts) {
                if (part.ok) { use(part); }
            }
        }
    }
}";

#[test]
fn a_function_without_helpers_has_an_expanded_total_equal_to_its_score() {
    let units = analyze(NESTED);
    let parse = facts(&units, "parse");
    assert_eq!(parse.cognitive, 10);
    assert_eq!(parse.expanded_cognitive, 10);
    assert_eq!(parse.inlined_helpers, 0);
}

#[test]
fn a_split_with_a_flat_total_keeps_the_expanded_total() {
    // The inner loop moved to a helper, and the call site keeps its depth.
    let units = analyze(
        "
function parse(items) {
    for (const item of items) {
        if (item.ok) {
            readParts(item);
        }
    }
}
function readParts(item) {
    for (const part of item.parts) {
        if (part.ok) { use(part); }
    }
}",
    );
    let parse = facts(&units, "parse");
    assert_eq!(parse.cognitive, 3, "the score of the function falls");
    assert_eq!(
        parse.expanded_cognitive, 10,
        "each of the two increments of the helper gets the depth 2 of the call site"
    );
    assert_eq!(parse.inlined_helpers, 1);
    assert_eq!(parse.callees, ["readParts"]);
    let helper = facts(&units, "readParts");
    assert_eq!((helper.cognitive, helper.expanded_cognitive), (3, 3));
    assert_eq!(helper.call_sites, 1);
}

#[test]
fn a_split_that_removes_nesting_lowers_the_expanded_total() {
    // Guard clauses and a helper call at depth 0.
    let units = analyze(
        "
function parse(items) {
    const usable = items.filter(isUsable);
    readAll(usable);
}
function isUsable(item) { return item.ok; }
function readAll(items) {
    for (const item of items) {
        for (const part of item.parts) {
            if (!part.ok) continue;
            use(part);
        }
    }
}",
    );
    let parse = facts(&units, "parse");
    assert_eq!(parse.cognitive, 0);
    assert_eq!(
        parse.expanded_cognitive, 6,
        "the helper is read at depth 0: 1 + 2 + 3"
    );
    assert_eq!(
        parse.inlined_helpers, 1,
        "`isUsable` is passed as a value, so it is not read inline"
    );
}

#[test]
fn a_helper_with_two_call_sites_is_not_read_inline() {
    let units = analyze(
        "
function parse(a, b) {
    if (a) { check(a); }
    if (b) { check(b); }
}
function check(value) {
    if (value.x) { if (value.y) { use(value); } }
}",
    );
    let parse = facts(&units, "parse");
    assert_eq!(parse.expanded_cognitive, 2);
    assert_eq!(parse.inlined_helpers, 0);
    assert_eq!(parse.callees, ["check"]);
    assert_eq!(facts(&units, "check").call_sites, 2);
}

#[test]
fn an_exported_helper_is_not_read_inline() {
    let units = analyze(
        "
function parse(a) { check(a); }
export function check(value) { if (value) { use(value); } }
function other(a) { verify(a); }
function verify(value) { if (value) { use(value); } }
export { verify };",
    );
    assert_eq!(facts(&units, "parse").expanded_cognitive, 0);
    assert_eq!(
        facts(&units, "other").expanded_cognitive,
        0,
        "the export list is a second reference to the name"
    );
}

#[test]
fn a_callback_that_becomes_a_named_function_keeps_the_expanded_total() {
    let inline = analyze(
        "
function parse(items) {
    if (items) {
        items.forEach((item) => {
            if (item.ok) { use(item); }
        });
    }
}",
    );
    let named = analyze(
        "
function parse(items) {
    if (items) {
        items.forEach((item) => readItem(item));
    }
}
function readItem(item) {
    if (item.ok) { use(item); }
}",
    );
    let before = facts(&inline, "parse");
    let after = facts(&named, "parse");
    assert_eq!(before.cognitive, 1, "the callback has its own score");
    assert_eq!(
        before.expanded_cognitive, 4,
        "the `if` of the callback is two levels below the function: 1 + (1 + 2)"
    );
    assert_eq!(after.expanded_cognitive, before.expanded_cognitive);
    assert_eq!(after.inlined_helpers, 1);
    assert_eq!(after.callees, ["readItem"]);
}

#[test]
fn a_helper_of_a_helper_is_read_inline() {
    let units = analyze(
        "
function parse(a) { if (a) { outer(a); } }
function outer(a) { if (a.x) { inner(a); } }
function inner(a) { if (a.y) { use(a); } }",
    );
    let parse = facts(&units, "parse");
    assert_eq!(parse.expanded_cognitive, 1 + 2 + 3);
    assert_eq!(parse.inlined_helpers, 2);
    assert_eq!(parse.callees, ["outer"]);
}

#[test]
fn a_call_cycle_ends() {
    let units = analyze(
        "
function a(x) { if (x) { b(x); } }
function b(x) { if (x) { a(x); } }
a(1);",
    );
    assert_eq!(facts(&units, "a").expanded_cognitive, 3);
    assert_eq!(facts(&units, "b").call_sites, 1);
}

#[test]
fn a_helper_on_a_call_cycle_is_not_read_inline() {
    // Each function has one call site, and no function has an outside caller.
    let units = analyze(
        "
function a(x) { if (x) { b(x); } }
function b(x) { if (x) { c(x); } }
function c(x) { if (x) { a(x); } }",
    );
    for name in ["a", "b", "c"] {
        let facts = facts(&units, name);
        assert_eq!(facts.expanded_cognitive, 1, "{name}");
        assert!(!facts.single_use, "{name}");
        assert_eq!(facts.inlined_helpers, 0, "{name}");
    }
}

#[test]
fn a_long_chain_of_helpers_is_read_in_one_pass() {
    use std::fmt::Write as _;
    let count = 20_000;
    let mut source = String::new();
    for index in 0..count {
        writeln!(
            source,
            "function f{index}(x) {{ if (x) {{ f{}(x); }} }}",
            index + 1
        )
        .unwrap();
    }
    writeln!(source, "function f{count}(x) {{ return x; }}").unwrap();
    let started = std::time::Instant::now();
    let units = analyze(&source);
    let first = facts(&units, "f0");
    assert_eq!(first.inlined_helpers, 20_000);
    // Helper `k` is read at depth `k`: the sum of 1..=20_000.
    assert_eq!(first.expanded_cognitive, 20_000 * 20_001 / 2);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "a quadratic read of the chain takes minutes"
    );
}

#[test]
fn a_frame_with_many_bindings_classifies_its_writes() {
    use std::fmt::Write as _;
    let mut source = String::from("function big(target) {\n");
    for index in 0..200 {
        writeln!(source, "  let v{index} = 0; v{index} += 1;").unwrap();
    }
    source.push_str("}\nfunction arg(target) {\n");
    for index in 0..200 {
        writeln!(source, "  let v{index} = 0;").unwrap();
    }
    source.push_str("  target.done = true;\n}\nfunction outer(target) {\n");
    for index in 0..200 {
        writeln!(source, "  let v{index} = 0;").unwrap();
    }
    source.push_str(
        "  shared.done = true;\n  const inner = () => { let own = 1; own += 1; };\n  v3 += 1;\n}\n",
    );
    let units = analyze(&source);
    let big = facts(&units, "big");
    assert!(!big.writes_to_argument && !big.writes_to_outer_binding);
    let arg = facts(&units, "arg");
    assert!(arg.writes_to_argument && !arg.writes_to_outer_binding);
    let outer = facts(&units, "outer");
    assert!(!outer.writes_to_argument && outer.writes_to_outer_binding);
    assert!(!facts(&units, "inner").writes_to_outer_binding);
}

#[test]
fn a_method_call_on_this_counts_as_a_call_site() {
    let units = analyze(
        "
class Reader {
    parse(a) { if (a) { this.step(a); } }
    step(a) { if (a.x) { use(a); } }
    #hidden(a) { if (a) { use(a); } }
    run(a) { this.#hidden(a); }
}",
    );
    assert_eq!(facts(&units, "parse").expanded_cognitive, 3);
    assert_eq!(facts(&units, "run").expanded_cognitive, 1);
    assert_eq!(facts(&units, "run").callees, ["#hidden"]);
}

#[test]
fn a_helper_that_writes_to_its_argument_is_marked() {
    let units = analyze(
        "
function assign(target, value) { target.value = value; }
function append(list, value) { list.push(value); }
function merge(target, source) { Object.assign(target, source); }
function bump(counter) { counter.count++; }
function cast(slot, on) { (slot as Slot).on = on; }
function pure(list, value) { const copy = [...list]; copy.push(value); return copy; }
function rebind(value) { value = value + 1; return value; }",
    );
    for name in ["assign", "append", "merge", "bump", "cast"] {
        assert!(facts(&units, name).writes_to_argument, "{name}");
    }
    for name in ["pure", "rebind"] {
        let facts = facts(&units, name);
        assert!(!facts.writes_to_argument, "{name}");
        assert!(!facts.writes_to_outer_binding, "{name}");
    }
}

#[test]
fn a_helper_that_writes_to_an_outer_binding_is_marked() {
    let units = analyze(
        "
let total = 0;
const seen = new Set();
function count(value) { total += value; }
function step() { total++; }
function remember(value) { seen.add(value); }
function field(value) { state.last = value; }
function swap(pair) { [total, state.last] = pair; }
function unpack(pair) { let first; let second; [first, second] = pair; return first + second; }
function local(value) { let sum = 0; sum += value; const own = []; own.push(sum); return own; }
function caught() { try { run(); } catch (error) { error.handled = true; } }
class Box { set(value) { this.value = value; } }",
    );
    for name in ["count", "step", "remember", "field", "swap"] {
        assert!(facts(&units, name).writes_to_outer_binding, "{name}");
    }
    for name in ["unpack", "local", "caught", "set"] {
        assert!(!facts(&units, name).writes_to_outer_binding, "{name}");
    }
}

#[test]
fn two_distinct_literal_returns_are_a_status_code() {
    let units = analyze(
        "
function code(a) { if (a) { return 'skip'; } return 'next'; }
function sign(a) { if (a) { return -1; } return 1; }
function same(a) { if (a) { return 0; } return 0; }
function flag(a) { if (a) { return true; } return false; }
function mixed(a) { if (a) { return 1; } return a.value; }
const arrow = (a) => 1;",
    );
    assert!(facts(&units, "code").status_code_return);
    assert!(facts(&units, "sign").status_code_return);
    for name in ["same", "flag", "mixed", "arrow"] {
        assert!(!facts(&units, name).status_code_return, "{name}");
    }
}

#[test]
fn a_call_on_an_object_is_not_a_call_of_a_plain_function() {
    let units = analyze(
        "
function parse(a) { if (a) { get(a); } }
function get(value) { if (value) { use(value); } }
function other(map) { return map.get(1); }
class Reader {
    run(a) { if (a) { step(a); } }
    step(a) { if (a) { use(a); } }
}",
    );
    let get = facts(&units, "get");
    assert_eq!(get.call_sites, 1, "`map.get(1)` is no call of `get`");
    assert!(
        !get.single_use,
        "`map.get` is a second reference to the name"
    );
    assert_eq!(facts(&units, "parse").inlined_helpers, 0);
    assert_eq!(
        facts(&units, "step").call_sites,
        0,
        "`step(a)` is no call of the method `step`"
    );
    assert_eq!(facts(&units, "run").inlined_helpers, 0);
}

#[test]
fn a_type_reference_is_not_a_reference_to_a_function() {
    let units = analyze(
        "
function parse(a) { if (a) { check(a); } }
function check(value) { if (value) { use(value); } }
type Checker = typeof check;
interface Holder { check: string }",
    );
    assert_eq!(facts(&units, "parse").inlined_helpers, 1);
}

#[test]
fn a_member_with_the_name_of_a_helper_stops_the_inline_read() {
    let units = analyze(
        "
function parse(a) { if (a) { check(a); } }
function check(value) { if (value) { use(value); } }
const table = registry.check;",
    );
    assert_eq!(facts(&units, "parse").inlined_helpers, 0);
}

#[test]
fn only_a_function_with_a_unique_name_of_its_own_has_facts() {
    let units = analyze(
        "
function named() {}
const bound = () => {};
const wrapped = memo(() => {});
const object = { key() {}, other: () => {} };
class A { run() {} }
class B { run() {} }
export default function () {}
[1].map((x) => x);",
    );
    for name in ["named", "bound", "key", "other"] {
        assert!(has_facts(&units, name), "{name}");
    }
    assert!(
        !has_facts(&units, "wrapped"),
        "the arrow is an argument of a call, so the binding name is not its own"
    );
    assert!(!has_facts(&units, "run"), "two functions share the name");
    for name in ["default", "<arrow>", "<module>"] {
        assert!(!has_facts(&units, name), "{name}");
    }
}

#[test]
fn hook_and_prop_increments_stay_out_of_the_totals() {
    let units = analyze(
        "
function Panel({ a, b, c, d, e, f }) {
    const [open] = useState(false);
    if (open) { return <div>{a}</div>; }
    return <span />;
}",
    );
    let panel = units.iter().find(|unit| unit.name == "Panel").unwrap();
    let facts = facts(&units, "Panel");
    assert!(panel.cognitive > 1, "the score holds the React increments");
    assert_eq!(facts.cognitive, 1);
    assert_eq!(facts.expanded_cognitive, 1);
}
