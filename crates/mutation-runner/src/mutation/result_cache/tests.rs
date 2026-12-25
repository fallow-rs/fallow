use crate::mutation::scheduler::MutantOutcomeFlags;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rustc_hash::FxHashMap;

use super::super::protocol::Capabilities;
use super::super::scheduler::{MutantOutcome, ScheduleTimings};
use super::*;

/// A project with one source file, one test file, one file that the test
/// reaches, one setup file, a lockfile and a runner config.
fn project(dir: &Path) {
    for (path, text) in [
        ("src/a.ts", "export const a = 1 + 1;\n"),
        ("src/dep.ts", "export const dep = 2;\n"),
        ("src/unrelated.ts", "export const other = 3;\n"),
        ("test/a.test.ts", "import { a } from '../src/a';\n"),
        ("test/setup.ts", "globalThis.ready = true;\n"),
        ("package-lock.json", "{\"lockfileVersion\":3}\n"),
        ("vitest.config.ts", "export default {};\n"),
        ("package.json", "{\"name\":\"fixture\"}\n"),
    ] {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

fn key_files() -> KeyFiles {
    KeyFiles {
        reach_files: vec!["src/a.ts".to_owned(), "src/dep.ts".to_owned()],
        test_file_reach: BTreeMap::from([("test/a.test.ts".to_owned(), vec![0, 1])]),
        support_files: vec!["test/setup.ts".to_owned()],
        runner_projects: Vec::new(),
        runner_config: None,
        imports_root_manifest: false,
        content_files: BTreeSet::new(),
        cache_key: MutationCacheKey::default(),
    }
}

fn open(root: &Path) -> ResultCache {
    ResultCache::open(&root.join(".fallow/mutation"), root, "vitest", key_files())
}

fn ready(runner: &str, runtime: &str) -> Ready {
    Ready {
        runner_version: runner.to_owned(),
        runtime_version: runtime.to_owned(),
        test_files: Vec::new(),
        capabilities: Capabilities::default(),
        notes: Vec::new(),
    }
}

fn mutant(id: &str) -> ScheduledMutant {
    ScheduledMutant {
        id: id.to_owned(),
        file: "src/a.ts".to_owned(),
        function: None,
        in_diff: false,
        policy: fallow_engine::mutation::Operator::ArithmeticOperator.policy(),
        priority_tier: fallow_engine::mutation::OperatorTier::Behavioral,
    }
}

/// The key of the standard query against the current files.
fn key(root: &Path) -> String {
    open(root).key(
        &ready("5.0.4", "v24.0.0"),
        &mutant("m1"),
        &["test/a.test.ts::adds".to_owned()],
        &["test/a.test.ts".to_owned()],
    )
}

fn edit(root: &Path, path: &str) {
    let file = root.join(path);
    let mut text = fs::read_to_string(&file).unwrap_or_default();
    text.push_str("// changed\n");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

#[test]
fn the_key_is_stable_when_no_key_part_changes() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let first = key(dir.path());
    assert_eq!(first, key(dir.path()), "a new cache gives the same key");
    edit(dir.path(), "src/unrelated.ts");
    assert_eq!(
        first,
        key(dir.path()),
        "a file outside the key parts does not change the key"
    );
}

/// The dry-run key part of the test file of the standard query.
fn env_part(root: &Path) -> String {
    open(root).test_env_part("test/a.test.ts")
}

#[test]
fn an_edit_of_the_snapshot_file_of_a_test_file_changes_its_key_parts() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(
        dir.path(),
        "test/__snapshots__/a.test.ts.snap",
        "exports[`a 1`] = `2`;\n",
    );
    let (key_before, env_before) = (key(dir.path()), env_part(dir.path()));
    edit(dir.path(), "test/__snapshots__/a.test.ts.snap");
    assert_ne!(key_before, key(dir.path()), "the result key");
    assert_ne!(env_before, env_part(dir.path()), "the dry-run key part");
    let (key_edited, env_edited) = (key(dir.path()), env_part(dir.path()));
    fs::remove_file(dir.path().join("test/__snapshots__/a.test.ts.snap")).unwrap();
    assert_ne!(key_edited, key(dir.path()), "the result key after a delete");
    assert_ne!(
        env_edited,
        env_part(dir.path()),
        "the dry-run key part after a delete"
    );
}

#[test]
fn a_test_file_at_the_root_keys_its_snapshot_file() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(dir.path(), "a.test.ts", "import { a } from './src/a';\n");
    let before = open(dir.path()).test_env_part("a.test.ts");
    write(
        dir.path(),
        "__snapshots__/a.test.ts.snap",
        "exports[`a 1`] = `2`;\n",
    );
    assert_ne!(before, open(dir.path()).test_env_part("a.test.ts"));
}

#[test]
fn a_snapshot_file_of_another_test_file_keeps_the_key_parts() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let (key_before, env_before) = (key(dir.path()), env_part(dir.path()));
    for path in [
        "test/__snapshots__/other.test.ts.snap",
        "src/__snapshots__/a.test.ts.snap",
        "test/a.test.ts.snap",
    ] {
        write(dir.path(), path, "exports[`b 1`] = `3`;\n");
        assert_eq!(key_before, key(dir.path()), "the result key ({path})");
        assert_eq!(
            env_before,
            env_part(dir.path()),
            "the dry-run key part ({path})"
        );
    }
}

#[test]
fn a_file_change_in_each_key_part_changes_the_key() {
    for (part, path) in [
        ("the mutated source file", "src/a.ts"),
        ("a covering test file", "test/a.test.ts"),
        ("a file that a covering test reaches", "src/dep.ts"),
        ("a runner setup file", "test/setup.ts"),
        ("the lockfile", "package-lock.json"),
        ("the runner config", "vitest.config.ts"),
        ("the package manifest", "package.json"),
        ("a new runner config file", "vite.config.mts"),
        ("a new lockfile", "pnpm-lock.yaml"),
        ("a new bun test config file", "bunfig.toml"),
        (
            "a bun test config file of the test folder",
            "test/bunfig.toml",
        ),
        (
            "a new snapshot file of a covering test file",
            "test/__snapshots__/a.test.ts.snap",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let before = key(dir.path());
        edit(dir.path(), path);
        assert_ne!(before, key(dir.path()), "{part} ({path})");
    }
}

/// A root manifest with each field that the key keeps and each field that
/// it leaves out.
const MANIFEST: &str = r##"{
  "name": "fixture",
  "version": "1.0.0",
  "description": "A fixture.",
  "keywords": ["fixture"],
  "author": "A. Author",
  "contributors": ["B. Author"],
  "maintainers": ["C. Author"],
  "license": "MIT",
  "homepage": "https://example.com",
  "bugs": "https://example.com/issues",
  "repository": "https://example.com/repo.git",
  "funding": "https://example.com/fund",
  "private": true,
  "publishConfig": { "access": "public" },
  "files": ["dist"],
  "engines": { "node": ">=20" },
  "scripts": { "build": "tsc", "test": "node --import tsx --test" },
  "type": "module",
  "main": "./dist/index.js",
  "imports": { "#lib": "./src/a.ts" },
  "exports": { ".": "./src/a.ts" },
  "dependencies": { "left-pad": "1.0.0" },
  "devDependencies": { "vitest": "4.0.0" },
  "workspaces": ["packages/*"],
  "jest": { "testTimeout": 1000 }
}
"##;

