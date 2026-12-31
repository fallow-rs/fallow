use super::*;

fn identifiers(code: &str) -> Vec<(String, IdentifierRole)> {
    tokenize(code)
        .into_iter()
        .filter_map(|token| match token.kind {
            TokenKind::Identifier(name, role) => Some((name, role)),
            _ => None,
        })
        .collect()
}

#[test]
fn classifies_local_free_and_member_identifiers() {
    let code = r"
import { useState, useMemo } from 'react';
export function Counter(initial: number): number {
  const [count, setCount] = useState(initial);
  const doubled = useMemo(() => Math.max(count * 2, 0), [count]);
  return doubled.valueOf();
}
";
    let idents = identifiers(code);
    assert!(idents.contains(&("useState".to_string(), IdentifierRole::Free)));
    assert!(idents.contains(&("useMemo".to_string(), IdentifierRole::Free)));
    assert!(idents.contains(&("Math".to_string(), IdentifierRole::Free)));
    assert!(idents.contains(&("max".to_string(), IdentifierRole::Member)));
    assert!(idents.contains(&("valueOf".to_string(), IdentifierRole::Member)));
    assert!(idents.contains(&("Counter".to_string(), IdentifierRole::Local)));
    assert!(idents.contains(&("initial".to_string(), IdentifierRole::Local)));
    assert!(idents.contains(&("count".to_string(), IdentifierRole::Local)));
    assert!(idents.contains(&("setCount".to_string(), IdentifierRole::Local)));
    assert!(idents.contains(&("doubled".to_string(), IdentifierRole::Local)));
    assert!(
        !idents.contains(&("useState".to_string(), IdentifierRole::Local)),
        "import binding must never be classified as Local"
    );
}

#[test]
fn local_shadowing_of_import_is_scoped_to_inner_function() {
    let code = r"
import { map } from 'lodash';
export function shadowed(map: Map<string, number>) {
  return map.size;
}
export function unshadowed(items: number[]) {
  return map(items, (x) => x + 1);
}
";
    let tokens = tokenize(code);
    let map_roles: Vec<IdentifierRole> = tokens
        .iter()
        .filter_map(|t| match &t.kind {
            TokenKind::Identifier(name, role) if name == "map" => Some(*role),
            _ => None,
        })
        .collect();
    // 1) import { map } -> Member (imported) + Free (local binding)
    // 2) shadowed(map) -> Local (param, emitted twice due to param replay) + Local (map.size)
    // 3) unshadowed -> Free (map(items, ...))
    assert!(
        map_roles.contains(&IdentifierRole::Local),
        "shadowed parameter must be Local: {map_roles:?}"
    );
    assert_eq!(
        map_roles.last().copied(),
        Some(IdentifierRole::Free),
        "reference outside shadowing scope must return to Free: {map_roles:?}"
    );
}

#[test]
fn hoisted_local_function_and_ambient_declare_are_classified_accurately() {
    let code = r"
declare const __DEV__: boolean;
export function entry(value: number) {
  if (__DEV__) {
    return helper(value);
  }
  return value;
}
function helper(n: number) {
  return n + 1;
}
";
    let idents = identifiers(code);
    assert!(idents.contains(&("__DEV__".to_string(), IdentifierRole::Free)));
    assert!(
        !idents.contains(&("__DEV__".to_string(), IdentifierRole::Local)),
        "ambient declare binding must stay Free"
    );
    let helper_roles: Vec<IdentifierRole> = idents
        .iter()
        .filter_map(|(name, role)| (name == "helper").then_some(*role))
        .collect();
    assert_eq!(
        helper_roles,
        // The visitor emits the name of a function declaration twice.
        vec![
            IdentifierRole::ModuleLevel,
            IdentifierRole::Local,
            IdentifierRole::Local
        ],
        "the call must be ModuleLevel, the declaration must be Local"
    );
}

#[test]
fn destructuring_distinguishes_property_key_from_local_binding() {
    let code = "export function pick(user: { id: string }) { const { id: userId } = user; return userId; }";
    let idents = identifiers(code);
    assert!(idents.contains(&("id".to_string(), IdentifierRole::Member)));
    assert!(idents.contains(&("userId".to_string(), IdentifierRole::Local)));
    assert!(
        !idents.contains(&("id".to_string(), IdentifierRole::Local)),
        "renamed destructuring property key must stay Member"
    );
}

#[test]
fn static_require_bindings_remain_free() {
    let code = r"
const fs = require('node:fs');
export function read(path: string) {
  return fs.readFileSync(path, 'utf8');
}
";
    let idents = identifiers(code);
    assert!(idents.contains(&("fs".to_string(), IdentifierRole::Free)));
    assert!(
        !idents.contains(&("fs".to_string(), IdentifierRole::Local)),
        "static require binding must not be classified as Local"
    );
    assert!(idents.contains(&("readFileSync".to_string(), IdentifierRole::Member)));
    assert!(idents.contains(&("path".to_string(), IdentifierRole::Local)));
}

