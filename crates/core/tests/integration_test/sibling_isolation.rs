//! Sibling isolation: a construct that stops a rule in one file must not hide
//! the findings of unrelated files.
//!
//! Each case adds one sibling file to a project with findings of many rules.
//! The test then compares the findings outside the sibling with the findings
//! of the same project with an empty sibling. [`ISOLATED`] lists constructs that
//! hide nothing. [`PROJECT_WIDE`] lists each construct that hides unrelated
//! findings on purpose, and the exact findings that it hides. Add a case when a
//! rule starts to skip findings because of code in another file.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use fallow_config::{FallowConfig, OutputFormat};

/// A rule result field and the framework folder of the finding.
type Finding = (String, String);

/// One project with findings of each cross-file rule, in every framework.
/// `src/main.ts` also imports the sibling file of the case.
const BASE: &[(&str, &str)] = &[
    (
        "src/main.ts",
        "import './SIBLING';\n\
         import './core/use';\n\
         import './vue/App.vue';\n\
         import './react/App';\n\
         import './svelte/App.svelte';\n\
         import './angular/app';\n\
         import './lit/app';\n\
         import './astro/App.astro';\n\
         import './ember/app';\n",
    ),
    // Rules without a framework.
    (
        "src/core/lib.ts",
        "export function price(amount: number, currency: string) { return `${amount}${currency}`; }\n\
         export function tax(amount: number) { return { net: amount, gross: amount * 2 }; }\n\
         export function draw(options: { width: number; height: number }) { return options.width; }\n\
         export const unusedExport = 1;\n\
         export type UnusedType = string;\n\
         export enum Color { Red, Blue }\n\
         export class Service { used() { return 1; } unused() { return 2; } }\n\
         export const ICONS = Object.freeze({ add: 'a', remove: 'r' });\n",
    ),
    (
        "src/core/use.ts",
        "import { Color, ICONS, Service, draw, price, tax } from './lib';\n\
         console.log(price(1, 'EUR'), price(2, 'EUR'), tax(3).net, draw({ width: 1, height: 2 }), Color.Red, new Service().used(), ICONS.add);\n",
    ),
    ("src/core/orphan.ts", "export const orphan = 1;\n"),
    (
        "src/core/cart.ts",
        "import { defineStore } from 'pinia';\n\
         export const useCart = defineStore('cart', { state: () => ({ items: 0, stale: 0 }) });\n",
    ),
    (
        "src/core/cart-use.ts",
        "import { useCart } from './cart';\n\
         console.log(useCart().items);\n",
    ),
    // Vue.
    (
        "src/vue/App.vue",
        "<script setup lang=\"ts\">\n\
         import Notice from './Notice.vue';\n\
         import './barrel';\n\
         import '../core/cart-use';\n\
         </script>\n\
         <template><div><Notice /></div></template>\n",
    ),
    (
        "src/vue/Notice.vue",
        "<script setup lang=\"ts\">\n\
         import { inject } from 'vue';\n\
         import { THEME } from './keys';\n\
         const { detail = false } = defineProps<{ detail?: boolean; unread?: string }>();\n\
         const emit = defineEmits<{ reset: []; never: [] }>();\n\
         const theme = inject(THEME);\n\
         </script>\n\
         <template><div><p v-if=\"detail\" @click=\"emit('reset')\">{{ theme }}</p><slot name=\"footer\" /></div></template>\n",
    ),
    ("src/vue/keys.ts", "export const THEME = Symbol('theme');\n"),
    (
        "src/vue/barrel.ts",
        "export { default as Forgotten } from './Forgotten.vue';\n",
    ),
    ("src/vue/Forgotten.vue", "<template><p>x</p></template>\n"),
    // React.
    (
        "src/react/App.tsx",
        "import { Card } from './Card';\n\
         import { Page } from './Page';\n\
         import './shapes';\n\
         export const app = <div><Card title=\"x\" /><Page user=\"u\" /></div>;\n",
    ),
    (
        "src/react/Card.tsx",
        "export function Card({ title, subtitle, unread }: { title: string; subtitle?: string; unread?: string }) { return <p>{title}{subtitle}</p>; }\n",
    ),
    (
        "src/react/Page.tsx",
        "import { Layout } from './Layout';\n\
         export function Page({ user }: { user: string }) { return <Layout user={user} />; }\n",
    ),
    (
        "src/react/Layout.tsx",
        "import { Sidebar } from './Sidebar';\n\
         export function Layout({ user }: { user: string }) { return <Sidebar user={user} />; }\n",
    ),
    (
        "src/react/Sidebar.tsx",
        "import { Profile } from './Profile';\n\
         export function Sidebar({ user }: { user: string }) { return <Profile user={user} />; }\n",
    ),
    (
        "src/react/Profile.tsx",
        "function Wrapper(props: { user: string }) { return <Name {...props} />; }\n\
         function Name({ user }: { user: string }) { return <b>{user}</b>; }\n\
         export function Profile({ user }: { user: string }) { return <p>{user}<Wrapper user=\"x\" /></p>; }\n",
    ),
    (
        "src/react/shapes.tsx",
        "import { B } from './shapes-b';\n\
         function A({ sku, price, stock, rating }: { sku: string; price: string; stock: string; rating: string }) { return <p>{sku}{price}{stock}{rating}</p>; }\n\
         function C({ sku, price, stock, rating }: { sku: string; price: string; stock: string; rating: string }) { return <i>{sku}{price}{stock}{rating}</i>; }\n\
         console.log(<A sku=\"1\" price=\"1\" stock=\"1\" rating=\"1\" />, <B sku=\"1\" price=\"1\" stock=\"1\" rating=\"1\" />, <C sku=\"1\" price=\"1\" stock=\"1\" rating=\"1\" />);\n",
    ),
    (
        "src/react/shapes-b.tsx",
        "export function B({ sku, price, stock, rating }: { sku: string; price: string; stock: string; rating: string }) { return <b>{sku}{price}{stock}{rating}</b>; }\n",
    ),
    // Svelte and SvelteKit.
    (
        "src/svelte/App.svelte",
        "<script lang=\"ts\">\n\
         import Card from './Card.svelte';\n\
         import Old from './Old.svelte';\n\
         </script>\n\
         <Card title=\"x\" />\n\
         <Old />\n",
    ),
    (
        "src/svelte/Card.svelte",
        "<script lang=\"ts\">\n\
         let { title, flag = false }: { title: string; flag?: boolean } = $props();\n\
         </script>\n\
         <p>{flag ? title : ''}</p>\n",
    ),
    (
        "src/svelte/Old.svelte",
        "<script>\n\
         import { createEventDispatcher } from 'svelte';\n\
         const dispatch = createEventDispatcher();\n\
         function leave() { dispatch('gone'); }\n\
         </script>\n\
         <button on:click={leave}>x</button>\n",
    ),
    (
        "src/routes/+page.ts",
        "export const load = async () => { return { title: 'x', dead: 1 }; };\n",
    ),
    (
        "src/routes/+page.svelte",
        "<script lang=\"ts\">\n\
         let { data } = $props();\n\
         </script>\n\
         <h1>{data.title}</h1>\n",
    ),
    // Angular.
    (
        "src/angular/app.ts",
        "import { Component } from '@angular/core';\n\
         import { CardComponent } from './card';\n\
         import './orphan';\n\
         @Component({ selector: 'app-root', imports: [CardComponent], template: `<app-card title=\"x\" />` })\n\
         export class AppComponent {}\n",
    ),
    (
        "src/angular/card.ts",
        "import { Component, EventEmitter, Input, Output, inject } from '@angular/core';\n\
         import { API_URL } from './tokens';\n\
         @Component({ selector: 'app-card', template: `<p>{{ title }}{{ flag }}{{ url }}</p>` })\n\
         export class CardComponent { @Input({ required: true }) title!: string; @Input() flag?: boolean; @Input() unread?: string; @Output() never = new EventEmitter<void>(); url = inject(API_URL); }\n",
    ),
    (
        "src/angular/tokens.ts",
        "import { InjectionToken } from '@angular/core';\n\
         export const API_URL = new InjectionToken<string>('url');\n",
    ),
    (
        "src/angular/orphan.ts",
        "import { Component } from '@angular/core';\n\
         @Component({ selector: 'app-orphan', template: `<p>x</p>` })\n\
         export class OrphanComponent {}\n",
    ),
    // Lit.
    (
        "src/lit/app.ts",
        "import { html } from 'lit';\n\
         import './card';\n\
         import './orphan';\n\
         export const view = html`<x-card title=\"x\"></x-card>`;\n",
    ),
    (
        "src/lit/card.ts",
        "import { LitElement, html } from 'lit';\n\
         import { customElement, property } from 'lit/decorators.js';\n\
         @customElement('x-card')\n\
         export class XCard extends LitElement { @property({ type: Boolean }) flag?: boolean; render() { return html`<p>${this.flag}</p>`; } }\n",
    ),
    (
        "src/lit/orphan.ts",
        "import { LitElement, html } from 'lit';\n\
         import { customElement } from 'lit/decorators.js';\n\
         @customElement('x-orphan')\n\
         export class XOrphan extends LitElement { render() { return html`<p>x</p>`; } }\n",
    ),
    // Astro and Ember.
    (
        "src/astro/App.astro",
        "---\n\
         import Card from './Card.astro';\n\
         ---\n\
         <Card title=\"x\" />\n",
    ),
    (
        "src/astro/Card.astro",
        "---\n\
         interface Props { flag?: boolean; title: string }\n\
         const { flag = false, title } = Astro.props;\n\
         ---\n\
         <p>{flag ? title : ''}</p>\n",
    ),
    (
        "src/ember/app.gts",
        "import Card from './card';\n\
         <template><Card @title='x' /></template>\n",
    ),
    (
        "src/ember/card.gts",
        "import Component from '@glimmer/component';\n\
         interface Signature { Args: { flag?: boolean; title: string } }\n\
         export default class Card extends Component<Signature> { <template><p>{{@flag}}</p></template> }\n",
    ),
];