/// Replaces `from` with `to` in the root manifest.
fn edit_manifest(root: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(root.join("package.json")).unwrap();
    assert!(text.contains(from), "the manifest has {from}");
    fs::write(root.join("package.json"), text.replacen(from, to, 1)).unwrap();
}

#[test]
fn an_edit_of_a_manifest_field_that_no_test_run_reads_keeps_the_key() {
    for (field, from, to) in [
        ("keywords", r#"["fixture"]"#, r#"["fixture", "test"]"#),
        ("author", "A. Author", "D. Author"),
        ("contributors", "B. Author", "E. Author"),
        ("maintainers", "C. Author", "F. Author"),
        ("license", "MIT", "ISC"),
        ("homepage", "https://example.com\"", "https://example.org\""),
        ("bugs", "example.com/issues", "example.org/issues"),
        ("repository", "example.com/repo.git", "example.org/repo.git"),
        ("funding", "example.com/fund", "example.org/fund"),
        ("private", "true", "false"),
        ("publishConfig", r#""public""#, r#""restricted""#),
        ("files", r#"["dist"]"#, r#"["dist", "lib"]"#),
        (
            "a script that runs no node --test",
            r#""tsc""#,
            r#""tsc -b""#,
        ),
        ("the layout", "\n  \"type\"", "\n\n    \"type\""),
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        write(dir.path(), "package.json", MANIFEST);
        let before = key(dir.path());
        edit_manifest(dir.path(), from, to);
        assert_eq!(before, key(dir.path()), "an edit of {field}");
    }
}

#[test]
fn an_edit_of_a_manifest_field_that_a_test_run_reads_changes_the_key() {
    for (field, from, to) in [
        ("name", r#""fixture""#, r#""renamed""#),
        ("version", r#""1.0.0""#, r#""1.0.1""#),
        ("description", "A fixture.", "Another fixture."),
        ("engines", ">=20", ">=22"),
        ("type", r#""module""#, r#""commonjs""#),
        ("main", "./dist/index.js", "./dist/main.js"),
        ("imports", r##""#lib""##, r##""#util""##),
        (
            "exports",
            r#"{ ".": "./src/a.ts" }"#,
            r#"{ ".": "./src/b.ts" }"#,
        ),
        ("dependencies", r#""1.0.0" }"#, r#""1.0.1" }"#),
        ("devDependencies", r#""4.0.0""#, r#""4.0.1""#),
        ("workspaces", r#""packages/*""#, r#""apps/*""#),
        ("jest", "1000", "2000"),
        ("the flags of node --test", "--import tsx", "--import jiti"),
        ("a new field", r#""type""#, r#""ava": {}, "type""#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        write(dir.path(), "package.json", MANIFEST);
        let before = key(dir.path());
        edit_manifest(dir.path(), from, to);
        assert_ne!(before, key(dir.path()), "an edit of {field}");
    }
}

#[test]
fn a_new_left_out_field_between_kept_fields_keeps_the_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(
        dir.path(),
        "package.json",
        r#"{"name":"a","private":true,"type":"module","devDependencies":{},"dependencies":{}}"#,
    );
    let before = key(dir.path());
    edit_manifest(
        dir.path(),
        r#""private":true,"#,
        r#""private":true,"license":"MIT","#,
    );
    assert_eq!(before, key(dir.path()));
}

#[test]
fn a_keyed_module_that_imports_the_manifest_keeps_each_field_in_the_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(dir.path(), "package.json", MANIFEST);
    let key = |root: &Path| {
        let files = KeyFiles {
            imports_root_manifest: true,
            ..key_files()
        };
        ResultCache::open(&root.join(".fallow/mutation"), root, "vitest", files).key(
            &ready("5.0.4", "v24.0.0"),
            &mutant("m1"),
            &["test/a.test.ts::adds".to_owned()],
            &["test/a.test.ts".to_owned()],
        )
    };
    let before = key(dir.path());
    edit_manifest(dir.path(), r#""MIT""#, r#""ISC""#);
    assert_ne!(before, key(dir.path()));
}

#[test]
fn a_manifest_that_maps_an_import_to_itself_keeps_each_field_in_the_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(dir.path(), "package.json", MANIFEST);
    edit_manifest(
        dir.path(),
        r##""#lib": "./src/a.ts""##,
        r##""#lib": "./src/a.ts", "#pkg": { "default": "./package.json" }"##,
    );
    let before = key(dir.path());
    edit_manifest(dir.path(), r#""MIT""#, r#""ISC""#);
    assert_ne!(before, key(dir.path()));
}

#[test]
fn a_manifest_that_does_not_parse_keys_on_its_bytes() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(dir.path(), "package.json", "{ \"version\": \"1.0.0\",\n");
    let before = key(dir.path());
    edit_manifest(dir.path(), "1.0.0", "1.0.1");
    assert_ne!(before, key(dir.path()));
}

const BUN_LOCK: &str = r#"{
  "lockfileVersion": 1,
  "workspaces": {
    "": { "name": "root", "devDependencies": { "left-pad": "^1.0.0" } },
    "packages/core": {
      "name": "@x/core",
      "version": "2.0.0",
      "dependencies": { "is-odd": "^3.0.0" },
    },
    "packages/app": {
      "name": "@x/app",
      "version": "2.0.0",
      "dependencies": { "@x/core": "2.0.0" },
    },
  },
  "packages": {
    "@x/app": ["@x/app@workspace:packages/app"],
    "@x/core": ["@x/core@workspace:packages/core"],
    "is-odd": ["is-odd@3.0.1", "", {}, "sha512-a"],
  }
}
"#;

const NPM_LOCK: &str = r#"{
  "name": "root",
  "version": "2.0.0",
  "lockfileVersion": 3,
  "packages": {
    "": { "name": "root", "version": "2.0.0", "workspaces": ["packages/*"] },
    "node_modules/@x/core": { "resolved": "packages/core", "link": true },
    "node_modules/is-odd": { "version": "3.0.1", "integrity": "sha512-a" },
    "packages/core": {
      "name": "@x/core",
      "version": "2.0.0",
      "dependencies": { "is-odd": "^3.0.0" }
    },
    "packages/app": {
      "name": "@x/app",
      "version": "2.0.0",
      "dependencies": { "@x/core": "2.0.0" }
    },
    "packages/core/node_modules/left-pad": { "version": "1.3.0" }
  }
}
"#;

/// The keys before and after each occurrence of `from` in the lockfile
/// `name` with the content `text` becomes `to`.
fn lockfile_keys(name: &str, text: &str, from: &str, to: &str) -> (String, String) {
    assert!(text.contains(from), "{name} has {from}");
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    fs::remove_file(dir.path().join("package-lock.json")).unwrap();
    write(dir.path(), name, text);
    let before = key(dir.path());
    write(dir.path(), name, &text.replace(from, to));
    (before, key(dir.path()))
}

#[test]
fn a_release_of_a_workspace_package_keeps_the_key() {
    for (name, text) in [
        ("bun.lock", BUN_LOCK),
        ("package-lock.json", NPM_LOCK),
        ("npm-shrinkwrap.json", NPM_LOCK),
    ] {
        let (before, after) = lockfile_keys(name, text, "\"2.0.0\"", "\"2.1.0\"");
        assert_eq!(before, after, "{name}");
    }
}

#[test]
fn a_change_of_a_resolved_package_changes_the_key() {
    for (name, text, from, to) in [
        ("bun.lock", BUN_LOCK, "is-odd@3.0.1", "is-odd@3.0.2"),
        ("bun.lock", BUN_LOCK, "sha512-a", "sha512-b"),
        ("bun.lock", BUN_LOCK, "\"^3.0.0\"", "\"^3.0.1\""),
        (
            "bun.lock",
            BUN_LOCK,
            "@x/core@workspace:packages/core",
            "@x/core@2.0.0",
        ),
        ("package-lock.json", NPM_LOCK, "\"3.0.1\"", "\"3.0.2\""),
        ("package-lock.json", NPM_LOCK, "\"1.3.0\"", "\"1.3.1\""),
        ("package-lock.json", NPM_LOCK, "\"^3.0.0\"", "\"^3.0.1\""),
        ("package-lock.json", NPM_LOCK, "true", "false"),
        (
            "package-lock.json",
            NPM_LOCK,
            "\"name\": \"@x/core\"",
            "\"name\": \"@x/other\"",
        ),
    ] {
        let (before, after) = lockfile_keys(name, text, from, to);
        assert_ne!(before, after, "{name}: {from} to {to}");
    }
}

#[test]
fn the_range_of_a_dependency_that_is_not_linked_is_a_key_part() {
    let bun = BUN_LOCK.replace("@x/core@workspace:packages/core", "@x/core@2.0.0");
    let npm = NPM_LOCK.replace("\"link\": true", "\"version\": \"1.0.0\"");
    for (name, text) in [("bun.lock", &bun), ("package-lock.json", &npm)] {
        let range = "\"@x/core\": \"2.0.0\"";
        let (before, after) = lockfile_keys(name, text, range, "\"@x/core\": \"^2.0.0\"");
        assert_ne!(before, after, "{name}");
    }
}

#[test]
fn a_lockfile_of_an_unexpected_form_keys_on_its_bytes() {
    let conflict = |text: &str| format!("<<<<<<< HEAD\n{text}");
    let duplicate = |text: &str| text.replacen('{', "{ \"packages\": {},", 1);
    let bun_version =
        |text: &str| text.replace("\"lockfileVersion\": 1", "\"lockfileVersion\": 99");
    let npm_version =
        |text: &str| text.replace("\"lockfileVersion\": 3", "\"lockfileVersion\": 99");
    for (name, text) in [
        ("bun.lock", conflict(BUN_LOCK)),
        ("bun.lock", duplicate(BUN_LOCK)),
        ("bun.lock", bun_version(BUN_LOCK)),
        ("package-lock.json", conflict(NPM_LOCK)),
        ("package-lock.json", duplicate(NPM_LOCK)),
        ("package-lock.json", npm_version(NPM_LOCK)),
        ("pnpm-lock.yaml", "version: \"2.0.0\"\n".to_owned()),
        ("yarn.lock", "version \"2.0.0\"\n".to_owned()),
    ] {
        let (before, after) = lockfile_keys(name, &text, "\"2.0.0\"", "\"2.1.0\"");
        assert_ne!(before, after, "{name}: {text}");
    }
}

#[test]
fn a_lockfile_in_a_parent_directory_is_a_key_part() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("packages/app");
    project(&root);
    fs::remove_file(root.join("package-lock.json")).unwrap();
    fs::write(dir.path().join("pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();
    let before = key(&root);
    edit(dir.path(), "pnpm-lock.yaml");
    assert_ne!(before, key(&root), "the workspace lockfile above the root");
    write(&root, "yarn.lock", "");
    let before = key(&root);
    edit(dir.path(), "pnpm-lock.yaml");
    assert_ne!(before, key(&root), "also when the root has a lockfile");
}

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// A tsconfig chain: the root config extends a relative base (with a
/// comment and without the `.json` extension), the base extends a package
/// config, and an array entry extends a second relative config.
fn tsconfig_chain(root: &Path) {
    write(
        root,
        "tsconfig.json",
        "{\n  // the shared options\n  \"extends\": [\"./configs/base\", \"./configs/paths.json\"],\n}\n",
    );
    write(
        root,
        "configs/base.json",
        "{ \"extends\": \"@acme/tsconfig/strict.json\" }\n",
    );
    write(root, "configs/paths.json", "{ \"compilerOptions\": {} }\n");
    write(
        root,
        "node_modules/@acme/tsconfig/strict.json",
        "{ \"extends\": \"./base.json\", \"compilerOptions\": { \"strict\": true } }\n",
    );
    write(
        root,
        "node_modules/@acme/tsconfig/base.json",
        "{ \"compilerOptions\": {} }\n",
    );
}

#[test]
fn a_change_to_a_config_that_tsconfig_extends_changes_the_key() {
    for path in [
        "configs/base.json",
        "configs/paths.json",
        "node_modules/@acme/tsconfig/strict.json",
        "node_modules/@acme/tsconfig/base.json",
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        tsconfig_chain(dir.path());
        let before = key(dir.path());
        edit(dir.path(), path);
        assert_ne!(before, key(dir.path()), "{path}");
    }
}

#[test]
fn a_tsconfig_extends_cycle_ends() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    write(
        dir.path(),
        "tsconfig.json",
        "{ \"extends\": \"./a.json\" }\n",
    );
    write(
        dir.path(),
        "a.json",
        "{ \"extends\": \"./tsconfig.json\" }\n",
    );
    let before = key(dir.path());
    edit(dir.path(), "a.json");
    assert_ne!(before, key(dir.path()));
}

#[test]
fn the_runner_name_changes_the_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let tests = ["test/a.test.ts::adds".to_owned()];
    let files = ["test/a.test.ts".to_owned()];
    let key = |runner: &str| {
        ResultCache::open(
            &dir.path().join(".fallow/mutation"),
            dir.path(),
            runner,
            key_files(),
        )
        .key(&ready("24.0.0", "24.0.0"), &mutant("m1"), &tests, &files)
    };
    assert_ne!(
        key("vitest"),
        key("node-test"),
        "a result of one runner never answers a run of another runner"
    );
}

#[test]
fn each_query_part_changes_the_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let tests = ["test/a.test.ts::adds".to_owned()];
    let files = ["test/a.test.ts".to_owned()];
    let base = cache.key(&ready("5.0.4", "v24.0.0"), &mutant("m1"), &tests, &files);
    let other_tests = [
        "test/a.test.ts::adds".to_owned(),
        "test/a.test.ts::subtracts".to_owned(),
    ];
    let variants = [
        (
            "the mutant id",
            cache.key(&ready("5.0.4", "v24.0.0"), &mutant("m2"), &tests, &files),
        ),
        (
            "the covering tests",
            cache.key(
                &ready("5.0.4", "v24.0.0"),
                &mutant("m1"),
                &other_tests,
                &files,
            ),
        ),
        (
            "the covering test files",
            cache.key(
                &ready("5.0.4", "v24.0.0"),
                &mutant("m1"),
                &tests,
                &["test/a.test.ts".to_owned(), "test/b.test.ts".to_owned()],
            ),
        ),
        (
            "the runner version",
            cache.key(&ready("5.0.5", "v24.0.0"), &mutant("m1"), &tests, &files),
        ),
        (
            "the runtime version",
            cache.key(&ready("5.0.4", "v24.1.0"), &mutant("m1"), &tests, &files),
        ),
    ];
    for (part, variant) in variants {
        assert_ne!(base, variant, "{part}");
    }
    let reversed = [other_tests[1].clone(), other_tests[0].clone()];
    assert_eq!(
        cache.key(
            &ready("5.0.4", "v24.0.0"),
            &mutant("m1"),
            &other_tests,
            &files
        ),
        cache.key(&ready("5.0.4", "v24.0.0"), &mutant("m1"), &reversed, &files),
        "the test order does not change the key"
    );
}

fn outcome(results: &[(&str, MutantStatus, bool)], keys: &[(&str, &str)]) -> ScheduleOutcome {
    ScheduleOutcome {
        overlay_results: FxHashMap::default(),
        test_files: FxHashMap::default(),
        duplicate_test_ids: Vec::new(),
        dry_run_reused: 0,
        dry_run_missed: 0,
        dry_run_miss_reasons: BTreeMap::new(),
        dry_run_entries: Vec::new(),
        reach: None,
        reach_audit: None,
        interrupted: false,
        ready: None,
        results: results
            .iter()
            .map(|&(id, status, cached)| {
                (
                    id.to_owned(),
                    MutantOutcome {
                        flags: MutantOutcomeFlags::empty()
                            .with_value(MutantOutcomeFlags::CACHED, cached),
                        verdict: MutantVerdict::Settled(SettledVerdict::from_store(
                            status,
                            Killers {
                                killed_by: (status == MutantStatus::Killed)
                                    .then(|| "test/a.test.ts::adds".to_owned()),
                                ..Killers::default()
                            },
                        )),
                        prune_reason: None,
                        covering_tests: vec!["test/a.test.ts::adds".to_owned()],
                        duration_ms: Some(7),
                        attempts: Vec::new(),
                        timeout_cause: None,
                        failure_kind: None,
                    },
                )
            })
            .collect(),
        baseline_failures: Vec::new(),
        lost_coverage: crate::mutation::scheduler::LostCoverage::default(),
        unloaded_paths: Vec::new(),
        undiscovered_test_files: Vec::new(),
        findings: Vec::new(),
        unretried: Vec::new(),
        capped: BTreeMap::new(),
        timings: ScheduleTimings::default(),
        workers: 1,
        cache_keys: keys
            .iter()
            .map(|&(id, key)| (id.to_owned(), key.to_owned()))
            .collect::<FxHashMap<_, _>>(),
        promoted: Vec::new(),
        targets: Vec::new(),
        worker_modes: None,
    }
}

#[test]
fn killed_survived_and_confirmed_timeout_results_are_stored_with_the_not_keyed_limit() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let mut run = outcome(
        &[
            ("killed", MutantStatus::Killed, false),
            ("survived", MutantStatus::Survived, false),
            ("unretried", MutantStatus::Survived, false),
            ("timeout", MutantStatus::Timeout, false),
            ("unretried_timeout", MutantStatus::Timeout, false),
            ("pending", MutantStatus::Pending, false),
            ("flaky", MutantStatus::Flaky, false),
            ("error", MutantStatus::RuntimeError, false),
        ],
        &[
            ("killed", "k1"),
            ("survived", "k2"),
            ("unretried", "k3"),
            ("timeout", "k4"),
            ("unretried_timeout", "k5"),
            ("pending", "k6"),
            ("flaky", "k7"),
            ("error", "k8"),
        ],
    );
    run.results.get_mut("timeout").unwrap().timeout_cause = Some(MutantTimeoutCause::LoopCheck);
    run.results
        .get_mut("unretried_timeout")
        .unwrap()
        .timeout_cause = Some(MutantTimeoutCause::Clock);
    run.unretried = vec!["unretried".to_owned(), "unretried_timeout".to_owned()];
    assert_eq!(cache.record(&run), CacheCounts { hits: 0, stored: 3 });
    cache.save().unwrap();

    let file: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.path().join(".fallow/mutation/results.json")).unwrap(),
    )
    .unwrap();
    let entries = file["entries"].as_object().unwrap();
    assert_eq!(
        entries.keys().collect::<Vec<_>>(),
        ["killed", "survived", "timeout"],
        "a pending, flaky, runtime error, or unretried result is not stored"
    );
    assert_eq!(
        entries["killed"]["not_keyed"],
        serde_json::json!(["dynamic-imports", "file-reads"])
    );
    assert!(entries["killed"].get("timeout_cause").is_none());
    assert_eq!(entries["timeout"]["timeout_cause"], "loop_check");

    let reopened = open(dir.path());
    let hit = reopened.get("killed", "k1").expect("a hit");
    assert_eq!(hit.status(), MutantStatus::Killed);
    assert_eq!(
        hit.killed_by().map(String::as_str),
        Some("test/a.test.ts::adds")
    );
    assert_eq!(hit.duration_ms, Some(7));
    assert_eq!(hit.timeout_cause, None);
    let timeout_hit = reopened.get("timeout", "k4").expect("a timeout hit");
    assert_eq!(timeout_hit.status(), MutantStatus::Timeout);
    assert_eq!(
        timeout_hit.timeout_cause,
        Some(MutantTimeoutCause::LoopCheck)
    );
    assert!(
        reopened.get("killed", "other key").is_none(),
        "a key change is a miss"
    );
    assert!(reopened.get("unknown", "k1").is_none());
    crate::mutation::id_epoch::change_store_epoch(
        &dir.path().join(".fallow/mutation/results.json"),
    );
    assert!(open(dir.path()).get("killed", "k1").is_none());
}

#[test]
fn confirmed_timeouts_are_cached_while_unretried_timeouts_stay_uncached() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let mut run = outcome(
        &[
            ("confirmed_loop", MutantStatus::Timeout, false),
            ("confirmed_clock", MutantStatus::Timeout, false),
            ("unretried_timeout", MutantStatus::Timeout, false),
            ("matrix_timeout", MutantStatus::Timeout, false),
            ("targets_timeout", MutantStatus::Timeout, false),
            ("targets_first_timeout", MutantStatus::Timeout, false),
        ],
        &[
            ("confirmed_loop", "k1"),
            ("confirmed_clock", "k2"),
            ("unretried_timeout", "k3"),
            ("matrix_timeout", "matrix:k4"),
            ("targets_timeout", "targets:abc:k5"),
            ("targets_first_timeout", "targets-first:abc:k6"),
        ],
    );
    run.results.get_mut("confirmed_loop").unwrap().timeout_cause =
        Some(MutantTimeoutCause::LoopCheck);
    let clock_entry = run.results.get_mut("confirmed_clock").unwrap();
    clock_entry.timeout_cause = Some(MutantTimeoutCause::Clock);
    clock_entry.flags = clock_entry.flags.with(MutantOutcomeFlags::RETRIED);
    run.results
        .get_mut("unretried_timeout")
        .unwrap()
        .timeout_cause = Some(MutantTimeoutCause::Clock);
    run.results.get_mut("matrix_timeout").unwrap().timeout_cause = Some(MutantTimeoutCause::Clock);
    run.results
        .get_mut("targets_timeout")
        .unwrap()
        .timeout_cause = Some(MutantTimeoutCause::Clock);
    run.results
        .get_mut("targets_first_timeout")
        .unwrap()
        .timeout_cause = Some(MutantTimeoutCause::Clock);
    run.unretried = vec!["unretried_timeout".to_owned()];

    assert_eq!(cache.record(&run), CacheCounts { hits: 0, stored: 2 });
    cache.save().unwrap();

    let file: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.path().join(".fallow/mutation/results.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(file["format_version"], FORMAT_VERSION);
    let entries = file["entries"].as_object().unwrap();
    assert_eq!(
        entries.keys().collect::<Vec<_>>(),
        ["confirmed_clock", "confirmed_loop"]
    );
    assert_eq!(entries["confirmed_loop"]["timeout_cause"], "loop_check");
    assert!(entries["confirmed_loop"].get("retried").is_none());
    assert_eq!(entries["confirmed_clock"]["timeout_cause"], "clock");
    assert_eq!(entries["confirmed_clock"]["retried"], true);

    let reopened = open(dir.path());
    let loop_hit = reopened.get("confirmed_loop", "k1").expect("loop hit");
    assert_eq!(loop_hit.status(), MutantStatus::Timeout);
    assert!(!loop_hit.retried);
    assert_eq!(loop_hit.timeout_cause, Some(MutantTimeoutCause::LoopCheck));
    let clock_hit = reopened.get("confirmed_clock", "k2").expect("clock hit");
    assert_eq!(clock_hit.status(), MutantStatus::Timeout);
    assert!(clock_hit.retried);
    assert_eq!(clock_hit.timeout_cause, Some(MutantTimeoutCause::Clock));
    assert!(reopened.get("unretried_timeout", "k3").is_none());
    assert!(reopened.get("matrix_timeout", "matrix:k4").is_none());
    assert!(reopened.get("targets_timeout", "targets:abc:k5").is_none());
    assert!(
        reopened
            .get("targets_first_timeout", "targets-first:abc:k6")
            .is_none()
    );
}

#[test]
fn a_cached_result_is_not_stored_again() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let run = outcome(&[("hit", MutantStatus::Killed, true)], &[]);
    assert_eq!(cache.record(&run), CacheCounts { hits: 1, stored: 0 });
}

#[test]
fn a_damaged_or_foreign_cache_file_gives_an_empty_cache() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let file = dir.path().join(".fallow/mutation/results.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let document = |format, status| {
        serde_json::json!({
            "format_version": format, "id_epoch": fallow_engine::mutation::IdEpoch::CURRENT.0,
            "generation": 1,
            "entries": {"m1": {"key": "k", "status": status, "not_keyed": [], "generation": 1}}
        })
        .to_string()
    };
    for text in [
        "not json".to_owned(),
        document(99, "killed"),
        document(FORMAT_VERSION - 1, "killed"),
        document(FORMAT_VERSION, "flaky"),
        document(FORMAT_VERSION, "pending"),
        document(FORMAT_VERSION, "runtime_error"),
        document(FORMAT_VERSION, "timeout"),
    ] {
        fs::write(&file, &text).unwrap();
        assert!(open(dir.path()).get("m1", "k").is_none(), "{text}");
    }
}

