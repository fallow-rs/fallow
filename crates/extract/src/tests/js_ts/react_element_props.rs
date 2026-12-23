//! Reads of the props of a React element that another component created
//! (`ReactFacts::react_element_prop_reads`).

use crate::tests::parse_tsx;

/// `(shape, source, names, can read any prop)`.
const CASES: &[(&str, &str, &[&str], bool)] = &[
    ("member", "f(child.props.value);", &["value"], false),
    (
        "optional member",
        "f(child?.props?.value);",
        &["value"],
        false,
    ),
    ("cast", "f((child as any).props!.value);", &["value"], false),
    (
        "static index",
        "f(child.props['aria-label']);",
        &["aria-label"],
        false,
    ),
    (
        "indexed props",
        "f(child['props'].value);",
        &["value"],
        false,
    ),
    (
        "indexed props as a value",
        "f(child?.['props']);",
        &[],
        true,
    ),
    (
        "comparator of an imported component",
        "import { Card } from './card'; const M = memo(forwardRef(Card), (a, b) => a.x === b.x);",
        &[],
        true,
    ),
    (
        "comparator of an imported namespace",
        "import * as UI from './ui'; const M = React.memo(UI.Card, areEqual);",
        &[],
        true,
    ),
    (
        "comparator of a local component",
        "import { areEqual } from './eq'; const M = memo(Card, areEqual);",
        &[],
        false,
    ),
    (
        "memo of an imported component",
        "import { Card } from './card'; const M = memo(Card);",
        &[],
        false,
    ),
    (
        "argument of a render prop",
        "const A = () => <B icon={({ props }) => <i {...props} />}>{({ props }) => <b {...props} />}</B>;",
        &[],
        false,
    ),
    (
        "element in a callback",
        "const A = () => <B>{items.map(({ props }) => <b {...props} />)}</B>;",
        &[],
        true,
    ),
    ("computed index", "f(child.props[key]);", &[], true),
    ("spread", "f({ ...child.props });", &[], true),
    ("argument", "f(child.props);", &[], true),
    (
        "destructure",
        "const { value, on: off } = child.props;",
        &["on", "value"],
        false,
    ),
    (
        "rest",
        "const { value, ...rest } = child.props;",
        &["value"],
        true,
    ),
    (
        "nested destructure",
        "const { props: { value } } = child;",
        &["value"],
        false,
    ),
    (
        "parameter",
        "f(({ props: { value } }) => value);",
        &["value"],
        false,
    ),
    (
        "alias",
        "const p = child.props; f(p.value);",
        &["value"],
        false,
    ),
    (
        "alias as a value",
        "const p = child.props; f(p);",
        &[],
        true,
    ),
    (
        "shorthand alias",
        "const { props } = child; const { value } = props;",
        &["value"],
        false,
    ),
    (
        "alias in a default",
        "f(({ props = {} }) => props.value);",
        &["value"],
        false,
    ),
    (
        "loop",
        "for (const { props } of items) f(props.value);",
        &["value"],
        false,
    ),
    (
        "alias of another function",
        "f(({ props }) => props.value); g((props) => h(props));",
        &["value"],
        false,
    ),
    (
        "own props of a class",
        "class C { m() { const { props } = this; f(props, this.props); } }",
        &[],
        false,
    ),
    (
        "component parameter",
        "const C = (props) => f(props, props.value);",
        &[],
        false,
    ),
    (
        "method of a test library",
        "f(wrapper.props().value);",
        &[],
        false,
    ),
    (
        "clone",
        "cloneElement(child, { ...child.props, on: child.props.on });",
        &["on"],
        false,
    ),
    (
        "clone with the props object",
        "React.cloneElement(child, child.props);",
        &[],
        false,
    ),
    (
        "clone with other props",
        "cloneElement(child, { ...other.props });",
        &[],
        true,
    ),
];

#[test]
fn element_prop_reads_follow_each_shape() {
    let failures: Vec<String> = CASES
        .iter()
        .filter_map(|&(shape, source, names, opaque)| {
            let info = parse_tsx(source);
            let found = (
                info.react_element_prop_reads(),
                info.has_opaque_element_props_use(),
            );
            (found.0 != names || found.1 != opaque)
                .then(|| format!("{shape}: expected {names:?} and {opaque}, found {found:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