/// A sibling file: its path, its source, and a dependency that it needs.
/// The project imports a sibling in `src/`, unless it is a test or has `dead`
/// in its path.
type Sibling = (&'static str, &'static str, Option<&'static str>);

const EMPTY: Sibling = ("src/sibling.ts", "export {};", None);

/// The opt-in rules of the base project. The other rules are on by default.
const OPT_IN_RULES: &[&str] = &[
    "absent-component-prop",
    "absent-component-slot",
    "absent-component-listener",
    "constant-parameter",
    "unused-return-key",
    "unused-argument-key",
    "unused-frozen-object-member",
    "unused-package-import",
    "prop-drilling",
    "thin-wrapper",
    "duplicate-prop-shape",
];

fn write(root: &std::path::Path, path: &str, source: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, source).expect("source");
}

/// The findings of the base project with `sibling`, without the findings of
/// the sibling.
fn analyze((path, source, dependency): Sibling) -> BTreeSet<Finding> {
    let directory = tempfile::tempdir().expect("project");
    let root = directory.path();
    let mut dependencies = serde_json::json!({
        "@angular/core": "20", "@glimmer/component": "2", "@sveltejs/kit": "2", "astro": "5",
        "lit": "3", "never-used": "1", "pinia": "3", "react": "19", "svelte": "5", "vue": "3",
    });
    if let Some(name) = dependency {
        dependencies[name] = "1".into();
    }
    let manifest = serde_json::json!({
        "name": "isolation", "private": true, "type": "module", "dependencies": dependencies,
        "imports": { "#never/*": "./src/core/*.ts" },
    });
    write(root, "package.json", &manifest.to_string());
    for (path, source) in BASE {
        write(root, path, source);
    }
    write(root, path, source);
    let imported = path
        .strip_prefix("src/")
        .filter(|name| !name.contains("dead") && !name.contains(".test."));
    let import = imported.map_or_else(String::new, |name| {
        format!(
            "import './{}';",
            name.trim_end_matches(".tsx").trim_end_matches(".ts")
        )
    });
    write(
        root,
        "src/main.ts",
        &BASE[0].1.replace("import './SIBLING';", &import),
    );

    let rules: serde_json::Map<String, serde_json::Value> = OPT_IN_RULES
        .iter()
        .map(|rule| ((*rule).to_string(), "warn".into()))
        .collect();
    let config: FallowConfig =
        serde_json::from_value(serde_json::json!({ "entry": ["src/main.ts"], "rules": rules }))
            .expect("config");
    let config = config.resolve(root.to_path_buf(), OutputFormat::Human, 1, true, true, None);
    let results = crate::run(&config).expect("analysis");
    if imported.is_some() {
        assert_loaded(path, source, &results);
    }
    collect(path, &serde_json::to_value(&results).expect("results"))
}

