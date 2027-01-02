#![expect(
    clippy::literal_string_with_formatting_args,
    reason = "JavaScript fixture braces are source syntax"
)]
use super::common::fixture_path;
use fallow_config::{FallowConfig, OutputFormat};

#[test]
fn angular_non_hyphenated_element_selector_supplies_optional_input() {
    let deps = serde_json::json!({"@angular/core":"*"});
    let card = "import {Component,Input} from '@angular/core';@Component({selector:'app-card,card',template:'{{flag}}'})export class Card{@Input()flag?:boolean;}";
    let main = "import {Component} from '@angular/core';import {Card} from './Card';@Component({selector:'app-root',imports:[Card],template:'<app-card/>'})export class App{}";
    let absent = analyze_project(
        deps.clone(),
        "src/main.ts",
        &[("src/main.ts", main), ("src/Card.ts", card)],
    );
    assert_eq!(absent.absent_component_props.len(), 1);
    assert_eq!(absent.absent_component_props[0].prop.prop_name, "flag");
    let supplied = main.replace("<app-card/>", "<app-card/><card [flag]=\"false\"/>");
    let results = analyze_project(
        deps,
        "src/main.ts",
        &[("src/main.ts", &supplied), ("src/Card.ts", card)],
    );
    assert!(
        results.absent_component_props.is_empty(),
        "all declared Angular element selectors must retain supplied inputs"
    );
}

#[test]
fn reports_used_optional_prop_missing_from_known_callers() {
    let root = fixture_path("absent-component-prop");
    let config: FallowConfig = serde_json::from_value(serde_json::json!({
        "rules": { "absent-component-prop": "warn" }
    }))
    .expect("valid rule configuration");
    let config = config.resolve(root, OutputFormat::Human, 4, true, true, None);
    let results = crate::run(&config).expect("analysis succeeds");
    let output = serde_json::to_value(results).expect("results serialize");
    let finding = output
        .get("absent_component_props")
        .and_then(|items| items.as_array())
        .and_then(|items| items.iter().find(|item| item["prop_name"] == "highlight"));
    assert!(
        finding.is_some(),
        "used optional highlight needs a caller-review finding: {output}"
    );
    let finding = finding.unwrap();
    assert_eq!(finding["component_name"], "Card");
    assert_eq!(finding["has_default"], true);
    assert_eq!(finding["line"], 3);
    assert_eq!(finding["inspected_call_sites"][0]["line"], 10);
    assert_eq!(
        output["absent_component_props"].as_array().unwrap().len(),
        1,
        "Parts.Badge can supply label"
    );
}

fn analyze_project(
    deps: serde_json::Value,
    entry: &str,
    files: &[(&str, &str)],
) -> fallow_core::results::AnalysisResults {
    analyze_visible_project(deps, entry, files, true)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "fixture helpers own dependency JSON"
)]
fn analyze_visible_project(
    deps: serde_json::Value,
    entry: &str,
    files: &[(&str, &str)],
    private: bool,
) -> fallow_core::results::AnalysisResults {
    let directory = tempfile::tempdir().expect("temporary application");
    let root = directory.path().to_path_buf();
    std::fs::write(root.join("package.json"), serde_json::json!({"name":"caller-fixture","private":private,"main":entry,"dependencies":deps}).to_string()).unwrap();
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
    let config: FallowConfig = serde_json::from_value(
        serde_json::json!({"entry":[entry],"rules":{"absent-component-prop":"warn"}}),
    )
    .unwrap();
    let mut config = config.resolve(root, OutputFormat::Human, 4, true, true, None);
    config.runtime = config.runtime.with_value(
        fallow_config::ResolvedConfigFlags::AUTO_IMPORTS,
        deps.get("nuxt").is_some(),
    );
    crate::run(&config).expect("private application analysis")
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one table of cross-framework behavior fixtures"
)]
fn supports_framework_contracts_with_supplied_value_controls() {
    let cases = [
        (
            "react",
            "src/main.tsx",
            "src/Card.tsx",
            "import {Card} from './Card'; export const app=<Card title='x' />;",
            "export function Card({flag=false,title}:{flag?:boolean;title:string}){return <p>{flag ? title : ''}</p>}",
            serde_json::json!({"react":"*"}),
        ),
        (
            "preact",
            "src/main.tsx",
            "src/Card.tsx",
            "import {Card} from './Card'; export const app=<Card title='x' />;",
            "import {h} from 'preact'; export function Card({flag=false,title}:{flag?:boolean;title:string}){return <p>{flag ? title : ''}</p>}",
            serde_json::json!({"preact":"*"}),
        ),
        (
            "solid",
            "src/main.tsx",
            "src/Card.tsx",
            "import {Card} from './Card'; export const app=<Card title='x' />;",
            "export function Card({flag=false,title}:{flag?:boolean;title:string}){return <p>{flag ? title : ''}</p>}",
            serde_json::json!({"solid-js":"*"}),
        ),
        (
            "qwik",
            "src/main.tsx",
            "src/Card.tsx",
            "import {Card} from './Card'; export const app=<Card title='x' />;",
            "import {component$} from '@builder.io/qwik'; export const Card=component$<{flag?:boolean;title:string}>(({flag=false,title})=><p>{flag ? title : ''}</p>);",
            serde_json::json!({"@builder.io/qwik":"*"}),
        ),
        (
            "vue",
            "src/main.vue",
            "src/Card.vue",
            "<script setup lang='ts'>import Card from './Card.vue';</script><template><Card title='x' /></template>",
            "<script setup lang='ts'>const {flag=false,title}=defineProps<{flag?:boolean;title:string}>();</script><template><p>{{flag ? title : ''}}</p></template>",
            serde_json::json!({"vue":"*"}),
        ),
        (
            "svelte",
            "src/main.svelte",
            "src/Card.svelte",
            "<script lang='ts'>import Card from './Card.svelte';</script><Card title='x' />",
            "<script lang='ts'>let {flag=false,title}:{flag?:boolean;title:string}=$props();</script><p>{flag ? title : ''}</p>",
            serde_json::json!({"svelte":"*"}),
        ),
        (
            "astro",
            "src/main.astro",
            "src/Card.astro",
            "---\nimport Card from './Card.astro';\n---\n<Card title='x' />",
            "---\ninterface Props {flag?:boolean;title:string}\nconst {flag=false,title}=Astro.props;\n---\n<p>{flag ? title : ''}</p>",
            serde_json::json!({"astro":"*"}),
        ),
        (
            "angular",
            "src/main.ts",
            "src/Card.ts",
            "import {Component} from '@angular/core'; import {Card} from './Card'; @Component({selector:'app-root',imports:[Card],template:`<app-card title='x' />`}) export class App {}",
            "import {Component,Input} from '@angular/core'; @Component({selector:'app-card',template:`{{flag}}`}) export class Card { @Input() flag?:boolean; @Input({required:true}) title!:string; }",
            serde_json::json!({"@angular/core":"*"}),
        ),
        (
            "lit",
            "src/main.ts",
            "src/Card.ts",
            "import {html} from 'lit'; import './Card'; export const view=html`<x-card title='x'></x-card>`;",
            "import {LitElement,html} from 'lit'; import {customElement,property} from 'lit/decorators.js'; @customElement('x-card') export class Card extends LitElement { @property({type:Boolean}) flag?:boolean; render(){return html`<p>${this.flag}</p>`;} }",
            serde_json::json!({"lit":"*"}),
        ),
        (
            "ember",
            "src/main.gts",
            "src/Card.gts",
            "import Card from './Card'; <template><Card @title='x' /></template>",
            "import Component from '@glimmer/component'; interface Signature {Args:{flag?:boolean;title:string}} export default class Card extends Component<Signature> { <template><p>{{@flag}}</p></template> }",
            serde_json::json!({"@glimmer/component":"*"}),
        ),
    ];
    for (framework, entry, component, caller, source, deps) in cases {
        let result = analyze_project(deps.clone(), entry, &[(entry, caller), (component, source)]);
        let flagged: Vec<_> = result
            .absent_component_props
            .iter()
            .map(|finding| {
                (
                    finding.prop.framework.as_str(),
                    finding.prop.prop_name.as_str(),
                )
            })
            .collect();
        assert!(
            flagged.contains(&(framework, "flag")),
            "{framework} used optional input must be inspected: {flagged:?}"
        );
        let supplied = if framework == "ember" {
            caller.replace("@title='x'", "@title='x' @flag={{false}}")
        } else {
            caller.replace("title='x'", "title='x' flag")
        };
        let result = analyze_project(
            deps.clone(),
            entry,
            &[(entry, &supplied), (component, source)],
        );
        assert!(
            !result
                .absent_component_props
                .iter()
                .any(|finding| finding.prop.prop_name == "flag"),
            "{framework} explicit input supplies flag"
        );
        let uncertain = match framework {
            "react" | "preact" | "solid" | "qwik" => {
                caller.replace("title='x'", "title='x' {...opaque}")
            }
            "vue" => caller.replace("title='x'", "title='x' v-bind='opaque'"),
            "svelte" | "astro" => caller.replace("title='x'", "title='x' {...opaque}"),
            "angular" => caller.replace(
                "<app-card title='x' />",
                "<app-card title='x' /><ng-container [ngComponentOutlet]='Card'/>",
            ),
            "lit" => format!(
                "import {{unsafeHTML}} from 'lit/directives/unsafe-html.js';{}",
                caller.replace("</x-card>", "</x-card>${unsafeHTML('<x-card flag/>')}")
            ),
            "ember" => caller.replace("</template>", "{{component Card flag=true}}</template>"),
            _ => unreachable!(),
        };
        let result = analyze_project(deps, entry, &[(entry, &uncertain), (component, source)]);
        assert!(
            result.absent_component_props.is_empty(),
            "{framework} incomplete caller abstains: {:?}",
            result.absent_component_props
        );
    }
}

const OPTIONAL_CARD: &str =
    "export function Card({flag=false}:{flag?:boolean}) {return <p>{flag ? 'yes' : 'no'}</p>}";

#[test]
fn method_signature_props_keep_the_contract_closed() {
    let deps = serde_json::json!({"react":"*"});
    let caller = "import {Card} from './Card';export const app=<Card title='x' onClose={()=>{}}/>;";
    for card in [
        "export function Card({title,onClose,flag}:{title:string;onClose():void;flag?:boolean}){return <p onClick={onClose}>{flag?title:''}</p>}",
        "interface Props{title:string;onClose():void;flag?:boolean}export function Card({title,onClose,flag}:Props){return <p onClick={onClose}>{flag?title:''}</p>}",
        "type Props={title:string;onClose():void;flag?:boolean};export function Card({title,onClose,flag}:Props){return <p onClick={onClose}>{flag?title:''}</p>}",
        "type Props={title:string;onClose():void;onClose(reason:string):void;flag?:boolean};export function Card({title,onClose,flag}:Props){return <p onClick={()=>onClose()}>{flag?title:''}</p>}",
    ] {
        assert_flagged(&analyze_project(
            deps.clone(),
            "src/main.tsx",
            &[("src/main.tsx", caller), ("src/Card.tsx", card)],
        ));
    }
    let optional_method = "export function Card({flag}:{flag?():void}){return <p onClick={flag}/>}";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[
            (
                "src/main.tsx",
                "import {Card} from './Card';export const app=<Card/>;",
            ),
            ("src/Card.tsx", optional_method),
        ],
    ));
    let supplied = analyze_project(
        deps,
        "src/main.tsx",
        &[
            (
                "src/main.tsx",
                "import {Card} from './Card';export const app=<Card flag={()=>{}}/>;",
            ),
            ("src/Card.tsx", optional_method),
        ],
    );
    assert!(
        supplied.absent_component_props.is_empty(),
        "a supplied optional method is not absent: {:?}",
        supplied.absent_component_props
    );
}

