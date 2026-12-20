#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! With type-aware analysis, `fallow audit --brief` reports the public exports
//! whose TypeScript signature changed between the base and the head (#6072).

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw_with_type_aware_sidecar};

/// More exports than the default evidence limit of 40 items per result.
const WIDE_EXPORT_COUNT: usize = 45;

/// A published root package with the entry `src/index.ts`. The config turns
/// type-aware analysis on, so the base snapshot uses the cache.
fn write_package(root: &Path, index: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "sig-lib", "version": "1.0.0", "exports": {".": "./src/index.ts"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions": {"strict": true}, "include": ["src/**/*.ts"]}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"typeAware": {"enabled": true}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), index).unwrap();
}

pub fn audit_brief(root: &Path, extra: &[&str]) -> serde_json::Value {
    let root_arg = root.to_str().expect("root should be utf-8");
    let mut args = vec![
        "audit", "--root", root_arg, "--base", "main", "--brief", "--format", "json", "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw_with_type_aware_sidecar(&args);
    assert!(
        output.code <= 1,
        "brief audit failed: stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    parse_json(&output)
}

pub fn changed_keys(json: &serde_json::Value) -> Vec<String> {
    json["deltas"]["public_api_changed"]
        .as_array()
        .unwrap_or_else(|| panic!("brief must carry public_api_changed: {json}"))
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The decisions of a brief or a decision surface whose `signal_key` starts
/// with `changed:`.
fn changed_decisions(json: &serde_json::Value) -> Vec<&serde_json::Value> {
    let decisions = json["decisions"]
        .get("decisions")
        .unwrap_or_else(|| &json["decisions"]);
    decisions
        .as_array()
        .unwrap_or_else(|| panic!("output must carry a decision list: {json}"))
        .iter()
        .filter(|decision| {
            decision["signal_key"]
                .as_str()
                .is_some_and(|key| key.starts_with("changed:"))
        })
        .collect()
}

/// The lowercase text of a string field of a decision.
fn text_field(decision: &serde_json::Value, field: &str) -> String {
    decision[field]
        .as_str()
        .unwrap_or_else(|| panic!("decision must carry `{field}`: {decision}"))
        .to_ascii_lowercase()
}

fn commit_base_and_change(root: &Path, base: &str, head: &str) {
    write_package(root, base);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    fs::write(root.join("src/index.ts"), head).unwrap();
    commit_all(root, "change");
}

#[test]
fn audit_brief_reports_a_changed_public_signature() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export function f(a: string): string { return a; }\nexport const g = (n: number): number => n;\n",
        "export function f(a: string | number): string { return String(a); }\nexport const g = (n: number): number => n;\nexport const h = 1;\n",
    );

    // The second config run reads the base snapshot from the cache. The CLI
    // flag run does not use the cache.
    for (run, extra) in [
        ("cold cache", &[][..]),
        ("warm cache", &[][..]),
        ("--type-aware", &["--type-aware"][..]),
    ] {
        let json = audit_brief(root, extra);
        assert_eq!(
            changed_keys(&json),
            vec!["src/index.ts::f".to_string()],
            "{run}: only the signature of f changed: {json}"
        );
        assert_eq!(
            json["deltas"]["public_api_added"],
            serde_json::json!(["src/index.ts::h"]),
            "{run}: an added export stays in public_api_added: {json}"
        );
        let decisions = changed_decisions(&json);
        assert_eq!(
            decisions.len(),
            1,
            "{run}: a changed signature raises one decision: {json}"
        );
        let decision = decisions[0];
        assert_eq!(decision["category"], "public-api-contract", "{run}: {json}");
        assert_eq!(
            decision["signal_key"], "changed:src/index.ts::f",
            "{run}: {json}"
        );
        assert_eq!(
            decision["anchor_line"], 1,
            "{run}: the decision anchors to the declaration of f: {json}"
        );
        let question = text_field(decision, "question");
        let tradeoff = text_field(decision, "tradeoff");
        assert!(
            question.contains("signature differs"),
            "{run}: neutral wording expected: {question}"
        );
        assert!(
            !question.contains("breaking") && !tradeoff.contains("breaking"),
            "{run}: compatible widening must not claim breaking change: {decision}"
        );
    }
}

#[test]
fn audit_brief_reports_a_changed_signature_past_the_evidence_limit() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    let mut base = String::new();
    let mut head = String::new();
    for index in 0..WIDE_EXPORT_COUNT {
        writeln!(
            base,
            "export const a{index:02} = (value: string): string => value;"
        )
        .unwrap();
        let parameter = if index + 1 == WIDE_EXPORT_COUNT {
            "string | number"
        } else {
            "string"
        };
        writeln!(
            head,
            "export const a{index:02} = (value: {parameter}): string => String(value);"
        )
        .unwrap();
    }
    commit_base_and_change(root, &base, &head);

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec![format!("src/index.ts::a{:02}", WIDE_EXPORT_COUNT - 1)],
        "the last export changed its signature: {json}"
    );
}

