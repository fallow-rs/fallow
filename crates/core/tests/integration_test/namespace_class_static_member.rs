use crate::common::{create_config, fixture_path};

/// A static member read through a namespace (`Ns.Class.member`) is a use of
/// that member. The namespace can be a namespace import, a namespace import of
/// a re-export barrel, or a named import of `export * as Ns from`.
/// A parameter that shadows the namespace name does not credit the member.
#[test]
fn namespace_qualified_static_member_read_is_credited() {
    let root = fixture_path("namespace-class-static-member");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");

    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .chain(
            results
                .unused_enum_members
                .iter()
                .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name)),
        )
        .collect();

    for used in [
        "Registry.layer",
        "Service.live",
        "Client.layer",
        "Mode.Read",
    ] {
        assert!(
            !unused_members.contains(&used.to_string()),
            "{used} is read through a namespace: {unused_members:?}"
        );
    }
    for unused in [
        "Registry.other",
        "Service.unusedLayer",
        "Client.testLayer",
        "Mode.Write",
    ] {
        assert!(
            unused_members.contains(&unused.to_string()),
            "{unused} has no namespace-qualified read: {unused_members:?}"
        );
    }
}

/// An instance member call on `new Ns.Class()` credits the called method
/// across `import * as`, `export *` barrels, and `export * as` re-exports,
/// while shadowed parameters leave unused methods reported (issue #5619).
#[test]
fn namespace_qualified_new_instance_member_call_credits_only_called_methods() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).expect("src dir");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"namespace-new-instance","private":true,"main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(
        src.join("mod.ts"),
        "export class Widget {\n\
         used(): number { return 1; }\n\
         barrelUsed(): number { return 2; }\n\
         groupedUsed(): number { return 3; }\n\
         unused(): number { return 4; }\n\
         unusedNamed(): number { return 5; }\n\
         }\n",
    )
    .expect("mod.ts");
    std::fs::write(src.join("barrel.ts"), "export * from \"./mod\";\n").expect("barrel.ts");
    std::fs::write(
        src.join("grouped.ts"),
        "export * as Grouped from \"./mod\";\n",
    )
    .expect("grouped.ts");
    std::fs::write(
        src.join("index.ts"),
        "import * as m from \"./mod\";\n\
         import * as b from \"./barrel\";\n\
         import { Grouped } from \"./grouped\";\n\
         export function main(): number[] {\n\
           return [new m.Widget().used(), new b.Widget().barrelUsed(), new Grouped.Widget().groupedUsed()];\n\
         }\n\
         export function shadowed(m: { Widget: new () => { unused(): number } }): number {\n\
           return new m.Widget().unused();\n\
         }\n\
         export function shadowedNamed(Grouped: { Widget: new () => { unusedNamed(): number } }): number {\n\
           return new Grouped.Widget().unusedNamed();\n\
         }\n",
    )
    .expect("index.ts");

    let mut config = create_config(dir.path().to_path_buf());
    config.rules.unused_class_members = fallow_config::Severity::Error;
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    for used in ["Widget.used", "Widget.barrelUsed", "Widget.groupedUsed"] {
        assert!(
            !unused.contains(&used.to_string()),
            "{used} should be credited: {unused:?}"
        );
    }
    for dead in ["Widget.unused", "Widget.unusedNamed"] {
        assert!(
            unused.contains(&dead.to_string()),
            "{dead} should remain unused: {unused:?}"
        );
    }
}

/// A local binding that holds `new ns.Class()` credits the methods called
/// on it. A parameter that shadows the namespace name gives no credit
/// (issue #5619).
#[test]
fn namespace_new_instance_bound_to_a_local_is_credited() {
    let root = fixture_path("namespace-new-instance-binding");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert_eq!(unused, ["Gizmo.rest"]);
}
