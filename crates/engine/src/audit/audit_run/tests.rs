use std::fs;
use std::path::{Path, PathBuf};

use fallow_types::output_dead_code::{
    BoundaryViolationFinding, CircularDependencyFinding, DuplicateExportFinding,
    UnlistedDependencyFinding, UnresolvedImportFinding, UnusedClassMemberFinding,
    UnusedDependencyFinding, UnusedExportFinding,
};
use fallow_types::results::{
    BoundaryViolation, BoundaryViolationReason, CircularDependency, DependencyLocation,
    DuplicateExport, DuplicateLocation, ImportSite, UnlistedDependency, UnresolvedImport,
    UnusedDependency, UnusedExport, UnusedMember,
};
use rustc_hash::FxHashSet;

use super::base_files::{is_analysis_input, is_non_behavioral_doc, js_ts_tokens_equivalent};
use super::*;

use crate::audit::audit_keys::dead_code_keys;
use crate::git_fixture::fixture_git as git;

/// A git repository with one commit that holds `README.md` = `seed\n`.
fn seeded_repo(parent: &Path) -> PathBuf {
    let root = parent.join("repo");
    fs::create_dir_all(&root).expect("repo root should be created");
    fs::write(root.join("README.md"), "seed\n").expect("seed file should be written");
    git(&root, &["init", "-b", "main"]);
    git(&root, &["add", "."]);
    git(
        &root,
        &["-c", "commit.gpgsign=false", "commit", "-m", "initial"],
    );
    root
}

fn snapshot_with_type_aware(
    identity: Option<fallow_types::semantic::SemanticAnalysisIdentity>,
    gap_signature: Vec<String>,
) -> AuditKeySnapshot {
    AuditKeySnapshot {
        type_aware_identity: identity,
        type_aware_gap_signature: gap_signature,
        ..AuditKeySnapshot::default()
    }
}

fn identity_with_hash(
    project_config_hash: &str,
) -> fallow_types::semantic::SemanticAnalysisIdentity {
    fallow_types::semantic::SemanticAnalysisIdentity {
        project_config_hash: project_config_hash.to_string(),
        ..Default::default()
    }
}

fn meta_with_identity(
    identity: fallow_types::semantic::SemanticAnalysisIdentity,
) -> fallow_types::envelope::TypeAwareMeta {
    fallow_types::envelope::TypeAwareMeta {
        identity: Some(identity),
        ..Default::default()
    }
}

#[test]
fn degrade_reason_absent_for_fully_syntactic_comparison() {
    let base = snapshot_with_type_aware(None, Vec::new());
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), None),
        None
    );
    assert_eq!(type_aware_attribution_degrade_reason(None, None), None);
}

/// Regression test for #2102: a side without a semantic identity made no
/// semantic claims, so the identity of the other side cannot conflict with
/// it and the comparison must not degrade.
#[test]
fn degrade_reason_absent_when_only_one_side_has_type_aware_identity() {
    let base = snapshot_with_type_aware(Some(identity_with_hash("hash-a")), Vec::new());
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), None),
        None
    );

    let base = snapshot_with_type_aware(None, Vec::new());
    let head = meta_with_identity(identity_with_hash("hash-a"));
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        None
    );
}

/// Regression test for #2102: the deferred project-config hash is compatible
/// with any concrete hash, so a diff that adds a file must not degrade.
#[test]
fn degrade_reason_absent_for_deferred_vs_concrete_project_config_hash() {
    let deferred = identity_with_hash(fallow_types::semantic::DEFERRED_PROJECT_CONFIG_HASH);
    let concrete = identity_with_hash("sha256:concrete");

    let base = snapshot_with_type_aware(Some(deferred.clone()), Vec::new());
    let head = meta_with_identity(concrete.clone());
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        None
    );

    let base = snapshot_with_type_aware(Some(concrete), Vec::new());
    let head = meta_with_identity(deferred);
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        None
    );
}

#[test]
fn degrade_reason_when_semantic_identities_are_incompatible() {
    let base = snapshot_with_type_aware(Some(identity_with_hash("hash-a")), Vec::new());
    let head = meta_with_identity(identity_with_hash("hash-b"));
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        Some("their semantic analysis identities are incompatible")
    );
}

#[test]
fn degrade_reason_absent_when_identities_and_gap_signatures_match() {
    let base = snapshot_with_type_aware(Some(identity_with_hash("hash-a")), Vec::new());
    let head = meta_with_identity(identity_with_hash("hash-a"));
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        None
    );
}

#[test]
fn degrade_reason_when_gap_signatures_differ() {
    let base = snapshot_with_type_aware(Some(identity_with_hash("hash-a")), Vec::new());
    let mut head = meta_with_identity(identity_with_hash("hash-a"));
    head.queries = vec![fallow_types::semantic::SemanticQuerySummary {
        query_id: 0,
        capability: fallow_types::semantic::SemanticCapability::SymbolUse,
        assertion: "candidate usage refinement".to_string(),
        status: fallow_types::semantic::SemanticCompleteness::Partial,
        reason_code: None,
        total_evidence_count: 0,
        truncated: false,
        input_gaps: Vec::new(),
        omissions: Vec::new(),
        actions: Vec::new(),
    }];
    assert_eq!(
        type_aware_attribution_degrade_reason(Some(&base), Some(&head)),
        Some("their incomplete semantic query reasons or omissions differ")
    );
}

/// Issue #2220: each demotion source has a label that names the deciding diff.
#[test]
fn dupe_demotion_diff_source_labels_cover_every_state() {
    assert_eq!(
        DupeDemotionDiffSource::Shared("--diff-file pr.diff".to_string()).label("main"),
        "--diff-file pr.diff",
    );
    assert_eq!(
        DupeDemotionDiffSource::Worktree.label("origin/main"),
        "merge-base worktree diff vs origin/main",
    );
    assert_eq!(
        DupeDemotionDiffSource::Skipped.label("main"),
        "skipped: no diff available",
    );
}

#[cfg(unix)]
#[test]
fn remap_focus_files_does_not_canonicalize_through_symlinks() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let real = tmp.path().join("real");
    let link = tmp.path().join("link");
    fs::create_dir_all(&real).expect("real dir");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let canonical = link.canonicalize().expect("canonicalize symlink");
    assert_ne!(link, canonical, "symlink should not equal its target");

    let from_root = PathBuf::from("/repo");
    let mut focus = FxHashSet::default();
    focus.insert(from_root.join("src/foo.ts"));

    let remapped = remap_focus_files(&focus, &from_root, &link)
        .expect("remap should succeed for in-prefix files");

    let expected = link.join("src/foo.ts");
    assert!(
        remapped.contains(&expected),
        "remapped paths must keep the un-canonical to_root prefix; got {remapped:?}, expected entry {expected:?}"
    );
}

#[test]
fn remap_focus_files_skips_paths_outside_from_root() {
    let from_root = PathBuf::from("/repo/apps/web");
    let to_root = PathBuf::from("/wt/apps/web");
    let mut focus = FxHashSet::default();
    focus.insert(PathBuf::from("/repo/apps/web/src/in.ts"));
    focus.insert(PathBuf::from("/repo/services/api/src/out.ts"));

    let remapped =
        remap_focus_files(&focus, &from_root, &to_root).expect("partial map should succeed");

    assert_eq!(remapped.len(), 1);
    assert!(remapped.contains(&PathBuf::from("/wt/apps/web/src/in.ts")));
}

#[test]
fn remap_focus_files_returns_none_when_no_paths_map() {
    let from_root = PathBuf::from("/repo/apps/web");
    let to_root = PathBuf::from("/wt/apps/web");
    let mut focus = FxHashSet::default();
    focus.insert(PathBuf::from("/elsewhere/foo.ts"));

    let remapped = remap_focus_files(&focus, &from_root, &to_root);
    assert!(
        remapped.is_none(),
        "remap should return None when no paths can be mapped, falling caller back to full corpus"
    );
}

/// The changed-file set comes from `git rev-parse --show-toplevel`, whose
/// spelling can differ from the canonical root of the caller. Those paths must
/// still map: an unmappable set leaves the base snapshot unfiltered, and a
/// filter with the resulting empty set removed every base finding, so each
/// inherited head finding looked introduced under the new-only gate.
#[cfg(unix)]
#[test]
fn remap_focus_files_maps_paths_spelled_against_an_uncanonical_root() {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let real = tmp.path().join("real");
    let link = tmp.path().join("link");
    fs::create_dir_all(real.join("src")).expect("real src dir");
    fs::write(real.join("src/foo.ts"), "export const foo = 1;\n").expect("source file");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");

    let mut focus = FxHashSet::default();
    focus.insert(real.join("src/foo.ts"));

    let to_root = PathBuf::from("/wt");
    let remapped = remap_focus_files(&focus, &link, &to_root)
        .expect("paths spelled against an uncanonical root must still map");

    assert!(
        remapped.contains(&to_root.join("src/foo.ts")),
        "expected the focus path to map through the canonicalized root; got {remapped:?}"
    );
}