#[test]
fn audit_brief_omits_changed_signatures_without_type_aware_analysis() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export function f(a: string): string { return a; }\n",
        "export function f(a: string | number): string { return String(a); }\n",
    );

    let json = audit_brief(root, &["--no-type-aware"]);

    assert!(
        json["deltas"].get("public_api_changed").is_none(),
        "a syntactic run has no signatures to compare: {json}"
    );
    assert!(
        changed_decisions(&json).is_empty(),
        "a syntactic run must not emit a changed-signature decision: {json}"
    );
}

#[test]
fn audit_brief_reports_a_changed_public_type_declaration() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export type Status = \"a\" | \"b\";\nexport interface Box { value: string }\nexport type Same = string;\n",
        "export type Status = \"a\" | \"b\" | \"c\";\nexport interface Box { value: string; size: number }\nexport type Same = string;\n",
    );

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec![
            "src/index.ts::Box:type".to_string(),
            "src/index.ts::Status:type".to_string()
        ],
        "a widened union and a new interface member change the signature: {json}"
    );
    let decisions = changed_decisions(&json);
    assert_eq!(
        decisions.len(),
        1,
        "multiple changed signatures collapse into one grouped decision: {json}"
    );
    assert_eq!(
        decisions[0]["signal_key"], "changed:src/index.ts::Box:type|src/index.ts::Status:type",
        "{json}"
    );
    assert_eq!(
        decisions[0]["anchor_line"], 2,
        "a type-namespace key anchors to the declaration of `Box`: {json}"
    );
}

#[test]
fn audit_brief_ignores_comment_edits_in_type_declarations() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export type Status = \"a\" | \"b\";\nexport interface Box { value: string }\nexport const f = (a: string): string => a;\n",
        "export type Status =\n  // the first state\n  | \"a\"\n  | \"b\"; /* end */\nexport interface Box {\n  /** The stored value. */\n  value: string;\n}\nexport const f = (a: string | number): string => String(a);\n",
    );

    let json = audit_brief(root, &[]);

    // The change of `f` proves that the brief compared complete signature sets.
    assert_eq!(
        changed_keys(&json),
        vec!["src/index.ts::f".to_string()],
        "a comment or whitespace edit does not change a type signature: {json}"
    );
}

/// A companion that rejects the signature query, as one without the
/// per-query `evidence_limit` key does, must not fail the dead-code
/// refinement. The brief then has no signature set. The base snapshot cache
/// must not keep that base, so a later run with a healthy companion reports
/// the change.
#[cfg(unix)]
#[test]
fn audit_brief_keeps_type_aware_dead_code_when_the_signature_query_fails() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path().join("project");
    fs::create_dir_all(&root).unwrap();
    commit_base_and_change(
        &root,
        "export function f(a: string): string { return a; }\n",
        "export function f(a: string | number): string { return String(a); }\n",
    );
    let sidecar = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../../tools/type-aware-sidecar/fallow-type-aware.mjs");
    let rejections = tmp.path().join("rejections.log");
    let wrapper = tmp.path().join("reject-signature-query.sh");
    fallow_engine::stub_executable::write_stub_executable(
        &wrapper,
        &format!(
            "#!/bin/sh\ninput=$(cat)\ncase \"$input\" in\n  *'\"private_leak_candidates\":[],\"evidence_limit\":'*)\n    echo rejected >> '{}'\n    echo 'unknown key evidence_limit' >&2\n    exit 2 ;;\nesac\nprintf '%s\\n' \"$input\" | exec '{}' \"$@\"\n",
            rejections.display(),
            sidecar.display()
        ),
    );

    let output = crate::common::type_aware_sidecar_command(&[
        "audit",
        "--root",
        root.to_str().unwrap(),
        "--base",
        "main",
        "--brief",
        "--type-aware-require",
        "complete",
        "--format",
        "json",
        "--quiet",
    ])
    .env("FALLOW_TYPE_AWARE_BIN", &wrapper)
    .output()
    .unwrap();
    let output = crate::common::CommandOutput::from_process(output);

    assert!(
        fs::read_to_string(&rejections).is_ok_and(|log| !log.is_empty()),
        "the companion must see and reject the signature query"
    );
    // `--type-aware-require complete` exits 1 when the refinement is not
    // complete, and 2 when the companion request fails.
    assert_eq!(
        output.code, 0,
        "the dead-code refinement must stay complete: stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let json = parse_json(&output);
    assert!(
        json["deltas"].get("public_api_changed").is_none(),
        "without a signature set the brief reports no signature change: {json}"
    );

    // The cache key holds `--type-aware-require`, so this run uses the
    // same value to reach the cached base of the first run.
    let healthy = audit_brief(&root, &["--type-aware-require", "complete"]);
    assert_eq!(changed_keys(&healthy), vec!["src/index.ts::f".to_string()]);
}

