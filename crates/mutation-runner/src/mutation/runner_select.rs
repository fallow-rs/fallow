//! The test runner of a mutation run: the `mutation.runner` config value, or
//! a detection from the project files when the value is `auto`.

use std::path::Path;

use fallow_config::MutationRunner;

use super::discovery::RuntimeKind;

/// A test runner that the companion has an adapter for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    Vitest,
    NodeTest,
    BunTest,
}

impl Runner {
    /// The runner name in the protocol manifest and in the report.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Vitest => "vitest",
            Self::NodeTest => "node-test",
            Self::BunTest => "bun-test",
        }
    }

    /// The runtimes that can start the companion for this runner, in the
    /// order of the `PATH` search. `node:test` needs Node, and `bun test`
    /// needs Bun. Vitest runs on both.
    pub(crate) const fn runtimes(self) -> &'static [RuntimeKind] {
        match self {
            Self::Vitest => &[RuntimeKind::Node, RuntimeKind::Bun],
            Self::NodeTest => &[RuntimeKind::Node],
            Self::BunTest => &[RuntimeKind::Bun],
        }
    }

    /// True when the runner loads a Vue, Svelte or Astro component file.
    /// Vitest loads it through the framework plugin of the project config.
    /// The `node:test` and `bun test` adapters serve the instrumented file
    /// through a module hook, and neither runtime has a loader for a
    /// component file.
    pub(crate) const fn loads_component_files(self) -> bool {
        matches!(self, Self::Vitest)
    }

    /// The step that installs the runtime of this runner.
    pub(crate) const fn runtime_help(self) -> &'static str {
        match self {
            Self::Vitest | Self::NodeTest => "install Node.js, or pass the runtime path",
            Self::BunTest => "install Bun, or pass the runtime path",
        }
    }
}

/// The most test files that the detection reads.
const MAX_SCANNED_TEST_FILES: usize = 200;

/// The Vitest package.
const RUNNER_PACKAGE: &str = "vitest";

/// The Vite+ toolchain package. It runs Vitest through `vp test`, but a
/// project can also use it only to build, lint or format, so its dependency
/// is a weaker signal than a `vitest` dependency.
const VITE_PLUS_PACKAGE: &str = "vite-plus";

/// The `package.json` fields of the root that declare a dependency.
const DEPENDENCY_FIELDS: [&str; 3] = ["dependencies", "devDependencies", "optionalDependencies"];

/// The test modules that Vitest tests import: Vitest itself, and the Vite+
/// module that re-exports it.
const VITEST_TEST_MODULES: &[&str] = &["vitest", "vite-plus/test"];

/// The Bun files at the project root that mark a Bun project.
const BUN_ROOT_FILES: &[&str] = &["bunfig.toml", "bun.lock", "bun.lockb"];

/// Selects the runner. An explicit config value wins. `auto` reads the
/// project at `root`, in this order:
///
/// 1. `vitest` in the root `package.json` dependencies gives Vitest.
/// 2. The import of `vitest` (or `vite-plus/test`), `bun:test` or `node:test`
///    that the most test files have. A tie goes to Vitest, then `bun test`.
/// 3. `vite-plus` in the root `package.json` dependencies gives Vitest.
/// 4. A Bun file at the root (`bunfig.toml`, `bun.lock`, `bun.lockb`) gives
///    `bun test`.
/// 5. A `node --test` or `borp` command in a `package.json` script gives
///    `node:test`.
/// 6. Otherwise Vitest.
pub fn select_runner(configured: MutationRunner, root: &Path, test_files: &[String]) -> Runner {
    match configured {
        MutationRunner::Vitest => Runner::Vitest,
        MutationRunner::NodeTest => Runner::NodeTest,
        MutationRunner::BunTest => Runner::BunTest,
        MutationRunner::Auto => detect_runner(root, test_files),
    }
}

fn detect_runner(root: &Path, test_files: &[String]) -> Runner {
    let manifest = read_manifest(root);
    if manifest
        .as_ref()
        .is_some_and(|manifest| has_dependency(manifest, RUNNER_PACKAGE))
    {
        return Runner::Vitest;
    }
    if let Some(runner) = runner_by_imports(root, test_files) {
        return runner;
    }
    if manifest
        .as_ref()
        .is_some_and(|manifest| has_dependency(manifest, VITE_PLUS_PACKAGE))
    {
        return Runner::Vitest;
    }
    if BUN_ROOT_FILES.iter().any(|file| root.join(file).is_file()) {
        return Runner::BunTest;
    }
    if manifest
        .as_ref()
        .is_some_and(|manifest| has_node_test_script(manifest) || has_borp_script(manifest))
    {
        return Runner::NodeTest;
    }
    Runner::Vitest
}

