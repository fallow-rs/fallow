#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` and the imports that never read their binding (issue #5822).
//!
//! The analysis does not count `import { A } from './lib'` as a consumer of
//! `A` when the file never reads `A`, so it reports the export of `A` as
//! unused. When the fixer removes that `export`, it must also remove the
//! import binding. A kept import fails the type check with TS2459. When the
//! fixer cannot remove the binding, it keeps the export.

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root};

fn write_project(root: &Path, files: &[(&str, &str)]) {
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "unread-import", "version": "1.0.0", "type": "module", "main": "src/index.ts" }"#,
    )
    .unwrap();
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

fn read(root: &Path, path: &str) -> String {
    std::fs::read_to_string(root.join(path)).unwrap()
}

fn apply(root: &Path) {
    let applied = crate::common::apply_fix_plan(root, &["--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
}

#[test]
fn fix_removes_the_unread_import_binding_of_a_removed_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import { A, B } from './lib';\n\nconsole.log(B);\n",
            ),
            ("src/lib.ts", "export const A = 1;\nexport const B = 2;\n"),
        ],
    );

    let preview = run_fallow_in_root("fix", root, &["--dry-run", "--quiet"]);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    assert!(
        preview
            .stderr
            .contains("Would remove import from src/index.ts:1 `A`"),
        "{}",
        preview.stderr
    );
    assert_eq!(
        read(root, "src/index.ts"),
        "import { A, B } from './lib';\n\nconsole.log(B);\n"
    );

    apply(root);
    assert_eq!(
        read(root, "src/lib.ts"),
        "const A = 1;\nexport const B = 2;\n"
    );
    assert_eq!(
        read(root, "src/index.ts"),
        "import { B } from './lib';\n\nconsole.log(B);\n"
    );
}

#[test]
fn fix_removes_an_explicit_type_import_declaration_without_a_read_binding() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import { B } from './b';\nimport type { A } from './lib';\n\nconsole.log(B);\n",
            ),
            ("src/b.ts", "export const B = 2;\n"),
            (
                "src/lib.ts",
                "export type A = number;\nexport const C = 3;\n",
            ),
            (
                "src/c.ts",
                "import { C } from './lib';\n\nconsole.log(C);\n",
            ),
        ],
    );
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "unread-import", "version": "1.0.0", "type": "module", "exports": { ".": "./src/index.ts", "./c": "./src/c.ts" } }"#,
    )
    .unwrap();

    apply(root);
    assert_eq!(
        read(root, "src/lib.ts"),
        "type A = number;\nexport const C = 3;\n"
    );
    assert_eq!(
        read(root, "src/index.ts"),
        "import { B } from './b';\n\nconsole.log(B);\n"
    );
}

#[test]
fn fix_withholds_inline_type_import_that_can_load_side_effects_under_verbatim_module_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import { type InlineGhost } from './lib.ts';\nimport type { DeclGhost } from './lib.ts';\nconsole.log('INDEX');\n",
            ),
            (
                "src/lib.ts",
                "console.log('SIDE');\nexport type InlineGhost = number;\nexport type DeclGhost = string;\n",
            ),
        ],
    );

    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let inline = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["type"] == "remove_export" && fix["name"] == "InlineGhost")
        .expect("an entry for InlineGhost");
    assert_eq!(inline["skipped"], true, "{inline}");
    assert_eq!(inline["skip_reason"], "kept_import", "{inline}");

    apply(root);
    assert_eq!(
        read(root, "src/index.ts"),
        "import { type InlineGhost } from './lib.ts';\nconsole.log('INDEX');\n"
    );
    assert_eq!(
        read(root, "src/lib.ts"),
        "console.log('SIDE');\nexport type InlineGhost = number;\ntype DeclGhost = string;\n"
    );
}

#[test]
fn fix_preserves_side_effects_for_coupled_typescript_import_and_export_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import { live } from './barrel.ts';\nconsole.log(live);\n",
            ),
            (
                "src/barrel.ts",
                "import { ghost, other } from './lib.ts';\nexport { ghost };\nexport const live = 2;\n",
            ),
            (
                "src/lib.ts",
                "console.log('SIDE');\nexport const ghost = 1;\nexport const other = 2;\n",
            ),
        ],
    );

    let before = std::process::Command::new("node")
        .arg("src/index.ts")
        .current_dir(root)
        .output()
        .expect("node executes src/index.ts before fix");
    assert!(before.status.success());
    assert_eq!(String::from_utf8_lossy(&before.stdout), "SIDE\n2\n");

    apply(root);
    assert_eq!(
        read(root, "src/barrel.ts"),
        "import './lib.ts';\nexport const live = 2;\n"
    );

    let after = std::process::Command::new("node")
        .arg("src/index.ts")
        .current_dir(root)
        .output()
        .expect("node executes src/index.ts after fix");
    assert!(
        after.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&after.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&after.stdout), "SIDE\n2\n");
}