#[test]
fn base_focus_files_add_the_pre_rename_paths() {
    let changed: FxHashSet<PathBuf> = std::iter::once(PathBuf::from("/repo/src/new.ts")).collect();
    let renames = vec![crate::changed_files::RenamedFile {
        from: PathBuf::from("/repo/src/old.ts"),
        to: PathBuf::from("/repo/src/new.ts"),
    }];

    let focus = base_focus_files(&changed, &renames);

    let expected: FxHashSet<PathBuf> = [
        PathBuf::from("/repo/src/new.ts"),
        PathBuf::from("/repo/src/old.ts"),
    ]
    .into_iter()
    .collect();
    assert_eq!(focus, expected);
}

fn unused_dependency(package: &str, manifest: &Path) -> UnusedDependencyFinding {
    UnusedDependencyFinding::with_actions(UnusedDependency {
        package_name: package.to_string(),
        location: DependencyLocation::Dependencies,
        path: manifest.to_path_buf(),
        line: 5,
        used_in_workspaces: Vec::new(),
        declared_and_imported_in: Vec::new(),
    })
}

/// Push one finding anchored to `changed` (`kept`) and one anchored to
/// `unchanged` (`dropped`) into each dependency collection.
fn fill_dependency_collections(results: &mut AnalysisResults, changed: &Path, unchanged: &Path) {
    use fallow_types::output_dead_code::{
        DevDependencyInProductionFinding, TestOnlyDependencyFinding, TypeOnlyDependencyFinding,
        UnusedCatalogEntryFinding, UnusedDevDependencyFinding, UnusedOptionalDependencyFinding,
    };
    use fallow_types::results::{
        DevDependencyInProduction, TestOnlyDependency, TypeOnlyDependency, UnusedCatalogEntry,
    };

    for (name, manifest) in [("kept", changed), ("dropped", unchanged)] {
        let unused = UnusedDependency {
            package_name: name.to_string(),
            location: DependencyLocation::Dependencies,
            path: manifest.to_path_buf(),
            line: 5,
            used_in_workspaces: Vec::new(),
            declared_and_imported_in: Vec::new(),
        };
        results
            .unused_dependencies
            .push(unused_dependency(name, manifest));
        results
            .unused_dev_dependencies
            .push(UnusedDevDependencyFinding::with_actions(unused.clone()));
        results
            .unused_optional_dependencies
            .push(UnusedOptionalDependencyFinding::with_actions(unused));
        results
            .type_only_dependencies
            .push(TypeOnlyDependencyFinding::with_actions(
                TypeOnlyDependency {
                    package_name: name.to_string(),
                    path: manifest.to_path_buf(),
                    line: 5,
                    declared_and_imported_in: Vec::new(),
                },
            ));
        results
            .test_only_dependencies
            .push(TestOnlyDependencyFinding::with_actions(
                TestOnlyDependency {
                    package_name: name.to_string(),
                    path: manifest.to_path_buf(),
                    line: 5,
                },
            ));
        results.dev_dependencies_in_production.push(
            DevDependencyInProductionFinding::with_actions(DevDependencyInProduction {
                package_name: name.to_string(),
                path: manifest.to_path_buf(),
                line: 5,
            }),
        );
        results
            .unused_catalog_entries
            .push(UnusedCatalogEntryFinding::with_actions(
                UnusedCatalogEntry {
                    entry_name: name.to_string(),
                    catalog_name: "default".to_string(),
                    path: manifest.to_path_buf(),
                    line: 3,
                    hardcoded_consumers: Vec::new(),
                    delegated: false,
                },
            ));
    }
}

/// Narrow `results` to `changed`, as the audit does without a base.
fn retain_change(results: &mut AnalysisResults, root: &Path, changed: &FxHashSet<PathBuf>) {
    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    ChangeFindings::new(root, changed, None, IgnoredFindings::of(&config)).retain(results);
}

#[test]
fn dependency_findings_stay_only_for_changed_manifests() {
    let root = PathBuf::from("/repo");
    let changed_manifest = root.join("packages/a/package.json");
    let unchanged_manifest = root.join("package.json");
    let mut results = AnalysisResults::default();
    fill_dependency_collections(&mut results, &changed_manifest, &unchanged_manifest);
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: root.join("src/unchanged.ts"),
            export_name: "value".to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let changed: FxHashSet<PathBuf> = std::iter::once(changed_manifest).collect();

    retain_change(&mut results, &root, &changed);

    macro_rules! names {
        ($field:ident, $name:expr) => {
            (
                stringify!($field),
                results.$field.iter().map($name).collect::<Vec<&str>>(),
            )
        };
    }
    let collections = [
        names!(unused_dependencies, |f| f.dep.package_name.as_str()),
        names!(unused_dev_dependencies, |f| f.dep.package_name.as_str()),
        names!(unused_optional_dependencies, |f| f
            .dep
            .package_name
            .as_str()),
        names!(type_only_dependencies, |f| f.dep.package_name.as_str()),
        names!(test_only_dependencies, |f| f.dep.package_name.as_str()),
        names!(dev_dependencies_in_production, |f| f
            .dep
            .package_name
            .as_str()),
        names!(unused_catalog_entries, |f| f.entry.entry_name.as_str()),
    ];
    for (collection, names) in collections {
        assert_eq!(names, vec!["kept"], "{collection}");
    }
    assert!(results.unused_exports.is_empty());
}

/// A catalog finding carries its file relative to the analysis root.
#[test]
fn a_relative_catalog_anchor_resolves_against_the_root() {
    let root = PathBuf::from("/repo");
    let finding = |path: &str| {
        fallow_types::output_dead_code::UnusedCatalogEntryFinding::with_actions(
            fallow_types::results::UnusedCatalogEntry {
                entry_name: "old-react".to_string(),
                catalog_name: "default".to_string(),
                path: PathBuf::from(path),
                line: 3,
                hardcoded_consumers: Vec::new(),
                delegated: false,
            },
        )
    };
    let mut results = AnalysisResults::default();
    results
        .unused_catalog_entries
        .push(finding("pnpm-workspace.yaml"));
    let changed: FxHashSet<PathBuf> = std::iter::once(root.join("pnpm-workspace.yaml")).collect();

    retain_change(&mut results, &root, &changed);
    assert_eq!(results.unused_catalog_entries.len(), 1);

    let changed: FxHashSet<PathBuf> =
        std::iter::once(root.join("packages/a/package.json")).collect();
    retain_change(&mut results, &root, &changed);
    assert!(results.unused_catalog_entries.is_empty());
}

#[test]
fn production_flags_decide_the_shared_parse() {
    use crate::project_config::ProductionFlags;

    let all_production = ProductionFlags::from_cli(true, None, None, None);
    assert!(all_production.modes().all_match());
    assert_eq!(
        all_production.override_for(fallow_config::ProductionAnalysis::Health),
        Some(true)
    );

    let split = ProductionFlags::from_cli(false, Some(true), None, None);
    assert!(!split.modes().dead_code_matches_health());
    assert_eq!(
        split.override_for(fallow_config::ProductionAnalysis::Health),
        None,
        "without a flag, the config decides"
    );
    assert!(
        split.effective(
            fallow_config::ProductionAnalysis::Health,
            &fallow_config::ProductionConfig::Global(true)
        ),
        "the config decides a mode that no flag sets"
    );
}

#[test]
fn tokens_equivalent_whitespace_only() {
    let a = "export const x = 1;\nexport const y = 2;\n";
    let b = "export const x = 1;\n\n\nexport const y = 2;\n";
    assert!(
        js_ts_tokens_equivalent(Path::new("a.ts"), a, b),
        "whitespace-only change must be treated as equivalent"
    );
}

#[test]
fn tokens_equivalent_comment_only_change() {
    let a = "export const x = 1;\n";
    let b = "// note\nexport const x = 1;\n";
    assert!(
        js_ts_tokens_equivalent(Path::new("a.ts"), a, b),
        "comment-only change must be treated as equivalent (comments emit no tokens)"
    );
}

#[test]
fn tokens_equivalent_identifier_rename_is_not_equivalent() {
    let a = "export const a = 1;\n";
    let b = "export const b = 1;\n";
    assert!(
        !js_ts_tokens_equivalent(Path::new("a.ts"), a, b),
        "identifier rename must be treated as non-equivalent"
    );
}

#[test]
fn tokens_equivalent_string_literal_change_is_not_equivalent() {
    let a = r#"import x from "./a";"#;
    let b = r#"import x from "./b";"#;
    assert!(
        !js_ts_tokens_equivalent(Path::new("a.ts"), a, b),
        "string-literal change must be treated as non-equivalent"
    );
}