#[test]
fn unrelated_dom_query_in_caller_does_not_hide_react_props() {
    let deps = serde_json::json!({"react":"*"});
    for helper in [
        "document.getElementById('header')?.getBoundingClientRect().bottom",
        "document.querySelector('.header')?.getBoundingClientRect().bottom",
        "document.querySelectorAll('.row').length",
        "document.createElement('div').tagName",
        "document.body.querySelector('.header')",
        "document.body.setAttribute('data-x','1')",
        "document.body.innerHTML",
    ] {
        let caller = format!(
            "import {{Card}} from './Card';const headerBottom=()=>{helper};export const app=<><Card/>{{headerBottom()}}</>;"
        );
        assert_flagged(&analyze_project(
            deps.clone(),
            "src/main.tsx",
            &[("src/main.tsx", &caller), ("src/Card.tsx", OPTIONAL_CARD)],
        ));
    }
    // A DOM query can still set a property on a custom element, so Lit abstains.
    let lit = "import {LitElement,html} from 'lit';import {customElement,property} from 'lit/decorators.js';@customElement('x-card')export class Card extends LitElement{@property({type:Boolean})flag?:boolean;render(){return html`<p>${this.flag}</p>`;}}";
    let view =
        "import {html} from 'lit';import './Card';export const view=html`<x-card></x-card>`;";
    let lit_deps = serde_json::json!({"lit":"*"});
    assert_flagged(&analyze_project(
        lit_deps.clone(),
        "src/main.ts",
        &[("src/main.ts", view), ("src/Card.ts", lit)],
    ));
    let queried = format!("{view}document.getElementById('card').flag=true;");
    let result = analyze_project(
        lit_deps,
        "src/main.ts",
        &[("src/main.ts", &queried), ("src/Card.ts", lit)],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "a DOM query keeps Lit elements uncertain: {:?}",
        result.absent_component_props
    );
}

#[test]
fn dom_query_keeps_imported_svelte_custom_element_uncertain() {
    let deps = serde_json::json!({"svelte":"*"});
    let card = "<svelte:options customElement=\"x-card\" />\n<script>export let flag = false; export let title = '';</script>\n<p>{title}{flag}</p>";
    let app = "<script>import Card from './Card.svelte';</script><Card title=\"x\" />";
    let main = "import App from './App.svelte';import './Card.svelte';export const app=App;";
    assert!(
        analyze_project(
            deps.clone(),
            "src/main.ts",
            &[
                ("src/main.ts", main),
                ("src/App.svelte", app),
                ("src/Card.svelte", card),
            ],
        )
        .absent_component_props
        .iter()
        .any(|finding| finding.prop.prop_name == "flag"),
        "the never-passed Svelte prop is absent without a DOM query"
    );
    let queried =
        format!("{main}const el=document.getElementById('card');if(el)(el as any).flag=true;");
    let result = analyze_project(
        deps,
        "src/main.ts",
        &[
            ("src/main.ts", &queried),
            ("src/App.svelte", app),
            ("src/Card.svelte", card),
        ],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "a DOM query can set props on a Svelte custom element: {:?}",
        result.absent_component_props
    );
}

fn assert_flagged(results: &fallow_core::results::AnalysisResults) {
    assert!(
        results.absent_component_props.iter().any(
            |finding| finding.prop.component_name == "Card" && finding.prop.prop_name == "flag"
        ),
        "Card.flag positive control: {:?}",
        results.absent_component_props
    );
}

#[test]
fn canonical_alias_default_namespace_and_shadowed_bindings() {
    for caller in [
        "import {Public as Alias} from './barrel'; export const app=<Alias/>;",
        "import Alias from './default'; export const app=<Alias/>;",
        "import * as Parts from './barrel'; export const app=<Parts.Public/>;",
        "import {Card} from './Card'; const Alias=Card; export const app=<Alias/>;",
        "import {Card} from './Card'; export const app=<Card/>; export function Shadow(Card:()=>unknown){return <Card flag/>}",
    ] {
        let result = analyze_project(
            serde_json::json!({"react":"*"}),
            "src/main.tsx",
            &[
                ("src/main.tsx", caller),
                ("src/Card.tsx", OPTIONAL_CARD),
                ("src/barrel.ts", "export {Card as Public} from './Card';"),
                (
                    "src/default.ts",
                    "import {Card} from './Card'; export default Card;",
                ),
            ],
        );
        assert_flagged(&result);
        assert!(
            result
                .absent_component_props
                .iter()
                .flat_map(|finding| &finding.actions)
                .all(|action| !action.is_auto_fixable()),
            "candidate actions remain manual"
        );
    }
}

#[test]
fn supplied_names_and_opaque_consumers_fail_closed() {
    let deps = serde_json::json!({"react":"*"});
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[
            (
                "src/main.tsx",
                "import {Card} from './Card';export const app=<Card/>;",
            ),
            ("src/Card.tsx", OPTIONAL_CARD),
        ],
    ));
    for caller in [
        "import {Card} from './Card';export const app=<><Card/><Card flag={false}/></>;",
        "import {Card} from './Card';export const app=<><Card/><Card flag={undefined}/></>;",
        "import {Card} from './Card';const supplied={...{flag:false}};export const app=<Card {...supplied}/>;",
        "import {Card} from './Card';const supplied={};Object.assign(supplied,{flag:true});export const app=<Card {...supplied}/>;",
        "import {Card} from './Card';export const app=<Card/>;export const registry={Card};",
        "import {Card} from './Card';export const app=<Card/>;export const lazy=()=>import('./Card');",
        "import * as Parts from './Card';export const app=<Parts.Card/>;export const registry=Parts;",
    ] {
        let result = analyze_project(
            deps.clone(),
            "src/main.tsx",
            &[("src/main.tsx", caller), ("src/Card.tsx", OPTIONAL_CARD)],
        );
        assert!(
            result.absent_component_props.is_empty(),
            "supply or uncertain consumer blocks absence: {caller} -> {:?}",
            result.absent_component_props
        );
    }
}

#[test]
fn ambiguous_barrel_consumer_does_not_disappear_beside_direct_caller() {
    let deps = serde_json::json!({"react":"*"});
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[
            (
                "src/main.tsx",
                "import {Card} from './Card';export const app=<Card/>;",
            ),
            ("src/Card.tsx", OPTIONAL_CARD),
        ],
    ));
    let result = analyze_project(
        deps,
        "src/main.tsx",
        &[
            (
                "src/main.tsx",
                "import {Card} from './Card';import {Card as Ambiguous} from './barrel';export const app=<><Card/><Ambiguous flag/></>;",
            ),
            ("src/Card.tsx", OPTIONAL_CARD),
            ("src/Other.tsx", OPTIONAL_CARD),
            (
                "src/barrel.ts",
                "export * from './Card';export * from './Other';",
            ),
        ],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "ambiguous supplied caller leaves consumer set open: {:?}",
        result.absent_component_props
    );
}

#[test]
fn mixed_jsx_runtimes_require_declaration_framework_provenance() {
    let caller = "import {Card} from './Card';export const app=<Card/>;";
    assert_flagged(&analyze_project(
        serde_json::json!({"react":"*"}),
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", OPTIONAL_CARD)],
    ));
    let result = analyze_project(
        serde_json::json!({"react":"*","solid-js":"*"}),
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", OPTIONAL_CARD)],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "bare JSX in mixed runtimes must abstain: {:?}",
        result.absent_component_props
    );
    let proven = format!("import type {{ReactNode}} from 'react';{OPTIONAL_CARD}");
    assert_flagged(&analyze_project(
        serde_json::json!({"react":"*","solid-js":"*"}),
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", &proven)],
    ));
}

#[test]
fn angular_external_template_read_belongs_to_its_component() {
    let deps = serde_json::json!({"@angular/core":"*"});
    let app = "import {Component} from '@angular/core';import {Card} from './Card';@Component({selector:'app-root',imports:[Card],template:`<app-card/>`})export class App{}";
    let card = "import {Component,Input} from '@angular/core';@Component({selector:'app-card',templateUrl:'./card.html'})export class Card{@Input()flag?:boolean;}";
    let result = analyze_project(
        deps.clone(),
        "src/main.ts",
        &[
            ("src/main.ts", app),
            ("src/Card.ts", card),
            ("src/card.html", "<p>{{flag}}</p>"),
        ],
    );
    assert_flagged(&result);
    let wrong_owner = "import {Component,Input} from '@angular/core';@Component({selector:'app-card',template:`<p>unused</p>`})export class Card{@Input()flag?:boolean;}@Component({selector:'app-other',templateUrl:'./other.html'})export class Other{}";
    let result = analyze_project(
        deps,
        "src/main.ts",
        &[
            ("src/main.ts", app),
            ("src/Card.ts", wrong_owner),
            ("src/other.html", "<p>{{flag}}</p>"),
        ],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "another class template cannot establish Card.flag read: {:?}",
        result.absent_component_props
    );
}

#[test]
fn nuxt_synthetic_auto_imports_preserve_identity_and_collision_uncertainty() {
    let deps = serde_json::json!({"nuxt":"*","vue":"*"});
    let component = "<script setup lang='ts'>const {flag=false}=defineProps<{flag?:boolean}>();</script><template><p>{{flag}}</p></template>";
    let app = "<template><Card/></template>";
    let result = analyze_project(
        deps.clone(),
        "app.vue",
        &[("app.vue", app), ("components/Card.vue", component)],
    );
    assert_flagged(&result);
    let app = "<script setup lang='ts'>import Card from './components/foo/Card.vue';</script><template><Card/><FooCard flag/></template>";
    let result = analyze_project(
        deps,
        "app.vue",
        &[
            ("app.vue", app),
            ("components/foo/Card.vue", component),
            ("components/FooCard.vue", component),
        ],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "ambiguous synthetic consumer cannot disappear beside a direct known caller: {:?}",
        result.absent_component_props
    );
}

#[test]
fn duplicate_selector_without_contract_leaves_consumer_identity_open() {
    let deps = serde_json::json!({"@angular/core":"*"});
    let app = "import {Component} from '@angular/core';import {Card,Other} from './Card';@Component({selector:'app-root',imports:[Card,Other],template:`<app-card/>`})export class App{}";
    let card = "import {Component,Input} from '@angular/core';@Component({selector:'app-card',template:`{{flag}}`})export class Card{@Input()flag?:boolean;}";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.ts",
        &[("src/main.ts", app), ("src/Card.ts", card)],
    ));
    let duplicate =
        format!("{card}@Component({{selector:'app-card',template:''}})export class Other{{}}");
    let result = analyze_project(
        deps,
        "src/main.ts",
        &[("src/main.ts", app), ("src/Card.ts", &duplicate)],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "selector ambiguity includes components without optional inputs"
    );
}

#[test]
fn glimmer_dynamic_component_caller_abstains_beside_static_caller() {
    let deps = serde_json::json!({"@glimmer/component":"*"});
    let card = "import Component from '@glimmer/component';interface Signature{Args:{flag?:boolean}}export default class Card extends Component<Signature>{<template>{{@flag}}</template>}";
    let positive = "import Card from './Card';<template><Card/></template>";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.gts",
        &[("src/main.gts", positive), ("src/Card.gts", card)],
    ));
    let dynamic =
        "import Card from './Card';<template><Card/>{{component Card flag=true}}</template>";
    let result = analyze_project(
        deps,
        "src/main.gts",
        &[("src/main.gts", dynamic), ("src/Card.gts", card)],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "unmodeled component helper keeps Glimmer consumers open"
    );
}

