use fallow_config::{FallowConfig, OutputFormat};

const NOTICE: &str = "<script setup lang=\"ts\">\nconst emit = defineEmits<{ reset: [] }>();\n</script>\n<template><button @click=\"emit('reset')\">Clear</button></template>";
const PLAIN: &str = "<template><div><slot /></div></template>";

/// The unlistened event names of a project with the entry `src/App.vue`.
fn absent_listeners(deps: &serde_json::Value, files: &[(&str, &str)]) -> Vec<String> {
    let directory = tempfile::tempdir().expect("project");
    let root = directory.path().to_path_buf();
    std::fs::write(
        root.join("package.json"),
        serde_json::json!({"name": "events", "private": true, "dependencies": deps}).to_string(),
    )
    .expect("manifest");
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, source).expect("source");
    }
    let config: FallowConfig = serde_json::from_value(serde_json::json!({
        "entry": ["src/App.vue"],
        "rules": {"absent-component-listener": "warn", "unused-component-emit": "warn"},
    }))
    .expect("config");
    let mut config = config.resolve(root, OutputFormat::Human, 4, true, true, None);
    config.runtime = config.runtime.with_value(
        fallow_config::ResolvedConfigFlags::AUTO_IMPORTS,
        deps.get("nuxt").is_some(),
    );
    let results = crate::run(&config).expect("analysis");
    let listeners: Vec<String> = results
        .absent_component_listeners
        .into_iter()
        .map(|finding| finding.listener.emit_name)
        .collect();
    assert!(
        results
            .unused_component_emits
            .iter()
            .all(|finding| !listeners.contains(&finding.emit.emit_name)),
        "one event gives findings of both rules"
    );
    listeners
}

fn app(template: &str) -> String {
    format!(
        "<script setup lang=\"ts\">\nimport Notice from './Notice.vue';\nimport Other from './Other.vue';\nconst onReset = () => {{}};\nconst known = {{ title: 'a' }};\n</script>\n<template>{template}</template>"
    )
}

fn with_other(template: &str, notice: &str, other: &str) -> Vec<String> {
    absent_listeners(
        &serde_json::json!({"vue": "3"}),
        &[
            ("src/App.vue", &app(template)),
            ("src/Notice.vue", notice),
            ("src/Other.vue", other),
        ],
    )
}

fn with_app(template: &str, notice: &str) -> Vec<String> {
    with_other(template, notice, PLAIN)
}

/// A component that declares and emits `event`.
fn emits(event: &str) -> String {
    format!(
        "<script setup lang=\"ts\">\nconst emit = defineEmits(['{event}']);\nemit('{event}');\n</script>\n<template><p /></template>"
    )
}

#[test]
fn a_caller_without_a_listener_gives_a_finding() {
    for template in [
        "<Notice />",
        "<Notice @close=\"onReset\" />",
        "<Notice title=\"reset\" :reset=\"true\" />",
        "<Notice v-bind=\"{ title: 'a' }\" />",
        "<Notice v-bind=\"known\" />",
        "<div @reset=\"onReset\"><Notice /></div>",
        "<Other @reset=\"onReset\" /><Notice />",
        // `Other` renders its slot in place, so it cannot add a listener.
        "<Other><Notice /></Other>",
        "<Other><template #default><Notice /></template></Other>",
        "<Transition><Notice /></Transition>",
        "<Notice v-once />",
        "<Notice v-on-click-outside=\"close\" />",
    ] {
        assert_eq!(with_app(template, NOTICE), ["reset"], "{template}");
    }
}

#[test]
fn each_way_to_listen_gives_no_finding() {
    for template in [
        "<Notice @reset=\"onReset\" />",
        "<Notice @reset.once=\"onReset\" />",
        "<Notice @reset />",
        "<Notice v-on:reset=\"onReset\" />",
        "<Notice :onReset=\"onReset\" />",
        "<Notice :on-reset=\"onReset\" />",
        "<Notice :onResetOnce=\"onReset\" />",
        "<Notice v-bind=\"{ onReset: onReset }\" />",
        "<Notice /><Notice @reset=\"onReset\" />",
        "<Notice v-on=\"$attrs\" />",
        "<Notice v-on=\"{ close: onReset }\" />",
        "<Notice @=\"handlers\" />",
        "<Notice @[name]=\"onReset\" />",
        "<Notice v-on:[name]=\"onReset\" />",
        "<Notice v-bind=\"$attrs\" />",
        "<Notice :=\"$attrs\" />",
        "<Notice v-bind.prop=\"$attrs\" />",
        "<Notice :[name]=\"onReset\" />",
        "<Notice v-for=\"Notice in items\" />",
        "<Notice /><component :is=\"Notice\" @reset=\"onReset\" />",
        "<Notice /><component :is=\"name\" @reset=\"onReset\" />",
    ] {
        let reported = with_app(template, NOTICE);
        assert!(reported.is_empty(), "{template}: {reported:?}");
    }
}