#[test]
fn tokens_equivalent_fallow_ignore_marker_forces_false() {
    // The guard fires before tokenization, so a suppression change is never
    // skipped, even for identical content.
    let code = "// fallow-ignore-next-line unused-exports\nexport const x = 1;\n";
    assert!(
        !js_ts_tokens_equivalent(Path::new("a.ts"), code, code),
        "fallow-ignore marker in either side must force false"
    );
}

#[test]
fn tokens_equivalent_comment_markers_force_false() {
    // Fallow reads these markers from comments, and the tokenizer skips
    // comments. A change to one of them can change the findings.
    for comment in [
        "/** @expected-unused */",
        "/** @public */",
        "/** @api public */",
        "/** @internal */",
        "/** @beta */",
        "/** @alpha */",
        "/** @type {import('./types').Foo} */",
        "/** @deprecated use y */",
        "/** @jsxImportSource preact */",
        "/** @jsxRuntime classic */",
        "/** @import { Foo } from './types' */",
        "/// <reference types=\"node\" />",
        "// fallow-override-threshold-next-line cyclomatic 30",
        "// @ts-expect-error",
    ] {
        let tagged = format!("{comment}\nexport const x = 1;\n");
        let plain = "/** */\nexport const x = 1;\n";
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), &tagged, plain),
            "a change to `{comment}` must force false"
        );
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), plain, &tagged),
            "a change to `{comment}` must force false in either direction"
        );
    }
}

/// This syntax has no duplication token, but it changes complexity, member
/// usage or types. Reuse would report a new finding as inherited.
#[test]
fn tokens_equivalent_syntax_without_a_token_is_not_equivalent() {
    for (path, current, base) in [
        ("a.ts", "f(a?.b);", "f(a.b);"),
        ("a.ts", "a?.();", "a();"),
        ("a.ts", "f(a!.b);", "f(a.b);"),
        (
            "a.ts",
            "class A { #a; #b; f() { return this.#a; } }",
            "class A { #a; #b; f() { return this.#b; } }",
        ),
        (
            "a.ts",
            "class A { private f() {} }",
            "class A { public f() {} }",
        ),
        ("a.ts", "type T = A | B;", "type T = A & B;"),
        ("a.js", "f((a + b) * a);", "f(a + b * a);"),
        ("a.js", "f(<p>One</p>);", "f(<p>Two</p>);"),
    ] {
        assert!(
            !js_ts_tokens_equivalent(Path::new(path), current, base),
            "must refuse reuse: {current:?} versus {base:?}"
        );
    }
    for path in ["a.js", "a.jsx", "a.tsx"] {
        assert!(
            js_ts_tokens_equivalent(
                Path::new(path),
                "f(<p>One</p>, a?.b); // note",
                "f( <p>One</p>,\n  a?.b );",
            ),
            "a layout change of {path} must keep reuse"
        );
    }
    assert!(
        js_ts_tokens_equivalent(
            Path::new("a.js"),
            "if (!ready) return; // note",
            "if (!ready) return;",
        ),
        "a CommonJS file with a top-level return must keep reuse"
    );
}

/// The import or export form decides which exports a file credits and
/// whether the edge is type-only, so a change of the form must refuse reuse.
#[test]
fn tokens_equivalent_import_and_export_form_change_is_not_equivalent() {
    for (current, base) in [
        ("import a from './x';", "import * as a from './x';"),
        (
            "import a, * as b from './x';",
            "import a, { b } from './x';",
        ),
        ("import type { A } from './x';", "import { A } from './x';"),
        ("import { type A } from './x';", "import { A } from './x';"),
        ("export type { A } from './x';", "export { A } from './x';"),
        ("export { type A } from './x';", "export { A } from './x';"),
        (
            "type A = 1;\nexport type { A };",
            "type A = 1;\nexport { A };",
        ),
        ("export type * from './x';", "export * from './x';"),
    ] {
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), current, base),
            "a form change must refuse reuse: {current:?} versus {base:?}"
        );
    }
    assert!(js_ts_tokens_equivalent(
        Path::new("a.ts"),
        "import type { A } from './x';\nimport * as b from './y';",
        "import   type {A} from './x'\nimport * as   b from './y'",
    ));
}

/// The exported name of a namespace re-export is the export that a
/// consumer imports. A change of it, or a change between a star re-export
/// and a namespace re-export, changes the export graph.
#[test]
fn tokens_equivalent_namespace_re_export_name_change_is_not_equivalent() {
    for (current, base) in [
        ("export * as a from './x';", "export * as b from './x';"),
        ("export * as a from './x';", "export * from './x';"),
    ] {
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), current, base),
            "a re-export change must refuse reuse: {current:?} versus {base:?}"
        );
    }
    assert!(js_ts_tokens_equivalent(
        Path::new("a.ts"),
        "export * as a from './x';",
        "export  *  as  a  from  './x' ;",
    ));
}

#[test]
fn tokens_equivalent_non_js_extension_is_false() {
    let a = ".foo { color: red; }\n";
    let b = ".foo {\n  color: red;\n}\n";
    assert!(
        !js_ts_tokens_equivalent(Path::new("styles.css"), a, b),
        "non-JS/TS extension must always return false"
    );
}

#[test]
fn tokens_equivalent_template_literal_content_change_is_not_equivalent() {
    for (current, base) in [
        ("const p = `./pages/${x}`;", "const p = `./views/${x}`;"),
        (r"const p = tag`\n`;", r"const p = tag`\u000a`;"),
    ] {
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), current, base),
            "template content must refuse reuse: {current:?} versus {base:?}"
        );
    }
    assert!(js_ts_tokens_equivalent(
        Path::new("a.ts"),
        "// leading comment\nconst p = `./pages/${x}`;",
        "const p=`./pages/${x}`; // trailing comment\n"
    ));
}

/// A dynamic import with a template literal feeds module-resolution pattern
/// edges, so the `import(` marker refuses reuse for it.
#[test]
fn tokens_equivalent_dynamic_import_template_change_is_not_equivalent() {
    let a = "const p = import(`./pages/${x}`);\n";
    let b = "const p = import(`./views/${x}`);\n";
    assert!(
        !js_ts_tokens_equivalent(Path::new("a.ts"), a, b),
        "a dynamic import pattern change must force false"
    );
}

#[test]
fn tokens_equivalent_regex_literal_content_change_is_not_equivalent() {
    for (current, base) in [
        ("const re = /^foo/;", "const re = /^bar/;"),
        ("const re = /^foo/i;", "const re = /^foo/g;"),
        ("const re = /^foo/gi;", "const re = /^foo/ig;"),
    ] {
        assert!(
            !js_ts_tokens_equivalent(Path::new("a.ts"), current, base),
            "regex content must refuse reuse: {current:?} versus {base:?}"
        );
    }
    assert!(js_ts_tokens_equivalent(
        Path::new("a.ts"),
        "// leading comment\nconst re = /^foo/i;",
        "const re=/^foo/i; // trailing comment\n"
    ));
}

#[test]
fn analysis_input_and_doc_classification() {
    assert!(is_analysis_input(Path::new("src/app.ts")));
    assert!(is_analysis_input(Path::new("src/app.tsx")));
    assert!(is_analysis_input(Path::new("src/app.js")));
    assert!(is_analysis_input(Path::new("src/app.jsx")));
    assert!(is_analysis_input(Path::new("src/app.mts")));
    assert!(is_analysis_input(Path::new("src/app.vue")));
    assert!(is_analysis_input(Path::new("src/styles.css")));

    assert!(!is_analysis_input(Path::new("README.md")));
    assert!(!is_analysis_input(Path::new("package.json")));
    assert!(!is_analysis_input(Path::new("image.png")));

    assert!(is_non_behavioral_doc(Path::new("README.md")));
    assert!(is_non_behavioral_doc(Path::new("CHANGELOG.txt")));
    assert!(is_non_behavioral_doc(Path::new("docs/guide.rst")));
    assert!(is_non_behavioral_doc(Path::new("docs/guide.adoc")));

    // `.json` is neither an analysis input nor a documentation file, so the
    // reuse check treats it as behavioral.
    assert!(!is_non_behavioral_doc(Path::new("package.json")));
}

/// [`BaseFileReader`] keeps a missing object (the file is new since base)
/// apart from a request that cannot be written.
#[test]
fn base_file_reader_distinguishes_missing_from_error() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = seeded_repo(tmp.path());
    let mut reader = BaseFileReader::spawn(&repo).expect("reader should spawn");

    assert!(
        matches!(
            reader.read("HEAD", Path::new("README.md")),
            BaseRead::Content(content) if content == "seed\n"
        ),
        "a committed file reads back as content"
    );
    assert_eq!(
        reader.read("HEAD", Path::new("absent.ts")),
        BaseRead::Missing,
        "an object absent at base is Missing, not an error"
    );
    assert_eq!(
        reader.read("HEAD", Path::new("a\nb.ts")),
        BaseRead::Error,
        "a newline path cannot be requested over the batch protocol"
    );
}