#[test]
fn suppression_default_off_and_legacy_rule_remain_distinct() {
    let root = fixture_path("absent-component-prop");
    let default = FallowConfig::default().resolve(root, OutputFormat::Human, 4, true, true, None);
    assert!(
        crate::run(&default)
            .unwrap()
            .absent_component_props
            .is_empty(),
        "advisory category defaults off"
    );
    let deps = serde_json::json!({"react":"*"});
    let caller = "import {Card} from './Card';export const app=<Card/>;";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", OPTIONAL_CARD)],
    ));
    let suppressed = "export function Card({flag=false}: {\n// fallow-ignore-next-line absent-component-prop\nflag?:boolean\n}){return <p>{flag ? 'yes' : 'no'}</p>}";
    let result = analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", suppressed)],
    );
    assert!(result.absent_component_props.is_empty());
    assert!(
        result.stale_suppressions.is_empty(),
        "active declaration suppression is consumed"
    );
    let unused = "export function Card({flag=false}:{flag?:boolean}){return <p/>}";
    let local_unused = format!(
        "{};export const app=<Card/>;",
        unused.replace("export function", "function")
    );
    let result = analyze_project(deps, "src/main.tsx", &[("src/main.tsx", &local_unused)]);
    assert!(
        result.absent_component_props.is_empty(),
        "unread input belongs to old rule"
    );
    assert!(
        result
            .unused_component_props
            .iter()
            .any(|finding| finding.prop.prop_name == "flag"),
        "old unused-input finding is preserved"
    );
}

#[test]
fn lit_attributes_follow_html_case_and_property_binding_semantics() {
    let deps = serde_json::json!({"lit":"*"});
    let source = "import {LitElement,html} from 'lit';import {customElement,property} from 'lit/decorators.js';@customElement('x-card')export class Card extends LitElement{@property({type:Boolean})flag?:boolean;render(){return html`<p>${this.flag}</p>`;}}";
    let caller =
        "import {html} from 'lit';import './Card';export const view=html`<x-card></x-card>`;";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.ts",
        &[("src/main.ts", caller), ("src/Card.ts", source)],
    ));
    for attribute in ["FLAG", ".flag=${false}"] {
        let supplied = caller.replace("<x-card>", &format!("<x-card {attribute}>"));
        let result = analyze_project(
            deps.clone(),
            "src/main.ts",
            &[("src/main.ts", &supplied), ("src/Card.ts", source)],
        );
        assert!(
            result.absent_component_props.is_empty(),
            "HTML attribute/property supplies flag: {attribute}"
        );
    }
    let uppercase = caller.replace("</x-card>", "</x-card><X-CARD FLAG></X-CARD>");
    assert!(
        analyze_project(
            deps.clone(),
            "src/main.ts",
            &[("src/main.ts", &uppercase), ("src/Card.ts", source)]
        )
        .absent_component_props
        .is_empty(),
        "uppercase HTML tag supply remains visible"
    );
    for options in ["attribute:'data-flag'", "attribute:false"] {
        let source = source.replace("type:Boolean", options);
        let ordinary = caller.replace("<x-card>", "<x-card flag>");
        assert_flagged(&analyze_project(
            deps.clone(),
            "src/main.ts",
            &[("src/main.ts", &ordinary), ("src/Card.ts", &source)],
        ));
        let property = caller.replace("<x-card>", "<x-card .flag=${false}>");
        let result = analyze_project(
            deps.clone(),
            "src/main.ts",
            &[("src/main.ts", &property), ("src/Card.ts", &source)],
        );
        assert!(
            result.absent_component_props.is_empty(),
            "direct property binding supplies flag with {options}"
        );
    }
}

#[test]
fn public_package_namespace_and_framework_default_entry_are_excluded() {
    let deps = serde_json::json!({"react":"*"});
    let main = "import {Card} from './Card';export const app=<Card/>;export * as Components from './Card';";
    let private = analyze_visible_project(
        deps.clone(),
        "src/main.tsx",
        &[("src/main.tsx", main), ("src/Card.tsx", OPTIONAL_CARD)],
        true,
    );
    assert_flagged(&private);
    let public = analyze_visible_project(
        deps,
        "src/main.tsx",
        &[("src/main.tsx", main), ("src/Card.tsx", OPTIONAL_CARD)],
        false,
    );
    assert!(
        public.absent_component_props.is_empty(),
        "public namespace component API remains open"
    );
    let entry = "<script setup lang='ts'>import Card from './Card.vue';const {flag=false}=defineProps<{flag?:boolean}>();</script><template><p>{{flag}}</p><Card/></template>";
    let card = "<script setup lang='ts'>const {flag=false}=defineProps<{flag?:boolean}>();</script><template><p>{{flag}}</p></template>";
    let result = analyze_project(
        serde_json::json!({"vue":"*"}),
        "src/main.vue",
        &[("src/main.vue", entry), ("src/Card.vue", card)],
    );
    assert_flagged(&result);
    assert!(
        !result
            .absent_component_props
            .iter()
            .any(|finding| finding.prop.component_name == "main"),
        "framework entry receives injected inputs"
    );
}

#[test]
fn required_inputs_and_children_keep_distinct_semantics() {
    let deps = serde_json::json!({"react":"*"});
    let card = "export function Card({flag,title,children}:{flag?:boolean;title:string;children?:unknown}) {return <p>{flag ? title : children}</p>}";
    let caller = "import {Card} from './Card';export const app=<Card>text</Card>;";
    let result = analyze_project(
        deps,
        "src/main.tsx",
        &[("src/main.tsx", caller), ("src/Card.tsx", card)],
    );
    assert_flagged(&result);
    assert!(
        !result
            .absent_component_props
            .iter()
            .any(|finding| matches!(finding.prop.prop_name.as_str(), "children" | "title")),
        "children supplied and required title excluded"
    );
}

#[test]
fn mixed_markup_custom_element_consumers_are_retained_or_uncertain() {
    let card = "import {LitElement,html} from 'lit';import {customElement,property} from 'lit/decorators.js';@customElement('x-card')export class Card extends LitElement{@property({type:Boolean})flag?:boolean;render(){return html`<p>${this.flag}</p>`;}}";
    let caller =
        "import {html} from 'lit';import './Card';export const view=html`<x-card></x-card>`;";
    assert_flagged(&analyze_project(
        serde_json::json!({"lit":"*"}),
        "src/main.ts",
        &[("src/main.ts", caller), ("src/Card.ts", card)],
    ));
    for (file, source, deps) in [
        (
            "src/view.astro",
            "<x-card flag/>",
            serde_json::json!({"lit":"*","astro":"*"}),
        ),
        (
            "src/view.vue",
            "<template><x-card flag/></template>",
            serde_json::json!({"lit":"*","vue":"*"}),
        ),
        (
            "src/view.svelte",
            "<x-card flag/>",
            serde_json::json!({"lit":"*","svelte":"*"}),
        ),
        (
            "src/view.tsx",
            "export const view=<x-card flag/>;",
            serde_json::json!({"lit":"*","react":"*"}),
        ),
    ] {
        let main = format!("import './{}';{caller}", file.strip_prefix("src/").unwrap());
        let result = analyze_project(
            deps,
            "src/main.ts",
            &[
                ("src/main.ts", &main),
                ("src/Card.ts", card),
                (file, source),
            ],
        );
        assert!(
            result.absent_component_props.is_empty(),
            "mixed {file} custom-element caller must not disappear: {:?}",
            result.absent_component_props
        );
    }
}

#[test]
fn cached_optional_input_evidence_matches_fresh_analysis() {
    let root = fixture_path("absent-component-prop");
    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().to_path_buf();
    std::fs::create_dir_all(target.join("src")).unwrap();
    for path in ["package.json", "src/main.tsx", "src/Card.tsx"] {
        std::fs::copy(root.join(path), target.join(path)).unwrap();
    }
    let config: FallowConfig =
        serde_json::from_value(serde_json::json!({"rules":{"absent-component-prop":"warn"}}))
            .unwrap();
    let config = config.resolve(target, OutputFormat::Human, 4, false, true, None);
    let cold = crate::run(&config).unwrap();
    let warm = crate::run(&config).unwrap();
    assert!(
        cold.absent_component_props
            .iter()
            .any(|finding| finding.prop.prop_name == "highlight"),
        "cold run is a substantive positive"
    );
    assert_eq!(
        serde_json::to_value(cold.absent_component_props).unwrap(),
        serde_json::to_value(warm.absent_component_props).unwrap(),
        "cached facts preserve caller/default/declaration evidence"
    );
}

#[test]
fn component_values_forwarded_through_template_arguments_are_opaque_consumers() {
    let cases = [
        (
            "src/main.vue",
            "src/Card.vue",
            "src/Child.vue",
            "<script setup>import Card from './Card.vue';import Child from './Child.vue';</script><template><Card/><Child :renderer='Card'/></template>",
            "<script setup lang='ts'>const {flag=false}=defineProps<{flag?:boolean}>();</script><template>{{flag}}</template>",
            "<template/>",
            serde_json::json!({"vue":"*"}),
        ),
        (
            "src/main.svelte",
            "src/Card.svelte",
            "src/Child.svelte",
            "<script>import Card from './Card.svelte';import Child from './Child.svelte';</script><Card/><Child renderer={Card}/>",
            "<script lang='ts'>let {flag=false}:{flag?:boolean}=$props();</script>{flag}",
            "<p/>",
            serde_json::json!({"svelte":"*"}),
        ),
        (
            "src/main.gts",
            "src/Card.gts",
            "src/Child.gts",
            "import Card from './Card';import Child from './Child';<template><Card/><Child @renderer={{Card}}/></template>",
            "import Component from '@glimmer/component';interface Signature{Args:{flag?:boolean}}export default class Card extends Component<Signature>{<template>{{@flag}}</template>}",
            "import Component from '@glimmer/component';export default class Child extends Component{}",
            serde_json::json!({"@glimmer/component":"*"}),
        ),
    ];
    for (entry, card, child, caller, source, child_source, deps) in cases {
        let positive = caller
            .replace(":renderer='Card'", "title='text'")
            .replace("renderer={Card}", "title='text'")
            .replace("@renderer={{Card}}", "@title='text'");
        assert_flagged(&analyze_project(
            deps.clone(),
            entry,
            &[(entry, &positive), (card, source), (child, child_source)],
        ));
        let result = analyze_project(
            deps,
            entry,
            &[(entry, caller), (card, source), (child, child_source)],
        );
        assert!(
            result.absent_component_props.is_empty(),
            "template forwarding cannot establish closed consumers: {entry}"
        );
    }
}

#[test]
fn unknown_lit_attribute_contract_abstains_with_known_caller_control() {
    let deps = serde_json::json!({"lit":"*"});
    let source = "import {LitElement,html} from 'lit';import {customElement,property} from 'lit/decorators.js';@customElement('x-card')export class Card extends LitElement{@property({attribute:'show'})flag?:boolean;render(){return html`<p>${this.flag}</p>`;}}";
    let caller =
        "import {html} from 'lit';import './Card';export const view=html`<x-card></x-card>`;";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.ts",
        &[("src/main.ts", caller), ("src/Card.ts", source)],
    ));
    let unknown = source.replace("attribute:'show'", "attribute:computedAlias");
    let result = analyze_project(
        deps,
        "src/main.ts",
        &[("src/main.ts", caller), ("src/Card.ts", &unknown)],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "unknown runtime attribute alias cannot imply absence"
    );
}

#[test]
fn dynamic_template_alias_preserves_cross_framework_import_uncertainty() {
    let deps = serde_json::json!({"react":"*","vue":"*"});
    let main = "import {Card} from './Card';import './view.vue';export const app=<Card/>;";
    let view = "<script setup>import {Card} from './Card';const chosen=Card;</script><template><component :is='chosen' flag/></template>";
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[
            ("src/main.tsx", main),
            ("src/Card.tsx", OPTIONAL_CARD),
            ("src/view.vue", "<template/>"),
        ],
    ));
    let result = analyze_project(
        deps,
        "src/main.tsx",
        &[
            ("src/main.tsx", main),
            ("src/Card.tsx", OPTIONAL_CARD),
            ("src/view.vue", view),
        ],
    );
    assert!(
        result.absent_component_props.is_empty(),
        "dynamic alias must not hide a possible cross-framework caller"
    );
}