#[test]
fn event_names_compare_without_case_and_hyphens() {
    for (event, listener) in [
        ("myEvent", "@my-event=\"onReset\""),
        ("my-event", "@myEvent=\"onReset\""),
        ("my-event", "@my-event=\"onReset\""),
        ("save.done", "v-bind=\"{ 'onSave.done': onReset }\""),
        ("update:modelValue", "v-model=\"value\""),
        ("update:modelValue", "v-model.trim=\"value\""),
        ("update:modelValue", "@update:model-value=\"onReset\""),
        ("update:modelValue", ":onUpdate:modelValue=\"onReset\""),
        ("update:pageSize", "v-model:page-size=\"value\""),
        ("update:page-size", "v-model:pageSize.number=\"value\""),
        ("update:page", "v-model:[name]=\"value\""),
        ("update:page", ":page.sync=\"value\""),
        ("update:page", "v-bind:page.sync=\"value\""),
        ("update:page", "v-bind.sync=\"values\""),
        ("update:page", "v-bind.sync=\"{ page: current }\""),
        ("update:page", ":.sync=\"{ page: current }\""),
    ] {
        let notice = emits(event);
        assert_eq!(with_app("<Notice />", &notice), [event], "{event}");
        let template = format!("<Notice {listener} />");
        let reported = with_app(&template, &notice);
        assert!(reported.is_empty(), "{event} {listener}: {reported:?}");
    }
    assert_eq!(
        with_app(
            "<Notice v-model:page=\"value\" />",
            &emits("update:modelValue")
        ),
        ["update:modelValue"]
    );
}

#[test]
fn click_button_modifiers_and_literal_dots_or_once_names() {
    // #8231: `@click.right` listens to `contextmenu` and `@click.middle` to `mouseup`.
    for (event, binding, expected) in [
        ("contextmenu", "@click.right=\"onReset\"", vec![]),
        ("contextmenu", "v-on:click.right=\"onReset\"", vec![]),
        ("contextmenu", "@contextmenu=\"onReset\"", vec![]),
        ("click", "@click.right=\"onReset\"", vec!["click"]),
        ("mouseup", "@click.middle=\"onReset\"", vec![]),
        ("mouseup", "v-on:click.middle=\"onReset\"", vec![]),
        ("mouseup", "@mouseup=\"onReset\"", vec![]),
        ("click", "@click.middle=\"onReset\"", vec!["click"]),
        ("click", "@click.left=\"onReset\"", vec![]),
        // #8232: preserve literal dots in event names and credit literal `Once` suffix.
        ("save.done", "@save=\"onReset\"", vec!["save.done"]),
        (
            "save.done",
            "v-bind=\"{ 'onSave.fail': onReset }\"",
            vec!["save.done"],
        ),
        ("save.done", "v-bind=\"{ 'onSave.done': onReset }\"", vec![]),
        ("refreshOnce", ":onRefreshOnce=\"onReset\"", vec![]),
        ("refreshOnce", "@refresh-once=\"onReset\"", vec![]),
        ("refresh", "@refresh.once=\"onReset\"", vec![]),
        ("refreshOnce", "", vec!["refreshOnce"]),
        ("click", ":onclick=\"onReset\"", vec!["click"]),
        ("click", ":onClick=\"onReset\"", vec![]),
    ] {
        let template = format!("<Notice {binding} />");
        assert_eq!(
            with_app(&template, &emits(event)),
            expected,
            "{event} {binding}"
        );
    }
}

