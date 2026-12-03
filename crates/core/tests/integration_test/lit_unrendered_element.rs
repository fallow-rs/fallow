//! `unrendered-component` Lit arm: a custom element registered via
//! `@customElement('x-foo')` but rendered as a tag in no `html` template.
//! `dead-el` is flagged (framework `lit`, the finding names the TAG); `used-el`
//! (rendered `<used-el>` in `my-app`'s template) and `my-app` (mounted via
//! `document.createElement('my-app')`) are credited.

use std::fs;

use super::common::{create_config, fixture_path};

fn analyze_lit_project(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"lit-app","private":true,"type":"module","dependencies":{"lit":"^3.0.0"}}"#,
    )
    .expect("write package.json");
    for (rel, content) in files {
        let path = dir.path().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&path, content).expect("write source file");
    }
    let config = create_config(dir.path().to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    results
        .unrendered_components
        .into_iter()
        .map(|c| c.component.component_name)
        .collect()
}

#[test]
fn flags_unrendered_lit_element_but_credits_rendered_and_imperative() {
    let root = fixture_path("lit-unrendered-element");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let flagged: Vec<(&str, &str)> = results
        .unrendered_components
        .iter()
        .map(|c| {
            (
                c.component.component_name.as_str(),
                c.component.framework.as_str(),
            )
        })
        .collect();

    // dead-el is registered but rendered nowhere: flagged, framework `lit`, and
    // the finding names the TAG (not the file stem).
    assert!(
        flagged.contains(&("dead-el", "lit")),
        "dead-el should be flagged unrendered (framework lit): {flagged:?}"
    );
    // used-el is rendered as `<used-el>` in my-app's html`` template: credited.
    assert!(
        !flagged.iter().any(|(name, _)| *name == "used-el"),
        "an html``-rendered element must not be flagged: {flagged:?}"
    );
    // my-app is mounted via `document.createElement('my-app')`: credited.
    assert!(
        !flagged.iter().any(|(name, _)| *name == "my-app"),
        "an imperatively-rendered element must not be flagged: {flagged:?}"
    );
    // html-el is rendered only as `<html-el>` in the standalone index.html app
    // shell: credited via the .html custom-element scan.
    assert!(
        !flagged.iter().any(|(name, _)| *name == "html-el"),
        "an element rendered in a standalone .html must not be flagged: {flagged:?}"
    );
    // opt-el is mounted via `opts.document.createElement('opt-el')` (a non-`document`
    // receiver): credited via the receiver-agnostic createElement capture.
    assert!(
        !flagged.iter().any(|(name, _)| *name == "opt-el"),
        "a non-`document`-receiver createElement render must not be flagged: {flagged:?}"
    );
    // docs-el is defined under `src/docs/` and rendered nowhere, but the
    // tooling-rendered abstain suppresses it (docs-site render is invisible).
    assert!(
        !flagged.iter().any(|(name, _)| *name == "docs-el"),
        "an element under a docs/ directory must abstain: {flagged:?}"
    );
    // win-el is registered via `window.customElements.define('win-el', ...)` and
    // rendered nowhere: flagged, proving the `window.`-qualified registry call is
    // captured as a registration (else it would silently produce no finding).
    assert!(
        flagged.contains(&("win-el", "lit")),
        "a window.customElements.define-registered dead element should flag: {flagged:?}"
    );
}

#[test]
fn credits_imperative_new_via_static_and_dynamic_imports() {
    // Regression tests for issue #5748: imperative `new` instantiation renders a Lit element
    // without an html template tag.
    let greeter = r"
import { LitElement, html } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('my-greeter')
export class MyGreeter extends LitElement {
  render() { return html`<p>hello</p>`; }
}
";

    let static_flagged = analyze_lit_project(&[
        ("src/my-greeter.ts", greeter),
        (
            "src/main.ts",
            r"
import { MyGreeter } from './my-greeter';
const greeter = new MyGreeter();
document.body.appendChild(greeter);
",
        ),
    ]);
    assert!(
        static_flagged.is_empty(),
        "static import + new MyGreeter() must not flag: {static_flagged:?}"
    );

    let dynamic_then_flagged = analyze_lit_project(&[
        ("src/my-greeter.ts", greeter),
        (
            "src/main.ts",
            r"
import('./my-greeter').then(({ MyGreeter }) => {
  document.body.appendChild(new MyGreeter());
});
",
        ),
    ]);
    assert!(
        dynamic_then_flagged.is_empty(),
        "dynamic import .then destructure + new MyGreeter() must not flag: {dynamic_then_flagged:?}"
    );
}

