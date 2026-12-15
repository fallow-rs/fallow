use super::*;
use rustc_hash::FxHashSet;

fn complete_entry(pairs: &[(&str, &str)]) -> EntryPointSignatures {
    let mut signatures: Vec<(String, String)> = pairs
        .iter()
        .map(|(key, fingerprint)| ((*key).to_string(), (*fingerprint).to_string()))
        .collect();
    signatures.sort_unstable();
    signatures.dedup();
    EntryPointSignatures {
        gap: None,
        bin_script: false,
        signatures,
        declaration_lines: BTreeMap::new(),
    }
}

fn gap_entry(reason: &str, project: Option<&str>, bin_script: bool) -> EntryPointSignatures {
    EntryPointSignatures {
        gap: Some(SignatureGap {
            reason: reason.to_string(),
            project: project.map(str::to_string),
        }),
        bin_script,
        signatures: Vec::new(),
        declaration_lines: BTreeMap::new(),
    }
}

fn side(entries: Vec<(&str, EntryPointSignatures)>) -> PublicSignatureSide {
    PublicSignatureSide {
        entry_points: entries
            .into_iter()
            .map(|(path, evidence)| (path.to_string(), evidence))
            .collect(),
        wildcard_packages: BTreeMap::new(),
    }
}

#[test]
fn comparison_reports_base_and_head_reasons_for_one_and_both_sides() {
    let base = side(vec![
        (
            "packages/a/src/index.ts",
            gap_entry(
                "blocking-diagnostics",
                Some("packages/a/tsconfig.json"),
                false,
            ),
        ),
        (
            "packages/b/src/index.ts",
            complete_entry(&[("packages/b/src/index.ts::b", "sha256:1")]),
        ),
        (
            "packages/c/src/index.ts",
            gap_entry("blocking-diagnostics", Some("packages/c/base.json"), false),
        ),
    ]);
    let head = side(vec![
        (
            "packages/a/src/index.ts",
            complete_entry(&[("packages/a/src/index.ts::a", "sha256:1")]),
        ),
        (
            "packages/b/src/index.ts",
            gap_entry(
                "blocking-diagnostics",
                Some("packages/b/tsconfig.json"),
                false,
            ),
        ),
        (
            "packages/c/src/index.ts",
            gap_entry("blocking-diagnostics", Some("packages/c/head.json"), false),
        ),
    ]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[]);
    let coverage = result.coverage.expect("entry points exist on both sides");

    assert!(coverage.entry_points_compared.is_empty());
    assert_eq!(
        coverage.entry_points_skipped,
        vec![
            SkippedSignatureEntryPoint {
                entry_point: "packages/a/src/index.ts".to_string(),
                base: Some("blocking-diagnostics".to_string()),
                head: None,
                project: Some("packages/a/tsconfig.json".to_string()),
                touched: false,
            },
            SkippedSignatureEntryPoint {
                entry_point: "packages/b/src/index.ts".to_string(),
                base: None,
                head: Some("blocking-diagnostics".to_string()),
                project: Some("packages/b/tsconfig.json".to_string()),
                touched: false,
            },
            SkippedSignatureEntryPoint {
                entry_point: "packages/c/src/index.ts".to_string(),
                base: Some("blocking-diagnostics".to_string()),
                head: Some("blocking-diagnostics".to_string()),
                project: Some("packages/c/head.json".to_string()),
                touched: false,
            },
        ]
    );
}

#[test]
fn renamed_entry_point_matches_its_base_entry_point() {
    let mut base = side(vec![(
        "packages/core/src/old.ts",
        complete_entry(&[("packages/core/src/old.ts::run", "sha256:old")]),
    )]);
    let head = side(vec![(
        "packages/core/src/new.ts",
        complete_entry(&[("packages/core/src/new.ts::run", "sha256:new")]),
    )]);
    let renames: FxHashMap<String, String> = std::iter::once((
        "packages/core/src/old.ts".to_string(),
        "packages/core/src/new.ts".to_string(),
    ))
    .collect();
    base.remap_for_renames(&renames);

    let result = compare_public_signatures(Some(&head), Some(&base), &[]);
    let coverage = result.coverage.expect("coverage is present");

    assert_eq!(
        coverage.entry_points_compared,
        vec!["packages/core/src/new.ts".to_string()]
    );
    assert_eq!(
        result.changed,
        vec!["packages/core/src/new.ts::run".to_string()]
    );
}

