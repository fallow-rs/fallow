use fallow_types::extract::{ImportedName, SemanticFact};

use crate::tests::{parse_ts as parse_source, parse_tsx};

#[test]
fn detects_object_values_whole_use() {
    let info = parse_source("import { Status } from './types';\nObject.values(Status);");
    assert!(info.whole_object_uses.contains(&"Status".to_string()));
}

#[test]
fn detects_object_keys_whole_use() {
    let info = parse_source("import { Dir } from './types';\nObject.keys(Dir);");
    assert!(info.whole_object_uses.contains(&"Dir".to_string()));
}

#[test]
fn detects_for_in_whole_use() {
    let info = parse_source("import { Color } from './types';\nfor (const k in Color) {}");
    assert!(info.whole_object_uses.contains(&"Color".to_string()));
}

#[test]
fn detects_spread_whole_use() {
    let info = parse_source("import { X } from './types';\nconst y = { ...X };");
    assert!(info.whole_object_uses.contains(&"X".to_string()));
}

#[test]
fn computed_member_string_literal_resolves() {
    let info = parse_source("import { Status } from './types';\nStatus[\"Active\"];");
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "Status" && a.member == "Active");
    assert!(
        has_access,
        "Status[\"Active\"] should resolve to a static member access"
    );
}

#[test]
fn computed_member_variable_marks_whole_use() {
    let info = parse_source("import { Status } from './types';\nconst k = 'foo';\nStatus[k];");
    assert!(info.whole_object_uses.contains(&"Status".to_string()));
}

#[test]
fn namespace_destructuring_generates_member_accesses() {
    let info = parse_source("import * as utils from './utils';\nconst { foo, bar } = utils;");
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].imported_name(), ImportedName::Namespace);
    let has_foo = info
        .member_accesses
        .iter()
        .any(|a| a.object == "utils" && a.member == "foo");
    let has_bar = info
        .member_accesses
        .iter()
        .any(|a| a.object == "utils" && a.member == "bar");
    assert!(
        has_foo,
        "Should capture destructured 'foo' as member access"
    );
    assert!(
        has_bar,
        "Should capture destructured 'bar' as member access"
    );
}

#[test]
fn namespace_destructuring_with_rest_marks_whole_object() {
    let info = parse_source("import * as utils from './utils';\nconst { foo, ...rest } = utils;");
    assert!(
        info.whole_object_uses.contains(&"utils".to_string()),
        "Rest pattern should mark namespace as whole-object use"
    );
}

#[test]
fn namespace_destructuring_from_dynamic_import() {
    let info = parse_source(
        "async function f() {\n  const mod = await import('./mod');\n  const { a, b } = mod;\n}",
    );
    let has_a = info
        .member_accesses
        .iter()
        .any(|a| a.object == "mod" && a.member == "a");
    let has_b = info
        .member_accesses
        .iter()
        .any(|a| a.object == "mod" && a.member == "b");
    assert!(
        has_a,
        "Should capture destructured 'a' from dynamic import namespace"
    );
    assert!(
        has_b,
        "Should capture destructured 'b' from dynamic import namespace"
    );
}

#[test]
fn namespace_destructuring_from_require() {
    let info = parse_source("const mod = require('./mod');\nconst { x, y } = mod;");
    let has_x = info
        .member_accesses
        .iter()
        .any(|a| a.object == "mod" && a.member == "x");
    let has_y = info
        .member_accesses
        .iter()
        .any(|a| a.object == "mod" && a.member == "y");
    assert!(
        has_x,
        "Should capture destructured 'x' from require namespace"
    );
    assert!(
        has_y,
        "Should capture destructured 'y' from require namespace"
    );
}

/// Regression test for issue #2348: rendering `<SC.UsedStyle />` through a
/// namespace import must record the same member access as `SC.UsedStyle`
/// in plain expression position.
#[test]
fn jsx_namespace_member_tag_generates_member_access() {
    let info = parse_tsx(
        "import * as SC from './style';\nexport const RenderedStyle = () => <SC.UsedStyle />;",
    );
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].imported_name(), ImportedName::Namespace);
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "SC" && a.member == "UsedStyle");
    assert!(
        has_access,
        "<SC.UsedStyle /> should record SC.UsedStyle as a member access; got {:?}",
        info.member_accesses
    );
}

/// Issue #2348: a nested member tag `<A.B.C />` mirrors the plain-expression
/// walk of `A.B.C`, recording both the innermost `A.B` access (namespace
/// crediting) and the full-path `A.B.C` access.
#[test]
fn jsx_nested_namespace_member_tag_generates_member_accesses() {
    let info = parse_tsx("import * as A from './widgets';\nexport const R = () => <A.B.C />;");
    let has_inner = info
        .member_accesses
        .iter()
        .any(|a| a.object == "A" && a.member == "B");
    let has_outer = info
        .member_accesses
        .iter()
        .any(|a| a.object == "A.B" && a.member == "C");
    assert!(
        has_inner,
        "<A.B.C /> should record A.B for namespace crediting; got {:?}",
        info.member_accesses
    );
    assert!(
        has_outer,
        "<A.B.C /> should record the full A.B.C path; got {:?}",
        info.member_accesses
    );
}

/// Issue #2348: a `this` receiver in JSX tag position (`<this.Foo />`) records
/// the same `this.Foo` access as the plain-expression spelling, and the
/// internal `this@<id>` class-scope qualifier (issue #1821) never leaks into
/// the emitted spellings.
#[test]
fn jsx_this_member_tag_generates_member_access() {
    let info = parse_tsx(
        "class Panel {\n  Foo = () => null;\n  render() {\n    return <this.Foo />;\n  }\n}\nexport const panel = new Panel();",
    );
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "this" && a.member == "Foo");
    assert!(
        has_access,
        "<this.Foo /> should record this.Foo as a member access; got {:?}",
        info.member_accesses
    );
    assert!(
        info.member_accesses.iter().all(|a| !a.object.contains('@')),
        "no emitted spelling may keep the internal this@<id> qualifier; got {:?}",
        info.member_accesses
    );
}

