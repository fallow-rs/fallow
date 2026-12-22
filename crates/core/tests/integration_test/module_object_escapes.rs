//! Exports and members that code reads through a module object.
//!
//! Code can read an export or an enum member without a plain
//! `import { name }`. Examples are a rest element, a computed key, a namespace
//! alias, and a component template. Each table row gives the full set of names
//! that stay unused. A row with an unread name is the control: the rule still
//! reports that name.

use std::path::Path;

use super::common::create_config;

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (name, contents) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("file has a parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
}

/// The unused exports, types, members (enum, namespace and class), and
/// dependencies, sorted by name.
fn unused_names(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let mut names: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.clone())
        .chain(
            results
                .unused_types
                .iter()
                .map(|finding| finding.export.export_name.clone()),
        )
        .chain(
            results
                .unused_enum_members
                .iter()
                .map(|finding| &finding.member)
                .chain(
                    results
                        .unused_namespace_members
                        .iter()
                        .map(|finding| &finding.member),
                )
                .chain(
                    results
                        .unused_class_members
                        .iter()
                        .map(|finding| &finding.member),
                )
                .map(|member| format!("{}.{}", member.parent_name, member.member_name)),
        )
        .chain(
            results
                .unused_dependencies
                .iter()
                .map(|finding| finding.dep.package_name.clone()),
        )
        .collect();
    names.sort();
    names
}

/// Analyze `entry` (`src/index.*`) with the other `files` and compare the
/// unused names.
fn assert_unused(label: &str, entry: (&str, &str), files: &[(&str, &str)], expected: &[&str]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let manifest = format!(
        r#"{{ "name": "app", "private": true, "type": "module", "main": "{}" }}"#,
        entry.0
    );
    write_files(root, &[("package.json", &manifest), entry]);
    write_files(root, files);
    assert_eq!(unused_names(root), expected, "{label}: {}", entry.1);
}

#[test]
fn opaque_destructuring_of_a_loaded_module_credits_every_export() {
    const LIB: (&str, &str) = (
        "src/lib.ts",
        "export const alpha = 1;\nexport const beta = 2;\n",
    );
    for (source, expected) in [
        (
            "const { alpha, ...rest } = await import('./lib'); console.log(alpha, rest);",
            &[] as &[&str],
        ),
        (
            "import('./lib').then(({ alpha, ...rest }) => console.log(alpha, rest));",
            &[],
        ),
        (
            "import('./lib').then(function ({ alpha, ...rest }) { console.log(alpha, rest); });",
            &[],
        ),
        (
            "const [{ alpha, ...rest }] = await Promise.all([import('./lib')]); console.log(alpha, rest);",
            &[],
        ),
        (
            "const key = 'alpha'; const { [key]: value, beta } = await import('./lib'); console.log(value, beta);",
            &[],
        ),
        (
            "const key = 'alpha'; const { [key]: value, beta } = require('./lib'); console.log(value, beta);",
            &[],
        ),
        (
            "const { alpha } = await import('./lib'); console.log(alpha);",
            &["beta"],
        ),
    ] {
        let source = format!("{source}\nexport {{}};\n");
        assert_unused("destructuring", ("src/index.ts", &source), &[LIB], expected);
    }
}

/// The analysis does not follow the instance, so each of its members can be
/// in use.
#[test]
fn a_class_constructed_from_an_awaited_load_keeps_its_members() {
    const LIB: (&str, &str) = (
        "src/lib.ts",
        "export class Job { run() { return 1; } }\nexport class Idle { rest() { return 1; } }\n",
    );
    for (source, expected) in [
        (
            "new (await import('./lib')).Job().run();",
            &["Idle"] as &[&str],
        ),
        (
            "const job = new (await import('./lib'))['Job'](); job.run();",
            &["Idle"],
        ),
        (
            "console.log((await import('./lib')).Job);",
            &["Idle", "Job.run"],
        ),
    ] {
        let source = format!("{source}\nexport {{}};\n");
        assert_unused("construct", ("src/index.ts", &source), &[LIB], expected);
    }
}

