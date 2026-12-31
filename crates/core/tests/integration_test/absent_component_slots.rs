use fallow_config::{FallowConfig, OutputFormat};

const NOTICE: &str = "<template><article><slot name=\"footer\">End</slot></article></template>";

/// The reported slot names of a project with the entry `src/App.vue`.
fn absent_slots(deps: &serde_json::Value, files: &[(&str, &str)]) -> Vec<String> {
    let directory = tempfile::tempdir().expect("project");
    let root = directory.path().to_path_buf();
    std::fs::write(
        root.join("package.json"),
        serde_json::json!({"name": "slots", "private": true, "dependencies": deps}).to_string(),
    )
    .expect("manifest");
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, source).expect("source");
    }
    let config: FallowConfig = serde_json::from_value(
        serde_json::json!({"entry": ["src/App.vue"], "rules": {"absent-component-slot": "warn"}}),
    )
    .expect("config");
    let mut config = config.resolve(root, OutputFormat::Human, 4, true, true, None);
    config.runtime = config.runtime.with_value(
        fallow_config::ResolvedConfigFlags::AUTO_IMPORTS,
        deps.get("nuxt").is_some(),
    );
    crate::run(&config)
        .expect("analysis")
        .absent_component_slots
        .into_iter()
        .map(|finding| finding.slot.slot_name)
        .collect()
}

fn app(template: &str) -> String {
    format!(
        "<script setup lang=\"ts\">\nimport Notice from './Notice.vue';\nimport Other from './Other.vue';\n</script>\n<template>{template}</template>"
    )
}

fn with_app(app: &str, notice: &str) -> Vec<String> {
    absent_slots(
        &serde_json::json!({"vue": "3"}),
        &[
            ("src/App.vue", app),
            ("src/Notice.vue", notice),
            ("src/Other.vue", "<template><div><slot /></div></template>"),
        ],
    )
}

#[test]
fn a_caller_that_fills_no_named_slot_gives_a_finding() {
    for template in [
        "<Notice />",
        "<Notice></Notice>",
        "<Notice>text</Notice>",
        "<Notice><template #default>text</template></Notice>",
        "<Notice v-slot=\"{ item }\">{{ item }}</Notice>",
        "<Notice><template #header>text</template></Notice>",
        // The slot belongs to the nearest component.
        "<Notice><Other><template #footer>text</template></Other></Notice>",
        "<Other><template #footer>text</template></Other><Notice />",
        "<div><br><img src=\"a.png\"><Notice /></div>",
        // `v-bind` supplies props, not slots.
        "<Notice v-bind=\"$attrs\" />",
    ] {
        assert_eq!(with_app(&app(template), NOTICE), ["footer"], "{template}");
    }
}

#[test]
fn each_way_to_fill_or_hide_a_slot_gives_no_finding() {
    for template in [
        "<Notice><template #footer>text</template></Notice>",
        "<Notice><template #footer=\"{ item }\">{{ item }}</template></Notice>",
        "<Notice><template v-slot:footer>text</template></Notice>",
        "<Notice><template v-slot:footer=\"slotProps\">text</template></Notice>",
        "<Notice><template v-if=\"open\" #footer>text</template></Notice>",
        "<Notice #footer>text</Notice>",
        "<Notice v-slot:footer=\"{ item }\">{{ item }}</Notice>",
        "<Notice><template slot=\"footer\" slot-scope=\"props\">text</template></Notice>",
        "<Notice><div><input><p slot=\"footer\">text</p></div></Notice>",
        "<Notice><Other slot=\"footer\" /></Notice>",
        "<Notice /><Notice><template #footer>text</template></Notice>",
        "<Notice><template #[name]>text</template></Notice>",
        "<Notice><template v-slot:[name]>text</template></Notice>",
        "<Notice><template v-for=\"(_, name) in $slots\" #[name]=\"props\"><slot :name=\"name\" v-bind=\"props\" /></template></Notice>",
        "<Notice><p :slot=\"name\">text</p></Notice>",
        "<Notice /><component is=\"Notice\"><template #footer>text</template></component>",
        "<Notice /><code v-pre>{{</code><Notice><template #footer>text</template></Notice><code v-pre>}}</code>",
        "<Notice /><component :is=\"Notice\"><template #footer>text</template></component>",
        "<Notice /><component :is=\"open ? Notice : Other\"><template #footer>text</template></component>",
        // The dynamic tag can read a component that this file imports.
        "<Notice /><component :is=\"name\"><template #footer>text</template></component>",
    ] {
        let reported = with_app(&app(template), NOTICE);
        assert!(reported.is_empty(), "{template}: {reported:?}");
    }
}