/// An import that does not resolve would leave the construct out of the
/// analysis, and an isolated case would then pass without a test.
fn assert_loaded(path: &str, source: &str, results: &fallow_core::results::AnalysisResults) {
    let unused = results
        .unused_files
        .iter()
        .any(|finding| finding.file.path.ends_with(path));
    let unresolved = results
        .unresolved_imports
        .iter()
        .any(|finding| finding.import.specifier.starts_with("./"));
    assert!(
        !unused && !unresolved,
        "the entry must load {path}:\n{source}"
    );
}

/// Each finding in a file of the base project. This reads every result field,
/// so the comparison also covers a rule that no case names.
fn collect(sibling: &str, results: &serde_json::Value) -> BTreeSet<Finding> {
    let mut findings = BTreeSet::new();
    for (field, rows) in results.as_object().expect("results") {
        for row in rows.as_array().into_iter().flatten() {
            let Some(path) = ["/path", "/file", "/hops/0/file"]
                .iter()
                .find_map(|pointer| row.pointer(pointer)?.as_str())
            else {
                continue;
            };
            let path = path.replace('\\', "/");
            if path.ends_with(sibling) {
                continue;
            }
            let folder = path
                .rsplit_once("/src/")
                .map_or("package.json", |(_, file)| {
                    file.split('/').next().expect("folder")
                });
            findings.insert((field.clone(), folder.to_string()));
        }
    }
    findings
}

