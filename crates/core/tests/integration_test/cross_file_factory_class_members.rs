use super::common::{create_config, fixture_path};

fn unused_members(fixture: &str) -> Vec<String> {
    let root = fixture_path(fixture);
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    results
        .unused_class_members
        .iter()
        .map(|member| {
            format!(
                "{}.{}",
                member.member.parent_name, member.member.member_name
            )
        })
        .collect()
}

/// Members read off a cross-module factory result must be credited whatever shape
/// the consumer uses to read them.
///
/// Cross-file factory-return propagation already worked for `const s = f(); s.m`.
/// It never fired for a chained call (`f().m`) or a destructure
/// (`const { m } = f()`), because the extractor only recorded a factory-return
/// candidate for a plain `BindingIdentifier` declarator, and a chained call is not a
/// declarator at all. Those two shapes are what real composables and singletons use,
/// so every member of the returned class was reported unused.
///
/// The fixture is cross-file on purpose. A same-file factory is skipped wholesale by
/// the whole-object gate (the returned instance escapes), so a same-file fixture
/// reports nothing and passes for the wrong reason.
///
/// `RESTApi.trulyDead` is the non-vacuous control proving the detector still fires.
#[test]
fn cross_file_factory_credits_every_consumer_access_shape() {
    let unused = unused_members("cross-file-factory-class-members");

    for member in [
        // Already worked; guards against a regression.
        "viaSimpleBinding",
        // `useApi().viaChainedCall`
        "viaChainedCall",
        // `useApi().viaChainedCallThenCall()`
        "viaChainedCallThenCall",
        // `useApi().viaChainedThenDeep.deep` credits the first level only.
        "viaChainedThenDeep",
        // `const { viaDestructure } = useApi()`
        "viaDestructure",
        // `const { viaRenamedKey: renamed } = useApi()`
        "viaRenamedKey",
        // `const { viaDefaultedKey = 0 } = useApi()`
        "viaDefaultedKey",
        // `const { viaNestedKey: { inner } } = useApi()` credits `viaNestedKey`, not
        // `inner`, which belongs to whatever type that property has.
        "viaNestedKey",
        // `useApi()?.viaOptionalChain`
        "viaOptionalChain",
    ] {
        assert!(
            !unused.contains(&format!("RESTApi.{member}")),
            "RESTApi.{member} is read off the factory result and must be credited, \
             found: {unused:?}"
        );
    }

    assert!(
        unused.contains(&"RESTApi.trulyDead".to_string()),
        "RESTApi.trulyDead is never read and must still be reported, otherwise this \
         fixture passes vacuously: {unused:?}"
    );

    // `deep` and `inner` belong to the property's type, not to RESTApi. Crediting
    // them would credit a same-named member of an unrelated class.
    for leaked in ["deep", "inner"] {
        assert!(
            !unused
                .iter()
                .any(|entry| entry == &format!("RESTApi.{leaked}")),
            "second-level key {leaked} must not be recorded as a RESTApi member"
        );
    }
}

/// A callee that is not a proven factory (`helper().anything`) is read the same way a
/// factory result is. It must resolve to no exported factory return, credit nothing,
/// and suppress nothing: the extractor records every `identifier().member`, and only
/// the analyze layer's strict gate decides which of them mean anything.
#[test]
fn a_non_factory_callee_credits_nothing() {
    let unused = unused_members("cross-file-factory-class-members");

    // `helper` returns an object literal, not a class, so nothing named `anything` may
    // be credited against RESTApi, and RESTApi must not be suppressed wholesale.
    assert!(
        unused.contains(&"RESTApi.trulyDead".to_string()),
        "a non-factory callee must not suppress the factory's class: {unused:?}"
    );
    assert!(
        !unused.iter().any(|entry| entry.ends_with(".anything")),
        "`helper().anything` names no class member: {unused:?}"
    );
}

/// `const { named, ...rest } = useApi()` can read ANY property through `rest`, so no
/// set of visible keys describes what is used.
///
/// Crediting only `named` would leave every other live member reported as dead,
/// which is the false positive this test guards against. The returned class is marked wholly
/// used instead, so nothing is reported for it. That is a deliberate false negative:
/// under-reporting is safe, over-reporting is not.
#[test]
fn opaque_destructure_of_a_factory_result_suppresses_the_class() {
    let unused = unused_members("cross-file-factory-opaque-destructure");

    let rest_api: Vec<&String> = unused
        .iter()
        .filter(|entry| entry.starts_with("RESTApi."))
        .collect();

    assert!(
        rest_api.is_empty(),
        "a rest destructure can expose any property, so no RESTApi member may be \
         reported: {rest_api:?}"
    );
}

