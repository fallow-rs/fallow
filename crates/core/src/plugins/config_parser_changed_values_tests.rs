use std::path::{Path, PathBuf};

use super::super::super::ParsedConfigAst;

fn js() -> &'static Path {
    Path::new("webpack.config.js")
}

fn aliases(source: &str) -> Vec<(String, PathBuf)> {
    ParsedConfigAst::with(source, js(), |ast| ast.path_aliases(&["resolve", "alias"]))
}

type ChangedConfigCase = (
    &'static str,
    Option<&'static str>,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

const CHANGED_CONFIG_CASES: &[ChangedConfigCase] = &[
    // Conditional write to another key keeps entry, plugins, include, setupFiles.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            if (env.dev) c.devtool = "eval";
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &["src/**/*.test.ts"],
        &["./setup.ts"],
    ),
    // Unconditional write to another key keeps entry, plugins, include, setupFiles.
    (
        r#"module.exports = () => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            c.mode = "production";
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &["src/**/*.test.ts"],
        &["./setup.ts"],
    ),
    // `push` on plugins adds the pushed element and keeps other keys.
    (
        r#"module.exports = () => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            c.plugins.push("b-plugin");
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin", "b-plugin"],
        &["src/**/*.test.ts"],
        &["./setup.ts"],
    ),
    // `unshift` on plugins prepends the element.
    (
        r#"module.exports = () => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["b-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            c.plugins.unshift("a-plugin");
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin", "b-plugin"],
        &["src/**/*.test.ts"],
        &["./setup.ts"],
    ),
    // `push` on `include` strips `include` (complete-list key) while keeping other keys.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            if (env.e2e) c.test.include.push("e2e/**/*.test.ts");
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // Conditional write to `include` strips `include` while keeping other keys.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            if (env.e2e) c.test.include = ["e2e/**/*.test.ts"];
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // Computed key strips complete-list keys (`include`) while keeping non-list keys.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            c[env.key] = true;
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // `Object.assign(c, extra)` strips complete-list keys and keeps non-list keys.
    (
        r#"module.exports = (extra) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            Object.assign(c, extra);
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // `c = mergeConfig(c, extra)` keeps non-list keys and strips complete-list keys.
    (
        r#"module.exports = (extra) => {
            let c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            c = mergeConfig(c, extra);
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // Conditional write to absent key adds it; conditional write to existing key keeps old.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
            };
            if (env.dev) {
                c.entry = "./src/dev.ts";
                c.test = { setupFiles: ["./setup.ts"] };
            }
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &["./setup.ts"],
    ),
    // Unconditional write replaces existing key.
    (
        r#"module.exports = () => {
            const c = {
                entry: "./src/old.ts",
                plugins: ["a-plugin"],
            };
            c.entry = "./src/new.ts";
            return c;
        };"#,
        Some("./src/new.ts"),
        &["a-plugin"],
        &[],
        &[],
    ),
    // `delete c.entry` keeps the entry credited so a deleted entry is not missed.
    (
        r#"module.exports = (env) => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
            };
            if (env.prod) delete c.entry;
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &[],
        &[],
    ),
    // Local helper mutating one key removes only that key and keeps others.
    (
        r#"function addDev(cfg) { cfg.devtool = "eval"; }
        module.exports = () => {
            const c = {
                entry: "./src/main.ts",
                plugins: ["a-plugin"],
                test: { include: ["src/**/*.test.ts"], setupFiles: ["./setup.ts"] },
            };
            addDev(c);
            return c;
        };"#,
        Some("./src/main.ts"),
        &["a-plugin"],
        &["src/**/*.test.ts"],
        &["./setup.ts"],
    ),
];