/// The base snapshot links its `node_modules` to the checkout. The base pass
/// must read the dependency types there, or the inferred type of `h` differs
/// from the head (#6106).
#[test]
fn audit_brief_keeps_an_export_typed_by_a_linked_dependency() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    let dep = root.join("node_modules/dep");
    fs::create_dir_all(&dep).unwrap();
    fs::write(
        dep.join("package.json"),
        r#"{"name": "dep", "version": "1.0.0", "types": "index.d.ts"}"#,
    )
    .unwrap();
    fs::write(
        dep.join("index.d.ts"),
        "export declare function make(): { a: string };\n",
    )
    .unwrap();
    fs::write(root.join(".gitignore"), "node_modules\n.fallow\n").unwrap();
    commit_base_and_change(
        root,
        "import { make } from \"dep\";\nexport const h = make();\nexport function g(): number { return 1; }\n",
        "import { make } from \"dep\";\nexport const h = make();\nexport function g(): string { return \"1\"; }\n",
    );

    let json = audit_brief(root, &["--no-cache"]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/index.ts::g".to_string()],
        "the type of h comes from an unchanged dependency: {json}"
    );
}

pub fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// The base pass reads the base version of a linked workspace package: an
/// unchanged sibling keeps the type of `h`, and a changed sibling moves it.
#[cfg(unix)]
#[test]
fn audit_brief_reads_the_base_version_of_a_linked_workspace_package() {
    assert_eq!(
        workspace_sibling_changed_keys(false),
        vec!["packages/app/src/index.ts::g".to_string()],
        "the sibling did not change"
    );
    assert_eq!(
        workspace_sibling_changed_keys(true),
        vec![
            "packages/app/src/index.ts::g".to_string(),
            "packages/app/src/index.ts::h".to_string()
        ],
        "the sibling changed the return type of make"
    );
}

/// The keys of `public_api_changed` for a workspace whose package `app`
/// links its sibling `sib` through `node_modules`. The head changes `g`, and
/// with `sibling_changes` also the return type of `make` in `sib`.
#[cfg(unix)]
fn workspace_sibling_changed_keys(sibling_changes: bool) -> Vec<String> {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true, "module": "esnext", "moduleResolution": "bundler"}, "include": ["packages/app/src/**/*.ts"]}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"typeAware": {"enabled": true}, "publicPackages": ["app"]}"#,
            ),
            (".gitignore", "node_modules\n.fallow\n"),
            (
                "packages/app/package.json",
                r#"{"name": "app", "version": "1.0.0", "exports": {".": "./src/index.ts"}, "dependencies": {"sib": "1.0.0"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import { make } from \"sib\";\nexport const h = make();\nexport function g(): number { return 1; }\n",
            ),
            (
                "packages/sib/package.json",
                r#"{"name": "sib", "version": "1.0.0", "types": "index.d.ts"}"#,
            ),
            (
                "packages/sib/index.d.ts",
                "export declare function make(): number;\n",
            ),
        ],
    );
    fs::create_dir(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink("../packages/sib", root.join("node_modules/sib")).unwrap();
    std::os::unix::fs::symlink("../packages/app", root.join("node_modules/app")).unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "packages/app/src/index.ts",
            "import { make } from \"sib\";\nexport const h = make();\nexport function g(): string { return \"1\"; }\n",
        )],
    );
    if sibling_changes {
        write_files(
            root,
            &[(
                "packages/sib/index.d.ts",
                "export declare function make(): string;\n",
            )],
        );
    }
    commit_all(root, "change");

    changed_keys(&audit_brief(root, &["--no-cache"]))
}

