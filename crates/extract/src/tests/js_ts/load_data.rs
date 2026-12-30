//! Tests for the SvelteKit `load()` producer harvest (`load_return_keys` /
//! `has_unharvestable_load`) and the FP-1 whole-`data` use signal
//! (`has_load_data_whole_use`).

use crate::tests::{parse_at_path, parse_ts};
use crate::visitor::ROUTE_LOADER_DATA_OBJECT;

fn key_names(info: &crate::ModuleInfo) -> Vec<String> {
    info.load_return_keys()
        .iter()
        .map(|k| k.name.clone())
        .collect()
}

fn has_route_data_access(info: &crate::ModuleInfo, member: &str) -> bool {
    info.member_accesses
        .iter()
        .any(|access| access.object == ROUTE_LOADER_DATA_OBJECT && access.member == member)
}

fn has_route_data_whole_use(info: &crate::ModuleInfo) -> bool {
    info.whole_object_uses
        .iter()
        .any(|name| name == ROUTE_LOADER_DATA_OBJECT)
}

#[test]
fn harvests_object_literal_keys_from_arrow_load() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const load = async () => { return { used: 1, dead: 2 }; };",
    );
    assert_eq!(key_names(&info), vec!["used", "dead"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn harvests_keys_from_async_function_load() {
    let info = parse_at_path(
        "src/routes/+page.server.ts",
        "export async function load() { return { a: 1, b: 2 }; }",
    );
    assert_eq!(key_names(&info), vec!["a", "b"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn harvests_through_satisfies_pageload() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const load = (async () => ({ x: 1 })) satisfies PageLoad;",
    );
    assert_eq!(key_names(&info), vec!["x"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn abstains_on_spread_return() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const load = async () => { return { ...base, extra: 1 }; };",
    );
    assert!(info.load_return_keys().is_empty());
    assert!(info.has_unharvestable_load());
}

#[test]
fn abstains_on_non_object_return() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const load = async () => { return makeData(); };",
    );
    assert!(info.load_return_keys().is_empty());
    assert!(info.has_unharvestable_load());
}

#[test]
fn abstains_on_multi_return_body() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export async function load(x) { if (x) { return { a: 1 }; } return { b: 2 }; }",
    );
    assert!(info.has_unharvestable_load());
}

#[test]
fn abstains_on_computed_key() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const load = async () => { return { [k]: 1 }; };",
    );
    assert!(info.has_unharvestable_load());
}

#[test]
fn abstains_on_reexported_load() {
    let info = parse_at_path("src/routes/+page.ts", "export { load } from './shared';");
    assert!(info.load_return_keys().is_empty());
    assert!(info.has_unharvestable_load());
}

#[test]
fn non_page_file_harvests_nothing() {
    // A plain module exporting a `load` is not a SvelteKit page producer; the
    // basename gate in parse.rs clears the harvest.
    let info = parse_at_path(
        "src/lib/helpers.ts",
        "export const load = async () => { return { a: 1 }; };",
    );
    assert!(info.load_return_keys().is_empty());
    assert!(!info.has_unharvestable_load());
}

#[test]
fn sveltekit_page_ignores_route_loader_exports() {
    let info = parse_at_path(
        "src/routes/+page.ts",
        "export const loader = async () => ({ routeOnly: 1 }); export const load = async () => ({ pageOnly: 1 });",
    );
    assert_eq!(key_names(&info), vec!["pageOnly"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn harvests_object_literal_keys_from_react_router_loader() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "export async function loader() { return { used: 1, dead: 2 }; }",
    );
    assert_eq!(key_names(&info), vec!["used", "dead"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn conventional_route_ignores_sveltekit_load_exports() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "export const load = async () => ({ pageOnly: 1 }); export const loader = async () => ({ routeOnly: 1 });",
    );
    assert_eq!(key_names(&info), vec!["routeOnly"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn harvests_object_literal_keys_from_client_loader() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "export const clientLoader = async () => ({ local: 1, stale: 2 });",
    );
    assert_eq!(key_names(&info), vec!["local", "stale"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn harvests_remix_json_return_keys() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "export const loader = async () => json({ used: 1, dead: 2 });",
    );
    assert_eq!(key_names(&info), vec!["used", "dead"]);
    assert!(!info.has_unharvestable_load());
}

#[test]
fn route_loader_data_destructure_records_key_reads() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData } from 'react-router'; const { used } = useLoaderData() as Data;",
    );
    assert!(has_route_data_access(&info, "used"));
}

#[test]
fn route_loader_data_alias_member_records_key_reads() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData as useData } from '@remix-run/react'; const data = useData(); console.log(data.used);",
    );
    assert!(has_route_data_access(&info, "used"));
}