#[test]
fn a_docs_only_change_reuses_the_head_run_as_the_base() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = seeded_repo(tmp.path());
    fs::write(repo.join("README.md"), "changed\n").expect("edit docs");
    let changed: FxHashSet<PathBuf> = std::iter::once(repo.join("README.md")).collect();

    assert!(can_reuse_current_as_base(
        &repo, None, "HEAD", &changed, false
    ));

    fs::write(repo.join("package.json"), "{}\n").expect("add manifest");
    let changed: FxHashSet<PathBuf> = [repo.join("README.md"), repo.join("package.json")]
        .into_iter()
        .collect();
    assert!(
        !can_reuse_current_as_base(&repo, None, "HEAD", &changed, false),
        "a manifest change can change findings"
    );
}

#[test]
fn the_worktree_diff_of_a_run_is_read_one_time() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = seeded_repo(tmp.path());
    fs::write(repo.join("README.md"), "seed\nfirst\n").expect("edit file");
    let changed = FxHashSet::default();
    let change = RunChange::new(&repo, "HEAD", None, &changed);

    let first = change
        .diff_index()
        .expect("git gives a diff")
        .added_line_count();
    assert_eq!(first, 1);

    fs::write(repo.join("README.md"), "seed\nfirst\nsecond\n").expect("edit file again");
    assert_eq!(
        change
            .diff_index()
            .map(fallow_output::DiffIndex::added_line_count),
        Some(1),
        "every phase of the run reads the diff of the first read"
    );
}

#[test]
fn a_run_with_a_shared_diff_reads_no_worktree_diff() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = seeded_repo(tmp.path());
    fs::write(repo.join("README.md"), "seed\nfirst\n").expect("edit file");
    let changed = FxHashSet::default();
    let index = fallow_output::DiffIndex::default();
    let shared = SharedDiff {
        index: &index,
        label: "--diff-file x",
    };
    let change = RunChange::new(&repo, "HEAD", Some(shared), &changed);

    assert_eq!(
        change
            .diff_index()
            .map(fallow_output::DiffIndex::added_line_count),
        Some(0),
        "the shared diff decides, not the worktree"
    );
}

fn branching_totals(
    branch_points: u32,
    functions: u32,
    peak: u16,
) -> fallow_types::extract::FileBranching {
    fallow_types::extract::FileBranching {
        branch_points,
        functions,
        peak_cyclomatic: peak,
        cognitive: branch_points,
        cognitive_nesting_weight: 0,
        has_module_unit: false,
        has_synthetic_units: false,
    }
}

fn snapshot_with_branching(
    entries: &[(&str, fallow_types::extract::FileBranching)],
) -> AuditKeySnapshot {
    AuditKeySnapshot {
        branching: entries
            .iter()
            .map(|(path, totals)| ((*path).to_string(), *totals))
            .collect(),
        ..AuditKeySnapshot::default()
    }
}

#[test]
fn renaming_a_file_moves_its_branching_totals_onto_the_head_path() {
    // Without the remap, the base entry keeps the old path, the head entry
    // looks like a new file, and a pure rename reads as new branching.
    let root = Path::new("/repo");
    let mut snapshot = snapshot_with_branching(&[("src/old.ts", branching_totals(11, 4, 6))]);
    let renames = vec![crate::changed_files::RenamedFile {
        from: root.join("src/old.ts"),
        to: root.join("src/new.ts"),
    }];

    snapshot.remap_for_renames(&renames, root);

    assert!(!snapshot.branching.contains_key("src/old.ts"));
    assert_eq!(
        snapshot.branching.get("src/new.ts").copied(),
        Some(branching_totals(11, 4, 6))
    );
}

#[test]
fn a_file_untouched_by_a_rename_keeps_its_branching_key() {
    let root = Path::new("/repo");
    let mut snapshot = snapshot_with_branching(&[
        ("src/old.ts", branching_totals(11, 4, 6)),
        ("src/other.ts", branching_totals(3, 2, 4)),
    ]);
    let renames = vec![crate::changed_files::RenamedFile {
        from: root.join("src/old.ts"),
        to: root.join("src/new.ts"),
    }];

    snapshot.remap_for_renames(&renames, root);

    assert_eq!(
        snapshot.branching.get("src/other.ts").copied(),
        Some(branching_totals(3, 2, 4))
    );
    assert_eq!(snapshot.branching.len(), 2);
}

#[test]
fn a_rename_moves_dead_code_keys_onto_the_head_path() {
    let root = Path::new("/repo");
    let mut snapshot = AuditKeySnapshot {
        dead_code: std::iter::once("unused-export:src/util.ts:oldUnused".to_string()).collect(),
        ..AuditKeySnapshot::default()
    };
    let renames = vec![crate::changed_files::RenamedFile {
        from: root.join("src/util.ts"),
        to: root.join("src/helpers.ts"),
    }];

    snapshot.remap_for_renames(&renames, root);

    assert!(
        snapshot
            .dead_code
            .contains("unused-export:src/helpers.ts:oldUnused"),
        "{:?}",
        snapshot.dead_code
    );
}

/// Analyses with one unused export in `src/util.ts`.
struct StubAnalyses {
    results: AnalysisResults,
    config: ResolvedConfig,
    root: PathBuf,
}

impl StubAnalyses {
    fn new(root: &Path) -> Self {
        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: root.join("src/util.ts"),
                export_name: "unusedValue".to_string(),
                is_type_only: false,
                line: 1,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_types::output_format::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        Self {
            results,
            config,
            root: root.to_path_buf(),
        }
    }
}

impl AuditAnalyses for StubAnalyses {
    fn view(&self) -> AuditAnalysesView<'_> {
        AuditAnalysesView {
            dead_code: Some(DeadCodeView {
                results: &self.results,
                config: &self.config,
                root: &self.root,
                type_aware: None,
                syntactic_keys: None,
                hidden: None,
                other_workspace_moves: None,
                public_api: None,
                public_api_consumers: None,
                public_api_signatures: None,
                public_api_signatures_fell_back: false,
                own_config_unused_code: None,
                critical_entries: None,
            }),
            ..AuditAnalysesView::default()
        }
    }

    fn dead_code_results_mut(&mut self) -> Option<&mut AnalysisResults> {
        Some(&mut self.results)
    }

    fn range_marker_problems_mut(
        &mut self,
    ) -> &mut [fallow_types::duplication::RangeMarkerFinding] {
        &mut []
    }

    fn health_report_mut(&mut self) -> Option<&mut HealthReport> {
        None
    }

    fn record_type_aware_warning(&mut self, _warning: &str) {}

    fn record_dead_code_diagnostic(&mut self, _diagnostic: WorkspaceDiagnostic) {}
}

/// Only type-aware analysis reports a class member of a framework contract.
/// The syntactic pass with the base config cannot report it, so a config edit
/// does not make the old finding look new.
#[test]
fn a_config_edit_keeps_an_old_semantic_only_member() {
    let root = Path::new("/project");
    let member = |name: &str| {
        UnusedClassMemberFinding::with_actions(UnusedMember {
            path: root.join("src/guard.ts"),
            parent_name: "Guard".to_owned(),
            member_name: name.to_owned(),
            kind: fallow_types::extract::MemberKind::ClassMethod,
            line: 1,
            col: 0,
        })
    };
    let mut head = StubAnalyses::new(root);
    head.results.unused_exports.clear();
    head.results.unused_class_members = vec![
        member("canActivate").semantic_only_candidate(),
        member("plain"),
    ];
    let keys = dead_code_keys(&head.results, root);
    let mut base = AuditKeySnapshot {
        syntactic_dead_code: Some(keys.clone()),
        dead_code: keys.clone(),
        unscoped_dead_code: keys,
        own_config_unused_code: Some(OwnConfigKeys::default()),
        ..AuditKeySnapshot::default()
    };

    base.settle_own_config(head.view().dead_code.as_ref().expect("dead code"));

    let kept: Vec<&String> = base.unscoped_dead_code.iter().collect();
    assert_eq!(kept, ["unused-class-member:src/guard.ts:Guard:canActivate"]);
    assert_eq!(base.dead_code, base.unscoped_dead_code);
}

struct StubCheckout(PathBuf);

impl BaseCheckout for StubCheckout {
    fn path(&self) -> &Path {
        &self.0
    }
}

/// A backend that counts every base checkout and base run.
struct CountingBackend {
    root: PathBuf,
    base_calls: std::sync::atomic::AtomicUsize,
}

