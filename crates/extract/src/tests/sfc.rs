use crate::sfc::SfcScriptFlags;
use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;

use crate::parse_source_to_module;

fn parse_sfc(source: &str, filename: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new(filename), source, 0, false)
}

fn parse_sfc_with_complexity(source: &str, filename: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new(filename), source, 0, true)
}

#[test]
fn vue_scripts_stably_deduplicate_local_type_declarations() {
    let source = r#"
<script lang="ts">
interface Shared {}
namespace Scope {}
type Alias = string;
</script>
<script setup lang="ts">
interface Shared { value: string }
namespace Scope { export const value = 1 }
type Alias = number;
</script>
"#;
    let info = parse_sfc(source, "Merged.vue");

    let declarations: Vec<(&str, Option<usize>)> = info
        .local_type_declarations
        .iter()
        .map(|declaration| {
            (
                declaration.name.as_str(),
                usize::try_from(declaration.span.start).ok(),
            )
        })
        .collect();
    assert_eq!(
        declarations,
        [
            ("Shared", source.find("Shared")),
            ("Scope", source.find("Scope")),
            ("Alias", source.find("Alias")),
        ]
    );
}

#[test]
fn vue_script_import_spans_are_original_source_offsets() {
    let source = r#"<template><div /></template>

<script lang="ts">
import { helper } from './utils';
export const value = helper();
</script>
"#;
    let info = parse_sfc(source, "App.vue");
    let import = info
        .imports
        .iter()
        .find(|i| i.source == "./utils")
        .expect("script import extracted");
    let export = info
        .exports
        .iter()
        .find(|e| matches!(&e.name, crate::ExportName::Named(name) if name == "value"))
        .expect("script export extracted");
    let (import_line, _) =
        fallow_types::extract::byte_offset_to_line_col(&info.line_offsets, import.span.start);
    let (export_line, _) =
        fallow_types::extract::byte_offset_to_line_col(&info.line_offsets, export.span.start);
    assert_eq!(import_line, 4);
    assert_eq!(export_line, 5);
    assert_eq!(
        &source[import.source_span.start as usize..import.source_span.end as usize],
        "'./utils'"
    );
}

#[test]
fn vue_script_security_sink_spans_are_original_source_offsets() {
    let source = r#"<template><div /></template>

<script setup lang="ts">
const load = async (url: string) => {
  await fetch(url);
};
</script>
"#;
    let info = parse_sfc(source, "App.vue");
    assert_eq!(info.security_sinks().len(), 1);
    let sink = &info.security_sinks()[0];
    let (line, _) =
        fallow_types::extract::byte_offset_to_line_col(&info.line_offsets, sink.span_start);
    assert_eq!(line, 5);
    assert!(
        source[sink.span_start as usize..].starts_with("fetch(url)"),
        "sink span should point at fetch call in original SFC source",
    );
}

#[test]
fn vue_script_setup_template_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { formatDate } from './utils';
</script>
<template><p>{{ formatDate(value) }}</p></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"formatDate".to_string()),
        "script setup template usage should mark formatDate as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_normal_script_import_is_not_visible_to_template() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { formatDate } from './utils';
export default {};
</script>
<template><p>{{ formatDate(value) }}</p></template>
"#,
        "Comp.vue",
    );

    assert!(
        info.unused_import_bindings
            .contains(&"formatDate".to_string()),
        "normal script imports should not get template credit, got: {:?}",
        info.unused_import_bindings
    );
}

/// Vue joins `<script>` and `<script setup>` into one module (issue #4672).
/// `<script setup>` and the template can use an import of the plain block.
#[test]
fn vue_plain_script_import_is_credited_from_script_setup_and_template() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { inSetup, inTemplate, inPlain, unused, shadowed } from './utils';
import type { SetupProps } from './types';
export const fromPlain = inPlain();
</script>
<script setup lang="ts">
const value = inSetup();
const double = (shadowed: number): number => shadowed * 2;
defineProps<SetupProps>();
</script>
<template><p>{{ value }} {{ inTemplate }} {{ double(1) }}</p></template>
"#,
        "Comp.vue",
    );

    assert_eq!(info.unused_import_bindings, ["shadowed", "unused"]);
    assert!(
        info.value_referenced_import_bindings
            .contains(&"inSetup".to_string()),
        "a value use in <script setup> should classify the import as value-referenced, got: {:?}",
        info.value_referenced_import_bindings
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"SetupProps".to_string()),
        "a type use in <script setup> should classify the import as type-referenced, got: {:?}",
        info.type_referenced_import_bindings
    );
}

/// The instance script of a Svelte component can use an import of the module
/// script, because both blocks share one module scope.
#[test]
fn svelte_module_script_import_is_credited_from_instance_script() {
    let info = parse_sfc(
        r#"
<script module lang="ts">
import { inInstance, unused } from './utils';
</script>
<script lang="ts">
const value = inInstance();
</script>
<p>{value}</p>
"#,
        "Comp.svelte",
    );

    assert_eq!(info.unused_import_bindings, ["unused"]);
}

/// The plain `<script>` block of a Vue SFC cannot see the bindings of
/// `<script setup>`, so a use in the plain block does not credit an import of
/// `<script setup>`.
#[test]
fn vue_script_setup_import_is_not_credited_from_plain_script() {
    let info = parse_sfc(
        r#"
<script lang="ts">
export default { mounted() { onlySetup(); } };
</script>
<script setup lang="ts">
import { onlySetup } from './utils';
</script>
"#,
        "Comp.vue",
    );

    assert_eq!(info.unused_import_bindings, ["onlySetup"]);
}

/// The `generic="..."` constraint of `<script setup>` can name a type that the
/// plain `<script>` block imports.
#[test]
fn vue_plain_script_type_import_is_credited_from_generic_constraint() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import type { Base } from './types';
</script>
<script setup lang="ts" generic="T extends Base">
defineProps<{ item: T }>();
</script>
"#,
        "Comp.vue",
    );

    assert!(
        info.unused_import_bindings.is_empty(),
        "the generic constraint should credit Base, got: {:?}",
        info.unused_import_bindings
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"Base".to_string()),
        "the generic constraint should classify Base as type-referenced, got: {:?}",
        info.type_referenced_import_bindings
    );
}

/// The module script of a Svelte component cannot see the bindings of the
/// instance script.
#[test]
fn svelte_instance_script_import_is_not_credited_from_module_script() {
    let info = parse_sfc(
        r#"
<script module lang="ts">
export function run() { onlyInstance(); }
</script>
<script lang="ts">
import { onlyInstance } from './utils';
</script>
"#,
        "Comp.svelte",
    );

    assert_eq!(info.unused_import_bindings, ["onlyInstance"]);
}

/// A `$count` store subscription in the instance script reads the `count`
/// store that the module script imports.
#[test]
fn svelte_module_script_store_import_is_credited_from_instance_subscription() {
    let info = parse_sfc(
        r#"
<script module lang="ts">
import { count } from './stores';
</script>
<script lang="ts">
const doubled = $count * 2;
</script>
<p>{doubled}</p>
"#,
        "Comp.svelte",
    );

    assert!(
        info.unused_import_bindings.is_empty(),
        "the store subscription should credit count, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_v_for_alias_shadows_import_name() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { item } from './utils';
</script>
<template><li v-for="item in items">{{ item }}</li></template>
"#,
        "Comp.vue",
    );

    assert!(
        info.unused_import_bindings.contains(&"item".to_string()),
        "v-for alias should shadow imported item, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_template_namespace_access_marks_member_usage() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import * as utils from './utils';
</script>
<template><p>{{ utils.formatDate(value) }}</p></template>
"#,
        "Comp.vue",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "utils" && access.member == "formatDate"),
        "template namespace access should be recorded, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn vue_component_tag_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import FancyCard from './FancyCard.vue';
</script>
<template><FancyCard /><fancy-card /></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"FancyCard".to_string()),
        "component tag usage should mark FancyCard as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_custom_directive_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { vFocusTrap } from './directives';
</script>
<template><input v-focus-trap /></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"vFocusTrap".to_string()),
        "custom directive usage should mark vFocusTrap as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_custom_directive_value_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { tooltipText } from './utils';
</script>
<template><input v-tooltip="tooltipText" /></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"tooltipText".to_string()),
        "custom directive values should mark tooltipText as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_vbind_shorthand_credits_prop_usage() {
    // Props referenced ONLY via a value-less Vue 3.4+ same-name `v-bind`
    // shorthand (`:open` = `:open="open"`, `:some-prop` = `:some-prop="someProp"`)
    // must count as template usage, otherwise `unused-component-props`
    // false-flags them. Regression for #1641 (Vue side).
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { open, someProp } = defineProps<{ open: boolean; someProp: string }>();
</script>
<template><Child :open :some-prop /></template>
"#,
        "Parent.vue",
    );

    for name in ["open", "someProp"] {
        let prop = info
            .component_props()
            .iter()
            .find(|prop| prop.name == name)
            .unwrap_or_else(|| panic!("prop {name} should be harvested"));
        assert!(
            prop.used_in_template,
            "{name} is referenced via a value-less v-bind shorthand, so used_in_template should be true",
        );
    }
}

