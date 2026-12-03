//! Programmatic Vite API calls (`build`, `createServer`, `preview`,
//! `resolveConfig`, `createBuilder`) load a custom config file via
//! `{ configFile }` and read its default export (issue #5751).

use crate::tests::parse_ts as parse_source;

fn dynamic_edges(source: &str) -> Vec<(String, Vec<String>, bool)> {
    parse_source(source)
        .dynamic_imports
        .into_iter()
        .map(|imp| (imp.source, imp.destructured_names, imp.is_speculative))
        .collect()
}

fn default_edge(specifier: &str) -> (String, Vec<String>, bool) {
    (specifier.to_string(), vec!["default".to_string()], true)
}

#[test]
fn esm_build_config_file_literal_emits_speculative_default_import() {
    let source = "import { build } from 'vite';\n\
         await build({ configFile: './vite.preview.config.ts' });\n";
    assert_eq!(
        dynamic_edges(source),
        vec![default_edge("/vite.preview.config.ts")]
    );
}

#[test]
fn esm_bare_relative_and_nested_config_paths_rewrite_to_root_relative() {
    let source = "import { build } from 'vite';\n\
         await build({ configFile: 'vite.preview.config.ts' });\n\
         await build({ configFile: 'configs/vite.preview.config.mts' });\n\
         await build({ configFile: `./configs/vite.preview.config.mjs` });\n";
    assert_eq!(
        dynamic_edges(source),
        vec![
            default_edge("/vite.preview.config.ts"),
            default_edge("/configs/vite.preview.config.mts"),
            default_edge("/configs/vite.preview.config.mjs"),
        ]
    );
}

#[test]
fn esm_aliased_namespace_and_hoisted_imports_are_recognized() {
    let source = "export async function run() {\n\
           await viteBuild({ configFile: './vite.a.config.ts' });\n\
           await vite.createServer({ configFile: './vite.b.config.js' });\n\
         }\n\
         import { build as viteBuild } from 'vite';\n\
         import * as vite from 'vite';\n";
    assert_eq!(
        dynamic_edges(source),
        vec![
            default_edge("/vite.a.config.ts"),
            default_edge("/vite.b.config.js"),
        ]
    );
}

#[test]
fn all_supported_vite_packages_and_apis_are_recognized() {
    let source = "import { build, createServer } from 'vite';\n\
         import { preview, resolveConfig } from 'rolldown-vite';\n\
         import { createBuilder } from 'vite-plus';\n\
         await build({ configFile: './a.js' });\n\
         await createServer({ configFile: './b.mjs' });\n\
         await preview({ configFile: './c.cjs' });\n\
         await resolveConfig({ configFile: './d.ts' }, 'build');\n\
         await createBuilder({ configFile: './e.mts' });\n\
         await build({ configFile: './f.cts' } as const);\n";
    assert_eq!(
        dynamic_edges(source),
        vec![
            default_edge("/a.js"),
            default_edge("/b.mjs"),
            default_edge("/c.cjs"),
            default_edge("/d.ts"),
            default_edge("/e.mts"),
            default_edge("/f.cts"),
        ]
    );
}

#[test]
fn cjs_require_and_import_equals_bindings_are_recognized() {
    let source = "const { build, preview: vitePreview } = require('vite');\n\
         const vite = require('rolldown-vite');\n\
         const buildFromProp = require('vite-plus').build;\n\
         const { resolveConfig } = vite;\n\
         build({ configFile: './a.config.ts' });\n\
         vitePreview({ configFile: './b.config.ts' });\n\
         vite.createServer({ configFile: './c.config.ts' });\n\
         buildFromProp({ configFile: './d.config.ts' });\n\
         resolveConfig({ configFile: './e.config.ts' }, 'build');\n\
         require('vite').createBuilder({ configFile: './f.config.ts' });\n";
    assert_eq!(
        dynamic_edges(source),
        vec![
            default_edge("/a.config.ts"),
            default_edge("/b.config.ts"),
            default_edge("/c.config.ts"),
            default_edge("/d.config.ts"),
            default_edge("/e.config.ts"),
            default_edge("/f.config.ts"),
        ]
    );

    let import_equals = "import vite = require('vite');\n\
         vite.build({ configFile: './vite.preview.config.ts' });\n";
    assert_eq!(
        dynamic_edges(import_equals),
        vec![default_edge("/vite.preview.config.ts")]
    );
}

#[test]
fn awaited_dynamic_import_bindings_are_recognized_within_scope() {
    let source = "export async function run(flag: boolean) {\n\
           if (flag) {\n\
             const { build } = await import('vite');\n\
             await build({ configFile: './vite.a.config.ts' });\n\
           } else {\n\
             const vite = await import('vite');\n\
             await vite.createServer({ configFile: './vite.b.config.ts' });\n\
           }\n\
           const unawaited = import('vite');\n\
           unawaited.build({ configFile: './ignored.config.ts' });\n\
         }\n";
    let edges = dynamic_edges(source);
    let config_edges: Vec<_> = edges
        .into_iter()
        .filter(|(src, _, _)| src != "vite")
        .collect();
    assert_eq!(
        config_edges,
        vec![
            default_edge("/vite.a.config.ts"),
            default_edge("/vite.b.config.ts"),
        ]
    );
}

#[test]
fn const_string_binding_for_config_file_is_resolved() {
    let source = "import { build } from 'vite';\n\
         const configFile = './vite.preview.config.ts';\n\
         await build({ configFile });\n";
    assert_eq!(
        dynamic_edges(source),
        vec![default_edge("/vite.preview.config.ts")]
    );
}

