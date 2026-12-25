use std::path::Path;

use super::{MutantDisposition, MutationPlan, MutationPlanRequest, MutationScope, session};
use crate::mutation::plan_mutations_for_session;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
    std::fs::write(path, content).expect("write file");
}

fn plan(root: &Path) -> MutationPlan {
    plan_mutations_for_session(
        &session(root),
        &MutationPlanRequest::new(MutationScope::All),
    )
    .expect("plan")
}

fn static_tests<'a>(plan: &'a MutationPlan, file: &str) -> &'a [String] {
    &plan
        .files
        .iter()
        .find(|planned| planned.path == file)
        .unwrap_or_else(|| panic!("{file} is planned"))
        .static_test_files
}

/// A project whose only test runs `src/a.ts` in a `bun -e` child. The test
/// file names the source file only in the script string of the child.
fn child_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"child","private":true,"type":"module","exports":"./src/index.ts","scripts":{"test":"bun test"},"devDependencies":{"@types/bun":"1.4.3"}}"#,
    );
    write(
        root,
        "src/index.ts",
        "export { inRange } from \"./a\";\nexport { twice } from \"./b\";\n",
    );
    write(
        root,
        "src/a.ts",
        "import { low } from \"./b\";\nexport function inRange(n: number): boolean {\n  return n > low && n < 10;\n}\n",
    );
    write(
        root,
        "src/b.ts",
        "export const low = 0;\nexport function twice(n: number): number {\n  return n * 2;\n}\n",
    );
    write(
        root,
        "test/cli.test.ts",
        "import { expect, test } from \"bun:test\";\n\
         const script = 'import { inRange } from \"./src/a\"; console.log(inRange(5));';\n\
         test(\"runs in a child\", () => {\n\
           const out = Bun.spawnSync([process.execPath, \"-e\", script]).stdout.toString();\n\
           expect(out.trim()).toBe(\"true\");\n\
         });\n",
    );
}

/// A test file that loads a source file only in a child process is a static
/// test file of it and of each file that it imports (#6028).
#[test]
fn a_test_that_names_a_source_file_in_a_child_script_is_a_static_test_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    child_project(&root);

    let plan = plan(&root);

    assert_eq!(static_tests(&plan, "src/a.ts"), ["test/cli.test.ts"]);
    assert_eq!(static_tests(&plan, "src/b.ts"), ["test/cli.test.ts"]);
    assert_eq!(plan.test_files, ["test/cli.test.ts"]);
    assert!(
        plan.mutants
            .iter()
            .filter(|mutant| mutant.file == "src/a.ts")
            .any(|mutant| mutant.disposition == MutantDisposition::Planned),
        "a mutant of src/a.ts is planned"
    );
    let reach: Vec<&str> = plan.test_file_reach["test/cli.test.ts"]
        .iter()
        .map(|&index| plan.reach_files[index as usize].as_str())
        .collect();
    assert!(
        reach.contains(&"src/a.ts") && reach.contains(&"src/b.ts"),
        "the result cache keys on the files of the child: {reach:?}"
    );
}

/// A path in a string resolves against the directory of the test file and
/// against each directory above it, with the source extensions of a module
/// specifier. A `.js` path also finds the `.ts` file.
#[test]
fn a_child_path_resolves_from_each_directory_above_the_test_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write(
        &root,
        "package.json",
        r#"{"name":"cli","private":true,"type":"module","exports":"./src/index.ts","bin":{"cli":"./src/cli/main.ts"},"scripts":{"test":"vitest run"},"devDependencies":{"vitest":"3.2.4"}}"#,
    );
    write(&root, "src/index.ts", "export { near } from \"./near\";\n");
    write(
        &root,
        "src/cli/main.ts",
        "export function main(n: number): number {\n  return n + 1;\n}\n",
    );
    write(
        &root,
        "src/near.ts",
        "export function near(n: number): number {\n  return n - 1;\n}\n",
    );
    write(
        &root,
        "src/cli/main.test.ts",
        "import { execFileSync } from \"node:child_process\";\n\
         import { expect, test } from \"vitest\";\n\
         test(\"cli\", () => {\n\
           expect(execFileSync(\"node\", [\"src/cli/main.js\"]).toString()).toBe(\"\");\n\
           expect(execFileSync(\"node\", [`${__dirname}/../near`]).toString()).toBe(\"\");\n\
         });\n",
    );

    let plan = plan(&root);

    assert_eq!(
        static_tests(&plan, "src/cli/main.ts"),
        ["src/cli/main.test.ts"]
    );
    assert_eq!(static_tests(&plan, "src/near.ts"), ["src/cli/main.test.ts"]);
}

