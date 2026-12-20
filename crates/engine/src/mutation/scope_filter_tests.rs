use fallow_config::ResolvedConfigFlags;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::mutation::{
    DiffIndex, MutationPlanError, MutationPlanRequest, MutationScope, UnmatchedPath,
    UnmatchedReason, plan_mutations_for_session,
};
use crate::session::AnalysisSession;

fn write_project(config_json: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonicalize tempdir");
    fs::write(
        root.join("package.json"),
        r#"{"name":"mutation-scope-test","type":"module"}"#,
    )
    .expect("write package.json");
    fs::write(root.join(".fallowrc.json"), config_json).expect("write config");
    for (rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create dirs");
        }
        fs::write(&path, content).expect("write file");
    }
    (dir, root)
}

fn load_session(root: &Path) -> AnalysisSession {
    AnalysisSession::load_with_config(root, None, |config| {
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::SECURITY_FACTS_REQUESTED);
    })
    .expect("session loads")
}

fn mutant_files(plan: &crate::mutation::MutationPlan) -> BTreeSet<String> {
    plan.mutants
        .iter()
        .map(|entry| entry.file.clone())
        .collect()
}

const SAMPLE_FILES: &[(&str, &str)] = &[
    (
        "src/core/math.ts",
        "export function add(a: number, b: number) { return a + b; }\n",
    ),
    (
        "src/core/math.test.ts",
        "import { add } from './math';\nconsole.log(add(1, 2));\n",
    ),
    (
        "src/core/legacy/old.ts",
        "export function sub(a: number, b: number) { return a - b; }\n",
    ),
    (
        "src/top.ts",
        "export function mul(a: number, b: number) { return a * b; }\n",
    ),
    (
        "scripts/tool.ts",
        "export function double(a: number) { return a + a; }\n",
    ),
    (
        "scripts/tool.test.ts",
        "import { double } from './tool';\nconsole.log(double(2));\n",
    ),
    (
        "ignored-dir/gen.ts",
        "export function gen(a: number) { return a + 1; }\n",
    ),
];

#[test]
fn all_scope_applies_mutation_include_and_ignore_with_ignore_precedence() {
    let (_dir, root) = write_project(
        r#"{
            "ignorePatterns": ["ignored-dir/**"],
            "mutation": {
                "include": ["src/core/**", "./src/*.ts"],
                "ignore": ["src/core/legacy/**"]
            }
        }"#,
        SAMPLE_FILES,
    );
    let session = load_session(&root);
    let plan = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("plan succeeds");

    let files = mutant_files(&plan);
    assert!(files.contains("src/core/math.ts"), "{files:?}");
    assert!(files.contains("src/top.ts"), "{files:?}");
    assert!(
        !files.contains("src/core/legacy/old.ts"),
        "mutation.ignore overrides mutation.include: {files:?}"
    );
    assert!(
        !files.contains("scripts/tool.ts"),
        "outside mutation.include: {files:?}"
    );
    assert!(
        !files.contains("ignored-dir/gen.ts"),
        "top-level ignorePatterns still excludes: {files:?}"
    );
}

#[test]
fn single_star_glob_stays_within_one_segment_and_empty_include_selects_all() {
    let (_dir, root) = write_project(
        r#"{
            "mutation": {
                "include": ["src/*.ts"]
            }
        }"#,
        SAMPLE_FILES,
    );
    let session = load_session(&root);
    let plan = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("plan succeeds");
    assert_eq!(
        mutant_files(&plan),
        BTreeSet::from(["src/top.ts".to_owned()])
    );

    let (_dir2, root2) = write_project(
        r#"{
            "mutation": {
                "include": [],
                "ignore": ["scripts/**", "ignored-dir/**"]
            }
        }"#,
        SAMPLE_FILES,
    );
    let session2 = load_session(&root2);
    let plan2 =
        plan_mutations_for_session(&session2, &MutationPlanRequest::new(MutationScope::All))
            .expect("plan succeeds");
    assert_eq!(
        mutant_files(&plan2),
        BTreeSet::from([
            "src/core/legacy/old.ts".to_owned(),
            "src/core/math.ts".to_owned(),
            "src/top.ts".to_owned(),
        ])
    );
}

#[test]
fn changed_scope_applies_mutation_include_and_ignore() {
    let (_dir, root) = write_project(
        r#"{
            "mutation": {
                "include": ["src/**"],
                "ignore": ["src/core/legacy/**"]
            }
        }"#,
        SAMPLE_FILES,
    );
    let diff = DiffIndex::from_unified_diff(
        "\
diff --git a/src/core/math.ts b/src/core/math.ts
--- a/src/core/math.ts
+++ b/src/core/math.ts
@@ -1 +1 @@
-export function add(a: number, b: number) { return a; }
+export function add(a: number, b: number) { return a + b; }
diff --git a/src/core/legacy/old.ts b/src/core/legacy/old.ts
--- a/src/core/legacy/old.ts
+++ b/src/core/legacy/old.ts
@@ -1 +1 @@
-export function sub(a: number, b: number) { return a; }
+export function sub(a: number, b: number) { return a - b; }
diff --git a/scripts/tool.ts b/scripts/tool.ts
--- a/scripts/tool.ts
+++ b/scripts/tool.ts
@@ -1 +1 @@
-export function double(a: number) { return a; }
+export function double(a: number) { return a + a; }
",
    );
    let session = load_session(&root);
    let plan = plan_mutations_for_session(
        &session,
        &MutationPlanRequest::new(MutationScope::ChangedSinceBase(diff)),
    )
    .expect("plan succeeds");

    assert_eq!(
        mutant_files(&plan),
        BTreeSet::from(["src/core/math.ts".to_owned()])
    );
}