#[test]
fn the_least_recently_used_entries_leave_above_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let mut cache = open(dir.path());
    cache.max_entries = 2;
    cache.record(&outcome(
        &[
            ("old", MutantStatus::Killed, false),
            ("used", MutantStatus::Killed, false),
        ],
        &[("old", "k1"), ("used", "k2")],
    ));
    cache.save().unwrap();

    let mut cache = open(dir.path());
    cache.max_entries = 2;
    assert!(cache.get("used", "k2").is_some());
    cache.record(&outcome(
        &[("new", MutantStatus::Survived, false)],
        &[("new", "k3")],
    ));
    cache.save().unwrap();

    let cache = open(dir.path());
    assert!(cache.get("old", "k1").is_none(), "the oldest entry left");
    assert!(cache.get("used", "k2").is_some(), "a hit keeps an entry");
    assert!(cache.get("new", "k3").is_some());
}

#[test]
fn matrix_cache_roundtrip_keeps_complete_killers_and_rejects_partial_evidence() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let mut run = outcome(
        &[
            ("m1", MutantStatus::Killed, false),
            ("m2", MutantStatus::Killed, false),
        ],
        &[("m1", "matrix:k1"), ("m2", "matrix:k2")],
    );
    let first = run.results.get_mut("m1").unwrap();
    first.verdict = MutantVerdict::Settled(SettledVerdict::from_store(
        MutantStatus::Killed,
        Killers {
            killed_by: Some("test/a.test.ts::adds".to_owned()),
            killing_tests: vec![
                "test/a.test.ts::adds".to_owned(),
                "test/a.test.ts::again".to_owned(),
            ],
            is_matrix_complete: true,
        },
    ));
    cache.record(&run);
    cache.save().unwrap();
    let next = open(dir.path());
    let hit = next.get("m1", "matrix:k1").unwrap();
    assert_eq!(
        hit.killing_tests(),
        ["test/a.test.ts::adds", "test/a.test.ts::again"]
    );
    assert!(hit.is_matrix_complete());
    assert!(next.get("m1", "k1").is_none());
    assert!(next.get("m2", "matrix:k2").is_none());
}