#[test]
fn a_component_that_forwards_or_binds_its_slots_gives_no_finding() {
    for notice in [
        "<template><slot :name=\"name\">End</slot></template>",
        "<template><slot v-bind:name=\"name\">End</slot></template>",
        "<template><slot>End</slot></template>",
        "<template><slot name=\"default\">End</slot></template>",
        "<template><div v-pre><slot name=\"footer\">End</slot></div></template>",
        "<template><slot name=\"footer\" /><p v-for=\"(_, name) in $slots\">{{ name }}</p></template>",
        "<script setup>import { useSlots } from 'vue'; const slots = useSlots(); const names = Object.keys(slots);</script><template><slot name=\"footer\" />{{ names }}</template>",
        "<template><textarea><slot name=\"footer\">End</slot></textarea></template>",
        "<script setup>defineOptions({ name: 'CustomTree' });</script><template><slot name=\"footer\" /><CustomTree><template #footer>text</template></CustomTree></template>",
        "<script>export default { name: 'custom-tree' };</script><template><slot name=\"footer\" /><CustomTree><template #footer>text</template></CustomTree></template>",
        "<template><p /></template>\n<docs><slot name=\"footer\" /></docs>",
    ] {
        let reported = with_app(&app("<Notice />"), notice);
        assert!(reported.is_empty(), "{notice}: {reported:?}");
    }
}

#[test]
fn a_read_of_one_slot_and_a_dynamic_outlet_keep_the_static_outlet() {
    for notice in [
        "<template><footer v-if=\"$slots.footer\"><slot name=\"footer\" /></footer></template>",
        "<script setup>import { useSlots } from 'vue'; const slots = useSlots(); const open = !!slots.footer;</script><template><slot name=\"footer\" />{{ open }}</template>",
        "<template><slot name=\"footer\" /><slot :name=\"column\" /></template>",
        "<template><slot v-if=\"wide\" name=\"footer\">A</slot><slot v-else name=\"footer\" /></template>",
    ] {
        assert_eq!(with_app(&app("<Notice />"), notice), ["footer"], "{notice}");
    }
}

#[test]
fn a_second_caller_outside_a_readable_template_gives_no_finding() {
    let app = "<script setup lang=\"ts\">\nimport Notice from './Notice.vue';\nimport Second from './Second';\n</script>\n<template><Notice /><Second /></template>";
    for (path, second) in [
        (
            "src/Second.vue",
            "<script setup>import Notice from './Notice.vue';</script>\n<template lang=\"pug\">\nNotice\n  template(#footer) text\n</template>",
        ),
        (
            "src/Second.vue",
            "<script setup>import Notice from './Notice.vue';</script>\n<template src=\"./second.html\"></template>",
        ),
        (
            "src/Second.tsx",
            "import Notice from './Notice.vue';\nexport default () => <Notice v-slots={{ footer: () => 'text' }} />;",
        ),
        (
            "src/Second.ts",
            "import { h } from 'vue';\nimport Notice from './Notice.vue';\nexport default () => h(Notice, null, { footer: () => 'text' });",
        ),
        (
            "src/Second.ts",
            "import { h, resolveComponent } from 'vue';\nexport default () => h(resolveComponent('Notice'), null, { footer: () => 'text' });",
        ),
    ] {
        let app = app.replace(
            "'./Second'",
            &format!("'./{}'", path.trim_start_matches("src/")),
        );
        let reported = absent_slots(
            &serde_json::json!({"vue": "3"}),
            &[
                ("src/App.vue", &app),
                ("src/Notice.vue", NOTICE),
                (path, second),
            ],
        );
        assert!(reported.is_empty(), "{second}: {reported:?}");
    }
}

