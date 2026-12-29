#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` and the imports that the dead-code report does not show.
//!
//! A hidden unresolved import, an import in an unreachable file and an import
//! through a broken path alias all need the export that they name. Each test
//! also has an export without a reader, which `fix` still removes.

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root};

const UNUSED_FILE_OFF: (&str, &str) =
    (".fallowrc.json", r#"{ "rules": { "unused-file": "off" } }"#);
const FORMAT: (&str, &str) = (
    "src/format.ts",
    "export const pad = 1;\nexport const spare = 2;\nexport const live = 3;\n",
);
/// The closing brace is missing, so no path alias resolves.
const BROKEN_TSCONFIG: (&str, &str) = (
    "tsconfig.json",
    r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } }"#,
);

/// Write the project, and return the preview entries as `name: skip reason`,
/// sorted. The reason of a planned removal is `removed`, and the name of a
/// file skip is its path.
fn preview(files: &[(&str, &str)], args: &[&str]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    preview_in(dir.path(), files, args)
}

fn preview_in(root: &Path, files: &[(&str, &str)], args: &[&str]) -> Vec<String> {
    write_project(root, files);
    let mut all = vec!["--dry-run", "--format", "json", "--quiet"];
    all.extend(args);
    let output = run_fallow_in_root("fix", root, &all);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let mut entries: Vec<String> = parse_json(&output)["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|fix| {
            let name = fix["name"]
                .as_str()
                .or_else(|| fix["path"].as_str())
                .unwrap();
            let reason = fix["skip_reason"].as_str().unwrap_or("removed");
            format!("{name}: {reason}")
        })
        .collect();
    entries.sort();
    entries
}

fn write_project(root: &Path, files: &[(&str, &str)]) {
    let manifest = (
        "package.json",
        r#"{ "name": "hidden-reader", "version": "1.0.0", "type": "module", "main": "src/index.ts" }"#,
    );
    for (path, content) in std::iter::once(&manifest).chain(files) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
}

#[test]
fn fix_keeps_the_exports_of_a_file_whose_unresolved_import_is_hidden() {
    let index = (
        "src/index.ts",
        "import { used } from './a';\nconsole.log(used);\n",
    );
    let broken =
        "import { gone } from './missing';\nexport const used = gone;\nexport const spare = 1;\n";
    let suppressed = format!("// fallow-ignore-next-line unresolved-import\n{broken}");
    let rule_off = (
        ".fallowrc.json",
        r#"{ "rules": { "unresolved-import": "off" } }"#,
    );
    let diff = (
        "change.diff",
        "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -2,0 +3,1 @@\n+export const spare = 1;\n",
    );

    let kept = ["src/a.ts: low_confidence_unresolved_imports"];
    let source = ("src/a.ts", broken);
    assert_eq!(preview(&[index, source], &[]), kept);
    assert_eq!(preview(&[index, source, rule_off], &[]), kept);
    assert_eq!(
        preview(&[index, source, diff], &["--diff-file", "change.diff"]),
        kept
    );
    assert_eq!(
        preview(&[index, ("src/a.ts", &suppressed)], &[]),
        kept,
        "a suppression comment hides the finding, not the import"
    );

    let resolved = [
        index,
        source,
        diff,
        rule_off,
        ("src/missing.ts", "export const gone = 1;\n"),
    ];
    assert_eq!(
        preview(&resolved, &["--diff-file", "change.diff"]),
        ["spare: removed"]
    );
}

#[test]
fn fix_keeps_only_the_export_that_an_unreachable_file_reads() {
    let index = ("src/index.ts", "console.log(1);\n");
    let format = (
        "src/format.ts",
        "export const pad = 1;\nexport const spare = 2;\n",
    );
    let barrel = ("src/barrel.ts", "export * from './format';\n");
    let own_barrel = format!(
        "import {{ pad as own }} from './barrel';\n{}console.log(own);\n",
        format.1
    );
    assert_eq!(
        preview(
            &[
                index,
                barrel,
                UNUSED_FILE_OFF,
                ("src/format.ts", &own_barrel)
            ],
            &[]
        ),
        ["pad: kept_import", "spare: removed"]
    );
    for reader in [
        "import * as ns from './format';\nconsole.log(ns.pad);\n",
        "const ns = await import('./format');\nconsole.log(ns.pad);\nexport {};\n",
        "const ns = require('./format');\nconsole.log(ns.pad);\n",
        "import { pad } from './format';\nconsole.log(pad);\n",
        "import { pad } from './barrel';\nconsole.log(pad);\n",
    ] {
        let files = [index, format, barrel, ("src/reader.ts", reader)];
        let expected = ["pad: kept_import", "spare: removed"];
        let mut with_config = files.to_vec();
        with_config.push(UNUSED_FILE_OFF);
        assert_eq!(preview(&with_config, &[]), expected, "{reader}");
        assert_eq!(preview(&files, &["--show-cascade"]), expected, "{reader}");
    }
}

