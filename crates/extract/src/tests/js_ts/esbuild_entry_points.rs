//! Programmatic `esbuild` API calls (`build`, `buildSync`, `context`) load
//! files named in `entryPoints` (issue #6642).

use fallow_types::extract::{ImportLoadKind, SemanticFact};

use crate::tests::parse_ts as parse_source;

fn esbuild_edges(source: &str) -> Vec<(String, bool, bool, bool)> {
    let info = parse_source(source);
    info.dynamic_imports
        .iter()
        .filter(|imp| imp.source != "esbuild")
        .map(|imp| {
            let is_path_ref = info.semantic_facts.iter().any(|fact| {
                matches!(
                    fact,
                    SemanticFact::ImportLoadKindOverride(override_fact)
                        if override_fact.span_start == imp.span.start
                            && override_fact.kind == ImportLoadKind::PathReference
                )
            });
            (
                imp.source.clone(),
                imp.is_speculative,
                imp.value_escapes,
                is_path_ref,
            )
        })
        .collect()
}

fn entry_edge(specifier: &str) -> (String, bool, bool, bool) {
    (specifier.to_string(), true, true, true)
}

#[test]
fn esm_build_string_entry_point_emits_speculative_path_reference() {
    let source = r#"
        import { build } from "esbuild";

        await build({ entryPoints: ["./src/runner/harness.ts"], bundle: true });
    "#;
    assert_eq!(
        esbuild_edges(source),
        vec![entry_edge("/src/runner/harness.ts")]
    );
}

#[test]
fn build_sync_context_aliased_namespace_default_and_cjs_forms_are_recognized() {
    let source = r#"
        export async function run() {
            await hoistedBuild({ entryPoints: ["./src/hoisted.ts"] });
            esbuildNs.buildSync({ entryPoints: ["src/ns-sync.ts"] });
            await esbuildDefault.context({ entryPoints: [`./src/default-ctx.ts`] });
            await namedDefault.build({ entryPoints: ["src/named-default.ts"] });
            deferredCjs.buildSync({ entryPoints: ["src/deferred-cjs.ts"] });
            const cjsNs = require("esbuild");
            cjsNs.build({ entryPoints: ["src/cjs-ns.ts"] });
            const { buildSync: cjsSync, context: cjsCtx } = require("esbuild");
            cjsSync({ entryPoints: ["src/cjs-destructured.ts"] });
            await cjsCtx({ entryPoints: ["src/cjs-ctx.ts"] });
            const memberBuild = require("esbuild").build;
            await memberBuild({ entryPoints: ["src/cjs-member.ts"] });
            require("esbuild").buildSync({ entryPoints: ["src/cjs-inline.ts"] });
            const dynNs = await import("esbuild");
            await dynNs.build({ entryPoints: ["src/dyn-ns.ts"] });
            const { context: dynCtx } = await import("esbuild");
            await dynCtx({ entryPoints: ["src/dyn-destructured.ts"] });
            await (await import("esbuild")).build({ entryPoints: ["src/dyn-inline.ts"] });
            const { build: fromNs } = esbuildNs;
            await fromNs({ entryPoints: ["src/from-ns.ts"] });
            const memberFromDefault = esbuildDefault.buildSync;
            memberFromDefault({ entryPoints: ["src/from-default-member.ts"] });
        }

        const deferredCjs = require("esbuild");
        import { build as hoistedBuild, default as namedDefault } from "esbuild";
        import * as esbuildNs from "esbuild";
        import esbuildDefault from "esbuild";
    "#;
    assert_eq!(
        esbuild_edges(source),
        vec![
            entry_edge("/src/hoisted.ts"),
            entry_edge("/src/ns-sync.ts"),
            entry_edge("/src/default-ctx.ts"),
            entry_edge("/src/named-default.ts"),
            entry_edge("/src/deferred-cjs.ts"),
            entry_edge("/src/cjs-ns.ts"),
            entry_edge("/src/cjs-destructured.ts"),
            entry_edge("/src/cjs-ctx.ts"),
            entry_edge("/src/cjs-member.ts"),
            entry_edge("/src/cjs-inline.ts"),
            entry_edge("/src/dyn-ns.ts"),
            entry_edge("/src/dyn-destructured.ts"),
            entry_edge("/src/dyn-inline.ts"),
            entry_edge("/src/from-ns.ts"),
            entry_edge("/src/from-default-member.ts"),
        ]
    );

    let import_equals = r#"
        import esbuild = require("esbuild");
        esbuild.buildSync({ entryPoints: ["./src/import-equals.ts"] });
    "#;
    assert_eq!(
        esbuild_edges(import_equals),
        vec![entry_edge("/src/import-equals.ts")]
    );
}