const STATUS: (&str, &str) = (
    "src/status.ts",
    "export enum Status { Open = 'open', Closed = 'closed' }\nexport const live = 1;\n",
);

#[test]
fn enum_members_read_through_a_module_object_are_used() {
    for (source, expected) in [
        (
            "import * as m from './status'; const { Status } = m; console.log(m.live, Status.Closed);",
            &["Status.Open"] as &[&str],
        ),
        (
            "import * as m from './status'; let { Status } = m; console.log(m.live, Status.Closed);",
            &[],
        ),
        (
            "import * as m from './status'; import Alias = m.Status; console.log(m.live, Alias.Closed);",
            &["Status.Open"],
        ),
        (
            "import * as m from './status'; import Alias = m.Status; console.log(m.live, Object.values(Alias));",
            &[],
        ),
        (
            "import * as m from './status'; class A { E = m.Status; read() { return this.E.Closed; } } console.log(m.live, new A().read());",
            &[],
        ),
        (
            "console.log((await import('./status')).Status.Closed); export {};",
            &["live"],
        ),
        (
            "import('./status').then((m) => m.Status).then((s) => console.log(s.Closed)); export {};",
            &["live"],
        ),
        (
            "const { Status } = await import('./status'); const show = (x: object) => x; show(Status); export {};",
            &["live"],
        ),
        (
            "for (const m of [await import('./status')]) console.log(m.Status.Closed); export {};",
            &[],
        ),
        (
            "import * as m from './status'; console.log(m.live, m.Status.Closed);",
            &["Status.Open"],
        ),
    ] {
        assert_unused("enum", ("src/index.ts", source), &[STATUS], expected);
    }
}

#[test]
fn component_templates_credit_enum_members_of_a_namespace_import() {
    for (file, component) in [
        (
            "src/App.vue",
            "<script setup lang=\"ts\">\nimport * as m from './status'\n</script>\n<template><p :title=\"m.Status.Closed\" /></template>\n",
        ),
        (
            "src/App.vue",
            "<script setup lang=\"ts\">\nimport * as m from './status'\nconst { Status } = m\n</script>\n<template><p :title=\"Status.Closed\" /></template>\n",
        ),
        (
            "src/App.svelte",
            "<script lang=\"ts\">\nimport * as m from './status'\n</script>\n<p title={m.Status.Closed} />\n",
        ),
    ] {
        let entry = format!(
            "import App from './{}'; console.log(App);",
            file.trim_start_matches("src/")
        );
        assert_unused(
            component,
            ("src/index.ts", &entry),
            &[STATUS, (file, component)],
            &["live"],
        );
    }
}

/// The scan does not parse a Pug template. A binding of `<script setup>` counts
/// as used when the template text names it. A template that loads more text
/// can use each binding.
#[test]
fn a_pug_template_credits_the_script_setup_bindings_that_it_names() {
    for (template, expected) in [
        (
            "button(@click=\"greet()\") hi",
            &["Status", "UserCard"] as &[&str],
        ),
        (
            "p #{greet()} {{ Status.Open }}",
            &["Status.Closed", "UserCard"],
        ),
        (
            "p(:values=\"Status\") {{ greet(Status.Open) }}",
            &["UserCard"],
        ),
        ("user-card(:value=\"1-greet\")", &["Status"]),
        ("include ./shared.pug", &[]),
        ("", &["Status", "UserCard", "greet"]),
    ] {
        let app = format!(
            "<script setup lang=\"ts\">\nimport {{ UserCard, Status, greet }} from './lib'\n</script>\n<template lang=\"pug\">\n{template}\n</template>\n"
        );
        assert_unused(
            template,
            (
                "src/index.ts",
                "import App from './App.vue'; console.log(App);",
            ),
            &[
                ("src/App.vue", &app),
                (
                    "src/lib.ts",
                    "export const greet = () => 1;\nexport const UserCard = {};\nexport enum Status { Open, Closed }\n",
                ),
            ],
            expected,
        );
    }
}