#[test]
fn angular_bound_component_values_are_opaque_consumers() {
    let deps = serde_json::json!({"@angular/core":"*"});
    let card = "import {Component,Input} from '@angular/core';@Component({selector:'x-card',template:'{{flag}}'})export class Card{@Input()flag?:boolean;}";
    let main = "import {Component} from '@angular/core';import {Card} from './Card';@Component({selector:'x-app',imports:[Card],template:'<x-card/><child [renderer]=\"Card\"/>'})export class App{}";
    let positive = main.replace("[renderer]=\"Card\"", "title=\"text\"");
    assert_flagged(&analyze_project(
        deps.clone(),
        "src/main.ts",
        &[("src/main.ts", &positive), ("src/Card.ts", card)],
    ));
    assert!(
        analyze_project(
            deps,
            "src/main.ts",
            &[("src/main.ts", main), ("src/Card.ts", card)]
        )
        .absent_component_props
        .is_empty(),
        "a bound component value can receive props outside static callers"
    );
}

#[test]
fn immutable_template_aliases_forwarded_to_external_consumers_are_opaque() {
    let cases = [
        (
            "src/main.vue",
            "src/Card.vue",
            "<script setup>import Card from './Card.vue';import Child from 'external-renderer';const chosen=Card;</script><template><Card/><Child :renderer='chosen'/></template>",
            "<script setup lang='ts'>const {flag=false}=defineProps<{flag?:boolean}>();</script><template>{{flag}}</template>",
            serde_json::json!({"vue":"*"}),
        ),
        (
            "src/main.svelte",
            "src/Card.svelte",
            "<script>import Card from './Card.svelte';import Child from 'external-renderer';const chosen=Card;</script><Card/><Child renderer={chosen}/>",
            "<script lang='ts'>let {flag=false}:{flag?:boolean}=$props();</script>{flag}",
            serde_json::json!({"svelte":"*"}),
        ),
        (
            "src/main.gts",
            "src/Card.gts",
            "import Card from './Card';import Child from 'external-renderer';const chosen=Card;<template><Card/><Child @renderer={{chosen}}/></template>",
            "import Component from '@glimmer/component';interface Signature{Args:{flag?:boolean}}export default class Card extends Component<Signature>{<template>{{@flag}}</template>}",
            serde_json::json!({"@glimmer/component":"*"}),
        ),
    ];
    for (entry, path, source, card, deps) in cases {
        let positive = source
            .replace(":renderer='chosen'", "title='text'")
            .replace("renderer={chosen}", "title='text'")
            .replace("@renderer={{chosen}}", "@title='text'");
        assert_flagged(&analyze_project(
            deps.clone(),
            entry,
            &[(entry, &positive), (path, card)],
        ));
        assert!(
            analyze_project(deps, entry, &[(entry, source), (path, card)])
                .absent_component_props
                .is_empty(),
            "opaque template alias consumer: {entry}"
        );
    }
}

#[test]
fn vue_template_text_and_unrelated_bindings_do_not_hide_absent_props() {
    let deps = serde_json::json!({"vue":"*"});
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let app = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice /><p>First | Second</p><p>as function =></p><div v-for='item in items'>{{ item }}</div><button @click='() => handle()'>{{ a || b }}</button></template>";
    let result = analyze_project(
        deps.clone(),
        "src/App.vue",
        &[("src/App.vue", app), ("src/Notice.vue", notice)],
    );
    assert_eq!(
        result
            .absent_component_props
            .iter()
            .map(|f| f.prop.prop_name.as_str())
            .collect::<Vec<_>>(),
        vec!["detail"]
    );
    // Quiet controls: genuine shadowing by v-for or v-slot keeps Notice uncertain.
    for shadowed in [
        "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><div v-for='Notice in items'><Notice /></div></template>",
        "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Slot v-slot='{ Notice }'><Notice /></Slot></template>",
        "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Slot #default='Notice'><Notice /></Slot></template>",
    ] {
        assert!(
            analyze_project(
                deps.clone(),
                "src/App.vue",
                &[("src/App.vue", shadowed), ("src/Notice.vue", notice)],
            )
            .absent_component_props
            .is_empty(),
            "shadowed Vue binding must abstain: {shadowed}"
        );
    }
}

#[test]
fn vue_builtin_and_unrelated_unresolved_tags_do_not_hide_absent_props() {
    let deps = serde_json::json!({"vue":"*"});
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let app = "<script setup lang='ts'>import Notice from './Notice.vue'; import Aside from './Aside.vue';</script><template><Notice /><Aside /></template>";
    for aside in [
        "<template><Transition><p>Ready</p></Transition></template>",
        "<template><KeepAlive><p>Ready</p></KeepAlive></template>",
        "<template><router-view /><v-icon /><status-dot /></template>",
    ] {
        let result = analyze_project(
            deps.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Notice.vue", notice),
                ("src/Aside.vue", aside),
            ],
        );
        assert_eq!(
            result
                .absent_component_props
                .iter()
                .map(|f| f.prop.prop_name.as_str())
                .collect::<Vec<_>>(),
            vec!["detail"],
            "unrelated Vue tag must not hide Notice.detail: {aside}"
        );
    }
    // Quiet controls: an unresolved tag matching Notice (direct or directory-prefixed) abstains.
    for matching in [
        "<template><Notice detail /></template>",
        "<template><ui-notice detail /></template>",
    ] {
        assert!(
            analyze_project(
                deps.clone(),
                "src/App.vue",
                &[
                    ("src/App.vue", app),
                    ("src/Notice.vue", notice),
                    ("src/Aside.vue", matching),
                ],
            )
            .absent_component_props
            .is_empty(),
            "matching unresolved Vue tag must abstain: {matching}"
        );
    }
}

#[test]
fn vue_kebab_client_namespace_and_alias_tags_stay_quiet() {
    let deps = serde_json::json!({"vue":"*"});
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let app = "<script setup lang='ts'>import Notice from './Notice.vue'; import Aside from './Aside.vue';</script><template><Notice /><Aside /></template>";
    let kebab_app = "<script setup lang='ts'>import StatusDot from './components/status-dot.vue'; import Aside from './Aside.vue';</script><template><StatusDot /><Aside /></template>";
    for aside in [
        "<template><StatusDot detail /></template>",
        "<template><status-dot detail /></template>",
    ] {
        assert!(
            analyze_project(
                deps.clone(),
                "src/App.vue",
                &[
                    ("src/App.vue", kebab_app),
                    ("src/components/status-dot.vue", notice),
                    ("src/Aside.vue", aside),
                ],
            )
            .absent_component_props
            .is_empty(),
            "kebab-case Vue file matched by unresolved tag must abstain: {aside}"
        );
    }
    // Mode-suffixed `.client.vue` file matched by unresolved `<Notice detail />`.
    let client_app = "<script setup lang='ts'>import Notice from './Notice.client.vue'; import Aside from './Aside.vue';</script><template><Notice /><Aside /></template>";
    assert!(
        analyze_project(
            deps.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", client_app),
                ("src/Notice.client.vue", notice),
                ("src/Aside.vue", "<template><Notice detail /></template>"),
            ],
        )
        .absent_component_props
        .is_empty(),
        "mode-suffixed .client.vue matched by unresolved tag must abstain"
    );
    // Namespace component tag `<UI.Alert detail />` and local script alias `const Lazy = X; <Lazy detail />`.
    assert!(
        analyze_project(
            deps.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Notice.vue", notice),
                ("src/ui.ts", "export { default as Alert } from './Notice.vue';"),
                (
                    "src/Aside.vue",
                    "<script setup lang='ts'>import * as UI from './ui';</script><template><UI.Alert detail /></template>",
                ),
            ],
        )
        .absent_component_props
        .is_empty(),
        "namespace component tag supplying detail must stay quiet"
    );
    assert!(
        analyze_project(
            deps,
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Notice.vue", notice),
                (
                    "src/Aside.vue",
                    "<script setup lang='ts'>import X from './Notice.vue'; const Lazy = X;</script><template><Lazy detail /></template>",
                ),
            ],
        )
        .absent_component_props
        .is_empty(),
        "local script alias supplying detail must stay quiet"
    );
}

#[test]
fn vue_native_only_component_is_preserves_absent_props() {
    let deps = serde_json::json!({"vue":"*"});
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let app = "<script setup lang='ts'>import Notice from './Notice.vue'; import Aside from './Aside.vue';</script><template><Notice /><Aside /></template>";
    for aside in [
        "<script setup lang='ts'>const compact = Math.random() > 0.5;</script><template><component :is=\"compact ? 'label' : 'span'\">Title</component></template>",
        "<template><component is='button' /></template>",
        "<template><component :is=\"'button'\" /></template>",
    ] {
        let result = analyze_project(
            deps.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Notice.vue", notice),
                ("src/Aside.vue", aside),
            ],
        );
        assert_eq!(
            result
                .absent_component_props
                .iter()
                .map(|f| f.prop.prop_name.as_str())
                .collect::<Vec<_>>(),
            vec!["detail"],
            "native-only <component is> must not hide Notice.detail: {aside}"
        );
    }
    // Quiet controls: a named dynamic tag targeting Notice, or a dynamic tag in
    // a file that imports Notice, abstains.
    for dynamic_aside in [
        "<script setup lang='ts'>import Notice from './Notice.vue'; const tag = getTag();</script><template><component :is='tag' /></template>",
        "<template><component is='vue:Notice' /></template>",
        "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><component :is=\"'label'\" v-bind='attrs' /></template>",
    ] {
        assert!(
            analyze_project(
                deps.clone(),
                "src/App.vue",
                &[
                    ("src/App.vue", app),
                    ("src/Notice.vue", notice),
                    ("src/Aside.vue", dynamic_aside),
                ],
            )
            .absent_component_props
            .is_empty(),
            "dynamic <component is> must abstain: {dynamic_aside}"
        );
    }
}