#[test]
fn object_array_record_map_conditionals_spreads_and_const_bindings_are_supported() {
    let source = r#"
        import { build } from "esbuild";

        const harness = "./src/runner/harness.ts";
        // A build entry point keeps its query, so this names no entry file.
        const queried = `./src/queried.ts?v=${version}`;

        await build({
            ...sharedOpts,
            entryPoints: [
                harness,
                queried,
                { in: "./src/obj-in.ts", out: "obj-out" },
                { "in": "src/quoted-in.ts", out: "quoted-out" },
                ...(includeExtra ? ["src/spread-a.ts", { in: "src/spread-b.ts", out: "b" }] : []),
                flag ? "src/cond-a.ts" : "src/cond-b.ts",
                flag && "src/guarded.ts",
                ".\\src\\win\\entry.tsx",
                "src/styles.css",
                "src/extensionless",
            ].filter(Boolean),
        });

        await build({
            entryPoints: {
                index: "src/old-index.ts",
                index: "src/index.ts",
                spreadOverride: "src/old-spread.ts",
                ...{ spreadOverride: "src/new-spread.ts" },
                bothBranches: "src/old-both.ts",
                ...(flag ? { bothBranches: "src/both-a.ts" } : { bothBranches: "src/both-b.ts" }),
                oneBranch: "src/keep-one.ts",
                ...(flag ? { oneBranch: "src/one-a.ts" } : {}),
                handler: "./src/handler.ts",
                "sdk/index": "src/sdk/index.ts",
                ...(includeCli ? { cli: "src/cli.ts" } : {}),
            },
        });
    "#;
    assert_eq!(
        esbuild_edges(source),
        vec![
            entry_edge("/src/runner/harness.ts"),
            entry_edge("/src/obj-in.ts"),
            entry_edge("/src/quoted-in.ts"),
            entry_edge("/src/spread-a.ts"),
            entry_edge("/src/spread-b.ts"),
            entry_edge("/src/cond-a.ts"),
            entry_edge("/src/cond-b.ts"),
            entry_edge("/src/guarded.ts"),
            entry_edge("/src/win/entry.tsx"),
            entry_edge("/src/styles.css"),
            entry_edge("/src/extensionless"),
            entry_edge("/src/index.ts"),
            entry_edge("/src/new-spread.ts"),
            entry_edge("/src/both-a.ts"),
            entry_edge("/src/both-b.ts"),
            entry_edge("/src/keep-one.ts"),
            entry_edge("/src/one-a.ts"),
            entry_edge("/src/handler.ts"),
            entry_edge("/src/sdk/index.ts"),
            entry_edge("/src/cli.ts"),
        ]
    );
}

#[test]
fn internal_parent_normalization_and_subsequent_fork_preserve_esbuild_edges() {
    let source = r#"
        import path from "node:path";
        import { fork } from "node:child_process";
        import { build } from "esbuild";

        const boundEntry = path.resolve(__dirname, "./worker.ts");
        await build({ entryPoints: ["lib/../src/normalized.ts", boundEntry] });
        fork(boundEntry);
    "#;
    let edges = esbuild_edges(source);
    assert!(
        edges.contains(&entry_edge("/src/normalized.ts")),
        "internal parent segment inside working dir should normalize: {edges:?}"
    );
    assert!(
        edges.contains(&entry_edge("./worker.ts")),
        "subsequent fork(boundEntry) must preserve esbuild value_escapes edge: {edges:?}"
    );
}

#[test]
fn abs_working_dir_and_module_relative_paths_are_resolved() {
    let source = r#"
        import path from "node:path";
        import { build } from "esbuild";

        const root = path.resolve(import.meta.dirname, "..");
        await build({
            absWorkingDir: root,
            entryPoints: ["src/from-root.ts", { in: "./src/from-root-obj.ts", out: "obj" }],
        });

        await build({
            absWorkingDir: process.cwd(),
            entryPoints: ["src/from-cwd.ts"],
        });

        const boundEntry = path.resolve(__dirname, "./bound.ts");
        await build({
            absWorkingDir: dynamicTempDir,
            entryPoints: ["src/ignored-under-dynamic-dir.ts", boundEntry],
        });
    "#;
    assert_eq!(
        esbuild_edges(source),
        vec![
            entry_edge("../src/from-root.ts"),
            entry_edge("../src/from-root-obj.ts"),
            entry_edge("/src/from-cwd.ts"),
            entry_edge("./bound.ts"),
        ]
    );
}

