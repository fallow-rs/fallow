//! A file without a graph node that a keyed module imports, for example a
//! JSON fixture, is in the reach of the plan, so the result cache keys on it.

use super::*;

/// A Vitest project in a temp folder. The test file imports a JSON fixture,
/// the source file imports a JSON table through a `tsconfig` path alias,
/// and the runner config imports a JSON file. No module imports
/// `src/fixtures/unused.json`.
fn data_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let files = [
        (
            "package.json",
            r#"{"name":"data","private":true,"type":"module","devDependencies":{"vitest":"^4.1.0"}}"#,
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@data/*":["./data/*"]}}}"#,
        ),
        (
            "vitest.config.ts",
            "import { defineConfig } from \"vitest/config\";\nimport env from \"./config/env.json\";\n\nexport default defineConfig({ test: { environment: env.name } });\n",
        ),
        ("config/env.json", r#"{"name":"node"}"#),
        (
            "src/math.ts",
            "import table from \"@data/table.json\";\n\nexport const add = (left: number, right: number): number => left + right + table.offset;\n",
        ),
        ("data/table.json", r#"{"offset":0}"#),
        (
            "src/math.test.ts",
            "import { expect, test } from \"vitest\";\nimport { add } from \"./math\";\nimport cases from \"./fixtures/cases.json\" with { type: \"json\" };\n\ntest(\"adds\", () => {\n  expect(add(cases.left, cases.right)).toBe(cases.sum);\n});\n",
        ),
        ("src/fixtures/cases.json", r#"{"left":1,"right":2,"sum":3}"#),
        (
            "src/fixtures/unused.json",
            r#"{"note":"no module imports this file"}"#,
        ),
    ];
    for (path, text) in files {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("create dir");
        std::fs::write(target, text).expect("write");
    }
    let root = dunce::canonicalize(dir.path()).expect("root");
    (dir, root)
}

fn data_plan(root: &Path) -> MutationPlan {
    let session = session(root);
    let request = {
        let base = MutationPlanRequest::new(MutationScope::All);
        MutationPlanRequest {
            flags: base
                .flags
                .with(crate::mutation::MutationPlanRequestFlags::PROBES),
            ..base
        }
    };
    plan_mutations_for_session(&session, &request).expect("plan")
}

#[test]
fn a_json_file_that_a_test_or_a_reached_module_imports_is_in_the_test_reach() {
    let (_dir, root) = data_project();
    let plan = data_plan(&root);
    let reach: Vec<&str> = plan.test_file_reach_paths("src/math.test.ts").collect();
    assert!(
        reach.contains(&"src/fixtures/cases.json"),
        "the test file imports the JSON fixture: {reach:?}"
    );
    assert!(
        reach.contains(&"data/table.json"),
        "a reached module imports the JSON table through a path alias: {reach:?}"
    );
    assert!(
        !plan
            .reach_files
            .contains(&"src/fixtures/unused.json".to_owned()),
        "no module imports the file: {:?}",
        plan.reach_files
    );
}

#[test]
fn a_json_file_that_the_runner_config_imports_is_a_support_file() {
    let (_dir, root) = data_project();
    let plan = data_plan(&root);
    assert!(
        plan.support_files.contains(&"config/env.json".to_owned()),
        "each test loads the config, so the result cache keys on its JSON import: {:?}",
        plan.support_files
    );
    assert!(
        plan.config_support_files
            .contains(&"config/env.json".to_owned()),
        "the runner loads the config JSON in its main process: {:?}",
        plan.config_support_files
    );
    let probes = plan.probes.as_ref().expect("probes");
    assert!(
        !probes.files.contains_key("config/env.json")
            && !probes.files.contains_key("data/table.json"),
        "a JSON file gets no probes: {:?}",
        probes.files.keys().collect::<Vec<_>>()
    );
}

#[test]
fn an_import_of_the_root_manifest_puts_the_manifest_in_the_test_reach() {
    let (_dir, root) = data_project();
    std::fs::write(
        root.join("src/version.ts"),
        "import manifest from \"../package.json\";\n\nexport const version = (fallback: string): string => manifest.version ?? fallback;\n",
    )
    .expect("write");
    std::fs::write(
        root.join("src/version.test.ts"),
        "import { expect, test } from \"vitest\";\nimport { version } from \"./version\";\n\ntest(\"version\", () => {\n  expect(version(\"none\")).toBe(\"none\");\n});\n",
    )
    .expect("write");
    let plan = data_plan(&root);
    let reach: Vec<&str> = plan.test_file_reach_paths("src/version.test.ts").collect();
    assert!(
        reach.contains(&"package.json"),
        "the digest of the test file hashes the full manifest: {reach:?}"
    );
    assert!(plan.imports_root_manifest);
}
