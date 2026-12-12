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
