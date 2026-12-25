//! Svelte `<script module>` factory imports and locals shared with the
//! instance script and markup (issue #7325, forms 4 and 5).

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ModuleInfo, SemanticFact};

fn parse_svelte(source: &str) -> ModuleInfo {
    crate::parse_source_to_module(FileId(0), Path::new("App.svelte"), source, 0, false)
}

fn has_factory_call_read(source: &str, object: &str, method: &str, member: &str) -> bool {
    parse_svelte(source)
        .semantic_facts
        .iter()
        .any(|fact| match fact {
            SemanticFact::FactoryCallMemberAccess(access) => {
                access.callee_object == object
                    && access.callee_method == method
                    && access.member == member
            }
            SemanticFact::StaticFactoryRead(read)
            | SemanticFact::AwaitedStaticFactoryRead(read) => {
                read.callee_object == object
                    && read.callee_method == method
                    && read.members.iter().any(|m| m == member)
            }
            _ => false,
        })
}

fn has_factory_fn_read(source: &str, callee: &str, member: &str) -> bool {
    parse_svelte(source)
        .semantic_facts
        .iter()
        .any(|fact| match fact {
            SemanticFact::FactoryFnMemberAccess(access) => {
                access.callee_name == callee && access.member == member
            }
            _ => false,
        })
}

#[test]
fn module_script_import_called_in_instance_script_credits_markup_and_script_reads() {
    // Issue #7325 form 4: module script imports Store, instance script calls Store.create().
    let markup_read = r#"
<script module lang="ts">
  import { Store } from './lib';
</script>
<script lang="ts">
  const s = Store.create();
</script>
{s.value}
"#;
    assert!(
        has_factory_call_read(markup_read, "Store", "create", "value"),
        "markup read on instance-script static factory local must credit Store.value"
    );

    let instance_read = r#"
<script module lang="ts">
  import { Store } from './lib';
</script>
<script lang="ts">
  const s = Store.create();
  console.log(s.value);
</script>
"#;
    assert!(
        has_factory_call_read(instance_read, "Store", "create", "value"),
        "instance script read on local from module-imported Store.create() must credit Store.value"
    );

    let direct_read = r#"
<script module lang="ts">
  import { Store } from './lib';
</script>
<script lang="ts">
  console.log(Store.create().value);
</script>
"#;
    assert!(
        has_factory_call_read(direct_read, "Store", "create", "value"),
        "direct read on module-imported Store.create().value must credit Store.value"
    );

    // Shadowing Store in the instance script must hide the module script import.
    let shadowed_class = r#"
<script module lang="ts">
  import { Store } from './lib';
</script>
<script lang="ts">
  const Store = { create: () => ({ value: 1 }) };
  const s = Store.create();
</script>
{s.value}
"#;
    assert!(
        !has_factory_call_read(shadowed_class, "Store", "create", "value"),
        "shadowed Store in instance script must not credit imported Store"
    );
}

#[test]
fn module_script_factory_local_read_in_instance_script_respects_shadowing() {
    // Issue #7325 form 5: module script creates s = make(), instance script calls s.save().
    let fn_factory = r#"
<script module lang="ts">
  import { make } from './lib';
  const s = make();
</script>
<script lang="ts">
  s.save();
</script>
"#;
    assert!(
        has_factory_fn_read(fn_factory, "make", "save"),
        "instance script call on module-script factory local must credit make -> save"
    );

    // Static factory local created in module script and read in instance script.
    let static_factory = r#"
<script module lang="ts">
  import { Store } from './lib';
  const s = Store.create();
</script>
<script lang="ts">
  console.log(s.value);
</script>
"#;
    assert!(
        has_factory_call_read(static_factory, "Store", "create", "value"),
        "instance script read on module-script static factory local must credit Store.value"
    );

    // Top-level declaration in instance script hides the module script local.
    let shadowed_top_level = r#"
<script module lang="ts">
  import { make } from './lib';
  const s = make();
</script>
<script lang="ts">
  const s = { save() {} };
  s.save();
</script>
"#;
    assert!(
        !has_factory_fn_read(shadowed_top_level, "make", "save"),
        "instance script top-level local must hide module script factory local"
    );

    // Parameter in instance script hides the module script local.
    let shadowed_param = r#"
<script module lang="ts">
  import { make } from './lib';
  const s = make();
</script>
<script lang="ts">
  function run(s: { save(): void }) {
    s.save();
  }
  run({ save() {} });
</script>
"#;
    assert!(
        !has_factory_fn_read(shadowed_param, "make", "save"),
        "instance script parameter must hide module script factory local"
    );
}

