use super::common::{create_config, create_config_with_ignore_decorators, fixture_path};

const DIRECT_OBJECT_TARGET_CAP: usize = 4096;

#[test]
fn destructured_class_members_credit_reads_and_opaque_patterns() {
    let config = create_config(fixture_path("destructured-class-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(unused, [("Foo", "unused")]);
}

#[test]
fn destructured_fields_of_typed_parameters_credit_their_classes() {
    let config = create_config(fixture_path("typed-destructured-class-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(
        unused,
        [
            ("Client", "unused"),
            ("Service", "unused"),
            ("Store", "unused")
        ]
    );
}

/// A destructure in a parameter with a class type annotation reads the class
/// members, and so does a destructuring assignment from a class instance. Both
/// forms must get the same credit as `const { m } = instance`. A signature
/// without a body reads nothing, so it gives no credit.
#[test]
fn parameter_and_assignment_destructures_credit_class_members() {
    let config = create_config(fixture_path("parameter-destructured-class-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(
        unused,
        [
            ("Service", "dead"),
            ("Service", "deadArrayIndex"),
            ("Service", "deadArraySpread"),
            ("Service", "deadGetterOther"),
            ("Service", "deadThisGetter"),
            ("Service", "signatureOnly"),
            ("Service", "untypedOnly")
        ]
    );
}

/// A destructure of an imported instance or of a `this.field` reads the same
/// members as `shared.m` and `this.svc.m`. Declarations, assignments, parameter
/// defaults and `typeof` annotations all get that credit. A dynamic key in a
/// namespace destructure can select any export, so every export stays used. A
/// rest element or a dynamic key on a local that shadows the import gives no
/// credit.
#[test]
fn imported_instance_and_this_field_destructures_credit_class_members() {
    let config = create_config(fixture_path("instance-path-destructured-class-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(unused, [("Shadowed", "hidden"), ("Svc", "dead")]);
    let unused_exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|item| item.export.export_name.as_str())
        .collect();
    assert!(unused_exports.is_empty(), "{unused_exports:?}");
}

/// A nested binding that provably holds no class instance shadows the module
/// instance of the same name. A read through the shadow gives no credit to the
/// class. A class instance that is declared in the nested scope keeps its
/// credit, and so does a parameter typed by a type literal, because a class
/// instance satisfies that type.
#[test]
fn nested_non_instance_shadow_gives_no_class_member_credit() {
    let config = create_config(fixture_path("shadowed-class-binding-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(
        unused,
        [
            ("Service", "shadowBeforeVar"),
            ("Service", "shadowBlock"),
            ("Service", "shadowComputed"),
            ("Service", "shadowDestructure"),
            ("Service", "shadowInner"),
            ("Service", "shadowLocal"),
            ("Service", "shadowTypeof"),
            ("Service", "toFixed"),
            ("Service", "toLowerCase"),
            ("Service", "toUpperCase")
        ]
    );
}

#[test]
fn type_guard_subject_member_access_credits_only_its_predicate_class() {
    let project = tempfile::tempdir().expect("create project");
    let source_dir = project.path().join("src");
    let utils_dir = source_dir.join("utils");
    std::fs::create_dir_all(&utils_dir).expect("create source directories");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"type-guard-member-access","main":"src/index.ts"}"#,
    )
    .expect("write package manifest");
    std::fs::write(
        source_dir.join("errors.ts"),
        "export class AppError extends Error {\n\
             get isAppError(): true { return true; }\n\
             get dormant(): true { return true; }\n\
         }\n\
         export class OtherError extends Error {\n\
             get isAppError(): true { return true; }\n\
         }\n",
    )
    .expect("write error classes");
    std::fs::write(
        utils_dir.join("type-guards.ts"),
        "import type { AppError as DeclaredError } from '../errors';\n\
         export function isAppError(error: unknown): error is DeclaredError {\n\
             return (error as any)?.['isAppError'] === true\n\
                 && ((error: unknown) => (error as any)?.dormant === true)(error);\n\
         }\n",
    )
    .expect("write type guard");
    std::fs::write(
        source_dir.join("index.ts"),
        "import { OtherError } from './errors';\n\
         new OtherError();\n\
         export { isAppError } from './utils/type-guards';\n",
    )
    .expect("write entry point");

    let config = create_config(project.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused_class_members: Vec<(String, String)> = results
        .unused_class_members
        .iter()
        .map(|finding| {
            (
                finding.member.parent_name.clone(),
                finding.member.member_name.clone(),
            )
        })
        .filter(|(parent, _)| matches!(parent.as_str(), "AppError" | "OtherError"))
        .collect();
    unused_class_members.sort_unstable();

    assert_eq!(
        unused_class_members,
        [
            ("AppError".to_string(), "dormant".to_string()),
            ("OtherError".to_string(), "isAppError".to_string()),
        ],
        "the type predicate should credit its own class member while preserving unused same-name members"
    );
}

#[test]
fn generic_type_predicates_only_credit_members_of_actual_call_arguments() {
    for (call, expected_unused) in [
        ("", vec!["arrowOnly", "functionOnly"]),
        ("arrowGuard(new AppError());", vec!["functionOnly"]),
        ("functionGuard(new AppError());", vec!["arrowOnly"]),
    ] {
        let project = tempfile::tempdir().expect("create project");
        let source_dir = project.path().join("src");
        std::fs::create_dir_all(&source_dir).expect("create source directory");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"generic-guard-members","main":"src/index.ts"}"#,
        )
        .expect("write package manifest");
        std::fs::write(
            source_dir.join("errors.ts"),
            "export class AppError {\n\
                 get arrowOnly(): true { return true; }\n\
                 get functionOnly(): true { return true; }\n\
             }\n",
        )
        .expect("write class");
        std::fs::write(
            source_dir.join("index.ts"),
            format!(
                "import {{ AppError }} from './errors';\n\
                 new AppError();\n\
                 export const arrowGuard = <AppError>(error: unknown): error is AppError =>\n\
                     (error as any).arrowOnly === true;\n\
                 export const functionGuard = function <AppError>(error: unknown): error is AppError {{\n\
                     return (error as any).functionOnly === true;\n\
                 }};\n{call}\n"
            ),
        )
        .expect("write entry point");

        let results = crate::run(&create_config(project.path().to_path_buf()))
            .expect("analysis should succeed");
        let mut unused: Vec<&str> = results
            .unused_class_members
            .iter()
            .filter(|finding| finding.member.parent_name == "AppError")
            .map(|finding| finding.member.member_name.as_str())
            .collect();
        unused.sort_unstable();
        assert_eq!(
            unused, expected_unused,
            "generic type names must not bind to imported classes; actual calls must still credit reads: {call}"
        );
    }
}

#[test]
fn enum_class_members_detects_unused_members() {
    let root = fixture_path("enum-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_enum_member_names: Vec<&str> = results
        .unused_enum_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        unused_enum_member_names.contains(&"Inactive"),
        "Inactive should be detected as unused enum member, found: {unused_enum_member_names:?}"
    );
    assert!(
        unused_enum_member_names.contains(&"Pending"),
        "Pending should be detected as unused enum member, found: {unused_enum_member_names:?}"
    );

    let unused_class_member_names: Vec<&str> = results
        .unused_class_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        unused_class_member_names.contains(&"unusedMethod"),
        "unusedMethod should be detected as unused class member, found: {unused_class_member_names:?}"
    );

    assert!(
        !unused_class_member_names.contains(&"greet"),
        "greet should NOT be unused (called via instance), found: {unused_class_member_names:?}"
    );

    assert!(
        unused_class_member_names.contains(&"name"),
        "name should be detected as unused class property, found: {unused_class_member_names:?}"
    );

    assert!(
        !unused_class_member_names.contains(&"usedThroughObject"),
        "usedThroughObject should be credited through an object property, found: {unused_class_member_names:?}"
    );
    for used_member in [
        "usedThroughPropertyAlias",
        "usedThroughObjectAlias",
        "usedThroughDestructure",
        "usedThroughComputed",
        "usedThroughDynamicKey",
        "usedThroughQualifiedConstructor",
        "usedThroughCrossModuleContainer",
    ] {
        assert!(
            !unused_class_member_names.contains(&used_member),
            "{used_member} should be credited through its object property access form, found: {unused_class_member_names:?}"
        );
    }
    assert!(
        unused_class_member_names.contains(&"unusedThroughObject"),
        "unusedThroughObject should remain unused, found: {unused_class_member_names:?}"
    );
}

#[test]
fn direct_object_target_cap_conservatively_credits_tail_class() {
    use std::fmt::Write as _;

    let project = tempfile::tempdir().expect("create project");
    let source_dir = project.path().join("src");
    std::fs::create_dir_all(&source_dir).expect("create source directory");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"direct-object-target-cap","main":"src/index.ts"}"#,
    )
    .expect("write package manifest");

    let mut source = String::new();
    for index in 0..DIRECT_OBJECT_TARGET_CAP {
        let _ = writeln!(source, "class Service{index} {{}}");
    }
    source.push_str("export class Tail { live(): void {} unused(): void {} }\n");
    source.push_str("const holder = {\n");
    for index in 0..DIRECT_OBJECT_TARGET_CAP {
        let _ = writeln!(source, "  service{index}: new Service{index}(),");
    }
    source.push_str("  tail: new Tail(),\n};\nholder.tail.live();\n");
    std::fs::write(source_dir.join("index.ts"), source).expect("write source");

    let config = create_config(project.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        !results
            .unused_class_members
            .iter()
            .any(|finding| finding.member.parent_name == "Tail"),
        "a class target discovered after the cap must receive whole-object credit, found: {:?}",
        results
            .unused_class_members
            .iter()
            .filter(|finding| finding.member.parent_name == "Tail")
            .collect::<Vec<_>>()
    );
}