#[test]
fn fix_names_the_unreachable_reader_and_writes_the_other_removals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_project(
        root,
        &[
            UNUSED_FILE_OFF,
            ("src/index.ts", "console.log(1);\n"),
            (
                "src/format.ts",
                "export const pad = 1;\nexport const spare = 2;\n",
            ),
            (
                "src/reader.ts",
                "import { pad } from './format';\nconsole.log(pad);\n",
            ),
        ],
    );

    let human = run_fallow_in_root("fix", root, &["--dry-run", "--quiet"]);
    assert!(
        human.stderr.contains(
            "Would keep export in src/format.ts:1 `pad`: the unreachable file src/reader.ts imports it"
        ),
        "{}",
        human.stderr
    );
    let applied = crate::common::apply_fix_plan(root, &["--format", "json", "--quiet"]);
    assert_eq!(applied.code, 0, "{}", applied.stderr);
    assert_eq!(
        std::fs::read_to_string(root.join("src/format.ts")).unwrap(),
        "export const pad = 1;\nconst spare = 2;\n"
    );
}

#[test]
fn fix_keeps_an_export_that_an_unresolved_path_alias_can_name() {
    let live = "import { live } from './format';\nconsole.log(live);\n";
    let kept = ["pad: kept_import", "spare: removed"];
    let rule_off = (
        ".fallowrc.json",
        r#"{ "rules": { "unresolved-import": "off" } }"#,
    );
    let ignored = (
        ".fallowrc.json",
        r#"{ "ignoreUnresolvedImports": ["@/**"] }"#,
    );
    let barrel = ("src/lib/index.ts", "export * from '../format';\n");
    for (import, expected) in [
        ("import { pad } from '@/format';", &kept[..]),
        ("import { pad } from '@/lib';", &kept),
        ("import { pad } from '$lib/format';", &kept),
        ("import { pad } from '@/format.js#part';", &kept),
        ("const { pad } = await import('@/format');", &kept),
        // This alias has the form of a package name.
        ("import { pad } from '@app/format';", &kept),
        (
            "import * as ns from '@/format';",
            &["pad: kept_import", "spare: kept_import"],
        ),
        ("import '@/format';", &["pad: removed", "spare: removed"]),
        (
            "import { pad } from '@/other';",
            &["pad: removed", "spare: removed"],
        ),
    ] {
        let index = format!("{import}\n{live}");
        let files = [BROKEN_TSCONFIG, FORMAT, barrel, ("src/index.ts", &index)];
        assert_eq!(preview(&files, &[]), expected, "{import}");
        for config in [rule_off, ignored] {
            let mut files = files.to_vec();
            files.push(config);
            assert_eq!(preview(&files, &[]), expected, "{import} {}", config.1);
        }
    }
}

/// `@/lib/*` can map to `src/shared/*`. The module at `src/lib/format.ts` does
/// not export the name that the code reads, so it is not the target.
#[test]
fn fix_does_not_mistake_an_unrelated_module_for_the_target_of_an_alias() {
    let shared = ("src/shared/format.ts", FORMAT.1);
    let unrelated = ("src/lib/format.ts", "export const obsolete = 1;\n");
    let load = "import './shared/format';\nimport './lib/format';\n";
    let named = [
        "live: removed",
        "obsolete: removed",
        "pad: kept_import",
        "spare: removed",
    ];
    // A function above the call can pass the full namespace on, and each of the
    // two modules can be the target.
    let namespace = [
        "live: kept_import",
        "obsolete: kept_import",
        "pad: kept_import",
        "spare: kept_import",
    ];
    for (import, expected) in [
        (
            "import { pad } from '@/lib/format';\nconsole.log(pad);\n",
            named,
        ),
        (
            "import * as ns from '@/lib/format';\nconsole.log(ns.pad);\n",
            named,
        ),
        (
            "const ns = await import('@/lib/format');\nconsole.log(ns.pad);\n",
            namespace,
        ),
        // Neither module exports the optional `default`.
        (
            "const ns = await import('@/lib/format');\nconsole.log((ns.default ?? ns).pad);\n",
            namespace,
        ),
    ] {
        let index = format!("{import}{load}");
        let files = [BROKEN_TSCONFIG, shared, unrelated, ("src/index.ts", &index)];
        assert_eq!(preview(&files, &[]), expected, "{import}");
    }
}

/// An import condition or an alias can add a suffix to the file name, and a
/// static import cannot read a module that lacks the name.
#[test]
fn fix_keeps_the_export_of_a_file_variant_that_an_alias_can_name() {
    let index = (
        "src/index.ts",
        "import { apiUrl } from '#app/config';\nimport './config.production';\nimport './other/config';\nconsole.log(apiUrl);\n",
    );
    let files = [
        index,
        (
            "src/config.production.ts",
            "export const apiUrl = 'a';\nexport const spare = 1;\n",
        ),
        ("src/other/config.ts", "export const obsolete = 1;\n"),
    ];
    assert_eq!(
        preview(&files, &[]),
        ["apiUrl: kept_import", "obsolete: removed", "spare: removed"]
    );
}