#[test]
fn enum_initializers_credit_the_sibling_members_that_they_read() {
    assert_unused(
        "siblings",
        (
            "src/index.ts",
            "import { Access } from './access'; console.log(Access.Both);",
        ),
        &[(
            "src/access.ts",
            "export enum Access { Read = 1, Write = 2, Both = Read | Write, Other = 9 }\n",
        )],
        &["Access.Other"],
    );
}

/// The parameter `Read` hides the member `Read` in the function body.
#[test]
fn an_enum_initializer_does_not_credit_a_shadowed_sibling() {
    assert_unused(
        "shadowed sibling",
        (
            "src/index.ts",
            "import { Access } from './access'; console.log(Access.Both);",
        ),
        &[(
            "src/access.ts",
            "export enum Access { Read = 1, Write = 2, Both = ((Read: number) => Read)(2) | Write }\n",
        )],
        &["Access.Read"],
    );
}

/// A glob gives the module objects at runtime. Code can then read each enum
/// member, but not a type in a namespace.
#[test]
fn a_module_glob_credits_enum_members_and_no_namespace_types() {
    assert_unused(
        "glob",
        (
            "src/index.ts",
            "console.log(import.meta.glob('./parts/*.ts', { eager: true }));\nexport {};\n",
        ),
        &[(
            "src/parts/box.ts",
            "export enum Level { Low, High }\nexport function Box() {}\nexport namespace Box { export type Props = { a: 1 }; }\n",
        )],
        &["Box.Props"],
    );
}

/// `import Alias = ns.T` names the type `T`, not only a value.
#[test]
fn an_import_alias_of_a_namespace_type_credits_the_type() {
    assert_unused(
        "import alias",
        (
            "src/index.ts",
            "import * as ns from './types'; import Alias = ns.Used; const x: Alias = { a: 1 }; console.log(x, ns.value);",
        ),
        &[(
            "src/types.ts",
            "export interface Used { a: 1 }\nexport interface Unread { a: 1 }\nexport const value = 1;\n",
        )],
        &["Unread"],
    );
}

#[test]
fn a_default_import_of_a_commonjs_module_reads_its_module_object() {
    const NAMED: &str = "exports.a = 1; exports.b = 2;\n";
    for (source, module, expected) in [
        (
            "import e from './lib.cjs'; console.log(e.a);",
            NAMED,
            &["b"] as &[&str],
        ),
        (
            "import { default as e } from './lib.cjs'; console.log(e.a);",
            NAMED,
            &["b"],
        ),
        (
            "import e from './lib.cjs'; console.log(e.a);",
            "module.exports = function () {}; module.exports.a = 1; module.exports.b = 2;\n",
            &["b"],
        ),
        (
            "import e from './lib.cjs'; console.log(e, e.a);",
            NAMED,
            &[],
        ),
        (
            "import e from './lib.cjs'; console.log(Object.keys(e));",
            NAMED,
            &[],
        ),
        (
            "const { default: e } = await import('./lib.cjs'); console.log(e, e.a);",
            NAMED,
            &[],
        ),
        (
            "console.log((await import('./lib.cjs')).default.a);",
            NAMED,
            &[],
        ),
        (
            "import * as ns from './lib.cjs'; console.log(ns.default.a);",
            NAMED,
            &[],
        ),
        ("import e from './lib.cjs';", NAMED, &["a", "b"]),
        (
            "import e from './lib.cjs'; console.log(e);",
            "exports.default = 1; exports.b = 2;\n",
            &[],
        ),
        (
            "import e from './lib.cjs'; console.log(e.b);",
            "exports.default = 1; exports.b = 2; exports.c = 3;\n",
            &["c"],
        ),
    ] {
        assert_unused(
            module,
            ("src/index.mjs", source),
            &[("src/lib.cjs", module)],
            expected,
        );
    }
}

/// Node binds a default import to `module.exports`, also when the module sets
/// `exports.default`. A bundler can bind it to `exports.default`, so that
/// export counts as used too.
#[test]
fn a_re_exported_commonjs_default_with_its_own_default_credits_the_module_exports() {
    assert_unused(
        "own default",
        (
            "src/index.mjs",
            "import e from './barrel.mjs'; console.log(e.b);",
        ),
        &[
            ("src/barrel.mjs", "export { default } from './lib.cjs';\n"),
            ("src/lib.cjs", "exports.default = 1; exports.b = 2;\n"),
        ],
        &[],
    );
}