#[test]
fn a_returned_config_keeps_each_key_that_no_change_reaches() {
    for &(source, expected_entry, expected_plugins, expected_include, expected_setup) in
        CHANGED_CONFIG_CASES
    {
        let entry = ParsedConfigAst::with(source, js(), |ast| ast.string(&["entry"]));
        let plugins = ParsedConfigAst::with(source, js(), |ast| ast.string_array(&["plugins"]));
        let include =
            ParsedConfigAst::with(source, js(), |ast| ast.string_array(&["test", "include"]));
        let setup = ParsedConfigAst::with(source, js(), |ast| {
            ast.string_array(&["test", "setupFiles"])
        });
        assert_eq!(entry.as_deref(), expected_entry, "entry for:\n{source}");
        assert_eq!(plugins, expected_plugins, "plugins for:\n{source}");
        assert_eq!(include, expected_include, "include for:\n{source}");
        assert_eq!(setup, expected_setup, "setupFiles for:\n{source}");
    }
}

#[test]
fn a_changed_config_resolves_in_each_returned_form() {
    // Returned in a list (multi-config array).
    let list_source = r#"module.exports = () => {
        const c = { entry: "./src/app.ts", plugins: [] };
        c.plugins.push(1);
        return [c];
    };"#;
    let list_entries: Vec<_> = ParsedConfigAst::with(list_source, js(), |ast| {
        ast.each_config_entries(&["entry"], "context")
    })
    .into_iter()
    .flat_map(|(entries, _)| entries)
    .collect();
    assert_eq!(list_entries, vec!["./src/app.ts"]);

    let cases = [
        // Returned via spread.
        r#"module.exports = () => {
            const c = { resolve: { alias: { a: "./a.ts" } }, plugins: [] };
            c.plugins.push(1);
            return { ...c, mode: "production" };
        };"#,
        // Declared with `var`.
        r#"module.exports = () => {
            var c = { resolve: { alias: { a: "./a.ts" } } };
            return c;
        };"#,
        // Mutated inside a loop.
        r#"module.exports = (items) => {
            const c = { resolve: { alias: { a: "./a.ts" } }, plugins: [] };
            for (const item of items) { c.plugins.push(item); }
            return c;
        };"#,
        // Mutated by a local helper on another key.
        r#"function tune(cfg) { cfg.devtool = "eval"; }
        module.exports = () => {
            const c = { resolve: { alias: { a: "./a.ts" } } };
            tune(c);
            return c;
        };"#,
    ];

    for source in cases {
        assert_eq!(
            aliases(source),
            vec![("a".to_string(), PathBuf::from("./a.ts"))],
            "expected alias to resolve for:\n{source}"
        );
    }
}

#[test]
fn a_changed_config_resolves_at_the_top_level() {
    let source = r#"
        const c = {};
        c.entry = "./a.js";
        module.exports = c;
    "#;
    assert_eq!(
        ParsedConfigAst::with(source, js(), |ast| ast.string(&["entry"])),
        Some("./a.js".to_string())
    );

    let esm = r#"
        const c = { entry: "./a.js", plugins: [] };
        if (process.env.DEV) c.plugins.push("dev-plugin");
        export default c;
    "#;
    assert_eq!(
        ParsedConfigAst::with(esm, js(), |ast| ast.string(&["entry"])),
        Some("./a.js".to_string())
    );
    assert_eq!(
        ParsedConfigAst::with(esm, js(), |ast| ast.string_array(&["plugins"])),
        vec!["dev-plugin"]
    );

    // Control: unconditional reassignment to another object makes the config unknown.
    let reassigned = r#"
        let c = { entry: "./a.js" };
        c = { entry: "./b.js" };
        module.exports = [c];
    "#;
    assert!(
        ParsedConfigAst::with(reassigned, js(), |ast| ast
            .each_config_entries(&["entry"], "context"))
        .is_empty()
    );
}

#[test]
fn an_exported_name_keeps_its_lists() {
    let source = r#"
        const c = {
            test: { include: ["src/**/*.test.ts"] },
        };
        c.devtool = "eval";
        export default c;
    "#;
    assert_eq!(
        ParsedConfigAst::with(source, js(), |ast| ast.string_array(&["test", "include"])),
        vec!["src/**/*.test.ts"]
    );
}