#[test]
fn credits_imperative_new_across_aliases_defaults_namespaces_barrels_and_same_file() {
    let flagged = analyze_lit_project(&[
        (
            "src/aliased-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('aliased-el')
export class AliasedEl extends LitElement {}
",
        ),
        (
            "src/named-default-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('named-default-el')
export default class NamedDefaultEl extends LitElement {}
",
        ),
        (
            "src/anon-default-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('anon-default-el')
export default class extends LitElement {}
",
        ),
        (
            "src/ns-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('ns-el')
export class NsEl extends LitElement {}
",
        ),
        (
            "src/barrel-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('barrel-el')
class BarrelEl extends LitElement {}
export { BarrelEl as PublicBarrelEl };
",
        ),
        (
            "src/star-ns-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('star-ns-el')
export class StarNsEl extends LitElement {}
",
        ),
        (
            "src/barrel.ts",
            r"
export { PublicBarrelEl as ReexportedBarrelEl } from './barrel-el';
export * as ui from './star-ns-el';
",
        ),
        (
            "src/same-file-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('same-file-el')
class SameFileEl extends LitElement {}

export function mountSameFile(): void {
  document.body.appendChild(new SameFileEl());
}
",
        ),
        (
            "src/main.ts",
            r"
import { AliasedEl as LocalAliased } from './aliased-el';
import NamedDefault from './named-default-el';
import AnonDefault from './anon-default-el';
import * as nsMod from './ns-el';
import { ReexportedBarrelEl, ui } from './barrel';
import { mountSameFile } from './same-file-el';

document.body.appendChild(new LocalAliased());
document.body.appendChild(new NamedDefault());
document.body.appendChild(new AnonDefault());
document.body.appendChild(new nsMod.NsEl());
document.body.appendChild(new ReexportedBarrelEl());
document.body.appendChild(new ui.StarNsEl());
mountSameFile();
",
        ),
    ]);

    assert!(
        flagged.is_empty(),
        "every imperatively instantiated Lit element should be credited: {flagged:?}"
    );
}

#[test]
fn credits_imperative_new_across_dynamic_import_and_require_variants() {
    let flagged = analyze_lit_project(&[
        (
            "src/dyn-alias-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('dyn-alias-el')
export class DynAliasEl extends LitElement {}
",
        ),
        (
            "src/dyn-default-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('dyn-default-el')
export default class DynDefaultEl extends LitElement {}
",
        ),
        (
            "src/dyn-ns-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('dyn-ns-el')
export class DynNsEl extends LitElement {}
",
        ),
        (
            "src/inline-await-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('inline-await-el')
export class InlineAwaitEl extends LitElement {}
",
        ),
        (
            "src/inline-computed-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('inline-computed-el')
export class InlineComputedEl extends LitElement {}
",
        ),
        (
            "src/cjs-el.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('cjs-el')
export class CjsEl extends LitElement {}
",
        ),
        (
            "src/main.ts",
            r"
declare function require(id: string): any;

async function boot(): Promise<void> {
  const { DynAliasEl: LocalDyn } = await import('./dyn-alias-el');
  document.body.appendChild(new LocalDyn());

  import('./dyn-default-el').then(({ default: DefaultEl }) => {
    document.body.appendChild(new DefaultEl());
  });

  import('./dyn-ns-el').then((mod) => {
    document.body.appendChild(new mod.DynNsEl());
  });

  document.body.appendChild(new (await import('./inline-await-el')).InlineAwaitEl());
  document.body.appendChild(new (await import('./inline-computed-el'))['InlineComputedEl']());

  const { CjsEl: LocalCjs } = require('./cjs-el');
  document.body.appendChild(new LocalCjs());
}

void boot();
",
        ),
    ]);

    assert!(
        flagged.is_empty(),
        "aliased dynamic imports, inline awaited news, and require() news must be credited: {flagged:?}"
    );
}

#[test]
fn credits_destructured_assignment_dynamic_import_new() {
    let flagged = analyze_lit_project(&[
        (
            "src/replay-viewer.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('replay-viewer')
export class ReplayViewer extends LitElement {}
",
        ),
        (
            "src/scenario-editor.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('scenario-editor')
export class ScenarioEditor extends LitElement {}
",
        ),
        (
            "src/main.ts",
            r"
import type { ScenarioEditor } from './scenario-editor';

async function openPages(): Promise<void> {
  let ReplayViewer: typeof import('./replay-viewer').ReplayViewer;
  try {
    ({ ReplayViewer } = await import('./replay-viewer'));
  } catch {
    return;
  }
  document.body.appendChild(new ReplayViewer());

  let ScenarioEditorClass: typeof ScenarioEditor;
  try {
    ({ ScenarioEditor: ScenarioEditorClass } = await import('./scenario-editor'));
  } catch {
    return;
  }
  document.body.appendChild(new ScenarioEditorClass());
}

void openPages();
",
        ),
    ]);

    assert!(
        flagged.is_empty(),
        "destructured-assignment dynamic imports with new must be credited: {flagged:?}"
    );
}