/// How a project manifest declares Vitest support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredVitest {
    /// `vitest` is declared directly with the given version specifier.
    Package(String),
    /// `vite-plus` is declared, which bundles its own Vitest when installed.
    VitePlus,
}

/// Returns how `root/package.json` declares `vitest` or `vite-plus`, if at all.
#[must_use]
pub fn declared_vitest(root: &Path) -> Option<DeclaredVitest> {
    let manifest = read_manifest(root)?;
    if let Some(spec) = dependency_spec(&manifest, RUNNER_PACKAGE) {
        return Some(DeclaredVitest::Package(spec.to_owned()));
    }
    if has_dependency(&manifest, VITE_PLUS_PACKAGE) {
        return Some(DeclaredVitest::VitePlus);
    }
    None
}

/// True when the root `package.json` declares `vitest` or `vite-plus` as a
/// dependency.
pub fn declares_vitest(root: &Path) -> bool {
    declared_vitest(root).is_some()
}

fn read_manifest(root: &Path) -> Option<serde_json::Value> {
    let text = fallow_io::read_guard::read_to_string_bounded(
        &root.join("package.json"),
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    serde_json::from_str(&text).ok()
}

fn dependency_spec<'a>(manifest: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    DEPENDENCY_FIELDS.iter().find_map(|field| {
        manifest
            .get(field)
            .and_then(|deps| deps.get(name))
            .and_then(serde_json::Value::as_str)
    })
}

fn has_dependency(manifest: &serde_json::Value, name: &str) -> bool {
    DEPENDENCY_FIELDS.iter().any(|field| {
        manifest
            .get(field)
            .and_then(|deps| deps.get(name))
            .is_some()
    })
}

fn has_node_test_script(manifest: &serde_json::Value) -> bool {
    manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|scripts| {
            scripts
                .values()
                .filter_map(serde_json::Value::as_str)
                .any(|script| script.contains("node --test"))
        })
}

/// The name of the `borp` binary, a test runner that runs `node:test`.
const BORP_BINARY: &str = "borp";

/// The commands that run the binary that follows them, such as `npx borp`
/// or `cross-env CI=1 borp`.
const COMMAND_WRAPPERS: &[&str] = &["npx", "bunx", "pnpx", "cross-env", "dotenv"];

/// The package managers that run a binary, also through a subcommand such
/// as `pnpm exec borp` or `yarn dlx borp`.
const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];

/// The package manager subcommands that run the binary that follows them.
const RUN_SUBCOMMANDS: &[&str] = &["exec", "dlx", "x"];

/// True when a `package.json` script runs `borp` as a command, also through
/// a package manager (`npx borp`) or a binary path
/// (`./node_modules/.bin/borp`). An argument such as `echo borp` or
/// `npm i -g borp` does not run `borp`.
fn has_borp_script(manifest: &serde_json::Value) -> bool {
    script_texts(manifest).any(|script| {
        script
            .split([';', '&', '|', '(', ')', '\n'])
            .filter_map(segment_command)
            .any(|command| command.rsplit('/').next() == Some(BORP_BINARY))
    })
}

/// The command that a shell segment runs, after the environment variable
/// assignments, the command wrappers and the package manager subcommands.
fn segment_command(segment: &str) -> Option<&str> {
    let mut words = segment.split_whitespace().peekable();
    loop {
        let word = words.next()?;
        if word.starts_with('-') || is_env_assignment(word) {
            continue;
        }
        if COMMAND_WRAPPERS.contains(&word) {
            continue;
        }
        if PACKAGE_MANAGERS.contains(&word) {
            if words
                .peek()
                .is_some_and(|next| RUN_SUBCOMMANDS.contains(next))
            {
                words.next();
            }
            continue;
        }
        return Some(word);
    }
}

/// True for a shell assignment such as `NODE_ENV=test`.
fn is_env_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn script_texts(manifest: &serde_json::Value) -> impl Iterator<Item = &str> {
    manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|scripts| scripts.values().filter_map(serde_json::Value::as_str))
}