impl AuditBackend for CountingBackend {
    fn has_changed_markdown_source(&self, changed: &FxHashSet<PathBuf>) -> bool {
        changed.contains(&self.root.join("docs/start.md"))
    }

    type Analyses = StubAnalyses;
    type Checkout = StubCheckout;
    type CacheKey = ();
    type Error = ();

    fn run_head(&self, _changed_files: &FxHashSet<PathBuf>) -> Result<StubAnalyses, ()> {
        Ok(StubAnalyses::new(&self.root))
    }

    fn create_base_checkout(
        &self,
        _base_ref: &str,
        _base_sha: Option<&str>,
    ) -> Result<StubCheckout, ()> {
        self.base_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(StubCheckout(self.root.clone()))
    }

    fn run_base(
        &self,
        _base_root: &Path,
        _focus: Option<&FxHashSet<PathBuf>>,
    ) -> Result<StubAnalyses, ()> {
        self.base_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut base = StubAnalyses::new(&self.root);
        base.results.unused_exports.clear();
        Ok(base)
    }
}

#[test]
fn a_declared_markdown_change_needs_a_base_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = dunce::canonicalize(seeded_repo(tmp.path())).unwrap();
    let backend = CountingBackend {
        root: repo.clone(),
        base_calls: std::sync::atomic::AtomicUsize::new(0),
    };
    let changed_files = FxHashSet::from_iter([repo.join("docs/start.md")]);
    let input = AuditRunInput {
        root: &repo,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: None,
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        compare_line_counts: false,
    };
    let result = run(&backend, input).unwrap().unwrap();
    assert!(!result.outcome.base_snapshot_skipped);
    assert!(backend.base_calls.load(std::sync::atomic::Ordering::SeqCst) > 0);
}

/// A whitespace-only edit lets the head run stand in for the base: the run
/// creates no base checkout, runs no base analyses, and keeps the head keys
/// as the base snapshot, so the unused export is inherited.
#[test]
fn a_reused_head_run_keeps_the_head_keys_as_the_base_snapshot() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    // The git toplevel is canonical, so the changed paths must be canonical
    // too (the macOS temporary directory is a symbolic link).
    let repo = dunce::canonicalize(seeded_repo(tmp.path())).expect("canonical repo root");
    let util = "export const unusedValue = 1;\n";
    fs::create_dir_all(repo.join("src")).expect("src dir should be created");
    fs::write(repo.join("src/util.ts"), util).expect("write util");
    git(&repo, &["add", "."]);
    git(
        &repo,
        &["-c", "commit.gpgsign=false", "commit", "-m", "util"],
    );
    fs::write(repo.join("src/util.ts"), format!("{util}\n\n")).expect("edit util");
    let changed: FxHashSet<PathBuf> = std::iter::once(repo.join("src/util.ts")).collect();
    assert!(
        can_reuse_current_as_base(&repo, None, "HEAD", &changed, false),
        "the whitespace-only edit must reach the reuse path"
    );
    let backend = CountingBackend {
        root: repo.clone(),
        base_calls: std::sync::atomic::AtomicUsize::new(0),
    };

    let run = run(
        &backend,
        AuditRunInput {
            root: &repo,
            gate: AuditGate::NewOnly,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed,
            unscoped_changed_files: None,
            inherited_base_refs: &[],
            compare_line_counts: false,
        },
    )
    .expect("the stub backend does not fail")
    .expect("the run has changed files");

    assert_eq!(
        backend.base_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the reuse path must not check out or analyze the base"
    );
    assert!(run.outcome.base_snapshot_skipped);
    let head_keys = AuditKeySnapshot::from_view(&run.analyses.view()).dead_code;
    let base_keys = run
        .outcome
        .base_snapshot
        .as_ref()
        .map(|snapshot| snapshot.dead_code.clone());
    assert_eq!(base_keys, Some(head_keys.clone()));
    assert!(
        head_keys.contains("unused-export:src/util.ts:unusedValue"),
        "{head_keys:?}"
    );
    assert_eq!(run.outcome.attribution.dead_code_inherited, 1);
    assert_eq!(run.outcome.attribution.dead_code_introduced, 0);
    let typed = programmatic_base_snapshot(&run.outcome)
        .expect("the typed output keeps the reused base snapshot");
    assert!(
        typed
            .dead_code
            .contains("unused-export:src/util.ts:unusedValue"),
        "{:?}",
        typed.dead_code
    );
}

#[test]
fn reused_head_scopes_dependency_findings_before_taking_base_snapshot() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = dunce::canonicalize(seeded_repo(tmp.path())).expect("canonical repo root");
    let util = "export const unusedValue = 1;\n";
    fs::create_dir_all(repo.join("src")).expect("src dir should be created");
    fs::write(repo.join("src/util.ts"), util).expect("write util");
    git(&repo, &["add", "."]);
    git(
        &repo,
        &["-c", "commit.gpgsign=false", "commit", "-m", "util"],
    );
    fs::write(repo.join("src/util.ts"), format!("{util}\n\n")).expect("edit util");
    let changed: FxHashSet<PathBuf> = std::iter::once(repo.join("src/util.ts")).collect();

    struct DepBackend {
        root: PathBuf,
    }
    impl AuditBackend for DepBackend {
        type Analyses = StubAnalyses;
        type Checkout = StubCheckout;
        type CacheKey = ();
        type Error = ();

        fn run_head(&self, _changed_files: &FxHashSet<PathBuf>) -> Result<StubAnalyses, ()> {
            let mut analyses = StubAnalyses::new(&self.root);
            analyses.results.unused_dependencies.push(unused_dependency(
                "stale-pkg",
                &self.root.join("package.json"),
            ));
            Ok(analyses)
        }

        fn create_base_checkout(&self, _: &str, _: Option<&str>) -> Result<StubCheckout, ()> {
            unreachable!("reused head must not create a base checkout")
        }

        fn run_base(&self, _: &Path, _: Option<&FxHashSet<PathBuf>>) -> Result<StubAnalyses, ()> {
            unreachable!("reused head must not run base analyses")
        }
    }

    let result = run(
        &DepBackend { root: repo.clone() },
        AuditRunInput {
            root: &repo,
            gate: AuditGate::NewOnly,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed,
            unscoped_changed_files: None,
            inherited_base_refs: &[],
            compare_line_counts: false,
        },
    )
    .expect("stub backend succeeds")
    .expect("changed files present");

    assert!(result.outcome.base_snapshot_skipped);
    let head_keys = AuditKeySnapshot::from_view(&result.analyses.view()).dead_code;
    let base_keys = result
        .outcome
        .base_snapshot
        .as_ref()
        .expect("reused base snapshot")
        .dead_code
        .clone();
    assert_eq!(base_keys, head_keys);
    assert!(
        !base_keys.iter().any(|k| k.contains("stale-pkg")),
        "unchanged package.json dependency must be scoped out before snapshot: {base_keys:?}"
    );
}