/// Issue #2348: a class-instance receiver in JSX tag position (`<w.Card />`)
/// records the same member access as the plain-expression spelling, feeding
/// the bound-member resolution that credits local class members.
#[test]
fn jsx_class_instance_member_tag_generates_member_access() {
    let info = parse_tsx(
        "class Widgets {\n  Card = () => null;\n}\nconst w = new Widgets();\nexport const R = () => <w.Card />;",
    );
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "w" && a.member == "Card");
    assert!(
        has_access,
        "<w.Card /> should record w.Card as a member access; got {:?}",
        info.member_accesses
    );
}

/// Issue #2348: the closing tag of a non-self-closing member-expression
/// element must not double-record the access.
#[test]
fn jsx_namespace_member_tag_records_single_access_for_paired_tags() {
    let info = parse_tsx(
        "import * as SC from './style';\nexport const R = () => <SC.Layout>text</SC.Layout>;",
    );
    let count = info
        .member_accesses
        .iter()
        .filter(|a| a.object == "SC" && a.member == "Layout")
        .count();
    assert_eq!(
        count, 1,
        "paired tags should record exactly one SC.Layout access; got {:?}",
        info.member_accesses
    );
}

#[test]
fn non_namespace_destructuring_records_member_access() {
    // `const { a } = obj` reads `obj.a`, so it records the same access as the
    // member expression. An imported instance or a `this.field` source needs
    // this access to credit its class members.
    let info =
        parse_source("import { foo } from './utils';\nconst obj = { a: 1 };\nconst { a } = obj;");
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "obj" && a.member == "a"),
        "destructuring must record the same access as `obj.a`"
    );
}

/// Regression test for issue #845: a method call on a value narrowed by
/// `if (x instanceof ClassName)` must be credited as a use of
/// `ClassName.method`, preventing a false `unused-class-member` finding.
#[test]
fn instanceof_narrowed_method_call_is_credited_as_class_member_use() {
    let info = parse_source(
        r"
import { BaseException } from './exceptions';
function handle(e) {
    if (e instanceof BaseException) {
        e.getMessage();
    }
}
",
    );
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "BaseException" && a.member == "getMessage");
    assert!(
        has_access,
        "e.getMessage() inside `if (e instanceof BaseException)` must be \
         credited as BaseException.getMessage; got member_accesses = {:?}",
        info.member_accesses,
    );
}

/// Regression test for issue #845: `&&`-chained instanceof guards must all
/// contribute narrowings so each narrowed local's method calls are credited.
#[test]
fn instanceof_narrowing_through_logical_and_chain() {
    let info = parse_source(
        r"
import { FooError } from './foo';
import { BarError } from './bar';
function handle(a, b) {
    if (a instanceof FooError && b instanceof BarError) {
        a.getFooMessage();
        b.getBarMessage();
    }
}
",
    );
    let has_foo = info
        .member_accesses
        .iter()
        .any(|a| a.object == "FooError" && a.member == "getFooMessage");
    let has_bar = info
        .member_accesses
        .iter()
        .any(|a| a.object == "BarError" && a.member == "getBarMessage");
    assert!(
        has_foo,
        "a.getFooMessage() inside `if (a instanceof FooError && ...)` must be \
         credited as FooError.getFooMessage; got member_accesses = {:?}",
        info.member_accesses,
    );
    assert!(
        has_bar,
        "b.getBarMessage() inside `if (... && b instanceof BarError)` must be \
         credited as BarError.getBarMessage; got member_accesses = {:?}",
        info.member_accesses,
    );
}

#[test]
fn template_literal_new_class_credits_to_string() {
    let info =
        parse_source("import { Money } from './money';\nconst label = `Total: ${new Money(5)}`;");
    let has_access = info
        .member_accesses
        .iter()
        .any(|a| a.object == "Money" && a.member == "toString");
    assert!(
        has_access,
        "`${{new Money()}}` in a template literal must credit Money.toString; \
         got member_accesses = {:?}",
        info.member_accesses,
    );
}

#[test]
fn string_call_new_class_credits_to_string() {
    let info = parse_source("import { Money } from './money';\nconst s = String(new Money(1));");
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "String(new Money()) must credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn string_concat_new_class_credits_to_string() {
    let info = parse_source("import { Money } from './money';\nconst s = '' + new Money(1);");
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "'' + new Money() must credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn string_concat_prefix_new_class_credits_to_string() {
    let info =
        parse_source("import { Money } from './money';\nconst s = new Money(1) + ' suffix';");
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "new Money() + ' suffix' must credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn numeric_plus_new_class_does_not_credit_to_string() {
    // Sibling operand is a numeric literal, not a string: no coercion proof.
    let info = parse_source("import { Num } from './num';\nconst n = new Num() + 5;");
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Num" && a.member == "toString"),
        "new Num() + 5 must NOT credit Num.toString (numeric context); got {:?}",
        info.member_accesses,
    );
}

