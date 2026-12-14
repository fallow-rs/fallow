use std::path::Path;

use super::*;

fn resolve_vite_config(source: &str) -> PluginResult {
    VitestPlugin.resolve_fixture(
        Path::new("/project/packages/app/vite.config.ts"),
        source,
        Path::new("/project"),
    )
}

fn matches(result: &PluginResult, path: &str) -> bool {
    super::super::entry_rules_match(result, path)
}

#[test]
fn enabled_typecheck_makes_the_default_type_tests_entries() {
    let result = resolve_vite_config(
        r"export default defineConfig({
            test: { dir: './tests', typecheck: { enabled: true } },
        });",
    );
    for path in [
        "packages/app/tests/query/query.test-d.ts",
        "packages/app/tests/a.spec-d.tsx",
        "packages/app/tests/a.test-d.mts",
    ] {
        assert!(matches(&result, path), "{path}");
    }
    assert!(!matches(&result, "packages/app/src/a.test-d.ts"));
}

#[test]
fn typecheck_include_replaces_the_default_type_tests() {
    let result = resolve_vite_config(
        r"export default {
            test: { typecheck: { enabled: true, include: ['types/**/*.check.ts'] } },
        };",
    );
    assert!(matches(&result, "packages/app/types/a.check.ts"));
    assert!(!matches(&result, "packages/app/a.test-d.ts"));
}

#[test]
fn typecheck_include_without_enabled_is_an_entry() {
    // `vitest --typecheck` enables the type tests from a script, so a config
    // that names its type tests keeps them used without `enabled`.
    let result = resolve_vite_config(
        r"export default { test: { typecheck: { include: ['**/*.types.ts'] } } };",
    );
    assert!(matches(&result, "packages/app/src/a.types.ts"));
}

#[test]
fn disabled_typecheck_adds_no_type_tests() {
    for source in [
        "export default { test: { typecheck: { checker: 'tsc' } } };",
        "export default { test: { typecheck: { enabled: false } } };",
        "export default { test: { typecheck: { enabled: false, include: ['src/**/*.ts'] } } };",
        "export default { test: { typecheck: { enabled: true, include: [] } } };",
        "export default { test: { environment: 'jsdom' } };",
    ] {
        let result = resolve_vite_config(source);
        assert!(!matches(&result, "packages/app/a.test-d.ts"), "{source}");
        assert!(!matches(&result, "packages/app/src/a.ts"), "{source}");
    }
}

#[test]
fn typecheck_entries_survive_a_replacing_test_include() {
    let result = VitestPlugin.resolve_fixture(
        Path::new("/project/vitest.config.ts"),
        r"export default {
            test: { include: ['src/**/*.test.ts'], typecheck: { enabled: true } },
        };",
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(matches(&result, "src/deep/a.test-d.ts"));
}

#[test]
fn inline_project_typecheck_gives_type_tests_below_the_project() {
    let result = resolve_vite_config(
        r"export default defineConfig({
            test: {
                projects: [
                    { test: { dir: 'types', typecheck: { enabled: true } } },
                    { test: { root: 'checks', typecheck: { include: ['**/*.check.ts'] } } },
                    { test: { dir: 'off', typecheck: { enabled: false } } },
                ],
            },
        });",
    );
    assert!(matches(&result, "packages/app/types/a.test-d.ts"));
    assert!(matches(&result, "packages/app/checks/deep/a.check.ts"));
    assert!(!matches(&result, "packages/app/checks/a.test-d.ts"));
    assert!(!matches(&result, "packages/app/off/a.test-d.ts"));
    assert!(!matches(&result, "packages/app/src/a.test-d.ts"));
}

fn script_package(script: &str) -> fallow_config::PackageJson {
    serde_json::from_value(serde_json::json!({ "scripts": { "test": script } }))
        .expect("package.json")
}

#[test]
fn typecheck_flag_without_config_gives_the_default_type_tests() {
    let temp = tempfile::tempdir().expect("tempdir");
    let result =
        VitestPlugin.resolve_package_json(&script_package("vitest run --typecheck"), temp.path());
    assert!(matches(&result, "src/a.test-d.ts"));
    let plain = VitestPlugin.resolve_package_json(&script_package("vitest run"), temp.path());
    assert!(!matches(&plain, "src/a.test-d.ts"));
}

fn write(dir: &Path, name: &str, contents: &str) {
    std::fs::write(dir.join(name), contents).expect("write file");
}