#[test]
fn route_loader_data_namespace_import_records_key_reads() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import * as Router from 'react-router-dom'; const { used } = Router.useLoaderData();",
    );
    assert!(has_route_data_access(&info, "used"));
}

#[test]
fn route_loader_data_rest_destructure_marks_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData } from 'react-router'; const { used, ...rest } = useLoaderData();",
    );
    assert!(
        info.whole_object_uses
            .iter()
            .any(|name| name == ROUTE_LOADER_DATA_OBJECT)
    );
}

#[test]
fn route_loader_data_spread_marks_synthetic_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData as useData } from '@remix-run/react'; const data = useData(); const copy = { ...data };",
    );
    assert!(
        info.whole_object_uses
            .iter()
            .any(|name| name == ROUTE_LOADER_DATA_OBJECT),
        "spreading a tracked route-loader binding must preserve its route-loader identity"
    );
}

#[test]
fn conventional_loader_data_for_in_marks_synthetic_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "function Home({ loaderData }) { for (const key in loaderData) console.log(key); }",
    );
    assert!(
        info.whole_object_uses
            .iter()
            .any(|name| name == ROUTE_LOADER_DATA_OBJECT),
        "iterating conventional loaderData must preserve its route-loader identity"
    );
}

#[test]
fn route_loader_data_object_keys_and_values_mark_synthetic_whole_use() {
    for method in ["keys", "values"] {
        let source = format!(
            "import {{ useLoaderData }} from 'react-router'; const data = useLoaderData(); Object.{method}(data);"
        );
        let info = parse_at_path("app/routes/home.tsx", &source);
        assert!(
            has_route_data_whole_use(&info),
            "Object.{method} on route-loader data must preserve its route-loader identity"
        );
    }
}

#[test]
fn route_loader_data_dynamic_computed_access_marks_synthetic_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData } from 'react-router'; const data = useLoaderData(); console.log(data[key]);",
    );
    assert!(
        has_route_data_whole_use(&info),
        "a dynamic route-loader key can consume any returned key"
    );
}

#[test]
fn route_loader_data_alias_assignment_marks_synthetic_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData } from 'react-router'; const data = useLoaderData(); const alias = data; consume(alias);",
    );
    assert!(
        has_route_data_whole_use(&info),
        "assigning route-loader data to an alias is an opaque whole-object use"
    );
}

#[test]
fn route_loader_data_call_argument_marks_synthetic_whole_use() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "import { useLoaderData } from 'react-router'; const data = useLoaderData(); consume(data);",
    );
    assert!(
        has_route_data_whole_use(&info),
        "passing route-loader data to an unknown call can consume any returned key"
    );
}

#[test]
fn ordinary_whole_object_uses_do_not_mark_route_loader_abstention() {
    let info = parse_at_path(
        "app/routes/home.tsx",
        "const ordinary = { used: 1 }; Object.values(ordinary); const copy = { ...ordinary }; for (const key in ordinary) console.log(ordinary[key], copy);",
    );
    assert!(
        !has_route_data_whole_use(&info),
        "ordinary whole-object uses must not gain route-loader identity"
    );
}

// FP-1: the four whole-`data` use forms must set `has_load_data_whole_use`.

#[test]
fn whole_data_use_script_const_assignment() {
    let info = parse_ts("const d = data;");
    assert!(
        info.has_load_data_whole_use(),
        "const X = data is a whole use"
    );
}

#[test]
fn whole_data_use_function_call_arg() {
    let info = parse_ts("someFn(data);");
    assert!(info.has_load_data_whole_use(), "fn(data) is a whole use");
}

#[test]
fn whole_data_use_spread_call_arg() {
    let info = parse_ts("someFn(...data);");
    assert!(info.has_load_data_whole_use(), "fn(...data) is a whole use");
}