#[test]
fn bare_new_class_not_in_coercion_does_not_credit_to_string() {
    // A constructed instance NOT in a coercion position must not be credited.
    let info = parse_source("import { Money } from './money';\nconst m = new Money(1);");
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "a bare `new Money()` must NOT credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn tagged_template_new_class_does_not_credit_to_string() {
    // A tagged template's tag function receives the raw values and does NOT
    // coerce interpolations via toString (Lit `html`, styled-components, gql),
    // so a direct `new Money()` interpolation must NOT credit Money.toString.
    // Regression for #1638 (tagged-template over-credit).
    let info = parse_source(
        "import { Money } from './money';\nconst t = html`<span>${new Money(1)}</span>`;",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "a tagged-template interpolation must NOT credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn nested_plain_template_in_tagged_credits_to_string() {
    // A plain template literal nested inside a tagged-template interpolation
    // still coerces, so the inner `${new Money()}` credits Money.toString.
    let info = parse_source(
        "import { Money } from './money';\nconst t = html`<span>${`x ${new Money(1)}`}</span>`;",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Money" && a.member == "toString"),
        "a plain template nested in a tagged interpolation must credit Money.toString; got {:?}",
        info.member_accesses,
    );
}

// Issue #1793: array-typed formal parameter iteration binding. The TOP-LEVEL
// function shape is load-bearing: recording the element type from the function
// declaration scope (not `visit_formal_parameter`) is required because the
// function-body scoped frame is not yet pushed at param-visit time, so a
// top-level function's params would otherwise be silently dropped.

#[test]
fn top_level_fn_array_param_for_of_credits_element_class_member() {
    let info = parse_source(
        "class Item { used() {} }\n\
         function run(items: Item[]) {\n\
           for (const item of items) {\n\
             item.used();\n\
           }\n\
         }",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Item" && a.member == "used"),
        "a for-of over an array-typed top-level fn param must credit Item.used; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn top_level_fn_array_param_map_callback_credits_element_class_member() {
    let info = parse_source(
        "class Item { used() {} }\n\
         function run(items: Item[]) {\n\
           items.forEach((item) => item.used());\n\
         }",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Item" && a.member == "used"),
        "a .forEach callback over an array-typed top-level fn param must credit Item.used; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn top_level_fn_builtin_array_param_records_no_class_binding() {
    // `number[]` has a builtin element, so the loop variable must NOT bind to
    // any class; `Item.used` must not appear.
    let info = parse_source(
        "class Item { used() {} }\n\
         function run(items: number[]) {\n\
           for (const item of items) {\n\
             item.used();\n\
           }\n\
         }",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Item" && a.member == "used"),
        "a number[] element must not bind the loop variable to a class; got {:?}",
        info.member_accesses,
    );
}

// Issue #1793: `Promise.all(arr.map(cb))` element inference.

#[test]
fn promise_all_map_credits_element_from_return_type_declared_after_consumer() {
    // `makeThing` is declared AFTER `consume`, proving the pre-pass makes the
    // inference declaration-order independent.
    let info = parse_source(
        "class Thing { greet() {} }\n\
         async function consume() {\n\
           const xs = await Promise.all(['a', 'b'].map(async (n) => makeThing(n)));\n\
           xs.forEach((x) => x.greet());\n\
         }\n\
         async function makeThing(n: string): Promise<Thing> {\n\
           return new Thing();\n\
         }",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "Thing" && a.member == "greet"),
        "Promise.all(arr.map(async n => makeThing(n))) must type xs as Thing[] via makeThing's Promise<Thing> return; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn promise_all_settled_map_records_no_element_binding() {
    let info = parse_source(
        "class Thing { greet() {} }\n\
         async function consume() {\n\
           const xs = await Promise.allSettled(['a'].map(async (n) => makeThing(n)));\n\
           xs.forEach((x) => x.greet());\n\
         }\n\
         async function makeThing(n: string): Promise<Thing> {\n\
           return new Thing();\n\
         }",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Thing" && a.member == "greet"),
        "Promise.allSettled must not type xs (only `all` yields the resolved element array); got {:?}",
        info.member_accesses,
    );
}

#[test]
fn promise_all_map_imported_callee_records_no_element_binding() {
    // An imported callee has no local return type in the pre-pass map.
    let info = parse_source(
        "import { makeThing } from './factory';\n\
         class Thing { greet() {} }\n\
         async function consume() {\n\
           const xs = await Promise.all(['a'].map(async (n) => makeThing(n)));\n\
           xs.forEach((x) => x.greet());\n\
         }",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Thing" && a.member == "greet"),
        "an imported map-callback callee must not credit an element class; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn promise_all_map_multi_statement_callback_records_no_element_binding() {
    let info = parse_source(
        "class Thing { greet() {} }\n\
         async function consume() {\n\
           const xs = await Promise.all(['a'].map(async (n) => {\n\
             if (n) {\n\
               return makeThing(n);\n\
             }\n\
             return makeThing(n);\n\
           }));\n\
           xs.forEach((x) => x.greet());\n\
         }\n\
         async function makeThing(n: string): Promise<Thing> {\n\
           return new Thing();\n\
         }",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "Thing" && a.member == "greet"),
        "a multi-statement conditional-return callback must not credit an element class; got {:?}",
        info.member_accesses,
    );
}

#[test]
fn cyclic_object_binding_candidates_terminate() {
    // Each object references its predecessor twice, so the cycle can multiply candidate paths.
    // The class instance seeds those paths and must remain resolvable despite the caps.
    use std::fmt::Write as _;
    let mut source = String::from("class C { m() {} }\nconst c = new C();\n");
    let nodes = 40;
    for i in 0..nodes {
        let prev = (i + nodes - 1) % nodes;
        let _ = writeln!(source, "const n{i} = {{ a: n{prev}, b: n{prev}, s: c }};");
    }
    source.push_str("n1.s.m();\n");
    let info = parse_source(&source);
    // The direct one-hop path still resolves through the cycle guard.
    assert!(info.member_accesses.iter().any(|m| m.member == "m"));
}

fn spy_call_credits_one_member(source: &str) {
    let info = parse_source(source);
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "target" && a.member == "helper"),
        "spy call must record `target.helper`: {:?}",
        info.member_accesses
    );
    assert!(
        !info.whole_object_uses.contains(&"target".to_string()),
        "spy call with a static member must not use the whole namespace: {source}"
    );
}

fn spy_call_uses_whole_namespace(source: &str) {
    let info = parse_source(source);
    assert!(
        info.whole_object_uses.contains(&"target".to_string()),
        "call must keep the whole-namespace use: {source}"
    );
}

#[test]
fn namespace_spy_call_with_static_member_records_member_access() {
    for source in [
        "import { vi } from 'vitest';\nimport * as target from './target';\nvi.spyOn(target, 'helper');",
        "import * as target from './target';\nvi.spyOn(target, 'helper');",
        "import * as target from './target';\njest.spyOn(target, `helper`);",
        "import { jest } from '@jest/globals';\nimport * as target from './target';\njest.spyOn(target, 'helper');",
        "import { spyOn } from 'bun:test';\nimport * as target from './target';\nspyOn(target, 'helper');",
        "import * as target from './target';\nit('x', () => { spyOn(target, 'helper'); });",
        "import { mock } from 'node:test';\nimport * as target from './target';\nmock.method(target, 'helper');",
        "import { test } from 'node:test';\nimport * as target from './target';\ntest('x', (t) => { t.mock.method(target, 'helper'); });",
    ] {
        spy_call_credits_one_member(source);
    }
}

#[test]
fn namespace_spy_call_without_static_member_keeps_whole_object_use() {
    for source in [
        // The member name is not a static string.
        "import * as target from './target';\nconst name = 'helper';\nvi.spyOn(target, name);",
        "import * as target from './target';\nconst name = 'helper';\nvi.spyOn(target, `${name}`);",
        // A local function named `spyOn` can read every export.
        "import * as target from './target';\nconst spyOn = (o: object, k: string) => Reflect.get(o, k);\nspyOn(target, 'helper');",
        "import * as target from './target';\nit('x', () => { spyOn(target, 'helper'); });\nfunction spyOn(o: object, k: string) { return Object.keys(o).concat(k); }",
        // A `spyOn` import from a module that is not a test framework.
        "import { spyOn } from './spy';\nimport * as target from './target';\nspyOn(target, 'helper');",
        // A `mock` binding that does not come from `node:test`.
        "import * as target from './target';\nconst mock = { method: (o: object, k: string) => Reflect.get(o, k) };\nmock.method(target, 'helper');",
        // A local `vi` object.
        "import * as target from './target';\nconst vi = { spyOn: (o: object, k: string) => Reflect.get(o, k) };\nvi.spyOn(target, 'helper');",
    ] {
        spy_call_uses_whole_namespace(source);
    }
}

#[test]
fn namespace_spy_call_on_shadowed_namespace_records_nothing() {
    let info = parse_source(
        "import * as target from './target';\nfunction f(target: object) { vi.spyOn(target, 'helper'); }",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "target" && a.member == "helper"),
        "a shadowed namespace binding must not record a member access"
    );
}

