//! Tests for the Babel options of Vite plugins, such as the `babel` option of
//! `@vitejs/plugin-react`.

use std::path::Path;

fn ts_path() -> &'static Path {
    Path::new("config.ts")
}

#[test]
fn vite_react_babel_dependencies_extract_plain_tuple_and_prefixed_entries() {
    let source = r#"
        import react from "@vitejs/plugin-react";

        export default defineConfig({
            plugins: [
                react({
                    babel: {
                        plugins: [
                            "babel-plugin-plain",
                            ["module:@preact/signals-react-transform", { mode: "auto" }],
                        ],
                        presets: [["@babel/preset-react", { runtime: "automatic" }]],
                    },
                }),
            ],
        });
    "#;

    let deps = crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| {
        ast.vite_plugin_option_dependencies()
    });

    assert_eq!(
        deps,
        vec![
            "babel-plugin-plain".to_string(),
            "@preact/signals-react-transform".to_string(),
            "@babel/preset-react".to_string(),
        ]
    );
}

#[test]
fn vite_react_babel_dependencies_use_babel_short_names() {
    let source = r#"
        import react from "@vitejs/plugin-react";

        export default defineConfig({
            plugins: [
                react({
                    babel: {
                        plugins: ["transform-runtime", "@emotion"],
                        presets: ["@babel/env"],
                    },
                }),
            ],
        });
    "#;

    let deps = crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| {
        ast.vite_plugin_option_dependencies()
    });

    assert_eq!(
        deps,
        vec![
            "babel-plugin-transform-runtime".to_string(),
            "@emotion/babel-plugin".to_string(),
            "@babel/preset-env".to_string(),
        ]
    );
}

#[test]
fn vite_react_babel_dependencies_support_default_alias_import() {
    let source = r#"
        import { default as viteReact } from "@vitejs/plugin-react";

        export default {
            plugins: [
                viteReact({
                    babel: {
                        plugins: [["module:@scope/pkg/plugin", {}]],
                    },
                }),
            ],
        };
    "#;

    let deps = crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| {
        ast.vite_plugin_option_dependencies()
    });

    assert_eq!(deps, vec!["@scope/pkg".to_string()]);
}

#[test]
fn vite_react_babel_dependencies_ignore_unrelated_plugin_calls() {
    let source = r#"
        import vue from "@vitejs/plugin-vue";

        export default {
            plugins: [
                vue({
                    babel: {
                        plugins: ["@preact/signals-react-transform"],
                    },
                }),
            ],
        };
    "#;

    let deps = crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| {
        ast.vite_plugin_option_dependencies()
    });

    assert!(deps.is_empty());
}

#[test]
fn vite_react_babel_dependencies_skip_relative_and_protocol_entries() {
    let source = r#"
        import react from "@vitejs/plugin-react";

        export default {
            plugins: [
                react({
                    babel: {
                        plugins: ["./local-plugin", "module:./local-prefixed", "http://example.com/plugin"],
                    },
                }),
            ],
        };
    "#;

    let deps = crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| {
        ast.vite_plugin_option_dependencies()
    });

    assert!(deps.is_empty());
}
