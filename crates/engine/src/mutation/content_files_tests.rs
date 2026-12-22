//! The plan lists each reached file that keeps its content in a `code` key.

use super::*;

/// The content files of a project whose test file has the text `importer`
/// after its import of the mutated `src/math.ts`.
fn content_files_with(importer: &str, extra: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let test = format!(
        "import {{ expect, test }} from \"vitest\";\nimport {{ add }} from \"./math\";\n{importer}\n\ntest(\"adds\", () => {{\n  expect(add(1, 2)).toBe(3);\n}});\n"
    );
    let files = [
        (
            "package.json",
            r#"{"name":"content","private":true,"type":"module","devDependencies":{"vitest":"^4.1.0"}}"#,
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["./src/*"]}}}"#,
        ),
        (
            "src/math.ts",
            "export const add = (left: number, right: number): number => left + right;\n",
        ),
        ("src/dir/text.ts", "export const text = 1;\n"),
        ("src/dir/table.json", "{}"),
        ("src/math.test.ts", test.as_str()),
    ];
    for (path, text) in files.into_iter().chain(extra.iter().copied()) {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("create dir");
        std::fs::write(target, text).expect("write");
    }
    let root = dunce::canonicalize(dir.path()).expect("root");
    let base = MutationPlanRequest::new(MutationScope::All);
    let request = MutationPlanRequest {
        flags: base.flags.with(MutationPlanRequestFlags::CONTENT_FILES),
        ..base
    };
    plan_mutations_for_session(&session(&root), &request)
        .expect("plan")
        .content_files
}

#[test]
fn a_file_that_an_importer_can_read_as_content_is_a_content_file() {
    const TEST: &str = "src/math.test.ts";
    const TEXT: &str = "src/dir/text.ts";
    let mut wrong = Vec::new();
    for (importer, listed) in [
        (r#"import { text } from "./dir/text";"#, false),
        (r#"export { text } from "./dir/text";"#, false),
        (r#"export * from "./dir/text";"#, false),
        (r#"export * from "./dir/text?raw";"#, true),
        (r#"const text = await import("./dir/text");"#, false),
        (r#"const { text } = await import("./dir/text");"#, false),
        (r#"const { text } = require("./dir/text");"#, false),
        (
            r#"import { vi } from "vitest"; vi.mock("./dir/text");"#,
            false,
        ),
        (
            r#"import { text } from "./dir/text"; import table from "./dir/table.json" with { type: "json" };"#,
            false,
        ),
        (r#"import raw from "./dir/text.ts?raw";"#, true),
        (
            r#"import { text } from "./dir/text"; import raw from "./dir/text.ts?raw";"#,
            true,
        ),
        (r#"import raw from "@/dir/text.ts?inline";"#, true),
        (
            r#"export { default as raw } from "./dir/text.ts?raw";"#,
            true,
        ),
        (r#"const raw = await import("./dir/text.ts?raw");"#, true),
        ("const raw = await import(`./dir/text.ts?raw`);", true),
        (r#"const raw = require("./dir/text.ts?raw");"#, true),
        (r#"import raw from "raw-loader!./dir/text.ts";"#, true),
        (
            r#"const raw = import.meta.glob("./dir/*.ts", { query: "?raw", eager: true });"#,
            true,
        ),
        (
            r#"import raw from "./dir/text.ts" with { type: "text" };"#,
            true,
        ),
        (
            r#"const raw = await import("./dir/text.ts", { with: { type: "text" } });"#,
            true,
        ),
        (
            r#"const url = new URL("./dir/text.ts", import.meta.url);"#,
            true,
        ),
        (r#"const path = require.resolve("./dir/text.ts");"#, true),
        (
            r#"import { join } from "node:path"; const path = join(__dirname, "dir", "text.ts");"#,
            true,
        ),
    ] {
        let files = content_files_with(importer, &[]);
        let expected: Vec<&str> = if listed { vec![TEXT, TEST] } else { vec![TEST] };
        if files != expected {
            wrong.push((importer, files));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `src/other.test.ts` reaches no mutated file, so it is not a test file of
/// the plan. `src/unused.test.ts` is not in the reach.
#[test]
fn an_imported_test_file_outside_the_plan_is_a_content_file() {
    const OTHER: &str =
        "import { test } from \"vitest\";\n\nexport const sum = 3;\n\ntest(\"other\", () => {});\n";
    let files = content_files_with(
        r#"import { sum } from "./other.test";"#,
        &[("src/other.test.ts", OTHER), ("src/unused.test.ts", OTHER)],
    );
    assert_eq!(files, ["src/math.test.ts", "src/other.test.ts"]);
}