#[test]
fn exported_instance_class_members_are_credited_to_class() {
    let root = fixture_path("exported-instance-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"Box.bump".to_string()),
        "Box.bump should be credited through exported instance usage, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"Box.current".to_string()),
        "Box.current getter/setter should be credited through exported instance usage, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"Box.unused".to_string()),
        "Box.unused should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn public_api_class_members_reexported_from_entry_points_are_not_reported() {
    let root = fixture_path("issue-643-public-api-class-members");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<(String, String, String)> = results
        .unused_class_members
        .iter()
        .map(|m| {
            let path = m
                .member
                .path
                .strip_prefix(&root)
                .unwrap_or(&m.member.path)
                .to_string_lossy()
                .replace('\\', "/");
            (
                path,
                m.member.parent_name.clone(),
                m.member.member_name.clone(),
            )
        })
        .collect();

    for public_member in [
        ("src/named-builder.ts", "NamedBuilder", "notNull"),
        ("src/named-builder.ts", "NamedBuilder", "default"),
        ("src/renamed-builder.ts", "RenamedBuilder", "columnType"),
        ("src/default-builder.ts", "DefaultBuilder", "select"),
        ("src/star-builder.ts", "StarBuilder", "publicApi"),
        ("src/subpath-builder.ts", "SubpathBuilder", "transaction"),
        ("src/gel-database.ts", "GelDatabase", "select"),
        ("src/gel-database.ts", "GelDatabase", "transaction"),
    ] {
        assert!(
            !unused_class_members.contains(&(
                public_member.0.to_string(),
                public_member.1.to_string(),
                public_member.2.to_string(),
            )),
            "entry-point public API class members should not be reported, found: {unused_class_members:?}"
        );
    }

    assert!(
        unused_class_members.contains(&(
            "src/internal.ts".to_string(),
            "InternalOnly".to_string(),
            "unused".to_string(),
        )),
        "reachable internal class members should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&(
            "src/internal.ts".to_string(),
            "InternalOnly".to_string(),
            "used".to_string(),
        )),
        "used internal class members should not be reported, found: {unused_class_members:?}"
    );

    let unused_enum_members: Vec<(String, String, String)> = results
        .unused_enum_members
        .iter()
        .map(|m| {
            let path = m
                .member
                .path
                .strip_prefix(&root)
                .unwrap_or(&m.member.path)
                .to_string_lossy()
                .replace('\\', "/");
            (
                path,
                m.member.parent_name.clone(),
                m.member.member_name.clone(),
            )
        })
        .collect();
    // The entry re-exports `PublicStatus`, so a consumer of the package can
    // read each of its members (issue #5261).
    assert!(
        !unused_enum_members
            .iter()
            .any(|(path, parent, _)| path == "src/status.ts" && parent == "PublicStatus"),
        "members of an enum that a public entry re-exports should not be reported, found: {unused_enum_members:?}"
    );
}