#[test]
fn incomplete_target_evidence_never_replaces_a_cache_entry() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    cache.record(&outcome(
        &[("m1", MutantStatus::Killed, false)],
        &[("m1", "k1")],
    ));
    cache.save().unwrap();
    let cache = open(dir.path());
    cache.record(&outcome(
        &[("m1", MutantStatus::Killed, false)],
        &[("m1", "targets:abc:k1")],
    ));
    cache.save().unwrap();
    let next = open(dir.path());
    assert!(next.get("m1", "targets:abc:k1").is_none());
    assert!(
        next.get("m1", "k1").is_some(),
        "the normal entry stays in place"
    );
}

#[test]
fn the_key_changes_with_the_runner_project_selection() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let root = dir.path();
    let key_for = |projects: &[&str]| {
        let files = KeyFiles {
            runner_projects: projects.iter().map(|&name| name.to_owned()).collect(),
            ..key_files()
        };
        ResultCache::open(&root.join(".fallow/mutation"), root, "vitest", files).key(
            &ready("5.0.4", "v24.0.0"),
            &mutant("m1"),
            &["test/a.test.ts::adds".to_owned()],
            &["test/a.test.ts".to_owned()],
        )
    };
    assert_eq!(key_for(&[]), key(root), "no selection keeps the old key");
    assert_ne!(key_for(&["unit"]), key_for(&[]));
    assert_ne!(key_for(&["unit"]), key_for(&["api"]));
    assert_ne!(key_for(&["a", "b"]), key_for(&["ab"]));
}