#[test]
fn whole_data_use_destructure_assignment() {
    // `({ guests } = data)` inside an effect/reactive block is an ASSIGNMENT,
    // not a declaration, so Primitive A does not credit the keys; the whole-use
    // signal must fire so the detector abstains. (syntaxfm guests FP.)
    let info = parse_ts("let guests; ({ guests } = data);");
    assert!(
        info.has_load_data_whole_use(),
        "({{ x }} = data) destructure-assignment is a whole-data use"
    );
}

#[test]
fn member_access_on_data_is_not_a_whole_use() {
    // `data.x` is a credited member access, NOT a whole-object use.
    let info = parse_ts("const x = data.title;");
    assert!(
        !info.has_load_data_whole_use(),
        "data.x member access must not set the whole-use flag"
    );
}

#[test]
fn non_data_binding_does_not_trip_whole_use() {
    let info = parse_ts("const d = other; fn(other);");
    assert!(
        !info.has_load_data_whole_use(),
        "only the `data` binding is name-gated for the whole-use signal"
    );
}

/// Parse a route module at `app/routes/home.tsx` that has a loader and `body`.
fn parse_route(body: &str) -> crate::ModuleInfo {
    parse_at_path(
        "app/routes/home.tsx",
        &format!(
            "import React, {{ useImperativeHandle, useMemo, useReducer }} from 'react';\n\
             import {{ useLoaderData }} from 'react-router';\n\
             export async function loader() {{ return {{ used: 1 }}; }}\n{body}"
        ),
    )
}