/// Findings as result fields with their framework folders.
type Expected = &'static [(&'static str, &'static [&'static str])];

const ALL_FRAMEWORKS: &[&str] = &["angular", "astro", "ember", "lit", "react", "svelte", "vue"];
const ALL_CALLERS: Expected = &[
    ("absent_component_listeners", &["vue"]),
    ("absent_component_props", ALL_FRAMEWORKS),
    ("absent_component_slots", &["vue"]),
];
const VUE_CALLERS: Expected = &[
    ("absent_component_listeners", &["vue"]),
    ("absent_component_props", &["vue"]),
    ("absent_component_slots", &["vue"]),
];
/// Unreadable Vue markup can also contain a custom element.
const VUE_AND_LIT_CALLERS: Expected = &[
    ("absent_component_listeners", &["vue"]),
    ("absent_component_props", &["lit", "vue"]),
    ("absent_component_slots", &["vue"]),
];
const LIT_PROPS: Expected = &[("absent_component_props", &["lit"])];
const INJECTS: Expected = &[("unprovided_injects", &["angular", "vue"])];
const ANGULAR_RENDERS: Expected = &[
    ("absent_component_props", &["angular"]),
    ("unrendered_components", &["angular"]),
];
/// An Angular template can also contain a custom element.
const ANGULAR_TEMPLATE_RENDERS: Expected = &[
    ("absent_component_props", &["angular", "lit"]),
    ("unrendered_components", &["angular"]),
];

/// Each finding of the base project with an empty sibling.
const BASE_FINDINGS: Expected = &[
    ("absent_component_listeners", &["vue"]),
    ("absent_component_props", ALL_FRAMEWORKS),
    ("absent_component_slots", &["vue"]),
    ("constant_parameters", &["core"]),
    ("duplicate_prop_shapes", &["react"]),
    ("prop_drilling_chains", &["react"]),
    ("thin_wrappers", &["react"]),
    ("unprovided_injects", &["angular", "vue"]),
    ("unrendered_components", &["angular", "lit", "vue"]),
    ("unused_argument_keys", &["core"]),
    ("unused_class_members", &["core"]),
    ("unused_component_emits", &["vue"]),
    ("unused_component_inputs", &["angular"]),
    ("unused_component_outputs", &["angular"]),
    ("unused_component_props", &["react", "vue"]),
    ("unused_dependencies", &["package.json"]),
    ("unused_enum_members", &["core"]),
    (
        "unused_exports",
        &["angular", "core", "lit", "react", "vue"],
    ),
    ("unused_files", &["core"]),
    ("unused_frozen_object_members", &["core"]),
    ("unused_load_data_keys", &["routes"]),
    ("unused_package_imports", &["package.json"]),
    ("unused_return_keys", &["core"]),
    ("unused_store_members", &["core"]),
    ("unused_svelte_events", &["svelte"]),
    ("unused_types", &["core"]),
];