#[test]
fn vue_local_interface_and_static_props_member_reads_report_exact_props() {
    let deps = serde_json::json!({"vue":"*"});
    let app = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice label='Hi' /></template>";
    // Issue #7904: bare template read and static props.detail read with local interface.
    for notice in [
        "<script setup lang='ts'>interface Props { label: string; detail?: boolean; spare?: string; } const props = defineProps<Props>(); const title = props.label;</script><template><span v-if='detail'>{{ title }}</span></template>",
        "<script setup lang='ts'>interface Props { label: string; detail?: boolean; spare?: string; } const props = defineProps<Props>(); const title = props.label;</script><template><span v-if='props.detail'>{{ title }}</span></template>",
    ] {
        let result = analyze_project(
            deps.clone(),
            "src/App.vue",
            &[("src/App.vue", app), ("src/Notice.vue", notice)],
        );
        assert_eq!(
            result
                .absent_component_props
                .iter()
                .map(|f| f.prop.prop_name.as_str())
                .collect::<Vec<_>>(),
            vec!["detail"],
            "only read optional prop detail should be reported: {notice}"
        );
    }
    // Issue #7905: inline defineProps with static props.detail reports absent detail and unused spare.
    let inline_notice = "<script setup lang='ts'>const props = defineProps<{ detail?: boolean; spare?: string }>();</script><template><span v-if='props.detail'>Details</span></template>";
    let inline_app = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice /></template>";
    let result = analyze_project(
        deps.clone(),
        "src/App.vue",
        &[
            ("src/App.vue", inline_app),
            ("src/Notice.vue", inline_notice),
        ],
    );
    assert_eq!(
        result
            .absent_component_props
            .iter()
            .map(|f| f.prop.prop_name.as_str())
            .collect::<Vec<_>>(),
        vec!["detail"]
    );
    assert_eq!(
        result
            .unused_component_props
            .iter()
            .map(|p| p.prop.prop_name.as_str())
            .collect::<Vec<_>>(),
        vec!["spare"]
    );
    // Quiet controls: whole-object uses in template or script, and shadowed script bindings, remain quiet.
    for quiet_notice in [
        "<script setup lang='ts'>const props = defineProps<{ detail?: boolean; spare?: string }>();</script><template><pre>{{ JSON.stringify(props) }}</pre></template>",
        "<script setup lang='ts'>const props = defineProps<{ detail?: boolean; spare?: string }>();</script><template><div v-bind='props' /></template>",
        "<script setup lang='ts'>interface Props { label: string; detail?: boolean; } const props = defineProps<Props>(); const refs = toRefs(props);</script><template><span v-if='detail'>{{ refs }}</span></template>",
        "<script setup lang='ts'>interface Props { label: string; detail?: boolean; } const props = defineProps<Props>();</script><template><div v-bind='$attrs' /><span v-if='props.detail'>Details</span></template>",
        "<script setup lang='ts'>interface Props { detail?: boolean; } const props = defineProps<Props>(); const detail = 'static';</script><template><b>{{ detail }}</b></template>",
        "<script setup lang='ts'>import { detail } from './d'; interface Props { detail?: boolean; } const props = defineProps<Props>();</script><template><b>{{ detail }}</b></template>",
    ] {
        let quiet = analyze_project(
            deps.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Notice.vue", quiet_notice),
                ("src/d.ts", "export const detail = 'static';"),
            ],
        );
        assert!(
            quiet.absent_component_props.is_empty() && quiet.unused_component_props.is_empty(),
            "whole-object props use, $attrs fallthrough, or shadowed script binding must remain quiet: {quiet_notice}"
        );
    }
}

#[test]
fn dotted_jsx_function_expressions_and_namespaces_keep_unrelated_findings() {
    let deps = serde_json::json!({"react":"*"});
    let object_expr = "import {Card} from './Card';\n\
        const Parts = { Tree: function Tree({ label, n }: { label?: string; n: number }): any { return <div>{label}{n > 0 && <Tree n={n - 1} />}</div>; } };\n\
        export const app = <><Card /><Parts.Tree n={2} label='x' /></>;";
    let member_expr = "import {Card} from './Card';\n\
        const Host: any = {};\n\
        Host.Tree = function Tree({ label, n }: { label?: string; n: number }): any { return <div>{label}{n > 0 && <Tree n={n - 1} />}</div>; };\n\
        export const app = <><Card /><Host.Tree n={2} label='x' /></>;";
    let memo_expr = "import { memo } from 'react';\n\
        import {Card} from './Card';\n\
        const Wrapped = memo(function Tree({ label, n }: { label?: string; n: number }): any { return <div>{label}{n > 0 && <Tree n={n - 1} />}</div>; });\n\
        export const app = <><Card /><Wrapped n={2} label='x' /></>;";
    let local_namespace = "import {Card} from './Card';\n\
        namespace UI {\n\
          export const Badge = ({ label }: { label?: string }) => <p>{label}</p>;\n\
          export function Tag({ tone }: { tone?: string }) { return <p>{tone}</p>; }\n\
          export const Row = () => <><Badge /><Tag /></>;\n\
        }\n\
        export const app = <><Card /><UI.Row /><UI.Badge label='x' /><UI.Tag tone='info' /></>;";
    for main in [object_expr, member_expr, memo_expr, local_namespace] {
        let result = analyze_project(
            deps.clone(),
            "src/main.tsx",
            &[("src/main.tsx", main), ("src/Card.tsx", OPTIONAL_CARD)],
        );
        let findings: Vec<_> = result
            .absent_component_props
            .iter()
            .map(|f| (f.prop.component_name.as_str(), f.prop.prop_name.as_str()))
            .collect();
        assert_eq!(
            findings,
            vec![("Card", "flag")],
            "only unrelated Card.flag should be reported: {main}"
        );
    }

    let merged_panel = "export function Panel({ tone }: { tone?: string }) { return <section>{tone}</section>; }\n\
        export namespace Panel {\n\
          export const Badge = ({ label }: { label?: string }) => <span>{label}</span>;\n\
          export const Row = () => <Badge />;\n\
        }";
    let merged_main = "import {Card} from './Card';\n\
        import {Panel} from './Panel';\n\
        export const app = <><Card /><Panel /><Panel.Row /><Panel.Badge label='x' /></>;";
    let merged_result = analyze_project(
        deps,
        "src/main.tsx",
        &[
            ("src/main.tsx", merged_main),
            ("src/Card.tsx", OPTIONAL_CARD),
            ("src/Panel.tsx", merged_panel),
        ],
    );
    let merged_findings: Vec<_> = merged_result
        .absent_component_props
        .iter()
        .map(|f| (f.prop.component_name.as_str(), f.prop.prop_name.as_str()))
        .collect();
    assert_eq!(
        merged_findings,
        vec![("Card", "flag")],
        "merged function + namespace must not falsely report Badge.label"
    );
}

#[test]
fn named_function_expression_binding_and_default_export_keep_findings() {
    let deps = serde_json::json!({"react":"*"});
    // Outer variable binding of a named function expression still reports absent props.
    let named_fn_const = "const Badge = function Badge({ label }: { label?: string }) { return <span>{label}</span>; };\n\
        export const app = <Badge />;";
    let named_fn_result = analyze_project(
        deps.clone(),
        "src/main.tsx",
        &[("src/main.tsx", named_fn_const)],
    );
    let named_fn_findings: Vec<_> = named_fn_result
        .absent_component_props
        .iter()
        .map(|f| (f.prop.component_name.as_str(), f.prop.prop_name.as_str()))
        .collect();
    assert_eq!(
        named_fn_findings,
        vec![("Badge", "label")],
        "outer Badge binding must still report missing label"
    );

    // Default-exported named function declaration still reports absent props.
    let default_card = "export default function DefaultCard({ flag = false }: { flag?: boolean }) { return <p>{flag ? 'yes' : 'no'}</p>; }";
    let default_main =
        "import DefaultCard from './DefaultCard'; export const app = <DefaultCard />;";
    let default_result = analyze_project(
        deps,
        "src/main.tsx",
        &[
            ("src/main.tsx", default_main),
            ("src/DefaultCard.tsx", default_card),
        ],
    );
    let default_findings: Vec<_> = default_result
        .absent_component_props
        .iter()
        .map(|f| (f.prop.component_name.as_str(), f.prop.prop_name.as_str()))
        .collect();
    assert_eq!(
        default_findings,
        vec![("DefaultCard", "flag")],
        "export default function declaration must still report missing flag"
    );
}

#[test]
fn namespace_aliases_and_import_equals_abstain_without_hiding_unrelated_findings() {
    let deps = serde_json::json!({"react":"*"});
    let badge_file = "export const Badge = ({ label }: { label?: string }) => <p>{label}</p>;";
    let local_alias = "import {Card} from './Card';\n\
        const Badge = ({ label }: { label?: string }) => <p>{label}</p>;\n\
        namespace UI { export const Label = Badge; }\n\
        export const app = <><Card /><Badge /><UI.Label label='x' /></>;";
    let local_import_equals = "import {Card} from './Card';\n\
        const Badge = ({ label }: { label?: string }) => <p>{label}</p>;\n\
        namespace UI { export import Label = Badge; }\n\
        export const app = <><Card /><Badge /><UI.Label label='x' /></>;";
    let imported_alias = "import {Card} from './Card';\n\
        import {Badge} from './Badge';\n\
        export namespace UI { export const Label = Badge; }\n\
        export const app = <><Card /><Badge /><UI.Label label='x' /></>;";
    let namespace_import_alias = "import {Card} from './Card';\n\
        import {Badge} from './Badge';\n\
        import * as Parts from './Badge';\n\
        export namespace UI { export const P = Parts; }\n\
        export const app = <><Card /><Badge /><UI.P.Badge label='x' /></>;";
    let imported_import_equals = "import {Card} from './Card';\n\
        import {Badge} from './Badge';\n\
        import * as Parts from './Badge';\n\
        export namespace UI { export import P = Parts; }\n\
        export const app = <><Card /><Badge /><UI.P.Badge label='x' /></>;";
    for main in [
        local_alias,
        local_import_equals,
        imported_alias,
        namespace_import_alias,
        imported_import_equals,
    ] {
        let result = analyze_project(
            deps.clone(),
            "src/main.tsx",
            &[
                ("src/main.tsx", main),
                ("src/Card.tsx", OPTIONAL_CARD),
                ("src/Badge.tsx", badge_file),
            ],
        );
        let findings: Vec<_> = result
            .absent_component_props
            .iter()
            .map(|f| (f.prop.component_name.as_str(), f.prop.prop_name.as_str()))
            .collect();
        assert_eq!(
            findings,
            vec![("Card", "flag")],
            "namespace alias must not falsely report Badge.label: {main}"
        );
    }

    // Positive control: Lit class expression still reports an absent optional property.
    let lit_card = "import { LitElement, html } from 'lit';\n\
        import { property } from 'lit/decorators.js';\n\
        export const Card = class Card extends LitElement {\n\
          @property() flag?: boolean;\n\
          render() { return html`<p>${this.flag}</p>`; }\n\
        };\n\
        customElements.define('x-card', Card);";
    let lit_main =
        "import { html } from 'lit'; import './Card'; export const view = html`<x-card></x-card>`;";
    assert_flagged(&analyze_project(
        serde_json::json!({"lit":"*"}),
        "src/main.ts",
        &[("src/main.ts", lit_main), ("src/Card.ts", lit_card)],
    ));
}

/// The `Badge.tsx` and `other.tsx` pair renders `<Badge />` without `label`, so
/// only a caller in `main` can hold back the `Badge.label` finding. `Card` has
/// one ESM caller without `flag` and is the control for unrelated components.
fn findings_with_commonjs_caller(main: &str, extra: &[(&str, &str)]) -> Vec<String> {
    let main = format!(
        "import {{other}} from './other'; import {{Card}} from './Card';\n\
        export const page = <>{{other}}<Card /></>;\n{main}"
    );
    let mut files = vec![
        ("src/main.tsx", main.as_str()),
        ("src/Card.tsx", OPTIONAL_CARD),
        (
            "src/Badge.tsx",
            "export const Badge = ({ label }: { label?: string }) => <p>{label}</p>;",
        ),
        (
            "src/other.tsx",
            "import {Badge} from './Badge'; export const other = <Badge />;",
        ),
    ];
    for file in extra {
        files.retain(|(path, _)| path != &file.0);
        files.push(*file);
    }
    analyze_project(serde_json::json!({"react":"*"}), "src/main.tsx", &files)
        .absent_component_props
        .iter()
        .map(|f| format!("{}.{}", f.prop.component_name, f.prop.prop_name))
        .collect()
}