#[test]
fn route_component_reads_of_loader_data_record_the_key() {
    for body in [
        "export default function R({ loaderData: { used } }) { return <p>{used}</p>; }",
        "export default function R({ loaderData: d }) { return <p>{d.used}</p>; }",
        "export default function R(props) { return <p>{props.loaderData.used}</p>; }",
        "export default function R(props) { const { used } = props.loaderData; return used; }",
        "export default function R({ params, ...rest }) { return rest.loaderData.used; }",
        "function R({ loaderData: { used } }) { return used; }\nexport default memo(R);",
        "const R = ({ loaderData: { used } }) => used;\nexport { R as default };",
        "export function ErrorBoundary({ loaderData: { used } }) { return used; }",
        "export default function R({ loaderData: d }) { return <d.used />; }",
        // The rest does not hold the `loaderData` that the pattern names.
        "export default function R({ loaderData, ...rest }) { return <V {...rest}>{loaderData.used}</V>; }",
        "export default function R(props) { const { loaderData: { used }, ...rest } = props; fmt(rest); return used; }",
        // Each form below reads the data only by member access, so it hands
        // nothing on.
        "export default function R({ loaderData: d }) { fmt({ value: d.used }); }",
        "export default function R({ loaderData: d }) { const v = useMemo(() => ({ value: d.used }), [d]); return <V v={v} />; }",
        "function useHome() { return useLoaderData().used; }",
        "export default function R({ loaderData: d }) { return d.used ?? null; }",
        "export default function R({ loaderData: d }) { const v = ok ? d.used : null; return v; }",
        "export default function R({ loaderData: d }) { return d && d.used; }",
        "export default function R({ loaderData: d }) { return d ? d.used : null; }",
        "export default function R({ loaderData: d }) { return <button onClick={() => { if (!d) return; fmt(d.used); }} />; }",
        "function R({ loaderData: { used } }) { return used; }\nexport default memo(R, (a, b) => fmt(a) === fmt(b));",
        // A test in markup hands nothing on.
        "export default function R({ loaderData: d }) { return <>{d && <V v={d.used} />}</>; }",
        "export default function R({ loaderData: d }) { return <>{d ? <V v={d.used} /> : null}</>; }",
        "export default function R({ loaderData: d }) { return <V off={!d}>{d !== null && d.used}</V>; }",
        "export default function R({ loaderData: d }) { return <>{'used' in d && <V v={d.used} />}</>; }",
        "export default function R(props) { return <p>{props['params'].id}{props.loaderData.used}</p>; }",
        // The value of each logical expression below is only tested.
        "export default function R({ loaderData: d }) { if (ok && d) { return d.used; } }",
        "export default function R({ loaderData: d }) { if (d || ok) { return d.used; } }",
        "export default function R({ loaderData: d }) { while (ok && d) { return d.used; } }",
        "export default function R({ loaderData: d }) { do {} while (ok && d); return d.used; }",
        "export default function R({ loaderData: d }) { for (; ok && d; ) { return d.used; } }",
        "export default function R({ loaderData: d }) { return (d ?? ok) ? d.used : null; }",
        "export default function R({ loaderData: d }) { const off = !(d || ok); return off || d.used; }",
        "export default function R({ loaderData: d }) { return (d || ok) && d.used; }",
        "export default function R({ loaderData: d }) { if (other || (ok && d)) { return d.used; } }",
        "export default function R({ loaderData: d }) { if ((d ?? null) !== null) { return d.used; } }",
        // The code drops the value of a statement.
        "export default function R({ loaderData: d }) { d || init(); return d.used; }",
        "export default function R({ loaderData: d }) { type D = typeof d; return typeof d === 'object' && d.used; }",
        "export default function R({ loaderData: d }) { switch (d) { case null: return null; } return d.used; }",
        // A dependency list hands nothing on.
        "export default function R({ loaderData: d }) { React.useEffect(() => fmt(d.used), [ok, d]); }",
        "export default function R({ loaderData: d }) { useImperativeHandle(ref, () => d.used, [d]); }",
        "export default function R({ loaderData: d }) { useMemo(() => d.used, [d] as const); }",
        "import { useEffect as useFx } from 'react';\nexport default function R({ loaderData: d }) { useFx(() => fmt(d.used), [d]); }",
        // A key with known names reads only these keys.
        "export default function R({ loaderData: d }) { return d[ok ? 'used' : ('other' as const)]; }",
        "export default function R({ loaderData: d }) { const f = (k: 'used' | 'other') => d[k]; return f(x); }",
        "export default function R({ loaderData: d }) { const k: 'used' = pick(); return d[k]; }",
        "export default function R(props) { return props[ok ? 'loaderData' : 'params'].used; }",
        "export default function R({ loaderData: d }) { return 'used' in d ? <V /> : null; }",
        "const KEY = 'used';\nexport default function R({ loaderData: d }) { return KEY in d ? d.used : null; }",
        "import { default as React2 } from 'react';\nexport default function R({ loaderData: d }) { React2.useEffect(() => fmt(d.used), [d]); }",
        // Optional chains, brackets and tags read the props like a member access.
        "export default function R(props) { const d = props?.loaderData; return d.used; }",
        "export default function R(props) { return props?.loaderData?.used; }",
        "export default function R(props) { return props['loaderData'].used; }",
        "export default function R(props) { return <props.loaderData.used />; }",
        "const R = ({ loaderData: { used } }) => used;\nconst Auth = withAuth(memo(R));\nexport default withLayout(withTheme(Auth));",
    ] {
        let info = parse_route(body);
        assert!(has_route_data_access(&info, "used"), "{body}");
        assert!(!has_route_data_whole_use(&info), "{body}");
    }
}