/// The most links a recorded receiver name holds.
const RECORDED_LINKS: usize = 64;

#[test]
fn long_member_chain_records_receiver_names_up_to_the_cap() {
    const LINKS: usize = 500;
    for link in [".b", "?.b"] {
        let info = parse_source(&format!(
            "import {{ a }} from './a';\nexport const x = a{};",
            link.repeat(LINKS)
        ));
        let deepest = format!("a{}", ".b".repeat(RECORDED_LINKS));
        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == deepest && access.member == "b"),
            "a `{link}` chain must record the receiver name at the cap"
        );
        assert!(
            info.member_accesses
                .iter()
                .all(|access| access.object.len() <= deepest.len()),
            "a `{link}` chain must record no receiver name past the cap"
        );
    }
}

/// A chain long enough that a record per link with the full chain name
/// makes about 400 MB of output.
const LONG_CHAIN_LINKS: usize = 20_000;

/// Extract `source` on a thread with a large stack: the recursive AST walk
/// needs more than the default test thread stack for a long chain.
fn parse_long_chain(source: String) -> fallow_types::extract::ModuleInfo {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || parse_source(&source))
        .expect("spawn the extraction thread")
        .join()
        .expect("extraction must not panic")
}

#[test]
fn long_member_chain_records_a_bounded_receiver_output() {
    let info = parse_long_chain(format!(
        "export const x = a{};\n",
        ".b".repeat(LONG_CHAIN_LINKS)
    ));
    let longest = info
        .member_accesses
        .iter()
        .map(|access| access.object.matches('.').count())
        .max();
    assert_eq!(longest, Some(RECORDED_LINKS));
    assert_eq!(info.member_accesses.len(), RECORDED_LINKS + 1);
}

#[test]
fn long_fluent_chain_records_each_step_name_once() {
    let info = parse_long_chain(format!(
        "import {{ a }} from './a';\nexport const x = a{};\n",
        ".b()".repeat(LONG_CHAIN_LINKS)
    ));
    let chains = info
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::FluentChainMemberAccess(access) => Some(access.steps.len()),
            _ => None,
        })
        .collect::<Vec<_>>();
    // One fact for the chain, with the one distinct step name `b`.
    assert_eq!(chains, [1]);
}

#[test]
fn long_fluent_chain_of_distinct_steps_records_one_linear_fact() {
    let mut steps = String::new();
    for step in 0..LONG_CHAIN_LINKS {
        steps.push_str(".m");
        steps.push_str(&step.to_string());
        steps.push_str("()");
    }
    let info = parse_long_chain(format!(
        "import {{ a }} from './a';\nexport const x = a{steps};\n"
    ));
    let chains = info
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::FluentChainMemberAccess(access) => Some(access.steps.len()),
            _ => None,
        })
        .collect::<Vec<_>>();
    // A fact for each call held the steps before it: O(N^2) step names.
    assert_eq!(chains, [LONG_CHAIN_LINKS - 1]);
}

/// The deepest receiver and the number of member accesses that `info` holds.
fn receiver_output_bound(info: &fallow_types::extract::ModuleInfo) -> (Option<usize>, usize) {
    let longest = info
        .member_accesses
        .iter()
        .map(|access| access.object.matches('.').count())
        .max();
    (longest, info.member_accesses.len())
}

#[test]
fn long_heritage_type_name_records_a_bounded_receiver_output() {
    let info = parse_long_chain(format!(
        "export interface X extends a{} {{}}\n",
        ".b".repeat(LONG_CHAIN_LINKS)
    ));
    assert_eq!(
        receiver_output_bound(&info),
        (Some(RECORDED_LINKS), RECORDED_LINKS + 1)
    );
}

#[test]
fn long_jsx_member_tag_records_a_bounded_receiver_output() {
    let source = format!("export const x = <a{} />;\n", ".b".repeat(LONG_CHAIN_LINKS));
    let info = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || parse_tsx(&source))
        .expect("spawn the extraction thread")
        .join()
        .expect("extraction must not panic");
    assert_eq!(
        receiver_output_bound(&info),
        (Some(RECORDED_LINKS), RECORDED_LINKS + 1)
    );
}

