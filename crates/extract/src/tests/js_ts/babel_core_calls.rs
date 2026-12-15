//! Programmatic `@babel/core` calls (`transformSync`, `transformAsync`,
//! `transform`, `transformFile*`, `transformFromAst*`, `parse*`,
//! `loadOptions*`, `loadPartialConfig*`) load packages named in `plugins` and
//! `presets` options (issue #6623).

use crate::tests::parse_ts as parse_source;

fn package_refs(source: &str) -> Vec<String> {
    parse_source(source).package_path_references().to_vec()
}

#[test]
fn transform_sync_credits_string_and_tuple_plugins_and_presets() {
    let source = r#"
        import { transformSync } from "@babel/core";

        export function compile(code: string, isTSX: boolean) {
            return transformSync(code, {
                presets: ["@babel/env", ["@babel/react", { runtime: "automatic" }]],
                plugins: [
                    ["@babel/plugin-syntax-typescript", { isTSX }],
                    "transform-runtime",
                    "@scope/foo",
                    "module:custom-pkg/sub",
                    ["babel-plugin-react-compiler", { target: "19" }, "compiler-instance"],
                ],
            });
        }
    "#;
    assert_eq!(
        package_refs(source),
        vec![
            "@babel/preset-env",
            "@babel/preset-react",
            "@babel/plugin-syntax-typescript",
            "babel-plugin-transform-runtime",
            "@scope/babel-plugin-foo",
            "custom-pkg",
            "babel-plugin-react-compiler",
        ]
    );
}

#[test]
fn all_babel_core_api_functions_and_argument_positions_are_recognized() {
    let source = r#"
        import {
            transform,
            transformAsync,
            transformFile,
            transformFileSync,
            transformFileAsync,
            transformFromAst,
            transformFromAstSync,
            transformFromAstAsync,
            parse,
            parseSync,
            parseAsync,
            loadOptions,
            loadOptionsSync,
            loadOptionsAsync,
            loadPartialConfig,
            loadPartialConfigSync,
            loadPartialConfigAsync,
        } from "@babel/core";

        transform(code, { plugins: ["a1"] }, cb);
        transformAsync(code, { plugins: ["a2"] });
        transformFile(file, { plugins: ["a3"] }, cb);
        transformFileSync(file, { plugins: ["a4"] });
        transformFileAsync(file, { plugins: ["a5"] });
        transformFromAst(ast, undefined, { plugins: ["a6"] }, cb);
        transformFromAstSync(ast, code, { plugins: ["a7"] });
        transformFromAstAsync(ast, undefined, { plugins: ["a8"] });
        parse(code, { plugins: ["a9"] });
        parseSync(code, { plugins: ["a10"] });
        parseAsync(code, { plugins: ["a11"] });
        loadOptions({ plugins: ["a12"] });
        loadOptionsSync({ plugins: ["a13"] });
        loadOptionsAsync({ plugins: ["a14"] });
        loadPartialConfig({ plugins: ["a15"] });
        loadPartialConfigSync({ plugins: ["a16"] });
        loadPartialConfigAsync({ plugins: ["a17"] });
    "#;
    let refs = package_refs(source);
    let expected: Vec<String> = (1..=17).map(|i| format!("babel-plugin-a{i}")).collect();
    assert_eq!(refs, expected);
}

#[test]
fn transform_from_ast_ignores_second_argument_object() {
    let source = r#"
        import {
            transformFromAst,
            transformFromAstSync,
            transformFromAstAsync,
        } from "@babel/core";

        transformFromAst(ast, { plugins: ["wrong-slot-1"] }, cb);
        transformFromAstSync(ast, { plugins: ["wrong-slot-2"] });
        transformFromAstAsync(ast, { plugins: ["wrong-slot-3"] });
    "#;
    assert!(
        package_refs(source).is_empty(),
        "transformFromAst* only reads options from index 2, got: {:?}",
        package_refs(source)
    );
}

#[test]
fn esm_default_namespace_aliased_hoisted_and_cjs_forms_are_recognized() {
    let source = r#"
        export async function run(code: string) {
            hoistedTransform(code, { plugins: ["from-hoisted"] });
            babelNs.transformSync(code, { plugins: ["from-ns"] });
            babelDefault.transformAsync(code, { plugins: ["from-default"] });
            namedDefault.transformSync(code, { plugins: ["from-named-default"] });
            deferredCjs.loadOptions({ plugins: ["from-deferred-cjs"] });
            const cjsNs = require("@babel/core");
            cjsNs.transformSync(code, { plugins: ["from-cjs-ns"] });
            const { transformSync: cjsAliased } = require("@babel/core");
            cjsAliased(code, { plugins: ["from-cjs-destructured"] });
            const memberFn = require("@babel/core").parseSync;
            memberFn(code, { plugins: ["from-cjs-member"] });
            require("@babel/core").loadOptions({ plugins: ["from-cjs-inline"] });
            const dyn = await import("@babel/core");
            dyn.transformSync(code, { plugins: ["from-dynamic-ns"] });
            const { transformFileSync } = await import("@babel/core");
            transformFileSync("x.ts", { plugins: ["from-dynamic-destructured"] });
            (await import("@babel/core")).transformSync(code, { plugins: ["from-inline-await"] });
            const inlineAwaitFn = (await import("@babel/core")).parseSync;
            inlineAwaitFn(code, { plugins: ["from-inline-await-member"] });
            const { parseAsync } = babelNs;
            parseAsync(code, { plugins: ["from-ns-destructured"] });
            const fromNsMember = babelDefault.loadOptions;
            fromNsMember({ plugins: ["from-default-member"] });
        }

        const deferredCjs = require("@babel/core");
        import { transformSync as hoistedTransform, default as namedDefault } from "@babel/core";
        import * as babelNs from "@babel/core";
        import babelDefault from "@babel/core";
    "#;
    assert_eq!(
        package_refs(source),
        vec![
            "babel-plugin-from-hoisted",
            "babel-plugin-from-ns",
            "babel-plugin-from-default",
            "babel-plugin-from-named-default",
            "babel-plugin-from-deferred-cjs",
            "babel-plugin-from-cjs-ns",
            "babel-plugin-from-cjs-destructured",
            "babel-plugin-from-cjs-member",
            "babel-plugin-from-cjs-inline",
            "babel-plugin-from-dynamic-ns",
            "babel-plugin-from-dynamic-destructured",
            "babel-plugin-from-inline-await",
            "babel-plugin-from-inline-await-member",
            "babel-plugin-from-ns-destructured",
            "babel-plugin-from-default-member",
        ]
    );
}

