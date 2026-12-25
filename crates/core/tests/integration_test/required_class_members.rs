use std::fs;

use fallow_config::{ScopedUsedClassMemberRule, Severity, UsedClassMemberRule};

use crate::common::create_config;

const APP: (&str, &str) = (
    "package.json",
    r#"{"name":"app","private":true,"main":"src/index.ts"}"#,
);

fn unused_members(files: &[(&str, &str)]) -> Vec<String> {
    unused_members_with_rules(files, Vec::new())
}

fn unused_members_with_rules(
    files: &[(&str, &str)],
    used_class_members: Vec<UsedClassMemberRule>,
) -> Vec<String> {
    let dir = tempfile::tempdir().expect("create tempdir");
    for (relative, contents) in files {
        let path = dir.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, contents).expect("write fixture file");
    }

    let mut config = create_config(dir.path().to_path_buf());
    config.rules.unused_protected_class_members = Severity::Error;
    config.used_class_members = used_class_members;
    let results = crate::run(&config).expect("run analysis");

    let mut names: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|finding| {
            format!(
                "{}.{}",
                finding.member.parent_name, finding.member.member_name
            )
        })
        .chain(
            results
                .unused_protected_class_members
                .iter()
                .map(|finding| {
                    format!(
                        "{}.{}",
                        finding.member.parent_name, finding.member.member_name
                    )
                }),
        )
        .collect();
    names.sort();
    names
}

#[test]
fn implementations_of_abstract_members_are_credited() {
    let unused = unused_members(&[
        APP,
        (
            "src/base.ts",
            r"
export abstract class Task {
  abstract label: string;
  abstract get size(): number;
  abstract perform(): void;
  protected abstract step(): void;
  shared(): void {}
}

export abstract class Middle extends Task {
  protected step(): void {}
}

abstract class Hidden {
  abstract hidden(): void;
}

export class OverHidden extends Hidden {
  hidden(): void {}
  dead(): void {}
}

export class Plain {
  label = 'p';
  perform(): void {}
}
",
        ),
        (
            "src/impl.ts",
            r"
import { Middle, Task } from './base';

export class Email extends Task {
  label = 'email';
  get size(): number {
    return 1;
  }
  perform(): void {}
  protected step(): void {}
  shared(): void {}
  dead(): void {}
}

export class Deep extends Middle {
  label = 'deep';
  get size(): number {
    return 2;
  }
  perform(): void {}
  dead(): void {}
}
",
        ),
        (
            "src/index.ts",
            r"
import { OverHidden, Plain } from './base';
import { Deep, Email } from './impl';

console.log(new Deep(), new Email(), new OverHidden(), new Plain());
",
        ),
    ]);

    assert_eq!(
        unused,
        vec![
            "Deep.dead",
            "Email.dead",
            "Email.shared",
            "OverHidden.dead",
            "Plain.label",
            "Plain.perform",
            "Task.shared",
        ]
    );
}

const TYPE_ALIAS_CONTRACTS_TS: &str = r"
export interface Plain {
  a(): void;
  b?(): void;
  c(): void;
}

export type All = Required<Plain>;
export type Both = Plain & { d(): void };
export type Chain = Readonly<Both>;
export type Few = Pick<Plain, 'a' | 'b'>;
export type Less = Omit<Plain, 'c'>;
export type Named = Record<'x' | 'y', () => void>;
export type Some = Partial<Plain>;

export namespace Space {
  export interface Inner {
    deep(): void;
  }
}

export interface Outer extends Space.Inner {}

export abstract class Shape {
  name = '';
  hint?: string;
  abstract run(): void;
}
";

const TYPE_ALIAS_IMPLS_TS: &str = r"
import type {
  All,
  Chain,
  Few,
  Less,
  Named,
  Outer,
  Plain,
  Shape,
  Some,
  Space,
} from './contracts';

export class OfAll implements All {
  a(): void {}
  b(): void {}
  c(): void {}
  dead(): void {}
}

export class OfChain implements Chain {
  a(): void {}
  b(): void {}
  c(): void {}
  d(): void {}
  dead(): void {}
}

export class OfFew implements Few {
  a(): void {}
  b(): void {}
  c(): void {}
}

export class OfLess implements Less {
  a(): void {}
  c(): void {}
}

export class OfNamed implements Named {
  x(): void {}
  y(): void {}
  dead(): void {}
}

export class OfSome implements Some {
  a(): void {}
  c(): void {}
}

export class OfSpace implements Space.Inner {
  deep(): void {}
  dead(): void {}
}

export class OfOuter implements Outer {
  deep(): void {}
  dead(): void {}
}

export class OfClass implements Shape {
  name = 'shape';
  hint = 'hint';
  run(): void {}
  dead(): void {}
}