/// Constructs that hide no finding outside their own file.
const ISOLATED: &[Sibling] = &[
    // JavaScript and TypeScript.
    ("src/sibling.ts", "export const value = eval('1');", None),
    (
        "src/sibling.js",
        "with (globalThis) { console.log(1); }",
        None,
    ),
    // A computed read of an unknown object.
    (
        "src/sibling.ts",
        "export const read = (value: any, key: string) => value[key]; read({}, 'price');",
        None,
    ),
    // A glob without a literal pattern.
    (
        "src/sibling.ts",
        "export const all = import.meta.glob(globalThis.name);",
        None,
    ),
    // The sibling has the export names of `core/lib.ts`, and its own namespace escapes.
    (
        "src/sibling.ts",
        "import * as self from './sibling'; export const ICONS = { remove: 1 }; export enum Color { Blue } export class Service { unused() {} } export const price = 1, tax = 2, draw = 3, unusedExport = 4; console.log(self, { ...ICONS }, Object.keys(Color));",
        None,
    ),
    ("src/dead.ts", "export const broken = ;", None),
    // Vue and Nuxt.
    (
        "src/sibling.ts",
        "const CLOSE = 'close'; export const listen = (bus: any) => bus.$on(CLOSE, () => {}); listen({});",
        None,
    ),
    (
        "src/sibling.vue",
        "<template><div><Transition><p /></Transition><router-view /></div></template>",
        None,
    ),
    (
        "src/sibling.vue",
        "<template><component :is=\"wide ? 'p' : 'b'\" /></template>",
        None,
    ),
    (
        "src/sibling.vue",
        "<template><div v-bind=\"$attrs\"><slot v-for=\"(_, name) in $slots\" :name=\"name\" /></div></template>",
        None,
    ),
    (
        "src/sibling.vue",
        "<script setup>const emit = defineEmits(['a']); emit(globalThis.name); defineExpose({}); const model = defineModel();</script><template><p>{{ model }}</p></template>",
        None,
    ),
    (
        "src/sibling.vue",
        "<script setup lang=\"ts\">const emit = defineEmits<(e: 'reset' | string) => void>(); emit('reset');</script><template><p /></template>",
        None,
    ),
    (
        "src/sibling.ts",
        "export const listen = (bus: any) => bus.$on('other', () => {}); listen({});",
        None,
    ),
    (
        "src/sibling.ts",
        "declare function addRouteMiddleware(...args: unknown[]): void; addRouteMiddleware('auth', () => {}, { global: true }); export {};",
        Some("nuxt"),
    ),
    // React.
    (
        "src/sibling.tsx",
        "import { createContext } from 'react'; const Theme = createContext(''); export const view = <Theme.Provider value=\"\" />;",
        None,
    ),
    // `React` is the global of the React types.
    (
        "src/sibling.tsx",
        "export const view = <React.Fragment />;",
        None,
    ),
    (
        "src/sibling.tsx",
        "import { Component } from 'react'; export class Row extends Component<any> { render() { return <this.props.icon />; } } export const view = <Row icon=\"b\" />;",
        None,
    ),
    (
        "src/sibling.tsx",
        "import { cloneElement, createElement } from 'react'; export const Row = ({ as, children, ...rest }: any) => <div {...rest}>{createElement(as)}{cloneElement(children, { a: 1 })}</div>; export const view = <Row as=\"b\"><p /></Row>;",
        None,
    ),
    (
        "src/sibling.tsx",
        "export const view = <div dangerouslySetInnerHTML={{ __html: 'x' }} />;",
        None,
    ),
    // Svelte.
    (
        "src/sibling.svelte",
        "<script>const Row = globalThis.row;</script><Row /><Row.Item />",
        None,
    ),
    (
        "src/sibling.svelte",
        "<script>import { createEventDispatcher } from 'svelte'; const dispatch = createEventDispatcher(); dispatch(globalThis.name);</script><p />",
        None,
    ),
    (
        "src/sibling.svelte",
        "<script>let { ...rest } = $props();</script><p {...rest} />",
        None,
    ),
    // Astro.
    (
        "src/sibling.astro",
        "---\nconst Row = globalThis.wide ? 'p' : 'b';\n---\n<Row />",
        None,
    ),
];