#[test]
fn route_loader_data_that_is_handed_on_marks_a_whole_use() {
    for body in [
        "export default function R({ loaderData }) { return <View {...loaderData} />; }",
        "export default function R({ loaderData }) { return <View value={loaderData!} />; }",
        "export default function R() { const d = useLoaderData(); return <C.Provider value={d} />; }",
        "export default function R() { return <View {...useLoaderData()} />; }",
        "export default function R(props) { return <View {...props} />; }",
        "export default function R({ params, ...rest }) { return <View {...rest} />; }",
        "export default function R({ loaderData: d }) { let v; v = d; return v.used; }",
        "export default function R({ loaderData: d }) { for (const key in d) fmt(key); }",
        "export default function R({ loaderData: d }) { return d[name]; }",
        "export default function R({ loaderData: d }) { const f = (k: 'used' | string) => d[k]; return f(x); }",
        "export default function R({ loaderData: d }) { const f = ({ k }: { k: 'used' }) => d[k]; return f(x); }",
        "export default function R(props) { consume(props.loaderData); }",
        "export default function R({ loaderData: { ...all } }) { return all; }",
        "export default function R({ loaderData }) { fmt({ loaderData }); }",
        "export default function R({ loaderData: data }) { const v = useMemo(() => ({ data }), [data]); return <C.Provider value={v} />; }",
        "function useHome() { return useLoaderData(); }",
        "const useHome = () => useLoaderData();",
        "export default function R({ loaderData }) { const d = loaderData ?? {}; return d.used; }",
        "export default function R({ loaderData: d }) { const v = ok && d; return v.used; }",
        "export default function R({ loaderData: d }) { const v = (ok && d) || other; return v.used; }",
        "import * as router from 'react-router';\nexport default function R() { return <View {...router.useLoaderData()} />; }",
        "export default function R() { const { used } = useLoaderData() || {}; return used; }",
        "export default function R() { const d = useLoaderData(); const e = d ? d : null; return e.used; }",
        "export default function R({ loaderData }) { return <button onClick={() => save(loaderData)} />; }",
        "export default function R({ loaderData: d }) { return <View items={[d]} />; }",
        "export default function R({ loaderData: d }) { const v = useMemo(() => [d], [d]); return v[0].used; }",
        "export default function R({ loaderData: d }) { return useStore([d]).used; }",
        "export default function R({ loaderData: d }) { const [s] = useReducer(reducer, [d]); return s[0].used; }",
        "export default function R({ loaderData: d }) { return user('a', [d]).used; }",
        // A function that only has the name of a React hook.
        "export default function R({ loaderData: d }) { const useMemo = (f, x) => x[0]; return useMemo(f, [d]).used; }",
        "export default function R(props) { return <View value={props?.loaderData} />; }",
        "export default function R(props) { return <View value={props['loaderData']} />; }",
        "export default function R(props) { return <View value={props[name]} />; }",
        "export default function R(props) { const { used } = props?.loaderData ?? {}; return used; }",
        "export default function R({ loaderData: d }) { for (const item of d) fmt(item.used); }",
        "export default function R({ loaderData: d }) { const f = (x = d) => x.used; return f(); }",
        "export default function R({ loaderData: d }) { return (init(), d); }",
        "export default async function R(props) { const d = await props.loaderData; return d.used; }",
        // The component of another module gets the data there.
        "export { default } from './page';",
        "export { Page as default, ErrorBoundary } from './page';",
        "import Page from './page';\nexport default Page;",
        "import { Page } from './page';\nexport { Page as default };",
        "import Page from './page';\nconst Wrapped = memo(Page);\nexport default withAuth(Wrapped);",
    ] {
        assert!(has_route_data_whole_use(&parse_route(body)), "{body}");
    }
}

#[test]
fn same_names_that_do_not_hold_the_loader_data_give_no_credit() {
    for body in [
        // A shadowed local.
        "export default function R() { const d = useLoaderData(); return list.map((d) => <View {...d} />); }",
        // An object of the same name that no loader returns.
        "function Other() { const d = useForm(); return <View {...d} />; }\n\
         export default function R() { const d = useLoaderData(); return <p>{d.other}</p>; }",
        "function Child({ loaderData }) { return <View {...loaderData} />; }",
        // A hook of the same name that the router does not export here.
        "function R() { const useLoaderData = () => ({}); return <View {...useLoaderData()} />; }",
        // A dependency list and a test read no key.
        "export default function R({ loaderData: d }) { useMemo(f, [d]); if (!d) return null; }",
        // A guard in an event handler is code, not markup.
        "export default function R({ loaderData: d }) { return <button onClick={() => { if (!d) return; }} />; }",
        // A component from the props is not the loader data.
        "export default function R(props) { return <props.Icon />; }",
        // Only the first argument of a wrapper call is a component.
        "function R() {}\nexport default memo(R, (props) => fmt(props));",
        // A boundary of another module is often shared and reads no loader data.
        "export { ErrorBoundary } from './shared';\nexport default function R() { return null; }",
        "import { Boundary } from './shared';\nexport { Boundary as ErrorBoundary };\nexport default function R() { return null; }",
        // A type-only default re-export does not render the route.
        "export type { Props as default } from './page';\nexport default function R() { return null; }",
        "export { type Props as default } from './page';\nexport default function R() { return null; }",
    ] {
        let info = parse_route(body);
        assert!(!has_route_data_whole_use(&info), "{body}");
        assert!(!has_route_data_access(&info, "used"), "{body}");
    }
}