#[test]
fn fix_withholds_an_unread_typescript_value_import_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let index = "import { B } from './b';\nimport { A } from './lib';\n\nconsole.log(B);\n";
    write_project(
        root,
        &[
            ("src/index.ts", index),
            ("src/b.ts", "export const B = 2;\n"),
            ("src/lib.ts", "export const A = 1;\nexport const C = 3;\n"),
            (
                "src/c.ts",
                "import { C } from './lib';\n\nconsole.log(C);\n",
            ),
        ],
    );
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "unread-import", "version": "1.0.0", "type": "module", "exports": { ".": "./src/index.ts", "./c": "./src/c.ts" } }"#,
    )
    .unwrap();

    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let entry = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["type"] == "remove_export" && fix["name"] == "A")
        .expect("an entry for A");
    assert_eq!(entry["skipped"], true, "{entry}");
    assert_eq!(entry["skip_reason"], "kept_import", "{entry}");

    apply(root);
    assert_eq!(read(root, "src/index.ts"), index);
    assert_eq!(
        read(root, "src/lib.ts"),
        "export const A = 1;\nexport const C = 3;\n"
    );
}

#[test]
fn fix_withholds_mixed_typescript_import_when_only_type_binding_would_remain() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let index = "import { type Used, ghost } from './lib';\nconst x: Used = 1;\nconsole.log(x);\n";
    write_project(
        root,
        &[
            ("src/index.ts", index),
            (
                "src/lib.ts",
                "export type Used = number;\nexport const ghost = 1;\n",
            ),
        ],
    );

    apply(root);
    assert_eq!(read(root, "src/index.ts"), index);
    assert_eq!(
        read(root, "src/lib.ts"),
        "export type Used = number;\nexport const ghost = 1;\n"
    );
}

#[test]
fn fix_preserves_side_effects_for_javascript_value_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.js",
                "import { ghost } from './lib.js';\nconsole.log('INDEX');\n",
            ),
            (
                "src/lib.js",
                "console.log('LIB SIDE EFFECT');\nexport const ghost = 1;\n",
            ),
        ],
    );
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "unread-import-js", "version": "1.0.0", "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();

    apply(root);
    assert_eq!(
        read(root, "src/index.js"),
        "import './lib.js';\nconsole.log('INDEX');\n"
    );
    assert_eq!(
        read(root, "src/lib.js"),
        "console.log('LIB SIDE EFFECT');\nconst ghost = 1;\nexport {};\n"
    );

    let output = std::process::Command::new("node")
        .arg("src/index.js")
        .current_dir(root)
        .output()
        .expect("node executes src/index.js");
    assert!(
        output.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "LIB SIDE EFFECT\nINDEX\n"
    );
}

#[test]
fn fix_preserves_import_attributes_for_javascript_value_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.js",
                "import { ghost } from './lib.js' with { type: 'javascript' };\nconsole.log('INDEX');\n",
            ),
            (
                "src/lib.js",
                "console.log('ATTR EFFECT');\nexport const ghost = 1;\n",
            ),
        ],
    );
    std::fs::write(
        root.join("package.json"),
        r#"{ "name": "unread-import-attr", "version": "1.0.0", "type": "module", "main": "src/index.js" }"#,
    )
    .unwrap();

    apply(root);
    assert_eq!(
        read(root, "src/index.js"),
        "import './lib.js' with { type: 'javascript' };\nconsole.log('INDEX');\n"
    );
}

#[test]
fn fix_removes_the_unread_default_import_of_a_removed_default_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import Widget, { B } from './lib';\n\nconsole.log(B);\n",
            ),
            (
                "src/lib.ts",
                "export default function Widget() {}\nexport const B = 2;\n",
            ),
        ],
    );

    apply(root);
    assert_eq!(
        read(root, "src/lib.ts"),
        "function Widget() {}\nexport const B = 2;\n"
    );
    assert_eq!(
        read(root, "src/index.ts"),
        "import { B } from './lib';\n\nconsole.log(B);\n"
    );
}

