use crate::tests::parse_ts as parse_source;

#[test]
fn captures_bare_identifier_call() {
    let info = parse_source("import { execSync } from 'node:child_process';\nexecSync('ls');");
    assert!(
        info.callee_uses.iter().any(|u| u.callee_path == "execSync"),
        "bare identifier call should be captured"
    );
}

#[test]
fn captures_static_member_chain_as_dotted_path() {
    let info = parse_source("import * as cp from 'child_process';\ncp.exec('ls');");
    assert!(
        info.callee_uses.iter().any(|u| u.callee_path == "cp.exec"),
        "static member call should flatten to a dotted path"
    );
}

#[test]
fn keeps_every_site_of_a_repeated_callee_under_one_entry() {
    let source = "console.log('a');\nconsole.log('b');\nconsole.log('c');";
    let info = parse_source(source);
    let uses: Vec<_> = info
        .callee_uses
        .iter()
        .filter(|u| u.callee_path == "console.log")
        .collect();
    assert_eq!(uses.len(), 1, "one entry per path and form");
    assert_eq!(uses[0].span_starts, vec![0, 18, 36], "one start per site");
}

#[test]
fn unwraps_parenthesized_callee() {
    let info = parse_source("(console.log)('hi');");
    assert!(
        info.callee_uses
            .iter()
            .any(|u| u.callee_path == "console.log"),
        "parenthesized callee should unwrap"
    );
}

#[test]
fn skips_computed_member_callee() {
    let info = parse_source("const m = 'log';\nconsole[m]('hi');");
    assert!(
        !info
            .callee_uses
            .iter()
            .any(|u| u.callee_path.starts_with("console")),
        "computed member callee is not statically flattenable"
    );
}

#[test]
fn skips_dynamic_dispatch_callee() {
    // `factory()` itself is a captured identifier call; the OUTER call whose
    // callee is the call result is dynamic dispatch and stays uncaptured.
    let info = parse_source("factory()();");
    assert_eq!(info.callee_uses.len(), 1);
    assert_eq!(info.callee_uses[0].callee_path, "factory");
}

#[test]
fn coexists_with_security_sink_capture() {
    let info = parse_source(
        "import { exec } from 'node:child_process';\nconst cmd = userInput();\nexec(cmd);",
    );
    assert!(
        info.callee_uses.iter().any(|u| u.callee_path == "exec"),
        "callee-use capture should coexist with sink capture"
    );
    assert!(
        info.security_sinks()
            .iter()
            .any(|s| s.callee_path == "node:child_process.exec"),
        "security sink capture should trace the named import"
    );
}

#[test]
fn captures_optional_chaining_callee() {
    // oxc keeps StaticMemberExpression nodes inside chain expressions, so
    // `cp?.exec(...)` flattens to the same dotted path as `cp.exec(...)`.
    let info = parse_source("import * as cp from 'child_process';\ncp?.exec('ls');");
    assert!(
        info.callee_uses.iter().any(|u| u.callee_path == "cp.exec"),
        "optional-chaining callee should flatten like its non-optional form, got {:?}",
        info.callee_uses
    );
}

#[test]
fn zero_arg_and_fully_literal_calls_are_captured() {
    // The security sink channel skips fully-literal and zero-arg calls; the
    // banned-call policy is about WHO calls WHAT, so both must be captured.
    let info = parse_source(
        "import { execSync } from 'child_process';\nexecSync('ls');\nconsole.table();",
    );
    assert!(info.callee_uses.iter().any(|u| u.callee_path == "execSync"));
    assert!(
        info.callee_uses
            .iter()
            .any(|u| u.callee_path == "console.table")
    );
}

fn forms(source: &str) -> Vec<(String, bool, u32)> {
    parse_source(source)
        .callee_uses
        .iter()
        .flat_map(|u| {
            u.span_starts
                .iter()
                .map(|&start| (u.callee_path.clone(), u.is_new, start))
        })
        .collect()
}

#[test]
fn captures_new_without_parentheses_and_parenthesized_callee() {
    assert_eq!(forms("new Mesh;"), vec![("Mesh".to_owned(), true, 0)]);
    assert_eq!(
        forms("new (T.Mesh)();"),
        vec![("T.Mesh".to_owned(), true, 0)]
    );
}

#[test]
fn captures_new_static_member_chain() {
    assert_eq!(
        forms("new T.Group.Inner();"),
        vec![("T.Group.Inner".to_owned(), true, 0)]
    );
}

#[test]
fn groups_sites_per_form_and_keeps_every_site() {
    // new Date() at 0, Date() at 11, new Date() at 18, Date() at 29.
    let source = "new Date();Date();new Date();Date();";
    assert_eq!(
        forms(source),
        vec![
            ("Date".to_owned(), true, 0),
            ("Date".to_owned(), true, 18),
            ("Date".to_owned(), false, 11),
            ("Date".to_owned(), false, 29),
        ]
    );
}

#[test]
fn nested_new_and_call_on_one_line_give_two_entries() {
    assert_eq!(
        forms("new Date(Date());"),
        vec![("Date".to_owned(), true, 0), ("Date".to_owned(), false, 9)]
    );
}

#[test]
fn skips_dynamic_new_callee() {
    // `make()` is a call, so it stays. The two `new` callees do not flatten.
    assert_eq!(
        forms("const m = 'x';\nnew ns[m]();\nnew (make())();"),
        vec![("make".to_owned(), false, 33)]
    );
}

