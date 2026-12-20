use super::*;

fn deps(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

#[test]
fn enabled_by_test_package_without_config() {
    let temp = tempfile::tempdir().expect("tempdir");
    assert!(PlaywrightPlugin.is_enabled_with_deps(&deps(&["@playwright/test"]), temp.path()));
}

#[test]
fn enabled_by_bare_package_with_config() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("playwright.config.ts"), "").expect("write config");
    assert!(PlaywrightPlugin.is_enabled_with_deps(&deps(&["playwright"]), temp.path()));
}

#[test]
fn bare_package_without_config_does_not_enable() {
    // Vitest browser mode, Rstest browser mode, and browser automation
    // scripts use the `playwright` package without the test runner.
    let temp = tempfile::tempdir().expect("tempdir");
    assert!(!PlaywrightPlugin.is_enabled_with_deps(&deps(&["playwright"]), temp.path()));
}

#[test]
fn resolve_config_both_setup_and_teardown() {
    let source = r#"
        export default {
            globalSetup: "./setup.ts",
            globalTeardown: "./teardown.ts"
        };
    "#;
    let plugin = PlaywrightPlugin;
    let result = plugin.resolve_fixture(
        Path::new("playwright.config.ts"),
        source,
        Path::new("/project"),
    );
    assert_eq!(
        result.setup_files,
        vec![
            Path::new("/project/setup.ts"),
            Path::new("/project/teardown.ts"),
        ]
    );
}

#[test]
fn resolve_config_custom_reporters() {
    let source = r#"
        export default {
            reporter: [
                ["./reporters/custom.ts", { outputFile: "out.json" }],
                ["allure-playwright"],
                ["@scope/reporter/json"],
                ["list"],
                ["html", { open: "never" }]
            ]
        };
    "#;
    let result = PlaywrightPlugin.resolve_fixture(
        Path::new("/project/playwright.config.ts"),
        source,
        Path::new("/project"),
    );
    assert_eq!(
        result.setup_files,
        vec![Path::new("/project/reporters/custom.ts")]
    );
    assert_eq!(
        result.referenced_dependencies,
        vec![
            "allure-playwright".to_string(),
            "@scope/reporter".to_string()
        ]
    );
}

#[test]
fn reporter_paths_and_package_names() {
    for path in [
        "./r.ts",
        "../r.ts",
        "/abs/r.ts",
        "C:/repo/r.ts",
        "c:\\repo\\r.ts",
    ] {
        assert!(is_reporter_path(path), "{path} is a path");
    }
    for package in ["allure-playwright", "@scope/reporter/json", "C:", "c:r"] {
        assert!(!is_reporter_path(package), "{package} is a package name");
    }
}

#[test]
fn resolve_config_imports() {
    let source = r#"
        import { defineConfig, devices } from '@playwright/test';
        export default defineConfig({
            globalSetup: "./setup.ts"
        });
    "#;
    let plugin = PlaywrightPlugin;
    let result = plugin.resolve_fixture(
        Path::new("playwright.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(
        result
            .referenced_dependencies
            .contains(&"@playwright/test".to_string())
    );
    assert_eq!(result.setup_files, vec![Path::new("/project/setup.ts")]);
}

#[test]
fn resolve_config_setup_without_dot_slash() {
    let source = r#"
        export default {
            globalSetup: "tests/global-setup.ts"
        };
    "#;
    let plugin = PlaywrightPlugin;
    let result = plugin.resolve_fixture(
        Path::new("playwright.config.ts"),
        source,
        Path::new("/project"),
    );
    assert_eq!(
        result.setup_files,
        vec![Path::new("/project/tests/global-setup.ts")]
    );
}

fn resolve(source: &str) -> PluginResult {
    PlaywrightPlugin.resolve_fixture(
        Path::new("playwright.config.ts"),
        source,
        Path::new("/project"),
    )
}

#[test]
fn conditional_reporter_and_global_setup_read_each_branch() {
    let result = resolve(
        r#"
        const external = Boolean(process.env.EXTERNAL_ORIGIN);
        export default defineConfig({
            reporter: external ? "./a.ts" : [["./b.ts"], ["allure-playwright"]],
            globalSetup: external ? undefined : "./setup.ts",
            globalTeardown: process.env.TEARDOWN || "./teardown.ts",
        });
        "#,
    );
    assert_eq!(
        result.setup_files,
        vec![
            PathBuf::from("/project/setup.ts"),
            PathBuf::from("/project/teardown.ts"),
            PathBuf::from("/project/a.ts"),
            PathBuf::from("/project/b.ts"),
        ]
    );
    assert!(
        result
            .referenced_dependencies
            .contains(&"allure-playwright".to_string())
    );
}

#[test]
fn global_setup_array_reads_each_file() {
    let result = resolve(r#"export default { globalSetup: ["./one.ts", "./two.ts"] };"#);
    assert_eq!(
        result.setup_files,
        vec![
            PathBuf::from("/project/one.ts"),
            PathBuf::from("/project/two.ts"),
        ]
    );
}

#[test]
fn template_literal_setup_and_reporter_paths_are_read() {
    let result = resolve(
        "export default defineConfig({
            reporter: [[`./reporter.ts`]],
            globalSetup: `./setup.ts`,
            globalTeardown: external ? undefined : `./teardown.ts`,
        });",
    );
    assert_eq!(
        result.setup_files,
        vec![
            PathBuf::from("/project/setup.ts"),
            PathBuf::from("/project/teardown.ts"),
            PathBuf::from("/project/reporter.ts"),
        ]
    );
}