#[test]
fn incomplete_inherited_base_skips_only_the_affected_entry_point() {
    let base = side(vec![
        (
            "packages/a/src/index.ts",
            complete_entry(&[("packages/a/src/index.ts::a", "sha256:1")]),
        ),
        (
            "packages/b/src/index.ts",
            complete_entry(&[("packages/b/src/index.ts::b", "sha256:1")]),
        ),
    ]);
    let head = side(vec![
        (
            "packages/a/src/index.ts",
            complete_entry(&[("packages/a/src/index.ts::a", "sha256:2")]),
        ),
        (
            "packages/b/src/index.ts",
            complete_entry(&[("packages/b/src/index.ts::b", "sha256:2")]),
        ),
    ]);
    let inherited = side(vec![
        (
            "packages/a/src/index.ts",
            complete_entry(&[("packages/a/src/index.ts::a", "sha256:1")]),
        ),
        (
            "packages/b/src/index.ts",
            gap_entry(
                "blocking-diagnostics",
                Some("packages/b/tsconfig.json"),
                false,
            ),
        ),
    ]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[Some(inherited)]);
    let coverage = result.coverage.expect("coverage is present");

    assert_eq!(
        coverage.entry_points_compared,
        vec!["packages/a/src/index.ts".to_string()]
    );
    assert_eq!(
        result.changed,
        vec!["packages/a/src/index.ts::a".to_string()]
    );
    assert_eq!(
        coverage.entry_points_skipped,
        vec![SkippedSignatureEntryPoint {
            entry_point: "packages/b/src/index.ts".to_string(),
            base: Some("blocking-diagnostics".to_string()),
            head: None,
            project: Some("packages/b/tsconfig.json".to_string()),
            touched: false,
        }]
    );
}

#[test]
fn reexport_that_moves_between_two_compared_entry_points_reports_its_change() {
    let base = side(vec![
        (
            "packages/core/src/a.ts",
            complete_entry(&[("packages/core/src/shared.ts::fnA", "sha256:1")]),
        ),
        ("packages/core/src/b.ts", complete_entry(&[])),
    ]);
    let head = side(vec![
        ("packages/core/src/a.ts", complete_entry(&[])),
        (
            "packages/core/src/b.ts",
            complete_entry(&[("packages/core/src/shared.ts::fnA", "sha256:2")]),
        ),
    ]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[]);

    assert_eq!(
        result.changed,
        vec!["packages/core/src/shared.ts::fnA".to_string()]
    );
}

#[test]
fn bin_only_js_path_is_out_of_scope_while_exported_js_path_is_skipped() {
    let base = side(vec![
        (
            "packages/tool/bin/cli.js",
            gap_entry("unknown-entry-point", None, true),
        ),
        (
            "packages/tool/bin/both.js",
            gap_entry("unknown-entry-point", None, false),
        ),
    ]);
    let head = side(vec![
        (
            "packages/tool/bin/cli.js",
            gap_entry("unknown-entry-point", None, true),
        ),
        (
            "packages/tool/bin/both.js",
            gap_entry("unknown-entry-point", None, false),
        ),
    ]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[]);
    let coverage = result.coverage.expect("coverage is present");

    assert_eq!(
        coverage.entry_points_out_of_scope,
        vec!["packages/tool/bin/cli.js".to_string()]
    );
    assert_eq!(
        coverage.entry_points_skipped,
        vec![SkippedSignatureEntryPoint {
            entry_point: "packages/tool/bin/both.js".to_string(),
            base: Some("unknown-entry-point".to_string()),
            head: Some("unknown-entry-point".to_string()),
            project: None,
            touched: false,
        }]
    );
}