/// A child path counts when the test process imports only the types of the
/// module or replaces it with `vi.mock`, because the child loads the real
/// module. Each directory that resolves the path counts, and a type-only
/// import of the named module gives no coverage.
#[test]
fn a_child_root_ignores_the_parent_imports_and_follows_runtime_edges() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write(
        &root,
        "package.json",
        r#"{"name":"cli","private":true,"type":"module","exports":["./src/cli.ts","./src/mocked.ts","./src/types-only.ts","./tools/src/cli.ts"],"scripts":{"test":"vitest run"},"devDependencies":{"vitest":"3.2.4"}}"#,
    );
    write(
        &root,
        "src/cli.ts",
        "import type { T } from \"./types-only\";\nimport { low } from \"./used\";\nexport function main(n: T): boolean {\n  return n > low;\n}\n",
    );
    write(&root, "src/used.ts", "export const low = 1 + 1;\n");
    write(
        &root,
        "src/types-only.ts",
        "export type T = number;\nexport function shift(n: number): number {\n  return n - 5;\n}\n",
    );
    write(
        &root,
        "src/mocked.ts",
        "export function flag(n: number): boolean {\n  return n > 0;\n}\n",
    );
    write(
        &root,
        "tools/src/cli.ts",
        "export function other(n: number): number {\n  return n * 3;\n}\n",
    );
    write(
        &root,
        "tools/runner.test.ts",
        "import { spawnSync } from \"node:child_process\";\n\
         import { test, vi } from \"vitest\";\n\
         import type { T } from \"../src/cli\";\n\
         vi.mock(\"../src/mocked\", () => ({ flag: () => true }));\n\
         test(\"cli\", () => {\n\
           const n: T = 1;\n\
           spawnSync(\"node\", [\"src/cli.ts\", \"src/mocked.ts\", String(n)]);\n\
         });\n",
    );

    let plan = plan(&root);

    for file in [
        "src/cli.ts",
        "src/used.ts",
        "src/mocked.ts",
        "tools/src/cli.ts",
    ] {
        assert_eq!(
            static_tests(&plan, file),
            ["tools/runner.test.ts"],
            "{file}"
        );
    }
    assert!(
        plan.mutants
            .iter()
            .filter(|mutant| mutant.file == "src/types-only.ts")
            .all(|mutant| mutant.disposition != MutantDisposition::Planned),
        "a type-only import of the child root gives no coverage"
    );
}

/// A Vitest project with one unit test of `src/sum.ts` and with Playwright
/// and Cypress as the end-to-end runners.
fn end_to_end_project(root: &Path) {
    write(
        root,
        "package.json",
        r#"{"name":"e2e","private":true,"type":"module","exports":"./src/sum.ts","scripts":{"test":"vitest run"},"devDependencies":{"vitest":"5.1.2","@playwright/test":"1.57.0","cypress":"15.0.0"}}"#,
    );
    write(
        root,
        "vitest.config.ts",
        "import { defineConfig } from \"vitest/config\";\nexport default defineConfig({ test: { include: [\"{src,e2e}/**/*.test.ts\"] } });\n",
    );
    write(
        root,
        "playwright.config.ts",
        "import { defineConfig } from \"@playwright/test\";\nexport default defineConfig({ projects: [{ name: \"a\", testDir: \"./e2e\" }, { name: \"b\", testDir: \"./ui\" }] });\n",
    );
    write(
        root,
        "src/sum.ts",
        "export const sum = (a: number, b: number): number => a + b;\n",
    );
    write(
        root,
        "src/sum.test.ts",
        "import { expect, test } from \"vitest\";\nimport { sum } from \"./sum\";\ntest(\"adds\", () => { expect(sum(1, 2)).toBe(3); });\n",
    );
}