#[test]
fn js_specifier_credits_the_typescript_source() {
    let result = resolve(r#"export default { reporter: [["./reporter.js"]] };"#);
    assert_eq!(
        result.entry_export_credits,
        vec![
            crate::plugins::UsedExportRule::new("reporter.js", ["default"]),
            crate::plugins::UsedExportRule::new("reporter.ts", ["default"]),
            crate::plugins::UsedExportRule::new("reporter.tsx", ["default"]),
        ]
    );
}

#[test]
fn loaded_modules_credit_only_the_default_export() {
    let result = resolve(
        r#"export default {
            reporter: [["./reporters/custom.ts"], ["list"]],
            globalSetup: "./setup",
        };"#,
    );
    assert_eq!(
        result.entry_export_credits,
        vec![
            crate::plugins::UsedExportRule::new("setup.*", ["default"]),
            crate::plugins::UsedExportRule::new("setup", ["default"]),
            crate::plugins::UsedExportRule::new("reporters/custom.ts", ["default"]),
        ]
    );
}

#[test]
fn web_server_object_command_credits_cli_dependency() {
    let source = r#"
        export default {
            webServer: { command: "srvx --port 3000", url: "http://localhost:3000" }
        };
    "#;
    let result = resolve(source);
    assert!(
        result.referenced_dependencies.contains(&"srvx".to_string()),
        "srvx CLI binary should be credited, got {:?}",
        result.referenced_dependencies
    );
    assert!(
        result.setup_files.is_empty(),
        "a flag-only command seeds no files, got {:?}",
        result.setup_files
    );
}

#[test]
fn web_server_template_command_credits_pnpm_exec_cli_dependency() {
    let source = r"
        const PORT = 3000;
        export default {
            webServer: {
                command: `pnpm build && pnpm exec srvx --prod --port ${PORT} --hostname 127.0.0.1`
            }
        };
    ";
    let result = resolve(source);
    assert!(
        result.referenced_dependencies.contains(&"srvx".to_string()),
        "srvx CLI binary should be credited from pnpm exec template command, got {:?}",
        result.referenced_dependencies
    );
}

#[test]
fn web_server_array_node_runner_seeds_file_and_credits_runner() {
    let source = r#"
        export default {
            webServer: [{ command: "tsx scripts/e2e-server.ts" }]
        };
    "#;
    let result = resolve(source);
    assert!(
        result.referenced_dependencies.contains(&"tsx".to_string()),
        "tsx node runner should be credited, got {:?}",
        result.referenced_dependencies
    );
    assert_eq!(
        result.setup_files,
        vec![Path::new("/project/scripts/e2e-server.ts")]
    );
}

#[test]
fn web_server_object_command_honors_cwd() {
    let source = r#"
        export default {
            webServer: { command: "node server.js", cwd: "packages/api" }
        };
    "#;
    let result = resolve(source);
    assert!(
        !result.referenced_dependencies.contains(&"node".to_string()),
        "node must not be credited as a dependency, got {:?}",
        result.referenced_dependencies
    );
    assert_eq!(
        result.setup_files,
        vec![Path::new("/project/packages/api/server.js")],
        "server.js must resolve under webServer.cwd"
    );
}

#[test]
fn web_server_array_per_element_cwd() {
    let source = r#"
        export default {
            webServer: [
                { command: "tsx scripts/api.ts", cwd: "packages/api" },
                { command: "tsx scripts/web.ts" }
            ]
        };
    "#;
    let result = resolve(source);
    assert!(
        result
            .setup_files
            .contains(&PathBuf::from("/project/packages/api/scripts/api.ts"))
    );
    assert!(
        result
            .setup_files
            .contains(&PathBuf::from("/project/scripts/web.ts"))
    );
}