/// In Vue 2, the component selects the event of a plain `v-model`.
#[test]
fn a_plain_v_model_is_known_only_for_the_vue_3_model_event() {
    let model = "<Notice v-model=\"value\" />";
    let both = "<script setup lang=\"ts\">\nconst emit = defineEmits(['update:modelValue', 'change']);\nemit('update:modelValue', 1);\nemit('change');\n</script>\n<template><p /></template>";
    assert_eq!(with_app(model, both), ["change"]);
    let define_model = "<script setup lang=\"ts\">\nconst model = defineModel<string>();\nconst emit = defineEmits(['change']);\nemit('change');\n</script>\n<template><p>{{ model }}</p></template>";
    assert_eq!(with_app(model, define_model), ["change"]);
    for notice in [
        emits("change"),
        emits("input"),
        "<script>\nconst model = { prop: 'value', event: 'change' };\nexport default { model, emits: ['update:modelValue', 'change'], methods: { save() { this.$emit('change'); } } };\n</script>\n<template><p /></template>".to_string(),
        "<script>\nexport default { model: { prop: 'value', event: 'change' }, emits: ['update:modelValue', 'change'], methods: { save() { this.$emit('change'); } } };\n</script>\n<template><p /></template>".to_string(),
    ] {
        let reported = with_app(model, &notice);
        assert!(reported.is_empty(), "{notice}: {reported:?}");
    }
}

#[test]
fn only_an_emitted_event_with_a_known_name_gives_a_finding() {
    for notice in [
        // `unused-component-emit` reports this event.
        "<script setup lang=\"ts\">\nconst emit = defineEmits<{ reset: [] }>();\n</script>\n<template><p /></template>",
        "<script setup lang=\"ts\">\nconst emit = defineEmits<{ reset: [] }>();\nconst send = (name) => emit(name);\nemit('reset');\n</script>\n<template><p @click=\"send\" /></template>",
        "<template><p @click=\"$emit('reset')\" /></template>",
    ] {
        let reported = with_app("<Notice />", notice);
        assert!(reported.is_empty(), "{notice}: {reported:?}");
    }
    let options = "<script>\nexport default { emits: ['reset'], methods: { save() { this.$emit('reset'); } } };\n</script>\n<template><p @click=\"save\" /></template>";
    assert_eq!(with_app("<Notice />", options), ["reset"]);
}

/// `cloneVNode` in the host can add a listener to a direct slot child.
#[test]
fn a_direct_slot_child_of_a_host_that_can_clone_gives_no_finding() {
    for host in [
        "<script setup>import { Trigger } from 'library';</script><template><Trigger as-child><slot /></Trigger></template>",
        "<script setup>import { Trigger } from 'library';</script><template><Trigger><template #default><slot /></template></Trigger></template>",
        "<script>import { cloneVNode } from 'vue';\nexport default { render() { return this.$slots.default().map((node) => cloneVNode(node, { onReset() {} })); } };</script>",
        "<script setup>import { useSlots } from 'vue'; const all = useSlots();</script><template><component :is=\"all.default\" /></template>",
        "<template><component v-for=\"node in $slots.default()\" :is=\"node\" @reset=\"save\" /></template>",
    ] {
        for template in [
            "<Other><Notice /></Other>",
            "<Other><template #default><Notice /></template></Other>",
            "<Other><Transition><Notice /></Transition></Other>",
        ] {
            let reported = with_other(template, NOTICE, host);
            assert!(reported.is_empty(), "{host} {template}: {reported:?}");
        }
        let nested = "<Other><div><Notice /></div></Other>";
        assert_eq!(with_other(nested, NOTICE, host), ["reset"], "{host}");
    }
    let check = "<template><div v-if=\"$slots.default\"><slot /></div></template>";
    assert_eq!(
        with_other("<Other><Notice /></Other>", NOTICE, check),
        ["reset"]
    );
    let library = "<LibraryTooltip><Notice /></LibraryTooltip>";
    assert!(with_app(library, NOTICE).is_empty());
}

/// Vue gives the listeners that a component does not declare to its root.
#[test]
fn a_caller_at_the_root_of_another_component_gives_no_finding() {
    let root = |template: &str| {
        format!(
            "<script setup>import Notice from './Notice.vue';</script><template>{template}</template>"
        )
    };
    for template in [
        "<Notice />",
        "<Transition><Notice /></Transition>",
        "<KeepAlive><Notice /></KeepAlive>",
        "<ClientOnly><Notice /></ClientOnly>",
        "<template v-if=\"open\"><Notice /></template>",
        "<template v-if=\"open\"><Notice v-if=\"a\" /><p v-else /></template>",
    ] {
        let reported = with_other("<Other @reset=\"onReset\" />", NOTICE, &root(template));
        assert!(reported.is_empty(), "{template}: {reported:?}");
    }
    for template in [
        "<div><Notice /></div>",
        "<Notice /><p />",
        "<Teleport to=\"body\"><Notice /></Teleport>",
        "<TransitionGroup><Notice /></TransitionGroup>",
        "<slot><Notice /></slot>",
        "<template v-if=\"open\"><Notice /><p /></template>",
    ] {
        let reported = with_other("<Other @reset=\"onReset\" />", NOTICE, &root(template));
        assert_eq!(reported, ["reset"], "{template}");
    }
}