/// The test files of the plan of [`end_to_end_project`] with `files` added.
fn end_to_end_plan(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    end_to_end_project(&root);
    for (path, text) in files {
        write(&root, path, text);
    }
    plan(&root).test_files
}

/// The body of a test that names the source file.
const RUN: &str = "test(\"a\", () => { run(\"src/sum.ts\"); });\n";

/// No unit test runner runs a spec of an end-to-end runner, so such a spec is
/// no static test file, also when it names or imports the source file (#7197).
#[test]
fn an_end_to_end_spec_is_not_a_static_test_file() {
    let direct = "import { test } from \"@playwright/test\";\n";
    let cases = [
        (
            "e2e/comment.spec.ts",
            format!("{direct}// src/sum.ts\ntest(\"a\", () => {{}});\n"),
        ),
        ("e2e/string.spec.ts", format!("{direct}{RUN}")),
        (
            "e2e/import.spec.ts",
            format!(
                "{direct}import {{ sum }} from \"../src/sum\";\ntest(\"a\", () => {{ sum(1, 2); }});\n"
            ),
        ),
        ("e2e/shared.test.ts", format!("{direct}{RUN}")),
        (
            "e2e/type.spec.ts",
            format!("import type {{ Mock }} from \"vitest\";\n{direct}{RUN}"),
        ),
        (
            "e2e/inline-type.spec.ts",
            format!("import {{ type Mock }} from \"vitest\";\n{direct}{RUN}"),
        ),
        (
            "e2e/namespace.spec.ts",
            format!("import * as pw from \"@playwright/test\";\npw.{RUN}"),
        ),
        (
            "e2e/describe.spec.ts",
            format!("{direct}const {{ describe }} = test;\ndescribe(\"b\", () => {{ {RUN} }});\n"),
        ),
        (
            "ui/re-export.spec.ts",
            format!("import {{ test }} from \"./re-export\";\n{RUN}"),
        ),
        (
            "ui/star.spec.ts",
            format!("import {{ test }} from \"./star\";\n{RUN}"),
        ),
        (
            "ui/extended.spec.ts",
            format!("import {{ test }} from \"./extended\";\n{RUN}"),
        ),
        (
            "ui/default.spec.ts",
            format!("import test from \"./default\";\n{RUN}"),
        ),
        (
            "e2e/pages/home.ts",
            "export const source = \"src/sum.ts\";\n".to_owned(),
        ),
        (
            "src/sum.cy.ts",
            "it(\"a\", () => { cy.exec(\"node src/sum.ts\"); });\n".to_owned(),
        ),
    ];
    for (spec, text) in cases {
        let files = end_to_end_plan(&[
            (
                "ui/re-export.ts",
                "export { expect, test } from \"@playwright/test\";\n",
            ),
            ("ui/star.ts", "export * from \"./extended\";\n"),
            (
                "ui/extended.ts",
                "import { test as base } from \"./re-export\";\nexport const test = base.extend({}).extend({});\n",
            ),
            (
                "ui/default.ts",
                "import { test } from \"./extended\";\nexport default test;\n",
            ),
            (spec, &text),
        ]);
        assert_eq!(files, ["src/sum.test.ts"], "{spec}");
    }
}