#[test]
fn long_text_member_tag_records_a_bounded_receiver_output() {
    let tag = format!("a{}", ".b".repeat(LONG_CHAIN_LINKS));
    for (path, source) in [
        (
            "test.mdx",
            format!("import * as a from './a'\n\n<{tag}>x</{tag}>\n"),
        ),
        (
            "test.astro",
            format!("---\nimport * as a from './a';\n---\n<{tag} />\n"),
        ),
    ] {
        let info = std::thread::Builder::new()
            .stack_size(1 << 30)
            .spawn(move || crate::tests::parse_at_path(path, &source))
            .expect("spawn the extraction thread")
            .join()
            .expect("extraction must not panic");
        assert_eq!(
            receiver_output_bound(&info),
            (Some(RECORDED_LINKS), RECORDED_LINKS + 1),
            "{path}"
        );
    }
}

fn member_name_probes(info: &fallow_types::extract::ModuleInfo) -> Vec<&str> {
    info.semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::MemberNameProbe(probe) => Some(probe.name.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn in_operator_string_literal_records_member_name_probe() {
    let info = parse_source(
        "export const detailOf = (cause: unknown) =>\n  typeof cause === 'object' && cause !== null && 'displayDetail' in cause\n    ? cause.displayDetail : undefined;",
    );
    assert_eq!(member_name_probes(&info), vec!["displayDetail"]);
}

#[test]
fn reflect_has_string_literal_records_member_name_probe() {
    let info = parse_source("export const hasHint = (x: object) => Reflect.has(x, `retryHint`);");
    assert_eq!(member_name_probes(&info), vec!["retryHint"]);
}

#[test]
fn shadowed_reflect_has_records_no_member_name_probe() {
    let info = parse_source(
        "export const check = (x: object) => {\n  const Reflect = { has: (_a: object, _b: string) => true };\n  return Reflect.has(x, 'retryHint');\n};",
    );
    assert!(member_name_probes(&info).is_empty());
}

#[test]
fn dynamic_probe_keys_record_no_member_name_probe() {
    let info = parse_source(
        "export const probe = (key: string, x: object, y: object) =>\n  key in x || Reflect.has(y, key) || Object.hasOwn(x, 'own') || `a${key}` in y;",
    );
    assert!(member_name_probes(&info).is_empty());
}

/// Issue #5064: a bare use of a local that shadows a namespace import is not
/// a use of the import. Each source declares a local `e` in a scope form that
/// a name-based scope stack misses, and uses it as a whole value.
#[test]
fn shadowing_local_is_not_a_whole_object_use_of_namespace_import() {
    let cases = [
        (
            "catch parameter",
            "export const run = () => { try { e.a(); } catch (e) { return String(e); } };",
        ),
        (
            "static block",
            "e.a(); export class C { static { const e = 1; String(e); } }",
        ),
        (
            "named function expression",
            "e.a(); export const f = function e() { return String(e); };",
        ),
        (
            "named class expression",
            "e.a(); export const K = class e { m() { return String(e); } };",
        ),
    ];
    for (form, body) in cases {
        let info = parse_source(&format!("import * as e from './errors';\n{body}"));
        assert!(
            !info.whole_object_uses.contains(&"e".to_string()),
            "a {form} named `e` must not use the namespace import as a whole, found: {:?}",
            info.whole_object_uses
        );
    }
}

/// Issue #5064: a use of the import binding still counts when a shadowing
/// local of the same name exists in another scope of the file.
#[test]
fn namespace_import_whole_use_survives_shadowing_catch_parameter() {
    let info = parse_source(
        "import * as e from './errors';
        export const run = () => {
            try { return Object.keys(e); } catch (e) { return String(e); }
        };",
    );
    assert!(
        info.whole_object_uses.contains(&"e".to_string()),
        "the use of the import binding must stay a whole-object use, found: {:?}",
        info.whole_object_uses
    );
}

/// Issue #5064: a nested namespace binding with the name of a namespace
/// import is not a shadow that removes the credit. A whole use of the
/// nested `require` binding still records the name.
#[test]
fn nested_require_namespace_with_import_name_keeps_whole_object_use() {
    let info = parse_source(
        "import * as e from './errors';
        e.a();
        export const f = () => { const e = require('./other'); return Object.keys(e); };",
    );
    assert!(
        info.whole_object_uses.contains(&"e".to_string()),
        "a whole use of the nested require binding must stay recorded, found: {:?}",
        info.whole_object_uses
    );
}

/// Issue #5064: a nested namespace binding of the import name in one
/// function does not keep the credit for a shadowing local in another.
#[test]
fn sibling_require_namespace_does_not_keep_credit_for_catch_shadow() {
    let info = parse_source(
        "import * as e from './errors';
        e.a();
        function f() { const e = require('./x'); e.b(); }
        function g() { try {} catch (e) { String(e); } }
        export { f, g };",
    );
    assert!(
        !info.whole_object_uses.contains(&"e".to_string()),
        "the catch parameter in `g` must not use the import as a whole, found: {:?}",
        info.whole_object_uses
    );
}

/// Issue #5231: a dotted read on a local that shadows a namespace import is
/// not a read of the import. Each source declares a local `e` in a scope form
/// that a name-based scope stack misses, and reads `message` on it.
#[test]
fn shadowing_local_member_read_is_not_a_namespace_member_access() {
    let cases = [
        (
            "catch parameter",
            "export const run = () => { try { e.a(); } catch (e) { return e.message; } };",
        ),
        (
            "catch parameter with a computed key",
            "export const run = () => { try { e.a(); } catch (e) { return e['message']; } };",
        ),
        (
            "catch parameter with a chain",
            "export const run = () => { try { e.a(); } catch (e) { return e.message.length; } };",
        ),
        (
            "static block",
            "e.a(); export class C { static { const e = { message: 1 }; console.log(e.message); } }",
        ),
    ];
    for (form, body) in cases {
        let info = parse_source(&format!("import * as e from './errors';\n{body}"));
        assert!(
            !info
                .member_accesses
                .iter()
                .any(|access| access.object == "e" && access.member == "message"),
            "a {form} named `e` must not read `message` of the import, found: {:?}",
            info.member_accesses
        );
        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == "e" && access.member == "a"),
            "{form}: the read of the import itself must stay recorded"
        );
    }
}

