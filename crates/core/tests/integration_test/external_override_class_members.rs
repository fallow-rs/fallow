use crate::common::{create_config, fixture_path};

/// Code outside the project calls an `override` member of a class whose base
/// comes from a package or is a global constructor, and the runtime reads the
/// `Error` protocol members of a native error subclass. Other members keep
/// reporting. An `override` of a project base, of a mixin call over a project
/// class, of an unresolved import or of a local class with a global name gets
/// no credit.
#[test]
fn external_override_members_are_credited() {
    let root = fixture_path("external-override-class-members");
    let results = crate::run(&create_config(root)).expect("analysis should succeed");

    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    for used in [
        "PortContainer.defaultPort",
        "PortContainer.onStop",
        "ChildContainer.onStop",
        "NotFound.message",
        // An object spread in the call arguments is still data.
        "SpreadNotFound.message",
        // A module `const` with an object literal initializer is data too.
        "NamedFieldsNotFound.message",
        "Failure.toString",
        "PlainFailure.message",
        "LooseFailure.toString",
        "LooseFailure.cause",
        "RenamedContainer.onStop",
        "default.onStart",
    ] {
        assert!(
            !unused_members.contains(&used.to_string()),
            "{used} overrides an external contract: {unused_members:?}"
        );
    }
    for unused in [
        "PortContainer.ownHelper",
        "ChildContainer.childHelper",
        "NotFound.unusedHelper",
        "SpreadNotFound.spreadHelper",
        "NamedFieldsNotFound.namedFieldsHelper",
        "PlainFailure.unusedHelper",
        "LocalChild.run",
        "Mixed.run",
        "MixedMember.run",
        "MixedArray.run",
        "MixedAlias.run",
        // The base of `ProjectLeaf` is a project class that does not declare
        // `onStop`. Only a direct external base gives the credit.
        "ProjectLeaf.onStop",
        "ProjectMid.midHelper",
        "FromMissing.run",
        "LocalEvent.fire",
        "RenamedContainer.innerHelper",
        "default.defaultHelper",
    ] {
        assert!(
            unused_members.contains(&unused.to_string()),
            "{unused} is outside an external contract: {unused_members:?}"
        );
    }
}

/// An interface or a base class of an installed package requires members that
/// only code in the package calls (issue #7231). The declaration file gives
/// their names, so a member of the class alone keeps reporting. An interface
/// that is not readable leaves no certain instance member.
#[test]
fn members_that_a_package_type_requires_are_credited() {
    let directory = tempfile::tempdir().expect("project");
    let root = directory.path();
    for (path, content) in [
        (
            "package.json",
            r#"{"name":"app","main":"src/index.ts","dependencies":{"ext":"1","gone":"1"}}"#,
        ),
        (
            "node_modules/ext/package.json",
            r#"{"name":"ext","exports":{".":{"types":"./types/index.d.ts"}}}"#,
        ),
        (
            "node_modules/ext/types/index.d.ts",
            "export { Router } from './router.js';
             export declare abstract class Base { hook(): void }
             interface Wide { kept(): void; dropped(): void }
             export type Narrow = Pick<Wide, 'kept'>;",
        ),
        (
            "node_modules/ext/types/router.d.ts",
            "interface Named { name: string }
             export interface Router extends Named { add(path: string): void }",
        ),
        (
            "src/routers.ts",
            "import { Base, type Router } from 'ext';
             import type { Narrow } from 'ext';
             import type { Gone } from 'gone';
             interface Local extends Router { local(): void }
             export class Direct implements Router { name = 'a'; add() {} extra() {} }
             export class ThroughLocal implements Local { name = 'b'; add() {} local() {} extra() {} }
             export class Child extends Base { hook() {} extra() {} }
             type Alias = Omit<Router, 'name'>;
             export class ThroughAlias implements Alias { name = 'd'; add() {} augmented() {} }
             export class Picked implements Narrow { kept() {} dropped() {} }
             export class Unreadable implements Gone { maybe() {} static extra() {} }
             export class Plain { name = 'c'; add() {} hook() {} maybe() {} }",
        ),
        (
            "src/augment.ts",
            "import 'ext';
             declare module 'ext' { interface Router { augmented?(): void } }",
        ),
        (
            "src/index.ts",
            "import './augment';
             import { Child, Direct, Picked, Plain, ThroughAlias, ThroughLocal, Unreadable } from './routers';
             console.log(new Child(), new Direct(), new Picked(), new Plain(), new ThroughAlias());
             console.log(new ThroughLocal(), new Unreadable());",
        ),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        [
            "Child.extra",
            "Direct.extra",
            "Picked.dropped",
            "Plain.add",
            "Plain.hook",
            "Plain.maybe",
            "Plain.name",
            "ThroughAlias.name",
            "ThroughLocal.extra",
            "Unreadable.extra",
        ]
    );
}