#[test]
fn captures_long_two_segment_member_callee_past_stack_buffer() {
    let long_obj = "a".repeat(80);
    let long_prop = "b".repeat(80);
    let expected = format!("{long_obj}.{long_prop}");
    let source = format!("{expected}();{expected}();");
    let info = parse_source(&source);
    let entry = info
        .callee_uses
        .iter()
        .find(|u| u.callee_path == expected)
        .expect("long static member callee must be captured");
    assert_eq!(entry.span_starts.len(), 2);
    assert!(!entry.is_new);
}

#[test]
fn captures_parenthesized_call_and_member_callees() {
    let source = "(foo)();(a).b();";
    assert_eq!(
        forms(source),
        vec![("foo".to_owned(), false, 0), ("a.b".to_owned(), false, 8)]
    );
}

#[test]
fn captures_this_rooted_field_chains() {
    let info = parse_source(
        "class S {\n  run() {\n    this.prismaClient.booking.update({});\n    (this.dbWrite).prisma.booking.update({});\n    new this.factory.Client();\n  }\n}",
    );
    let paths: Vec<_> = info
        .callee_uses
        .iter()
        .map(|u| (u.callee_path.as_str(), u.is_new))
        .collect();
    assert!(
        paths.contains(&("this.prismaClient.booking.update", false)),
        "{paths:?}"
    );
    assert!(
        paths.contains(&("this.dbWrite.prisma.booking.update", false)),
        "{paths:?}"
    );
    assert!(paths.contains(&("this.factory.Client", true)), "{paths:?}");
}

#[test]
fn skips_direct_this_member_call() {
    // `this.update()` runs a method of the class itself, not a call on an
    // injected receiver, so a `*.update` pattern must not reach it.
    let info = parse_source("class S {\n  run() {\n    this.update({});\n  }\n}");
    assert!(
        !info
            .callee_uses
            .iter()
            .any(|u| u.callee_path.starts_with("this")),
        "{:?}",
        info.callee_uses
    );
}

#[test]
fn captures_identifier_rooted_injected_chain() {
    let info = parse_source("export const run = (deps) => deps.prismaClient.booking.update({});");
    assert!(
        info.callee_uses
            .iter()
            .any(|u| u.callee_path == "deps.prismaClient.booking.update")
    );
}

#[test]
fn looks_through_typescript_wrappers_in_a_callee_chain() {
    let info = parse_source(
        "class S {\n  run() {\n    this.db!.booking.update({});\n    (this.db as Db).booking.create({});\n    (deps.db satisfies Db).booking.delete({});\n    deps!.booking.upsert({});\n    (<Db>deps).booking.findMany({});\n    this.update!();\n  }\n}",
    );
    let paths: Vec<_> = info
        .callee_uses
        .iter()
        .map(|u| u.callee_path.as_str())
        .collect();
    for expected in [
        "this.db.booking.update",
        "this.db.booking.create",
        "deps.db.booking.delete",
        "deps.booking.upsert",
        "deps.booking.findMany",
    ] {
        assert!(
            paths.contains(&expected),
            "{expected} missing from {paths:?}"
        );
    }
    assert!(!paths.contains(&"this.update"), "{paths:?}");
}

#[test]
fn captures_static_string_literal_computed_member_callees() {
    let info = parse_source(
        "\
class S {
  run(obj: any, key: string, factory: any) {
    performance['now']();
    performance?.['now']();
    (performance?.['now'])();
    performance[('now' as const)]();
    globalThis['Math']['random']();
    (globalThis?.Math)['random']();
    globalThis.window['alert']('x');
    new globalThis['Date']();
    this['db']['booking'].update({});
    (this?.db)?.booking['update']({});
    this['update']();
    (this?.['update'])();
    (factory?.())();
    obj['a.b']();
    obj['']();
    obj['foo-bar']();
    obj['0']();
    obj[key]();
    obj[0]();
  }
}
",
    );
    let pairs: Vec<(&str, bool)> = info
        .callee_uses
        .iter()
        .map(|u| (u.callee_path.as_str(), u.is_new))
        .collect();
    for expected in [
        ("performance.now", false),
        ("globalThis.Math.random", false),
        ("globalThis.window.alert", false),
        ("globalThis.Date", true),
        ("this.db.booking.update", false),
    ] {
        assert!(
            pairs.contains(&expected),
            "{expected:?} missing from {pairs:?}"
        );
    }
    let perf = info
        .callee_uses
        .iter()
        .find(|u| u.callee_path == "performance.now" && !u.is_new)
        .expect("performance.now entry");
    assert_eq!(
        perf.span_starts.len(),
        4,
        "all four performance['now']() sites should group under one entry"
    );
    let math = info
        .callee_uses
        .iter()
        .find(|u| u.callee_path == "globalThis.Math.random" && !u.is_new)
        .expect("globalThis.Math.random entry");
    assert_eq!(
        math.span_starts.len(),
        2,
        "both globalThis.Math.random sites should group under one entry"
    );
    let factory_sites = info
        .callee_uses
        .iter()
        .find(|u| u.callee_path == "factory" && !u.is_new)
        .expect("inner factory?.() call");
    assert_eq!(
        factory_sites.span_starts.len(),
        1,
        "outer call on (factory?.())() must not flatten"
    );
    assert!(
        !pairs
            .iter()
            .any(|(path, _)| *path == "this.update" || path.starts_with("obj")),
        "direct this['update'] and invalid or dynamic bracket keys must not capture: {pairs:?}"
    );
}
