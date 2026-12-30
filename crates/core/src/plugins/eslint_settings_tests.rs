use std::fmt::Write as _;
use std::path::Path;

use super::super::Plugin;
use super::EslintPlugin;

fn deps_for(file: &str, source: &str) -> Vec<String> {
    EslintPlugin
        .resolve_fixture(Path::new(file), source, Path::new("/project"))
        .referenced_dependencies
}

fn assert_cases(cases: &[(&str, &str, &[&str])]) {
    for &(file, source, expected) in cases {
        let actual = deps_for(file, source);
        let expected: Vec<String> = expected.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(actual, expected, "{file}:\n{source}");
    }
}

#[test]
fn flat_config_arrays_and_wrapped_helpers_credit_import_resolvers() {
    assert_cases(&[
        (
            "eslint.config.ts",
            r#"
                export default [
                    { rules: {} },
                    {
                        settings: {
                            "import/resolver": {
                                typescript: { alwaysTryTypes: true },
                                node: { extensions: [".ts", ".tsx"] },
                            },
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.mjs",
            r#"
                import { defineConfig } from 'eslint/config';
                export default defineConfig([
                    { rules: {} },
                    {
                        settings: {
                            "import/resolver": {
                                typescript: { alwaysTryTypes: true },
                            },
                        },
                    },
                ]);
            "#,
            &["eslint", "eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.ts",
            r#"
                import tseslint from 'typescript-eslint';
                export default tseslint.config(
                    { rules: {} },
                    {
                        settings: {
                            "import/resolver": [
                                { typescript: { project: "./tsconfig.json" } },
                                "alias",
                                "node",
                            ],
                        },
                    },
                );
            "#,
            &[
                "typescript-eslint",
                "eslint-import-resolver-typescript",
                "eslint-import-resolver-alias",
            ],
        ),
        (
            "eslint.config.mjs",
            r#"
                import antfu from '@antfu/eslint-config';
                export default antfu({ typescript: true }).append({
                    settings: {
                        "import/resolver": "typescript",
                    },
                });
            "#,
            &["@antfu/eslint-config", "eslint-import-resolver-typescript"],
        ),
    ]);
}

#[test]
fn flat_config_bindings_spreads_exports_and_parsers_credit_dependencies() {
    assert_cases(&[
        (
            "eslint.config.mjs",
            r#"
                const shared = {
                    settings: {
                        "import-x/resolver": {
                            typescript: { alwaysTryTypes: true },
                        },
                    },
                };
                const config = [shared];
                export { config as default };
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.mjs",
            r#"
                export default [
                    {
                        settings: {
                            "import-x/resolver-legacy": {
                                "eslint-import-resolver-custom": {},
                                "@scope/custom-resolver/dist": {},
                            },
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-custom", "@scope/custom-resolver"],
        ),
        (
            "eslint.config.cjs",
            r#"
                module.exports = [
                    {
                        settings: {
                            "import/parsers": {
                                "@typescript-eslint/parser": [".ts", ".tsx"],
                            },
                            "import-x/parsers": {
                                "vue-eslint-parser": [".vue"],
                            },
                        },
                    },
                ];
            "#,
            &["@typescript-eslint/parser", "vue-eslint-parser"],
        ),
        (
            "eslint.config.ts",
            r#"
                const wrap = (cfg) => [cfg];
                const config = [];
                config.push(wrap({
                    ...(useTs ? { settings: { "import/resolver": { typescript: true } } } : {}),
                }));
                export default config;
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.ts",
            r#"
                export default [
                    {
                        settings: {
                            ...(useTs ? { "import/resolver": { typescript: true } } : {}),
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.mjs",
            r#"
                import { defineConfig } from 'eslint/config';
                const resolverConfig = {
                    settings: {
                        "import/resolver": { typescript: true },
                    },
                };
                export default defineConfig([{ extends: [resolverConfig] }]);
            "#,
            &["eslint", "eslint-import-resolver-typescript"],
        ),
    ]);
}

#[test]
fn import_x_resolver_precedence_and_object_overrides_skip_shadowed_keys() {
    assert_cases(&[
        (
            "eslint.config.ts",
            r#"
                export default [
                    {
                        settings: {
                            "import-x/resolver-next": [createTypeScriptImportResolver()],
                            "import-x/resolver-legacy": { legacyOnly: true },
                            "import-x/resolver": { fallbackOnly: true },
                        },
                    },
                ];
            "#,
            &[],
        ),
        (
            "eslint.config.ts",
            r#"
                export default [
                    {
                        settings: {
                            "import-x/resolver-legacy": { typescript: true },
                            "import-x/resolver": { fallbackOnly: true },
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.ts",
            r#"
                export default [
                    {
                        ...(useTs ? { settings: { "import/resolver": { overridden: true } } } : {}),
                        settings: {
                            "import/resolver": { typescript: true },
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-typescript"],
        ),
        (
            "eslint.config.ts",
            r#"
                export default [
                    {
                        settings: {
                            ...(useTs ? { "import/resolver": { overridden: true } } : {}),
                            "import/resolver": { typescript: true },
                        },
                    },
                ];
            "#,
            &["eslint-import-resolver-typescript"],
        ),
    ]);
}

#[test]
fn flat_config_settings_skip_builtins_paths_inline_objects_and_dead_code() {
    let source = r#"
        const unusedConfig = {
            settings: {
                "import/resolver": {
                    unused: true,
                },
            },
        };
        function ignoreArg(unused) {
            return [];
            return [{ settings: { "import/resolver": { afterReturn: true } } }];
        }
        export default [
            ...ignoreArg({ settings: { "import/resolver": { ignoredArg: true } } }),
            {
                settings: {
                    "import/resolver": {
                        node: true,
                        webpack: true,
                        "./local-resolver.js": {},
                        "/abs/resolver.js": {},
                    },
                    "import-x/resolver": {
                        name: "custom",
                        resolver: customFn,
                    },
                    "import-x/resolver-next": {
                        interfaceVersion: 3,
                        resolve: customResolve,
                    },
                    "import/parsers": {
                        "./local-parser.js": [".ts"],
                    },
                },
            },
        ];
    "#;
    let deps = deps_for("eslint.config.ts", source);
    assert!(
        deps.is_empty(),
        "non-package, inline, ignored-arg, post-return, and unreachable resolvers must not be credited: {deps:?}"
    );
}

#[test]
fn resolver_keys_with_false_or_null_options_stay_credited() {
    // eslint-plugin-import requires every key in settings["import/resolver"]
    // even when its option value is false or null.
    let source = r#"
        export default [
            {
                settings: {
                    "import/resolver": {
                        typescript: false,
                        alias: null,
                    },
                },
            },
        ];
    "#;
    assert_eq!(
        deps_for("eslint.config.ts", source),
        vec![
            "eslint-import-resolver-typescript".to_string(),
            "eslint-import-resolver-alias".to_string(),
        ]
    );
}

#[test]
fn legacy_overrides_credit_settings_resolvers_and_parsers() {
    let source = r#"
        module.exports = {
            overrides: [
                {
                    files: ["*.ts"],
                    settings: {
                        "import/resolver": [{ typescript: true }, "node"],
                        "import/parsers": { "@typescript-eslint/parser": [".ts"] },
                    },
                },
            ],
        };
    "#;
    let deps = deps_for(".eslintrc.js", source);
    assert_eq!(
        deps,
        vec![
            "eslint-import-resolver-typescript".to_string(),
            "@typescript-eslint/parser".to_string(),
        ]
    );
}

#[test]
fn flat_config_variable_cycle_fanout_and_large_array_stay_bounded() {
    let cycle = r#"
        const a = [b, { settings: { "import/resolver": { typescript: true } } }];
        const b = [a];
        export default a;
    "#;
    assert_eq!(
        deps_for("eslint.config.ts", cycle),
        vec!["eslint-import-resolver-typescript".to_string()]
    );

    let mut fanout =
        String::from(r#"const v0 = [{ settings: { "import/resolver": { typescript: true } } }];"#);
    for i in 1..=12 {
        let _ = write!(fanout, "\nconst v{i} = [v{}, v{}];", i - 1, i - 1);
    }
    fanout.push_str("\nexport default v12;");
    assert_eq!(
        deps_for("eslint.config.ts", &fanout),
        vec!["eslint-import-resolver-typescript".to_string()]
    );

    let mut large_items = vec!["{ rules: {} }".to_string(); 80];
    large_items[0] = r#"{ settings: { "import/resolver": { first: true } } }"#.to_string();
    large_items[79] = r#"{ settings: { "import/resolver": { last: true } } }"#.to_string();
    let large = format!("export default [{}];", large_items.join(", "));
    assert_eq!(
        deps_for("eslint.config.ts", &large),
        vec!["eslint-import-resolver-first".to_string()]
    );
}

#[test]
fn import_typescript_presets_credit_typescript_resolver() {
    for (file, source) in [
        (
            "eslint.config.mjs",
            r"
                import { importX } from 'eslint-plugin-import-x';
                export default [importX.flatConfigs.typescript];
            ",
        ),
        (
            "eslint.config.mjs",
            r"
                import importPlugin from 'eslint-plugin-import-x';
                export default [importPlugin.flatConfigs.typescript];
            ",
        ),
        (
            "eslint.config.mjs",
            r"
                import { flatConfigs } from 'eslint-plugin-import-x';
                export default [flatConfigs.typescript];
            ",
        ),
        (
            "eslint.config.cjs",
            r"
                const { importX } = require('eslint-plugin-import-x');
                module.exports = [importX.flatConfigs.typescript];
            ",
        ),
        (
            ".eslintrc.json",
            r#"{"extends": ["plugin:import-x/typescript"]}"#,
        ),
    ] {
        let deps = deps_for(file, source);
        assert!(
            deps.contains(&"eslint-import-resolver-typescript".to_string()),
            "{file}: expected eslint-import-resolver-typescript, got {deps:?}"
        );
    }

    // Other presets of the plugin do not load the TypeScript resolver, and the
    // `typescript` preset of `eslint-plugin-import` sets the Node resolver.
    for (file, source) in [
        (
            "eslint.config.mjs",
            r"
                import importPlugin from 'eslint-plugin-import';
                export default [importPlugin.flatConfigs.typescript];
            ",
        ),
        (
            ".eslintrc.json",
            r#"{"extends": ["plugin:import/typescript"]}"#,
        ),
        (
            "eslint.config.mjs",
            r"
                import { importX } from 'eslint-plugin-import-x';
                export default [importX.flatConfigs.recommended];
            ",
        ),
        (
            ".eslintrc.json",
            r#"{"extends": ["plugin:import-x/recommended"]}"#,
        ),
    ] {
        let deps = deps_for(file, source);
        assert!(
            !deps.contains(&"eslint-import-resolver-typescript".to_string()),
            "{file}: this preset must not credit the TypeScript resolver, got {deps:?}"
        );
    }
}