/// The Playwright patterns also select the tests of other runners. A wrong
/// removal gives a false survivor without a message, so a test stays unless
/// its code proves that an end-to-end runner gives its test function.
#[test]
fn a_unit_test_that_a_playwright_pattern_matches_stays_a_static_test_file() {
    let cases = [
        ("a global", String::new()),
        ("an import", "import { test } from \"vitest\";\nimport { chromium } from \"@playwright/test\";\n".to_owned()),
        ("a require call", "const { test } = require(\"node:test\");\n".to_owned()),
        ("a Vitest helper", "import { test } from \"./vitest-helper\";\n".to_owned()),
        ("a Node helper", "import { test } from \"./node-helper\";\n".to_owned()),
        ("a Bun helper", "import { test } from \"./bun-helper\";\n".to_owned()),
        ("an unknown package", "import { test } from \"@acme/testing\";\n".to_owned()),
        ("a mixed helper", "import { test } from \"./mixed-helper\";\n".to_owned()),
        (
            "two test functions",
            "import { test as base } from \"@playwright/test\";\nimport { test } from \"./vitest-helper\";\nbase.extend({});\n"
                .to_owned(),
        ),
        (
            "a shadowed name",
            "import { test as base } from \"@playwright/test\";\nexport const scoped = (base: () => void) => base();\n"
                .to_owned(),
        ),
    ];
    for path in ["e2e/cli.test.ts", "ui/cli.test.ts"] {
        for (name, header) in &cases {
            let helpers = [
                ("vitest-helper.ts", "export { test } from \"vitest\";\n"),
                ("node-helper.ts", "export { test } from \"node:test\";\n"),
                ("bun-helper.ts", "import { test } from \"bun:test\";\nexport { test };\n"),
                (
                    "mixed-helper.ts",
                    "import { test as base } from \"@playwright/test\";\nimport { test as unit } from \"vitest\";\nexport const test = process.env.VITEST ? unit : base;\n",
                ),
            ]
            .map(|(file, text)| (format!("{}/{file}", &path[..path.find('/').unwrap_or(0)]), text));
            let spec = format!("{header}{RUN}");
            let mut project: Vec<(&str, &str)> = helpers
                .iter()
                .map(|(file, text)| (file.as_str(), *text))
                .collect();
            project.push((path, &spec));

            assert_eq!(
                end_to_end_plan(&project),
                {
                    let mut expected = vec![path, "src/sum.test.ts"];
                    expected.sort_unstable();
                    expected
                },
                "{name} in {path}"
            );
        }
    }
}

/// A child process loads no path of a comment, so only the paths of the code
/// are child roots. Comment markers in a string are code (#7197).
#[test]
fn a_path_in_a_comment_is_not_a_child_root() {
    let cases = [
        ("// see: src/sum.ts\n", false),
        ("/** Covers `src/sum.ts`. */\n", false),
        ("/* é */ // src/sum.ts\n", false),
        ("run(`node ${/* src/sum.ts */ flag}`);\n", false),
        ("run(\"src/sum.ts\"); // see: src/sum.ts\n", true),
        ("run(\"// src/sum.ts\");\n", true),
        ("run(`${flag} /* src/sum.ts */`);\n", true),
        ("// vi.mock(\"./src/sum\")\nrun(\"./src/sum\");\n", true),
    ];
    for (code, is_root) in cases {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        end_to_end_project(&root);
        write(
            &root,
            "src/cli.test.ts",
            &format!("import {{ test }} from \"vitest\";\n{code}test(\"cli\", () => {{}});\n"),
        );

        let expected: &[&str] = if is_root {
            &["src/cli.test.ts", "src/sum.test.ts"]
        } else {
            &["src/sum.test.ts"]
        };
        assert_eq!(plan(&root).test_files, expected, "{code}");
    }
}

/// The hashbang line of a test and the comments and markup of a component
/// test are no code that starts a child. The parser stops at a fatal syntax
/// error, but the comments before it are known.
#[test]
fn a_path_outside_the_script_code_is_not_a_child_root() {
    let cases = [
        (
            "src/cli.test.ts",
            "#!/usr/bin/env -S node src/sum.ts\n",
            false,
        ),
        ("src/cli.test.ts", "// src/sum.ts\nconst x = ;\n", false),
        (
            "src/cli.test.vue",
            "<!-- src/sum.ts -->\n<template>src/sum.ts</template>\n<script>/* src/sum.ts */</script>\n",
            false,
        ),
        (
            "src/cli.test.svelte",
            "<!-- src/sum.ts -->\n<script>// src/sum.ts\n</script>\n",
            false,
        ),
        (
            "src/cli.test.vue",
            "<script setup>run(\"src/sum.ts\");</script>\n",
            true,
        ),
    ];
    for (path, text, is_root) in cases {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        end_to_end_project(&root);
        write(
            &root,
            "vitest.config.ts",
            "export default { test: { include: [\"src/**/*.test.*\"] } };\n",
        );
        write(&root, path, text);

        let mut expected = vec!["src/sum.test.ts"];
        if is_root {
            expected.insert(0, path);
        }
        assert_eq!(plan(&root).test_files, expected, "{path}: {text}");
    }
}
