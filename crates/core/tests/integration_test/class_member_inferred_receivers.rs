use super::common::{create_config, fixture_path};

fn unused_class_members(fixture: &str) -> Vec<String> {
    let mut config = create_config(fixture_path(fixture));
    config.rules.unused_class_members = fallow_config::Severity::Error;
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

fn assert_credited(unused: &[String], used: &[&str], dead: &str) {
    for member in used {
        assert!(
            !unused.contains(&(*member).to_string()),
            "{member} is read through an inferred receiver, found: {unused:?}"
        );
    }
    assert!(
        unused.contains(&dead.to_string()),
        "{dead} has no access and must stay flagged, found: {unused:?}"
    );
}

#[test]
fn awaited_static_factory_result_credits_member() {
    // `const awaited = await Service.create()` with
    // `static async create(): Promise<Service>` holds a `Service`, as
    // `Service.build()` with `static build(): Service` does.
    let unused = unused_class_members("class-member-awaited-static-factory");
    assert_credited(
        &unused,
        &["Service.viaAwait", "Service.viaSync"],
        "Service.unused",
    );
}

#[test]
fn array_field_element_credits_member() {
    // `Month.days` is typed `Day[]`. An element of `m.days` (an iteration
    // callback parameter, a `for...of` variable, an index), an element of
    // `this.days`, and an element of the getter `sorted` hold a `Day`.
    let unused = unused_class_members("class-member-array-field-element");
    assert_credited(
        &unused,
        &[
            "Day.viaIndex",
            "Day.viaThisIndex",
            "Day.viaCallback",
            "Day.viaLoop",
            "Day.viaGetter",
        ],
        "Day.unused",
    );
}

#[test]
fn playwright_fixture_property_chain_credits_member() {
    // The `app` fixture is an `AppPage`, whose property `details` is a
    // `DetailsPage`, whose property `input` is an `InputPanel`. The spec reads
    // members through both property chains. The chain `app.details.input`
    // also reads `details` on `AppPage` and `input` on `DetailsPage`.
    let unused = unused_class_members("playwright-fixture-property-chain");
    assert_credited(
        &unused,
        &[
            "AppPage.goto",
            "AppPage.details",
            "DetailsPage.getParameter",
            "DetailsPage.input",
            "InputPanel.select",
        ],
        "DetailsPage.unusedHelper",
    );
    assert!(
        unused.contains(&"InputPanel.unusedSelect".to_string()),
        "InputPanel.unusedSelect has no access and must stay flagged, found: {unused:?}"
    );
}

#[test]
fn imported_array_factory_element_credits_member() {
    // `make` in another module declares the return type `Sheet[]`. An element
    // of `make()` (an iteration callback parameter, a `for...of` variable, an
    // index), also through the local `sheets`, holds a `Sheet`. `makeSingle`
    // returns one `Single`, so an element of its result is not a `Single`.
    let unused = unused_class_members("class-member-imported-array-factory");
    assert_credited(
        &unused,
        &[
            "Sheet.viaCallback",
            "Sheet.viaLoop",
            "Sheet.viaMap",
            "Sheet.viaDirectLoop",
            "Sheet.viaIndex",
        ],
        "Sheet.unused",
    );
    assert!(
        unused.contains(&"Single.viaLoop".to_string()),
        "Single.viaLoop is read on an element of a single instance, found: {unused:?}"
    );
}

#[test]
fn utility_type_receiver_credits_member() {
    // A value typed `Pick<Coordinator, ...>`, `Partial<Coordinator>` or
    // `Readonly<Omit<Coordinator, ...>>` holds a `Coordinator`. No position
    // (parameter property, field, constructor parameter, interface field,
    // arrow parameter) gets a `new Coordinator()` argument at the call site.
    let unused = unused_class_members("class-member-utility-type-receivers");
    assert_credited(
        &unused,
        &[
            "Coordinator.viaParamProperty",
            "Coordinator.viaField",
            "Coordinator.viaCtorParam",
            "Coordinator.viaInterfaceField",
            "Coordinator.viaArrowParam",
            "Coordinator.viaPartial",
            "Coordinator.viaReadonlyOmit",
        ],
        "Coordinator.unused",
    );
}

#[test]
fn durable_object_stub_credits_member() {
    // `env.QUOTA` is a `DurableObjectNamespace<DailyQuota>`. The result of
    // `get()` and `getByName()` on it is an RPC stub of `DailyQuota`, as is a
    // value typed `DurableObjectStub<DailyQuota>`. The `get()` on the class
    // `Repo` takes no Durable Object id, so its result is not a `Repo`.
    let unused = unused_class_members("class-member-durable-object-stub");
    assert_credited(
        &unused,
        &[
            "DailyQuota.viaGet",
            "DailyQuota.viaGetByName",
            "DailyQuota.viaIdLocal",
            "DailyQuota.viaAnnotatedStub",
            "DailyQuota.idFromString",
            "Repo.get",
        ],
        "DailyQuota.unused",
    );
    assert!(
        unused.contains(&"Repo.unusedOnRepo".to_string()),
        "Repo.unusedOnRepo is read on the result of `Repo.get`, found: {unused:?}"
    );
    // `env.QUOTA.get(...)`, `env.QUOTA.getByName(...)` and
    // `env.QUOTA.idFromName(...)` call the namespace API. They do not call
    // the methods of the same name on the Durable Object class.
    for member in [
        "DailyQuota.get",
        "DailyQuota.getByName",
        "DailyQuota.idFromName",
    ] {
        assert!(
            unused.contains(&member.to_string()),
            "{member} is called only on the namespace, found: {unused:?}"
        );
    }
}

#[test]
fn durable_object_env_binding_credits_member() {
    // `worker-configuration.d.ts` declares the global `Env` with the binding
    // `ROOM: DurableObjectNamespace<import('./src/room').Room>`. A stub of
    // `ROOM` comes from the `env` import of `cloudflare:workers`, from
    // `this.env` in a `WorkerEntrypoint<Env>`, from a parameter typed
    // `Env`, from a helper that returns
    // `DurableObjectStub<Room>`, or from a field of that type.
    let unused = unused_class_members("class-member-durable-object-env");
    assert_credited(
        &unused,
        &[
            "Room.viaEnvImport",
            "Room.viaEnvImportInline",
            "Room.viaThisEnv",
            "Room.viaThisEnvLocal",
            "Room.viaParam",
            "Room.viaHelper",
            "Room.viaHelperLocal",
            "Room.viaField",
            "Other.viaOtherHelper",
            "Other.viaOtherField",
        ],
        "Room.unused",
    );
    // Each of these names is read on a receiver that is not a `Room`: the
    // `env` export of a local module, `this.env` of a class without a
    // Worker base class, and a stub of the class `Other`.
    for member in [
        "Room.viaFakeEnv",
        "Room.viaPlainThis",
        "Room.viaOtherHelper",
        "Room.viaOtherField",
    ] {
        assert!(
            unused.contains(&member.to_string()),
            "{member} has no access on a `Room` and must stay flagged, found: {unused:?}"
        );
    }
}

#[test]
fn durable_object_env_parameter_of_an_exported_handler_credits_member() {
    // The `Env` argument of `ExportedHandler<Env>` types the untyped `env`
    // parameter of a Worker handler, through `satisfies` and through a
    // variable annotation. An object without that type gives no credit.
    let unused = unused_class_members("class-member-durable-object-handler-env");
    assert_credited(
        &unused,
        &["Room.viaFetchEnv", "Room.viaQueueEnv"],
        "Room.unused",
    );
    assert!(
        unused.contains(&"Room.viaPlainObject".to_string()),
        "an object without the `ExportedHandler` type types no `env`, found: {unused:?}"
    );
}

#[test]
fn durable_object_env_binding_uses_the_nearest_declaration_file() {
    // Each Worker package declares its own global `Env`. Package a has the
    // current `wrangler types` shape (`declare namespace Cloudflare` and a
    // global `Env` that extends `Cloudflare.Env`, both with a binding).
    // Package b binds `ROOM` to `RoomB`. The `env.d.ts` of package c imports
    // a type, so it is a module and its `Env` is not global.
    let unused = unused_class_members("class-member-durable-object-env-monorepo");
    for member in ["RoomA.viaA", "LobbyA.viaLobby", "RoomB.viaB"] {
        assert!(
            !unused.contains(&member.to_string()),
            "{member} is called through the `Env` of its own package, found: {unused:?}"
        );
    }
    for member in ["RoomA.viaB", "RoomB.viaA", "RoomC.viaModuleEnv"] {
        assert!(
            unused.contains(&member.to_string()),
            "{member} has no call through the global `Env` of its package, found: {unused:?}"
        );
    }
}

#[test]
fn readonly_and_override_parameter_properties_credit_members() {
    // `readonly` or `override` alone declares a parameter property. It is
    // read through `this`, through a typed instance, and through a generic
    // base class. The type can also come from a default value or from the
    // overridden base property. A plain parameter declares no property, a
    // private one is not readable from outside the class, and a parameter can
    // hide the class that a default value names.
    let unused = unused_class_members("class-member-parameter-property-modifiers");
    assert_credited(
        &unused,
        &[
            "ThisRepo.viaThis",
            "OverrideRepo.viaOverride",
            "OverrideRepo.viaElement",
            "ReadRepo.viaInstance",
            "GenericRepo.viaGeneric",
            "DefaultRepo.viaDefault",
            "UnboundedRepo.viaUnbounded",
            "AliasRepo.viaAlias",
            "OverriddenBase.store",
        ],
        "ThisRepo.unused",
    );
    for member in [
        "PlainRepo.viaPlain",
        "PrivateRepo.viaPrivate",
        "HiddenRepo.viaHidden",
    ] {
        assert!(
            unused.contains(&member.to_string()),
            "{member} is behind no exposed property, found: {unused:?}"
        );
    }
}