/// `const x = await importedFactory()` must credit `x.member` on the class that the
/// awaited factory resolves to, at the top level and inside an async function.
///
/// An async factory returns a promise of the class, so only an awaited call binds the
/// class. `makePending()` without `await` gives a promise, and `Pending.onlyReadOnPromise`
/// must stay reported. `Widget.neverUsed` and `Gauge.neverRead` are the controls that
/// show the credit is per member and not for the full class.
#[test]
fn awaited_async_factory_result_credits_the_class() {
    let unused = unused_members("awaited-factory-class-members");

    for member in [
        // `const widget = await makeWidget()` at the top level.
        "Widget.usedAtTopLevel",
        // `const inner = await makeWidget()` inside an async function.
        "Widget.usedInAsyncFunction",
        // The factory has a `Promise<Gauge>` return type and no `new` in the body.
        "Gauge.readValue",
        // `await` on a sync factory gives the same class.
        "Plain.readAfterAwait",
    ] {
        assert!(
            !unused.contains(&member.to_string()),
            "{member} is read on an awaited factory result and must be credited, found: {unused:?}"
        );
    }
    for member in [
        "Widget.neverUsed",
        "Gauge.neverRead",
        // `makePending()` is not awaited, so the local holds a promise.
        "Pending.onlyReadOnPromise",
    ] {
        assert!(
            unused.contains(&member.to_string()),
            "{member} has no read on an awaited factory result and must stay reported, \
             found: {unused:?}"
        );
    }
}

#[test]
fn awaited_factory_destructure_credits_static_keys_only() {
    let mut unused = unused_members("awaited-factory-destructure-members");
    unused.sort();
    assert_eq!(
        unused,
        [
            "Service.generatorOnly",
            "Service.never",
            "Service.promiseOnly",
        ],
        "awaited destructures must credit their static keys without crediting promises or generators"
    );
}

/// A read directly on the result of a static factory (issue #7325). Each case is
/// one consumer module with the members that it reads.
const STATIC_FACTORY_READS: &[(&str, &[&str])] = &[
    ("Store.create().value;", &["value"]),
    ("Store.create()?.value;", &["value"]),
    ("Store.create()['value'];", &["value"]),
    ("ns.Store.create().value;", &["value"]),
    ("ns.Store.create().save();", &["save"]),
    ("(await Store.create()).value;", &["value"]),
    ("(await Store.load()).save();", &["save"]),
    ("const { value: v } = Store.create();", &["value"]),
    (
        "const { value = 2, save } = await Store.load();",
        &["value", "save"],
    ),
    // `wrap` gives another object.
    ("Store.wrap().value;", &[]),
    // A promise has no member of the class.
    ("(Store.load() as any).value;", &[]),
    ("const { value } = Store.load() as any;", &[]),
    // The parameter hides the class.
    ("export const f = (Store) => Store.create().value;", &[]),
    ("export const f = (ns) => ns.Store.create().value;", &[]),
    (
        "{ const ns = await import('./other'); ns.Store.create().value; }",
        &[],
    ),
    // The default export is a class without a name.
    ("(await ns.default.open()).later;", &["later"]),
    ("(ns.default.open() as any).later;", &[]),
];

#[test]
fn a_direct_read_on_a_static_factory_credits_the_member() {
    let members = ["value", "save", "later", "never"];
    let mut failures = Vec::new();
    for (source, read) in STATIC_FACTORY_READS {
        let dir = tempfile::tempdir().expect("temp dir");
        let main = format!(
            "import {{ Store }} from './lib';\nimport * as ns from './lib';\nnew Store();\nnew ns.Store();\nnew ns.default();\n{source}\n"
        );
        for (path, text) in [
            ("package.json", r#"{"name":"app","main":"src/main.ts"}"#),
            (
                "src/lib.ts",
                "export class Store {
  static create() { return new Store(); }
  static async load() { return new Store(); }
  static wrap() { return { value: 1 }; }
  value = 1;
  never = 2;
  save() {}
}
export default class {
  static async open() { return new this(); }
  later = 3;
}
// This name is not a name of the module.
export const mock = class Store { static async create() {} };",
            ),
            (
                "src/other.ts",
                "export const Store = { create: () => ({ value: 1 }) };",
            ),
            ("src/main.ts", main.as_str()),
        ] {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, text).expect("write file");
        }
        let results =
            crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
        for member in members {
            let is_reported = results
                .unused_class_members
                .iter()
                .any(|finding| finding.member.member_name == member);
            if is_reported == read.contains(&member) {
                failures.push(format!("{source}: `{member}` reported: {is_reported}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