#[test]
fn conditional_container_writes_and_scoped_rhs_never_leak_complete_lists() {
    // Conditional write to an absent container strips its complete-list keys.
    let absent_container = r#"module.exports = (dev) => {
        const c = { entry: "./src/main.ts" };
        if (dev) c.test = { include: ["dev/**/*.test.ts"], setupFiles: ["./setup.ts"] };
        return c;
    };"#;
    assert_eq!(
        ParsedConfigAst::with(absent_container, js(), |ast| ast
            .string_array(&["test", "include"])),
        Vec::<String>::new()
    );
    assert_eq!(
        ParsedConfigAst::with(absent_container, js(), |ast| ast
            .string_array(&["test", "setupFiles"])),
        vec!["./setup.ts"]
    );

    // Conditional write to an existing container strips stale complete-list keys.
    let existing_container = r#"module.exports = (dev) => {
        const c = { test: { include: ["base/**/*.test.ts"], setupFiles: ["./setup.ts"] } };
        if (dev) c.test = { include: ["dev/**/*.test.ts"] };
        return c;
    };"#;
    assert_eq!(
        ParsedConfigAst::with(existing_container, js(), |ast| ast
            .string_array(&["test", "include"])),
        Vec::<String>::new()
    );
    assert_eq!(
        ParsedConfigAst::with(existing_container, js(), |ast| ast
            .string_array(&["test", "setupFiles"])),
        vec!["./setup.ts"]
    );

    // `delete c.test` strips complete-list keys inside `c.test`.
    let deleted_container = r#"module.exports = (dev) => {
        const c = { test: { include: ["base/**/*.test.ts"], setupFiles: ["./setup.ts"] } };
        if (dev) delete c.test;
        return c;
    };"#;
    assert_eq!(
        ParsedConfigAst::with(deleted_container, js(), |ast| ast
            .string_array(&["test", "include"])),
        Vec::<String>::new()
    );

    // Assignment RHS preserves destination scope so conditional spreads stay un-inlined.
    let scoped_rhs = r#"module.exports = (dev) => {
        const c = { entry: "./src/main.ts", test: {} };
        c.test.exclude = [...(dev ? ["src/**"] : [])];
        return c;
    };"#;
    assert_eq!(
        ParsedConfigAst::with(scoped_rhs, js(), |ast| ast
            .string_array(&["test", "exclude"])),
        Vec::<String>::new()
    );
    assert_eq!(
        ParsedConfigAst::with(scoped_rhs, js(), |ast| ast.string(&["entry"])),
        Some("./src/main.ts".to_string())
    );
}

#[test]
fn wrapped_export_and_indirect_additive_mutation_and_nested_rebind() {
    // `export default defineConfig(c)` resolves top-level mutations on `c`.
    let wrapped = r#"
        const c = {};
        c.entry = "./src/wrapped.ts";
        export default defineConfig(c);
    "#;
    assert_eq!(
        ParsedConfigAst::with(wrapped, js(), |ast| ast.string(&["entry"])),
        Some("./src/wrapped.ts".to_string())
    );

    // Indirect `push` on a directly-exported config preserves existing loaders.
    let indirect_push = r#"
        const c = { plugins: ["keep-plugin"] };
        const plugins = c.plugins;
        plugins.push("extra-plugin");
        module.exports = c;
    "#;
    assert_eq!(
        ParsedConfigAst::with(indirect_push, js(), |ast| ast.string_array(&["plugins"])),
        vec!["keep-plugin"]
    );

    // Nested-function reassignment of a tracked local leaves it unknown.
    let nested_rebind = r#"module.exports = (other) => {
        let c = { entry: "./src/main.ts" };
        function reset() { c = other; }
        reset();
        return c;
    };"#;
    assert_eq!(
        ParsedConfigAst::with(nested_rebind, js(), |ast| ast.string(&["entry"])),
        None
    );
}