/// The analysis root is a package below the Git root, and its dependency
/// returns a type of a transitive pnpm dependency. The checker prints that
/// type with its module path, which must be the same in both passes.
#[cfg(unix)]
#[test]
fn audit_brief_keeps_a_transitive_dependency_type_below_the_git_root() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let top = tmp.path();
    let store = "lib/node_modules/.pnpm";
    write_files(
        top,
        &[
            (".gitignore", "node_modules\n.fallow\n"),
            (
                "lib/package.json",
                r#"{"name": "sig-lib", "version": "1.0.0", "exports": {".": "./src/index.ts"}, "dependencies": {"dlib": "1.0.0"}}"#,
            ),
            (
                "lib/tsconfig.json",
                r#"{"compilerOptions": {"strict": true, "module": "esnext", "moduleResolution": "bundler"}, "include": ["src/**/*.ts"]}"#,
            ),
            ("lib/.fallowrc.json", r#"{"typeAware": {"enabled": true}}"#),
            (
                "lib/src/index.ts",
                "import { parse as _parse } from \"dlib\";\nexport const parse: typeof _parse = _parse;\nexport function g(): number { return 1; }\n",
            ),
            (
                &format!("{store}/types@1.0.0/node_modules/types/package.json"),
                r#"{"name": "types", "version": "1.0.0", "types": "types.d.ts"}"#,
            ),
            (
                &format!("{store}/types@1.0.0/node_modules/types/types.d.ts"),
                "export interface Program { body: string[] }\n",
            ),
            (
                &format!("{store}/dlib@1.0.0/node_modules/dlib/package.json"),
                r#"{"name": "dlib", "version": "1.0.0", "types": "index.d.ts"}"#,
            ),
            (
                &format!("{store}/dlib@1.0.0/node_modules/dlib/index.d.ts"),
                "import type { Program } from \"types\";\nexport declare function parse(): Program;\n",
            ),
        ],
    );
    std::os::unix::fs::symlink(
        "../../types@1.0.0/node_modules/types",
        top.join(store).join("dlib@1.0.0/node_modules/types"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        ".pnpm/dlib@1.0.0/node_modules/dlib",
        top.join("lib/node_modules/dlib"),
    )
    .unwrap();
    git(top, &["init", "-b", "main"]);
    commit_all(top, "base");
    git(top, &["checkout", "-b", "feature"]);
    write_files(
        top,
        &[(
            "lib/src/index.ts",
            "import { parse as _parse } from \"dlib\";\nexport const parse: typeof _parse = _parse;\nexport function g(): string { return \"1\"; }\n",
        )],
    );
    commit_all(top, "change");

    let json = audit_brief(&top.join("lib"), &["--no-cache"]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/index.ts::g".to_string()],
        "the type of parse comes from unchanged dependencies: {json}"
    );
}

/// A workspace package whose `types` name a build output that Git ignores.
/// The base snapshot has no version of that file, so the base checker reads
/// it from the checkout through the `node_modules` link of the package.
#[cfg(unix)]
#[test]
fn audit_brief_reads_the_ignored_build_types_of_a_workspace_package() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    let app = |g: &str| format!("import {{ make }} from \"sib\";\nexport const h = make();\n{g}\n");
    write_files(
        root,
        &[
            (".gitignore", "node_modules\n.fallow\ndist\n"),
            (
                "package.json",
                r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
            ),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"strict": true, "module": "esnext", "moduleResolution": "bundler"}, "include": ["packages/app/src/**/*.ts"]}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"typeAware": {"enabled": true}, "publicPackages": ["app"]}"#,
            ),
            (
                "packages/app/package.json",
                r#"{"name": "app", "version": "1.0.0", "exports": {".": "./src/index.ts"}, "dependencies": {"sib": "1.0.0"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                &app("export function g(): number { return 1; }"),
            ),
            (
                "packages/sib/package.json",
                r#"{"name": "sib", "version": "1.0.0", "types": "dist/index.d.ts"}"#,
            ),
            (
                "packages/sib/dist/index.d.ts",
                "export declare function make(): { n: number };\n",
            ),
        ],
    );
    fs::create_dir_all(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink("../packages/sib", root.join("node_modules/sib")).unwrap();
    std::os::unix::fs::symlink("../packages/app", root.join("node_modules/app")).unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "packages/app/src/index.ts",
            &app("export function g(): string { return \"1\"; }"),
        )],
    );
    commit_all(root, "change");

    let json = audit_brief(root, &["--no-cache"]);

    assert_eq!(
        changed_keys(&json),
        vec!["packages/app/src/index.ts::g".to_string()],
        "the type of h comes from the unchanged build output: {json}"
    );
}