/// The runner that the test files import, by count of files.
fn runner_by_imports(root: &Path, test_files: &[String]) -> Option<Runner> {
    let mut counts = [
        (Runner::Vitest, 0usize),
        (Runner::BunTest, 0),
        (Runner::NodeTest, 0),
    ];
    for file in test_files.iter().take(MAX_SCANNED_TEST_FILES) {
        let Ok(text) = fallow_io::read_guard::read_regular_text(root.join(file)) else {
            continue;
        };
        for (runner, count) in &mut counts {
            if imports_runner(&text, *runner) {
                *count += 1;
            }
        }
    }
    // `max_by_key` keeps the last maximum, so the list goes in reverse
    // priority order.
    counts
        .iter()
        .rev()
        .filter(|(_, count)| *count > 0)
        .max_by_key(|(_, count)| *count)
        .map(|(runner, _)| *runner)
}

/// True when the text imports a test module of the runner, as an import or a
/// `require` call with a quoted specifier.
fn imports_runner(text: &str, runner: Runner) -> bool {
    let specifiers: &[&str] = match runner {
        Runner::Vitest => VITEST_TEST_MODULES,
        Runner::NodeTest => &["node:test"],
        Runner::BunTest => &["bun:test"],
    };
    specifiers
        .iter()
        .any(|specifier| imports_specifier(text, specifier))
}