#[test]
fn a_nuxt_auto_import_and_a_markdown_compiler() {
    let files = [
        ("src/App.vue", "<template><Notice /></template>"),
        ("components/Notice.vue", NOTICE),
    ];
    let nuxt = serde_json::json!({"nuxt": "4", "vue": "3"});
    assert_eq!(absent_slots(&nuxt, &files), ["footer"]);
    let content = serde_json::json!({"nuxt": "4", "vue": "3", "@nuxt/content": "3"});
    assert!(absent_slots(&content, &files).is_empty());
}

/// A dynamic tag in another file can render only a component that code uses as
/// a value or that Vue finds by name.
#[test]
fn a_dynamic_tag_in_another_file_hides_only_the_components_that_it_can_render() {
    let app = "<script setup lang=\"ts\">\nimport Notice from './Notice.vue';\nimport Second from './Second.vue';\n</script>\n<template><Notice /><Second :view=\"VIEW\" /></template>";
    let second = "<script setup lang=\"ts\">\nimport { views } from './views';\ndefineProps<{ view: string }>();\n</script>\n<template><component :is=\"views[view]\"><template #footer>text</template></component></template>";
    let report = |deps: serde_json::Value, extra: &[(&str, &str)]| {
        let mut files = vec![
            ("src/App.vue", app),
            ("src/Notice.vue", NOTICE),
            ("src/Second.vue", second),
        ];
        files.extend_from_slice(extra);
        absent_slots(&deps, &files)
    };
    let vue = || serde_json::json!({"vue": "3"});
    let plain = ("src/views.ts", "export const views = { a: 'section' };");
    assert_eq!(report(vue(), &[plain]), ["footer"]);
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
    let global =
        "export default defineNuxtConfig({ components: [{ path: '~/src', global: true }] });";
    assert_eq!(report(nuxt(), &[plain]), ["footer"]);
    assert!(report(nuxt(), &[plain, ("nuxt.config.ts", global)]).is_empty());
}

#[test]
fn a_nuxt_components_import_used_as_a_value_gives_no_finding() {
    let nuxt = serde_json::json!({"nuxt": "4", "vue": "3"});
    let app = "<script setup lang=\"ts\">\nimport { Notice } from '#components';\nconst view = Notice;\n</script>\n<template><Notice /><component :is=\"view\"><template #footer>text</template></component></template>";
    let reported = absent_slots(
        &nuxt,
        &[("src/App.vue", app), ("components/Notice.vue", NOTICE)],
    );
    assert!(reported.is_empty(), "{reported:?}");
}

/// Vue renders these tags as they are, so the component has no caller.
#[test]
fn a_native_element_and_a_tag_in_v_pre_are_not_callers() {
    let dialog = "<script setup>import Dialog from './Dialog.vue';</script><template><dialog open>text</dialog></template>";
    let vue = serde_json::json!({"vue": "3"});
    let files = |app: &'static str| [("src/App.vue", app), ("src/Dialog.vue", NOTICE)];
    assert!(absent_slots(&vue, &files(dialog)).is_empty());
    let component = "<script setup>import Dialog from './Dialog.vue';</script><template><Dialog open>text</Dialog></template>";
    assert_eq!(absent_slots(&vue, &files(component)), ["footer"]);
    for template in ["<div v-pre><Notice /></div>", "<Notice v-pre />"] {
        let reported = with_app(&app(template), NOTICE);
        assert!(reported.is_empty(), "{template}: {reported:?}");
    }
}

#[test]
fn a_nuxt_component_in_an_is_attribute_with_the_vue_prefix_is_a_caller() {
    let nuxt = serde_json::json!({"nuxt": "4", "vue": "3"});
    let report = |row: &str| {
        let app = format!("<template><Notice /><table>{row}</table></template>");
        absent_slots(
            &nuxt,
            &[("src/App.vue", &app), ("components/Notice.vue", NOTICE)],
        )
    };
    assert_eq!(report("<tr />"), ["footer"]);
    let row = "<tr is=\"vue:Notice\"><template #footer>text</template></tr>";
    assert!(report(row).is_empty());
}