#[test]
fn commonjs_callers_that_supply_a_prop_prevent_a_finding() {
    for main in [
        "const Parts = require('./Badge'); export const app = <Parts.Badge label='x' />;",
        "import Parts = require('./Badge'); export const app = <Parts.Badge label='x' />;",
        "const { Badge } = require('./Badge'); export const app = <Badge label='x' />;",
        "const { Badge: B } = require('./Badge'); export const app = <B label='x' />;",
        "const { Badge: B, ...rest } = require('./Badge'); export const app = <B label='x' />;",
        "const { ...rest } = require('./Badge'); export const app = <rest.Badge label='x' />;",
        "const { ['Bad' + 'ge']: B } = require('./Badge'); export const app = <B label='x' />;",
        "const B = require('./Badge').Badge; export const app = <B label='x' />;",
        "const { Badge: B } = require('./Badge') as typeof import('./Badge'); export const app = <B label='x' />;",
        "const Parts = require('./Badge'); const UI = Parts; export const app = <UI.Badge label='x' />;",
        "export const App = () => { const { Badge } = require('./Badge'); return <Badge label='x' />; };",
        "let Parts; Parts = require('./Badge'); export const app = <Parts.Badge label='x' />;",
        "let Parts = require('./Card'); Parts = require('./Badge'); export const app = <Parts.Badge label='x' />;",
        "export const app = render(require('./Badge').Badge, { label: 'x' });",
        "const Parts = require('./Badge'); export const app = render(Parts.Badge, { label: 'x' });",
        "declare const require: any; const { Badge } = require('./Badge'); export const app = <Badge label='x' />;",
        "import { createRequire as make } from 'node:module'; const require = make(import.meta.url); const { Badge } = require('./Badge'); export const app = <Badge label='x' />;",
        "import { createRequire } from 'node:module'; const load = createRequire(import.meta.url); const { Badge } = load('./Badge'); export const app = <Badge label='x' />;",
        "const { Badge } = require('node:module').createRequire(__filename)('./Badge'); export const app = <Badge label='x' />;",
        "const B = require('node:module').createRequire(__filename)('./Badge').Badge; export const app = <B label='x' />;",
        "namespace UI { export const Parts = require('./Badge'); } export const app = <UI.Parts.Badge label='x' />;",
    ] {
        let findings = findings_with_commonjs_caller(main, &[]);
        assert!(!findings.contains(&"Badge.label".to_string()), "{main}");
        // `let Parts = require('./Card')` makes `Card` open as well.
        assert_eq!(
            findings.contains(&"Card.flag".to_string()),
            !main.contains("require('./Card')"),
            "{main}"
        );
    }
}

#[test]
fn commonjs_default_and_barrel_callers_that_supply_a_prop_prevent_a_finding() {
    let default_badge =
        "export default function Badge({ label }: { label?: string }) { return <p>{label}</p>; }";
    let default_other = "import Badge from './Badge'; export const other = <Badge />;";
    let files = [
        ("src/Badge.tsx", default_badge),
        ("src/other.tsx", default_other),
    ];
    for main in [
        "const Badge = require('./Badge'); export const app = <Badge label='x' />;",
        "const Badge = require('./Badge')['default']; export const app = <Badge label='x' />;",
        "const Badge = require('./Badge').default; export const app = <Badge label='x' />;",
        "const { default: Badge } = require('./Badge'); export const app = <Badge label='x' />;",
    ] {
        assert_eq!(
            findings_with_commonjs_caller(main, &files),
            ["Card.flag"],
            "{main}"
        );
    }
    for main in [
        "",
        "const Badge = require('./Badge'); export const app = <Badge />;",
        "const Badge = require('./Badge')['default']; export const app = <Badge />;",
    ] {
        assert_eq!(
            findings_with_commonjs_caller(main, &files),
            ["Badge.label", "Card.flag"],
            "the default export reports without a caller that supplies the prop: {main}"
        );
    }

    for barrel in [
        "export import Parts = require('./Badge');",
        "import Parts = require('./Badge'); export { Parts };",
        "export const Parts = require('./Badge');",
    ] {
        let main =
            "import { Parts } from './barrel'; export const app = <Parts.Badge label='x' />;";
        assert_eq!(
            findings_with_commonjs_caller(main, &[("src/barrel.ts", barrel)]),
            ["Card.flag"],
            "{barrel}"
        );
    }

    for barrel in [
        "export { Badge } from './Badge';",
        "const { Badge } = require('./Badge'); export { Badge };",
        "export const { Badge } = require('./Badge');",
        "export const Badge = require('./Badge').Badge;",
    ] {
        for main in [
            "const { Badge } = require('./barrel'); export const app = <Badge label='x' />;",
            "import { Badge } from './barrel'; export const app = <Badge label='x' />;",
        ] {
            assert_eq!(
                findings_with_commonjs_caller(main, &[("src/barrel.tsx", barrel)]),
                ["Card.flag"],
                "{barrel} {main}"
            );
        }
    }
}

#[test]
fn template_tags_of_commonjs_bindings_supply_props() {
    let badge = "export const Badge = ({ label }: { label?: string }) => <p>{label}</p>;";
    for (loader, tag, expected) in [
        (
            "const { Badge: B } = require('./Badge');",
            "<B label='x' />",
            0,
        ),
        ("const { Badge: B } = require('./Badge');", "<B />", 1),
        ("const B = Badge;", "<B label='x' />", 0),
        (
            "const Parts = require('./Badge');",
            "<Parts.Badge label='x' />",
            0,
        ),
        ("const Parts = require('./Badge');", "<Parts.Badge />", 1),
        (
            "import Parts = require('./Badge');",
            "<Parts.Badge label='x' />",
            0,
        ),
    ] {
        let app = format!("---\nimport {{ Badge }} from './Badge';\n{loader}\n---\n<Badge />{tag}");
        let results = analyze_project(
            serde_json::json!({"astro":"*","react":"*"}),
            "src/App.astro",
            &[("src/App.astro", &app), ("src/Badge.tsx", badge)],
        );
        assert_eq!(
            results.absent_component_props.len(),
            expected,
            "{loader} {tag}"
        );
    }
}

#[test]
fn svelte_tags_of_commonjs_bindings_supply_props() {
    let badge =
        "<script lang=\"ts\">let { label }: { label?: string } = $props();</script><p>{label}</p>";
    let load = "const B = require('./Badge.svelte').default;";
    for (module, instance, template, expected) in [
        ("", load, "<B label='x' />", 0),
        ("", load, "<B />", 1),
        (load, "", "<B label='x' />", 0),
        (load, "", "<B />", 0),
        (
            "import { mount } from 'svelte'; const B = require('./Badge.svelte').default; mount(B, { props: { label: 'x' } });",
            "",
            "<B />",
            0,
        ),
        ("", "", "{#if true}{@const x = 1}{x}{/if}", 1),
        // `B` in the block is another component, so the callers are not known.
        ("", load, "{#if true}{@const B = Other}<B />{/if}", 0),
        ("", load, "{#if true}{const B = Other}<B />{/if}", 0),
        ("", load, "{#if true}{let B = Other}<B />{/if}", 0),
    ] {
        let app = format!(
            "<script module>{module}</script><script>import Badge from './Badge.svelte'; {instance}</script><Badge />{template}"
        );
        let results = analyze_project(
            serde_json::json!({"svelte":"*"}),
            "src/App.svelte",
            &[("src/App.svelte", &app), ("src/Badge.svelte", badge)],
        );
        assert_eq!(
            results.absent_component_props.len(),
            expected,
            "{module} {instance} {template}"
        );
    }
}

#[test]
fn a_local_require_function_is_not_a_component_caller() {
    let main = "function require(name: string) { return makeParts(name); } const Parts = require('./Badge'); export const app = <Parts.Badge />;";
    // `other` renders nothing, so `main` holds the only possible caller.
    let extra = [("src/other.tsx", "export const other = null;")];
    assert_eq!(findings_with_commonjs_caller(main, &extra), ["Card.flag"]);
    let factory = "const make = (base: string) => (name: string) => makeParts(base, name); const require = make(import.meta.url); const { Badge } = require('./Badge'); export const app = <Badge />;";
    assert_eq!(
        findings_with_commonjs_caller(factory, &extra),
        ["Card.flag"]
    );
    let loaded = main.replace("function require", "function load");
    assert_eq!(
        findings_with_commonjs_caller(&loaded, &extra),
        ["Badge.label", "Card.flag"],
        "the module loader gives a caller"
    );
}

#[test]
fn commonjs_callers_that_do_not_supply_a_prop_keep_the_finding() {
    for main in [
        "const Parts = require('./Badge'); export const app = <Parts.Badge />;",
        "import Parts = require('./Badge'); export const app = <Parts.Badge />;",
        "const { Badge: B } = require('./Badge'); export const app = <B />;",
        "const { Badge: B, ...rest } = require('./Badge'); export const app = <B />;",
        "const B = require('./Badge').Badge; export const app = <B />;",
        // A load whose value nothing reads is not a caller.
        "require('./Badge');",
        // The rendered binding is a parameter, not the loaded component.
        "const { Badge } = require('./Badge'); export const row = (Badge: any) => <Badge label='x' />;",
        // `require` is a local binding, not the module loader.
        "export const load = (require: any) => { const { Badge } = require('./Badge'); return <Badge label='x' />; };",
        "export const load = () => { const require = makeLoader(); const { Badge } = require('./Badge'); return <Badge label='x' />; };",
        // A nested pattern key and a renamed binding share the name `config`.
        "const { config: { version }, default: config } = require('external-settings');",
        // Loads that do not resolve to a project file.
        "const { Badge } = require('external-badge'); export const app = <Badge label='x' />;",
        "const Parts = require('./missing'); export const app = <Parts.Badge label='x' />;",
    ] {
        assert_eq!(
            findings_with_commonjs_caller(main, &[]),
            ["Badge.label", "Card.flag"],
            "{main}"
        );
    }
}

#[test]
fn vue_define_model_checks_independent_optional_props() {
    let deps = serde_json::json!({"vue":"*"});
    let app_default_model = r#"<script setup lang="ts">
import Notice from "./Notice.vue";
import { ref } from "vue";
const text = ref("");
</script>
<template><Notice v-model="text" /></template>"#;

    // Issue #7906: unnamed `defineModel({ required: true })` alongside an independent
    // optional prop `detail` still reports `detail` when no caller supplies it.
    let notice_unnamed = r#"<script setup lang="ts">
const { detail } = defineProps<{ detail?: boolean }>();
const value = defineModel<string>({ required: true });
</script>
<template><input v-model="value" /><span v-if="detail">Details</span></template>"#;
    let prop_names = |app: &str, notice: &str| -> Vec<String> {
        analyze_project(
            deps.clone(),
            "src/App.vue",
            &[("src/App.vue", app), ("src/Notice.vue", notice)],
        )
        .absent_component_props
        .into_iter()
        .map(|f| f.prop.prop_name)
        .collect()
    };
    assert_eq!(prop_names(app_default_model, notice_unnamed), ["detail"]);

    // Supplying `detail` alongside `v-model` stays quiet.
    let app_with_detail = app_default_model.replace(
        "<Notice v-model=\"text\" />",
        "<Notice v-model=\"text\" detail />",
    );
    assert!(prop_names(&app_with_detail, notice_unnamed).is_empty());

    // Named `defineModel('title')` reports `detail` and skips `title`/`titleModifiers`.
    let app_named_model = r#"<script setup lang="ts">
import Notice from "./Notice.vue";
import { ref } from "vue";
const heading = ref("");
</script>
<template><Notice v-model:title="heading" /></template>"#;
    let notice_named = r#"<script setup lang="ts">
const { detail, title, titleModifiers } = defineProps<{
  detail?: boolean;
  title?: string;
  titleModifiers?: Record<string, boolean>;
}>();
const model = defineModel<string>("title");
</script>
<template><input v-model="model" /><span v-if="detail">{{ title }}{{ titleModifiers }}</span></template>"#;
    assert_eq!(prop_names(app_named_model, notice_named), ["detail"]);

    // Overlapping `modelValue` and `modelModifiers` with unnamed `defineModel()` are skipped.
    let notice_unnamed_overlap = r#"<script setup lang="ts">
const { detail, modelValue, modelModifiers } = defineProps<{
  detail?: boolean;
  modelValue?: string;
  modelModifiers?: Record<string, boolean>;
}>();
const [value, mods] = defineModel<string>();
</script>
<template><input v-model="value" /><span v-if="detail">{{ modelValue }}{{ modelModifiers }}{{ mods }}</span></template>"#;
    assert_eq!(
        prop_names(app_default_model, notice_unnamed_overlap),
        ["detail"]
    );

    // `useAttrs()` without `defineModel` still reports independent absent props.
    let notice_use_attrs = r#"<script setup lang="ts">
import { useAttrs } from "vue";
const attrs = useAttrs();
const { detail } = defineProps<{ detail?: boolean }>();
</script>
<template><div :class="attrs.class"><span v-if="detail">Details</span></div></template>"#;
    assert_eq!(prop_names(app_default_model, notice_use_attrs), ["detail"]);
}