/// Constructs that hide unrelated findings, with the exact findings. The rules
/// accept this, because the construct does not name the files that it can reach.
/// A comment marks a case where a rule skips more than it must.
const PROJECT_WIDE: &[(Sibling, Expected)] = &[
    // An unknown module load can render any Vue component. Its value does not
    // reach the functions, because the code drops it.
    (
        (
            "src/sibling.ts",
            "import(globalThis.name); export {};",
            None,
        ),
        &[
            ("absent_component_listeners", &["vue"]),
            ("absent_component_props", &["vue"]),
            ("absent_component_slots", &["vue"]),
            ("unused_package_imports", &["package.json"]),
        ],
    ),
    // In a file that nothing imports, the load can still name a package import
    // that has a pattern. The rule reads each file of the package.
    (
        (
            "src/dead.ts",
            "import(globalThis.name); export const on = (bus: any, name: string) => bus.$on(name, () => {});",
            None,
        ),
        &[("unused_package_imports", &["package.json"])],
    ),
    // The code calls only `price` on the loaded module.
    (
        (
            "src/sibling.ts",
            "export const load = async (name: string) => (await import(name)).price(1); load('x');",
            None,
        ),
        &[
            ("absent_component_listeners", &["vue"]),
            ("absent_component_props", &["vue"]),
            ("absent_component_slots", &["vue"]),
            ("constant_parameters", &["core"]),
            ("unused_package_imports", &["package.json"]),
        ],
    ),
    // The loaded module escapes, so unknown code can call each export.
    (
        (
            "src/sibling.ts",
            "export const load = async (name: string) => console.log(await import(name)); load('x');",
            None,
        ),
        &[
            ("absent_component_listeners", &["vue"]),
            ("absent_component_props", &["vue"]),
            ("absent_component_slots", &["vue"]),
            ("constant_parameters", &["core"]),
            ("unused_argument_keys", &["core"]),
            ("unused_return_keys", &["core"]),
            ("unused_package_imports", &["package.json"]),
        ],
    ),
    // A file with a parse error can hide a caller.
    (
        ("src/sibling.ts", "export const broken = ;", None),
        ALL_CALLERS,
    ),
    // A component file can also call a function without an import.
    (
        (
            "src/sibling.vue",
            "<script setup>const broken = ;</script><template><p /></template>",
            None,
        ),
        &[
            ("absent_component_listeners", &["vue"]),
            ("absent_component_props", ALL_FRAMEWORKS),
            ("absent_component_slots", &["vue"]),
            ("constant_parameters", &["core"]),
            ("unused_argument_keys", &["core"]),
            ("unused_return_keys", &["core"]),
        ],
    ),
    // Vue.
    (
        (
            "src/sibling.ts",
            "export const listen = (bus: any, name: string) => bus.$on(name, () => {}); listen({}, 'x');",
            None,
        ),
        &[("absent_component_listeners", &["vue"])],
    ),
    (
        (
            "src/sibling.vue",
            "<template lang=\"pug\">p x</template>",
            None,
        ),
        VUE_AND_LIT_CALLERS,
    ),
    (
        (
            "src/sibling.vue",
            "<template src=\"./sibling.html\"></template>",
            None,
        ),
        VUE_AND_LIT_CALLERS,
    ),
    (
        (
            "src/sibling.ts",
            "import { compile } from 'vue'; export const view = compile('<p />');",
            None,
        ),
        VUE_AND_LIT_CALLERS,
    ),
    // A dynamic tag or name can be the name of a custom element.
    (
        (
            "src/sibling.ts",
            "import { resolveComponent } from 'vue'; export const find = (name: string) => resolveComponent(name); find('x');",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.vue",
            "<script setup>const tag = globalThis.tag;</script><template><component :is=\"tag\" /></template>",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.svelte",
            "<script>const Row = globalThis.row;</script><svelte:component this={Row} />",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.svelte",
            "<svelte:element this={globalThis.wide ? 'p' : 'b'} />",
            None,
        ),
        LIT_PROPS,
    ),
    (
        ("src/sibling.astro", "<button is=\"x-button\" />", None),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.gts",
            "<template>{{component globalThis.row}}</template>",
            None,
        ),
        &[("absent_component_props", &["ember", "lit"])],
    ),
    // A DOM query can reach any custom element.
    (
        (
            "src/sibling.ts",
            "export const element = document.querySelector('.row');",
            None,
        ),
        LIT_PROPS,
    ),
    // Too wide: `div` cannot be a custom element.
    (
        (
            "src/sibling.ts",
            "export const element = document.createElement('div');",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.ts",
            "export const clear = (element: Element) => { element.innerHTML = ''; }; clear(document.body);",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.ts",
            "import { unsafeHTML } from 'lit/directives/unsafe-html.js'; export const view = unsafeHTML('<p></p>');",
            None,
        ),
        LIT_PROPS,
    ),
    (
        (
            "src/sibling.ts",
            "import { html } from 'lit'; export const view = (tag: string) => html`<${tag}></${tag}>`; view('p');",
            None,
        ),
        &[("unrendered_components", &["lit"])],
    ),
    (
        (
            "src/sibling.ts",
            "import { html, literal } from 'lit/static-html.js'; export const view = html`<${literal`p`}></${literal`p`}>`;",
            None,
        ),
        &[
            ("absent_component_props", &["lit"]),
            ("unrendered_components", &["lit"]),
        ],
    ),
    // An unknown provider can provide each key.
    (
        (
            "src/sibling.ts",
            "import { provide } from 'vue'; export const set = (key: string) => provide(key, 1); set('x');",
            None,
        ),
        INJECTS,
    ),
    (
        (
            "src/sibling.ts",
            "import { importProvidersFrom } from '@angular/core'; export const providers = importProvidersFrom(globalThis as any);",
            None,
        ),
        INJECTS,
    ),
    // Angular can render an unknown class.
    (
        (
            "src/sibling.ts",
            "export const render = (view: any, type: any) => view.createComponent(type); render({}, 1);",
            None,
        ),
        ANGULAR_RENDERS,
    ),
    (
        (
            "src/sibling.ts",
            "import { Component } from '@angular/core'; @Component({ selector: 'app-sibling', template: `<ng-container *ngComponentOutlet=\"type\" />` }) export class Sibling { type: any; }",
            None,
        ),
        ANGULAR_TEMPLATE_RENDERS,
    ),
    // Too wide: a test renders a known class here.
    (
        (
            "src/angular/card.test.ts",
            "import { TestBed } from '@angular/core/testing'; import { CardComponent } from './card'; TestBed.createComponent(CardComponent);",
            None,
        ),
        ANGULAR_RENDERS,
    ),
    // Code can read each key of the page data.
    (
        (
            "src/sibling.svelte",
            "<script>import { page } from '$app/state'; const keys = Object.values(page.data);</script><p>{keys.length}</p>",
            None,
        ),
        &[("unused_load_data_keys", &["routes"])],
    ),
    // Nuxt registers the components of a directory by name.
    (
        (
            "src/sibling.ts",
            "import { addComponentsDir } from '@nuxt/kit'; addComponentsDir({ path: '~/src', global: true });",
            Some("nuxt"),
        ),
        VUE_CALLERS,
    ),
    // The namespace holds each registered component.
    (
        (
            "src/sibling.ts",
            "import * as components from '#components'; console.log(components);",
            Some("nuxt"),
        ),
        VUE_CALLERS,
    ),
    (
        (
            "src/sibling.ts",
            "export * from '#components';",
            Some("nuxt"),
        ),
        VUE_CALLERS,
    ),
    // A dependency without a file: it compiles Markdown to Vue components.
    (
        ("src/sibling.ts", "export {};", Some("vitepress")),
        VUE_CALLERS,
    ),
];