#[test]
fn vue_vbind_longform_shorthand_credits_prop_usage() {
    // The long-form `v-bind:open` value-less shorthand is equivalent to `:open`
    // and must credit the prop the same way. Regression for #1641 (Vue side).
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { open } = defineProps<{ open: boolean }>();
</script>
<template><Child v-bind:open /></template>
"#,
        "Parent.vue",
    );

    let prop = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "open")
        .expect("open prop should be harvested");
    assert!(
        prop.used_in_template,
        "open is referenced via a value-less v-bind:open, so used_in_template should be true",
    );
}

#[test]
fn vue_vbind_valued_does_not_credit_target_name() {
    // With an explicit value the `v-bind` argument is the binding target, not a
    // local reference: `:label="text"` references `text`, so a same-named prop
    // `label` stays unused.
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { label } = defineProps<{ label: string }>();
const text = 'hi';
</script>
<template><Child :label="text" /></template>
"#,
        "Parent.vue",
    );

    let prop = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "label")
        .expect("label prop should be harvested");
    assert!(
        !prop.used_in_template,
        ":label=\"text\" references text, not the prop label, so it stays unused",
    );
}

#[test]
fn vue_style_vbind_credits_prop_usage() {
    // A prop used ONLY via Vue SFC `<style> v-bind(prop)` (CSS v-bind) must count
    // as template usage; an unused prop stays flagged. Regression for the
    // unused-component-props style-v-bind gap.
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { accent, gap } = defineProps<{ accent: string; gap: string }>();
</script>
<template><div class="box" /></template>
<style scoped>
.box { color: v-bind(accent); }
</style>
"#,
        "Styled.vue",
    );

    let accent = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "accent")
        .expect("accent prop should be harvested");
    assert!(
        accent.used_in_template,
        "accent is referenced via <style> v-bind(accent), so used_in_template should be true",
    );
    let gap = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "gap")
        .expect("gap prop should be harvested");
    assert!(
        !gap.used_in_template,
        "gap is referenced nowhere, so it stays unused",
    );
}

#[test]
fn vue_style_vbind_member_and_string_forms_credit_prop_usage() {
    // `v-bind(props.color)` (member) and `v-bind('props.size')` (string form,
    // whose content is itself a JS expression) both credit the prop.
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const props = defineProps<{ color: string; size: string }>();
</script>
<template><div /></template>
<style>
.a { color: v-bind(props.color); }
.b { width: v-bind('props.size'); }
</style>
"#,
        "Styled.vue",
    );

    for name in ["color", "size"] {
        let prop = info
            .component_props()
            .iter()
            .find(|prop| prop.name == name)
            .unwrap_or_else(|| panic!("prop {name} should be harvested"));
        assert!(
            prop.used_in_template,
            "{name} is referenced via a <style> v-bind member/string form, so used_in_template should be true",
        );
    }
}

#[test]
fn vue_style_vbind_word_boundary_guard_does_not_credit() {
    // `zv-bind(accent)` is not the `v-bind` function; the boundary guard must
    // not credit `accent`, so the prop stays correctly flagged as unused.
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { accent } = defineProps<{ accent: string }>();
</script>
<template><div /></template>
<style>
.box { color: zv-bind(accent); }
</style>
"#,
        "Styled.vue",
    );

    let accent = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "accent")
        .expect("accent prop should be harvested");
    assert!(
        !accent.used_in_template,
        "zv-bind(accent) is not a v-bind() reference, so accent stays unused",
    );
}

#[test]
fn vue_style_vbind_multibyte_body_does_not_panic() {
    // A multi-byte UTF-8 character in the style body must not break byte-offset
    // scanning of `v-bind()`.
    let info = parse_sfc(
        r#"
<script setup lang="ts">
const { accent } = defineProps<{ accent: string }>();
</script>
<template><div /></template>
<style>
/* 日本語コメント */
.box { color: v-bind(accent); }
</style>
"#,
        "Styled.vue",
    );

    let accent = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "accent")
        .expect("accent prop should be harvested");
    assert!(
        accent.used_in_template,
        "accent is referenced via v-bind(accent) after a multibyte comment",
    );
}

#[test]
fn vue_v_on_object_syntax_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { handlers } from './utils';
</script>
<template><button v-on="handlers">Add</button></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"handlers".to_string()),
        "v-on object syntax should mark handlers as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_dynamic_directive_arguments_clear_unused_import_bindings() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { activeField, dynamicAttr, dynamicEvent, fieldMap, slotName } from './utils';
</script>
<template>
  <button v-on:[dynamicEvent]="handleClick" />
  <div v-bind:[dynamicAttr]="value" />
  <section v-bind:[fieldMap[activeField]]="value" />
  <List v-slot:[slotName]="{ slotName }">{{ slotName }}</List>
</template>
"#,
        "Comp.vue",
    );

    for binding in [
        "activeField",
        "dynamicAttr",
        "dynamicEvent",
        "fieldMap",
        "slotName",
    ] {
        assert!(
            !info.unused_import_bindings.contains(&binding.to_string()),
            "{binding} should be marked used via a dynamic directive argument, got: {:?}",
            info.unused_import_bindings
        );
    }
}

#[test]
fn vue_slot_default_initializer_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { fallbackItem } from './utils';
</script>
<template><List v-slot="{ item = fallbackItem }">{{ item }}</List></template>
"#,
        "Comp.vue",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"fallbackItem".to_string()),
        "slot default initializers should mark fallbackItem as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_template_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { formatDate } from './utils';
</script>
<p>{formatDate(value)}</p>
"#,
        "App.svelte",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"formatDate".to_string()),
        "template usage should mark formatDate as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_unused_import_binding_is_preserved() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { formatDate } from './utils';
</script>
<p>Hello</p>
"#,
        "App.svelte",
    );

    assert!(
        info.unused_import_bindings
            .contains(&"formatDate".to_string()),
        "unused script import should remain unused, got: {:?}",
        info.unused_import_bindings
    );
}

/// Svelte puts the module script and the instance script into one module
/// scope, so the markup can read an import of the module script.
#[test]
fn svelte_module_context_import_is_visible_to_template() {
    let info = parse_sfc(
        r#"
<script context="module" lang="ts">
import { formatDate } from './utils';
</script>
<script lang="ts">
const value = new Date();
</script>
<p>{formatDate(value)}</p>
"#,
        "App.svelte",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"formatDate".to_string()),
        "module-context import should get template credit, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_template_namespace_access_marks_member_usage() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import * as utils from './utils';
</script>
<p>{utils.formatDate(value)}</p>
"#,
        "App.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "utils" && access.member == "formatDate"),
        "template namespace access should be recorded, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn svelte_component_tag_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import FancyButton from './FancyButton.svelte';
</script>
<FancyButton />
"#,
        "App.svelte",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"FancyButton".to_string()),
        "component tag usage should mark FancyButton as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_directive_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { tooltip } from './actions';
</script>
<button use:tooltip>Hi</button>
"#,
        "App.svelte",
    );

    assert!(
        !info.unused_import_bindings.contains(&"tooltip".to_string()),
        "directive name usage should mark tooltip as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_attribute_value_usage_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { isActive } from './utils';
</script>
<button class:active={isActive}>Hi</button>
"#,
        "App.svelte",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"isActive".to_string()),
        "attribute value expressions should mark isActive as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_shorthand_directive_credits_prop_usage() {
    // Props referenced ONLY via `bind:`/`style:`/`class:` shorthand directives
    // (where the directive name IS the prop reference) must count as template
    // usage, otherwise `unused-component-props` false-flags them. Regression
    // for #1641.
    let info = parse_sfc(
        r#"
<script lang="ts">
let { open = $bindable(), height = '200px', active = false } = $props();
</script>
<details bind:open>
  <div style:height class:active>x</div>
</details>
"#,
        "Modal.svelte",
    );

    for name in ["open", "height", "active"] {
        let prop = info
            .component_props()
            .iter()
            .find(|prop| prop.name == name)
            .unwrap_or_else(|| panic!("prop {name} should be harvested"));
        assert!(
            prop.used_in_template,
            "{name} is referenced via a shorthand directive, so used_in_template should be true",
        );
    }
}

#[test]
fn svelte_directive_value_does_not_credit_target_name() {
    // With an explicit `={…}` value the directive name is a target (CSS
    // property / class name), not a local reference. The value expression is
    // credited; the bare target name is not, so a same-named prop stays unused.
    let info = parse_sfc(
        r#"
<script lang="ts">
let { height = '200px' } = $props();
let h = '300px';
</script>
<div style:height={h}>x</div>
"#,
        "Box.svelte",
    );

    let prop = info
        .component_props()
        .iter()
        .find(|prop| prop.name == "height")
        .expect("height prop should be harvested");
    assert!(
        !prop.used_in_template,
        "style:height={{h}} references h, not the prop height, so it stays unused",
    );
}