#[test]
fn vue_define_model_guards_dynamic_and_uncertain_forwarding_paths() {
    let deps = serde_json::json!({"vue":"*"});
    let app_default_model = r#"<script setup lang="ts">
import Notice from "./Notice.vue";
import { ref } from "vue";
const text = ref("");
</script>
<template><Notice v-model="text" /></template>"#;
    let notice_unnamed = r#"<script setup lang="ts">
const { detail } = defineProps<{ detail?: boolean }>();
const value = defineModel<string>({ required: true });
</script>
<template><input v-model="value" /><span v-if="detail">Details</span></template>"#;

    let conservative_cases = [
        (
            "dynamic defineModel name",
            app_default_model,
            r#"<script setup lang="ts">
const name = "title";
const { detail } = defineProps<{ detail?: boolean }>();
const value = defineModel<string>(name);
</script>
<template><input v-model="value" /><span v-if="detail">Details</span></template>"#,
        ),
        (
            "v-bind $attrs forwarding",
            app_default_model,
            r#"<script setup lang="ts">
const { detail } = defineProps<{ detail?: boolean }>();
const value = defineModel<string>();
</script>
<template><input v-bind="$attrs" v-model="value" /><span v-if="detail">Details</span></template>"#,
        ),
        (
            "rest destructured props",
            app_default_model,
            r#"<script setup lang="ts">
const { detail, ...rest } = defineProps<{ detail?: boolean; extra?: string }>();
const value = defineModel<string>();
</script>
<template><input v-bind="rest" v-model="value" /><span v-if="detail">Details</span></template>"#,
        ),
        (
            "defineExpose alongside defineModel",
            app_default_model,
            r#"<script setup lang="ts">
const { detail } = defineProps<{ detail?: boolean }>();
const value = defineModel<string>();
defineExpose({ detail });
</script>
<template><input v-model="value" /><span v-if="detail">Details</span></template>"#,
        ),
        (
            "caller spread props",
            r#"<script setup lang="ts">
import Notice from "./Notice.vue";
import { ref } from "vue";
const text = ref("");
declare const extra: Record<string, unknown>;
</script>
<template><Notice v-model="text" v-bind="extra" /></template>"#,
            notice_unnamed,
        ),
    ];
    for (label, app, notice) in conservative_cases {
        let results = analyze_project(
            deps.clone(),
            "src/App.vue",
            &[("src/App.vue", app), ("src/Notice.vue", notice)],
        );
        assert!(
            results.absent_component_props.is_empty(),
            "{label} must bail out conservatively"
        );
    }
}

#[test]
fn a_vue_caller_that_the_template_scan_cannot_read_keeps_the_prop() {
    let app = "<script setup>import Card from './Card.vue';import Second from './Second.vue';</script><template><Card/><Second/></template>";
    let card = "<script setup lang='ts'>const {flag=false}=defineProps<{flag?:boolean}>();</script><template><p v-if='flag'/></template>";
    let report = |second: &str| {
        analyze_project(
            serde_json::json!({"vue": "*"}),
            "src/App.vue",
            &[
                ("src/App.vue", app),
                ("src/Card.vue", card),
                ("src/Second.vue", second),
            ],
        )
        .absent_component_props
        .len()
    };
    assert_eq!(report("<template><p/></template>"), 1);
    for second in [
        "<script setup>import Card from './Card.vue';</script>\n<template lang=\"pug\">\nCard(:flag=\"true\")\n</template>",
        "<script setup>import Card from './Card.vue';</script>\n<template src=\"./second.html\"></template>",
        "<script setup>const Card=resolveComponent('Card');const View=()=>h(Card,{flag:true});</script>\n<template><View/></template>",
    ] {
        assert_eq!(report(second), 0, "{second}");
    }
}

#[test]
fn vue_dynamic_tag_narrows_block_to_reachable_targets() {
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let app = "<script setup lang='ts'>import Notice from './Notice.vue'; import Second from './Second.vue';</script><template><Notice /><Second :view='view' /></template>";
    let second = "<script setup lang='ts'>import { views } from './views'; defineProps<{ view: string }>();</script><template><component :is='views[view]' detail /></template>";
    let report = |deps: serde_json::Value, extra: &[(&str, &str)]| {
        let mut files = vec![
            ("src/App.vue", app),
            ("src/Notice.vue", notice),
            ("src/Second.vue", second),
        ];
        files.extend_from_slice(extra);
        analyze_project(deps, "src/App.vue", &files)
            .absent_component_props
            .into_iter()
            .map(|f| f.prop.prop_name)
            .collect::<Vec<_>>()
    };
    let vue = || serde_json::json!({"vue": "*"});
    let plain = ("src/views.ts", "export const views = { a: 'section' };");
    assert_eq!(report(vue(), &[plain]), vec!["detail"]);
    for views in [
        "import Notice from './Notice.vue';\nexport const views = { a: Notice };",
        "export const views = { a: () => import('./Notice.vue') };",
        "export const views = import.meta.glob('./*.vue', { eager: true });",
        "import Notice from './Notice.vue';\nimport { app } from './app';\napp.component('Notice', Notice);\nexport const views = { a: 'Notice' };",
        "import { resolveComponent } from 'vue';\nexport const views = { a: resolveComponent('Notice') };",
    ] {
        let reported = report(vue(), &[("src/views.ts", views)]);
        assert!(reported.is_empty(), "{views}: {reported:?}");
    }
    let nuxt = || serde_json::json!({"nuxt": "4", "vue": "3"});
    let global_cfg =
        "export default defineNuxtConfig({ components: [{ path: '~/src', global: true }] });";
    assert_eq!(report(nuxt(), &[plain]), vec!["detail"]);
    assert!(
        report(nuxt(), &[plain, ("nuxt.config.ts", global_cfg)]).is_empty(),
        "nuxt global: true must abstain"
    );
    // Nuxt global component paths and Vue custom elements (*.ce.vue) must abstain.
    for (path, caller) in [
        (
            "components/global/Notice.vue",
            "<script setup lang='ts'>import Notice from '../components/global/Notice.vue';</script><template><Notice /></template>",
        ),
        (
            "components/Notice.global.vue",
            "<script setup lang='ts'>import Notice from '../components/Notice.global.vue';</script><template><Notice /></template>",
        ),
        (
            "src/Notice.ce.vue",
            "<script setup lang='ts'>import Notice from './Notice.ce.vue';</script><template><Notice /></template>",
        ),
    ] {
        let reported = analyze_project(
            nuxt(),
            "src/App.vue",
            &[("src/App.vue", caller), (path, notice)],
        )
        .absent_component_props;
        assert!(reported.is_empty(), "{path}: {reported:?}");
    }
    // Markdown compiler dependency abstains for Vue components without hiding React components.
    let mixed_deps = serde_json::json!({"vue": "3", "vitepress": "1", "react": "19"});
    let react_card = "import React from 'react';\nexport function Card({ flag = false }: { flag?: boolean }) { return <div>{flag}</div>; }";
    let mixed_entry = "import React from 'react';\nimport { Card } from './Card';\nimport './App.vue';\nexport const Main = () => <Card />;";
    let mixed_reported: Vec<_> = analyze_project(
        mixed_deps,
        "src/main.tsx",
        &[
            ("src/main.tsx", mixed_entry),
            ("src/Card.tsx", react_card),
            ("src/App.vue", app),
            ("src/Notice.vue", notice),
            ("src/Second.vue", second),
            plain,
        ],
    )
    .absent_component_props
    .into_iter()
    .map(|f| f.prop.prop_name)
    .collect();
    assert_eq!(mixed_reported, vec!["flag"]);
}

#[test]
fn vue_dynamic_tag_escape_paths_abstain() {
    let notice = "<script setup lang='ts'>const { detail = false } = defineProps<{ detail?: boolean }>();</script><template><span v-if='detail'>Details</span></template>";
    let vue = || serde_json::json!({"vue": "*"});
    let nuxt = || serde_json::json!({"nuxt": "4", "vue": "3"});

    // 1. Attribute fallthrough through a sole-root wrapper component abstains,
    //    unless the wrapper disables fallthrough with `inheritAttrs: false`.
    let wrap_app = "<script setup lang='ts'>import Notice from './Notice.vue'; import Wrap from './Wrap.vue';</script><template><Notice /><Wrap detail /></template>";
    let wrap_fallthrough = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice /></template>";
    let wrap_no_fallthrough = "<script setup lang='ts'>import Notice from './Notice.vue'; defineOptions({ inheritAttrs: false });</script><template><Notice /></template>";
    assert!(
        analyze_project(
            vue(),
            "src/App.vue",
            &[
                ("src/App.vue", wrap_app),
                ("src/Notice.vue", notice),
                ("src/Wrap.vue", wrap_fallthrough),
            ],
        )
        .absent_component_props
        .is_empty(),
        "sole-root wrapper fallthrough must abstain"
    );
    let reported: Vec<_> = analyze_project(
        vue(),
        "src/App.vue",
        &[
            ("src/App.vue", wrap_app),
            ("src/Notice.vue", notice),
            ("src/Wrap.vue", wrap_no_fallthrough),
        ],
    )
    .absent_component_props
    .into_iter()
    .map(|f| f.prop.prop_name)
    .collect();
    assert_eq!(reported, vec!["detail"]);

    // 2. Opaque dynamic import/require and recursive/non-relative require.context abstain.
    let dyn_app = "<script setup lang='ts'>import Notice from './Notice.vue'; import { load } from './loader';</script><template><Notice /><component :is='load()' detail /></template>";
    for loader in [
        "export const load = (n: string) => import(`@/comps/${n}.vue`);",
        "export const load = (n: string) => import('@/comps/' + n + '.vue');",
        "export const load = (n: string) => import(n);",
        "export const load = (n: string) => require(`@/comps/${n}.vue`);",
        "export const load = () => require.context('.', true, /\\.vue$/);",
        "export const load = () => require.context('@/comps', true, /\\.vue$/);",
    ] {
        assert!(
            analyze_project(
                vue(),
                "src/App.vue",
                &[
                    ("src/App.vue", dyn_app),
                    ("src/Notice.vue", notice),
                    ("src/loader.ts", loader),
                ],
            )
            .absent_component_props
            .is_empty(),
            "opaque/context load must abstain: {loader}"
        );
    }

    // 3. Nuxt `#components` aliased imports, namespace imports, re-exports, and import() abstain.
    let nuxt_app = "<script setup lang='ts'>import { views } from './views';</script><template><Notice /><component :is='views.a' detail /></template>";
    for views in [
        "import { Notice as N } from '#components';\nexport const views = { a: N };",
        "import * as C from '#components';\nexport const views = { a: C.Notice };",
        "export { Notice as a } from '#components';\nexport const views = {};",
        "export * from '#components';\nexport const views = {};",
        "export const views = { a: () => import('#components') };",
    ] {
        assert!(
            analyze_project(
                nuxt(),
                "src/App.vue",
                &[
                    ("src/App.vue", nuxt_app),
                    ("components/Notice.vue", notice),
                    ("src/views.ts", views),
                ],
            )
            .absent_component_props
            .is_empty(),
            "Nuxt #components escape must abstain: {views}"
        );
    }

    // 4. Self-render via component's own `name` option through `<component :is>` abstains.
    let self_notice = "<script setup lang='ts'>defineOptions({ name: 'Notice' }); const { detail = false } = defineProps<{ detail?: boolean }>(); const tag = 'Notice';</script><template><span v-if='detail'>Details</span><component :is='tag' detail /></template>";
    let self_app = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice /></template>";
    assert!(
        analyze_project(
            vue(),
            "src/App.vue",
            &[("src/App.vue", self_app), ("src/Notice.vue", self_notice)],
        )
        .absent_component_props
        .is_empty(),
        "self-render via <component :is> must abstain"
    );
}