/// Issue #5317: a declaration in a nested scope form is local to that form.
/// A later read of the namespace import in the enclosing function must stay
/// recorded. Each source declares `e` in one scope form and reads `e.a` after
/// that form.
#[test]
fn nested_scope_declaration_does_not_hide_a_later_namespace_read() {
    let cases = [
        (
            "static block const",
            "export const run = () => { class C { static { const e = 1; void e; } } e.a(); return C; };",
        ),
        (
            "static block var",
            "export const run = () => { class C { static { var e = 1; void e; } } e.a(); return C; };",
        ),
        (
            "static block function",
            "export const run = () => { class C { static { function e() {} void e; } } e.a(); return C; };",
        ),
        (
            "switch case const",
            "export const run = (k: number) => { switch (k) { case 1: const e = 1; void e; } e.a(); };",
        ),
        (
            "switch case class",
            "export const run = (k: number) => { switch (k) { default: class e {} void e; } e.a(); };",
        ),
        (
            "module-scope static block const",
            "export class C { static { const e = 1; void e; } }\ne.a();",
        ),
        (
            "module-scope switch case const",
            "declare const k: number;\nswitch (k) { case 1: const e = 1; void e; }\ne.a();",
        ),
        (
            "labeled block const",
            "export const run = () => { l: { const e = 1; void e; break l; } e.a(); };",
        ),
        (
            "for head const",
            "export const run = () => { for (const e of [1]) { void e; } e.a(); };",
        ),
        (
            "catch body const",
            "export const run = () => { try {} catch { const e = 1; void e; } e.a(); };",
        ),
    ];
    let missed: Vec<&str> = cases
        .into_iter()
        .filter(|(_, body)| {
            let info = parse_source(&format!("import * as e from './errors';\n{body}"));
            !info
                .member_accesses
                .iter()
                .any(|access| access.object == "e" && access.member == "a")
        })
        .map(|(form, _)| form)
        .collect();
    assert!(
        missed.is_empty(),
        "the read of the import after these forms is lost: {missed:?}"
    );
}

/// Issue #5317: a `var` in a nested block or a switch case hoists to the
/// enclosing function. A later read of that name in the function reads the
/// local, not the namespace import.
#[test]
fn hoisted_var_in_a_nested_form_hides_a_later_namespace_read() {
    let cases = [
        (
            "switch case var",
            "export const run = (k: number) => { switch (k) { case 1: var e = { message: 1 }; } String(e); return e.message; };",
        ),
        (
            "block var",
            "export const run = (k: number) => { if (k) { var e = { message: 1 }; } String(e); return e.message; };",
        ),
    ];
    let credits_import = |body: &str| {
        let info = parse_source(&format!("import * as e from './errors';\n{body}"));
        info.member_accesses
            .iter()
            .any(|access| access.object == "e" && access.member == "message")
            || info.whole_object_uses.contains(&"e".to_string())
    };
    assert!(
        credits_import("export const run = () => { String(e); return e.message; };"),
        "without a local, the reads must credit the import"
    );
    let credited: Vec<&str> = cases
        .into_iter()
        .filter(|(_, body)| credits_import(body))
        .map(|(form, _)| form)
        .collect();
    assert!(
        credited.is_empty(),
        "a read of the hoisted local after these forms credits the import: {credited:?}"
    );
}

/// Issue #5231: a dotted read through the import binding still counts when
/// a shadowing local of the same name exists in another scope of the file.
#[test]
fn namespace_member_read_survives_shadowing_catch_parameter() {
    let info = parse_source(
        "import * as e from './errors';
        export const run = () => {
            try { return e.message; } catch (e) { return String(e); }
        };",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "e" && access.member == "message"),
        "the read of the import binding must stay recorded, found: {:?}",
        info.member_accesses
    );
}

/// Issue #5231: a deferred read on a namespace import keeps the walk-time
/// scope facts. A nested class binding with the import name in another
/// function must not credit the class with the module-scope read.
#[test]
fn deferred_namespace_read_does_not_credit_later_nested_class_binding() {
    let info = parse_source(
        "import * as NS from './x';
        import { Foo } from './foo';
        NS.bar;
        export function f() { const NS = new Foo(); return NS; }",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "NS" && access.member == "bar"),
        "the read of the import must stay recorded, found: {:?}",
        info.member_accesses
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|access| access.object == "Foo" && access.member == "bar"),
        "the module-scope read must not credit the nested class binding, found: {:?}",
        info.member_accesses
    );
}

/// Issue #5231: a call or index link after the root still finds the root
/// identifier, so a shadowing local is not a read of the import.
#[test]
fn shadowing_local_with_call_or_index_link_is_not_a_namespace_member_access() {
    for body in [
        "export const run = () => { try { e.a(); } catch (e) { return e().message; } };",
        "export const run = () => { try { e.a(); } catch (e) { return e[0].message; } };",
    ] {
        let info = parse_source(&format!("import * as e from './errors';\n{body}"));
        assert!(
            !info
                .member_accesses
                .iter()
                .any(|access| access.object.starts_with('e') && access.member == "message"),
            "`{body}` must not read `message` of the import, found: {:?}",
            info.member_accesses
        );
        assert!(
            !info.whole_object_uses.contains(&"e".to_string()),
            "`{body}` must not use the whole import"
        );
    }
}

#[test]
fn computed_read_with_unknown_key_uses_the_whole_namespace_import() {
    let info = parse_source(
        "import * as e from './errors';\nexport const run = (k: string) => { try { e.a(); } catch (x) { return e[k]; } };",
    );
    assert!(info.whole_object_uses.contains(&"e".to_string()));
}