struct TrackedCheckout {
    path: PathBuf,
    active: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl BaseCheckout for TrackedCheckout {
    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TrackedCheckout {
    fn drop(&mut self) {
        self.active
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

struct TrackingBackend {
    root: PathBuf,
    prepare_calls: std::sync::atomic::AtomicUsize,
    active_checkouts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    max_concurrent_checkouts: std::sync::atomic::AtomicUsize,
}

impl TrackingBackend {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            prepare_calls: std::sync::atomic::AtomicUsize::new(0),
            active_checkouts: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            max_concurrent_checkouts: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl AuditBackend for TrackingBackend {
    type Analyses = StubAnalyses;
    type Checkout = TrackedCheckout;
    type CacheKey = ();
    type Error = ();

    fn prepare(&self) {
        self.prepare_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn run_head(&self, _changed_files: &FxHashSet<PathBuf>) -> Result<StubAnalyses, ()> {
        Ok(StubAnalyses::new(&self.root))
    }

    fn create_base_checkout(&self, _: &str, _: Option<&str>) -> Result<TrackedCheckout, ()> {
        let now = self
            .active_checkouts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        self.max_concurrent_checkouts
            .fetch_max(now, std::sync::atomic::Ordering::SeqCst);
        Ok(TrackedCheckout {
            path: self.root.clone(),
            active: std::sync::Arc::clone(&self.active_checkouts),
        })
    }

    fn run_base(&self, _: &Path, _: Option<&FxHashSet<PathBuf>>) -> Result<StubAnalyses, ()> {
        Ok(StubAnalyses::new(&self.root))
    }
}

#[test]
fn gate_all_skips_prepare_and_inherited_base_waits_for_primary_checkout_drop() {
    use std::sync::atomic::Ordering;

    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = dunce::canonicalize(seeded_repo(tmp.path())).expect("canonical repo root");
    fs::create_dir_all(repo.join("src")).expect("src dir should be created");
    fs::write(repo.join("src/util.ts"), "export const a = 1;\n").expect("write util");
    git(&repo, &["add", "."]);
    git(
        &repo,
        &["-c", "commit.gpgsign=false", "commit", "-m", "util"],
    );
    fs::write(repo.join("src/util.ts"), "export const a = 2;\n").expect("edit util");
    let changed: FxHashSet<PathBuf> = std::iter::once(repo.join("src/util.ts")).collect();

    let all_backend = TrackingBackend::new(repo.clone());
    run(
        &all_backend,
        AuditRunInput {
            root: &repo,
            gate: AuditGate::All,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed.clone(),
            unscoped_changed_files: None,
            inherited_base_refs: &[],
            compare_line_counts: false,
        },
    )
    .expect("gate all succeeds");
    assert_eq!(all_backend.prepare_calls.load(Ordering::SeqCst), 0);

    let inherited_backend = TrackingBackend::new(repo.clone());
    let inherited = ["HEAD".to_owned()];
    run(
        &inherited_backend,
        AuditRunInput {
            root: &repo,
            gate: AuditGate::NewOnly,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed,
            unscoped_changed_files: None,
            inherited_base_refs: &inherited,
            compare_line_counts: false,
        },
    )
    .expect("inherited base run succeeds");
    assert_eq!(
        inherited_backend
            .max_concurrent_checkouts
            .load(Ordering::SeqCst),
        1,
        "primary checkout must drop before inherited base checkout starts"
    );
    assert_eq!(
        inherited_backend.active_checkouts.load(Ordering::SeqCst),
        0,
        "all checkouts must be dropped before run returns"
    );
}

struct EarlyDiffRiskBackend {
    root: PathBuf,
    config: ResolvedConfig,
    use_early_rules: bool,
}

impl AuditBackend for EarlyDiffRiskBackend {
    type Analyses = StubAnalyses;
    type Checkout = TrackedCheckout;
    type CacheKey = ();
    type Error = ();

    fn run_head(&self, _changed_files: &FxHashSet<PathBuf>) -> Result<StubAnalyses, ()> {
        Ok(StubAnalyses::new(&self.root))
    }

    fn create_base_checkout(&self, _: &str, _: Option<&str>) -> Result<TrackedCheckout, ()> {
        Ok(TrackedCheckout {
            path: self.root.clone(),
            active: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    fn run_base(&self, _: &Path, _: Option<&FxHashSet<PathBuf>>) -> Result<StubAnalyses, ()> {
        Ok(StubAnalyses::new(&self.root))
    }

    fn early_diff_risk_rules(&self) -> Option<crate::diff_risk::DiffRiskRules<'_>> {
        self.use_early_rules
            .then_some(crate::diff_risk::DiffRiskRules::Config(&self.config))
    }
}

#[test]
fn early_diff_risk_matches_deferred_diff_risk_on_all_gate_and_reused_head() {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let repo = dunce::canonicalize(seeded_repo(tmp.path())).expect("canonical repo root");
    fs::create_dir_all(repo.join("src")).expect("src dir should be created");
    fs::write(repo.join("src/util.ts"), "export const a = 1;\n").expect("write util");
    git(&repo, &["add", "."]);
    git(
        &repo,
        &["-c", "commit.gpgsign=false", "commit", "-m", "util"],
    );
    // Comment-only edit with a suppression triggers both ReusedHead (tokens
    // unchanged) and an added-suppression diff-risk finding.
    fs::write(
        repo.join("src/util.ts"),
        "// @ts-ignore\nexport const a = 1;\n",
    )
    .expect("edit util");
    let changed: FxHashSet<PathBuf> = std::iter::once(repo.join("src/util.ts")).collect();

    for gate in [AuditGate::All, AuditGate::NewOnly] {
        let make_config = || {
            fallow_config::FallowConfig::default().resolve(
                repo.clone(),
                fallow_types::output_format::OutputFormat::Json,
                1,
                true,
                true,
                None,
            )
        };
        let early_backend = EarlyDiffRiskBackend {
            root: repo.clone(),
            config: make_config(),
            use_early_rules: true,
        };
        let deferred_backend = EarlyDiffRiskBackend {
            root: repo.clone(),
            config: make_config(),
            use_early_rules: false,
        };
        let make_input = || AuditRunInput {
            root: &repo,
            gate,
            worsened: fallow_config::AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed.clone(),
            unscoped_changed_files: None,
            inherited_base_refs: &[],
            compare_line_counts: false,
        };
        let early = run(&early_backend, make_input())
            .expect("early run succeeds")
            .expect("early run has changes");
        let deferred = run(&deferred_backend, make_input())
            .expect("deferred run succeeds")
            .expect("deferred run has changes");
        if matches!(gate, AuditGate::NewOnly) {
            assert!(
                early.outcome.base_snapshot_skipped,
                "comment-only change exercises the ReusedHead path"
            );
        }
        assert!(!early.outcome.diff_risk.is_empty());
        assert_eq!(early.outcome.diff_risk, deferred.outcome.diff_risk);
        assert_eq!(early.outcome.verdict, deferred.outcome.verdict);
    }
}

fn public_api_snapshot(keys: &[&str], consumers: &[(&str, &[&str])]) -> AuditKeySnapshot {
    AuditKeySnapshot {
        public_api: keys.iter().map(|key| (*key).to_string()).collect(),
        public_api_consumers: consumers
            .iter()
            .map(|(key, files)| {
                (
                    (*key).to_string(),
                    files.iter().map(|file| (*file).to_string()).collect(),
                )
            })
            .collect(),
        ..AuditKeySnapshot::default()
    }
}

#[test]
fn removal_base_holds_only_keys_that_every_base_exposes() {
    let mut primary = public_api_snapshot(
        &["lib/index.ts::kept", "lib/index.ts::upstream"],
        &[("lib/index.ts::kept", &["app/a.ts"])],
    );
    // The default branch dropped `upstream` and has another consumer of
    // `kept`. Neither belongs to the change under review.
    let inherited = public_api_snapshot(
        &["lib/index.ts::kept"],
        &[("lib/index.ts::kept", &["app/b.ts"])],
    );

    primary.absorb_inherited(inherited);

    let removal_base: Vec<&String> = primary.public_api_removal_base().iter().collect();
    assert_eq!(removal_base, ["lib/index.ts::kept"]);
    assert!(primary.public_api.contains("lib/index.ts::upstream"));
    assert_eq!(
        primary.public_api_consumers.get("lib/index.ts::kept"),
        Some(&vec!["app/a.ts".to_string()])
    );
}

#[test]
fn rename_remap_moves_public_keys_but_keeps_base_consumer_paths() {
    let root = Path::new("/repo");
    let mut snapshot = public_api_snapshot(
        &["lib/old.ts::widget"],
        &[("lib/old.ts::widget", &["app/old.ts"])],
    );
    let renames = vec![
        crate::changed_files::RenamedFile {
            from: root.join("lib/old.ts"),
            to: root.join("lib/new.ts"),
        },
        crate::changed_files::RenamedFile {
            from: root.join("app/old.ts"),
            to: root.join("app/new.ts"),
        },
    ];

    snapshot.remap_for_renames(&renames, root);

    assert!(snapshot.public_api.contains("lib/new.ts::widget"));
    assert_eq!(
        snapshot.public_api_consumers.get("lib/new.ts::widget"),
        Some(&vec!["app/old.ts".to_string()])
    );
}

#[test]
fn rename_remap_never_rewrites_the_export_name_of_a_public_key() {
    let root = Path::new("/repo");
    let mut snapshot = public_api_snapshot(&["lib.ts::version"], &[]);
    let renames = vec![crate::changed_files::RenamedFile {
        from: root.join("version"),
        to: root.join("VERSION.txt"),
    }];

    snapshot.remap_for_renames(&renames, root);

    let keys: Vec<&String> = snapshot.public_api.iter().collect();
    assert_eq!(keys, ["lib.ts::version"]);
}

fn signature_snapshot(signatures: Option<&[(&str, &str)]>) -> AuditKeySnapshot {
    use crate::programmatic::public_signature_coverage::{
        EntryPointSignatures, PublicSignatureSide,
    };

    AuditKeySnapshot {
        public_api_signatures: signatures.map(|pairs| {
            let mut sorted: Vec<(String, String)> = pairs
                .iter()
                .map(|(key, fingerprint)| ((*key).to_string(), (*fingerprint).to_string()))
                .collect();
            sorted.sort();
            let mut side = PublicSignatureSide::default();
            side.entry_points.insert(
                "lib/index.ts".to_string(),
                EntryPointSignatures {
                    gap: None,
                    bin_script: false,
                    signatures: sorted,
                    declaration_lines: std::collections::BTreeMap::new(),
                },
            );
            side
        }),
        ..AuditKeySnapshot::default()
    }
}

fn sorted_signatures(snapshot: &AuditKeySnapshot) -> Option<Vec<(String, String)>> {
    snapshot.public_api_signatures.as_ref().map(|side| {
        let mut pairs: Vec<_> = side
            .entry_points
            .values()
            .flat_map(|entry| entry.signatures.iter().cloned())
            .collect();
        pairs.sort();
        pairs
    })
}

#[test]
fn rename_remap_moves_public_signature_keys_onto_the_head_path() {
    let root = Path::new("/repo");
    let mut snapshot = signature_snapshot(Some(&[
        ("lib/old.ts::widget", "sha256:a"),
        ("lib/other.ts::tool", "sha256:b"),
    ]));
    let renames = vec![crate::changed_files::RenamedFile {
        from: root.join("lib/old.ts"),
        to: root.join("lib/new.ts"),
    }];

    snapshot.remap_for_renames(&renames, root);

    assert_eq!(
        sorted_signatures(&snapshot),
        Some(vec![
            ("lib/new.ts::widget".to_string(), "sha256:a".to_string()),
            ("lib/other.ts::tool".to_string(), "sha256:b".to_string()),
        ])
    );
}

#[test]
fn an_inherited_base_keeps_its_own_signatures_beside_the_primary_ones() {
    let mut primary = signature_snapshot(Some(&[
        ("lib/index.ts::kept", "sha256:a"),
        ("lib/index.ts::upstream", "sha256:old"),
    ]));
    // The default branch changed `upstream`.
    let inherited = signature_snapshot(Some(&[
        ("lib/index.ts::kept", "sha256:a"),
        ("lib/index.ts::upstream", "sha256:new"),
    ]));

    primary.absorb_inherited(inherited);

    assert_eq!(
        sorted_signatures(&primary),
        Some(vec![
            ("lib/index.ts::kept".to_string(), "sha256:a".to_string()),
            (
                "lib/index.ts::upstream".to_string(),
                "sha256:old".to_string()
            ),
        ])
    );
    assert_eq!(primary.inherited_public_api_signatures.len(), 1);
    let inherited_side = primary.inherited_public_api_signatures[0]
        .as_ref()
        .expect("inherited base keeps its side");
    assert_eq!(
        inherited_side.entry_points["lib/index.ts"].signatures,
        vec![
            ("lib/index.ts::kept".to_string(), "sha256:a".to_string()),
            (
                "lib/index.ts::upstream".to_string(),
                "sha256:new".to_string()
            ),
        ]
    );
}

#[test]
fn an_inherited_base_without_signatures_skips_the_entry_point() {
    let mut primary = signature_snapshot(Some(&[("lib/index.ts::kept", "sha256:a")]));
    let head = signature_snapshot(Some(&[("lib/index.ts::kept", "sha256:b")]));

    primary.absorb_inherited(signature_snapshot(None));

    let comparison = crate::programmatic::public_signature_coverage::compare_public_signatures(
        head.public_api_signatures.as_ref(),
        primary.public_api_signatures.as_ref(),
        &primary.inherited_public_api_signatures,
    );
    assert!(comparison.changed.is_empty());
    let coverage = comparison.coverage.expect("coverage is present");
    assert!(coverage.entry_points_compared.is_empty());
    assert_eq!(coverage.entry_points_skipped.len(), 1);
    assert_eq!(
        coverage.entry_points_skipped[0].base.as_deref(),
        Some("signatures-unavailable")
    );
}

#[test]
fn a_head_signature_that_differs_from_every_base_is_a_change() {
    let changes_against = |head: &str| {
        let mut primary = signature_snapshot(Some(&[("lib/index.ts::f", "sha256:string")]));
        primary.absorb_inherited(signature_snapshot(Some(&[(
            "lib/index.ts::f",
            "sha256:number",
        )])));
        let head = signature_snapshot(Some(&[("lib/index.ts::f", head)]));
        crate::programmatic::public_signature_coverage::compare_public_signatures(
            head.public_api_signatures.as_ref(),
            primary.public_api_signatures.as_ref(),
            &primary.inherited_public_api_signatures,
        )
        .changed
    };

    assert_eq!(
        changes_against("sha256:boolean"),
        vec!["lib/index.ts::f".to_string()]
    );
    assert!(changes_against("sha256:number").is_empty());
    assert!(changes_against("sha256:string").is_empty());
}

#[test]
fn a_base_snapshot_keeps_the_keys_outside_the_focus_apart() {
    let root = PathBuf::from("/repo");
    let mut base = StubAnalyses::new(&root);
    base.results
        .unused_dependencies
        .push(unused_dependency("stale-pkg", &root.join("package.json")));
    base.results
        .unlisted_dependencies
        .push(UnlistedDependencyFinding::with_actions(
            UnlistedDependency {
                package_name: "left-pad".to_string(),
                imported_from: vec![ImportSite {
                    path: root.join("src/unchanged.ts"),
                    line: 1,
                    col: 0,
                }],
            },
        ));
    base.results
        .boundary_violations
        .push(BoundaryViolationFinding::with_actions(BoundaryViolation {
            from_path: root.join("src/domain.ts"),
            to_path: root.join("src/app.ts"),
            from_zone: "domain".to_string(),
            to_zone: "app".to_string(),
            import_specifier: "./app".to_string(),
            line: 1,
            col: 0,
            reason: BoundaryViolationReason::default(),
            public_files: Vec::new(),
            via_path: None,
        }));
    base.results
        .circular_dependencies
        .push(CircularDependencyFinding::with_actions(
            CircularDependency {
                files: vec![root.join("src/x.ts"), root.join("src/y.ts")],
                length: 2,
                line: 1,
                col: 0,
                edges: Vec::new(),
                is_cross_package: false,
            },
        ));
    let focus: FxHashSet<PathBuf> = std::iter::once(root.join("src/util.ts")).collect();

    let snapshot = AuditKeySnapshot::from_base_view(&base.view(), Some(&focus));

    let export = "unused-export:src/util.ts:unusedValue".to_string();
    let dependency = "unused-dependency:package.json:stale-pkg".to_string();
    assert_eq!(
        snapshot.dead_code,
        std::iter::once(export.clone()).collect::<FxHashSet<_>>()
    );
    for key in [
        export,
        dependency,
        "unlisted-dependency:left-pad".to_string(),
    ] {
        assert!(snapshot.unscoped_dead_code.contains(&key), "{key}");
    }
    assert_eq!(
        snapshot.boundary_edges,
        std::iter::once("domain->-app".to_string()).collect::<FxHashSet<_>>()
    );
    assert_eq!(
        snapshot.cycles,
        std::iter::once("src/x.ts|src/y.ts".to_string()).collect::<FxHashSet<_>>()
    );
}

/// Narrow `head` against a base that reports `base_keys`, with `src/a.ts` as
/// the only changed file. Returns the inherited keys of the report.
fn narrow_against(head: &mut AnalysisResults, base_keys: &[&str]) -> FxHashSet<String> {
    let root = PathBuf::from("/repo");
    let changed: FxHashSet<PathBuf> = std::iter::once(root.join("src/a.ts")).collect();
    let snapshot = AuditKeySnapshot {
        unscoped_dead_code: base_keys.iter().map(|key| (*key).to_string()).collect(),
        ..AuditKeySnapshot::default()
    };
    let config = fallow_config::FallowConfig::default().resolve(
        root.clone(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let change = ChangeFindings::new(&root, &changed, None, IgnoredFindings::of(&config));
    let base = BaseEvidence::new(&snapshot, false, None);
    let touched = FxHashSet::default();
    let order = crate::audit::audit_keys::EqualFindingOrder {
        on_added_line: &|_, _| false,
        touched_paths: &touched,
        base_suppression_lines: None,
    };
    scope_head_findings(head, None, &root, &change, Some(&base), &order).inherited
}

fn duplicate_export(files: &[&str]) -> DuplicateExportFinding {
    DuplicateExportFinding::with_actions(DuplicateExport {
        export_name: "shared".to_string(),
        locations: files
            .iter()
            .map(|file| DuplicateLocation {
                path: PathBuf::from("/repo").join(file),
                line: 1,
                col: 0,
            })
            .collect(),
    })
}

/// A duplicate that lost a file is not a new duplicate. A duplicate that the
/// change made with an untouched file is new, and names both files.
#[test]
fn a_duplicate_export_is_introduced_only_with_a_file_the_base_set_does_not_have() {
    let mut shrunk = AnalysisResults::default();
    shrunk
        .duplicate_exports
        .push(duplicate_export(&["src/b.ts", "src/c.ts"]));
    let inherited = narrow_against(
        &mut shrunk,
        &["duplicate-export:shared:src/a.ts|src/b.ts|src/c.ts"],
    );
    assert!(shrunk.duplicate_exports.is_empty());
    assert!(inherited.is_empty());

    let mut created = AnalysisResults::default();
    created
        .duplicate_exports
        .push(duplicate_export(&["src/a.ts", "src/b.ts"]));
    let inherited = narrow_against(&mut created, &[]);
    assert_eq!(created.duplicate_exports[0].export.locations.len(), 2);
    assert!(inherited.is_empty());
}

/// The base has one of two equal findings outside the change. Only the second
/// one is in the report, and it stays introduced under the key of the first.
#[test]
fn a_second_equal_finding_outside_the_change_stays_introduced() {
    let unresolved = |line| {
        UnresolvedImportFinding::with_actions(UnresolvedImport {
            path: PathBuf::from("/repo/src/b.ts"),
            specifier: "./gone".to_string(),
            line,
            col: 0,
            specifier_col: 0,
        })
    };
    let mut head = AnalysisResults::default();
    head.unresolved_imports
        .extend([unresolved(1), unresolved(5)]);

    let inherited = narrow_against(&mut head, &["unresolved-import:src/b.ts:./gone"]);

    assert_eq!(head.unresolved_imports.len(), 1);
    assert_eq!(head.unresolved_imports[0].import.line, 5);
    assert!(inherited.is_empty());
}

#[test]
fn absorb_inherited_merges_unscoped_dead_code_and_remaps_renames() {
    let root = PathBuf::from("/repo");
    let mut primary = AuditKeySnapshot {
        syntactic_dead_code: Some(FxHashSet::default()),
        // Already present outside primary focus: an unrelated merge must not
        // absorb this key and hide a new import site added on the branch.
        unscoped_dead_code: std::iter::once("unlisted-dependency:already-on-primary".to_string())
            .collect(),
        type_aware_gap_signature: vec!["primary-gap".to_string()],
        ..AuditKeySnapshot::default()
    };
    let mut inherited = AuditKeySnapshot {
        syntactic_dead_code: Some(
            std::iter::once("unresolved-import:src/old.tsx:./missing".to_string()).collect(),
        ),
        unscoped_dead_code: [
            "unlisted-dependency:already-on-primary".to_string(),
            "unlisted-dependency:left-pad".to_string(),
            "prop-drilling:src/old.tsx:App:user".to_string(),
        ]
        .into_iter()
        .collect(),
        // Semantic mismatch with primary must not drop syntactic unscoped keys.
        type_aware_gap_signature: vec!["inherited-different-gap".to_string()],
        ..AuditKeySnapshot::default()
    };
    inherited.remap_for_renames(
        &[
            RenamedFile {
                from: root.join("src/old.tsx"),
                to: root.join("src/new.tsx"),
            },
            // Renaming an unrelated root file named `left-pad` must not rewrite
            // the package name in `unlisted-dependency:left-pad`.
            RenamedFile {
                from: root.join("left-pad"),
                to: root.join("legacy"),
            },
        ],
        &root,
    );
    primary.absorb_inherited(inherited);

    assert!(
        !primary
            .dead_code
            .contains("unlisted-dependency:already-on-primary"),
        "keys already outside primary focus stay out of primary dead_code"
    );
    assert!(primary.dead_code.contains("unlisted-dependency:left-pad"));
    assert!(
        primary
            .dead_code
            .contains("prop-drilling:src/new.tsx:App:user")
    );
    assert!(primary.syntactic_dead_code.as_ref().is_some_and(|keys| {
        keys.contains("unlisted-dependency:left-pad")
            && keys.contains("prop-drilling:src/new.tsx:App:user")
            && keys.contains("unresolved-import:src/new.tsx:./missing")
    }));
}

#[test]
fn absorb_inherited_merges_suppression_lines_without_double_counting_and_remaps_renames() {
    let root = PathBuf::from("/repo");
    let mut primary = AuditKeySnapshot {
        suppression_lines: std::iter::once((
            "stale-suppression:src/new.ts:comment:unused-export:line".to_string(),
            vec![3, 3, 5],
        ))
        .collect(),
        ..AuditKeySnapshot::default()
    };
    let mut inherited = AuditKeySnapshot {
        suppression_lines: std::iter::once((
            "stale-suppression:src/old.ts:comment:unused-export:line".to_string(),
            vec![1, 3, 7],
        ))
        .collect(),
        ..AuditKeySnapshot::default()
    };
    inherited.remap_for_renames(
        &[RenamedFile {
            from: root.join("src/old.ts"),
            to: root.join("src/new.ts"),
        }],
        &root,
    );
    primary.absorb_inherited(inherited);

    assert_eq!(
        primary
            .suppression_lines
            .get("stale-suppression:src/new.ts:comment:unused-export:line")
            .map(Vec::as_slice),
        Some(&[1, 3, 3, 5, 7][..])
    );
}

fn unlisted_caller_analyses(root: &Path) -> StubAnalyses {
    let mut analyses = StubAnalyses::new(root);
    let sites = ["src/a.ts", "src/b.ts", "src/c.ts"];
    analyses
        .results
        .unlisted_dependencies
        .push(UnlistedDependencyFinding::with_actions(
            UnlistedDependency {
                package_name: "left-pad".to_string(),
                imported_from: sites
                    .iter()
                    .enumerate()
                    .map(|(i, p)| ImportSite {
                        path: root.join(p),
                        line: u32::try_from(i + 1).expect("small line"),
                        col: 0,
                    })
                    .collect(),
            },
        ));
    analyses.results.unlisted_binaries.push(
        fallow_types::output_dead_code::UnlistedBinaryFinding::with_actions(
            fallow_types::results::UnlistedBinary {
                binary_name: "biome".to_string(),
                used_in: sites
                    .iter()
                    .enumerate()
                    .map(|(i, p)| fallow_types::results::BinaryUseSite {
                        path: root.join(p),
                        line: u32::try_from(i + 4).expect("small line"),
                        col: 0,
                        script_name: None,
                    })
                    .collect(),
            },
        ),
    );
    analyses
}

#[test]
fn unscoped_attribute_prefers_changed_unlisted_caller_and_preserves_other_callers() {
    let root = PathBuf::from("/repo");
    let run_case = |changed_rels: &[&str], gate: AuditGate, base: AuditBase| {
        let mut head = unlisted_caller_analyses(&root);
        let changed: FxHashSet<PathBuf> = changed_rels.iter().map(|rel| root.join(rel)).collect();
        let _ = attribute(
            &mut head,
            AuditAttributionInput {
                root: &root,
                gate,
                worsened: AuditWorsened::Off,
                fail_on_findings: false,
                gate_test_files: false,
                base_ref: "main",
                base,
                renames: &[],
                changed_files: &changed,
                unscoped_changed_files: None,
                shared_diff: None,
                finding_diff: None,
            },
        );
        let deps: Vec<PathBuf> = head.results.unlisted_dependencies[0]
            .dep
            .imported_from
            .iter()
            .map(|site| site.path.clone())
            .collect();
        let bins: Vec<PathBuf> = head.results.unlisted_binaries[0]
            .binary
            .used_in
            .iter()
            .map(|site| site.path.clone())
            .collect();
        (deps, bins)
    };
    let paths = |rels: [&str; 3]| rels.map(|rel| root.join(rel)).to_vec();
    let with_base = || AuditBase {
        snapshot: Some(AuditKeySnapshot::default()),
        ..AuditBase::default()
    };

    // Promote index 2 (src/c.ts) so rotate_right(1) is distinct from swap(0, 2).
    let expected_c_first = paths(["src/c.ts", "src/a.ts", "src/b.ts"]);
    for (gate, base) in [
        (AuditGate::NewOnly, with_base()),
        (AuditGate::All, AuditBase::default()),
    ] {
        let (deps, bins) = run_case(&["src/c.ts"], gate, base);
        assert_eq!(deps, expected_c_first, "gate={gate:?}");
        assert_eq!(bins, expected_c_first, "gate={gate:?}");
    }

    // Multiple changed callers: promote the first matching caller deterministically.
    let expected_b_first = paths(["src/b.ts", "src/a.ts", "src/c.ts"]);
    let (deps, bins) = run_case(&["src/b.ts", "src/c.ts"], AuditGate::NewOnly, with_base());
    assert_eq!(deps, expected_b_first);
    assert_eq!(bins, expected_b_first);

    // No caller changed (e.g. manifest removed a dependency): preserve path order.
    let expected_original = paths(["src/a.ts", "src/b.ts", "src/c.ts"]);
    let (deps, bins) = run_case(&["package.json"], AuditGate::NewOnly, with_base());
    assert_eq!(deps, expected_original);
    assert_eq!(bins, expected_original);
}