#[test]
fn cross_package_enum_class_members_credit_re_exported_origin() {
    let root = fixture_path("cross-package-enum-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_enum_member_names: Vec<&str> = results
        .unused_enum_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        !unused_enum_member_names.contains(&"Active"),
        "StatusCode.Active should be credited via cross-package access, found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Inactive"),
        "StatusCode.Inactive should be credited via cross-package access, found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Pending"),
        "StatusCode.Pending should be credited via cross-package access, found: {unused_enum_member_names:?}"
    );
    assert!(
        unused_enum_member_names.contains(&"Archived"),
        "StatusCode.Archived is genuinely unused and should still be flagged, found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"East"),
        "Direction.East should be credited via cross-package access, found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"West"),
        "Direction.West should be credited via cross-package access, found: {unused_enum_member_names:?}"
    );
    assert!(
        unused_enum_member_names.contains(&"North"),
        "Direction.North is genuinely unused, found: {unused_enum_member_names:?}"
    );
    assert!(
        unused_enum_member_names.contains(&"South"),
        "Direction.South is genuinely unused, found: {unused_enum_member_names:?}"
    );

    let unused_class_member_names: Vec<&str> = results
        .unused_class_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        !unused_class_member_names.contains(&"toUpper"),
        "StringUtils.toUpper should be credited via cross-package access, found: {unused_class_member_names:?}"
    );
    assert!(
        unused_class_member_names.contains(&"toLower"),
        "StringUtils.toLower is genuinely unused, found: {unused_class_member_names:?}"
    );
    assert!(
        unused_class_member_names.contains(&"reverse"),
        "StringUtils.reverse is genuinely unused, found: {unused_class_member_names:?}"
    );
}

#[test]
fn injected_dependency_object_credits_class_member_usage() {
    let root = fixture_path("injected-dependency-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|m| (m.member.parent_name.as_str(), m.member.member_name.as_str()))
        .collect();

    assert!(
        !unused_class_members.contains(&("FooClass", "foo")),
        "FooClass.foo should be credited through this.deps.foo.foo(), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&("FooClass", "unused")),
        "the fixture should still report genuinely unused members, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_fixture_pom_methods_are_credited_from_tests() {
    let root = fixture_path("playwright-pom-fixtures");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"AdminPage.assertGreeting".to_string()),
        "AdminPage.assertGreeting should be credited through the typed Playwright fixture, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"UserPage.assertGreeting".to_string()),
        "UserPage.assertGreeting should be credited through the typed Playwright fixture, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"AdminPage.unusedAdminOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"UserPage.unusedUserOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_nested_fixture_pom_methods_are_credited_from_tests() {
    let root = fixture_path("playwright-pom-fixtures-nested");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"AdminPage.assertGreeting".to_string()),
        "AdminPage.assertGreeting should be credited through nested-fixture chained access (pages.adminPage.assertGreeting), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"UserPage.assertGreeting".to_string()),
        "UserPage.assertGreeting should be credited through nested-fixture destructuring ({{ pages: {{ userPage }} }}), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"AdminPage.unusedAdminOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"UserPage.unusedUserOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_indexed_access_getter_fixture_credits_target_class_members() {
    // Issue #2070: a fixture typed `Factory["getter"]` (indexed access over a
    // class getter) must credit members called on it against the getter's
    // return-type class.
    let root = fixture_path("issue-2070-playwright-indexed-access-getter");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"TaskAsserter.hasTaskForReference".to_string()),
        "TaskAsserter.hasTaskForReference should be credited through the indexed-access fixture type, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"TaskAsserter.unusedAsserterOnly".to_string()),
        "genuinely unused members on the same class should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_helper_function_fixture_pom_methods_are_credited() {
    let root = fixture_path("issue-491-playwright-fixture-helper-function");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"LoginActions.openLogin".to_string()),
        "LoginActions.openLogin should be credited through the helper-function fixture (appTest()()), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"AdminActions.openAdmin".to_string()),
        "AdminActions.openAdmin should be credited through nested destructuring on the helper-function fixture, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"LoginActions.unusedLoginOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"AdminActions.unusedAdminOnly".to_string()),
        "genuinely unused POM methods should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_factory_wrapping_fixture_const_credits_pom_methods() {
    // Issue #1791: a helper exported as a function that wraps a LOCAL
    // `base.extend<T>({...})` fixture const via `<const>.extend({})` (no type
    // argument), called as `ordersTest()(...)`. The helper must inherit the
    // const's fixture bindings so POM methods used only through it are credited.
    let root = fixture_path("issue-1791-playwright-factory-wraps-fixture-const");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"OrdersPage.placeOrder".to_string()),
        "OrdersPage.placeOrder should be credited through the function-wrapped fixture (ordersTest()()), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"OrdersPage.cancelOrder".to_string()),
        "OrdersPage.cancelOrder should be credited through the function-wrapped fixture (ordersTest()()), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"OrdersPage.unusedOrderOnly".to_string()),
        "a genuinely unused POM method on the same class should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_mergetests_wrapping_helper_credits_pom_methods() {
    // Issue #1795: a helper exported as a function returning `mergeTests(...)` of
    // two function-wrapped fixtures whose bases are IMPORTED consts, called as
    // `checkoutTest()(...)`. The chain checkoutTest -> billingTest/ordersUiTest
    // -> billingBaseFixture/ordersBaseFixture must credit the POM methods used
    // only through it. Also pins the const-form mergeTests call-arg variant
    // (fix b) and the imported `.extend` wrap consumed directly (fix a2).
    let root = fixture_path("issue-1795-playwright-mergetests-helper");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    // Main repro: mergeTests-in-helper (fix a) + local-var return (fix c) +
    // imported base `.extend` alias fact (fix a2), consumed as checkoutTest()().
    assert!(
        !unused_class_members.contains(&"OrdersPage.placeOrder".to_string()),
        "OrdersPage.placeOrder should be credited through checkoutTest()() (mergeTests helper), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"OrdersPage.cancelOrder".to_string()),
        "OrdersPage.cancelOrder should be credited through checkoutTest()() (mergeTests helper), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"BillingPage.openInvoice".to_string()),
        "BillingPage.openInvoice should be credited through checkoutTest()() (mergeTests helper), found: {unused_class_members:?}"
    );

    // Fix b: `const promoMerged = mergeTests(promoTest())` (call-expression arg),
    // consumed directly as `promoMerged(title, cb)`.
    assert!(
        !unused_class_members.contains(&"PromoPage.applyPromo".to_string()),
        "PromoPage.applyPromo should be credited through the const-form mergeTests call-arg wrapper (fix b), found: {unused_class_members:?}"
    );

    // Fix a2: a helper wrapping an IMPORTED base const via `.extend({})`,
    // consumed directly as `shippingTest()(title, cb)` (no mergeTests).
    assert!(
        !unused_class_members.contains(&"ShippingPage.trackShipment".to_string()),
        "ShippingPage.trackShipment should be credited through the imported `.extend` wrap consumed directly (fix a2), found: {unused_class_members:?}"
    );

    // Positive controls: POM methods reached by NO fixture path must still report.
    for genuinely_unused in [
        "OrdersPage.unusedOrderOnly",
        "BillingPage.unusedBillingOnly",
        "PromoPage.unusedPromoOnly",
        "ShippingPage.unusedShippingOnly",
    ] {
        assert!(
            unused_class_members.contains(&genuinely_unused.to_string()),
            "genuinely unused POM method {genuinely_unused} should still be reported, found: {unused_class_members:?}"
        );
    }
}