#[test]
fn fix_removes_an_unread_binding_and_a_list_binding_of_one_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import { used } from './barrel';\n\nused();\n",
            ),
            (
                "src/barrel.ts",
                "import { a, x } from './a';\nimport { used } from './used';\n\nexport { a, used };\n",
            ),
            (
                "src/a.ts",
                "export function a() {}\nexport function x() {}\n",
            ),
            ("src/used.ts", "export function used() {}\n"),
        ],
    );

    apply(root);
    assert_eq!(
        read(root, "src/barrel.ts"),
        "import './a';\nimport { used } from './used';\n\nexport { used };\n"
    );
    // Nothing imports the forwarded `a`, so the forward credits nothing and
    // the same run also removes both exports in `a.ts` (#6694), leaving no
    // module syntax until `fix` appends `export {}` (#6706).
    assert_eq!(
        read(root, "src/a.ts"),
        "function a() {}\nfunction x() {}\nexport {}\n"
    );
}

#[test]
fn fix_keeps_an_export_whose_unread_import_it_cannot_remove() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let index = "import { B } from './b'; import { A } from './lib';\n\nconsole.log(B);\n";
    write_project(
        root,
        &[
            ("src/index.ts", index),
            ("src/b.ts", "export const B = 2;\n"),
            ("src/lib.ts", "export const A = 1;\nexport const C = 3;\n"),
        ],
    );

    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let entry = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["type"] == "remove_export" && fix["name"] == "A")
        .expect("an entry for A");
    assert_eq!(entry["skipped"], true, "{entry}");
    assert_eq!(entry["applied"], false, "{entry}");
    assert_eq!(entry["skip_reason"], "kept_import", "{entry}");
    assert!(entry["help"].as_str().is_some_and(|help| !help.is_empty()));
    assert_eq!(envelope["skipped_kept_imports"], 1);
    assert_eq!(
        envelope["skipped"], 0,
        "a kept import is not a reported skip"
    );

    let human = run_fallow_in_root("fix", root, &["--dry-run", "--quiet"]);
    assert!(
        human
            .stderr
            .contains("Would keep export in src/lib.ts:1 `A`"),
        "{}",
        human.stderr
    );

    apply(root);
    assert_eq!(read(root, "src/index.ts"), index);
    assert_eq!(
        read(root, "src/lib.ts"),
        "export const A = 1;\nconst C = 3;\n"
    );
}

/// A barrel imports a binding only to export it again. When the fixer cannot
/// remove the import of the unused export, it keeps the export list and the
/// export in the source file. Without this rule, the kept import names an
/// export that is gone: TypeScript reports TS2459, and Node.js stops at start.
#[test]
fn fix_keeps_an_export_list_whose_import_cannot_go() {
    let index = "import { create, type Options } from './create.ts';\nimport { format, legacyFormat } from './format.ts';\nimport { type Extra } from './extra.ts';\nconst options: Options = { a: 1 };\nconsole.log(format(options.a));\nexport { create };\nexport type { Extra };\n";
    let create = "export interface Options { a: number }\nexport function create(o: Options) { return o; }\n";
    let extra = "export interface Extra { a: number }\n";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            ("src/index.ts", "import './app.ts';\n"),
            ("src/app.ts", index),
            ("src/create.ts", create),
            ("src/extra.ts", extra),
            (
                "src/format.ts",
                "export const format = String;\nexport const legacyFormat = Number;\n",
            ),
        ],
    );

    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_json(&output);
    let kept: Vec<&str> = envelope["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["path"] == "src/app.ts" && fix["skip_reason"] == "kept_import")
        .filter_map(|fix| fix["name"].as_str())
        .collect();
    assert_eq!(kept.len(), 2, "{kept:?}");

    apply(root);
    assert_eq!(
        read(root, "src/app.ts"),
        index.replace("format, legacyFormat", "format")
    );
    assert_eq!(read(root, "src/create.ts"), create);
    assert_eq!(read(root, "src/extra.ts"), extra);
    assert_eq!(
        read(root, "src/format.ts"),
        "export const format = String;\nconst legacyFormat = Number;\n"
    );
}

/// `lib.ts` has a type and a value with one name, and only the type is in use.
/// The check before the write drops the edit of `index.ts`, so the edit of
/// `app.ts` and its value import stay too. The value export must then stay,
/// or Node.js stops with a missing export.
#[test]
fn fix_keeps_a_value_export_when_the_removal_of_its_import_is_dropped() {
    let app = "import { A } from './lib.ts';\nimport type { A as Used } from './lib.ts';\nconst used: Used = 1;\nconsole.log(used);\nexport { A };\nexport type T = 1;\n";
    let lib = "export type A = 1;\nexport const A = 1;\n";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            (
                "src/index.ts",
                "import type { T } from './app.ts';\ndeclare const g: number;\n",
            ),
            ("src/app.ts", app),
            ("src/lib.ts", lib),
        ],
    );

    apply(root);
    let kept_import = read(root, "src/app.ts").contains("import { A }");
    let kept_export = read(root, "src/lib.ts").contains("export const A");
    assert_eq!(kept_import, kept_export, "{}", read(root, "src/lib.ts"));
}