#[test]
fn web_server_package_manager_delegation_is_noop() {
    let source = r#"
        export default {
            webServer: { command: "npm run start" }
        };
    "#;
    let result = resolve(source);
    assert!(
        result.referenced_dependencies.is_empty(),
        "npm run delegation must not credit a phantom dependency, got {:?}",
        result.referenced_dependencies
    );
    assert!(result.setup_files.is_empty());
}

/// Build a platform-absolute path from a `/project/...`-style logical path.
/// On Windows a leading-slash path lacks a drive and is NOT absolute, so the
/// `config_path.parent().is_absolute()` gate in `resolve_config` would fall
/// back to the root and drop the nested config directory. The registry
/// always passes a genuinely-absolute config path at runtime (drive-rooted
/// on Windows), so these tests must do the same. On Unix this is the identity.
fn abs(logical: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(format!("C:{}", logical.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(logical)
    }
}

/// Resolve with an absolute, nested config path (as the registry passes at
/// runtime), to exercise the config-file-directory base.
fn resolve_at(config_path: &str, source: &str) -> PluginResult {
    PlaywrightPlugin.resolve_fixture(&abs(config_path), source, &abs("/project"))
}

#[test]
fn web_server_file_args_resolve_from_nested_config_dir_not_root() {
    let source = r#"
        export default {
            webServer: { command: "tsx scripts/e2e-server.ts" }
        };
    "#;
    let result = resolve_at("/project/apps/web/playwright.config.ts", source);
    assert_eq!(
        result.setup_files,
        vec![abs("/project/apps/web/scripts/e2e-server.ts")],
        "nested-config file args must resolve under the config directory, not the project root"
    );
}

#[test]
fn web_server_nested_config_cwd_resolves_relative_to_config_dir() {
    let source = r#"
        export default {
            webServer: { command: "tsx scripts/server.ts", cwd: "api" }
        };
    "#;
    let result = resolve_at("/project/apps/web/playwright.config.ts", source);
    assert_eq!(
        result.setup_files,
        vec![abs("/project/apps/web/api/scripts/server.ts")],
        "cwd must resolve relative to the config directory"
    );
}

fn entry_patterns(result: &PluginResult) -> Vec<&str> {
    result
        .entry_patterns
        .iter()
        .map(|rule| rule.pattern.as_str())
        .collect()
}

fn default_patterns() -> Vec<&'static str> {
    DEFAULT_TEST_ENTRY_PATTERNS.to_vec()
}

/// The patterns that the config adds after the kept file-name patterns.
fn test_dir_patterns(result: &PluginResult) -> Vec<&str> {
    let patterns = entry_patterns(result);
    let (file_names, test_dir) = patterns.split_at(TEST_FILE_NAME_PATTERNS.len());
    assert_eq!(file_names, TEST_FILE_NAME_PATTERNS);
    test_dir.to_vec()
}

#[test]
fn test_dir_replaces_default_test_directories() {
    let result = resolve(r"export default defineConfig({ testDir: './ui' });");
    assert!(result.replace_entry_patterns);
    let patterns = entry_patterns(&result);
    assert!(
        !patterns.contains(&"tests/**/*.{ts,tsx,js,jsx}")
            && !patterns.contains(&"e2e/**/*.{ts,tsx,js,jsx}"),
        "a static testDir drops the default test directories, got {patterns:?}"
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "ui/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}"
        ]
    );
}

#[test]
fn test_dir_resolves_from_nested_config_dir() {
    let result = resolve_at(
        "/project/e2e/playwright.config.ts",
        r"export default defineConfig({ testDir: './ui' });",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "e2e/ui/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}"
        ]
    );
}

#[test]
fn test_dir_dot_selects_the_config_dir() {
    let result = resolve_at(
        "/project/e2e/playwright.config.ts",
        r"export default { testDir: '.' };",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "e2e/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}"
        ]
    );
}

#[test]
fn test_dir_with_dirname_join() {
    let result = resolve(
        r"
        import path from 'node:path';
        export default { testDir: path.join(__dirname, 'specs') };
    ",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "specs/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}"
        ]
    );
}

#[test]
fn project_test_dirs_each_give_entries() {
    let result = resolve(
        r"export default defineConfig({
            projects: [{ testDir: './a' }, { testDir: './b' }],
        });",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "a/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}",
            "b/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}",
        ]
    );
}