#[test]
fn ts_import_equals_nested_overrides_env_conditionals_and_spreads_are_recognized() {
    let source = r#"
        import babel = require("@babel/core");

        babel.transformSync(code, {
            ...{ presets: ["@babel/env"], plugins: ["overwritten"] },
            plugins: [
                ...(isDev ? ["dev-only", ["dev-tuple", { x: 1 }]] : []),
                cond ? "branch-a" : "branch-b",
                cond && "guarded",
                `template-literal`,
            ],
            overrides: [
                {
                    test: /\.tsx$/,
                    plugins: ["@babel/plugin-syntax-typescript"],
                    env: {
                        test: {
                            plugins: ["override-env-plugin"],
                            env: { nested: { plugins: ["disallowed-nested-env"] } },
                        },
                    },
                },
            ],
            env: {
                test: {
                    presets: ["@babel/react"],
                    overrides: [{ plugins: ["disallowed-env-override"] }],
                },
            },
        } as const);

        babel.loadOptions({
            plugins: isDev ? ["conditional-list"] : [],
            presets: (useFlow && ["flow"] || ["@babel/typescript"]).filter(Boolean),
        });

        babel.loadOptions({
            ...{ plugins: ["cleared-by-later-empty"] },
            plugins: [],
        });
    "#;
    assert_eq!(
        package_refs(source),
        vec![
            "@babel/preset-env",
            "babel-plugin-dev-only",
            "babel-plugin-dev-tuple",
            "babel-plugin-branch-a",
            "babel-plugin-branch-b",
            "babel-plugin-guarded",
            "babel-plugin-template-literal",
            "@babel/plugin-syntax-typescript",
            "babel-plugin-override-env-plugin",
            "@babel/preset-react",
            "babel-preset-flow",
            "@babel/preset-typescript",
            "babel-plugin-conditional-list",
        ]
    );
}

#[test]
fn catch_scope_shadowing_and_reassignment_are_handled_precisely() {
    let source = r#"
        const outer = require("@babel/core");

        try {
            outer.loadOptions({ plugins: ["before-catch"] });
        } catch (outer) {
            outer.loadOptions({ plugins: ["shadowed-by-catch"] });
            outer = other;
            {
                const outer = require("@babel/core");
                outer.loadOptions({ plugins: ["inner-inside-catch"] });
            }
        }
        outer.loadOptions({ plugins: ["after-catch"] });

        let mutable = require("@babel/core");
        mutable.loadOptions({ plugins: ["before-reassign"] });
        mutable = other;
        mutable.loadOptions({ plugins: ["after-reassign"] });
    "#;
    assert_eq!(
        package_refs(source),
        vec![
            "babel-plugin-before-catch",
            "babel-plugin-inner-inside-catch",
            "babel-plugin-after-catch",
            "babel-plugin-before-reassign",
        ]
    );
}

#[test]
fn unrelated_calls_shadowed_bindings_shadowed_require_type_imports_and_paths_are_not_credited() {
    let source = r#"
        import type { transformSync as typeOnly } from "@babel/core";
        import { transformSync } from "@babel/core";
        import { transformSync as otherTransform } from "esbuild";

        // Type-only import cannot be called at runtime.
        typeOnly(code, { plugins: ["type-only-plugin"] });

        // Unrelated function with plugins option.
        otherTransform(code, { plugins: ["@babel/plugin-syntax-typescript"] });
        customBuild(code, { plugins: ["unrelated-a"], presets: ["unrelated-b"] });

        // Unawaited dynamic import is a Promise, not the module namespace.
        import("@babel/core").transformSync(code, { plugins: ["unawaited-import"] });

        // Shadowed parameter binding.
        export function shadowed(transformSync: (c: string, o: unknown) => void) {
            transformSync(code, { plugins: ["shadowed-plugin"] });
        }

        // Shadowed require parameter and catch binding.
        export function runWithStubRequire(require: (id: string) => any) {
            const b = require("@babel/core");
            b.loadOptions({ plugins: ["stub-require-binding"] });
            require("@babel/core").transformSync(code, { plugins: ["stub-require-inline"] });
        }
        try {} catch (require) {
            require("@babel/core").loadOptions({ plugins: ["catch-require-inline"] });
        }

        // Local/relative paths and tuple option values are ignored.
        transformSync(code, {
            plugins: [
                "./local-plugin.js",
                "../other-plugin.cjs",
                ["/abs/plugin.js", { plugins: ["not-a-plugin"] }],
                [importedPlugin, { plugins: ["nested-option-not-a-plugin"] }],
            ],
        });
    "#;
    assert!(
        package_refs(source).is_empty(),
        "expected no package refs, got: {:?}",
        package_refs(source)
    );
}
