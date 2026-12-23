//! Members of a same-file React props type that no component reads
//! (`ModuleInfo::react_unread_declared_props`).
//!
//! Every source declares `dead`, and no component reads it. A case that
//! abstains differs from a reported case only in the gate that it names.

use fallow_types::extract::ReactDeclaredProp;

use crate::tests::parse_tsx;

/// `(gate, source, reported)`: the reported props as `Component.prop`.
const CASES: &[(&str, &str, &[&str])] = &[
    (
        "named type and destructure",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "named type and props parameter",
        "interface P { a: string; dead: string }
function C(props: P) { return <b>{props.a}</b>; }",
        &["C.dead"],
    ),
    (
        "inline type",
        "const C = (props: { a: string; dead: string }) => <b>{props.a}</b>;",
        &["C.dead"],
    ),
    (
        "nested destructure takes only its own key",
        "const C = ({ a: { b } }: { a: { b: string }; dead: string }) => <b>{b}</b>;",
        &["C.dead"],
    ),
    (
        "method signature",
        "const C = ({ a }: { a: string; dead(): void }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "overloaded method is reported once",
        "const C = ({ a }: { a: string; dead(): void; dead(x: string): void }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "a destructured prop without a read is not a declared-only prop",
        "const C = ({ dead }: { dead: string }) => <b />;",
        &[],
    ),
    // Component definition.
    (
        "second parameter",
        "const C = ({ a }: { a: string; dead: string }, ref: unknown) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "rest parameter",
        "const C = ({ a }: { a: string; dead: string }, ...more: unknown[]) => <b>{a}</b>;",
        &[],
    ),
    (
        "lowercase helper",
        "const c = ({ a }: { a: string; dead: string }) => <b>{a}</b>;",
        &[],
    ),
    (
        "inline forwardRef with a named function",
        "const C = forwardRef<HTMLElement, P>(function C({ a }, ref) { return <b>{a}</b>; });
type P = { a: string; dead: string };",
        &["C.dead"],
    ),
    (
        "forwardRef with an inline type argument",
        "const C = forwardRef<HTMLElement, { a: string; dead: string }>((props, ref) => <b>{props.a}</b>);",
        &["C.dead"],
    ),
    (
        "forwardRef and its parameter name the same type",
        "type P = { a: string; dead: string };
const C = forwardRef<HTMLElement, P>((props: P, ref) => <b>{props.a}</b>);",
        &["C.dead"],
    ),
    (
        "forwardRef type argument that differs from the annotation",
        "type P = { a: string; dead: string };
const A = ({ a }: P) => <b>{a}</b>;
const C = forwardRef<HTMLElement, P>(({ dead }: { a: string; dead: string }, ref) => <b>{dead}</b>);",
        &["C.a"],
    ),
    (
        "inline memo",
        "const C = memo(({ a }: { a: string; dead: string }) => <b>{a}</b>);",
        &["C.dead"],
    ),
    (
        "inline memo with a comparator",
        "const C = memo(({ a }: { a: string; dead: string }) => <b>{a}</b>, (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "memo of a name",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default memo(C);",
        &["C.dead"],
    ),
    (
        "memo of a name with a comparator",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default memo(C, (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "nested memo of a name",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default memo(memo(C));",
        &["C.dead"],
    ),
    (
        "nested memo of a name with an outer comparator",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default memo(memo(C), (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "nested memo of a name with an inner comparator",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default memo(memo(C, (p, n) => p.dead === n.dead));",
        &[],
    ),
    (
        "nested memo of a named function with a comparator",
        "const C = memo(memo(function C({ a }: { a: string; dead: string }) { return <b>{a}</b>; }), (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "inline forwardRef in a memo with a comparator",
        "const C = memo(forwardRef(function C({ a }: { a: string; dead: string }, ref) { return <b>{a}</b>; }), (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "memo of a name in a binding",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const M = memo(C);
M.displayName = 'M';
export const D = () => <M a=\"a\" dead=\"d\" />;",
        &["C.dead"],
    ),
    (
        "comparator on a binding that holds a memo",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const M = memo(C);
export default memo(M, (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "comparator on a second binding that holds a memo",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const M = memo(C);
const N = memo(M);
export default memo(N, (p, n) => p.dead === n.dead);",
        &[],
    ),
    (
        "higher-order component around a memo",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default connect(memo(C));",
        &[],
    ),
    (
        "higher-order component around a binding that holds a memo",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const M = memo(C);
export default connect(M);",
        &[],
    ),
    (
        "higher-order component around a named function",
        "const C = connect(function C({ a }: { a: string; dead: string }) { return <b>{a}</b>; });",
        &[],
    ),
    (
        "memo in a slot",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const D = () => <Route component={memo(C)} />;",
        &[],
    ),
    // Uses of the component.
    (
        "render, export and displayName",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
C.displayName = 'C';
const D = () => <C a=\"a\" dead=\"d\"></C>;
export { C };",
        &["C.dead"],
    ),
    (
        "default export of the name",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default C;",
        &["C.dead"],
    ),
    (
        "higher-order component",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export default connect(C);",
        &[],
    ),
    (
        "component in a slot",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const D = () => <Route component={C} />;",
        &[],
    ),
    (
        "component as a value",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
export const table = { C };",
        &[],
    ),
    (
        "another static property",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
C.defaultProps = { dead: 'd' };",
        &[],
    ),
    (
        "ComponentProps of the component",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
type Q = React.ComponentProps<typeof C>;",
        &[],
    ),
    (
        "a second binding of the component name",
        "const C = ({ a }: { a: string; dead: string }) => <b>{a}</b>;
const D = (C: React.ComponentType) => <C />;",
        &[],
    ),
    (
        "overload signature",
        "function C(props: { a: string }): JSX.Element;
function C(props: { a: string; dead: string }) { return <b>{props.a}</b>; }",
        &[],
    ),
    // The body.
    (
        "arguments in another function",
        "function C({ a }: { a: string; dead: string }) { return <b>{a}</b>; }
function other() { return arguments.length; }",
        &["C.dead"],
    ),
    (
        "arguments in the component",
        "function C({ a }: { a: string; dead: string }) { return <b title={arguments[0].dead}>{a}</b>; }",
        &[],
    ),
    (
        "rest element",
        "const C = ({ a, ...rest }: { a: string; dead: string }) => <b {...rest}>{a}</b>;",
        &[],
    ),
    (
        "computed key",
        "const C = ({ a, [key]: b }: { a: string; dead: string }) => <b title={b}>{a}</b>;",
        &[],
    ),
    (
        "alias of the props object",
        "const C = (props: { a: string; dead: string }) => { const all = props; return <b>{all.a}</b>; };",
        &[],
    ),
    (
        "computed read",
        "const C = (props: { a: string; dead: string }) => <b>{props[key]}</b>;",
        &[],
    ),
    (
        "read in a default of another parameter",
        "const C = (props: { a: string; dead: string }, b = props.a) => <b>{b}</b>;",
        &["C.dead"],
    ),
    // The props type.
    (
        "interface with a parent",
        "interface P extends Q { a: string; dead: string }
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    (
        "generic type",
        "type P<T> = { a: T; dead: string };
const C = ({ a }: P<string>) => <b>{a}</b>;",
        &[],
    ),
    (
        "intersection",
        "type P = { a: string; dead: string } & Q;
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    (
        "imported type",
        "import type { P } from './p';
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    (
        "index signature next to a named member",
        "const C = ({ a }: { a: string; dead: string; [key: string]: string }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "exported type",
        "export type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    (
        "exported interface",
        "export interface P { a: string; dead: string }
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    (
        "type in an export list",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
export type { P };",
        &[],
    ),
    (
        "type of a helper parameter",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
const read = (value: P) => value.dead;",
        &[],
    ),
    (
        "merged interface",
        "interface P { a: string; dead: string }
interface P { b: string }
const C = ({ a }: P) => <b>{a}</b>;",
        &[],
    ),
    // A type of several components.
    (
        "no component reads the member",
        "type P = { a: string; b: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
const D = (props: P) => <b>{props.b}</b>;",
        &["C.dead"],
    ),
    (
        "one component reads the member",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
const D = (props: P) => <b>{props.dead}</b>;",
        &[],
    ),
    (
        "one component spreads the props",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
const D = (props: P) => <b {...props} />;",
        &[],
    ),
    (
        "one component is a value",
        "type P = { a: string; dead: string };
const C = ({ a }: P) => <b>{a}</b>;
const D = ({ a }: P) => <b>{a}</b>;
register(D);",
        &[],
    ),
    // Members that need no reader.
    (
        "key and ref",
        "const C = ({ a }: { a: string; key: string; ref: string; dead: string }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "marker members",
        "const C = ({ a }: { a: string; m1?: never; m2?: undefined; m3: null; m4: void; m5?: false; m6?: (true); dead?: boolean }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "a required boolean literal is a prop",
        "const C = ({ a }: { a: string; dead: true }) => <b>{a}</b>;",
        &["C.dead"],
    ),
    (
        "underscore parameter without a reference",
        "const C = (_props: { dead: string }) => <b />;",
        &[],
    ),
    (
        "underscore parameter with a reference",
        "const C = (_props: { a: string; dead: string }) => <b>{_props.a}</b>;",
        &["C.dead"],
    ),
    (
        "plain parameter without a reference",
        "const C = (props: { dead: string }) => <b />;",
        &["C.dead"],
    ),
];

#[test]
fn unread_declared_props_follow_each_gate() {
    let mut failures = Vec::new();
    for (gate, source, expected) in CASES {
        let info = parse_tsx(source);
        let reported: Vec<String> = info
            .react_unread_declared_props()
            .iter()
            .map(|prop| format!("{}.{}", prop.component, prop.name))
            .collect();
        if reported != *expected {
            failures.push(format!(
                "{gate}: expected {expected:?}, reported {reported:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_declared_prop_records_its_anchor_and_local() {
    let source = "type P = { a: string; dead: string };
const C = (props: P) => <b>{props.a}</b>;
const D = ({ a }: { a: string; gone: string }) => <b>{a}</b>;
export const E = ({ a }: P) => <b>{a}</b>;";
    let offset = |text: &str| u32::try_from(source.find(text).expect("text")).expect("offset");
    assert_eq!(
        parse_tsx(source).react_unread_declared_props(),
        [
            ReactDeclaredProp {
                component: "C".to_string(),
                name: "dead".to_string(),
                span_start: offset("dead"),
                local: "props".to_string(),
                props_type: Some("P".to_string()),
                type_components: vec!["C".to_string(), "E".to_string()],
            },
            ReactDeclaredProp {
                component: "D".to_string(),
                name: "gone".to_string(),
                span_start: offset("gone"),
                local: "gone".to_string(),
                props_type: None,
                type_components: vec!["D".to_string()],
            },
        ]
    );
}

/// `component_contracts::collect` finds reads through symbol identities. A prop
/// that it finds read must not be reported here.
#[test]
fn unread_declared_props_agree_with_the_component_contracts() {
    let mut compared = 0;
    for (gate, source, _) in CASES {
        let info = parse_tsx(source);
        let contracts = info.component_contracts.as_deref();
        for prop in info.react_unread_declared_props() {
            for declaration in contracts
                .into_iter()
                .flat_map(|facts| &facts.declarations)
                .filter(|declaration| declaration.span_start == prop.span_start)
            {
                assert_eq!(declaration.name, prop.name, "{gate}");
                assert!(!declaration.is_used, "{gate}: the contract has a read");
                compared += 1;
            }
        }
    }
    assert!(compared > 15, "compared only {compared} props");
}