export class OfInline implements Pick<Plain, 'a'> {
  a(): void {}
  c(): void {}
}
";

const TYPE_ALIAS_INDEX_TS: &str = r"
import {
  OfAll,
  OfChain,
  OfClass,
  OfFew,
  OfInline,
  OfLess,
  OfNamed,
  OfOuter,
  OfSome,
  OfSpace,
} from './impls';

console.log(
  new OfAll(),
  new OfChain(),
  new OfClass(),
  new OfFew(),
  new OfInline(),
  new OfLess(),
  new OfNamed(),
  new OfOuter(),
  new OfSome(),
  new OfSpace(),
);
";

#[test]
fn members_that_a_type_alias_requires_are_credited() {
    let unused = unused_members(&[
        APP,
        ("src/contracts.ts", TYPE_ALIAS_CONTRACTS_TS),
        ("src/impls.ts", TYPE_ALIAS_IMPLS_TS),
        ("src/index.ts", TYPE_ALIAS_INDEX_TS),
    ]);

    assert_eq!(
        unused,
        vec![
            "OfAll.dead",
            "OfChain.b",
            "OfChain.dead",
            "OfClass.dead",
            "OfClass.hint",
            "OfFew.b",
            "OfFew.c",
            "OfInline.c",
            "OfLess.c",
            "OfNamed.dead",
            "OfOuter.dead",
            "OfSome.a",
            "OfSome.c",
            "OfSpace.dead",
            "Shape.hint",
            "Shape.name",
        ]
    );
}

#[test]
fn members_that_a_default_interface_requires_are_credited() {
    let unused = unused_members(&[
        APP,
        (
            "src/port.ts",
            r"
export default interface Port {
  send(): void;
  maybe?(): void;
}
",
        ),
        (
            "src/wide.ts",
            r"
import type Port from './port';

export interface Wide extends Port {
  more(): void;
}
",
        ),
        (
            "src/barrel.ts",
            r"
export { default as Again } from './port';
",
        ),
        (
            "src/impls.ts",
            r"
import type { Again } from './barrel';
import type Port from './port';
import type { Wide } from './wide';

export class Direct implements Port {
  send(): void {}
  maybe(): void {}
  dead(): void {}
}

export class Parent implements Wide {
  send(): void {}
  more(): void {}
  dead(): void {}
}

export class Barrel implements Again {
  send(): void {}
  dead(): void {}
}
",
        ),
        (
            "src/index.ts",
            r"
import { Barrel, Direct, Parent } from './impls';

console.log(new Direct(), new Parent(), new Barrel());
",
        ),
    ]);

    assert_eq!(
        unused,
        vec!["Barrel.dead", "Direct.dead", "Direct.maybe", "Parent.dead"]
    );
}

#[test]
fn members_that_a_published_class_inherits_are_public_api() {
    let source_files = [
        (
            "src/root.ts",
            r"
export class Root {
  atRoot(): void {}
}
",
        ),
        (
            "src/generated.ts",
            r"
import { Root } from './root';

class Middle extends Root {}

export class Generated extends Middle {
  list(): void {}
}
",
        ),
        (
            "src/client.ts",
            r"
import { Generated } from './generated';

export class Client extends Generated {
  own(): void {}
}
",
        ),
        (
            "src/other.ts",
            r"
export class Other {
  alone(): void {}
}
",
        ),
        (
            "src/internal.ts",
            r"
import { Other } from './other';

export class Internal extends Other {
  dead(): void {}
}
",
        ),
        (
            "src/index.ts",
            r"
export { Client } from './client';
import { Internal } from './internal';

console.log(new Internal());
",
        ),
    ];

    let mut published = vec![(
        "package.json",
        r#"{"name":"sdk","version":"1.0.0","main":"src/index.ts"}"#,
    )];
    published.extend(source_files);
    assert_eq!(
        unused_members(&published),
        vec!["Internal.dead", "Other.alone"]
    );

    let mut private = vec![APP];
    private.extend(source_files);
    assert_eq!(
        unused_members(&private),
        vec![
            "Client.own",
            "Generated.list",
            "Internal.dead",
            "Other.alone",
            "Root.atRoot",
        ]
    );
}

#[test]
fn implements_rule_does_not_credit_concrete_overrides_on_extends() {
    let unused = unused_members_with_rules(
        &[
            APP,
            (
                "src/plugin.ts",
                r"
export class Plugin {
  apply(): void {}
  helper(): void {}
}

export class Sub extends Plugin {
  helper(): void {}
}
",
            ),
            (
                "src/index.ts",
                r"
import { Sub } from './plugin';

console.log(new Sub());
",
            ),
        ],
        vec![UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: None,
            implements: Some("Plugin".to_string()),
            members: vec!["apply".to_string()],
        })],
    );

    assert_eq!(unused, vec!["Sub.helper"]);
}