/// Constructs that hide only the component that the sibling names. Each one can
/// supply the missing prop.
const NAMED_COMPONENT: &[(Sibling, Expected)] = &[
    (
        (
            "src/sibling.tsx",
            "import { Component } from 'react'; import { Card } from './react/Card'; export class Row extends Component { Item = Card; render() { return <this.Item title=\"x\" subtitle=\"y\" />; } } export const view = <Row />;",
            None,
        ),
        &[
            ("absent_component_props", &["react"]),
            ("unused_component_props", &["react"]),
        ],
    ),
    (
        (
            "src/sibling.tsx",
            "import { Component } from 'react'; import { Card } from './react/Card'; export class Row extends Component<any> { render() { return <this.props.item title=\"x\" subtitle=\"y\" />; } } export const view = <Row item={Card} />;",
            None,
        ),
        &[
            ("absent_component_props", &["react"]),
            ("unused_component_props", &["react"]),
        ],
    ),
    (
        (
            "src/sibling.svelte",
            "<script>import Card from './svelte/Card.svelte'; const rows = { card: Card };</script><svelte:component this={rows[globalThis.name]} flag />",
            None,
        ),
        &[("absent_component_props", &["lit", "svelte"])],
    ),
    (
        (
            "src/sibling.svelte",
            "<script>import Card from './svelte/Card.svelte'; import Row from './svelte/Old.svelte';</script><Row item={Card} />",
            None,
        ),
        &[("absent_component_props", &["svelte"])],
    ),
    (
        (
            "src/sibling.svelte",
            "<script>import Card from './svelte/Card.svelte'; import Row from './svelte/Old.svelte';</script>{#if true}{@const Item = Card}<Row item={Item} />{/if}",
            None,
        ),
        &[("absent_component_props", &["svelte"])],
    ),
    (
        (
            "src/sibling.svelte",
            "<script>import Card from './svelte/Card.svelte'; import Row from './svelte/Old.svelte';</script>{#each [Card] as Item}<Row item={Item} />{/each}",
            None,
        ),
        &[("absent_component_props", &["svelte"])],
    ),
    (
        (
            "src/sibling.svelte",
            "<script>import Card from './svelte/Card.svelte'; import Row from './svelte/Old.svelte';</script>{globalThis.register(Card)}<Row />",
            None,
        ),
        &[("absent_component_props", &["svelte"])],
    ),
    (
        (
            "src/sibling.astro",
            "---\nimport Card from './astro/Card.astro';\nconst Row = globalThis.wide ? Card : 'p';\n---\n<Row flag />",
            None,
        ),
        &[("absent_component_props", &["astro"])],
    ),
];