#[test]
fn the_key_changes_with_the_selected_runner_config() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let root = dir.path();
    write(
        root,
        "config/a.mjs",
        "import './b.mjs';\nexport default {};\n",
    );
    write(
        root,
        "config/b.mjs",
        "import './a.mjs';\nexport default {};\n",
    );
    let support = vec!["config/a.mjs".to_owned(), "config/b.mjs".to_owned()];
    let key_for = |selected: Option<&str>| {
        let files = KeyFiles {
            support_files: support.clone(),
            runner_config: selected.map(str::to_owned),
            ..key_files()
        };
        ResultCache::open(&root.join(".fallow/mutation"), root, "vitest", files).key(
            &ready("5.0.4", "v24.0.0"),
            &mutant("m1"),
            &["test/a.test.ts::adds".to_owned()],
            &["test/a.test.ts".to_owned()],
        )
    };
    assert_ne!(key_for(Some("config/a.mjs")), key_for(Some("config/b.mjs")));
    assert_ne!(key_for(Some("config/a.mjs")), key_for(None));
}

/// Each field of `MutationRunOptions` and its effect on the result key. The
/// destructure has no `..`, so a new field does not compile until it has a
/// line here. A field that changes which tests run, or how they run, must
/// reach the key, or a cached result of other tests comes back.
#[test]
fn each_run_option_has_a_result_key_decision() {
    let crate::mutation::MutationRunOptions {
        // Not keyed: they select the plan. `key` hashes the mutant, its
        // file, its tests and each file that the tests reach.
        analysis: _,
        scope: _,
        operators: _,
        allow_side_effects: _,
        max_mutants: _,
        mutants_per_line: _,
        function_scope: _,
        mutant_ids: _,
        // Not keyed: only a plan reads it.
        skipped: _,
        // Not keyed: they add mutants to the plan. `key` hashes the mutant
        // id, which hashes the text of the authored edit.
        authored: _,
        // Keyed: `job_key` adds the `matrix:`, `targets:` or `targets-first:`
        // prefix.
        kill_matrix: _,
        kill_matrix_targets: _,
        kill_matrix_full: _,
        // Keyed: `job_key` adds the `retry-covering:` prefix when the narrow
        // retry leaves out tests of the files.
        retry_scope: _,
        // Not keyed: the cache never stores a mutant that the cap cut.
        mutant_time_cap: _,
        // Not keyed: a test that the second dry run drops leaves the
        // covering tests, and `key` hashes the covering tests.
        repeat_dry_run: _,
        // The result key includes each covering test of the selected scope.
        dry_run_scope: _,
        // Keyed: `key` holds the runtime version of the companion.
        runtime: _,
        // Keyed: `key_files` adds the file to the support files.
        runner_config: _,
        // Keyed: `keys_only` feeds the selection.
        runner_projects: _,
        // Not keyed: they schedule the run and do not change a result.
        concurrency: _,
        time_budget: _,
        runner_timeout: _,
        // Not keyed: worktree guards, checked before the run.
        allow_dirty: _,
        test_changes_only: _,
        output_paths: _,
        // Not keyed: they run after the stored results. The type check
        // before the tests reads no mutant with a stored result.
        typecheck: _,
        record_args: _,
        divergences: _,
        survivor_causes: _,
        // Not keyed: it selects dry-run files. The covering tests of a mutant
        // are in the key.
        reach_selection: _,
        reach_selection_source: _,
        // Not keyed: the journal reads its own header.
        resume: _,
        // Not keyed: skipped static mutants are pruned before cache lookup and
        // never read or write cached entries.
        ignore_static: _,
    } = crate::mutation::MutationRunOptions::default();
}