#[test]
fn playwright_helper_function_with_local_setup_fixture_pom_methods_are_credited() {
    let root = fixture_path("issue-586-playwright-helper-local-setup");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"SidebarActionsLocal.openPatientsWithLocal".to_string()),
        "SidebarActionsLocal.openPatientsWithLocal should be credited through a helper that has local setup before returning base.extend, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"SidebarActionsDirect.openPatientsDirect".to_string()),
        "SidebarActionsDirect.openPatientsDirect should remain credited through the direct-return control helper, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"SidebarActionsLocal.unusedLocalOnly".to_string()),
        "genuinely unused local POM methods should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"SidebarActionsDirect.unusedDirectOnly".to_string()),
        "genuinely unused direct POM methods should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_fixture_teardown_credits_factory_getter_member_usage() {
    let root = fixture_path("issue-386-playwright-fixture-teardown");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"ProcessEventsService.queryEventsForProcessId".to_string()),
        "ProcessEventsService.queryEventsForProcessId should be credited through a Playwright fixture teardown factory getter, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"ProcessEventsService.unusedServiceMethod".to_string()),
        "genuinely unused service methods should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members
            .iter()
            .any(|member| member.starts_with("AuditService.")),
        "Object.keys(factory.auditService) should credit the whole target service through the typed getter chain, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_fixture_getter_chain_credits_nested_fixture_methods() {
    let root = fixture_path("issue-1190-playwright-fixture-getter-chain");
    let config = create_config_with_ignore_decorators(root, vec!["@step".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"MessageChecks.hasExpectedRecord".to_string()),
        "MessageChecks.hasExpectedRecord should be credited through app.assert.messageChecks.hasExpectedRecord(), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasMessageForRecordId".to_string()),
        "MessageChecks.hasMessageForRecordId should be credited through app.assert.messageChecks.hasMessageForRecordId(), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"MessageChecks.unusedCheck".to_string()),
        "a decorated but genuinely unused MessageChecks method should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_chained_merge_tests_extend_credits_pom_methods() {
    // Issue #3462: `mergeTests(appTest).extend(...)` with the `mergeTests` call
    // as the direct receiver of `.extend`, an aliased `merge(...).extend<T>`, a
    // helper that returns the chain, `.extend<T>` on a local merged const, and
    // a chain of two `.extend<T>` calls on one `mergeTests(...)` call.
    let root = fixture_path("issue-3462-playwright-mergetests-chained-extend");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused_class_members.sort();

    assert_eq!(
        unused_class_members,
        vec![
            "AuditPage.unusedAuditAction".to_string(),
            "ChartPage.unusedChartAction".to_string(),
            "DashboardPage.legacyAction".to_string(),
            "ExportPage.unusedExportAction".to_string(),
            "ReportsPage.unusedReportAction".to_string(),
            "SettingsPage.unusedSettingsAction".to_string(),
        ],
        "only the genuinely unused POM methods should be reported"
    );
}

#[test]
fn playwright_extend_of_imported_test_credits_pom_methods() {
    // `bTest = appTest.extend<{ b: BPage }>({})` where `appTest` is imported:
    // a typed base, an untyped `base.extend({})` base, a two-file chain, a
    // same-file chain, a re-exported base, and a helper that returns the
    // extend. An imported non-Playwright `framework.extend<T>()` must credit
    // nothing.
    let root = fixture_path("playwright-imported-base-extend");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused_class_members.sort();

    assert_eq!(
        unused_class_members,
        vec![
            "AppPage.unusedAppAction".to_string(),
            "BPage.unusedBAction".to_string(),
            "CPage.unusedCAction".to_string(),
            "DPage.unusedDAction".to_string(),
            "EPage.unusedEAction".to_string(),
            "FPage.unusedFAction".to_string(),
            "GPage.unusedGAction".to_string(),
            "HelperPage.unusedHelperAction".to_string(),
            "OtherPage.openOther".to_string(),
            "OtherPage.unusedOtherAction".to_string(),
        ],
        "only the genuinely unused POM methods should be reported"
    );
}

#[test]
fn playwright_test_subpath_import_credits_pom_methods() {
    // The `playwright` package exports the test runner at `playwright/test`.
    // A `mergeTests(...).extend<T>` chain and a raw `test.extend<T>` from that
    // source must credit fixture methods the same as `@playwright/test`.
    let root = fixture_path("playwright-test-subpath-import");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused_class_members.sort();

    assert_eq!(
        unused_class_members,
        vec![
            "AdminPage.unusedAdminAction".to_string(),
            "ReportsPage.unusedReportAction".to_string(),
        ],
        "only the genuinely unused POM methods should be reported"
    );
}