fn imports_specifier(text: &str, specifier: &str) -> bool {
    ['"', '\''].iter().any(|quote| {
        let quoted = format!("{quote}{specifier}{quote}");
        text.match_indices(&quoted).any(|(index, _)| {
            let before = text[..index].trim_end();
            before.ends_with("from") || before.ends_with("import") || before.ends_with("require(")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("dir");
        for (path, text) in files {
            let target = dir.path().join(path);
            fs::create_dir_all(target.parent().expect("parent")).expect("dir");
            fs::write(target, text).expect("write");
        }
        dir
    }

    fn detect(files: &[(&str, &str)], tests: &[&str]) -> Runner {
        let dir = project(files);
        let tests: Vec<String> = tests.iter().map(|file| (*file).to_owned()).collect();
        select_runner(MutationRunner::Auto, dir.path(), &tests)
    }

    #[test]
    fn an_explicit_config_value_wins_over_detection() {
        let dir = project(&[("test/a.test.ts", "import { test } from \"bun:test\";\n")]);
        let tests = vec!["test/a.test.ts".to_owned()];
        assert_eq!(
            select_runner(MutationRunner::NodeTest, dir.path(), &tests),
            Runner::NodeTest
        );
        assert_eq!(
            select_runner(MutationRunner::Vitest, dir.path(), &tests),
            Runner::Vitest
        );
        assert_eq!(
            select_runner(MutationRunner::Auto, dir.path(), &tests),
            Runner::BunTest
        );
    }

    #[test]
    fn a_node_test_import_selects_node_test() {
        let runner = detect(
            &[
                ("package.json", r#"{"name":"p"}"#),
                (
                    "test/a.test.ts",
                    "import assert from 'node:assert';\nimport { test } from 'node:test';\n",
                ),
            ],
            &["test/a.test.ts"],
        );
        assert_eq!(runner, Runner::NodeTest);
        let required = detect(
            &[(
                "test/a.test.cjs",
                "const { test } = require(\"node:test\");\n",
            )],
            &["test/a.test.cjs"],
        );
        assert_eq!(required, Runner::NodeTest);
    }

    #[test]
    fn a_vitest_dependency_wins_over_the_imports() {
        let runner = detect(
            &[
                ("package.json", r#"{"devDependencies":{"vitest":"^5.0.0"}}"#),
                ("test/a.test.ts", "import { test } from 'node:test';\n"),
            ],
            &["test/a.test.ts"],
        );
        assert_eq!(runner, Runner::Vitest);
    }

    #[test]
    fn a_vite_plus_dependency_selects_vitest_in_a_bun_project() {
        let runner = detect(
            &[
                (
                    "package.json",
                    r#"{"devDependencies":{"vite-plus":"1.8.0"}}"#,
                ),
                ("bun.lock", "{}"),
                ("a.test.ts", "test('x', () => {});\n"),
            ],
            &["a.test.ts"],
        );
        assert_eq!(runner, Runner::Vitest);
    }

    #[test]
    fn the_test_imports_win_over_a_vite_plus_dependency() {
        let runner = detect(
            &[
                (
                    "package.json",
                    r#"{"devDependencies":{"vite-plus":"1.8.0"}}"#,
                ),
                ("a.test.ts", "import { test } from 'node:test';\n"),
            ],
            &["a.test.ts"],
        );
        assert_eq!(runner, Runner::NodeTest);
    }

    #[test]
    fn a_vite_plus_test_import_counts_as_a_vitest_import() {
        let runner = detect(
            &[
                ("bun.lock", "{}"),
                ("a.test.ts", "import { test } from 'node:test';\n"),
                ("b.test.ts", "import { test } from 'vite-plus/test';\n"),
                ("c.test.ts", "import { test } from \"vite-plus/test\";\n"),
            ],
            &["a.test.ts", "b.test.ts", "c.test.ts"],
        );
        assert_eq!(runner, Runner::Vitest);
        assert!(!imports_runner(
            "import { defineConfig } from 'vite-plus';\n",
            Runner::Vitest
        ));
    }

    #[test]
    fn the_import_of_the_most_test_files_wins() {
        let runner = detect(
            &[
                ("a.test.ts", "import { test } from 'node:test';\n"),
                ("b.test.ts", "import { test } from 'bun:test';\n"),
                ("c.test.ts", "import { test } from 'bun:test';\n"),
            ],
            &["a.test.ts", "b.test.ts", "c.test.ts"],
        );
        assert_eq!(runner, Runner::BunTest);
        let tie = detect(
            &[
                ("a.test.ts", "import { test } from 'node:test';\n"),
                ("b.test.ts", "import { test } from 'vitest';\n"),
            ],
            &["a.test.ts", "b.test.ts"],
        );
        assert_eq!(tie, Runner::Vitest);
    }

    #[test]
    fn a_bun_root_file_or_a_node_test_script_decides_without_imports() {
        let bun = detect(
            &[("bun.lock", "{}"), ("a.test.ts", "test('x', () => {});\n")],
            &["a.test.ts"],
        );
        assert_eq!(bun, Runner::BunTest);
        let node = detect(
            &[(
                "package.json",
                r#"{"scripts":{"test":"node --test test/"}}"#,
            )],
            &[],
        );
        assert_eq!(node, Runner::NodeTest);
        assert_eq!(detect(&[("package.json", "{}")], &[]), Runner::Vitest);
    }

    #[test]
    fn a_borp_script_selects_node_test_without_imports() {
        for script in [
            "borp -p 'test/**/*.js'",
            "npm run lint && borp --coverage",
            "npx borp",
            "./node_modules/.bin/borp test/a.test.js",
            "pnpm exec borp -C",
            "yarn borp",
            "NODE_ENV=test npx -y borp",
            "cross-env CI=1 borp --coverage",
        ] {
            let manifest = format!(r#"{{"scripts":{{"test":{}}}}}"#, serde_json::json!(script));
            let runner = detect(
                &[
                    ("package.json", manifest.as_str()),
                    ("test/a.test.js", "test('x', () => {});\n"),
                ],
                &["test/a.test.js"],
            );
            assert_eq!(runner, Runner::NodeTest, "`{script}`");
        }
        let other = detect(
            &[(
                "package.json",
                r#"{"scripts":{"test":"borpx run","lint":"echo borp-check"}}"#,
            )],
            &[],
        );
        assert_eq!(other, Runner::Vitest);
        for script in ["echo borp", "npm i -g borp", "npm install borp && vitest"] {
            let manifest = format!(r#"{{"scripts":{{"test":{}}}}}"#, serde_json::json!(script));
            let runner = detect(&[("package.json", manifest.as_str())], &[]);
            assert_eq!(runner, Runner::Vitest, "`{script}`");
        }
    }

    #[test]
    fn a_specifier_in_a_string_is_not_an_import() {
        assert!(!imports_runner(
            "const name = \"node:test\";\n",
            Runner::NodeTest
        ));
        assert!(imports_runner(
            "import {\n  test,\n} from \"node:test\";\n",
            Runner::NodeTest
        ));
        assert!(imports_runner(
            "import test from 'node:test';\n",
            Runner::NodeTest
        ));
        assert!(imports_runner("import 'bun:test';\n", Runner::BunTest));
    }
}