/// The cache file is a path in the checkout. A named pipe there gives an
/// empty cache and the open does not wait for a writer.
#[cfg(unix)]
#[test]
fn a_cache_file_that_is_not_a_regular_file_gives_an_empty_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    project(&root);
    let cache_dir = root.join(".fallow/mutation");
    fs::create_dir_all(&cache_dir).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(cache_dir.join(RESULT_CACHE_FILE))
        .status()
        .expect("run mkfifo");
    assert!(made.success());
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(open(&root).get("m1", "k").is_none());
    });
    let empty = receive
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the open does not wait for a writer");
    assert!(empty);
}

#[test]
fn the_default_snapshot_path_is_in_the_folder_of_the_test_file() {
    assert_eq!(
        snapshot_path("src/a/b.test.ts"),
        "src/a/__snapshots__/b.test.ts.snap"
    );
    assert_eq!(snapshot_path("b.test.ts"), "__snapshots__/b.test.ts.snap");
}

#[test]
fn an_edit_of_a_vite_env_file_changes_both_result_and_reach_keys() {
    for name in [".env", ".env.local", ".env.test", ".env.test.local"] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let (key_absent, env_absent) = (key(dir.path()), env_part(dir.path()));
        write(dir.path(), name, "VITE_FAST=no\n");
        let (key_created, env_created) = (key(dir.path()), env_part(dir.path()));
        assert_ne!(
            key_absent, key_created,
            "creating {name} changes result key"
        );
        assert_ne!(
            env_absent, env_created,
            "creating {name} changes reach env part"
        );
        write(dir.path(), name, "VITE_FAST=yes\n");
        let (key_edited, env_edited) = (key(dir.path()), env_part(dir.path()));
        assert_ne!(key_created, key_edited, "editing {name} changes result key");
        assert_ne!(
            env_created, env_edited,
            "editing {name} changes reach env part"
        );
        fs::remove_file(dir.path().join(name)).unwrap();
        assert_eq!(
            key_absent,
            key(dir.path()),
            "deleting {name} restores result key"
        );
        assert_eq!(
            env_absent,
            env_part(dir.path()),
            "deleting {name} restores reach env part"
        );
    }
}

