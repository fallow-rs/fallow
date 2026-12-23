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

/// The members that a module credits when it reads a factory result.
///
/// Each row is the only consumer of the shared modules. `credited` lists every
/// member that must not be reported. All other members of the shared classes,
/// `dead` included, must be reported.
struct FactoryResultCase {
    name: &'static str,
    source: &'static str,
    credited: &'static [&'static str],
}

const fn case(
    name: &'static str,
    source: &'static str,
    credited: &'static [&'static str],
) -> FactoryResultCase {
    FactoryResultCase {
        name,
        source,
        credited,
    }
}

const STORE: &[&str] = &["Store.a"];
const MANAGER: &[&str] = &["Manager.a"];

const FACTORY_RESULT_CASES: &[FactoryResultCase] = &[
    // The call goes through other calls (issue #7318).
    case(
        "wrapper of an imported factory",
        "import { useStore } from './hooks';\nconst store = useStore();\nstore.a();",
        STORE,
    ),
    case(
        "wrapper with a store name, read inline",
        "import { useStore } from './hooks';\nuseStore().a();",
        STORE,
    ),
    case(
        "wrapper of a wrapper in the module of the factory",
        "import { useBoth } from './hooks';\nuseBoth().a();",
        STORE,
    ),
    case(
        "wrapper of a static factory",
        "import { useManager } from './hooks';\nuseManager().a();",
        MANAGER,
    ),
    case(
        "wrapper of an object factory",
        "import { useParts } from './hooks';\nconst parts = useParts();\nparts.store.a();",
        STORE,
    ),
    case(
        "wrapper of a runed context",
        "import { useContextStore } from './hooks';\nuseContextStore().a();",
        STORE,
    ),
    case(
        "awaited wrapper of an async factory",
        "import { useLoaded } from './hooks';\nconst store = await useLoaded();\nstore.a();",
        STORE,
    ),
    case(
        "wrapper of an async factory without await",
        "import { useLoaded } from './hooks';\nconst store = useLoaded();\nstore.a();",
        &[],
    ),
    case(
        "wrapper of returns that name different classes",
        "import { usePick } from './hooks';\nusePick(true).a();",
        &[],
    ),
    case(
        "wrapper with a parameter that hides the factory",
        "import { useGiven } from './given';\nuseGiven(() => ({ a() {} })).a();",
        &[],
    ),
    case(
        "wrappers that call each other",
        "import { ping } from './hooks';\nping().a();",
        &[],
    ),
    // A class field holds the result (issue #7317).
    case(
        "factory in a field",
        "import { make } from './lib';\nclass View { store = make(); run() { this.store.a(); } }\nnew View().run();",
        STORE,
    ),
    case(
        "static factory in a private field",
        "import { Manager } from './classes';\nclass View { #manager = Manager.getInstance(); run() { this.#manager.a(); } }\nnew View().run();",
        MANAGER,
    ),
    case(
        "field that starts as null and an arrow function that assigns it",
        "import { make } from './lib';\nclass View { store = null; open = () => { this.store = make(); }; run = () => this.store?.a(); }\nnew View().run();",
        STORE,
    ),
    case(
        "awaited factory in a field",
        "import { load } from './lib';\nclass View { async run() { this.store = await load(); this.store.a(); } }\nnew View().run();",
        STORE,
    ),
    case(
        "factory of the same module in a field",
        "import { Store } from './classes';\nconst local = () => new Store();\nclass View { store = local(); run() { this.store.a(); } }\nnew View().run();",
        STORE,
    ),
    case(
        "promise in a field",
        "import { Manager, load } from './lib';\nclass View { store = load(); manager = Manager.open(); run() { this.store.a(); this.manager.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "static factory with different classes in a field",
        "import { Manager } from './classes';\nclass View { store = Manager.pick(true); run() { this.store.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "singleton that other code replaces",
        "import { Replaced } from './replaced';\nclass View { store = Replaced.getInstance(); run() { this.store.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "field with another value",
        "import { make } from './lib';\nclass View { store = make(); run() { this.store = { a() {} }; this.store.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "field with the results of two factories",
        "import { make, other } from './lib';\nclass View { store = make(); run() { this.store = other(); this.store.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "field that a destructuring writes",
        "import { make } from './lib';\nclass View { store = make(); run(o) { [this.store] = o; this.store.a(); } }\nnew View().run([]);",
        &[],
    ),
    case(
        "field that code outside the class writes",
        "import { make } from './lib';\nclass View { store = make(); run() { this.store.a(); } }\nconst view = new View();\nview.store = { a() {} };\nview.run();",
        &[],
    ),
    case(
        "field that a subclass declares again",
        "import { make } from './lib';\nclass View { store = make(); run() { this.store.a(); } }\nclass Sub extends View { store = { a() {} }; }\nnew Sub().run();",
        &[],
    ),
    case(
        "static field with the same name",
        "import { make } from './lib';\nclass View { store = make(); static store = { a() {} }; static run() { this.store.a(); } }\nView.run();",
        &[],
    ),
    case(
        "function with its own this",
        "import { make } from './lib';\nclass View { store = make(); run() { return { store: { a() {} }, go() { this.store.a(); } }; } }\nnew View().run().go();",
        &[],
    ),
    case(
        "field with the same name in another class",
        "import { make } from './lib';\nclass One { store = make(); }\nclass Two { store = { a() {} }; run() { this.store.a(); } }\nnew One();\nnew Two().run();",
        &[],
    ),
    case(
        "nested function that hides the factory",
        "import { make } from './lib';\nmake();\nfunction read(make) { class View { store = make(); run() { this.store.a(); } } new View().run(); }\nread(() => ({ a() {} }));",
        &[],
    ),
    // A module namespace holds the factory or the class (issue #7320).
    case(
        "factory of a dynamic import",
        "const lib = await import('./lib');\nlib.make().a();",
        STORE,
    ),
    case(
        "factory of a dynamic import in a local",
        "async function run() { const lib = await import('./lib'); const store = lib.make(); store.a(); }\nrun();",
        STORE,
    ),
    case(
        "class of a dynamic import",
        "const lib = await import('./lib');\nconst store = new lib.Store();\nstore.a();",
        STORE,
    ),
    case(
        "object of a dynamic import",
        "const lib = await import('./lib');\nlib.conf.job.a();",
        STORE,
    ),
    case(
        "object of a static namespace import",
        "import * as lib from './lib';\nlib.conf.job.a();",
        STORE,
    ),
    case(
        "factory and object of a required module",
        "const lib = require('./lib');\nlib.make().a();\nlib.conf.other.a();",
        &["Store.a", "Other.a"],
    ),
    case(
        "promise of a factory of a dynamic import",
        "const lib = await import('./lib');\nlib.load().a();",
        &[],
    ),
    case(
        "import that nothing awaits",
        "const lib = import('./lib');\nlib.make().a();",
        &[],
    ),
    case(
        "parameter that hides the namespace",
        "const lib = await import('./lib');\nlib.other();\nfunction read(lib) { lib.make().a(); lib.conf.job.a(); }\nread({});",
        &[],
    ),
    case(
        "one name for two modules",
        "async function one() { const lib = await import('./lib'); lib.make().a(); }\nasync function two() { const lib = await import('./more'); lib.make(); }\none();\ntwo();",
        &[],
    ),
    // An unexported subclass inherits the member.
    case(
        "subclass of a class of a dynamic import",
        "const { Store } = await import('./lib');\nclass View extends Store { run() { this.a(); } }\nnew View().run();",
        STORE,
    ),
    case(
        "subclass of a local subclass of an import",
        "import { Store } from './lib';\nclass Base extends Store {}\nclass View extends Base { run() { this.a(); } }\nnew View().run();",
        STORE,
    ),
    case(
        "subclass that declares the member",
        "import { Store } from './lib';\nclass View extends Store { a() {} run() { this.a(); } }\nnew View().run();",
        &[],
    ),
    case(
        "nested class that declares the member",
        "import { Store } from './lib';\nclass View extends Store { run() { class Inner { a() {} go() { this.a(); } } new Inner().go(); } }\nnew View().run();",
        &[],
    ),
];

