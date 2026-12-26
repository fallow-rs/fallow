//! `unused-component-prop` (React arm): a React component prop destructured in
//! the signature but read NOWHERE in the component body. Reuses the SAME finding
//! kind and rule key as the Vue arm. Asserts the genuine true positive fires and
//! every abstain case (exported public contract, forwardRef imported interface,
//! rest-spread, nested destructure) produces NO finding (zero-FP doctrine).

use super::common::{create_config, fixture_path};

#[test]
fn flags_unused_react_prop_and_abstains_on_every_ladder_case() {
    let root = fixture_path("unused-react-prop");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let flagged: Vec<(&str, &str)> = results
        .unused_component_props
        .iter()
        .map(|p| (p.prop.component_name.as_str(), p.prop.prop_name.as_str()))
        .collect();

    // (a) The genuine true positive: a non-exported component's inline prop read
    // nowhere in its body is flagged, attributed to the right component.
    assert!(
        flagged.contains(&("LocalInner", "deadProp")),
        "a genuinely-unused React prop should be flagged: {flagged:?}"
    );

    // (a) A prop READ in the component body is credited (not flagged).
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "kept"),
        "a prop read in the body must not be flagged: {flagged:?}"
    );

    // (b) Public-API abstain: a prop on an EXPORTED component's contract never
    // flags even when read nowhere in that component.
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "label"),
        "an exported component's contract prop must abstain: {flagged:?}"
    );

    // (b) forwardRef + imported-interface abstain: the bare `props` signature
    // (props from an unresolvable imported interface) abstains the component.
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "unread"),
        "a forwardRef imported-interface component must abstain: {flagged:?}"
    );

    // (b) rest-spread abstain: `{ a, ...rest }` makes the prop set incomplete.
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "deadInSpread"),
        "a rest-spread destructure must abstain the component: {flagged:?}"
    );

    // (b) nested-destructure abstain: `{ user: { name } }` cannot be flattened.
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "dead"),
        "a nested destructure must abstain the component: {flagged:?}"
    );

    // (a) JSX-read usage credit: a prop read only inside `{...}` JSX is credited.
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "shownInner"),
        "a prop read in a JSX expression must not be flagged: {flagged:?}"
    );

    // Feature A: a NON-exported component typed by a SAME-FILE `interface` object
    // literal harvests its member names. `typedDead` (read nowhere via
    // `props.typedDead`) is the new true positive the typed-interface harvest
    // unlocks, attributed to the right component.
    assert!(
        flagged.contains(&("TypedInner", "typedDead")),
        "a typed-interface prop read nowhere should be flagged: {flagged:?}"
    );

    // Feature A: `props.size` member access credits `size` (not flagged).
    assert!(
        !flagged.iter().any(|(_, prop)| *prop == "size"),
        "a typed prop read via props.size must not be flagged: {flagged:?}"
    );

    // Feature A v2: a NON-exported `forwardRef<Ref, Props>` whose props type is
    // the SECOND generic argument resolving to a SAME-FILE `interface` harvests
    // its member names. `genericDead` (read nowhere via `props.genericDead`) is
    // the new true positive the generic-forwardRef harvest unlocks; `props.size`
    // is credited as used so only the dead member flags.
    assert!(
        flagged.contains(&("GenericInner", "genericDead")),
        "a generic-forwardRef same-file-typed prop read nowhere should be flagged: {flagged:?}"
    );

    // The ONLY findings are the three true positives (zero false positives).
    assert_eq!(
        flagged.len(),
        3,
        "exactly three React prop findings expected (zero FP): {flagged:?}"
    );
}

/// Suppress-token round-trip: `// fallow-ignore-next-line unused-component-prop`
/// above a React prop drops the finding AND is not reported stale (the
/// framework detector consumes the suppression before stale detection runs).
#[test]
fn inline_suppression_drops_react_prop_and_is_not_stale() {
    let root = fixture_path("unused-react-prop-suppress");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    assert!(
        results.unused_component_props.is_empty(),
        "the inline suppression must drop the React prop finding: {:?}",
        results
            .unused_component_props
            .iter()
            .map(|p| (p.prop.component_name.as_str(), p.prop.prop_name.as_str()))
            .collect::<Vec<_>>()
    );

    let stale: Vec<&str> = results
        .stale_suppressions
        .iter()
        .filter_map(|s| match &s.origin {
            fallow_types::results::SuppressionOrigin::Comment { finding_kind, .. } => {
                finding_kind.as_deref()
            }
            fallow_types::results::SuppressionOrigin::JsdocTag { .. } => None,
        })
        .collect();
    assert!(
        !stale.contains(&"unused-component-prop"),
        "a consumed unused-component-prop suppression must not be reported stale: {stale:?}"
    );
}

/// The dep gate: a project without a React/Preact dependency emits no React prop
/// findings even if a `.tsx` file destructures an unused prop.
#[test]
fn react_arm_is_dep_gated() {
    // The Vue fixture declares only `vue` (no react/react-dom/next/preact), so the
    // React producer returns empty there. Re-run the Vue fixture and assert no
    // React-shaped (multi-component) finding leaks in: all findings are Vue SFC
    // component-name = file-stem shaped.
    let root = fixture_path("unused-component-prop");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");
    // Every finding's path is a `.vue` file (the React arm only emits `.jsx`/`.tsx`).
    for finding in &results.unused_component_props {
        let ext = finding
            .prop
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        assert_eq!(
            ext, "vue",
            "the React arm must not fire on a vue-only project: {:?}",
            finding.prop.path
        );
    }
}

#[test]
fn react_element_props_read_and_clone_element_abstain_component() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"app","private":true,"type":"module","main":"index.tsx","dependencies":{"react":"19"}}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("Card.tsx"),
        "type Props = { label: string; tone?: string };\nexport const Card = ({ label }: Props) => <span>{label}</span>;\n",
    )
    .expect("write Card.tsx");
    std::fs::write(
        root.join("index.tsx"),
        "import { cloneElement } from 'react';\nimport { Card } from './Card';\nconst el = <Card label='x' tone='red' />;\nconsole.log(cloneElement(el, { label: el.props.tone }));\n",
    )
    .expect("write index.tsx");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unused_component_props.is_empty(),
        "props inspected via el.props / cloneElement must not be flagged: {:?}",
        results.unused_component_props
    );
}