/// A package whose public export `make` lives in `src/make.ts`. The head
/// changes only `src/defaults.ts`, so the inferred return type of `make`
/// changes while its declaration file stays the same. `src/index.ts` and
/// `src/consumer.ts` import `src/make.ts` and are outside the diff.
/// `make_prefix` goes above the declaration of `make` on both sides.
fn commit_transitive_signature_change(root: &Path, make_prefix: &str) {
    write_package(
        root,
        "export { make } from \"./make\";\nexport { run } from \"./consumer\";\n",
    );
    write_files(
        root,
        &[
            ("src/defaults.ts", "export const defaults = { a: \"x\" };\n"),
            (
                "src/make.ts",
                &format!(
                    "import {{ defaults }} from \"./defaults\";\n\n{make_prefix}export function make() {{\n  return {{ ...defaults }};\n}}\n"
                ),
            ),
            (
                "src/consumer.ts",
                "import { make } from \"./make\";\n\nexport function run(): void {\n  make();\n}\n",
            ),
        ],
    );
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(
        root,
        &[(
            "src/defaults.ts",
            "export const defaults = { a: \"x\", b: 1 };\n",
        )],
    );
    commit_all(root, "change");
}

#[test]
fn audit_brief_anchors_a_changed_signature_in_an_unchanged_declaration_file() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_transitive_signature_change(root, "");

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/make.ts::make".to_string()],
        "the inferred return type of make changed: {json}"
    );
    let decisions = changed_decisions(&json);
    assert_eq!(decisions.len(), 1, "{json}");
    let decision = decisions[0];
    assert_eq!(decision["anchor_file"], "src/make.ts", "{json}");
    assert_eq!(
        decision["anchor_line"], 3,
        "the decision anchors to the declaration of make: {json}"
    );
    assert_eq!(
        decision["internal_consumer_count"], 2,
        "src/index.ts and src/consumer.ts import the unchanged anchor file: {json}"
    );
    assert!(
        text_field(decision, "tradeoff").contains("2 in-repo modules consume this anchor"),
        "the tradeoff names the importers: {decision}"
    );
}

#[test]
fn audit_brief_honors_a_next_line_suppression_of_a_changed_signature() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_transitive_signature_change(
        root,
        "// fallow-ignore-next-line decision-surface public-api-contract\n",
    );

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/make.ts::make".to_string()],
        "the signature change stays in the deltas: {json}"
    );
    assert!(
        changed_decisions(&json).is_empty(),
        "the comment above the declaration suppresses the decision: {json}"
    );
}

fn decision_surface(root: &Path, extra: &[&str]) -> serde_json::Value {
    let mut args = vec![
        "audit",
        "--decisions",
        "--root",
        root.to_str().expect("root should be utf-8"),
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw_with_type_aware_sidecar(&args);
    assert_eq!(
        output.code, 0,
        "decision-surface failed: stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    parse_json(&output)
}

#[test]
fn decision_surface_follows_the_type_aware_flags() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export function f(a: string): string { return a; }\n",
        "export function f(a: string | number): string { return String(a); }\n",
    );

    let config_on = decision_surface(root, &[]);
    assert_eq!(changed_decisions(&config_on).len(), 1, "{config_on}");
    let flag_off = decision_surface(root, &["--no-type-aware"]);
    assert!(
        changed_decisions(&flag_off).is_empty(),
        "--no-type-aware turns the signature comparison off: {flag_off}"
    );

    fs::remove_file(root.join(".fallowrc.json")).unwrap();
    let config_off = decision_surface(root, &[]);
    assert!(
        changed_decisions(&config_off).is_empty(),
        "without type-aware analysis no signature is compared: {config_off}"
    );
    let flag_on = decision_surface(root, &["--type-aware"]);
    let decisions = changed_decisions(&flag_on);
    assert_eq!(
        decisions.len(),
        1,
        "--type-aware compares signatures: {flag_on}"
    );
    assert_eq!(
        decisions[0]["signal_key"], "changed:src/index.ts::f",
        "{flag_on}"
    );
}