#[test]
fn playwright_wrapper_fixtures_credit_nested_fixture_methods() {
    let root = fixture_path("issue-1210-playwright-wrapper-fixtures");
    let config = create_config_with_ignore_decorators(root, vec!["@step".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"MessageChecks.hasExpectedRecord".to_string()),
        "MessageChecks.hasExpectedRecord should remain credited through the direct fixture, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasMessageForRecordId".to_string()),
        "MessageChecks.hasMessageForRecordId should remain credited through the direct fixture, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasMergedRecord".to_string()),
        "MessageChecks.hasMergedRecord should be credited through mergeTests, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasMergedMessageForRecordId".to_string()),
        "MessageChecks.hasMergedMessageForRecordId should be credited through aliased mergeTests, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasExtendedRecord".to_string()),
        "MessageChecks.hasExtendedRecord should be credited through wrapper .extend, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasExtendedMessageForRecordId".to_string()),
        "MessageChecks.hasExtendedMessageForRecordId should be credited through wrapper .extend, found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"MessageChecks.hasExtendedMergedRecord".to_string()),
        "MessageChecks.hasExtendedMergedRecord should be credited through transitive wrapper aliases, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"MessageChecks.isActuallyUnused".to_string()),
        "the first genuinely unused decorated control should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"MessageChecks.isActuallyUnusedExtended".to_string()),
        "the second genuinely unused decorated control should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn playwright_branch_selected_fixture_aliases_are_credited() {
    let root = fixture_path("issue-1270-playwright-fixture-branch-aliases");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    for credited in [
        "SingleReader.directControl",
        "SingleReader.ternarySelected",
        "SingleReader.ifElseSelected",
        "SingleReader.switchSelected",
        "MergedReader.directControl",
        "MergedReader.ternarySelected",
        "MergedReader.ifElseSelected",
        "MergedReader.switchSelected",
        "MergedReader.ifElseDirect",
        "MergedReader.switchDirect",
    ] {
        assert!(
            !unused_class_members.contains(&credited.to_string()),
            "{credited} should be credited through Playwright fixture aliases, found: {unused_class_members:?}"
        );
    }

    assert!(
        unused_class_members.contains(&"SingleReader.unusedSingle".to_string()),
        "the single-fixture unused control should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"MergedReader.unusedMerged".to_string()),
        "the merged-fixture unused control should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn fluent_builder_chain_credits_intermediate_setters() {
    let root = fixture_path("issue-387-fluent-builder");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    for credited in [
        "EventBuilder.setEventVersion",
        "EventBuilder.setProcessId",
        "EventBuilder.setSubject",
        "EventBuilder.build",
    ] {
        assert!(
            !unused_class_members.contains(&credited.to_string()),
            "{credited} is reached through a fluent-builder chain off `EventBuilder.createWithDefaults()` / `EventBuilder.create()`, should be credited (issue #387), found: {unused_class_members:?}"
        );
    }
    assert!(
        unused_class_members.contains(&"EventBuilder.setUnused".to_string()),
        "genuinely unused fluent setters should still be reported, found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"EventBuilder.fakeFromNonFactory".to_string()),
        "fluent-chain credit must not piggy-back on a non-factory root method, found: {unused_class_members:?}"
    );
}

#[test]
fn long_new_rooted_fluent_chain_credits_every_step() {
    // The chain has more steps than the receiver-name cap of 64 links.
    const STEPS: usize = 70;
    let root = fixture_path("long-fluent-builder-chain");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert_eq!(
        unused_class_members,
        vec!["Builder.unusedStep".to_string()],
        "every one of the {STEPS} chained steps must be credited"
    );
}

#[test]
fn generic_constrained_param_credits_base_class_member() {
    let root = fixture_path("issue-388-generic-constraint");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"BaseClient.fetchLatest".to_string()),
        "BaseClient.fetchLatest is called via a generic-constrained `this.client`, should be credited (issue #388), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"BaseClient.unusedBaseMethod".to_string()),
        "genuinely unused base methods should still be reported, found: {unused_class_members:?}"
    );
}

#[test]
fn angular_inject_fields_credit_service_member_usage() {
    let root = fixture_path("angular-inject-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_class_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_class_members.contains(&"InnerService.aaa".to_string()),
        "InnerService.aaa should be credited through this.inner.aaa where inner = inject(InnerService), found: {unused_class_members:?}"
    );
    assert!(
        !unused_class_members.contains(&"InnerService.bbb".to_string()),
        "InnerService.bbb should be credited through this.inner.bbb where inner = inject(InnerService), found: {unused_class_members:?}"
    );
    assert!(
        unused_class_members.contains(&"InnerService.ccc".to_string()),
        "InnerService.ccc should still be reported as genuinely unused, found: {unused_class_members:?}"
    );
}

#[test]
fn enum_whole_object_uses_no_false_positives() {
    let root = fixture_path("enum-whole-object");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_enum_member_names: Vec<&str> = results
        .unused_enum_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        !unused_enum_member_names.contains(&"Active"),
        "Active should not be unused (Object.values), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Inactive"),
        "Inactive should not be unused (Object.values), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Pending"),
        "Pending should not be unused (Object.values), found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"Up"),
        "Up should not be unused (Object.keys), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Down"),
        "Down should not be unused (Object.keys), found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"Red"),
        "Red should not be unused (for..in), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Green"),
        "Green should not be unused (for..in), found: {unused_enum_member_names:?}"
    );

    assert!(
        unused_enum_member_names.contains(&"Low"),
        "Low should be unused (only High accessed via computed), found: {unused_enum_member_names:?}"
    );
    assert!(
        unused_enum_member_names.contains(&"Medium"),
        "Medium should be unused (only High accessed via computed), found: {unused_enum_member_names:?}"
    );
}

#[test]
fn enum_type_level_usage_no_false_positives() {
    let root = fixture_path("enum-type-level");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_enum_member_names: Vec<&str> = results
        .unused_enum_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();

    assert!(
        !unused_enum_member_names.contains(&"xs"),
        "xs should not be unused (mapped type constraint), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"xxl"),
        "xxl should not be unused (mapped type constraint), found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"Active"),
        "Active should not be unused (type qualified name), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Inactive"),
        "Inactive should not be unused (runtime access), found: {unused_enum_member_names:?}"
    );

    assert!(
        unused_enum_member_names.contains(&"Pending"),
        "Pending should be unused (no type-level or runtime access), found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"Red"),
        "Red should not be unused (Record<Color, T>), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Blue"),
        "Blue should not be unused (Record<Color, T>), found: {unused_enum_member_names:?}"
    );

    assert!(
        !unused_enum_member_names.contains(&"Up"),
        "Up should not be unused (keyof typeof in mapped type), found: {unused_enum_member_names:?}"
    );
    assert!(
        !unused_enum_member_names.contains(&"Right"),
        "Right should not be unused (keyof typeof in mapped type), found: {unused_enum_member_names:?}"
    );
}