#[test]
fn project_inherits_top_level_test_dir_and_test_match() {
    let result = resolve(
        r"export default defineConfig({
            testDir: './tests',
            testMatch: '*.e2e.ts',
            projects: [{ name: 'chromium' }, { testDir: './smoke' }],
        });",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "tests/**/*.[eE]2[eE].[tT][sS]",
            "smoke/**/*.[eE]2[eE].[tT][sS]"
        ]
    );
}

#[test]
fn glob_test_match_applies_below_test_dir() {
    let result = resolve(
        r"export default {
            testDir: './ui',
            testMatch: ['**/*.flow.ts', '*.check.ts'],
        };",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "ui/**/*.[fF][lL][oO][wW].[tT][sS]",
            "ui/**/*.[cC][hH][eE][cC][kK].[tT][sS]"
        ]
    );
}

#[test]
fn test_match_with_test_dir_name_keeps_files_in_test_dir() {
    let result = resolve(
        r"export default {
            testDir: './tests',
            testMatch: 'tests/**/*.e2e.ts',
        };",
    );
    let patterns = test_dir_patterns(&result);
    assert_eq!(patterns, vec!["tests/**/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}"]);
    let matcher = globset::Glob::new(patterns[0]).unwrap().compile_matcher();
    assert!(matcher.is_match("tests/login.e2e.ts"));
}

#[test]
fn test_match_with_directory_part_keeps_every_script_below_test_dir() {
    let result = resolve(
        r"export default {
            testDir: './e2e',
            testMatch: ['**/*.flow.ts', 'e2e/*.pw.ts'],
        };",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec!["e2e/**/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}"]
    );
}

#[test]
fn test_match_accepts_every_extglob_form() {
    let result = resolve(
        r"export default {
            testDir: './e2e',
            testMatch: [
                '**/*.@(e2e|smoke).ts',
                '**/!(*.skip).flow.ts',
                '**/*.check.?(m)js',
                '**/*.+(a|b).run.ts',
                '**/x*(y).run.ts',
            ],
        };",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);

    assert!(matches("e2e/a.e2e.ts"));
    assert!(matches("e2e/deep/a.SMOKE.ts"));
    assert!(!matches("e2e/a.unit.ts"));
    assert!(matches("e2e/a.flow.ts"));
    assert!(!matches("e2e/a.skip.flow.ts"));
    assert!(!matches("e2e/a.SKIP.flow.ts"));
    assert!(matches("e2e/a.check.js"));
    assert!(matches("e2e/a.check.mjs"));
    assert!(matches("e2e/c.a.run.ts"));
    assert!(matches("e2e/c.ab.run.ts"));
    assert!(!matches("e2e/c.run.ts"));
    assert!(matches("e2e/x.run.ts"));
    assert!(matches("e2e/xyy.run.ts"));
    assert!(!matches("other/a.e2e.ts"));
}

#[test]
fn class_in_one_test_match_glob_keeps_every_script_below_test_dir() {
    let result = resolve(
        r"export default {
            testDir: './e2e',
            testMatch: ['**/*.flow.ts', '**/*.@(spec|test).?(c|m)[jt]s?(x)'],
        };",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec!["e2e/**/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}"]
    );
}

#[test]
fn simple_regex_test_match_and_test_ignore_select_only_the_matched_files() {
    let result = resolve(
        r"export default defineConfig({
            testDir: './e2e',
            projects: [
                { name: 'setup', testMatch: /auth\.setup\.ts/u },
                {
                    name: 'chromium',
                    testMatch: /.*\.(spec|e2e)\.ts/u,
                    testIgnore: [/.*\.mobile\.spec\.ts/u, '**/skip/**'],
                },
                { name: 'mobile', testMatch: /\.mobile\.(spec|test)\.ts$/ },
            ],
        });",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);
    assert!(matches("e2e/auth.setup.ts"));
    assert!(matches("e2e/home.spec.ts"));
    assert!(
        matches("e2e/deep/home.mobile.spec.ts"),
        "the mobile project runs it"
    );
    assert!(!matches("e2e/hydration.ts"));
    assert!(!matches("e2e/video/seg1.ts"));
    assert!(matches("e2e/old.e2e.ts"));
    assert!(!matches("e2e/skip/old.e2e.ts"), "testIgnore removes it");
    assert!(result.config_diagnostics.is_empty());
}

#[test]
fn test_ignore_removes_its_files_from_the_entries_of_its_project() {
    let result = resolve(
        r"export default {
            testDir: './e2e',
            testMatch: /\.e2e\.ts$/,
            testIgnore: [/legacy/, getIgnored(), /[ab]\.e2e\.ts/],
        };",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);
    assert!(matches("e2e/login.e2e.ts"));
    assert!(
        matches("e2e/a.e2e.ts"),
        "an untranslated testIgnore excludes nothing"
    );
    assert!(!matches("e2e/legacy/login.e2e.ts"));
    assert!(!matches("e2e/legacy-login.e2e.ts"));
    assert!(
        matches("e2e/LEGACY-login.e2e.ts"),
        "a regex without `i` keeps its case"
    );
}