/// `src/index.ts` publishes `foo` of `src/lib.ts` under the name `api`. The
/// head widens the parameter of `foo`. `foo_prefix` goes above `foo`.
fn commit_aliased_signature_change(root: &Path, foo_prefix: &str) {
    write_package(root, "export { foo as api } from \"./lib\";\n");
    let lib = |parameter: &str| {
        format!(
            "export const unrelated = 1;\n\n{foo_prefix}export function foo(a: {parameter}): string {{\n  return String(a);\n}}\n"
        )
    };
    write_files(root, &[("src/lib.ts", &lib("string"))]);
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    git(root, &["checkout", "-b", "feature"]);
    write_files(root, &[("src/lib.ts", &lib("string | number"))]);
    commit_all(root, "change");
}

#[test]
fn audit_brief_anchors_an_aliased_export_to_its_declaration() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_aliased_signature_change(root, "");

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/lib.ts::api".to_string()],
        "{json}"
    );
    let decisions = changed_decisions(&json);
    assert_eq!(decisions.len(), 1, "{json}");
    assert_eq!(
        decisions[0]["anchor_line"], 3,
        "the decision anchors to `foo`, not to the first export of the file: {json}"
    );
}

#[test]
fn audit_brief_honors_a_suppression_above_an_aliased_export() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_aliased_signature_change(
        root,
        "// fallow-ignore-next-line decision-surface public-api-contract\n",
    );

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/lib.ts::api".to_string()],
        "{json}"
    );
    assert!(
        changed_decisions(&json).is_empty(),
        "the comment above `foo` suppresses the decision: {json}"
    );
}

#[test]
fn audit_brief_anchors_a_type_to_its_own_declaration_when_a_value_shares_the_name() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export const Record = 1;\n\nexport interface Record {\n  a: string;\n}\n",
        "export const Record = 1;\n\nexport interface Record {\n  a: string;\n  b: number;\n}\n",
    );

    let json = audit_brief(root, &[]);

    assert_eq!(
        changed_keys(&json),
        vec!["src/index.ts::Record:type".to_string()],
        "{json}"
    );
    let decisions = changed_decisions(&json);
    assert_eq!(decisions.len(), 1, "{json}");
    assert_eq!(
        decisions[0]["anchor_line"], 3,
        "the decision anchors to the interface, not to the value: {json}"
    );
}

#[test]
fn decision_surface_reads_the_type_aware_project_option() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export function f(a: string): string { return a; }\n",
        "export function f(a: string | number): string { return String(a); }\n",
    );

    let json = decision_surface(
        root,
        &["--type-aware", "--type-aware-project", "tsconfig.json"],
    );

    assert_eq!(changed_decisions(&json).len(), 1, "{json}");
}

#[test]
fn decision_surface_fails_the_type_aware_require_gate_like_the_brief() {
    let tmp = TempDir::new().expect("temp dir should be created");
    let root = tmp.path();
    commit_base_and_change(
        root,
        "export function f(a: string): string { return a; }\n",
        "export function f(a: string | number): string { return String(a); }\n",
    );
    fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions": {"strict": true}, "files": ["not-there.ts"]}"#,
    )
    .unwrap();
    let root_arg = root.to_str().expect("root should be utf-8");
    let run = |command: &[&str]| {
        let mut args = command.to_vec();
        args.extend_from_slice(&[
            "--root",
            root_arg,
            "--base",
            "main",
            "--type-aware",
            "--type-aware-require",
            "complete",
            "--format",
            "json",
            "--quiet",
        ]);
        run_fallow_raw_with_type_aware_sidecar(&args)
    };

    let reports = TempDir::new().expect("temp dir should be created");
    let saved = reports.path().join("saved.json");
    let saved_arg = saved.to_str().expect("path should be utf-8");
    let brief = run(&["audit", "--brief", "--json-file", saved_arg]);
    let surface = run(&["audit", "--decisions"]);

    assert_eq!(
        brief.code, 1,
        "the brief fails the gate: {}\n{}",
        brief.stdout, brief.stderr
    );
    assert_eq!(
        surface.code, brief.code,
        "decision-surface fails the same gate: {}\n{}",
        surface.stdout, surface.stderr
    );
    parse_json(&surface);

    let printed = parse_json(&brief);
    assert_eq!(printed["kind"], "audit-brief");
    assert_eq!(printed["exit_code"], 1);
    assert_eq!(
        fs::read_to_string(&saved).expect("the brief is saved"),
        brief.stdout,
        "the file holds the complete brief"
    );
}