#[test]
fn function_bodies_type_stripping_keeps_interfaces_and_call_type_args() {
    let code = r"
interface Box<T> {
  value: T;
}
export function build<T>(input: Box<T>): string {
  const out: string = check<Box<string>>(input);
  return out;
}
";
    let tokens = tokenize_file_with_options(
        &PathBuf::from("test.ts"),
        code,
        TypeStripping::FunctionBodies,
        false,
    )
    .tokens
    .to_tokens();
    assert!(
        tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Keyword(KeywordType::Interface))),
        "FunctionBodies stripping must keep top-level interfaces"
    );
    let check_pos = tokens
        .iter()
        .position(|t| matches!(&t.kind, TokenKind::Identifier(name, _) if name == "check"))
        .expect("check call present");
    let after_check = &tokens[check_pos..];
    assert!(
        after_check
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Keyword(KeywordType::TsString))),
        "FunctionBodies stripping must keep call type arguments"
    );
    let body_pos = tokens
        .iter()
        .position(|t| matches!(t.kind, TokenKind::Keyword(KeywordType::Const)))
        .expect("const out present");
    let before_assign = &tokens[body_pos..check_pos];
    assert!(
        !before_assign
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Punctuation(PunctuationType::Colon))),
        "FunctionBodies stripping must strip variable type annotations inside function bodies"
    );
}

#[test]
fn var_hoisting_static_block_and_switch_discriminant_scopes() {
    let code = r"
function hoisted(ok: boolean) {
  if (ok) {
    var leaked = 1;
  }
  return leaked;
}
class Box {
  static {
    const inner = 42;
    console.log(inner);
  }
}
switch (Math) {
  case 0:
    let Math = 1;
    console.log(Math);
}
";
    let roles = identifiers(code);
    let leaked_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "leaked").then_some(*r))
        .collect();
    assert_eq!(
        leaked_roles,
        vec![IdentifierRole::Local, IdentifierRole::Local],
        "hoisted var inside if must remain Local at function scope"
    );

    let inner_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "inner").then_some(*r))
        .collect();
    assert_eq!(
        inner_roles,
        vec![IdentifierRole::Local, IdentifierRole::Local],
        "class static block bindings must be Local"
    );

    let math_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "Math").then_some(*r))
        .collect();
    assert_eq!(
        math_roles,
        vec![
            IdentifierRole::Free,
            IdentifierRole::Local,
            IdentifierRole::Local
        ],
        "switch discriminant must resolve outside the case block scope"
    );
}

#[test]
fn non_local_bindings_shadow_outer_locals_and_shadowed_require_stays_local() {
    let code = r"
const api = 0;
function useCjs() {
  const api = require('mod');
  return api;
}
function useShadowedRequire(require: (id: string) => number) {
  const localVal = require('mod');
  return localVal;
}
declare namespace Ambient {
  const nsVal: number;
  type Ref = typeof nsVal;
}
";
    let roles = identifiers(code);
    let api_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "api").then_some(*r))
        .collect();
    assert_eq!(
        api_roles,
        vec![
            IdentifierRole::Local,
            IdentifierRole::Free,
            IdentifierRole::Free
        ],
        "inner static require binding must shadow outer Local as Free"
    );

    let local_val_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "localVal").then_some(*r))
        .collect();
    assert_eq!(
        local_val_roles,
        vec![IdentifierRole::Local, IdentifierRole::Local],
        "calling a locally shadowed `require` parameter must produce a Local binding"
    );

    let ns_val_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "nsVal").then_some(*r))
        .collect();
    assert_eq!(
        ns_val_roles,
        vec![IdentifierRole::Free, IdentifierRole::Free],
        "members inside declare namespace must be Free at binding and reference"
    );
}

#[test]
fn type_bindings_do_not_shadow_runtime_value_globals() {
    let code = r"
function compute<Math>(input: Math): number {
  return Math.random();
}
";
    let roles = identifiers(code);
    let math_roles: Vec<_> = roles
        .iter()
        .filter_map(|(n, r)| (n == "Math").then_some(*r))
        .collect();
    assert_eq!(
        math_roles,
        vec![
            IdentifierRole::Local,
            IdentifierRole::Local,
            IdentifierRole::Free
        ],
        "type parameter <Math> must be Local in type position and Free in value position"
    );
}

#[test]
fn function_bodies_stripping_preserves_nested_annotations_inside_call_type_args() {
    let a = r"
function run() {
  return read<{ value: string }>();
}
";
    let b = r"
function run() {
  return read<{ value: number }>();
}
";
    let ta = tokenize_file_with_options(
        &PathBuf::from("a.ts"),
        a,
        TypeStripping::FunctionBodies,
        false,
    )
    .tokens
    .to_tokens();
    let tb = tokenize_file_with_options(
        &PathBuf::from("b.ts"),
        b,
        TypeStripping::FunctionBodies,
        false,
    )
    .tokens
    .to_tokens();
    assert!(
        ta.iter()
            .any(|t| matches!(t.kind, TokenKind::Keyword(KeywordType::TsString))),
        "nested property type annotation inside call type argument must be kept"
    );
    assert!(
        tb.iter()
            .any(|t| matches!(t.kind, TokenKind::Keyword(KeywordType::TsNumber))),
        "nested property type annotation inside call type argument must be kept"
    );
    let kinds_a: Vec<_> = ta.iter().map(|t| &t.kind).collect();
    let kinds_b: Vec<_> = tb.iter().map(|t| &t.kind).collect();
    assert_ne!(kinds_a, kinds_b);
}