#[test]
fn conditional_project_elements_read_each_branch() {
    let result = resolve(
        r"export default defineConfig({
            testDir: './playwright/',
            projects: [
                { name: 'setup', testMatch: /.*\.setup\.ts/ },
                process.env.INTEGRATION
                    ? { name: 'integration', testDir: './playwright/Integration/' }
                    : { name: 'ui', testDir: './playwright/UI/' },
            ],
        });",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);
    assert!(matches("playwright/auth.setup.ts"));
    assert!(matches("playwright/UI/Tables.spec.ts"));
    assert!(matches("playwright/Integration/Systems.spec.ts"));
    assert!(!matches("playwright/test-utils/helpers/tables.ts"));
}

#[test]
fn review_cases_keep_every_file_that_playwright_runs() {
    let mut failures = Vec::new();
    for (source, selected, rejected) in [
        // A spread of a conditional `testIgnore` does not apply on every run.
        (
            "export default { testDir: 'qa', testMatch: '**/*.pw.ts', testIgnore: [...(ci ? ['**/remote/**'] : [])] };",
            &["qa/remote/login.pw.ts"][..],
            &[][..],
        ),
        // A `.` can match the `/` after `testDir`.
        (
            r"export default { testDir: 'qa', testMatch: /qa.login\.ts$/ };",
            &["qa/login.ts"][..],
            &[][..],
        ),
        // A `.` can match a character of more than one byte.
        (
            r"export default { testDir: 'e2e', testMatch: /a.b\.ts$/ };",
            &["e2e/a\u{e9}b.ts"][..],
            &["e2e/helper.ts"][..],
        ),
        (
            r"export default { testDir: 'qa', testMatch: /\.pw\.ts$/, testIgnore: /a..b\.pw\.ts$/ };",
            &["qa/a\u{e9}b.pw.ts"][..],
            &[][..],
        ),
        // Flags: a sticky `testIgnore` matches only at the start of the
        // absolute path, and `iu` folds `s` to `ſ`.
        (
            r"export default { testDir: 'qa', testMatch: '**/*.pw.ts', testIgnore: /legacy/y };",
            &["qa/legacy.pw.ts"][..],
            &[][..],
        ),
        (
            r"export default { testDir: 'qa', testMatch: /skip/iu };",
            &["qa/\u{17f}kip.ts"][..],
            &["qa/helper.ts"][..],
        ),
        // An untranslated regular expression without `testDir`.
        (
            r"export default { testMatch: /[ab]uth\.ts$/ };",
            &["src/auth.ts"][..],
            &[][..],
        ),
        // A known branch of a conditional project stays.
        (
            "export default { projects: [ci ? { testDir: 'qa', testMatch: '**/*.pw.ts' } : localProject] };",
            &["qa/login.pw.ts"][..],
            &[][..],
        ),
        // `testIgnore` strings: braces without a comma are literal text, and a
        // call result is not a literal.
        (
            "export default { testDir: 'qa', testMatch: '**/*.pw.ts', testIgnore: 'skip{ped}.pw.ts' };",
            &["qa/skipped.pw.ts"][..],
            &[][..],
        ),
        (
            "export default { testDir: 'qa', testMatch: '**/*.pw.ts', testIgnore: path.join(__dirname, 'legacy/**') };",
            &["qa/legacy/login.pw.ts"][..],
            &[][..],
        ),
        // Playwright collects only script files.
        (
            r"export default { testDir: 'qa', testMatch: /checkout/ };",
            &["qa/checkout.ts"][..],
            &["qa/checkout.vue", "qa/checkout/styles.css"][..],
        ),
    ] {
        let result = resolve(source);
        for path in selected {
            if !super::super::entry_rules_match(&result, path) {
                failures.push(format!("the config selects {path}: {source}"));
            }
        }
        for path in rejected {
            if super::super::entry_rules_match(&result, path) {
                failures.push(format!("the config does not select {path}: {source}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn untranslated_regex_test_match_keeps_every_script_and_records_a_diagnostic() {
    let result = resolve(
        r"export default {
            testDir: './ui',
            projects: [
                { name: 'setup', testMatch: /^.*[gG]lobal\.setup\.ts$/ },
                { name: 'chromium' },
            ],
        };",
    );
    assert_eq!(
        test_dir_patterns(&result),
        vec![
            "ui/**/*.{ts,tsx,js,jsx,mts,cts,mjs,cjs}",
            "ui/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}",
        ]
    );
    let diagnostics: Vec<_> = result
        .config_diagnostics
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.plugin.as_str(),
                diagnostic.key.as_str(),
                diagnostic.reason.as_str(),
            )
        })
        .collect();
    assert_eq!(
        diagnostics,
        vec![("playwright", "testMatch", "regex-not-translated")]
    );
}

#[test]
fn regex_that_names_a_parent_of_test_dir_keeps_every_script() {
    let result = resolve_at(
        "/project/e2e/playwright.config.ts",
        r"export default { testDir: '.', testMatch: /e2e/ };",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);
    assert!(matches("e2e/helpers.ts"));
    assert!(result.config_diagnostics.is_empty());
    let narrow = resolve_at(
        "/project/e2e/playwright.config.ts",
        r"export default { testDir: '.', testMatch: /flows/ };",
    );
    assert!(!super::super::entry_rules_match(&narrow, "e2e/helpers.ts"));
    assert!(super::super::entry_rules_match(
        &narrow,
        "e2e/flows/login.ts"
    ));
}

#[test]
fn missing_test_dir_restates_default_entries() {
    let result = resolve(r"export default defineConfig({ timeout: 1000 });");
    assert!(result.replace_entry_patterns);
    assert_eq!(entry_patterns(&result), default_patterns());
}

#[test]
fn missing_test_dir_applies_test_match_below_config_dir() {
    let result = resolve_at(
        "/project/web/playwright.config.ts",
        r"export default defineConfig({ testMatch: '*.e2e.ts' });",
    );
    assert_eq!(
        test_dir_patterns(&result),
        [
            DEFAULT_TEST_ENTRY_PATTERNS[TEST_FILE_NAME_PATTERNS.len()..].to_vec(),
            vec!["web/**/*.[eE]2[eE].[tT][sS]"],
        ]
        .concat()
    );
}

#[test]
fn define_config_arguments_merge_with_last_wins() {
    for (source, selected, rejected) in [
        (
            "export default defineConfig({ testDir: './a' }, { testDir: './ui', testMatch: '*.pw.ts' });",
            "ui/live.pw.ts",
            "a/live.pw.ts",
        ),
        (
            "export default defineConfig({ testDir: './ui', testMatch: '*.pw.ts' }, { timeout: 1000 });",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "const base = { testMatch: '*.pw.ts' }; export default defineConfig(base, { testDir: './ui' });",
            "ui/live.pw.ts",
            "ui/live.other.ts",
        ),
        (
            "import base from './base'; export default defineConfig(base, { testDir: './ui' });",
            "ui/live.other.ts",
            "outside/live.other.ts",
        ),
        (
            "import base from './base'; export default defineConfig({ testDir: './wrong' }, base);",
            "tests/live.pw.ts",
            "outside/live.other.ts",
        ),
        (
            "const config = defineConfig(shared, { testDir: './ui' }); export default config;",
            "ui/live.other.ts",
            "outside/live.other.ts",
        ),
        // One branch of a conditional is not the whole argument, so the
        // merged `testDir` is unknown.
        (
            "const dev = { testDir: './a' }; const prod = { testDir: './b' }; export default defineConfig({ testMatch: '*.pw.ts' }, isCI ? prod : dev);",
            "tests/live.pw.ts",
            "b/live.pw.ts",
        ),
        (
            "const dev = { testDir: './a' }; const prod = { testDir: './b' }; const options = isCI ? prod : dev; export default defineConfig({ testMatch: '*.pw.ts' }, options);",
            "tests/live.pw.ts",
            "b/live.pw.ts",
        ),
        (
            "export default defineConfig({ testDir: './ui', projects: [{ testDir: './a' }] }, { projects: [{ testDir: './b' }] });",
            "ui/live.other.ts",
            "outside/live.other.ts",
        ),
    ] {
        let result = resolve(source);
        let matchers: Vec<_> = result
            .entry_patterns
            .iter()
            .map(|rule| {
                globset::GlobBuilder::new(&rule.pattern)
                    .literal_separator(true)
                    .build()
                    .unwrap()
                    .compile_matcher()
            })
            .collect();
        assert!(
            matchers.iter().any(|matcher| matcher.is_match(selected)),
            "the config selects {selected}: {source}"
        );
        assert!(
            !matchers.iter().any(|matcher| matcher.is_match(rejected)),
            "the config does not select {rejected}: {source}"
        );
    }
}

#[test]
fn project_without_test_dir_restates_default_entries() {
    let result = resolve(
        r"export default defineConfig({
            projects: [{ testDir: './a' }, { name: 'chromium' }],
        });",
    );
    assert_eq!(
        test_dir_patterns(&result),
        [
            vec!["a/**/*.{[sS][pP][eE][cC],[tT][eE][sS][tT]}.{[tT][sS],[tT][sS][xX],[jJ][sS],[jJ][sS][xX],[mM][tT][sS],[cC][tT][sS],[mM][jJ][sS],[cC][jJ][sS]}"],
            DEFAULT_TEST_ENTRY_PATTERNS[TEST_FILE_NAME_PATTERNS.len()..].to_vec(),
        ]
        .concat()
    );
}