#[test]
fn namespace_factory_call_emits_fact_and_plain_object_call_does_not() {
    let info = parse_source(
        "import * as z from './zod';\n\
         const obj = { string: () => ({ email() {} }) };\n\
         export function run() {\n\
           z.string().email();\n\
           obj.string().email();\n\
         }",
    );
    let facts: Vec<(&str, &str)> = info
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access) => {
                Some((access.callee_name.as_str(), access.member.as_str()))
            }
            _ => None,
        })
        .collect();
    assert!(
        facts.contains(&("z.string", "email")),
        "namespace factory call must emit FactoryFnMemberAccess, found: {facts:?}"
    );
    assert!(
        !facts.iter().any(|(callee, _)| callee.starts_with("obj.")),
        "non-namespace object method call must not emit FactoryFnMemberAccess, found: {facts:?}"
    );
}

#[test]
fn indexed_access_on_shadowing_type_parameter_does_not_credit_imported_class() {
    let info = parse_source(
        "import { A } from './a';\n\
         export type T<A extends { handler: string }> = A['handler'];\n\
         export interface I<A extends { onClick: () => void }> { fn: A['onClick']; }\n\
         export type Real = A['live'];\n",
    );
    assert!(
        !info
            .member_accesses
            .iter()
            .any(|a| a.object == "A" && (a.member == "handler" || a.member == "onClick")),
        "type parameter A must shadow imported class A in indexed access, found: {:?}",
        info.member_accesses
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "A" && a.member == "live"),
        "unshadowed indexed access on A must still be recorded, found: {:?}",
        info.member_accesses
    );
}

#[test]
fn factory_result_variable_does_not_leak_across_sibling_scopes() {
    let info = parse_source(
        "import * as z from './zod';\n\
         const obj = { string: () => ({ email() {} }) };\n\
         export function f() {\n\
           const s = z.string();\n\
           s.trim();\n\
         }\n\
         export function g() {\n\
           const s = obj.string();\n\
           s.email();\n\
         }\n",
    );
    let facts: Vec<(&str, &str)> = info
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access) => {
                Some((access.callee_name.as_str(), access.member.as_str()))
            }
            _ => None,
        })
        .collect();
    assert!(
        facts.contains(&("z.string", "trim")),
        "f() read on z.string() must be recorded, found: {facts:?}"
    );
    assert!(
        !facts.contains(&("z.string", "email")),
        "g() read on unrelated local s must not leak to f()'s z.string() binding, found: {facts:?}"
    );
}

#[test]
fn factory_result_passed_on_under_the_same_name_credits_the_reads() {
    // A helper binds `store` to the imported factory result and passes it on.
    // Each user gets that value through a declaration that does not show it
    // (issue #7289).
    let reads_open = |source: &str| {
        let info = parse_source(&format!(
            "import {{ createStore }} from './factory';\n{source}\n"
        ));
        info.semantic_facts.iter().any(|fact| {
            matches!(
                fact,
                fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access)
                    if access.callee_name == "createStore"
                        && access.member == "open"
                        && access.awaited
            )
        })
    };
    let setup = "async function setup() { const store = await createStore(); return { store }; }";
    let get = "async function get() { const store = await createStore(); return store; }";
    for (helper, user) in [
        (setup, "const { store } = await setup(); store.open();"),
        (setup, "const { store } = await setup(); store['open']();"),
        (
            setup,
            "const { store } = await setup(); const { open } = store;",
        ),
        (
            setup,
            "function read() { store.open(); } const { store } = await setup();",
        ),
        (
            setup,
            "async function a() { const store = (await setup()).store; store.open(); }",
        ),
        (setup, "setup().then(({ store }) => store.open());"),
        (
            setup,
            "function a({ store }: Awaited<ReturnType<typeof setup>>) { store.open(); }",
        ),
        (
            setup,
            "let store: any; ({ store } = await setup()); store.open();",
        ),
        (get, "const store = await get(); store.open();"),
        (
            get,
            "const wrap = () => get(); const store = await wrap(); store.open();",
        ),
        (
            "async function use(cb) { const store = await createStore(); await cb(store); }",
            "use((store) => store.open());",
        ),
    ] {
        assert!(
            reads_open(&format!("{helper}\n{user}")),
            "must credit the factory result: {user}"
        );
    }
    let local = "async function f() { const store = await createStore(); store.close(); }";
    for (helper, user) in [
        (
            setup,
            "function a() { const store = new Other(); store.open(); }",
        ),
        (
            setup,
            "function a() { const store = { open() {} }; store.open(); }",
        ),
        (setup, "function a(store: Other) { store.open(); }"),
        (
            setup,
            "function a({ store }: { store: Other }) { store.open(); }",
        ),
        (setup, "function a(other) { other.open(); }"),
        // No scope gets the result of `f`, so the names are unrelated.
        (local, "[{ open() {} }].forEach((store) => store.open());"),
        (local, "const { store } = other(); store.open();"),
    ] {
        assert!(
            !reads_open(&format!("{helper}\n{user}")),
            "must not credit the factory result: {helper} {user}"
        );
    }
}