#[test]
fn overlay_cache_key_and_record_rules() {
    use super::super::scheduler::{OverlayOutcome, overlay_entry_id};

    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cache = open(dir.path());
    let ready_info = ready("5.0.4", "24.1.0");
    let tests = vec!["test/a.test.ts::adds".to_owned()];
    let test_files = vec!["test/a.test.ts".to_owned()];
    let patch_a = "a".repeat(64);
    let patch_b = "b".repeat(64);

    let key_a = cache.overlay_key(&ready_info, "src/a.ts", &patch_a, &tests, &test_files);
    let key_b = cache.overlay_key(&ready_info, "src/a.ts", &patch_b, &tests, &test_files);
    let mutant_key = cache.key(&ready_info, &mutant("m1"), &tests, &test_files);
    assert_ne!(key_a, key_b, "patch digest changes key");
    assert_ne!(key_a, mutant_key, "overlay key never equals mutant key");

    let mut sched = outcome(&[], &[]);
    let make = |status, retried, patch: &str, key: Option<String>| OverlayOutcome {
        verdict: MutantVerdict::Settled(SettledVerdict::from_store(
            status,
            Killers {
                killed_by: (status == MutantStatus::Killed)
                    .then(|| "test/a.test.ts::adds".to_owned()),
                ..Killers::default()
            },
        )),
        covering_tests: tests.clone(),
        cached: false,
        resumed: false,
        retried,
        patch_sha256: patch.to_owned(),
        cache_key: key,
    };
    sched.overlay_results.insert(
        "killed".to_owned(),
        make(MutantStatus::Killed, false, &patch_a, Some(key_a.clone())),
    );
    sched.overlay_results.insert(
        "survived-confirmed".to_owned(),
        make(MutantStatus::Survived, true, &patch_b, Some(key_b.clone())),
    );
    let patch_c = "c".repeat(64);
    sched.overlay_results.insert(
        "survived-unretried".to_owned(),
        make(
            MutantStatus::Survived,
            false,
            &patch_c,
            Some("key-c".to_owned()),
        ),
    );
    let patch_d = "d".repeat(64);
    sched.overlay_results.insert(
        "timeout".to_owned(),
        make(
            MutantStatus::Timeout,
            true,
            &patch_d,
            Some("key-d".to_owned()),
        ),
    );
    let patch_e = "e".repeat(64);
    sched.overlay_results.insert(
        "flaky".to_owned(),
        make(
            MutantStatus::Flaky,
            true,
            &patch_e,
            Some("key-e".to_owned()),
        ),
    );

    let counts = cache.record(&sched);
    assert_eq!(counts.stored, 2);
    cache.save().unwrap();

    let reopened = open(dir.path());
    let killed = reopened
        .get(&overlay_entry_id(&patch_a), &key_a)
        .expect("killed overlay stored");
    assert_eq!(killed.status(), MutantStatus::Killed);
    let survived = reopened
        .get(&overlay_entry_id(&patch_b), &key_b)
        .expect("confirmed survived overlay stored");
    assert_eq!(survived.status(), MutantStatus::Survived);
    assert!(survived.retried);
    assert!(reopened.get(&overlay_entry_id(&patch_c), "key-c").is_none());
    assert!(reopened.get(&overlay_entry_id(&patch_d), "key-d").is_none());
    assert!(reopened.get(&overlay_entry_id(&patch_e), "key-e").is_none());
}

/// A project can commit a runner config as a link to a special file.
#[cfg(target_os = "linux")]
#[test]
fn a_special_file_counts_as_an_unreadable_config() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let config = dir.path().join("tsconfig.json");
    let absent = runner_config_digest(dir.path(), false);
    std::os::unix::fs::symlink("/dev/null", &config).unwrap();
    assert_eq!(runner_config_digest(dir.path(), false), absent);

    fs::remove_file(&config).unwrap();
    fs::write(&config, "{}").unwrap();
    assert_ne!(runner_config_digest(dir.path(), false), absent);
}