#[test]
fn dynamic_test_dir_restates_default_entries() {
    let result = resolve(r"export default { testDir: process.env.TEST_DIR };");
    assert_eq!(entry_patterns(&result), default_patterns());
}

#[test]
fn spread_branches_and_computed_values_keep_only_the_selected_files() {
    let mut failures = Vec::new();
    for (source, selected, rejected) in [
        // Each branch of a spread conditional is a project.
        (
            "export default defineConfig({ testDir: '.', projects: [...(process.env.X ? [{ name: 'a', testMatch: ['a/**/*.test.ts'] }] : [])] });",
            &["a/b/x.test.ts"][..],
            &["util/orphan.ts", "a/b/helper.ts", "tests/helper.ts"][..],
        ),
        (
            "export default { testDir: './ui', testMatch: ['*.pw.ts', ...(flag ? ['*.x.ts'] : []), ...(other && ['*.y.ts'])] };",
            &["ui/a.pw.ts", "ui/a.x.ts", "ui/a.y.ts"][..],
            &["ui/helper.ts"][..],
        ),
        // A spread that the plugin cannot read can name any file below a
        // dedicated `testDir`.
        (
            "export default { testDir: './ui', testMatch: ['*.pw.ts', ...extraGlobs] };",
            &["ui/a.pw.ts", "ui/login.flow.ts"][..],
            &["util/orphan.ts"][..],
        ),
        // Below a `testDir` that holds the config, it keeps the read globs
        // and the default test files.
        (
            "export default { testDir: '.', testMatch: ['*.pw.ts', ...extraGlobs] };",
            &["src/a.pw.ts", "src/a.spec.ts"][..],
            &["util/orphan.ts"][..],
        ),
        (
            "export default { testDir: '.', testMatch: ['*.smoke.ts', chooseGlob()] };",
            &["src/login.smoke.ts", "src/a.spec.ts"][..],
            &["util/orphan.ts"][..],
        ),
        // An empty `testMatch` selects no file, and a regular expression
        // without `testDir` keeps the conventional directories.
        (
            "export default { testMatch: [] };",
            &["tests/a.ts"][..],
            &["src/orphan.ts"][..],
        ),
        (
            r"export default { testMatch: /\.smoke\.ts$/ };",
            &["e2e/a.ts"][..],
            &["src/orphan.ts"][..],
        ),
        // Globset does not expand a numeric brace range.
        (
            "export default { testDir: './ui', testMatch: 'cases/login{1..2}.ts' };",
            &["ui/cases/login1.ts", "ui/cases/login2.ts"][..],
            &["util/orphan.ts"][..],
        ),
        // Computed projects below the project root keep the default test
        // files, not every script file.
        (
            "export default defineConfig({ testDir: '.', projects: shard([{ name: 'chromium' }]) });",
            &["src/a.spec.ts", "src/a.TEST.mjs", "e2e/helper.ts"][..],
            &["util/orphan.ts"][..],
        ),
        (
            "export default { testDir: '.', projects: [{ name: 'a', testDir: './a' }, ...shard(more)] };",
            &["a/x.spec.ts", "b/x.spec.ts"][..],
            &["util/orphan.ts"][..],
        ),
        (
            "export default { testDir: '.', testMatch: getTestMatch() };",
            &["src/a.spec.ts"][..],
            &["util/orphan.ts"][..],
        ),
        // A computed `testMatch` below a dedicated `testDir` can select
        // any script file there.
        (
            "export default { testDir: './ui', testMatch: getTestMatch() };",
            &["ui/helper.ts", "ui/login.pw.ts"][..],
            &["util/orphan.ts"][..],
        ),
        // A directory part that names no parent of `testDir` matches
        // only below `testDir`.
        (
            "export default { testDir: '.', testMatch: 'suites/x/**/*.ts' };",
            &["suites/x/a.ts", "a/suites/x/b/c.ts"][..],
            &["util/orphan.ts", "suites/y/a.ts"][..],
        ),
        // A directory part that names a parent of `testDir` can match any
        // file below `testDir`.
        (
            "export default { testDir: '.', testMatch: 'project/**/*.ts' };",
            &["util/orphan.ts"][..],
            &[][..],
        ),
    ] {
        let result = resolve(source);
        for path in selected {
            if !super::super::entry_rules_match(&result, path) {
                failures.push(format!("the config selects {path}: {source}"));
            }
        }
        for path in rejected {
            if super::super::entry_rules_match(&result, path) {
                failures.push(format!("the config does not select {path}: {source}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn computed_projects_of_a_nested_config_keep_only_test_files() {
    let result = resolve_at(
        "/project/integration/playwright.config.ts",
        "export default { testDir: '.', projects: [{ name: 'a' }, ...shard(more)] };",
    );
    let matches = |path: &str| super::super::entry_rules_match(&result, path);
    assert!(matches("integration/login.spec.ts"));
    assert!(!matches("integration/helpers/orphan.ts"));
}

#[cfg(windows)]
#[test]
fn path_names_keep_the_share_of_a_unc_path() {
    let names = path_names(Path::new(r"\\server\qa\repo"));
    assert!(names.contains(&"qa".to_string()), "{names:?}");
}

#[test]
fn test_dir_outside_root_restates_default_entries() {
    let result = resolve(r"export default { testDir: '../outside' };");
    assert_eq!(entry_patterns(&result), default_patterns());
}

#[test]
fn config_overrides_keep_the_selected_files() {
    for (source, selected, rejected) in [
        (
            "export default { testDir: './wrong', testDir: './ui', testMatch: '*.pw.ts' };",
            "ui/live.pw.ts",
            "wrong/live.pw.ts",
        ),
        (
            "export default { testDir: './ui', testMatch: '*.wrong.ts', testMatch: '*.pw.ts' };",
            "ui/live.pw.ts",
            "ui/live.wrong.ts",
        ),
        (
            "export default { projects: [{testDir:'./wrong'}], projects: [{testDir:'./ui', testMatch:'*.pw.ts'}] };",
            "ui/live.pw.ts",
            "wrong/live.pw.ts",
        ),
        (
            "export default { projects: [{...shared, testDir:'./ui'}] };",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {...shared, testDir:'./ui', testMatch:'*.pw.ts'};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {testDir:'./ui', testMatch:'*.pw.ts', projects:[...sharedProjects]};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {testDir:'./ui',testMatch:'*.wrong.ts',projects:sharedProjects};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {projects:[{testDir:'./ui',testMatch:'*.pw.ts'},...sharedProjects]};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {testDir:'./ui',testMatch:'*.pw.ts',projects:[{name:'chromium',...devices['Desktop Chrome']}]};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "export default {testDir:'./ui',testMatch:'*.wrong.ts',projects:[{...shared}]};",
            "ui/live.pw.ts",
            "outside/live.pw.ts",
        ),
        (
            "const shared = { testDir: './wrong', testMatch: '*.pw.ts' }; export default { ...shared, testDir: './ui' };",
            "ui/live.pw.ts",
            "wrong/live.pw.ts",
        ),
        (
            "const shared = { testDir: './ui', testMatch: '*.pw.ts' }; export default { testDir: './wrong', ...shared };",
            "ui/live.pw.ts",
            "wrong/live.pw.ts",
        ),
        (
            "export default { testDir:'./ui', [key]:'./tests', testMatch:'*.pw.ts', projects:[{name:'chromium'}] };",
            "tests/live.pw.ts",
            "outside/live.pw.ts",
        ),
    ] {
        let result = resolve(source);
        let matchers: Vec<_> = result
            .entry_patterns
            .iter()
            .map(|rule| {
                globset::GlobBuilder::new(&rule.pattern)
                    .literal_separator(true)
                    .build()
                    .unwrap()
                    .compile_matcher()
            })
            .collect();
        assert!(
            matchers.iter().any(|matcher| matcher.is_match(selected)),
            "the config selects {selected}: {source}"
        );
        assert!(
            !matchers.iter().any(|matcher| matcher.is_match(rejected)),
            "the config does not select {rejected}: {source}"
        );
    }
}

#[test]
fn global_setup_resolves_from_nested_config_dir() {
    let source = r#"
        export default {
            globalSetup: "./setup.ts"
        };
    "#;
    let result = resolve_at("/project/apps/web/playwright.config.ts", source);
    assert_eq!(
        result.setup_files,
        vec![abs("/project/apps/web/setup.ts")],
        "globalSetup must resolve under the config directory"
    );
}
