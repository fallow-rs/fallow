//! Re-export and module-graph crediting: issues #6691 to #6695.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat};
use fallow_core::results::AnalysisResults;

/// Write `files` into a temporary project and analyze it with
/// `src/index.ts` as the entry point.
fn analyze(files: &[(&str, &str)]) -> (tempfile::TempDir, AnalysisResults) {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    for (path, source) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("file has a parent")).expect("create dir");
        std::fs::write(path, source).expect("write file");
    }
    let config = FallowConfig {
        entry: vec!["src/index.ts".to_string()],
        ..Default::default()
    }
    .resolve(root.to_path_buf(), OutputFormat::Human, 4, true, true, None);
    let results = crate::run(&config).expect("analysis succeeds");
    (temp, results)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The unused exports and unused types, as sorted `path:name` strings.
fn unused_exports(root: &Path, results: &AnalysisResults) -> Vec<String> {
    let pair = |export: &fallow_core::results::UnusedExport| {
        format!("{}:{}", relative(root, &export.path), export.export_name)
    };
    let mut found: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| pair(&finding.export))
        .chain(
            results
                .unused_types
                .iter()
                .map(|finding| pair(&finding.export)),
        )
        .collect();
    found.sort();
    found
}

fn unused_files(root: &Path, results: &AnalysisResults) -> Vec<String> {
    let mut found: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| relative(root, &finding.file.path))
        .collect();
    found.sort();
    found
}

#[test]
fn named_re_export_behind_a_star_barrel_is_credited() {
    let (temp, results) = analyze(&[
        (
            "src/index.ts",
            concat!(
                "import { Button, type Props, ns } from './ui';\n",
                "Button();\n",
                "export const props: Props = {};\n",
                "console.log(ns.leafValue);\n",
            ),
        ),
        (
            "src/ui.ts",
            "export { Button, ns } from './components';\nexport type { Props } from './components';\n",
        ),
        ("src/components/index.ts", "export * from './button';\n"),
        (
            "src/components/button/index.ts",
            concat!(
                "export { Button, Other } from './Button';\n",
                "export type { Props } from './Button';\n",
                "export * as ns from './leaf';\n",
                "export * as unusedNs from './leaf';\n",
            ),
        ),
        (
            "src/components/button/Button.ts",
            "export function Button() {}\nexport function Other() {}\nexport type Props = {};\n",
        ),
        (
            "src/components/button/leaf.ts",
            "export const leafValue = 1;\n",
        ),
    ]);

    // `Other` and `unusedNs` are the controls: the same barrel line shapes
    // without a consumer stay reported.
    assert_eq!(
        unused_exports(temp.path(), &results),
        [
            "src/components/button/Button.ts:Other",
            "src/components/button/index.ts:Other",
            "src/components/button/index.ts:unusedNs",
        ]
    );
}

#[test]
fn whole_namespace_use_credits_a_nested_namespace_behind_a_named_re_export() {
    let (temp, results) = analyze(&[
        (
            "src/index.ts",
            concat!(
                "import { whole, partial } from './barrel';\n",
                "console.log(whole);\n",
                "console.log(partial.deep.read);\n",
            ),
        ),
        (
            "src/barrel.ts",
            "export * as whole from './whole';\nexport * as partial from './partial';\n",
        ),
        (
            "src/whole.ts",
            "export { deep as alias } from './whole-ns';\n",
        ),
        (
            "src/whole-ns.ts",
            "export * as deep from './whole-target';\n",
        ),
        (
            "src/whole-target.ts",
            "export const a = 1;\nexport default 2;\n",
        ),
        ("src/partial.ts", "export { deep } from './partial-ns';\n"),
        (
            "src/partial-ns.ts",
            "export * as deep from './partial-target';\n",
        ),
        (
            "src/partial-target.ts",
            "export const read = 1;\nexport const unread = 2;\n",
        ),
    ]);

    // `partial` is the control: a member read credits only that member.
    assert_eq!(
        unused_exports(temp.path(), &results),
        ["src/partial-target.ts:unread"]
    );
}

#[test]
fn unreferenced_barrel_is_an_unused_file_for_every_re_export_syntax() {
    let (temp, results) = analyze(&[
        (
            "src/index.ts",
            "import value, { z, type T } from './source';\nexport const used: T = z + value;\nexport * from './used-barrel';\n",
        ),
        (
            "src/source.ts",
            "export const z = 1;\nexport default 1;\nexport type T = number;\n",
        ),
        ("src/used-barrel.ts", "export * from './source';\n"),
        ("src/star.ts", "export * from './source';\n"),
        ("src/type-star.ts", "export type * from './source';\n"),
        ("src/named.ts", "export { z } from './source';\n"),
        ("src/namespace.ts", "export * as ns from './source';\n"),
        (
            "src/import-export.ts",
            "import { z } from './source';\nexport { z };\n",
        ),
    ]);

    // `used-barrel.ts` is the control: a barrel that the entry point
    // re-exports is not reported.
    assert_eq!(
        unused_files(temp.path(), &results),
        [
            "src/import-export.ts",
            "src/named.ts",
            "src/namespace.ts",
            "src/star.ts",
            "src/type-star.ts",
        ]
    );
}