#[test]
fn svelte_store_subscription_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { page } from './stores';
</script>
<p>{$page.url.pathname}</p>
"#,
        "App.svelte",
    );

    assert!(
        !info.unused_import_bindings.contains(&"page".to_string()),
        "store subscription usage should mark page as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_attach_tag_clears_unused_import_binding() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { myAttach } from './attachments';
</script>
<div {@attach myAttach}></div>
"#,
        "App.svelte",
    );

    assert!(
        !info
            .unused_import_bindings
            .contains(&"myAttach".to_string()),
        "attach tag usage should mark myAttach as used, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn svelte_event_handler_arrow_member_call_marks_bound_class_member_usage() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { Counter } from './counter';
const counter = new Counter();
</script>
<button onclick={() => counter.bump()}>Increment</button>
"#,
        "App.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "Counter" && access.member == "bump"),
        "event handler method call should be resolved to Counter.bump, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn svelte_derived_rune_member_call_marks_bound_class_member_usage() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { Counter } from './counter';
const counter = $derived(new Counter());
</script>
<button onclick={() => counter.bump()}>Increment</button>
"#,
        "App.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "Counter" && access.member == "bump"),
        "$derived(new Counter()) should still resolve template member usage, got: {:?}",
        info.member_accesses
    );
}

/// A call of an imported factory reads the same class in the script and in the
/// markup. A parameter with the name of the import hides it.
#[test]
fn an_imported_factory_call_in_markup_reads_the_result() {
    const VUE: &str = "<script setup lang=\"ts\">import { make } from './make'; const kept = make();</script><template>";
    const SVELTE: &str =
        "<script module lang=\"ts\">import { make } from './make'; const kept = make();</script>";
    const ASTRO: &str = "---\nimport { make } from './make'; const kept = make();\n---\n";
    const SHADOWED: &str = "[() => ({ no() {} })].map((make) => make().no())";
    for (file, source) in [
        (
            "App.vue",
            format!(
                "{VUE}{{{{ make().save() }}}}{{{{ kept.load() }}}}{{{{ {SHADOWED} }}}}</template>"
            ),
        ),
        (
            "App.svelte",
            format!("{SVELTE}{{make().save()}}{{kept.load()}}{{{SHADOWED}}}"),
        ),
        (
            "App.astro",
            format!("{ASTRO}<p>{{make().save()}}{{kept.load()}}{{{SHADOWED}}}</p>"),
        ),
    ] {
        let mut reads: Vec<String> = parse_sfc(&source, file)
            .semantic_facts
            .iter()
            .filter_map(|fact| match fact {
                fallow_types::extract::SemanticFact::FactoryFnMemberAccess(access) => {
                    Some(format!("{}.{}", access.callee_name, access.member))
                }
                _ => None,
            })
            .collect();
        reads.sort_unstable();
        reads.dedup();
        assert_eq!(reads, ["make.load", "make.save"], "{file}");
    }
}

/// Markup reads the result of a static factory of an imported class. Each local
/// with the name of the class or of the result hides it.
#[test]
fn a_static_factory_result_in_markup_respects_local_names() {
    const MODULE: &str = "<script module lang=\"ts\">import { Store } from './lib'; const s = Store.create();</script>";
    const INSTANCE: &str =
        "<script lang=\"ts\">import { Store } from './lib'; const s = Store.get();</script>";
    for (source, reads_store) in [
        (format!("{MODULE}{{s.value}}"), true),
        (
            format!("{MODULE}<script>if (ok) {{ const s = 1; }}</script>{{s.value}}"),
            true,
        ),
        (
            format!("{MODULE}<script>const s = {{ value: 1 }};</script>{{s.value}}"),
            false,
        ),
        (
            format!("{MODULE}<script>export let s;</script>{{s.value}}"),
            false,
        ),
        (format!("{INSTANCE}{{s.value}}"), true),
        (
            format!(
                "{INSTANCE}<i onclick={{() => {{ try {{ go(); }} catch (s) {{ log(s.value); }} }}}}></i>"
            ),
            false,
        ),
        (format!("{INSTANCE}{{Store.create().value()}}"), true),
        (
            format!("{INSTANCE}{{#each stores as Store}}{{Store.create().value()}}{{/each}}"),
            false,
        ),
        (
            format!("{INSTANCE}{{stores.map((Store) => Store.create().value())}}"),
            false,
        ),
    ] {
        let reads = parse_sfc(&source, "App.svelte")
            .semantic_facts
            .iter()
            .any(|fact| match fact {
                fallow_types::extract::SemanticFact::FactoryCallMemberAccess(access) => {
                    access.callee_object == "Store" && access.member == "value"
                }
                fallow_types::extract::SemanticFact::FluentChainMemberAccess(chain) => {
                    chain.root_object == "Store" && chain.steps.iter().any(|step| step == "value")
                }
                _ => false,
            });
        assert_eq!(reads, reads_store, "{source}");
    }
}

#[test]
fn svelte_effect_and_inspect_runes_credit_import_usage() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { track, debug } from './utils';
$effect(() => track());
$inspect(debug());
</script>
"#,
        "App.svelte",
    );

    assert!(
        !info.unused_import_bindings.contains(&"track".to_string()),
        "$effect callback should credit track, got: {:?}",
        info.unused_import_bindings
    );
    assert!(
        !info.unused_import_bindings.contains(&"debug".to_string()),
        "$inspect argument should credit debug, got: {:?}",
        info.unused_import_bindings
    );
}

#[test]
fn vue_js_default_lang() {
    let info = parse_sfc(
        r"
<script>
import { createApp } from 'vue';
export default {};
</script>
",
        "JsVue.vue",
    );
    assert_eq!(info.imports.len(), 1);
}

#[test]
fn vue_script_lang_tsx() {
    let info = parse_sfc(
        r#"
<script lang="tsx">
import { defineComponent } from 'vue';
export default defineComponent({
    render() { return <div>Hello</div>; }
});
</script>
"#,
        "TsxVue.vue",
    );
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "vue");
}

/// The `generic="..."` attribute re-parses an augmented body and recomputes the
/// whole binding verdict, so the `import X = require('./x')` lane has to travel
/// with it. Without that the binding kept crediting its target on a
/// `generic="..."` script while the plain `<script setup>` next to it reported,
/// which made the verdict depend on which parse path the file happened to take
/// (issue #2365).
#[test]
fn vue_generic_attr_reports_an_unreferenced_import_equals_binding() {
    let generic = parse_sfc(
        r#"
<script setup lang="ts" generic="T extends { id: string }">
import GenTarget = require('./gen-target');
defineProps<{ item: T }>();
</script>
"#,
        "Generic.vue",
    );
    assert!(
        generic
            .unused_import_bindings
            .contains(&"GenTarget".to_string()),
        "an unreferenced import-equals binding reports on the generic= path too, got: {:?}",
        generic.unused_import_bindings,
    );

    // The plain `<script setup>` twin takes the other parse path and must reach
    // the same verdict.
    let plain = parse_sfc(
        r#"
<script setup lang="ts">
import PlainTarget = require('./plain-target');
defineProps<{ item: string }>();
</script>
"#,
        "Plain.vue",
    );
    assert!(
        plain
            .unused_import_bindings
            .contains(&"PlainTarget".to_string()),
        "the plain script path reports the same way, got: {:?}",
        plain.unused_import_bindings,
    );

    // Positive control: a referenced binding is not reported on either path, so
    // the assertions above are not passing because every binding lands there.
    let referenced = parse_sfc(
        r#"
<script setup lang="ts" generic="T extends { id: string }">
import UsedTarget = require('./used-target');
defineProps<{ item: T }>();
console.log(UsedTarget.alpha);
</script>
"#,
        "Used.vue",
    );
    assert!(
        !referenced
            .unused_import_bindings
            .contains(&"UsedTarget".to_string()),
        "a referenced binding is not unused, got: {:?}",
        referenced.unused_import_bindings,
    );
}

#[test]
fn vue_generic_attr_marks_type_only_import_as_type_referenced() {
    let info = parse_sfc(
        r#"
<script setup lang="ts" generic="T extends Test<boolean>">
import type { Test } from './types';
defineProps<{ item: T }>();
</script>
"#,
        "Parent.vue",
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"Test".to_string()),
        "Test referenced only via generic=\"...\" must be type-referenced, got: {:?}",
        info.type_referenced_import_bindings,
    );
    assert!(
        !info.unused_import_bindings.contains(&"Test".to_string()),
        "Test referenced only via generic=\"...\" must not be unused, got: {:?}",
        info.unused_import_bindings,
    );
}

#[test]
fn vue_generic_attr_marks_each_constraint_identifier() {
    let info = parse_sfc(
        r#"
<script setup lang="ts" generic="K extends keyof Foo, V extends Bar">
import type { Foo, Bar } from './shapes';
defineProps<{ key: K; value: V }>();
</script>
"#,
        "MultiGeneric.vue",
    );
    for name in ["Foo", "Bar"] {
        assert!(
            info.type_referenced_import_bindings
                .contains(&name.to_string()),
            "{name} from a multi-param generic= must be type-referenced, got: {:?}",
            info.type_referenced_import_bindings,
        );
    }
}