#[test]
fn public_signature_side_assigns_declaration_wildcard_and_unavailable_reasons() {
    let root = Path::new("/repo");
    let entry_points = PublicApiEntryPoints {
        paths: vec![
            root.join("packages/lib/client.d.ts"),
            root.join("packages/lib/src/index.ts"),
        ],
        bin_scripts: FxHashSet::default(),
        wildcard_targets: BTreeMap::from([(
            "packages/lib/types/*".to_string(),
            vec!["packages/lib".to_string()],
        )]),
    };
    let query_paths = signature_query_paths(&entry_points);
    assert_eq!(query_paths, vec![root.join("packages/lib/src/index.ts")]);

    let side = public_signature_side(root, &entry_points, &query_paths, None);

    assert_eq!(
        side.entry_points["packages/lib/client.d.ts"]
            .gap
            .as_ref()
            .map(|gap| gap.reason.as_str()),
        Some("declaration-file")
    );
    assert_eq!(
        side.entry_points["packages/lib/src/index.ts"]
            .gap
            .as_ref()
            .map(|gap| gap.reason.as_str()),
        Some("signatures-unavailable")
    );
    assert_eq!(
        side.entry_points["packages/lib/types/*"]
            .gap
            .as_ref()
            .map(|gap| gap.reason.as_str()),
        Some("wildcard-subpath")
    );
}

#[test]
fn one_export_in_two_projects_keeps_both_fingerprints_and_new_value_beside_type_is_unchanged() {
    let base = side(vec![(
        "src/index.ts",
        complete_entry(&[
            ("src/a.ts::f", "sha256:2"),
            ("src/a.ts::f", "sha256:1"),
            ("src/a.ts::Shape:type", "sha256:t"),
        ]),
    )]);
    let head = side(vec![(
        "src/index.ts",
        complete_entry(&[
            ("src/a.ts::f", "sha256:1"),
            ("src/a.ts::f", "sha256:3"),
            ("src/a.ts::Shape", "sha256:v"),
            ("src/a.ts::Shape:type", "sha256:t"),
        ]),
    )]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[]);

    assert_eq!(result.changed, vec!["src/a.ts::f".to_string()]);
}

#[test]
fn inherited_base_without_entry_point_skips_it_so_upstream_change_is_not_blamed() {
    let base = side(vec![(
        "src/a.ts",
        complete_entry(&[("src/a.ts::f", "sha256:base")]),
    )]);
    let inherited = side(vec![]);
    let head = side(vec![(
        "src/a.ts",
        complete_entry(&[("src/a.ts::f", "sha256:upstream")]),
    )]);

    let result = compare_public_signatures(Some(&head), Some(&base), &[Some(inherited)]);
    let coverage = result.coverage.expect("coverage is present");

    assert!(result.changed.is_empty());
    assert!(coverage.entry_points_compared.is_empty());
    assert_eq!(
        coverage.entry_points_skipped,
        vec![SkippedSignatureEntryPoint {
            entry_point: "src/a.ts".to_string(),
            base: Some("signatures-unavailable".to_string()),
            head: None,
            project: None,
            touched: false,
        }]
    );
}

#[test]
fn inherited_base_added_key_reports_change_when_head_edits_it_and_not_when_head_keeps_it() {
    let base = side(vec![(
        "src/a.ts",
        complete_entry(&[("src/a.ts::g", "sha256:g")]),
    )]);
    let inherited = side(vec![(
        "src/a.ts",
        complete_entry(&[
            ("src/a.ts::g", "sha256:g"),
            ("src/a.ts::f", "sha256:upstream"),
        ]),
    )]);
    let head_unchanged = side(vec![(
        "src/a.ts",
        complete_entry(&[
            ("src/a.ts::g", "sha256:g"),
            ("src/a.ts::f", "sha256:upstream"),
        ]),
    )]);
    let head_edited = side(vec![(
        "src/a.ts",
        complete_entry(&[
            ("src/a.ts::g", "sha256:g"),
            ("src/a.ts::f", "sha256:edited"),
        ]),
    )]);

    let unchanged = compare_public_signatures(
        Some(&head_unchanged),
        Some(&base),
        &[Some(inherited.clone())],
    );
    assert!(unchanged.changed.is_empty());

    let edited = compare_public_signatures(Some(&head_edited), Some(&base), &[Some(inherited)]);
    assert_eq!(edited.changed, vec!["src/a.ts::f".to_string()]);
}