#[test]
fn module_script_after_instance_script_still_shares_factories() {
    let reversed = r#"
<script lang="ts">
  const s = Store.create();
  m.save();
</script>
<script module lang="ts">
  import { Store, make } from './lib';
  const m = make();
</script>
{s.value}
"#;
    assert!(
        has_factory_call_read(reversed, "Store", "create", "value"),
        "module script declared after instance script must still share Store import"
    );
    assert!(
        has_factory_fn_read(reversed, "make", "save"),
        "module script declared after instance script must still share factory local"
    );
}

/// A component whose module script imports `Store` and `make`.
fn with_module_script(module_tag: &str, instance: &str, markup: &str) -> String {
    format!(
        "<script {module_tag} lang=\"ts\">\nimport {{ Store, make }} from './lib';\n</script>\n\
         <script lang=\"ts\">\n{instance}\n</script>\n{markup}\n"
    )
}

#[test]
fn nested_factory_local_does_not_reach_markup() {
    for (form, instance) in [
        (
            "function",
            "const s = { value: 1 }; function init() { const s = Store.create(); return s; }",
        ),
        (
            "block",
            "const s = { value: 1 }; { const s = Store.create(); use(s); }",
        ),
        (
            "loop head",
            "const s = { value: 1 }; for (const s = Store.create(); ; ) { use(s); }",
        ),
        (
            "function call result",
            "const s = { value: 1 }; function init() { const s = make(); return s; }",
        ),
    ] {
        let source = with_module_script("module", instance, "{s.value}");
        assert!(
            !has_factory_call_read(&source, "Store", "create", "value")
                && !has_factory_fn_read(&source, "make", "value"),
            "{form}"
        );
    }
}

#[test]
fn nested_factory_local_does_not_replace_the_top_level_local() {
    let source = with_module_script(
        "module",
        "function init() { const s = Store.other(); return s; } const s = Store.create();",
        "{s.value}",
    );
    assert!(has_factory_call_read(&source, "Store", "create", "value"));
    assert!(!has_factory_call_read(&source, "Store", "other", "value"));
}

#[test]
fn nested_factory_local_of_a_vue_component_does_not_reach_the_template() {
    let source = r#"
<script lang="ts">
export default { name: 'App' };
</script>
<script setup lang="ts">
import { Store } from './lib';
const s = { value: 1 };
function init() { const s = Store.create(); return s; }
</script>
<template>{{ s.value }}</template>
"#;
    let module = crate::parse_source_to_module(FileId(0), Path::new("App.vue"), source, 0, false);
    assert!(!module.semantic_facts.iter().any(|fact| matches!(
        fact,
        SemanticFact::FactoryCallMemberAccess(access)
            if access.callee_object == "Store" && access.member == "value"
    )));
}

#[test]
fn context_module_attribute_shares_factories() {
    let source = with_module_script(
        r#"context="module""#,
        "const s = Store.create();",
        "{s.value}",
    );
    assert!(has_factory_call_read(&source, "Store", "create", "value"));
}

#[test]
fn only_a_value_binding_hides_a_module_script_import() {
    for (form, instance, expected) in [
        (
            "nested parameter",
            "function f(Store) { return Store.create().value; }",
            false,
        ),
        (
            "enum",
            "enum Store { A } console.log(Store.create().value);",
            false,
        ),
        (
            "namespace",
            "namespace Store { export const create = f; } console.log(Store.create().value);",
            false,
        ),
        (
            "type-only import",
            "import type { Store } from './types'; console.log(Store.create().value);",
            true,
        ),
    ] {
        let source = with_module_script("module", instance, "");
        assert_eq!(
            has_factory_call_read(&source, "Store", "create", "value"),
            expected,
            "{form}"
        );
    }
}