#[test]
fn import_then_export_credits_the_source_like_export_from() {
    let (temp, results) = analyze(&[
        (
            "src/index.ts",
            concat!(
                "import { pub, consumed } from './split';\n",
                "import { direct } from './direct';\n",
                "import { starConsumed } from './star-split';\n",
                "console.log(pub, consumed, direct, starConsumed);\n",
            ),
        ),
        (
            "src/leaf.ts",
            concat!(
                "export const forwarded = 1;\n",
                "export const consumed = 2;\n",
                "export const local = 3;\n",
                "export default 4;\n",
                "export type T = string;\n",
            ),
        ),
        (
            "src/split.ts",
            concat!(
                "import fallback, { forwarded, consumed, local, type T } from './leaf';\n",
                "export const pub = local;\n",
                "export { forwarded, consumed, local, fallback };\n",
                "export type { T };\n",
            ),
        ),
        (
            "src/direct-leaf.ts",
            "export const forwarded = 1;\nexport const direct = 2;\n",
        ),
        (
            "src/direct.ts",
            "export { forwarded, direct } from './direct-leaf';\n",
        ),
        (
            "src/star-leaf.ts",
            "export const starForwarded = 1;\nexport const starConsumed = 2;\n",
        ),
        ("src/star-barrel.ts", "export * from './star-leaf';\n"),
        (
            "src/star-split.ts",
            concat!(
                "import { starForwarded, starConsumed } from './star-barrel';\n",
                "export { starForwarded, starConsumed };\n",
            ),
        ),
    ]);

    // `consumed` reaches a consumer through the re-export, and `local` is
    // read inside `split.ts`, so `leaf.ts` keeps both. `direct.ts` shows the
    // findings of the `export { x } from` spelling. `star-split.ts` imports
    // through an `export *` barrel, which must not change the result.
    assert_eq!(
        unused_exports(temp.path(), &results),
        [
            "src/direct-leaf.ts:forwarded",
            "src/direct.ts:forwarded",
            "src/leaf.ts:T",
            "src/leaf.ts:default",
            "src/leaf.ts:forwarded",
            "src/split.ts:T",
            "src/split.ts:fallback",
            "src/split.ts:forwarded",
            "src/split.ts:local",
            "src/star-leaf.ts:starForwarded",
            "src/star-split.ts:starForwarded",
        ]
    );
}

#[test]
fn empty_export_from_loads_its_source() {
    let (temp, results) = analyze(&[
        ("src/index.ts", "export {} from './loaded';\n"),
        ("src/loaded.ts", "console.log('side effect');\n"),
        ("src/orphan.ts", "console.log('never loaded');\n"),
    ]);

    assert_eq!(unused_files(temp.path(), &results), ["src/orphan.ts"]);
}

/// The files of a namespace that contains itself: `m0` exports the namespace
/// of `m2` as `own`, `m2` re-exports `m0` with a star, and `m0` reads `own`
/// back through `m1`.
fn self_containing_namespace(read_in_m0: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "src/index.ts",
            "import * as m2 from './m2';\nconsole.log(m2.m2Value);\n".to_string(),
        ),
        (
            "src/m0.ts",
            format!(
                "import * as m1 from './m1';\nconsole.log({read_in_m0});\nexport * as own from './m2';\nexport const m0Value = 1;\n"
            ),
        ),
        ("src/m1.ts", "export { own } from './m2';\n".to_string()),
        (
            "src/m2.ts",
            "export * from './m0';\nexport const m2Value = 2;\n".to_string(),
        ),
    ]
}

#[test]
fn namespace_barrel_reads_its_own_namespace_through_another_barrel() {
    let analyze_with = |read_in_m0: &str| {
        let files = self_containing_namespace(read_in_m0);
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, source)| (*path, source.as_str()))
            .collect();
        let (temp, results) = analyze(&files);
        unused_exports(temp.path(), &results)
    };

    assert_eq!(analyze_with("m1.own"), Vec::<String>::new());
    // The control: a read of one member leaves the other exports unused.
    assert_eq!(analyze_with("m1.own.m2Value"), ["src/m0.ts:m0Value"]);
}

/// A module mock in a test makes the graph track the path of each
/// reference. A used forward adds the import of the forwarding file as a reference, and that
/// reference needs a path like every other one (issue #6694).
#[test]
fn used_import_then_export_forward_has_a_reference_path() {
    let (temp, results) = analyze(&[
        (
            "package.json",
            r#"{"name":"forward-probe","devDependencies":{"vitest":"1.0.0"}}"#,
        ),
        (
            "src/index.ts",
            "import { used } from './split';\nconsole.log(used);\n",
        ),
        (
            "src/leaf.ts",
            "export const used = 1;\nexport const testOnly = 2;\n",
        ),
        (
            "src/split.ts",
            "import { used, testOnly } from './leaf';\nexport { used, testOnly };\n",
        ),
        (
            "src/split.test.ts",
            concat!(
                "import { vi } from 'vitest';\n",
                "import { testOnly } from './split';\n",
                "import { mocked } from './mocked';\n",
                "vi.mock('./mocked', () => ({ mocked: 2 }));\n",
                "console.log(testOnly, mocked);\n",
            ),
        ),
        ("src/mocked.ts", "export const mocked = 1;\n"),
    ]);

    assert_eq!(unused_exports(temp.path(), &results), [] as [&str; 0]);
}