#[test]
fn explicit_paths_override_include_and_report_mutation_ignored_reason() {
    let (_dir, root) = write_project(
        r#"{
            "ignorePatterns": ["ignored-dir/**"],
            "mutation": {
                "include": ["src/core/**"],
                "ignore": ["scripts/**", "ignored-dir/**"]
            }
        }"#,
        SAMPLE_FILES,
    );
    let session = load_session(&root);
    let plan = plan_mutations_for_session(
        &session,
        &MutationPlanRequest::new(MutationScope::Paths(vec![
            PathBuf::from("src/top.ts"),
            PathBuf::from("scripts/tool.ts"),
            PathBuf::from("scripts"),
            PathBuf::from("scripts/tool.test.ts"),
            PathBuf::from("ignored-dir/gen.ts"),
            PathBuf::from("scripts/missing.ts"),
        ])),
    )
    .expect("plan succeeds");

    assert_eq!(
        mutant_files(&plan),
        BTreeSet::from(["src/top.ts".to_owned()]),
        "explicit path overrides mutation.include"
    );
    assert_eq!(
        plan.unmatched_paths,
        vec![
            UnmatchedPath {
                path: "ignored-dir/gen.ts".to_owned(),
                reason: UnmatchedReason::Ignored,
            },
            UnmatchedPath {
                path: "scripts".to_owned(),
                reason: UnmatchedReason::MutationIgnored,
            },
            UnmatchedPath {
                path: "scripts/missing.ts".to_owned(),
                reason: UnmatchedReason::NotFound,
            },
            UnmatchedPath {
                path: "scripts/tool.test.ts".to_owned(),
                reason: UnmatchedReason::NoSourceFile,
            },
            UnmatchedPath {
                path: "scripts/tool.ts".to_owned(),
                reason: UnmatchedReason::MutationIgnored,
            },
        ]
    );
}

#[test]
fn mutation_ignore_does_not_hide_files_from_dead_code_health_or_duplication() {
    let dup_body = "\
export function compute(x: number, y: number) {
    const a = x + y;
    const b = a * 2;
    const c = b - x;
    const d = c + y;
    const e = d * 3;
    const f = e - a;
    return f + b + c + d + e;
}
";
    let (_dir, root) = write_project(
        r#"{
            "entry": ["src/index.ts"],
            "mutation": {
                "include": ["src/**"],
                "ignore": ["scripts/**"]
            },
            "duplication": {
                "minTokens": 10,
                "minLines": 3
            }
        }"#,
        &[
            ("src/index.ts", "export const ok = 1;\n"),
            ("src/dup_a.ts", dup_body),
            ("scripts/dup_b.ts", dup_body),
        ],
    );
    let session = load_session(&root);

    let plan = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect("mutation plan succeeds");
    assert!(
        !mutant_files(&plan).contains("scripts/dup_b.ts"),
        "mutation.ignore excludes scripts/dup_b.ts from mutation"
    );

    let dead_code = session.analyze_dead_code().expect("dead-code succeeds");
    assert!(
        dead_code
            .results
            .unused_files
            .iter()
            .any(|file| file.file.path.ends_with("scripts/dup_b.ts")),
        "dead-code analysis still analyzes scripts/dup_b.ts"
    );

    let health_ignore = crate::health::ignore::build_ignore_set(&session.config().health.ignore);
    assert!(
        session
            .files()
            .iter()
            .any(|file| file.path.ends_with("scripts/dup_b.ts"))
            && !health_ignore.is_match("scripts/dup_b.ts"),
        "health analysis still discovers and includes scripts/dup_b.ts"
    );

    let duplication = crate::duplication::find_duplication(
        session.root(),
        session.files(),
        &session.config().duplication,
    );
    assert!(
        duplication.clone_groups.iter().any(|group| group
            .instances
            .iter()
            .any(|inst| inst.file.ends_with("scripts/dup_b.ts"))),
        "duplication analysis still analyzes scripts/dup_b.ts"
    );
}

#[test]
fn uncompilable_mutation_glob_set_fails_loud_instead_of_widening_scope() {
    let (_dir, root) = write_project("{}", SAMPLE_FILES);
    let session = AnalysisSession::load_with_config(&root, None, |config| {
        config.runtime = config.runtime.with(ResolvedConfigFlags::NO_CACHE);
        config.runtime = config
            .runtime
            .with(ResolvedConfigFlags::SECURITY_FACTS_REQUESTED);
        config.mutation.include = vec!["[invalid".to_owned()];
    })
    .expect("session loads");

    let error = plan_mutations_for_session(&session, &MutationPlanRequest::new(MutationScope::All))
        .expect_err("uncompilable mutation.include must not widen scope");
    assert!(
        matches!(
            error,
            MutationPlanError::InvalidConfig {
                field: "mutation.include",
                ..
            }
        ),
        "unexpected error: {error}"
    );
}
