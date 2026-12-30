use crate::ModuleInfo;
use crate::tests::parse_ts as parse_source;

const URL: &str = "new URL('./x.js', import.meta.url)";

/// The loads of each file with a binding shape of `import()`. `SPEC` is the
/// source of the first `import()`.
const USES: &[&str] = &[
    "const { a, b: c } = await import(SPEC);",
    "const m = await import(SPEC); m.a();",
    "(await import(SPEC)).a();",
    "import(SPEC).then((m) => m.a);",
    "import(SPEC).then(({ a }) => a);",
    "await import(SPEC);",
    "handle(await import(SPEC));",
    "const { a, ...rest } = await import(SPEC);",
    "const [m, o] = await Promise.all([import(SPEC), import('./o.js')]); m.a();",
    "let m; m = await import(SPEC); m.a();",
    "let a; ({ a } = await import(SPEC));",
    "export const load = () => import(SPEC);",
    "const load = () => import(SPEC); const { a } = await load();",
    "import { lazy } from 'react'; lazy(() => import(SPEC));",
    "export const routes = [{ component: () => import(SPEC) }];",
];

fn loads(info: &ModuleInfo) -> Vec<String> {
    let mut loads: Vec<String> = info
        .dynamic_imports
        .iter()
        .map(|import| {
            format!(
                "{} {:?} {:?} {:?} escapes={} speculative={}",
                import.source,
                import.destructured_names,
                import.destructured_locals,
                import.local_name,
                import.value_escapes,
                import.is_speculative,
            )
        })
        .collect();
    loads.sort();
    loads
}

fn assert_same_loads(actual: &str, expected: &str) {
    let actual_info = parse_source(actual);
    let expected_info = parse_source(expected);
    assert_eq!(loads(&actual_info), loads(&expected_info), "{actual}");
    assert_eq!(
        actual_info.whole_object_uses, expected_info.whole_object_uses,
        "{actual}"
    );
    assert_eq!(
        actual_info.has_opaque_module_load(),
        expected_info.has_opaque_module_load(),
        "{actual}"
    );
    assert!(actual_info.dynamic_import_patterns.is_empty(), "{actual}");
}

#[test]
fn an_import_of_a_module_url_follows_the_rules_of_a_string_specifier() {
    for url in [
        URL.to_string(),
        format!("{URL}.href"),
        format!("{URL}.pathname"),
        format!("{URL}.toString()"),
        format!("String({URL})"),
        format!("(({URL}) as URL).href"),
    ] {
        for code in USES {
            assert_same_loads(
                &code.replace("SPEC", &url),
                &code.replace("SPEC", "'./x.js'"),
            );
        }
    }
}

#[test]
fn an_import_of_a_const_module_url_adds_the_loads_of_a_string_specifier() {
    // The URL keeps its own edge, so it reports a missing file and the loads
    // of the `import()` stay silent.
    for (declaration, specifier) in [
        (format!("const url = {URL};"), "url"),
        (format!("const url = {URL};"), "url.href"),
        (format!("const url = {URL};"), "url.toString()"),
        (format!("const url = {URL};"), "String(url)"),
        (format!("const url = {URL}.href;"), "url"),
        (format!("const u = {URL}; const url = u.href;"), "url"),
    ] {
        for code in USES.iter().filter(|code| !code.contains("load = ()")) {
            let actual = format!("{declaration} {}", code.replace("SPEC", specifier));
            let info = parse_source(&actual);
            let mut expected = loads(&parse_source(&code.replace("SPEC", "'./x.js'")));
            for load in &mut expected {
                if load.starts_with("./x.js ") {
                    *load = load.replace("speculative=false", "speculative=true");
                }
            }
            expected.push("./x.js [\"default\"] [] None escapes=false speculative=false".into());
            expected.sort();
            assert_eq!(loads(&info), expected, "{actual}");
        }
    }
}

#[test]
fn a_loader_of_a_const_module_url_credits_the_whole_module() {
    let info = parse_source(&format!(
        "const url = {URL}; export const load = () => import(url);"
    ));
    assert!(
        info.dynamic_imports
            .iter()
            .any(|import| import.value_escapes && import.is_speculative),
        "{:?}",
        loads(&info)
    );
}

#[test]
fn each_static_branch_of_an_import_source_is_loaded() {
    assert_same_loads(
        &format!("const {{ a }} = await import(flag ? {URL} : './b.js');"),
        "const { a } = await import(flag ? './x.js' : './b.js');",
    );
    assert_same_loads(
        &format!("const {{ a }} = await import(override ?? {URL}.href);"),
        "const { a } = await import(override ?? './x.js');",
    );
    let info = parse_source(&format!(
        "export const load = (flag, name) => import(flag ? {URL}.toString() : `./v/${{name}}.js`);"
    ));
    assert_eq!(info.dynamic_imports.len(), 1);
    assert_eq!(info.dynamic_imports[0].source, "./x.js");
    assert_eq!(info.dynamic_import_patterns.len(), 1);
    assert!(!info.has_opaque_module_load());
}

#[test]
fn an_import_of_a_rewritten_module_url_can_load_any_module() {
    for rewrite in ["u.pathname = other;", "u.href = other;"] {
        let info = parse_source(&format!("const u = {URL}; {rewrite} await import(u.href);"));
        assert!(info.has_opaque_module_load(), "{rewrite}");
        // The `new URL()` edge stays.
        assert_eq!(info.dynamic_imports.len(), 1, "{rewrite}");
    }
    let info = parse_source(&format!(
        "const u = {URL}; u.hash = other; await import(u);"
    ));
    assert!(!info.has_opaque_module_load());
}

#[test]
fn a_module_url_without_an_extension_stays_silent_when_it_is_missing() {
    let info =
        parse_source("const { a } = await import(new URL('./services', import.meta.url).href);");
    assert_eq!(
        loads(&info),
        ["./services [\"a\"] [(\"a\", \"a\")] None escapes=false speculative=true"]
    );
}

#[test]
fn a_module_url_outside_an_import_source_credits_default_only() {
    for code in [
        format!("load({URL});"),
        format!("load({URL}.href);"),
        format!("await import(wrap({URL}));"),
        format!("await import({URL}.search);"),
        format!("await import({URL}.toString(16));"),
        format!("await import(load({URL}).href);"),
        format!("const url = {URL}; load(url); await import(other);"),
        format!("let url = {URL}; const {{ a }} = await import(url);"),
        format!("const url = {URL}; function run(url) {{ return import(url); }} run('./y.js');"),
    ] {
        let info = parse_source(&code);
        assert_eq!(
            loads(&info),
            ["./x.js [\"default\"] [] None escapes=false speculative=false"],
            "{code}"
        );
    }
}

#[test]
fn a_const_module_url_is_not_a_worker_script_url() {
    for code in [
        format!("const url = {URL}; new Worker(url);"),
        format!("new Worker({URL});"),
        format!("new Worker({URL}.href);"),
    ] {
        let info = parse_source(&code);
        assert!(
            !info
                .semantic_facts
                .iter()
                .any(|fact| matches!(fact, crate::SemanticFact::WorkerScriptUrl(_))),
            "{code}: {:?}",
            info.semantic_facts
        );
    }
}