#[test]
fn vue_listeners_models_and_kebab_v_bind_supply_declared_props() {
    let vue = serde_json::json!({"vue": "*"});
    let props_of = |app: &str, notice: &str| -> Vec<String> {
        analyze_project(
            vue.clone(),
            "src/App.vue",
            &[("src/App.vue", app), ("src/Notice.vue", notice)],
        )
        .absent_component_props
        .into_iter()
        .map(|f| f.prop.prop_name)
        .collect()
    };

    // #8224: Vue listeners map to `onXxx` props; `.once`/`.capture`/`.passive` change the key.
    let retry_notice = "<script setup lang='ts'>const props = defineProps<{ onRetry?: () => string }>();</script><template><span>{{ props.onRetry?.() ?? 'missing' }}</span></template>";
    for markup in [
        "@retry=\"retry\"",
        "v-on:retry=\"retry\"",
        "v-on=\"{ retry }\"",
        "v-on=\"handlers\"",
        ":on-retry=\"retry\"",
        "@retry.stop=\"retry\"",
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const retry = () => 'ok'; const handlers = {{ retry }};</script><template><Notice {markup} /></template>"
        );
        assert!(props_of(&app, retry_notice).is_empty(), "{markup}");
    }
    for markup in [
        "",
        "@retry.once=\"retry\"",
        "@retry.capture=\"retry\"",
        "@retry.passive=\"retry\"",
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const retry = () => 'ok';</script><template><Notice {markup} /></template>"
        );
        assert_eq!(props_of(&app, retry_notice), ["onRetry"], "{markup}");
    }

    // #8225: Vue `v-model` supplies `onUpdate:*` and modifier props only when modifiers exist.
    let model_notice = "<script setup lang='ts'>const props = defineProps<{ modelValue?: string; modelModifiers?: { trim?: boolean }; 'onUpdate:modelValue'?: (v: string) => void }>();</script><template><span>{{ props.modelValue }}{{ props.modelModifiers?.trim }}{{ props['onUpdate:modelValue']?.('x') }}</span></template>";
    let trim_app = "<script setup lang='ts'>import Notice from './Notice.vue'; import { ref } from 'vue'; const text = ref('');</script><template><Notice v-model.trim='text' /></template>";
    assert!(props_of(trim_app, model_notice).is_empty());
    let plain_app = "<script setup lang='ts'>import Notice from './Notice.vue'; import { ref } from 'vue'; const text = ref('');</script><template><Notice v-model='text' /></template>";
    assert_eq!(props_of(plain_app, model_notice), ["modelModifiers"]);

    let named_model = "<script setup lang='ts'>const props = defineProps<{ firstName?: string; firstNameModifiers?: { trim?: boolean }; 'onUpdate:firstName'?: (v: string) => void }>();</script><template><span>{{ props.firstName }}{{ props.firstNameModifiers?.trim }}{{ props['onUpdate:firstName']?.('x') }}</span></template>";
    let named_trim = "<script setup lang='ts'>import Notice from './Notice.vue'; import { ref } from 'vue'; const text = ref('');</script><template><Notice v-model:first-name.trim='text' /></template>";
    assert!(props_of(named_trim, named_model).is_empty());
    let named_plain = "<script setup lang='ts'>import Notice from './Notice.vue'; import { ref } from 'vue'; const text = ref('');</script><template><Notice v-model:first-name='text' /></template>";
    assert_eq!(props_of(named_plain, named_model), ["firstNameModifiers"]);

    // #8226: Statically known Vue `v-bind` objects normalize kebab-case keys.
    let detail_notice = "<script setup lang='ts'>const props = defineProps<{ showDetail?: boolean }>();</script><template><span>{{ props.showDetail }}</span></template>";
    for markup in [
        "v-bind=\"{ 'show-detail': true }\"",
        "v-bind=\"options\"",
        "v-bind=\"{ showDetail: true }\"",
        ":show-detail=\"true\"",
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const options = {{ 'show-detail': true }};</script><template><Notice {markup} /></template>"
        );
        assert!(props_of(&app, detail_notice).is_empty(), "{markup}");
    }
    let omit_app = "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice /></template>";
    assert_eq!(props_of(omit_app, detail_notice), ["showDetail"]);

    // Dynamic listeners, opaque `v-on`, and dynamic `v-model` abstain only on their target,
    // leaving sibling components isolated.
    let sibling = "<script setup lang='ts'>const props = defineProps<{ detail?: boolean }>();</script><template><span>{{ props.detail }}</span></template>";
    for dynamic_markup in [
        "@[dyn]=\"retry\"",
        "v-on=\"opaque\"",
        "v-model:[dyn].trim=\"text\"",
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; import Sibling from './Sibling.vue'; const retry = () => 'ok';</script><template><Notice {dynamic_markup} /><Sibling /></template>"
        );
        let findings: Vec<_> = analyze_project(
            vue.clone(),
            "src/App.vue",
            &[
                ("src/App.vue", &app),
                ("src/Notice.vue", retry_notice),
                ("src/Sibling.vue", sibling),
            ],
        )
        .absent_component_props
        .into_iter()
        .map(|f| (f.prop.component_name, f.prop.prop_name))
        .collect();
        assert_eq!(
            findings,
            vec![("Sibling".to_string(), "detail".to_string())],
            "{dynamic_markup}"
        );
    }
}

/// Issue #8227: Vue 3 renders a native element with an ordinary `is` as it is.
/// Vue 2 and `@vue/compat` render a component, so its props stay unknown.
#[test]
fn an_is_attribute_on_a_native_element_follows_the_vue_version() {
    let notice = "<script setup lang='ts'>const props = defineProps<{ detail?: boolean }>();</script><template><span>{{ props.detail }}</span></template>";
    let props_of = |deps: serde_json::Value, markup: &str| -> Vec<String> {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const kind = 'Notice';</script><template><Notice /><button {markup} detail>Save</button></template>"
        );
        analyze_project(
            deps,
            "src/App.vue",
            &[("src/App.vue", &app), ("src/Notice.vue", notice)],
        )
        .absent_component_props
        .into_iter()
        .map(|finding| finding.prop.prop_name)
        .collect()
    };
    for markup in [
        "is='Notice'",
        ":is='kind'",
        "v-bind:is='kind'",
        ":is=\"'vue:' + kind\"",
    ] {
        for deps in [
            serde_json::json!({"vue": "^3.5.0"}),
            serde_json::json!({"nuxt": "^4.0.0"}),
        ] {
            assert_eq!(
                props_of(deps.clone(), markup),
                ["detail"],
                "{deps} {markup}"
            );
        }
        for deps in [
            serde_json::json!({"vue": "^2.7.16"}),
            serde_json::json!({"vue": "^2.7.0 || ^3.0.0"}),
            serde_json::json!({"nuxt": "^2.17.0"}),
            serde_json::json!({"vue": "*"}),
            serde_json::json!({"vue": "^3.5.0", "@vue/compat": "^3.5.0"}),
            serde_json::json!({"vue": "npm:@vue/compat@^3.5.0"}),
        ] {
            assert!(props_of(deps.clone(), markup).is_empty(), "{deps} {markup}");
        }
    }
    let vue_3 = serde_json::json!({"vue": "^3.5.0"});
    assert!(props_of(vue_3, "is='vue:Notice'").is_empty());
    let vue_2 = serde_json::json!({"vue": "^2.7.16"});
    assert_eq!(props_of(vue_2, ""), ["detail"]);
}

#[test]
fn vue_scoped_bindings_and_svg_or_encoded_native_selectors_preserve_absent_props() {
    let vue = serde_json::json!({"vue": "3.5.48"});
    let notice = "<script setup lang='ts'>const props = defineProps<{ detail?: boolean }>();</script><template><span>{{ props.detail ? 'full' : 'short' }}</span></template>";
    let props_of = |app: &str| -> Vec<String> {
        analyze_project(
            vue.clone(),
            "src/App.vue",
            &[("src/App.vue", app), ("src/Notice.vue", notice)],
        )
        .absent_component_props
        .into_iter()
        .map(|f| f.prop.prop_name)
        .collect()
    };

    // #8228: destructuring property keys and sibling loop/slot locals keep Notice.detail.
    for markup in [
        r#"<span v-for="{ Notice: label } in rows">{{ label }}</span><Notice />"#,
        r#"<span v-for="row in rows">{{ row.Notice }}</span><Notice />"#,
        r#"<span v-for="Notice in rows">{{ Notice.Notice }}</span><Notice />"#,
        r#"<span v-for="Notice in rows" :title="Notice.Notice">x</span><Notice />"#,
        r#"<input v-for="Notice in rows" :value="Notice.Notice"><Notice />"#,
        r#"<div v-slot="{ Notice: label }"><Notice />{{ label }}</div>"#,
        r#"<div v-slot="{ Notice }">{{ Notice }}</div><Notice />"#,
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const rows = [{{ Notice: 'item' }}];</script><template>{markup}</template>"
        );
        assert_eq!(props_of(&app), ["detail"], "{markup}");
    }

    // Conservative controls for #8228: shadowing inside the binding scope, same-tag
    // `v-slot`/`v-if` escapes, Vue 2 `slot-scope`, and default-value escapes.
    for markup in [
        r#"<span v-for="Notice in rows"><Notice /></span>"#,
        r#"<span v-for="{ Notice } in rows"><Notice /></span>"#,
        r#"<Notice v-for="Notice in rows" />"#,
        r#"<Notice slot-scope="{ Notice }" />"#,
        r#"<div v-slot="{ Notice }"><Notice /></div>"#,
        r#"<div v-slot="{ Notice }" :view="Notice">{{ Notice }}</div><Notice />"#,
        r#"<span v-if="has(Notice)" v-for="Notice in rows" /><Notice />"#,
        r#"<span v-for="{ label = Notice } in rows">{{ label }}</span><Notice />"#,
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue'; const rows = [{{ Notice: 'item' }}];</script><template>{markup}</template>"
        );
        assert!(props_of(&app).is_empty(), "{markup}");
    }

    // #8229: full SVG/MathML tags and HTML-encoded native `:is` selectors keep Notice.detail.
    for markup in [
        r#"<svg><component is="textPath" /></svg>"#,
        r#"<svg><component is="feGaussianBlur" /></svg>"#,
        r#"<svg><component is="tspan" /></svg>"#,
        r#"<math><component is="mfrac" /></math>"#,
        r#"<component :is="&apos;button&apos;" />"#,
        r#"<component :is="&quot;textPath&quot;" />"#,
        r#"<component :is="&#39;button&#39;" />"#,
        r#"<component :is="&#x27;feGaussianBlur&#x27;" />"#,
        r#"<component :is="'button'" />"#,
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice />{markup}</template>"
        );
        assert_eq!(props_of(&app), ["detail"], "{markup}");
    }

    // Conservative controls for #8229: component selectors still clear Notice.detail.
    for markup in [
        r#"<component :is="Notice" detail />"#,
        r#"<component :is="&apos;Notice&apos;" detail />"#,
    ] {
        let app = format!(
            "<script setup lang='ts'>import Notice from './Notice.vue';</script><template><Notice />{markup}</template>"
        );
        assert!(props_of(&app).is_empty(), "{markup}");
    }
}
