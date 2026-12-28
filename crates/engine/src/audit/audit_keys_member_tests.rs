//! Audit key fixtures and tests for protected members and namespace escapes.

use super::*;

pub(super) fn unused_protected_class_member_results(root: &Path) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results
        .unused_protected_class_members
        .push(UnusedProtectedClassMemberFinding::with_actions(
            UnusedMember {
                path: root.join("src/shapes.ts"),
                parent_name: "Shape".to_string(),
                member_name: "unusedHelper".to_string(),
                kind: MemberKind::ClassMethod,
                line: 12,
                col: 2,
            },
        ));
    results
}

#[test]
fn dead_code_keys_cover_unused_protected_class_member() {
    let root = root();
    let keys = dead_code_keys(&unused_protected_class_member_results(&root), &root);
    assert!(
        keys.contains("unused-protected-class-member:src/shapes.ts:Shape:unusedHelper"),
        "{keys:?}"
    );
}

pub(super) fn namespace_escape_results(root: &Path) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results.namespace_escapes.push(
        fallow_types::output_dead_code::NamespaceEscapeFinding::with_actions(
            fallow_types::results::NamespaceEscape {
                path: root.join("src/app.ts"),
                line: 3,
                col: 0,
                local_name: "Formats".to_string(),
                module: root.join("src/formats.ts"),
                hidden_exports: 2,
                reason: fallow_types::results::NamespaceEscapeReason::WholeObjectUse,
            },
        ),
    );
    results
}

pub(super) fn test_only_export_results(root: &Path) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results.test_only_exports.push(
        fallow_types::output_dead_code::TestOnlyExportFinding::with_actions(
            fallow_types::results::TestOnlyExport {
                path: root.join("src/price.ts"),
                is_type_only: false,
                export_name: "legacyFormat".to_string(),
                line: 5,
                col: 0,
                test_importers: fallow_types::output_dead_code::TestImporters::from_files(vec![
                    root.join("src/price.test.ts"),
                ])
                .expect("one importer"),
                colocated_only: true,
            },
        ),
    );
    results.test_only_files.push(
        fallow_types::output_dead_code::TestOnlyFileFinding::with_actions(
            fallow_types::results::TestOnlyFile {
                path: root.join("src/legacy.ts"),
                test_importers: fallow_types::output_dead_code::TestImporters::from_files(vec![
                    root.join("src/legacy.test.ts"),
                ])
                .expect("one importer"),
                colocated_only: true,
            },
        ),
    );
    results.unconsumed_workspace_exports.push(
        fallow_types::output_dead_code::UnconsumedWorkspaceExportFinding::with_actions(
            fallow_types::results::UnconsumedWorkspaceExport {
                path: root.join("packages/shared/package.json"),
                package_name: "@mono/shared".to_string(),
                subpath: "./legacy".to_string(),
                target: "./src/legacy.ts".to_string(),
                line: 8,
            },
        ),
    );
    results.unused_package_imports.push(
        fallow_types::output_dead_code::UnusedPackageImportFinding::with_actions(
            fallow_types::results::UnusedPackageImport {
                path: root.join("package.json"),
                package_name: "app".to_string(),
                specifier: "#legacy".to_string(),
                target: "./src/legacy.ts".to_string(),
                line: 6,
            },
        ),
    );
    results.missing_package_targets.push(
        fallow_types::output_dead_code::MissingPackageTargetFinding::with_actions(
            fallow_types::results::MissingPackageTarget {
                path: root.join("package.json"),
                package_name: "app".to_string(),
                field: "exports".to_string(),
                specifier: "./missing".to_string(),
                target: "./src/missing.ts".to_string(),
                line: 10,
            },
        ),
    );
    results
}

pub(super) fn low_signal_test_and_transaction_results(root: &Path) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results.low_signal_tests.push(
        fallow_types::output_dead_code::LowSignalTestFinding::with_actions(
            fallow_types::results::LowSignalTest {
                path: root.join("src/price.test.ts"),
                line: 12,
                col: 2,
                category: fallow_types::results::LowSignalTestCategory::Smoke,
                evidence: "no assertion".to_string(),
                title_path: vec![
                    Some("checkout".to_string()),
                    Some("applies the discount".to_string()),
                ],
                test_id: None,
                table_row: None,
            },
        ),
    );
    results.writes_outside_transaction.push(
        fallow_types::output_dead_code::WriteOutsideTransactionFinding::with_actions(
            fallow_types::results::WriteOutsideTransaction {
                path: root.join("src/orders.ts"),
                callee: "prisma.payment.create".to_string(),
                outer_client: "prisma".to_string(),
                transaction_client: Some("tx".to_string()),
                transaction_line: 10,
                line: 12,
                col: 4,
            },
        ),
    );
    results
}

pub(super) fn missing_unique_constraint_results(root: &Path) -> AnalysisResults {
    let mut results = AnalysisResults::default();
    results.missing_unique_constraints.push(
        fallow_types::output_dead_code::MissingUniqueConstraintFinding::with_actions(
            fallow_types::results::MissingUniqueConstraint {
                path: root.join("src/subscribe.ts"),
                line: 8,
                col: 9,
                check_line: 4,
                model: "Subscription".to_string(),
                table: "subscriptions".to_string(),
                fields: vec!["userId".to_string(), "planId".to_string()],
                null_fields: vec![],
                schema_path: root.join("prisma/schema.prisma"),
                schema_line: 12,
            },
        ),
    );
    results
}

#[test]
fn dead_code_keys_cover_low_signal_test_and_transaction() {
    let root = root();
    let keys = dead_code_keys(&low_signal_test_and_transaction_results(&root), &root);
    assert!(
        keys.iter()
            .any(|key| key.starts_with("low-signal-test:src/price.test.ts:")),
        "{keys:?}"
    );
    assert!(
        keys.iter()
            .any(|key| key.starts_with("write-outside-transaction:src/orders.ts:")),
        "{keys:?}"
    );
}

#[test]
fn dead_code_keys_cover_test_only_export() {
    let root = root();
    let keys = dead_code_keys(&test_only_export_results(&root), &root);
    assert!(
        keys.iter()
            .any(|key| key.starts_with("test-only-export:src/price.ts:")),
        "{keys:?}"
    );
}

#[test]
fn dead_code_keys_cover_namespace_escape() {
    let root = root();
    let keys = dead_code_keys(&namespace_escape_results(&root), &root);
    assert!(
        keys.iter()
            .any(|key| key.starts_with("namespace-escape:src/app.ts:")),
        "{keys:?}"
    );
}