#[test]
fn svelte_generics_attr_marks_type_only_import_as_type_referenced() {
    let info = parse_sfc(
        r#"
<script lang="ts" generics="T extends Item">
import type { Item } from './types';
export let items: T[] = [];
</script>
"#,
        "List.svelte",
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"Item".to_string()),
        "Item referenced only via generics=\"...\" must be type-referenced, got: {:?}",
        info.type_referenced_import_bindings,
    );
    assert!(
        !info.unused_import_bindings.contains(&"Item".to_string()),
        "Item referenced only via generics=\"...\" must not be unused, got: {:?}",
        info.unused_import_bindings,
    );
}

#[test]
fn vue_generic_attr_handles_single_quotes() {
    let info = parse_sfc(
        "<script setup lang=\"ts\" generic='T extends Test'>\nimport type { Test } from './types';\ndefineProps<{ item: T }>();\n</script>",
        "SingleQuotedGeneric.vue",
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"Test".to_string()),
        "single-quoted generic= must still be scanned, got: {:?}",
        info.type_referenced_import_bindings,
    );
}

#[test]
fn vue_generic_attr_empty_value_is_inert() {
    let info = parse_sfc(
        r#"
<script setup lang="ts" generic="">
import { ref } from 'vue';
const x = ref(0);
</script>
"#,
        "EmptyGeneric.vue",
    );
    assert!(
        !info
            .type_referenced_import_bindings
            .contains(&"ref".to_string()),
        "empty generic= attribute must not introduce spurious type references",
    );
    assert!(
        info.value_referenced_import_bindings
            .contains(&"ref".to_string()),
        "ref must remain value-referenced, got: {:?}",
        info.value_referenced_import_bindings,
    );
}

#[test]
fn vue_script_src_bare_filename_normalized() {
    let info = parse_sfc(
        r#"<script src="logic.ts" lang="ts"></script><template><div/></template>"#,
        "App.vue",
    );
    assert_eq!(info.imports.len(), 1);
    assert_eq!(info.imports[0].source, "./logic.ts");
}

#[test]
fn svelte_script_src_relative_creates_no_import() {
    let info = parse_sfc(
        r#"<script src="./store.js"></script><div>hi</div>"#,
        "App.svelte",
    );
    assert!(
        info.imports.is_empty(),
        "Svelte relative script src should not create imports: {:?}",
        info.imports
    );
}

#[test]
fn svelte_head_script_src_creates_no_import() {
    let info = parse_sfc(
        r#"<svelte:head><script src="/some-lib.min.js" async></script></svelte:head>"#,
        "App.svelte",
    );
    assert!(
        info.imports.is_empty(),
        "Svelte head script src should not create imports: {:?}",
        info.imports
    );
}

#[test]
fn svelte_script_keeps_type_only_imports_used_as_annotations() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import type { TestType } from '../lib/types';

const test: TestType = { a: true };

export { test };
</script>
"#,
        "+page.svelte",
    );
    let import = info
        .imports
        .iter()
        .find(|i| i.source == "../lib/types")
        .expect("type-only import survives the SFC boundary");
    assert!(
        import.is_type_only,
        "import marked `import type` must keep is_type_only=true",
    );
    assert!(
        info.type_referenced_import_bindings
            .contains(&"TestType".to_string()),
        "TestType used as a type annotation must be tracked as type-referenced, got: {:?}",
        info.type_referenced_import_bindings,
    );
    assert!(
        !info
            .unused_import_bindings
            .contains(&"TestType".to_string()),
        "TestType referenced as a type annotation must not appear in unused_import_bindings",
    );
}

#[test]
fn vue_multiple_script_setup_invalid() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { ref } from 'vue';
</script>
<script setup lang="ts">
import { computed } from 'vue';
</script>
"#,
        "DuplicateSetup.vue",
    );
    assert!(info.imports.len() >= 2);
}

#[test]
fn svelte_script_with_context_and_generics() {
    let info = parse_sfc(
        r#"
<script context="module" lang="ts">
export function preload() { return {}; }
</script>
<script lang="ts" generics="T">
import { onMount } from 'svelte';
export let value: T;
</script>
"#,
        "ContextGenerics.svelte",
    );
    assert!(info.imports.iter().any(|i| i.source == "svelte"));
    assert!(!info.exports.is_empty());
}

#[test]
fn vue_script_src_with_body_ignored() {
    let info = parse_sfc(
        r#"<script src="./external.ts" lang="ts">
import { unused } from 'should-not-matter';
</script>"#,
        "SrcWithBody.vue",
    );
    assert!(info.imports.iter().any(|i| i.source == "./external.ts"));
}

#[test]
fn vue_v_for_typed_destructure_full_pipeline() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { items, index } from './data';
import type { Item } from './types';
</script>
<template><li v-for="({ id, name }: Item, , index) in items">{{ index }} {{ id }} {{ name }}</li></template>
"#,
        "TypedVFor.vue",
    );

    assert_eq!(info.unused_import_bindings, ["index"]);
    assert_eq!(info.type_referenced_import_bindings, ["Item"]);
}

#[test]
fn vue_v_slot_typed_destructure_full_pipeline() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { data } from './store';
import type { Row, Unused } from './types';
import type * as State from './state';
import List from './List.vue';
</script>
<template>
  <List v-slot="{ data, loading }: { data: Row, loading: State.Loading }">{{ data }}</List>
</template>
"#,
        "TypedSlot.vue",
    );

    assert_eq!(info.unused_import_bindings, ["Unused", "data"]);
    assert_eq!(info.type_referenced_import_bindings, ["Row", "State"]);
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "State" && access.member == "Loading")
    );
}

#[test]
fn vue_script_setup_records_split_type_and_value_usage() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import { Status } from './status';

const current = 'open' as Status;
const options = Object.values(Status);
</script>
"#,
        "SplitUsage.vue",
    );

    assert_eq!(
        info.type_referenced_import_bindings,
        vec!["Status".to_string()]
    );
    assert_eq!(
        info.value_referenced_import_bindings,
        vec!["Status".to_string()]
    );
}

#[test]
fn vue_template_control_flow_adds_synthetic_template_entry() {
    // Nested `v-for` inside `v-if` plus a ternary binding must surface a
    // `<template>` complexity entry alongside the script function, proving the
    // template scan is wired into `parse_sfc_to_module` under `need_complexity`.
    let info = parse_sfc_with_complexity(
        r#"<script setup>
const helper = () => { if (flag) return 1; return 0; };
</script>
<template>
  <div v-if="user?.enabled && ready">
    <li v-for="item in items" :key="item.id">
      <badge :color="item.level > 3 ? 'red' : 'green'" />
    </li>
  </div>
</template>
"#,
        "VueTemplateComplexity.vue",
    );

    let template = info
        .complexity
        .iter()
        .find(|fc| fc.name == "<template>")
        .expect("vue template control flow should add a <template> entry");
    assert!(template.cyclomatic > 1, "{template:?}");
    assert!(template.cognitive > 0, "{template:?}");
    // The script function must still be present (template entry is additive).
    assert!(info.complexity.iter().any(|fc| fc.name == "helper"));
}