#[test]
fn instance_listeners_use_the_event_constants_in_scope() {
    let events = |listener: &str| {
        let app = app("<div><Notice /><Other /></div>").replace(
            "</script>",
            &format!("const key = 'close';\n{listener}\n</script>"),
        );
        absent_listeners(
            &serde_json::json!({"vue": "3"}),
            &[
                ("src/App.vue", &app),
                ("src/Notice.vue", NOTICE),
                ("src/Other.vue", &emits("close")),
            ],
        )
    };
    assert_eq!(events("bus.$on(key, handler);"), ["reset"]);
    assert_eq!(events("bus.$once(['save', key], handler);"), ["reset"]);
    assert_eq!(
        events("{ const key = 're-set'; bus.$on(key, handler); }"),
        ["close"]
    );
    assert!(events("function listen(key) { bus.$once(key, handler); }").is_empty());
    assert!(events("bus.$on([key, unknown], handler);").is_empty());
}

#[test]
fn a_caller_outside_a_template_gives_no_finding() {
    let app = "<script setup lang=\"ts\">\nimport Notice from './Notice.vue';\nimport Second from './Second';\n</script>\n<template><div><Notice /><Second /></div></template>";
    for (path, second) in [
        (
            "src/Second.tsx",
            "import Notice from './Notice.vue';\nexport default () => <Notice onReset={() => {}} />;",
        ),
        (
            "src/Second.ts",
            "import { h } from 'vue';\nimport Notice from './Notice.vue';\nexport default () => h(Notice, { onReset() {} });",
        ),
        (
            "src/Second.ts",
            "export default (notice) => notice.$on('reset', () => {});",
        ),
        (
            "src/Second.ts",
            "export default (notice) => notice.$once(['close', 'reset'], () => {});",
        ),
        (
            "src/Second.ts",
            "export default (notice, name) => notice.$on(name, () => {});",
        ),
        (
            "src/Second.ts",
            "declare const key = 'close'; bus.$on(key, handler);",
        ),
        (
            "src/Second.cjs",
            "const key = 'close'; bus.$on(key, handler); with ({ key: 'reset' }) { bus.$once(key, handler); }",
        ),
        (
            "src/Second.cjs",
            r#"const key = 'close'; function listen() { eval("var key = 'reset'"); bus.$on(key, handler); } listen();"#,
        ),
    ] {
        let app = app.replace(
            "'./Second'",
            &format!("'./{}'", path.trim_start_matches("src/")),
        );
        let reported = absent_listeners(
            &serde_json::json!({"vue": "3"}),
            &[
                ("src/App.vue", &app),
                ("src/Notice.vue", NOTICE),
                (path, second),
            ],
        );
        assert!(reported.is_empty(), "{second}: {reported:?}");
    }
    let unreachable = absent_listeners(
        &serde_json::json!({"vue": "3"}),
        &[
            ("src/App.vue", &self::app("<Notice />")),
            ("src/Notice.vue", NOTICE),
            (
                "src/Notice.spec.ts",
                "export default (notice, name) => notice.$on(name, () => {});",
            ),
        ],
    );
    assert_eq!(unreachable, ["reset"]);
}

#[test]
fn a_nuxt_auto_import_gives_a_finding() {
    let nuxt = serde_json::json!({"nuxt": "4", "vue": "3"});
    let report = |template: &str| {
        let app = format!("<template><div>{template}</div></template>");
        absent_listeners(
            &nuxt,
            &[("src/App.vue", &app), ("components/Notice.vue", NOTICE)],
        )
    };
    assert_eq!(report("<Notice />"), ["reset"]);
    assert_eq!(report("<ClientOnly><Notice /></ClientOnly>"), ["reset"]);
    assert!(report("<Notice /><LazyNotice @reset=\"save\" />").is_empty());
}