#[test]
fn create_require_from_import_meta_url_and_catch_shadowing_are_handled() {
    let source = r#"
        import { createRequire } from "node:module";

        const req = createRequire(import.meta.url);
        const esbuild = req("esbuild");
        esbuild.buildSync({ entryPoints: ["./src/via-create-require.ts"] });
        try {} catch (req) {
            req("esbuild").build({ entryPoints: ["./src/shadowed-create-require-catch.ts"] });
        }
    "#;
    assert_eq!(
        esbuild_edges(source),
        vec![entry_edge("/src/via-create-require.ts")]
    );
}

#[test]
fn module_scope_shadowed_require_does_not_register_esbuild() {
    let source = r#"
        const require = (id: string) => ({ build: (_opts: unknown) => id });
        const es = require("esbuild");
        es.build({ entryPoints: ["./src/fake-module-require.ts"] });
        require("esbuild").build({ entryPoints: ["./src/fake-module-require-inline.ts"] });
    "#;
    assert!(
        esbuild_edges(source).is_empty(),
        "module-scope shadowed require must not emit esbuild edges, got: {:?}",
        esbuild_edges(source)
    );
}

#[test]
fn non_esbuild_shadowed_type_only_reassigned_and_invalid_paths_are_ignored() {
    let source = r#"
        import type { build as TypeBuild } from "esbuild";
        import { type buildSync } from "esbuild";
        import type * as TypeEsbuild from "esbuild";
        import type ReqEsbuild = require("esbuild");
        import { build as otherBuild } from "./my-builder";
        import { build, transform } from "esbuild";
        import * as esbuild from "esbuild";

        TypeBuild({ entryPoints: ["./src/type-only-named.ts"] });
        buildSync({ entryPoints: ["./src/type-only-specifier.ts"] });
        TypeEsbuild.build({ entryPoints: ["./src/type-only-ns.ts"] });
        ReqEsbuild.build({ entryPoints: ["./src/type-only-import-equals.ts"] });
        otherBuild({ entryPoints: ["./src/other-builder.ts"] });
        transform("code", { entryPoints: ["./src/not-build-api.ts"] });
        esbuild.transformSync("code", { entryPoints: ["./src/not-build-sync-api.ts"] });
        import("esbuild").build({ entryPoints: ["./src/unawaited.ts"] });

        export function shadowedParam(build: any, esbuild: any) {
            build({ entryPoints: ["./src/shadowed-param.ts"] });
            esbuild.build({ entryPoints: ["./src/shadowed-ns.ts"] });
        }

        export function shadowedLocal() {
            const build = (x: any) => x;
            build({ entryPoints: ["./src/shadowed-local.ts"] });
        }

        export function shadowedRequire(require: (id: string) => any) {
            const e = require("esbuild");
            e.build({ entryPoints: ["./src/shadowed-require-binding.ts"] });
            require("esbuild").build({ entryPoints: ["./src/shadowed-require-inline.ts"] });
        }

        try {} catch (build) {
            build({ entryPoints: ["./src/shadowed-catch.ts"] });
        }

        let mutable = require("esbuild");
        mutable = other;
        mutable.build({ entryPoints: ["./src/reassigned.ts"] });

        await build({
            entryPoints: [
                "",
                "/abs/entry.ts",
                "C:\\proj\\entry.ts",
                "https://example.com/entry.ts",
                "../escape.ts",
                "./../escape.ts",
                "src/**/*.ts",
                "src/types.d.ts",
                "src/",
                `./src/${dynamicName}.ts`,
            ],
        });

        await build({ get entryPoints() { return ["./src/getter.ts"]; } });
        await build({ entryPoints: ["./src/overridden.ts"], entryPoints: undefined });

        void [TypeBuild, buildSync, TypeEsbuild, ReqEsbuild];
    "#;
    assert!(
        esbuild_edges(source).is_empty(),
        "non-esbuild, shadowed, type-only, reassigned, and invalid paths must emit no edges, got: {:?}",
        esbuild_edges(source)
    );
}