fn named(findings: Expected) -> BTreeSet<Finding> {
    findings
        .iter()
        .flat_map(|(field, folders)| {
            folders
                .iter()
                .map(|folder| ((*field).to_string(), (*folder).to_string()))
        })
        .collect()
}

/// The findings of the base project that `sibling` hides.
fn hidden(sibling: Sibling) -> BTreeSet<Finding> {
    static BASELINE: LazyLock<BTreeSet<Finding>> = LazyLock::new(|| {
        let findings = analyze(EMPTY);
        assert_eq!(
            findings,
            named(BASE_FINDINGS),
            "the base project must report each finding, so that a case can hide it"
        );
        findings
    });
    BASELINE.difference(&analyze(sibling)).cloned().collect()
}

fn assert_hidden(cases: &[(Sibling, Expected)]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|&(sibling, expected)| {
            let hidden = hidden(sibling);
            (hidden != named(expected))
                .then(|| format!("{}\n{}\nhides {hidden:#?}", sibling.0, sibling.1))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "wrong set of hidden findings:\n{}",
        wrong.join("\n\n")
    );
}

#[test]
fn an_isolated_construct_hides_no_finding_of_another_file() {
    let cases: Vec<(Sibling, Expected)> =
        ISOLATED.iter().map(|&sibling| (sibling, &[][..])).collect();
    assert_hidden(&cases);
}

#[test]
fn only_the_listed_constructs_hide_findings_across_the_project() {
    assert_hidden(PROJECT_WIDE);
}

#[test]
fn a_dynamic_tag_hides_the_component_that_its_file_names() {
    assert_hidden(NAMED_COMPONENT);
}