/// The barrel hands on the module object, so its own `default` is used and
/// each export behind it can be read. An unread barrel name credits nothing.
#[test]
fn a_re_exported_commonjs_default_credits_the_module_exports() {
    for (barrel, source, expected) in [
        (
            "export { default } from './lib.cjs';\n",
            "import e from './barrel.mjs'; console.log(e.a);",
            &[] as &[&str],
        ),
        (
            "export { default as lib } from './lib.cjs';\nexport const other = 1;\n",
            "import { other } from './barrel.mjs'; console.log(other);",
            &["a", "b", "lib"],
        ),
    ] {
        assert_unused(
            barrel,
            ("src/index.mjs", source),
            &[
                ("src/barrel.mjs", barrel),
                ("src/lib.cjs", "exports.a = 1; exports.b = 2;\n"),
            ],
            expected,
        );
    }
}

#[test]
fn css_module_rules_credit_the_classes_that_they_compose_or_extend() {
    for (file, rules, expected) in [
        (
            "main.module.css",
            ".base { color: red } .button { composes: base; } .dead { color: red }",
            &["dead"] as &[&str],
        ),
        (
            "main.module.css",
            ".base { color: red } .button { composes: base from global; }",
            &["base"],
        ),
        (
            "main.module.scss",
            ".base { color: red } .other { color: red } .button { @extend .base, .other; } .dead { color: red }",
            &["dead"],
        ),
        (
            "main.module.scss",
            ".base { color: red } .button { /* composes: base; */ color: red; } // @extend .base",
            &["base"],
        ),
        (
            "main.module.css",
            ".base { color: red } .button { --composes: base; }",
            &["base"],
        ),
        (
            "main.module.css",
            ".base { color: red } .button { content: \"composes: base;\"; }",
            &["base"],
        ),
        (
            "main.module.css",
            ".base { color: red } .button { content: '; composes: base;'; }",
            &["base"],
        ),
        (
            "main.module.css",
            ".base { color: red } .other { color: red } .button { color: red; composes: other\n  base }",
            &[],
        ),
        (
            "main.module.scss",
            ".base { color: red } .other { color: red } .button { @extend .other,\n  .base; }",
            &[],
        ),
    ] {
        let source = format!("import styles from './{file}'; console.log(styles.button);");
        let path = format!("src/{file}");
        assert_unused(
            rules,
            ("src/index.ts", &source),
            &[(&path, rules)],
            expected,
        );
    }
}

/// A dependency can install a workspace package under a name of its own. The
/// import then resolves through the install link of that name.
#[cfg(unix)]
#[test]
fn an_aliased_workspace_dependency_is_used_through_its_install_link() {
    for (source, expected) in [
        (
            "import { used } from 'aliased'; console.log(used);",
            &[] as &[&str],
        ),
        ("console.log(1);", &["aliased"]),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write_files(
            root,
            &[
                (
                    "package.json",
                    r#"{ "name": "root", "private": true, "workspaces": ["packages/*"] }"#,
                ),
                (
                    "packages/app/package.json",
                    r#"{ "name": "app", "private": true, "main": "src/index.ts", "dependencies": { "aliased": "file:../lib" } }"#,
                ),
                ("packages/app/src/index.ts", source),
                (
                    "packages/lib/package.json",
                    r#"{ "name": "@repro/lib", "private": true, "main": "src/main.ts" }"#,
                ),
                ("packages/lib/src/main.ts", "export const used = 1;\n"),
            ],
        );
        let modules = root.join("packages/app/node_modules");
        std::fs::create_dir_all(&modules).expect("create node_modules");
        let target = root.join("packages/lib");
        std::os::unix::fs::symlink(target, modules.join("aliased")).expect("symlink");
        assert_eq!(unused_names(root), expected, "{source}");
    }
}
