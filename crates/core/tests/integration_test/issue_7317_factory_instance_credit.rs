use std::fs;
use std::path::Path;

use tempfile::TempDir;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(path, content).expect("write test file");
    }
}

fn unused_class_members(files: &[(&str, &str)]) -> Vec<String> {
    let dir = TempDir::new().expect("create tempdir");
    write_files(dir.path(), files);
    let config = create_config(dir.path().to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let mut members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|member| {
            format!(
                "{}.{}",
                member.member.parent_name, member.member.member_name
            )
        })
        .collect();
    members.sort();
    members
}

#[test]
fn class_fields_initialized_by_static_factory_credit_instance_members() {
    let unused = unused_class_members(&[
        ("package.json", r#"{ "name": "t", "main": "main.ts" }"#),
        (
            "manager.ts",
            r"
export class Manager {
  static instance: Manager;
  static getInstance() {
    if (!this.instance) this.instance = new Manager();
    return this.instance;
  }
  static getConfig() {
    return { notInstance() {} };
  }
  viaField() {}
  viaPrivate() {}
  notInstance() {}
  dead() {}
}
",
        ),
        (
            "main.ts",
            r"
import { Manager } from './manager';
class App {
  field = Manager.getInstance();
  #priv = Manager.getInstance();
  cfg = Manager.getConfig();
  run() {
    this.field.viaField();
    this.#priv.viaPrivate();
    this.cfg.notInstance();
  }
}
new App().run();
",
        ),
    ]);

    assert_eq!(unused, vec!["Manager.dead", "Manager.notInstance"]);
}

#[test]
fn react_use_context_and_vue_inject_with_typed_keys_credit_members() {
    let unused = unused_class_members(&[
        (
            "package.json",
            r#"{ "name": "t", "main": "src/index.tsx", "dependencies": { "react": "19", "vue": "3" } }"#,
        ),
        (
            "src/store.ts",
            r#"
import { createContext } from "react";
import type { InjectionKey } from "vue";
export class Store { viaReact() {} viaUse() {} deadReact() {} }
export const StoreCtx = createContext<Store | null>(null);
export class VStore { viaVue() {} deadVue() {} }
export const VKey: InjectionKey<VStore> = Symbol();
"#,
        ),
        (
            "src/index.tsx",
            r#"
import { use, useContext } from "react";
import { inject, provide } from "vue";
import { StoreCtx, VKey, Store, VStore } from "./store";
provide(VKey, new VStore());
console.log(new Store());
export function A() {
  const s = useContext(StoreCtx);
  s!.viaReact();
  const s2 = use(StoreCtx);
  s2!.viaUse();
  const v = inject(VKey);
  v!.viaVue();
  return null;
}
"#,
        ),
    ]);

    assert_eq!(unused, vec!["Store.deadReact", "VStore.deadVue"]);
}

#[test]
fn async_local_helpers_and_let_setup_hooks_credit_factory_members() {
    let base_pkg = r#"{ "name": "t", "main": "src/main.ts" }"#;
    let base_x = "export class Store { a() {} b() {} dead() {} }\n";
    let base_lib =
        "import { Store } from './x'; export async function load() { return new Store(); }\n";

    let cases = [
        (
            "renamed-destructure",
            r#"
import { load } from "./lib";
async function setup() { const store = await load(); return { store }; }
async function run() { const { store: again } = await setup(); again.a(); }
run();
"#,
            vec!["Store.b", "Store.dead"],
        ),
        (
            "direct-object-prop-call",
            r#"
import { load } from "./lib";
async function setup() { return { store: await load() }; }
async function run() { const { store } = await setup(); store.a(); }
run();
"#,
            vec!["Store.b", "Store.dead"],
        ),
        (
            "async-passthrough",
            r#"
import { load } from "./lib";
async function get() { return load(); }
async function run() { const store = await get(); store.a(); }
run();
"#,
            vec!["Store.b", "Store.dead"],
        ),
        (
            "ctx-prop-read",
            r#"
import { load } from "./lib";
async function setup() { const store = await load(); return { store }; }
async function run() { const ctx = await setup(); ctx.store.a(); }
run();
"#,
            vec!["Store.b", "Store.dead"],
        ),
        (
            "let-assignment-hook",
            r#"
import { load } from "./lib";
declare function beforeEach(fn: () => Promise<void>): void;
declare function it(name: string, fn: () => void): void;
let store: Awaited<ReturnType<typeof load>>;
beforeEach(async () => { store = await load(); });
it("reads", () => { store.a(); });
"#,
            vec!["Store.b", "Store.dead"],
        ),
        (
            "unawaited-async-wrapper-does-not-credit",
            r#"
import { load } from "./lib";
async function get() { return load(); }
const p: any = get();
p.a();
"#,
            vec!["Store.a", "Store.b", "Store.dead"],
        ),
        (
            "unawaited-async-object-factory-does-not-credit",
            r#"
import { load } from "./lib";
async function setup() { return { store: await load() }; }
const p: any = setup();
p.store.a();
"#,
            vec!["Store.a", "Store.b", "Store.dead"],
        ),
    ];

    for (label, main_src, expected) in cases {
        let unused = unused_class_members(&[
            ("package.json", base_pkg),
            ("src/x.ts", base_x),
            ("src/lib.ts", base_lib),
            ("src/main.ts", main_src),
        ]);
        assert_eq!(unused, expected, "case {label}");
    }
}

#[test]
fn cross_file_factory_wrappers_and_svelte_derived_credit_members() {
    let unused = unused_class_members(&[
        (
            "package.json",
            r#"{ "name": "t", "main": "App.svelte", "dependencies": { "svelte": "5", "runed": "0.26.0" } }"#,
        ),
        (
            "cfg.ts",
            r"
import { Context } from 'runed';
export class Store { viaWrapper() {} viaDerived() {} viaDerivedBy() {} dead() {} }
export const makeStore = () => new Store();
export class Config { viaContextWrapper() {} viaContextDerived() {} deadConfig() {} }
export const ConfigContext = new Context<Config>('cfg');
",
        ),
        (
            "use.ts",
            r"
import { makeStore, ConfigContext } from './cfg';
export const useStore = () => makeStore();
export const useConfig = () => ConfigContext.get();
",
        ),
        (
            "App.svelte",
            r#"
<script lang="ts">
  import { Store, Config, makeStore, ConfigContext } from './cfg';
  import { useStore, useConfig } from './use';
  new Store();
  new Config();
  const s1 = useStore();
  s1.viaWrapper();
  const s2 = $derived(makeStore());
  s2.viaDerived();
  const s3 = $derived.by(() => makeStore());
  s3.viaDerivedBy();
  const c1 = useConfig();
  c1.viaContextWrapper();
  const c2 = $derived(ConfigContext.get());
  c2.viaContextDerived();
</script>
"#,
        ),
    ]);

    assert_eq!(unused, vec!["Config.deadConfig", "Store.dead"]);
}

#[test]
fn dynamic_import_namespace_and_destructured_subclass_credit_members() {
    let unused = unused_class_members(&[
        ("package.json", r#"{ "name": "t", "main": "src/index.ts" }"#),
        (
            "src/lib.ts",
            r"
export class Job {
  viaFactory() { return 1; }
  viaConf() { return 2; }
  viaNew() { return 3; }
  idle() { return 4; }
}
export const make = () => new Job();
export const conf = { job: new Job() };
export class Sub {
  extra() { return 1; }
  dead() { return 2; }
}
",
        ),
        (
            "src/index.ts",
            r"
async function go() {
  const m = await import('./lib');
  m.make().viaFactory();
  m.conf.job.viaConf();
  const job = new m.Job();
  job.viaNew();
  const { Sub } = await import('./lib');
  class X extends Sub {
    run() {
      this.extra();
    }
  }
  new X().run();
}
go();
",
        ),
    ]);

    assert_eq!(unused, vec!["Job.idle", "Sub.dead"]);
}

#[test]
fn typed_const_in_async_helper_preserves_type_annotation_credit() {
    let unused = unused_class_members(&[
        ("package.json", r#"{ "name": "t", "main": "src/main.ts" }"#),
        ("src/x.ts", "export class Store { a() {} dead() {} }\n"),
        (
            "src/opaque.ts",
            "export async function opaque(): Promise<unknown> { return {}; }\n",
        ),
        (
            "src/main.ts",
            r"
import { Store } from './x';
import { opaque } from './opaque';
new Store();
async function setup() {
  const s: Store = (await opaque()) as Store;
  return { s };
}
async function run() {
  const ctx = await setup();
  ctx.s.a();
}
run();
",
        ),
    ]);

    assert_eq!(unused, vec!["Store.dead"]);
}

#[test]
fn subclass_this_does_not_credit_overridden_or_static_superclass_members() {
    let unused = unused_class_members(&[
        ("package.json", r#"{ "name": "t", "main": "src/main.ts" }"#),
        (
            "src/base.ts",
            r"
export class Base {
  inherited() {}
  onOpen() {}
  ownField() {}
  instanceTarget() {}
  dead() {}
}
",
        ),
        (
            "src/main.ts",
            r"
import { Base } from './base';
class Modal extends Base {
  ownField = () => 1;
  onOpen() {}
  open() {
    this.inherited();
    this.onOpen();
    this.ownField();
  }
  static run() {
    (this as any).instanceTarget();
  }
  static {
    (this as any).dead();
  }
}
new Modal().open();
Modal.run();
",
        ),
    ]);

    assert_eq!(
        unused,
        vec![
            "Base.dead",
            "Base.instanceTarget",
            "Base.onOpen",
            "Base.ownField",
        ]
    );
}

#[test]
fn same_file_react_context_hook_credits_importers() {
    let unused = unused_class_members(&[
        (
            "package.json",
            r#"{ "name": "t", "main": "src/app.tsx", "dependencies": { "react": "19" } }"#,
        ),
        (
            "src/store.ts",
            r#"
import { createContext, useContext } from "react";
export class Store { viaHook() {} shadowedParam() {} shadowedLocal() {} dead() {} }
const StoreCtx = createContext<Store | null>(null);
export function useStore() {
  return useContext(StoreCtx);
}
export function useShadowedParam(StoreCtx: any) {
  return useContext(StoreCtx);
}
export function useShadowedLocal() {
  const StoreCtx: any = null;
  return useContext(StoreCtx);
}
"#,
        ),
        (
            "src/app.tsx",
            r#"
import { Store, useStore, useShadowedParam, useShadowedLocal } from "./store";
new Store();
export function App() {
  const store = useStore();
  store!.viaHook();
  useShadowedParam({}).shadowedParam();
  useShadowedLocal().shadowedLocal();
  return null;
}
"#,
        ),
    ]);

    assert_eq!(
        unused,
        vec!["Store.dead", "Store.shadowedLocal", "Store.shadowedParam"]
    );
}