#[test]
fn svelte_template_control_flow_adds_synthetic_template_entry() {
    let info = parse_sfc_with_complexity(
        r"<script>
const helper = () => { if (flag) return 1; return 0; };
</script>
{#if user?.enabled && ready}
  {#each items as item (item.id)}
    <p>{item.level > 3 ? 'high' : 'low'}</p>
  {/each}
{:else if fallback}
  <p>fallback</p>
{/if}
",
        "SvelteTemplateComplexity.svelte",
    );

    let template = info
        .complexity
        .iter()
        .find(|fc| fc.name == "<template>")
        .expect("svelte template control flow should add a <template> entry");
    assert!(template.cyclomatic > 1, "{template:?}");
    assert!(template.cognitive > 0, "{template:?}");
    assert!(info.complexity.iter().any(|fc| fc.name == "helper"));
}

#[test]
fn svelte_top_level_snippet_adds_its_own_unit() {
    let info = parse_sfc_with_complexity(
        r"<script>
const helper = () => { if (flag) return 1; return 0; };
</script>
{#snippet rowBody(row)}
  {#if row.active}
    {#each row.cells as cell}
      <p>{cell.length > 3 ? 'wide' : 'thin'}</p>
    {/each}
  {:else}
    <p>-</p>
  {/if}
{/snippet}
{#each rows as row (row.id)}
  {@render rowBody(row)}
{/each}
",
        "SvelteSnippet.svelte",
    );

    let snippet = info
        .complexity
        .iter()
        .find(|fc| fc.name == "<snippet:rowBody>")
        .expect("a top-level snippet becomes its own module.complexity unit");
    let template = info
        .complexity
        .iter()
        .find(|fc| fc.name == "<template>")
        .expect("the parent template keeps its own unit");
    assert!(snippet.cyclomatic > 1, "{snippet:?}");
    assert!(
        template.cyclomatic < snippet.cyclomatic,
        "the parent no longer accumulates the snippet body: template {template:?} vs snippet {snippet:?}"
    );
    assert!(info.complexity.iter().any(|fc| fc.name == "helper"));
}

#[test]
fn vue_script_control_flow_not_counted_in_template_entry() {
    // The `<script>` has an if/for, but the template is trivial: there must be
    // no `<template>` entry (proving script control flow is masked out and not
    // double-counted by the template scan).
    let info = parse_sfc_with_complexity(
        r"<script setup>
const helper = () => {
  if (a && b) return go();
  for (const i of items) use(i);
  return 0;
};
</script>
<template><p>Static</p></template>
",
        "VueScriptOnly.vue",
    );

    assert!(
        !info.complexity.iter().any(|fc| fc.name == "<template>"),
        "trivial template must not inherit script control flow: {:?}",
        info.complexity
    );
    // The script function is still scored on its own.
    let helper = info
        .complexity
        .iter()
        .find(|fc| fc.name == "helper")
        .expect("script function should still be scored");
    assert!(helper.cyclomatic > 1, "{helper:?}");
}

#[test]
fn svelte_malformed_template_does_not_panic_or_add_entry() {
    let info = parse_sfc_with_complexity(
        r"<script>const x = 1;</script>
{#if a && </p>
",
        "SvelteMalformed.svelte",
    );

    assert!(
        !info.complexity.iter().any(|fc| fc.name == "<template>"),
        "malformed template must not add a recovered entry: {:?}",
        info.complexity
    );
}

#[test]
fn svelte_typed_snippet_full_pipeline() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import { cn } from '$lib/utils';
type Props = { href?: string; content?: string };
</script>

{#snippet Link({ href, content }: Props)}
	<a {href}>{content}</a>
{/snippet}

{@render Link({ href: "/", content: "Home" })}
"#,
        "TypedSnippet.svelte",
    );

    assert!(
        info.unused_import_bindings.contains(&"cn".to_string()),
        "cn should be unused, got unused: {:?}",
        info.unused_import_bindings
    );
}

/// Issue #8079: the type annotation of a snippet parameter reads an import, and
/// the names that the parameter declares stay local.
#[test]
fn svelte_snippet_parameter_types_credit_imports() {
    for params in [
        "item: Row",
        "item: Array<Row>",
        "{ item }: Row",
        "{ id: item }: { id: Row }",
        "first: string, item?: Row",
    ] {
        let info = parse_sfc(
            &format!(
                r#"
<script lang="ts">
import type {{ Row, Unused }} from './types';
import {{ item }} from './data';
</script>

{{#snippet row({params})}}<p>{{item}}</p>{{/snippet}}
"#
            ),
            "TypedSnippetParameter.svelte",
        );

        assert_eq!(info.unused_import_bindings, ["Unused", "item"], "{params}");
        assert_eq!(info.type_referenced_import_bindings, ["Row"], "{params}");
    }
}

/// Issue #8091: a generic snippet and a line comment after the last parameter
/// keep the type reads and the local names.
#[test]
fn svelte_generic_and_commented_snippets_credit_imports() {
    for snippet in [
        "row<T extends Row>(item: T)",
        "row<T extends Row>(item)",
        "row <T, U extends Array<Row>>({ item }: { item: U }, other: T)",
        "row<T extends (value: Row) => void>(item: T)",
        "row(\n  item: Row, // the row\n)",
        "row(\n  item: Row // the row\n)",
        "row<T extends Row>(\n  item: T, // the row\n)",
    ] {
        let info = parse_sfc(
            &format!(
                r#"
<script lang="ts">
import type {{ Row, Unused, T }} from './types';
import {{ item, value }} from './data';
</script>

{{#snippet {snippet}}}<p>{{item}}</p>{{/snippet}}
<p>{{value}}</p>
"#
            ),
            "GenericSnippet.svelte",
        );

        assert_eq!(
            info.unused_import_bindings,
            ["T", "Unused", "item"],
            "{snippet}"
        );
        assert_eq!(info.type_referenced_import_bindings, ["Row"], "{snippet}");
    }
}

/// Issue #475: a `.vue` file with a leading UTF-8 BOM must produce the same
/// `<script>` body line numbers as the same file without the BOM. The BOM is
/// stripped by `parse_source_to_module` before the SFC dispatcher sees the
/// source, so byte-range slicing of the `<script>` block lines up the same
/// way in both runs. Tech-lead Maeve flagged this as the one corner the plan
/// did not explicitly trace.
#[test]
fn sfc_vue_with_leading_bom_produces_same_script_line_numbers_as_without_bom() {
    let body = "<script lang=\"ts\">\n\
                import { ref } from 'vue';\n\
                export const counter = ref(0);\n\
                </script>\n\
                <template><div>{{ counter }}</div></template>\n";
    let with_bom = format!("\u{FEFF}{body}");

    let plain = parse_sfc(body, "Comp.vue");
    let bom = parse_sfc(&with_bom, "Comp.vue");

    assert_eq!(
        plain.exports.len(),
        bom.exports.len(),
        "BOM must not change the export count",
    );
    let plain_counter = plain
        .exports
        .iter()
        .find(|e| e.name.matches_str("counter"))
        .expect("plain Vue source exports `counter`");
    let bom_counter = bom
        .exports
        .iter()
        .find(|e| e.name.matches_str("counter"))
        .expect("BOM-bearing Vue source exports `counter`");
    assert_eq!(
        (plain_counter.span.start, plain_counter.span.end),
        (bom_counter.span.start, bom_counter.span.end),
        "Vue `<script>` body byte span must be identical with or without leading BOM",
    );
    assert_eq!(
        plain.imports.len(),
        bom.imports.len(),
        "BOM must not change the import count",
    );
}

#[test]
fn captures_unresolved_pascal_tags_with_zero_imports() {
    let info = parse_sfc(
        r#"
<script setup lang="ts"></script>
<template>
  <Card001 />
  <BaseButton>hi</BaseButton>
  <div><span /></div>
</template>
"#,
        "pages/index.vue",
    );
    assert!(info.imports.is_empty(), "fixture has no imports");
    assert!(
        info.auto_import_candidates()
            .contains(&"Card001".to_string())
    );
    assert!(
        info.auto_import_candidates()
            .contains(&"BaseButton".to_string())
    );
    assert!(!info.auto_import_candidates().contains(&"div".to_string()));
    assert!(!info.auto_import_candidates().contains(&"span".to_string()));
}

#[test]
fn captures_kebab_tag_as_pascal_candidate() {
    let info = parse_sfc(
        r#"
<script setup lang="ts"></script>
<template><base-button /></template>
"#,
        "pages/about.vue",
    );
    assert!(
        info.auto_import_candidates()
            .contains(&"BaseButton".to_string())
    );
    assert!(
        !info
            .auto_import_candidates()
            .contains(&"base-button".to_string())
    );
    assert!(
        !info
            .auto_import_candidates()
            .contains(&"baseButton".to_string())
    );
}

#[test]
fn imported_component_tag_is_not_an_auto_import_candidate() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
import Card001 from './Card001.vue';
</script>
<template><Card001 /></template>
"#,
        "pages/index.vue",
    );
    assert!(
        !info
            .auto_import_candidates()
            .contains(&"Card001".to_string())
    );
}

#[test]
fn captures_script_setup_auto_import_candidates() {
    let info = parse_sfc(
        r#"
<script setup lang="ts">
useCounter();
const label = formatPrice(10);
const localOnly = () => label;
localOnly();
type Local = UseTypeOnly;
</script>
<template><Card001 /></template>
"#,
        "pages/index.vue",
    );

    assert!(
        info.auto_import_candidates()
            .contains(&"useCounter".to_string())
    );
    assert!(
        info.auto_import_candidates()
            .contains(&"formatPrice".to_string())
    );
    assert!(
        info.auto_import_candidates()
            .contains(&"Card001".to_string())
    );
    assert!(
        !info
            .auto_import_candidates()
            .contains(&"UseTypeOnly".to_string())
    );
    assert!(
        !info
            .auto_import_candidates()
            .contains(&"localOnly".to_string())
    );
}

// unused-load-data-key Primitive B: SvelteKit route components credit the `data`
// prop as a template-visible root so `{data.x}` / `{#each data.items as i}`
// markup reads emit `data.<key>` member accesses for the cross-file join.

#[test]
fn sveltekit_data_prop_template_member_access_in_page_svelte() {
    let info = parse_sfc(
        r#"
<script lang="ts">
export let data;
</script>
<h1>{data.title}</h1>
<p>{data.user.name}</p>
"#,
        "src/routes/+page.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "title"),
        "template `data.title` should be recorded, got: {:?}",
        info.member_accesses
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "user"),
        "template `data.user` (nested) should record the first member, got: {:?}",
        info.member_accesses
    );
}

// Regression: a typed route `data` prop (`export let data: PageData`) must keep
// its template `data.<key>` accesses keyed on `data`. The typed binding
// (`data -> PageData`) otherwise remaps a component-attribute access
// (`<Post postId={data.postId} />`) onto the generated `$types` alias
// (`PageData.postId`), which made the cross-file load-data join miss the consumer
// read and false-flag the `load()` return key. Caught on the `query` benchmark.
#[test]
fn sveltekit_typed_data_prop_template_attribute_stays_data_keyed() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import Post from '$lib/Post.svelte'
import type { PageData } from './$types'
export let data: PageData
</script>
<Post postId={data.postId} />
"#,
        "src/routes/[postId]/+page.svelte",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "postId"),
        "typed-data component-attribute `data.postId` should be recorded, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn sveltekit_typed_data_prop_script_read_stays_data_keyed() {
    let info = parse_sfc(
        r#"
<script lang="ts">
import type { PageData } from './$types'
export let data: PageData
const greeting = data.message
</script>
<h1>{greeting}</h1>
"#,
        "src/routes/+page.svelte",
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "message"),
        "typed-data script-side `data.message` should be recorded, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn sveltekit_data_prop_each_block_member_access_in_page_svelte() {
    let info = parse_sfc(
        r#"
<script lang="ts">
export let data;
</script>
{#each data.items as item}
  <li>{item}</li>
{/each}
"#,
        "src/routes/blog/+page.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "items"),
        "`{{#each data.items as item}}` should record `data.items`, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn sveltekit_data_prop_credited_in_layout_svelte() {
    let info = parse_sfc(
        r#"
<script lang="ts">
export let data;
</script>
<nav>{data.menu}</nav>
"#,
        "src/routes/+layout.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "menu"),
        "`+layout.svelte` should credit `data.menu`, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn sveltekit_data_prop_credited_in_layout_reset_page() {
    // Layout-reset route components (`+page@.svelte`, `+page@named.svelte`,
    // `+page@(group).svelte`, `+layout@named.svelte`) still receive the `load()`
    // `data` prop, so they must be credited too.
    for filename in [
        "src/routes/marketing/+page@.svelte",
        "src/routes/marketing/+layout@named.svelte",
        "src/routes/promo/+page@(checkout).svelte",
    ] {
        let info = parse_sfc(
            r#"
<script lang="ts">
export let data;
</script>
<h1>{data.title}</h1>
"#,
            filename,
        );

        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == "data" && access.member == "title"),
            "layout-reset route `{filename}` should credit `data.title`, got: {:?}",
            info.member_accesses
        );
    }
}

#[test]
fn sveltekit_data_credit_excludes_error_and_non_route_plus_files() {
    // `+error.svelte` receives `$page.error`, not the `load()` `data` prop, and a
    // `+pageHelper.svelte` is not a SvelteKit route file, so neither is credited.
    for filename in ["src/routes/+error.svelte", "src/routes/+pageHelper.svelte"] {
        let info = parse_sfc(
            r#"
<script lang="ts">
export let data;
</script>
<h1>{data.title}</h1>
"#,
            filename,
        );

        assert!(
            !info
                .member_accesses
                .iter()
                .any(|access| access.object == "data"),
            "`{filename}` must not credit `data.*`, got: {:?}",
            info.member_accesses
        );
    }
}

#[test]
fn sveltekit_data_prop_not_credited_in_non_route_svelte() {
    // A non-route component's `data` is a parent-passed prop, NOT load() data, so
    // crediting it as LOAD DATA would be semantically wrong. Route-narrowing keeps
    // the load-data credit off ordinary `.svelte` files.
    //
    // Since W1.1's `$props()` harvest, the `data` prop IS harvested as an ordinary
    // `ComponentProp` and credited as a template root, so `{data.title}` now emits
    // a `data.title` member access keyed on `data`. That access is inert: the
    // `unused-load-data-key` detector's sibling channel only reads `data.<key>`
    // from the `+page.svelte` SIBLING of a `load()` producer's route directory, so
    // a `src/lib/Card.svelte` is never consumed by the load-data join. The
    // load-data-specific signal (`has_load_data_whole_use`) must stay off here.
    let info = parse_sfc(
        r#"
<script lang="ts">
let { data } = $props();
</script>
<h1>{data.title}</h1>
"#,
        "src/lib/Card.svelte",
    );

    // The prop is harvested generically (W1.1), so the template member access is
    // present and keyed on `data` (inert for the route-pinned load-data join).
    assert!(
        info.member_accesses
            .iter()
            .any(|access| access.object == "data" && access.member == "title"),
        "non-route `data` prop is harvested generically and credited in markup, got: {:?}",
        info.member_accesses
    );
    // The SvelteKit load-data-specific whole-`data` abstain signal must NOT fire on
    // a non-route component (it is gated to route components via `credit_load_data`).
    assert!(
        !info.has_load_data_whole_use(),
        "non-route `Card.svelte` must not set the load-data whole-use signal"
    );
}

#[test]
fn sveltekit_page_store_data_key_recovered_in_script_and_template() {
    // unused-load-data-key Primitive C cross-context contract: a SvelteKit global
    // page-store `data` read recovers the nested `page.data.<key>` member access in
    // BOTH the component `<script>` (Svelte 5 `$app/state`) and the markup
    // (`{$page.data.X}` Svelte 4 store / `{page.data.X}` Svelte 5 rune). The script
    // side already emitted the dotted object via the visitor's recursive
    // member-name builder; this locks that contract and the template recovery.
    let info = parse_sfc(
        r#"
<script lang="ts">
import { page } from '$app/state';
const id = page.data.session;
</script>
<h1>{page.data.title}</h1>
"#,
        "src/lib/Header.svelte",
    );

    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "page.data" && a.member == "session"),
        "script `page.data.session` should be recorded, got: {:?}",
        info.member_accesses
    );
    assert!(
        info.member_accesses
            .iter()
            .any(|a| a.object == "page.data" && a.member == "title"),
        "template `page.data.title` should be recovered, got: {:?}",
        info.member_accesses
    );
}

#[test]
fn route_component_template_bind_data_shorthand_is_whole_use() {
    // `bind:data` is `bind:data={data}`: the child can read and write any key.
    let source = "<script lang=\"ts\">\n  let { data } = $props();\n</script>\n<Child bind:data />";
    let info = parse_sfc(source, "+page.svelte");
    assert!(
        info.has_load_data_whole_use(),
        "bind:data shorthand is a whole-data use"
    );
}

#[test]
fn route_component_template_data_call_argument_is_whole_use() {
    // `{format(data)}` gives the whole `data` object to a function, the same as
    // `fn(data)` in the script.
    let source =
        "<script lang=\"ts\">\n  let { data } = $props();\n</script>\n<p>{format(data)}</p>";
    let info = parse_sfc(source, "+page.svelte");
    assert!(
        info.has_load_data_whole_use(),
        "a template call argument is a whole-data use"
    );
}

#[test]
fn route_component_template_whole_data_forms_are_whole_use() {
    // Each markup form passes the whole `data` prop, also inside a block and on
    // a special element. `{#if data}` is a plain mention, so the detector
    // abstains there too: an abstention only removes reports.
    for markup in [
        "<Child data=\"{data}\" />",
        "<svelte:component this={Child} {...data} />",
        "{#if ready}<Child {data} />{/if}",
        "{#await load()}<p>wait</p>{:then}<Child {data} />{/await}",
        "<Child bind:data={data} />",
        "{#if data}<p>{data.title}</p>{/if}",
    ] {
        let source =
            format!("<script lang=\"ts\">\n  let {{ data }} = $props();\n</script>\n{markup}");
        let info = parse_sfc(&source, "+page.svelte");
        assert!(
            info.has_load_data_whole_use(),
            "{markup} must set the whole-data-use flag"
        );
    }
}

#[test]
fn route_component_template_data_text_and_shadowed_shorthand_are_not_whole_use() {
    // A `{data}` text node is not an attribute, and an `{#each}` local named
    // `data` shadows the route prop.
    let source = "<script lang=\"ts\">\n  let { data } = $props();\n</script>\n<p>{data.title}</p>\n{#each data.items as data}<Child {data} />{/each}";
    let info = parse_sfc(source, "+page.svelte");
    assert!(
        !info.has_load_data_whole_use(),
        "a shadowed {{data}} shorthand must not set the whole-data-use flag"
    );
}

#[test]
fn vue_v_for_over_props_items_credits_element_class_members() {
    // Issue #1711: `v-for="(util, i) of props.items"` where the prop `items` is
    // typed `Util[]` via `defineProps<{ items: Util[] }>()`. The loop item must
    // be typed to the element class `Util`, so `util.id` / `util.getValue()`
    // credit `Util.id` / `Util.getValue` instead of reporting unused-class-member.
    let source = r#"
<script setup lang="ts">
import type { Util } from './utils/Util'
const props = defineProps<{ items: Util[] }>()
</script>
<template>
  <div v-for="(util, i) of props.items" :key="i">
    <span>{{ util.id }}</span>
    <span>{{ util.getValue() }}</span>
  </div>
</template>
"#;
    let info = parse_sfc(source, "App.vue");

    for member in ["id", "getValue"] {
        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == "Util" && access.member == member),
            "props.items v-for item `util.{member}` should map to Util.{member}, found: {:?}",
            info.member_accesses
        );
    }
}

#[test]
fn vue_v_for_over_props_items_untyped_field_leaves_item_unmapped() {
    // Neuter check: a prop field typed as a non-class array (`number[]`) yields
    // no element class, so the loop item stays unmapped and its member accesses
    // credit no user class (over-credit only, never a false positive).
    let source = r#"
<script setup lang="ts">
const props = defineProps<{ items: number[] }>()
</script>
<template>
  <div v-for="(util, i) of props.items" :key="i">{{ util.toFixed() }}</div>
</template>
"#;
    let info = parse_sfc(source, "App.vue");

    assert!(
        !info
            .member_accesses
            .iter()
            .any(|access| access.object == "Util"),
        "a non-class array prop field must not type the loop item, found: {:?}",
        info.member_accesses
    );
}

#[test]
fn vue_script_typed_property_fact_survives_sfc_merge() {
    // Issue #1785 review finding: the SFC merge path must carry typed
    // semantic facts, so a Vue `<script>` consuming a class through an
    // IMPORTED interface property hop emits the cross-module fact.
    let info = parse_sfc(
        r#"
<script lang="ts">
import type { SharedOpts } from './opts';

export class UserS {
    constructor(private opts: SharedOpts) {}
    run() {
        this.opts.c.viaShared();
    }
}
</script>
<template><div></div></template>
"#,
        "App.vue",
    );
    assert!(
        info.semantic_facts.iter().any(|fact| {
            matches!(
                fact,
                fallow_types::extract::SemanticFact::TypedPropertyMemberAccess(access)
                    if access.type_name == "SharedOpts" && access.member == "viaShared"
            )
        }),
        "the typed-property fact should survive the SFC merge, found: {:?}",
        info.semantic_facts
    );
}

#[test]
fn vue_script_setup_top_level_await_import_stays_lazy() {
    let source = r#"
<script>
const { a } = await import("./module-level");
</script>
<script setup>
const { b } = await import("./setup-level");
</script>
"#;
    let info = parse_sfc(source, "Lazy.vue");
    assert_eq!(
        crate::tests::eager_dynamic_import_sources(&info),
        ["./module-level"]
    );
    assert!(
        info.dynamic_imports
            .iter()
            .any(|import| import.source == "./setup-level")
    );
}

#[test]
fn svelte_instance_top_level_await_import_stays_lazy() {
    let source = r#"
<script module>
const { a } = await import("./module-level");
</script>
<script>
const { b } = await import("./instance-level");
</script>
"#;
    let info = parse_sfc(source, "Lazy.svelte");
    assert_eq!(
        crate::tests::eager_dynamic_import_sources(&info),
        ["./module-level"]
    );
    assert!(
        info.dynamic_imports
            .iter()
            .any(|import| import.source == "./instance-level")
    );
}

/// The text of `source` at a byte offset that an SFC fact reports.
fn text_at(source: &str, offset: u32) -> &str {
    &source[offset as usize..]
}

const SCRIPT_AFTER_MARKUP: &str = r#"<template><div /></template>

<script setup lang="ts">
import { inject } from "vue";
import dynamic from "next/dynamic";
import { KEY } from "./keys";
const value = inject(KEY);
const Lazy = dynamic(() => import("./lazy"), { ssr: false });
const id = req.query.id;
"use client";
callee.path();
</script>
"#;

#[test]
fn sfc_script_callee_use_offset_points_at_the_call() {
    let info = parse_sfc(SCRIPT_AFTER_MARKUP, "Comp.vue");
    let callee = info
        .callee_uses
        .iter()
        .find(|use_site| use_site.callee_path == "callee.path")
        .expect("callee use");
    assert!(!callee.span_starts.is_empty());
    for &start in &callee.span_starts {
        assert!(text_at(SCRIPT_AFTER_MARKUP, start).starts_with("callee.path()"));
    }
}

#[test]
fn sfc_script_di_key_site_offset_points_at_the_call() {
    let info = parse_sfc(SCRIPT_AFTER_MARKUP, "Comp.vue");
    let site = info.di_key_sites().first().expect("inject site");
    assert!(text_at(SCRIPT_AFTER_MARKUP, site.span_start).starts_with("inject(KEY)"));
}

#[test]
fn sfc_script_misplaced_directive_offset_points_at_the_directive() {
    let info = parse_sfc(SCRIPT_AFTER_MARKUP, "Comp.vue");
    let site = info
        .misplaced_directives()
        .first()
        .expect("misplaced directive");
    assert!(text_at(SCRIPT_AFTER_MARKUP, site.span_start).starts_with("\"use client\""));
}

#[test]
fn sfc_script_tainted_binding_offset_points_at_the_read() {
    let info = parse_sfc(SCRIPT_AFTER_MARKUP, "Comp.vue");
    let binding = info
        .tainted_bindings()
        .iter()
        .find(|binding| binding.local == "id")
        .expect("tainted binding");
    assert!(text_at(SCRIPT_AFTER_MARKUP, binding.source_span_start).starts_with("req.query.id"));
}

#[test]
fn sfc_script_client_only_import_offset_matches_the_dynamic_import() {
    let info = parse_sfc(SCRIPT_AFTER_MARKUP, "Comp.vue");
    let import = info
        .dynamic_imports
        .iter()
        .find(|import| import.source == "./lazy")
        .expect("dynamic import");
    assert_eq!(
        info.client_only_dynamic_import_spans(),
        vec![import.span.start]
    );
}

/// A Vue class component declares its options in a `@Component` decorator
/// from `vue-class-component` or `vue-facing-decorator`. Its `template` is a
/// Vue template, not an Angular one, and SFC scripts are never Angular.
#[test]
fn a_vue_class_component_decorator_is_not_an_angular_component() {
    let source = "<script>@Component({selector:'x-a',templateUrl:'./a.html',\
                  template:`<x-b/>`}) export default class A {}</script>";
    let info = parse_sfc_with_complexity(source, "App.vue");
    assert_eq!(info.exports.len(), 1);
    assert!(!info.has_angular_component_template_url());
    assert!(
        !info
            .imports
            .iter()
            .any(|import| import.source == "./a.html")
    );
}

#[test]
fn an_empty_template_in_a_class_component_decorator_parses() {
    let info = parse_sfc(
        "<script>@Component({template:``})class{}</script>",
        "App.vue",
    );
    assert_eq!(info.parse_error_count, 0);
}

/// Svelte markup can hold a `<script>` element with brace attribute
/// expressions. A `>` inside such an expression must not end the opening tag,
/// or the rest of the expression becomes the script body and fails to parse.
/// See issue #4828.
#[test]
fn a_gt_in_a_brace_attribute_of_a_svelte_markup_script_does_not_end_the_tag() {
    for markup in [
        r#"<script src="/embed.js" onload={() => {}}></script>"#,
        r#"<script src="/embed.js" data-big={2 > 1}></script>"#,
        r#"<script src="/embed.js" onerror={() => (failed = "}>")}></script>"#,
    ] {
        let source = format!(
            "<script>\nimport {{ used }} from './used';\nlet failed = false;\n</script>\n\n\
             {{#if used}}\n    {markup}\n{{/if}}\n"
        );
        let info = parse_sfc(&source, "A.svelte");
        assert_eq!(info.parse_error_count, 0, "{markup}");
        assert!(!info.parse_panicked(), "{markup}");
        assert!(
            info.imports.iter().any(|import| import.source == "./used"),
            "{markup}"
        );
    }
}

#[test]
fn the_script_tag_scan_skips_brace_attribute_expressions() {
    let source = "<script>const a = 1;</script>\n\
                  <script src=\"/x.js\" onload={() => { if (a > 1) {} }}></script>\n\
                  <script src=\"/y.js\" data-x={`>${'}'}`}></script>";
    let scripts = crate::sfc::extract_sfc_scripts(source);
    let bodies: Vec<&str> = scripts.iter().map(|script| script.body.as_str()).collect();
    assert_eq!(bodies, ["const a = 1;", "", ""]);
}

#[test]
fn an_unbalanced_brace_in_script_attributes_still_finds_the_block() {
    let scripts = crate::sfc::extract_sfc_scripts(
        "<script data-x={ lang=\"ts\">const a: number = 1;</script>",
    );
    assert_eq!(scripts.len(), 1);
    assert_eq!(scripts[0].body, "const a: number = 1;");
}

/// Vue SFCs use the same script tag scan. A `generic` attribute can hold
/// braces and a `>`, and the scan must still find the body that follows.
#[test]
fn a_vue_generic_attribute_with_braces_and_gt_keeps_the_script_body() {
    let source = "<script setup lang=\"ts\" generic=\"T extends Record<string, { a: number }>\">\n\
                  import { helper } from './helper';\n\
                  helper();\n\
                  </script>\n\
                  <template><div /></template>\n";
    let scripts = crate::sfc::extract_sfc_scripts(source);
    assert_eq!(scripts.len(), 1);
    assert!(scripts[0].flags.contains(SfcScriptFlags::IS_SETUP));
    assert!(scripts[0].flags.contains(SfcScriptFlags::IS_TYPESCRIPT));
    assert!(
        scripts[0]
            .body
            .contains("import { helper } from './helper';")
    );

    let info = parse_sfc(source, "Generic.vue");
    assert_eq!(info.parse_error_count, 0);
    assert!(
        info.imports
            .iter()
            .any(|import| import.source == "./helper")
    );
}

/// Issue #8227: ordinary HTML `is` / `:is` on native elements does not mark
/// Vue component contracts incomplete, whereas `is="vue:Notice"` does.
#[test]
fn vue_ordinary_is_attribute_on_native_element_stays_complete() {
    for attr in [r#"is="custom-button""#, r#":is="kind""#, ""] {
        let source = format!(
            "<script setup lang=\"ts\">import Notice from './Notice.vue'; const kind = 'custom-button';</script>\n\
             <template><Notice /><button {attr}>Save</button></template>\n"
        );
        let info = parse_sfc(&source, "App.vue");
        let contracts = info.component_contracts.as_deref().expect("contracts");
        assert!(
            contracts.incomplete_frameworks.is_empty(),
            "attr `{attr}` should not mark Vue contracts incomplete: {:?}",
            contracts.incomplete_frameworks
        );
    }

    let vue_prefixed = parse_sfc(
        "<script setup lang=\"ts\">import Notice from './Notice.vue';</script>\n\
         <template><button is=\"vue:Notice\" detail>Save</button></template>\n",
        "App.vue",
    );
    let contracts = vue_prefixed
        .component_contracts
        .as_deref()
        .expect("contracts");
    assert!(
        !contracts.incomplete_frameworks.is_empty(),
        "is=\"vue:Notice\" should mark Vue dynamic component usage"
    );
}

/// Issue #8233: `<slot name="...">` and legacy `slot="..."` decode HTML
/// character references so `#r&d` matches `<slot name="r&amp;d">`.
#[test]
fn vue_slot_outlet_decodes_html_character_references() {
    let child = parse_sfc(
        r#"<template><span>
            <slot name="r&amp;d">fallback</slot>
            <slot name="row&#45;label" />
            <slot name="hex&#x2d;id" />
            <slot name="&#100;efault" />
            <slot name="a&amp;amp;b" />
            <slot name="a&tilde;b&eacute;" />
            <slot name="a&AMP;b&lowbar;c" />
            <slot name="a&amp-b&ampc&#45d&copy" />
            <slot name="a&;b&#;c&#x;d&" />
            <slot name="a&#0;b&#xD800;c&#99999999999;d" />
            <slot name="a&hyphen;b" />
            <slot name="a&#128;b" />
        </span></template>"#,
        "Notice.vue",
    );
    let outlet_names: Vec<&str> = child
        .component_contracts
        .as_deref()
        .expect("child contracts")
        .slots
        .as_ref()
        .expect("slot facts")
        .outlets
        .iter()
        .map(|outlet| outlet.name.as_str())
        .collect();
    // Vue 3.5 compiles the same names. An outlet with a reference that has no
    // known value (`&hyphen;` is U+2010, `&#128;` is the euro sign) is absent.
    assert_eq!(
        outlet_names,
        vec![
            "r&d",
            "row-label",
            "hex-id",
            "a&amp;b",
            "a\u{2DC}b\u{E9}",
            "a&b_c",
            "a&-b&ampc-d\u{A9}",
            "a&;b&#;c&#x;d&",
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}d",
        ]
    );

    let caller = parse_sfc(
        r#"<script setup lang="ts">import Notice from './Notice.vue';</script>
        <template><Notice><span slot="r&amp;d">legacy</span></Notice>
        <Notice><span slot="a&hyphen;b">legacy</span></Notice></template>"#,
        "App.vue",
    );
    let contracts = caller
        .component_contracts
        .as_deref()
        .expect("caller contracts");
    assert_eq!(
        contracts.invocations[0].filled_slots.as_deref(),
        Some(&["r&d".to_string()][..])
    );
    assert_eq!(contracts.invocations[1].filled_slots, None);
}

/// Issue #5064: the semantic shadow check also runs for an SFC script block,
/// whose spans the extractor remaps after the check.
#[test]
fn sfc_catch_parameter_does_not_use_namespace_import_as_whole() {
    for (filename, source) in [
        (
            "Comp.vue",
            "<script setup lang=\"ts\">\nimport * as e from './errors';\ntry { e.a(); } catch (e) { String(e); }\n</script>\n",
        ),
        (
            "Comp.svelte",
            "<script lang=\"ts\">\nimport * as e from './errors';\ntry { e.a(); } catch (e) { String(e); }\n</script>\n",
        ),
    ] {
        let info = parse_sfc(source, filename);
        assert!(
            !info.whole_object_uses.contains(&"e".to_string()),
            "{filename}: a catch parameter must not use the import as a whole, found: {:?}",
            info.whole_object_uses
        );
        assert!(
            info.member_accesses
                .iter()
                .any(|access| access.object == "e" && access.member == "a"),
            "{filename}: the dotted read of the import must stay recorded"
        );
    }
}

/// Two secrets in one template expression need distinct source positions. With
/// one position, both get the same `finding_id`, and `fallow security
/// survivors` rejects the candidate file (issue #8244).
#[test]
fn template_expressions_keep_exact_secret_positions() {
    const FIRST: &str = "A9xK2mP7qL4zR8wN3vB6yT1cD5eF0gH";
    const SECOND: &str = "Z1qW8eR4tY6uI2oP9aS3dF7gH5jK0lM";
    let object = format!("{{ apiKey: '{FIRST}', secretKey: '{SECOND}' }}");
    let cases = [
        ("App.vue", "<div é=\"x\"  :a=\"OBJECT\"></div>"),
        (
            "App.vue",
            "<div\r\n  :a=\"\r\n  f('é', OBJECT)\"\r\n></div>",
        ),
        ("App.vue", "<p>é {{  f(OBJECT) }}</p>"),
        ("App.vue", "<p @click=\"save(OBJECT)\" />"),
        ("App.vue", "<p v-for=\"x in f(OBJECT)\" />"),
        ("App.vue", "<Foo v-slot=\"{ x = f(OBJECT) }\" />"),
        ("App.vue", "<Foo v-slot=\"{ x = f(OBJECT) }: Props\" />"),
        ("App.svelte", "<!-- é --><div a={  OBJECT} />"),
        ("App.svelte", "<div a=\"é {q} {f(OBJECT)}\" />"),
        ("App.svelte", "<div {...OBJECT} />"),
        ("App.svelte", "<p>{  f(OBJECT) }</p>"),
        ("App.svelte", "{#if f(OBJECT)}x{/if}"),
        ("App.svelte", "{#if q}x{:else if f(OBJECT)}y{/if}"),
        ("App.svelte", "{#each f(OBJECT) as { id = 1 } (id)}x{/each}"),
        ("App.svelte", "{#await f(OBJECT) then v}x{/await}"),
        ("App.svelte", "{@html f(OBJECT)}"),
        ("App.svelte", "{#if q}{@const z = OBJECT}x{/if}"),
        ("App.astro", "<p>é {  f(OBJECT) }</p>"),
        ("App.astro", "<p>{q && <b a={OBJECT}>é</b>}</p>"),
    ];

    for (filename, markup) in cases {
        let markup = markup.replace("OBJECT", &object);
        let source = match filename {
            "App.vue" => format!("<template>{markup}</template>\n"),
            "App.astro" => format!("---\n---\n{markup}\n"),
            _ => markup,
        };
        let info = parse_sfc(&source, filename);
        let mut texts: Vec<&str> = info
            .security_sinks()
            .iter()
            .filter(|sink| sink.sink_shape == fallow_types::extract::SinkShape::SecretLiteral)
            .map(|sink| &source[sink.span_start as usize..sink.span_end as usize])
            .collect();
        texts.sort_unstable();
        assert_eq!(
            texts,
            [
                format!("apiKey: '{FIRST}'"),
                format!("secretKey: '{SECOND}'")
            ],
            "{filename}: {source}"
        );
    }
}

/// Each attribute holds its own sink, also when two attributes of one tag have
/// the same text.
#[test]
fn equal_template_expressions_of_one_tag_are_separate_sinks() {
    let secret = "{ apiKey: 'A9xK2mP7qL4zR8wN3vB6yT1cD5eF0gH' }";
    for (filename, source) in [
        (
            "App.vue",
            format!("<template><p :a=\"{secret}\" :b=\"{secret}\" /></template>"),
        ),
        ("App.svelte", format!("<p a={{{secret}}} b={{{secret}}} />")),
    ] {
        let info = parse_sfc(&source, filename);
        let starts: Vec<usize> = info
            .security_sinks()
            .iter()
            .map(|sink| sink.span_start as usize)
            .collect();
        let expected: Vec<usize> = source.match_indices("apiKey").map(|(at, _)| at).collect();
        assert_eq!(starts, expected, "{filename}");
    }
}