#[test]
fn a_typed_factory_result_credits_its_property_class_when_the_name_repeats() {
    // `ctx` has two bindings, so its reads resolve in lexical scope. The type
    // of the factory result still gives the class of `ctx.admin` (issue #7489).
    const NONE: (bool, bool) = (false, false);
    const HIT: (bool, bool) = (true, false);
    const WHOLE: (bool, bool) = (false, true);
    let credit = |factory: &str, read: &str| {
        let info = parse_source(&format!(
            "import {{ Admin, Other }} from './admin';\n\
             interface Ctx {{ admin: Admin }}\n\
             class Box {{ admin = new Admin(); }}\n\
             interface Port {{ hit(): void }}\n\
             interface Ports {{ admin: Port }}\n\
             {factory}\n\
             async function run() {{ {read} }}\n\
             function other(source: any) {{ const ctx = source.load(); return ctx; }}\n"
        ));
        let hit = info
            .member_accesses
            .iter()
            .any(|access| access.object == "Admin" && access.member == "hit");
        (
            hit,
            info.whole_object_uses.iter().any(|name| name == "Admin"),
        )
    };
    let typed = "function make(): Ctx { return load(); }";
    let promise = "async function make(): Promise<Ctx> { return load(); }";
    let read = "const ctx = make(); ctx.admin.hit();";
    let destructure = "const ctx = make(); const { hit } = ctx.admin;";
    let opaque = "const ctx = make(); Object.keys(ctx.admin);";
    for (factory, read, expected) in [
        (typed, read, HIT),
        (typed, destructure, HIT),
        (typed, opaque, WHOLE),
        (promise, "const ctx = await make(); ctx.admin.hit();", HIT),
        ("function make() { return new Box(); }", read, HIT),
        // A closure reads the local before its declaration.
        (
            typed,
            "const go = () => ctx.admin.hit(); const ctx = make();",
            HIT,
        ),
        // The function passes the result on under the same name.
        (
            typed,
            "const ctx = make(); return { ctx }; }\n\
             async function reader() { const { ctx } = await run(); ctx.admin.hit();",
            HIT,
        ),
        // The object literal gives the class, and the type can differ from it.
        (
            "function make(): Ports { return { admin: new Admin() }; }",
            read,
            HIT,
        ),
        (
            "function make(): Ctx { return { admin: new Other() }; }",
            read,
            NONE,
        ),
        // The literal does not give the final value, so the type also counts.
        (
            "function make(): Ctx { return { admin: new Other(), ...load() }; }",
            read,
            HIT,
        ),
        (
            "function make(): Ctx { return { admin: new Other(), ...load() }; }",
            opaque,
            WHOLE,
        ),
        (
            "function make(): Ctx {\n\
             const r: Ctx = { admin: new Other() };\n\
             if (x) r.admin = load().admin;\n\
             return r;\n\
             }",
            read,
            HIT,
        ),
        // The value is a promise or an iterator, not the result.
        (promise, read, NONE),
        (promise, opaque, NONE),
        (
            "async function make() { return { admin: new Admin() }; }",
            destructure,
            NONE,
        ),
        ("function* make() { return new Box(); }", read, NONE),
        // The inner `ctx` is not the result.
        (
            typed,
            "const ctx = make(); { const ctx = local(); const { hit } = ctx.admin; }",
            NONE,
        ),
    ] {
        assert_eq!(credit(factory, read), expected, "{factory} {read}");
    }
}

#[test]
fn catch_parameter_shadowing_namespace_import_does_not_emit_factory_fact() {
    let info = parse_source(
        "import * as z from './zod';\n\
         export function run() {\n\
           try {\n\
             throw new Error('boom');\n\
           } catch (z: any) {\n\
             z.string().email();\n\
           }\n\
         }\n",
    );
    let has_fact = info.semantic_facts.iter().any(|fact| {
        matches!(
            fact,
            fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access)
                if access.callee_name == "z.string" && access.member == "email"
        )
    });
    assert!(
        !has_fact,
        "catch (z) must shadow namespace import z and emit no FactoryFnMemberAccess"
    );
}

#[test]
fn plain_object_calls_do_not_exhaust_factory_candidate_cap() {
    use std::fmt::Write;
    let mut source = String::from(
        "import { store, string } from './zod';\nconst obj = { get: () => 1 };\nexport function run() {\n",
    );
    for i in 0..4100 {
        let _ = writeln!(
            source,
            "  const v{i} = obj.get();\n  const {{ a: a{i}, b: b{i}, c: c{i} }} = store.get();"
        );
    }
    source.push_str("  const s = string();\n  s.email();\n}\n");
    let info = parse_source(&source);
    let has_fact = info.semantic_facts.iter().any(|fact| {
        matches!(
            fact,
            fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access)
                if access.callee_name == "string" && access.member == "email"
        )
    });
    assert!(
        has_fact,
        "plain object method calls must not fill the factory candidate cap before string()"
    );
}

/// Whether `body` in an async function records the read of `save` on the
/// result of the imported `createStore`.
fn records_store_read(import: &str, body: &str) -> bool {
    let info = parse_source(&format!("{import}\nasync () => {{ {body} }};"));
    info.semantic_facts.iter().any(|fact| {
        matches!(
            fact,
            SemanticFact::FactoryFnMemberAccess(access)
                if access.callee_name == "createStore" && access.member == "save"
        )
    })
}

#[test]
fn a_factory_that_a_scope_loads_again_keeps_its_reads() {
    let named = "import { createStore } from './s';";
    for load in [
        "const { createStore } = await import('./s');",
        "const { createStore } = require('./s');",
        "const { createStore } = await vi.importActual('./s');",
        "const { createStore = null } = await load();",
        "const [{ createStore }] = await Promise.all([load()]);",
        "const createStore = (await import('./s')).createStore;",
        "const createStore = require('./s').createStore;",
        "const createStore = await import('./s').then((m) => m.createStore);",
        "let createStore; before(() => { createStore = load(); });",
    ] {
        let body = format!("{load} createStore().save();");
        assert!(records_store_read(named, &body), "{body}");
    }
    let nested =
        "const { createStore } = await import('./s'); const f = () => { createStore().save(); };";
    assert!(records_store_read(named, nested), "{nested}");
    for load in [
        "const { default: createStore } = await import('./s');",
        "const createStore = require('./s');",
    ] {
        let body = format!("{load} createStore().save();");
        assert!(
            records_store_read("import createStore from './s';", &body),
            "{body}"
        );
    }
}

#[test]
fn a_nested_binding_with_another_value_hides_the_factory_import() {
    for body in [
        "[].map((createStore) => { createStore().save(); });",
        "[].map(({ createStore }) => { createStore().save(); });",
        "const createStore = vi.fn(); createStore().save();",
        "function createStore() { return {}; } createStore().save();",
        "const { other: createStore } = await import('./s'); createStore().save();",
        "for (const createStore of []) { createStore().save(); }",
        "try {} catch (createStore) { createStore().save(); }",
        "const { createStore } = await import('./s'); [].map((createStore) => { createStore().save(); });",
    ] {
        assert!(
            !records_store_read("import { createStore } from './s';", body),
            "{body}"
        );
    }
}