#[test]
fn path_resolve_from_dirname_upgrades_path_reference_to_default_credit() {
    let inline = "import path from 'node:path';\n\
         import { build } from 'vite';\n\
         const dirname = import.meta.dirname;\n\
         await build({ configFile: path.resolve(dirname, '../vite.preview.config.ts') });\n";
    let info_inline = parse_source(inline);
    assert_eq!(
        info_inline
            .dynamic_imports
            .iter()
            .map(|imp| (
                imp.source.as_str(),
                imp.destructured_names.as_slice(),
                imp.is_speculative
            ))
            .collect::<Vec<_>>(),
        vec![(
            "../vite.preview.config.ts",
            &["default".to_string()][..],
            true
        )]
    );
    assert!(
        !info_inline.semantic_facts.iter().any(|fact| matches!(
            fact,
            fallow_types::extract::SemanticFact::ImportLoadKindOverride(override_fact)
                if override_fact.kind == fallow_types::extract::ImportLoadKind::PathReference
        )),
        "inline path.resolve in build({{ configFile }}) must not leave a PathReference mark"
    );

    let via_const = "import path from 'node:path';\n\
         import { build } from 'vite';\n\
         const configFile = path.resolve(__dirname, '../vite.preview.config.ts');\n\
         await build({ configFile });\n";
    let info_const = parse_source(via_const);
    assert_eq!(
        info_const
            .dynamic_imports
            .iter()
            .map(|imp| (
                imp.source.as_str(),
                imp.destructured_names.as_slice(),
                imp.is_speculative
            ))
            .collect::<Vec<_>>(),
        vec![(
            "../vite.preview.config.ts",
            &["default".to_string()][..],
            true
        )]
    );
    assert!(
        !info_const.semantic_facts.iter().any(|fact| matches!(
            fact,
            fallow_types::extract::SemanticFact::ImportLoadKindOverride(override_fact)
                if override_fact.kind == fallow_types::extract::ImportLoadKind::PathReference
        )),
        "const path.resolve passed to build({{ configFile }}) must drop the PathReference mark"
    );
}

#[test]
fn shadowed_and_non_vite_and_type_only_bindings_are_ignored() {
    let source = "import type { build as TypeBuild } from 'vite';\n\
         import { type createServer } from 'vite';\n\
         import type * as TypeVite from 'vite';\n\
         import type ReqVite = require('vite');\n\
         import { build as otherBuild } from './my-builder';\n\
         import { defineConfig, build } from 'vite';\n\
         import * as vite from 'vite';\n\
         otherBuild({ configFile: './ignored1.config.ts' });\n\
         defineConfig({ configFile: './ignored2.config.ts' });\n\
         function withParam(build: any, vite: any) {\n\
           build({ configFile: './ignored3.config.ts' });\n\
           vite.build({ configFile: './ignored4.config.ts' });\n\
         }\n\
         function withLocal() {\n\
           const build = (x: any) => x;\n\
           build({ configFile: './ignored5.config.ts' });\n\
         }\n\
         try {} catch (build: any) {\n\
           build({ configFile: './ignored6.config.ts' });\n\
         }\n\
         void [TypeBuild, createServer, TypeVite, ReqVite, withParam, withLocal];\n";
    assert!(
        dynamic_edges(source).is_empty(),
        "shadowed, type-only, and non-vite calls must not emit config edges"
    );
}

#[test]
fn non_static_false_invalid_or_disallowed_config_file_values_are_ignored() {
    let source = "import { build } from 'vite';\n\
         declare const dynamicPath: string;\n\
         await build({ configFile: false });\n\
         await build({ configFile: undefined });\n\
         await build({ configFile: dynamicPath });\n\
         await build({ configFile: `./vite.${dynamicPath}.config.ts` });\n\
         await build({ configFile: '../vite.escape.config.ts' });\n\
         await build({ configFile: './../vite.escape.config.ts' });\n\
         await build({ configFile: '/abs/vite.config.ts' });\n\
         await build({ configFile: 'C:\\\\proj\\\\vite.config.ts' });\n\
         await build({ configFile: './vite.config.json' });\n\
         await build({ configFile: './vite.config.d.ts' });\n\
         await build({ configFile: './vite.config' });\n\
         await build({ configFile: '' });\n\
         await build({ get configFile() { return './vite.getter.config.ts'; } });\n\
         await build({ configFile: './vite.overridden.config.ts', configFile: false });\n";
    assert!(
        dynamic_edges(source).is_empty(),
        "false, undefined, dynamic, parent-escaping, absolute, and non-JS/TS paths must be ignored"
    );
}

#[test]
fn local_namespace_vite_binding_does_not_leak_to_outer_scope() {
    let source = "namespace Local {\n\
           const { build } = require('vite');\n\
           void build;\n\
         }\n\
         declare function build(opts: { configFile: string }): void;\n\
         build({ configFile: './leaked.config.ts' });\n";
    assert!(
        dynamic_edges(source).is_empty(),
        "a Vite binding inside a local TypeScript namespace must not leak to module scope"
    );
}

#[test]
fn outer_vite_binding_stays_active_after_inner_shadow_closes() {
    let source = "import { build } from 'vite';\n\
         export async function run() {\n\
           {\n\
             const build = (opts: { configFile: string }) => opts;\n\
             build({ configFile: './shadowed.config.ts' });\n\
           }\n\
           await build({ configFile: './outer.config.ts' });\n\
         }\n";
    assert_eq!(
        dynamic_edges(source),
        vec![default_edge("/outer.config.ts")]
    );
}

#[test]
fn windows_backslash_relative_literal_normalizes_to_root_relative() {
    let source = "import { build } from 'vite';\n\
         await build({ configFile: '.\\\\configs\\\\vite.preview.config.ts' });\n";
    assert_eq!(
        dynamic_edges(source),
        vec![default_edge("/configs/vite.preview.config.ts")]
    );
}