fn resolve_in(dir: &Path, name: &str) -> PluginResult {
    let path = dir.join(name);
    let source = std::fs::read_to_string(&path).expect("read config");
    VitestPlugin.resolve_fixture(&path, &source, dir)
}

#[test]
fn typecheck_flag_enables_the_type_tests_of_the_found_config() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path();
    write(
        dir,
        "package.json",
        r#"{ "scripts": { "test": "vitest run --typecheck" } }"#,
    );
    // The flag overrides `enabled: false`, and the type tests stay next to a
    // replacing `test.include`.
    write(
        dir,
        "vitest.config.ts",
        "export default { test: { dir: 'types', include: ['**/*.test.ts'], typecheck: { enabled: false } } };",
    );
    let result = resolve_in(dir, "vitest.config.ts");
    assert!(result.replace_entry_patterns);
    assert!(result.accumulate_config_entry_patterns);
    assert!(matches(&result, "types/a.test-d.ts"));
    assert!(!matches(&result, "src/a.test-d.ts"));

    write(
        dir,
        "package.json",
        r#"{ "scripts": { "test": "vitest run --typecheck=false" } }"#,
    );
    assert!(!matches(
        &resolve_in(dir, "vitest.config.ts"),
        "types/a.test-d.ts"
    ));
}

#[test]
fn typecheck_flag_applies_to_the_config_that_vitest_loads() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path();
    write(
        dir,
        "package.json",
        r#"{ "scripts": { "test": "vitest --typecheck" } }"#,
    );
    // Vitest tries `.mts` before `.js`.
    write(
        dir,
        "vitest.config.mts",
        "export default { test: { dir: 'types' } };",
    );
    write(
        dir,
        "vitest.config.js",
        "export default { test: { dir: 'sub' } };",
    );
    assert!(matches(
        &resolve_in(dir, "vitest.config.mts"),
        "types/a.test-d.ts"
    ));
    assert!(!matches(
        &resolve_in(dir, "vitest.config.js"),
        "sub/a.test-d.ts"
    ));
}

#[test]
fn typecheck_flag_reads_the_config_argument() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path();
    write(
        dir,
        "package.json",
        r#"{ "scripts": { "a": "vitest --typecheck.only -c vitest.checks.ts", "b": "vitest --typecheck --config ./vitest.projects.ts" } }"#,
    );
    write(
        dir,
        "vitest.checks.ts",
        "export default { test: { typecheck: { include: ['**/*.check.ts'] } } };",
    );
    write(
        dir,
        "vitest.projects.ts",
        "export default { test: { projects: [{ test: { dir: 'p' } }] } };",
    );
    write(
        dir,
        "vitest.undefined.ts",
        "export default { test: { projects: undefined } };",
    );
    let script_config = |name: &str| {
        let path = dir.join(name);
        let source = std::fs::read_to_string(&path).expect("read config");
        crate::plugins::config_parser::ParsedConfigAst::with(&source, &path, |ast| {
            VitestPlugin.resolve_script_config(ast, dir, dir)
        })
    };
    let named = script_config("vitest.checks.ts");
    assert!(matches(&named, "src/a.check.ts"));
    assert!(!matches(&named, "src/a.test-d.ts"));
    // Vitest does not pass the flag to a test project.
    assert!(!matches(
        &script_config("vitest.projects.ts"),
        "p/a.test-d.ts"
    ));
    // A config that no script runs with the flag gets no type tests.
    assert!(!matches(
        &script_config("vitest.undefined.ts"),
        "a.test-d.ts"
    ));
    write(
        dir,
        "package.json",
        r#"{ "scripts": { "a": "vitest --typecheck -c vitest.undefined.ts" } }"#,
    );
    assert!(matches(
        &script_config("vitest.undefined.ts"),
        "a.test-d.ts"
    ));
}

#[test]
fn typecheck_include_flag_replaces_the_include_of_the_config() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path();
    let configless = VitestPlugin.resolve_package_json(
        &script_package("vitest --typecheck --typecheck.include=sub/**/*.check.ts"),
        dir,
    );
    assert!(matches(&configless, "sub/b.check.ts"));
    assert!(!matches(&configless, "a.test-d.ts"));

    write(
        dir,
        "package.json",
        r#"{ "scripts": { "test": "vitest --typecheck --typecheck.include '**/*.check.ts'" } }"#,
    );
    write(
        dir,
        "vitest.config.ts",
        "export default { test: { dir: 'types' } };",
    );
    let result = resolve_in(dir, "vitest.config.ts");
    assert!(matches(&result, "types/b.check.ts"));
    assert!(!matches(&result, "types/a.test-d.ts"));
}