const FACTORY_RESULT_MODULES: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{"name":"app","main":"src/index.ts","dependencies":{"runed":"1"}}"#,
    ),
    (
        "src/classes.ts",
        "export class Store { a() {} dead() {} }
export class Other { a() {} dead() {} }
export class Manager {
  static shared: Manager;
  static getInstance() { if (!this.shared) { this.shared = new Manager(); } return this.shared; }
  static async open() { return new Manager(); }
  static pick(flag) { if (flag) { return new Other(); } return new Manager(); }
  a() {}
  dead() {}
}",
    ),
    (
        "src/lib.ts",
        "import { Manager, Other, Store } from './classes';
export { Manager, Store };
export const make = () => new Store();
export const makeBoth = () => make();
export async function load() { return new Store(); }
export const other = () => new Other();
export const parts = () => ({ store: new Store() });
export const conf = { job: new Store(), other: new Other() };
export function pick(flag) { if (flag) { return new Store(); } return new Other(); }",
    ),
    ("src/given.ts", "export const useGiven = (make) => make();"),
    (
        "src/replaced.ts",
        "export class Replaced {
  static shared = null;
  static getInstance() { return (Replaced.shared ??= new Replaced()); }
  a() {}
  dead() {}
}
Replaced.shared = { a() {} };",
    ),
    (
        "src/more.ts",
        "import { Other } from './classes';\nexport const make = () => new Other();",
    ),
    (
        "src/context.ts",
        "import { Context } from 'runed';
import type { Store } from './classes';
export const StoreContext = new Context<Store>('store');",
    ),
    (
        "src/hooks.ts",
        "import { Manager } from './classes';
import { StoreContext } from './context';
import { load, make, makeBoth, parts, pick } from './lib';
import { pong } from './cycle';
export const useStore = () => make();
export const useBoth = () => makeBoth();
export function useManager() { return Manager.getInstance(); }
export const useParts = () => parts();
export const useContextStore = () => StoreContext.get();
export const useLoaded = () => load();
export const usePick = (flag) => pick(flag);
export const ping = () => pong();",
    ),
    (
        "src/cycle.ts",
        "import { ping } from './hooks';\nexport const pong = () => ping();",
    ),
    (
        "src/setup.ts",
        "import { Manager, Other, Store } from './classes';
import { Replaced } from './replaced';
new Store();
new Other();
Manager.getInstance();
Manager.open();
Manager.pick(true);
Replaced.getInstance();",
    ),
];

/// A factory result credits its class wherever a module holds it, and only when
/// the class is known.
#[test]
fn a_held_factory_result_credits_only_a_known_class() {
    let classes = ["Store", "Other", "Manager", "Replaced"];
    let mut failures = Vec::new();
    for case in FACTORY_RESULT_CASES {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut files = FACTORY_RESULT_MODULES.to_vec();
        files.push(("src/index.ts", case.source));
        for (path, source) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, source).expect("write file");
        }
        let mut config = create_config(dir.path().to_path_buf());
        config.entry_patterns.push("src/setup.ts".to_string());
        let results = crate::run(&config).expect("analysis should succeed");
        let mut unused: Vec<String> = results
            .unused_class_members
            .iter()
            .map(|member| {
                format!(
                    "{}.{}",
                    member.member.parent_name, member.member.member_name
                )
            })
            .collect();
        unused.sort();
        let mut expected: Vec<String> = classes
            .iter()
            .flat_map(|class| [format!("{class}.a"), format!("{class}.dead")])
            .filter(|member| !case.credited.contains(&member.as_str()))
            .collect();
        expected.sort();
        if unused != expected {
            failures.push(format!("{}: reported {unused:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