#[test]
fn typed_binding_through_nullable_unions_credits_class_methods() {
    let root = fixture_path("typed-binding-wrappers");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused.contains(&"Aggregate.rename".to_string()),
        "Aggregate.rename should be credited through `Aggregate | undefined`, found unused: {unused:?}"
    );

    assert!(
        unused.contains(&"Aggregate.archive".to_string()),
        "Aggregate.archive should not be credited through `Promise<Aggregate>`, found unused: {unused:?}"
    );

    assert!(
        unused.contains(&"Aggregate.unusedMethod".to_string()),
        "Aggregate.unusedMethod should still be flagged as unused, found unused: {unused:?}"
    );
}

#[test]
fn ignore_decorators_unlocks_only_listed_decorators() {
    let root = fixture_path("ignore-decorators-mixed");
    let config = create_config_with_ignore_decorators(root, vec!["@step".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        unused.contains(&"Demo.decoratedOnly".to_string()),
        "decoratedOnly carries only @step and should be reported, found: {unused:?}"
    );
    assert!(
        unused.contains(&"Demo.plainUnused".to_string()),
        "plainUnused has no decorators and should be reported, found: {unused:?}"
    );
    assert!(
        !unused.contains(&"Demo.mixed".to_string()),
        "mixed carries a non-ignored @Inject and must stay skipped, found: {unused:?}"
    );
    assert!(
        !unused.contains(&"Demo.frameworkOnly".to_string()),
        "frameworkOnly carries only the non-ignored @Inject and must stay skipped, found: {unused:?}"
    );
    assert!(
        !unused.contains(&"Demo.actuallyUsed".to_string()),
        "actuallyUsed is called from entry and must not be reported, found: {unused:?}"
    );
}

#[test]
fn ignore_decorators_dotted_entry_matches_exact_path() {
    let root = fixture_path("ignore-decorators-namespaced");
    let config = create_config_with_ignore_decorators(root, vec!["decorators.log".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        unused.contains(&"Demo.loggedMethod".to_string()),
        "loggedMethod's @decorators.log matches the dotted entry and the method should be reported, found: {unused:?}"
    );
    assert!(
        !unused.contains(&"Demo.auditedMethod".to_string()),
        "auditedMethod's @decorators.audit is not in the ignore list and must stay skipped, found: {unused:?}"
    );
    assert!(
        unused.contains(&"Demo.plainMethod".to_string()),
        "plainMethod has no decorators and should be reported, found: {unused:?}"
    );
}

#[test]
fn ignore_decorators_bare_entry_collapses_namespace() {
    let root = fixture_path("ignore-decorators-namespaced");
    let config = create_config_with_ignore_decorators(root, vec!["decorators".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        unused.contains(&"Demo.loggedMethod".to_string()),
        "loggedMethod's @decorators.log should match bare entry 'decorators', found: {unused:?}"
    );
    assert!(
        unused.contains(&"Demo.auditedMethod".to_string()),
        "auditedMethod's @decorators.audit should match bare entry 'decorators', found: {unused:?}"
    );
}

#[test]
fn ignore_decorators_applies_to_declaring_class_only() {
    let root = fixture_path("ignore-decorators-inheritance");
    let config = create_config_with_ignore_decorators(root, vec!["@step".to_string()]);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        unused.contains(&"Page.run".to_string()),
        "Page.run carries only @step and should be reported on the declaring class, found: {unused:?}"
    );
    let admin_findings: Vec<&String> = unused
        .iter()
        .filter(|entry| entry.starts_with("AdminPage."))
        .collect();
    assert!(
        admin_findings.is_empty(),
        "AdminPage has no own members; no findings should be attributed to it, found: {admin_findings:?}"
    );
}

#[test]
fn nullish_fallback_and_nullable_ternary_inits_credit_class_members() {
    let config = create_config(fixture_path("fallback-init-class-members"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<(&str, &str)> = results
        .unused_class_members
        .iter()
        .map(|item| {
            (
                item.member.parent_name.as_str(),
                item.member.member_name.as_str(),
            )
        })
        .collect();
    unused.sort_unstable();
    assert_eq!(
        unused,
        [
            ("Cache", "unused"),
            ("Link", "unused"),
            ("Pool", "unused"),
            ("Queue", "unused"),
        ]
    );
}

#[test]
fn map_value_type_credits_class_members_read_through_get() {
    let root = fixture_path("map-value-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();

    assert_eq!(
        unused,
        vec![
            "Entry.unused".to_string(),
            "Item.unused".to_string(),
            "Session.unused".to_string(),
            "Slot.unused".to_string(),
        ],
        "a member called on a Map value must credit the value class"
    );
}

#[test]
fn map_iteration_credits_values_without_crediting_keys_or_other_receivers() {
    let root = fixture_path("map-iteration-class-members");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        [
            "Item.catchOnly",
            "Item.forInOnly",
            "Item.keyOnly",
            "Item.namespaceRestOnly",
            "Item.never",
            "Item.restOnly",
            "Item.unknownOnly",
            "Item.unsupportedOnly",
        ],
        "Map iteration must bind the value position within its lexical scope"
    );
}

#[test]
fn declare_and_abstract_class_declaration_slots_are_not_unused_class_members() {
    let project = tempfile::tempdir().expect("create project");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"decl-abstract-test","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    std::fs::write(
        project.path().join("src/h3.ts"),
        r"
export declare class H3Core {
  handler: string;
  post(path: string): this;
}
export declare class H3 extends H3Core {
  get(path: string): this;
}
",
    )
    .expect("write src/h3.ts");
    std::fs::write(
        project.path().join("src/h3-dts.d.ts"),
        r"
export class H3DtsCore {
  handler: string;
  post(path: string): this;
}
export class H3Dts extends H3DtsCore {
  get(path: string): this;
}
",
    )
    .expect("write src/h3-dts.d.ts");
    std::fs::write(
        project.path().join("src/universal.ts"),
        r"
export abstract class UniversalRequest {
  abstract url: string;
  abstract clone(): this;
  abstract execute(): void;
  unusedConcreteProp: number = 1;
  unusedConcreteMethod(): number {
    return 42;
  }
}
",
    )
    .expect("write src/universal.ts");
    std::fs::write(
        project.path().join("src/indexed.ts"),
        r"
export class ConcreteHost {
  handler(): void {}
  unusedMethod(): void {}
}
",
    )
    .expect("write src/indexed.ts");
    std::fs::write(
        project.path().join("src/index.ts"),
        r"
import { H3, H3Core } from './h3';
import type { H3Dts, H3DtsCore } from './h3-dts';
import { UniversalRequest } from './universal';
import { ConcreteHost } from './indexed';

export type Hook = ConcreteHost['handler'];
export type UsedTypes = [H3Core, H3, H3DtsCore, H3Dts, UniversalRequest];
export function keep(): [typeof H3Core, typeof H3, typeof UniversalRequest, typeof ConcreteHost] {
  return [H3Core, H3, UniversalRequest, ConcreteHost];
}
",
    )
    .expect("write src/index.ts");

    let config = create_config(project.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        vec![
            "ConcreteHost.unusedMethod".to_string(),
            "UniversalRequest.unusedConcreteMethod".to_string(),
            "UniversalRequest.unusedConcreteProp".to_string(),
        ],
        "declare class and abstract slots must be exempt while concrete unused members stay flagged"
    );
}

#[test]
fn namespace_factory_calls_credit_returned_class_members_and_ignore_plain_objects() {
    let project = tempfile::tempdir().expect("create project");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"ns-factory-test","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    std::fs::write(
        project.path().join("src/zod.ts"),
        r"
export class ZodString {
  email(): this { return this; }
  min(): this { return this; }
  fromLocal(): this { return this; }
  unused(): this { return this; }
}
export function string(): ZodString {
  return new ZodString();
}
export class PlainTarget {
  email(): this { return this; }
}
export function other(): PlainTarget {
  return new PlainTarget();
}
",
    )
    .expect("write src/zod.ts");
    std::fs::write(
        project.path().join("src/barrel.ts"),
        r"export { string, ZodString } from './zod';
",
    )
    .expect("write src/barrel.ts");
    std::fs::write(
        project.path().join("src/index.ts"),
        r"
import * as z from './zod';
import * as zb from './barrel';

export function run() {
  z.string().email();
  zb.string().min();
  const s = z.string();
  s.fromLocal();
  const obj = { string: () => ({ email() {} }) };
  obj.string().email();
  return [z.ZodString, z.other];
}
",
    )
    .expect("write src/index.ts");

    let config = create_config(project.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        vec![
            "PlainTarget.email".to_string(),
            "ZodString.unused".to_string(),
        ],
        "namespace factory calls must credit returned class members directly and through barrels without crediting unrelated plain object methods"
    );
}

fn run_temp_unused_class_members(files: &[(&str, &str)]) -> Vec<String> {
    let project = tempfile::tempdir().expect("create project");
    std::fs::write(
        project.path().join("package.json"),
        r#"{"name":"static-this-scope-test","private":true,"main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::create_dir_all(project.path().join("src")).expect("create src");
    for (relative_path, content) in files {
        std::fs::write(project.path().join(relative_path), content).expect("write fixture file");
    }
    let mut config = create_config(project.path().to_path_buf());
    config.rules.unused_class_members = fallow_config::Severity::Error;
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    unused
}

/// Issue #7995: static `this` reads do not credit same-named instance member
/// types, while static getters, static arrays, and static methods still credit
/// their declared types even when an instance member shares the same name.
#[test]
fn static_this_scopes_instance_members_and_preserves_static_getters() {
    let unused = run_temp_unused_class_members(&[
        (
            "src/repos.ts",
            r"
export class InstanceOnlyRepo { save() {} wholeOnly() {} }
export class InstanceArrayRepo { save() {} }
export class InstanceParamRepo { save() {} }
export class NamedGetterRepo { save() {} unused() {} }
export class DefaultGetterRepo { save() {} unused() {} }
export class ShadowedInstanceRepo { save() {} wholeOnly() {} }
export class StaticOverInstanceRepo { save() {} wholeOnly() {} }
export class PrivateStaticRepo { save() {} unused() {} }
export class StaticArrayRepo { save() {} fromGetter() {} unused() {} }
export class StaticMethodRepo { direct() {} viaAlias() {} unused() {} }
",
        ),
        (
            "src/default-service.ts",
            r"
import { DefaultGetterRepo } from './repos';
export default class {
  static get repo(): DefaultGetterRepo { return null!; }
  static run() { this.repo.save(); }
}
",
        ),
        (
            "src/index.ts",
            r"
import DefaultService from './default-service';
import {
  InstanceArrayRepo, InstanceOnlyRepo, InstanceParamRepo, NamedGetterRepo,
  PrivateStaticRepo, ShadowedInstanceRepo, StaticArrayRepo, StaticMethodRepo,
  StaticOverInstanceRepo,
} from './repos';

export class Issue7995Service {
  repo: InstanceOnlyRepo = null!;
  repos: InstanceArrayRepo[] = [];
  constructor(public paramRepo: InstanceParamRepo) {}
  static get repo() { return { save() {} }; }
  static get repos() { return [{ save() {} }]; }
  static get paramRepo() { return { save() {} }; }
  static run() {
    this.repo.save();
    Object.keys(this.repo);
    this.repos[0].save();
    this.paramRepo.save();
  }
}

export class NamedStaticGetterService {
  static get repo(): NamedGetterRepo { return null!; }
  static get #priv(): PrivateStaticRepo { return null!; }
  static run() { this.repo.save(); this.#priv.save(); }
}

export class BothStaticAndInstanceService {
  repo: ShadowedInstanceRepo = null!;
  repos: ShadowedInstanceRepo[] = [];
  get getterRepos() { return BothStaticAndInstanceService.getterRepos; }
  getRepo(): ShadowedInstanceRepo { return null!; }
  static get repo(): StaticOverInstanceRepo { return null!; }
  static repos: StaticArrayRepo[] = [];
  static get getterRepos(): StaticArrayRepo[] { return []; }
  static getRepo(): StaticMethodRepo { return null!; }
  static run() {
    this.repo.save();
    Object.keys(this.repo);
    this.repos[0].save();
    this.getterRepos[0].fromGetter();
    this.getRepo().direct();
    const r = this.getRepo();
    r.viaAlias();
  }
}

export function boot() {
  Issue7995Service.run();
  NamedStaticGetterService.run();
  BothStaticAndInstanceService.run();
  DefaultService.run();
}
",
        ),
    ]);
    assert_eq!(
        unused,
        vec![
            "DefaultGetterRepo.unused",
            "InstanceArrayRepo.save",
            "InstanceOnlyRepo.save",
            "InstanceOnlyRepo.wholeOnly",
            "InstanceParamRepo.save",
            "NamedGetterRepo.unused",
            "PrivateStaticRepo.unused",
            "ShadowedInstanceRepo.save",
            "ShadowedInstanceRepo.wholeOnly",
            "StaticArrayRepo.unused",
            "StaticMethodRepo.unused",
        ],
        "static `this` must not credit same-named instance member types while keeping static getters, arrays, and methods credited"
    );
}

/// Static `this` reads of inherited static fields, getters, and methods credit
/// their declared types in exported subclasses, unexported subclasses,
/// whole-object calls, static blocks, and subclasses that declare a same-named
/// instance member.
#[test]
fn static_this_preserves_inherited_static_member_credits() {
    let unused = run_temp_unused_class_members(&[
        (
            "src/repos.ts",
            r"
export class InheritedFieldRepo { save() {} shadowedRead() {} unused() {} }
export class InheritedWholeRepo { wholeOnly() {} }
export class InheritedGetterRepo { save() {} shadowedRead() {} unused() {} }
export class InheritedBlockRepo { init() {} unused() {} }
export class InheritedMethodRepo { direct() {} viaAlias() {} unused() {} }
export class LocalSubRepo { save() {} unused() {} }
export class SubInstanceOtherRepo { shadowedRead() {} }
",
        ),
        (
            "src/base.ts",
            r"
import {
  InheritedBlockRepo, InheritedFieldRepo, InheritedGetterRepo,
  InheritedMethodRepo, InheritedWholeRepo, LocalSubRepo,
} from './repos';

export class BaseService {
  static repo: InheritedFieldRepo = null!;
  static wholeRepo: InheritedWholeRepo = null!;
  static blockRepo: InheritedBlockRepo = null!;
  static localRepo: LocalSubRepo = null!;
  static get getterRepo(): InheritedGetterRepo { return null!; }
  getMethodRepo(): InheritedMethodRepo { return null!; }
  static getMethodRepo(): InheritedMethodRepo { return null!; }
}
",
        ),
        (
            "src/index.ts",
            r"
import { BaseService } from './base';
import { SubInstanceOtherRepo } from './repos';

export class ExportedSubService extends BaseService {
  static run() {
    this.repo.save();
    this.getterRepo.save();
    this.getMethodRepo().direct();
    const m = this.getMethodRepo();
    m.viaAlias();
  }
  static { this.blockRepo.init(); }
}

export class ShadowedInstanceSubService extends BaseService {
  repo: SubInstanceOtherRepo = null!;
  constructor(public wholeRepo: string) { super(); }
  get getterRepo() { return ShadowedInstanceSubService.getterRepo; }
  static run() {
    this.repo.shadowedRead();
    Object.keys(this.wholeRepo);
    this.getterRepo.shadowedRead();
  }
}

class LocalSubService extends BaseService {
  static run() { this.localRepo.save(); }
}

export function boot() {
  ExportedSubService.run();
  ShadowedInstanceSubService.run();
  LocalSubService.run();
  return BaseService;
}
",
        ),
    ]);
    assert_eq!(
        unused,
        vec![
            "InheritedBlockRepo.unused",
            "InheritedFieldRepo.unused",
            "InheritedGetterRepo.unused",
            "InheritedMethodRepo.unused",
            "LocalSubRepo.unused",
            "SubInstanceOtherRepo.shadowedRead",
        ],
        "inherited static fields, getters, and methods must remain credited through static `this`"
    );
}

/// Static `this` reads through an unexported same-file base class (directly or
/// across multiple unexported local bases) keep their credits when the subclass
/// declares a same-named instance member, without crediting the instance type.
#[test]
fn static_this_preserves_unexported_local_base_credits_under_instance_shadowing() {
    let unused = run_temp_unused_class_members(&[
        (
            "src/repos.ts",
            r"
export class LocalBaseRepo { save() {} viaMid() {} viaArray() {} viaChain() {} unused() {} }
export class LocalBaseWhole { wholeOnly() {} }
export class Holder { repo: LocalBaseRepo = null!; }
export class ShadowedOther { save() {} viaMid() {} viaArray() {} }
",
        ),
        (
            "src/index.ts",
            r"
import { Holder, LocalBaseRepo, LocalBaseWhole, ShadowedOther } from './repos';

class LocalBase {
  static repo: LocalBaseRepo = null!;
  static get getterRepo(): LocalBaseRepo { return null!; }
  static repos: LocalBaseRepo[] = [];
  static holder: Holder = null!;
  static wholeRepo: LocalBaseWhole = null!;
}

class LocalMid extends LocalBase {}

export class DirectSub extends LocalBase {
  get repo() { return DirectSub.repo; }
  repos: ShadowedOther[] = [];
  holder = 1;
  constructor(public wholeRepo: string) { super(); }
  static run() {
    this.repo.save();
    this.repos[0].viaArray();
    this.holder.repo.viaChain();
    Object.keys(this.wholeRepo);
  }
}

export class DeepSub extends LocalMid {
  getterRepo: ShadowedOther = null!;
  static run() {
    this.getterRepo.viaMid();
  }
}

export function boot() {
  DirectSub.run();
  DeepSub.run();
}
",
        ),
    ]);
    assert_eq!(
        unused,
        vec![
            "LocalBaseRepo.unused",
            "ShadowedOther.save",
            "ShadowedOther.viaArray",
            "ShadowedOther.viaMid",
        ],
        "unexported local base static bindings must remain credited when subclasses declare same-named instance members"
    );
}