/// The SHA-256 of length-prefixed texts, as the key format defines it. A
/// `Count` is a bare little-endian `u64`.
enum Part<'a> {
    Text(&'a str),
    Count(u64),
    Epoch(u32),
}

fn sha(parts: &[Part<'_>]) -> String {
    let mut bytes = Vec::new();
    for part in parts {
        match part {
            Part::Text(text) => {
                bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
                bytes.extend_from_slice(text.as_bytes());
            }
            Part::Count(count) => bytes.extend_from_slice(&count.to_le_bytes()),
            Part::Epoch(epoch) => bytes.extend_from_slice(&epoch.to_le_bytes()),
        }
    }
    hex(&Sha256::digest(&bytes))
}

/// The written-out key format of the default `bytes` mode. A change here
/// makes each stored result of an upgraded project miss, so it needs a new
/// `FORMAT_VERSION`.
#[test]
fn the_default_key_has_the_written_out_format() {
    use Part::{Count, Epoch, Text};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    project(root);
    let content = |text: &str| hex(&Sha256::digest(text.as_bytes()));
    let shared = sha(&[
        Text("4001"),
        Epoch(2),
        Text(env!("CARGO_PKG_VERSION")),
        Text("vitest"),
        Text(&lockfile_digest(root)),
        Text(&runner_config_digest(root, false)),
        Count(1),
        Text("test/setup.ts"),
        Text(&content("globalThis.ready = true;\n")),
    ]);
    let source = content("export const a = 1 + 1;\n");
    let test = sha(&[
        Text("test/a.test.ts"),
        Text(&content("import { a } from '../src/a';\n")),
        Text("test/__snapshots__/a.test.ts.snap"),
        Text("-"),
        Text("test/bunfig.toml"),
        Text("-"),
        Count(2),
        Text("src/a.ts"),
        Text(&source),
        Text("src/dep.ts"),
        Text(&content("export const dep = 2;\n")),
    ]);
    let expected = sha(&[
        Text(&shared),
        Text("5.0.4"),
        Text("v24.0.0"),
        Text("m1"),
        Text("src/a.ts"),
        Text(&source),
        Count(1),
        Text("test/a.test.ts::adds"),
        Count(1),
        Text(&test),
    ]);
    assert_eq!(key(root), expected);
    assert_eq!(
        open(root).test_file_part("test/a.test.ts"),
        sha(&[Text(&shared), Text(&test)]),
        "the part of the dry-run key"
    );
}

/// The key of the standard query with `mutation.cacheKey` set to `code`.
fn code_key(root: &Path) -> String {
    code_cache(root).key(
        &ready("5.0.4", "v24.0.0"),
        &mutant("m1"),
        &["test/a.test.ts::adds".to_owned()],
        &["test/a.test.ts".to_owned()],
    )
}

fn code_cache(root: &Path) -> ResultCache {
    let files = KeyFiles {
        cache_key: MutationCacheKey::Code,
        ..key_files()
    };
    ResultCache::open(&root.join(".fallow/mutation"), root, "vitest", files)
}

#[test]
fn a_comment_edit_keeps_the_code_key_only_for_a_source_file() {
    for (path, kept) in [
        ("src/a.ts", true),
        ("src/dep.ts", true),
        ("test/a.test.ts", false),
        ("test/setup.ts", false),
        ("vitest.config.ts", false),
        ("package-lock.json", false),
        ("test/__snapshots__/a.test.ts.snap", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        let (code, bytes) = (code_key(dir.path()), key(dir.path()));
        assert_ne!(code, bytes, "the mode is a key part");
        edit(dir.path(), path);
        assert_eq!(code == code_key(dir.path()), kept, "the code key ({path})");
        assert_ne!(bytes, key(dir.path()), "the default key ({path})");
    }
}

#[test]
fn a_code_edit_or_a_file_with_no_code_digest_changes_the_code_key() {
    for (what, before, after) in [
        (
            "a code edit",
            "export const dep = 2;\n",
            "export const dep = 3;\n",
        ),
        (
            "a comment that a tool reads",
            "export const dep = /* #__PURE__ */ f();\n",
            "export const dep = /* PURE */ f();\n",
        ),
        (
            "a comment in a text that does not parse",
            "export const = 2;\n",
            "export const = 2; // changed\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        project(dir.path());
        write(dir.path(), "src/dep.ts", before);
        let key = code_key(dir.path());
        write(dir.path(), "src/dep.ts", after);
        assert_ne!(key, code_key(dir.path()), "{what}");
    }
}

/// The plan lists the files whose comments and layout a test can read, and
/// `text_hash` keys the instrumented code of such a file in the dry-run cache.
#[test]
fn a_content_file_of_the_plan_keeps_its_content_in_the_code_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let parts = || {
        let files = KeyFiles {
            cache_key: MutationCacheKey::Code,
            content_files: BTreeSet::from(["src/dep.ts".to_owned()]),
            ..key_files()
        };
        let cache =
            ResultCache::keys_only(&dir.path().join(".fallow"), dir.path(), "vitest", files);
        let text = fs::read_to_string(dir.path().join("src/dep.ts")).unwrap();
        (
            cache.test_file_part("test/a.test.ts"),
            cache.text_hash("src/dep.ts", &text),
        )
    };
    let before = parts();
    edit(dir.path(), "src/a.ts");
    assert_eq!(before, parts(), "another file keeps its code hash");
    edit(dir.path(), "src/dep.ts");
    let after = parts();
    assert_ne!(before.0, after.0, "the reach of the test file");
    assert_ne!(before.1, after.1, "the instrumented code");
}

/// A text edit can match other code after a comment or a layout edit.
#[test]
fn an_authored_edit_keeps_the_content_of_its_file_in_the_code_key() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let keys = || {
        let cache = code_cache(dir.path());
        let ready = ready("5.0.4", "v24.0.0");
        let tests = ["test/a.test.ts::adds".to_owned()];
        let files = ["test/a.test.ts".to_owned()];
        let authored = ScheduledMutant {
            policy: MutantPolicy::Authored,
            ..mutant("m1")
        };
        (
            cache.key(&ready, &authored, &tests, &files),
            cache.overlay_key(&ready, "src/a.ts", "patch", &tests, &files),
        )
    };
    let before = keys();
    edit(dir.path(), "src/a.ts");
    let after = keys();
    assert_ne!(before.0, after.0, "a mutant of an authored edit");
    assert_ne!(before.1, after.1, "an overlay");
}