#[test]
fn credits_cross_file_custom_elements_define_instantiated_with_new() {
    let flagged = analyze_lit_project(&[
        (
            "src/overlay.ts",
            r"
import { LitElement } from 'lit';

export class OverlayEl extends LitElement {}
",
        ),
        (
            "src/register.ts",
            r"
import { OverlayEl } from './overlay';

customElements.define('overlay-el', OverlayEl);
",
        ),
        (
            "src/main.ts",
            r"
import './register';
import { OverlayEl } from './overlay';

document.body.appendChild(new OverlayEl());
",
        ),
    ]);

    assert!(
        flagged.is_empty(),
        "custom element registered in register.ts and constructed via new in main.ts must be credited: {flagged:?}"
    );
}

#[test]
fn still_flags_unrendered_lit_elements_without_reachable_new() {
    let flagged = analyze_lit_project(&[
        (
            "src/side-effect-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('side-effect-dead')
export class SideEffectDead extends LitElement {}
",
        ),
        (
            "src/type-only-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('type-only-dead')
export class TypeOnlyDead extends LitElement {}
",
        ),
        (
            "src/instanceof-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('instanceof-dead')
export class InstanceofDead extends LitElement {
  static label = 'x';
}
",
        ),
        (
            "src/same-name-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('same-name-dead')
export class SameName extends LitElement {}
",
        ),
        (
            "src/unreachable-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('unreachable-dead')
export class UnreachableDead extends LitElement {}
",
        ),
        (
            "src/orphan.ts",
            r"
import { UnreachableDead } from './unreachable-dead';

document.body.appendChild(new UnreachableDead());
",
        ),
        (
            "src/main.ts",
            r"
import './side-effect-dead';
import type { TypeOnlyDead } from './type-only-dead';
import { InstanceofDead } from './instanceof-dead';
import './same-name-dead';
import './unreachable-dead';

let typed: TypeOnlyDead | null = null;
console.log(typed, document.body instanceof InstanceofDead, InstanceofDead.label);

class SameName {}
console.log(new SameName());
",
        ),
    ]);

    for expected in [
        "side-effect-dead",
        "type-only-dead",
        "instanceof-dead",
        "same-name-dead",
        "unreachable-dead",
    ] {
        assert!(
            flagged.iter().any(|tag| tag == expected),
            "{expected} must still be reported as unrendered: {flagged:?}"
        );
    }
}

#[test]
fn handles_unbound_dynamic_member_reads_nested_destructures_and_shadowed_local_new() {
    let flagged = analyze_lit_project(&[
        (
            "src/unbound-read-dead.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('unbound-read-dead')
export class UnboundReadDead extends LitElement {
  static label = 'x';
}
",
        ),
        (
            "src/nested-destructure-live.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

export const Foo = { nested: 1 };

@customElement('nested-destructure-live')
export class NestedLiveEl extends LitElement {}
",
        ),
        (
            "src/block-dynamic-local-live.ts",
            r"
import { LitElement } from 'lit';
import { customElement } from 'lit/decorators.js';

@customElement('block-dynamic-local-live')
class LocalEl extends LitElement {}

export async function mountLocal(): Promise<void> {
  const { LocalEl: _other } = await import('some-external-pkg');
  const read = (await import('some-external-pkg')).LocalEl;
  console.log(_other, read);
  document.body.appendChild(new LocalEl());
}
",
        ),
        (
            "src/main.ts",
            r"
import { mountLocal } from './block-dynamic-local-live';

async function boot(): Promise<void> {
  // Expression-only member read binds no local `UnboundReadDead`, so an unrelated
  // local class of the same name must not credit `unbound-read-dead`.
  console.log((await import('./unbound-read-dead')).UnboundReadDead.label);
  class UnboundReadDead {}
  console.log(new UnboundReadDead());

  // Nested destructure on `Foo` before a repeated `Foo` must not skip `LocalEl`.
  const {
    Foo: { nested },
    NestedLiveEl: LocalNestedEl,
    Foo: LocalFoo,
  } = await import('./nested-destructure-live');
  console.log(nested, LocalFoo);
  document.body.appendChild(new LocalNestedEl());

  await mountLocal();
}

void boot();
",
        ),
    ]);

    assert!(
        flagged.iter().any(|tag| tag == "unbound-read-dead"),
        "expression-only dynamic import member read + unrelated local new must still flag: {flagged:?}"
    );
    assert!(
        !flagged.iter().any(|tag| tag == "nested-destructure-live"),
        "nested destructure before repeated key must keep alias credit: {flagged:?}"
    );
    assert!(
        !flagged.iter().any(|tag| tag == "block-dynamic-local-live"),
        "block-scoped dynamic import must not suppress same-file local new credit: {flagged:?}"
    );
}
