use std::path::Path;

use super::*;

fn resolve_vite_config(source: &str) -> PluginResult {
    VitestPlugin.resolve_config(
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
    let result = VitestPlugin.resolve_config(
        Path::new("/project/vitest.config.ts"),
        r"export default {
            test: { include: ['src/**/*.test.ts'], typecheck: { enabled: true } },
        };",
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(matches(&result, "src/deep/a.test-d.ts"));
}
