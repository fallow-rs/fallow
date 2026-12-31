//! Human sections for unused members, namespace escapes and test-only
//! exports.

use super::*;

pub(super) fn has_unused_member_or_test_findings(results: &AnalysisResults) -> bool {
    !results.unused_enum_members.is_empty()
        || !results.unused_class_members.is_empty()
        || !results.unused_store_members.is_empty()
        || !results.unused_namespace_members.is_empty()
        || !results.unused_protected_class_members.is_empty()
        || !results.unused_frozen_object_members.is_empty()
        || !results.namespace_escapes.is_empty()
        || !results.test_only_exports.is_empty()
        || !results.test_only_files.is_empty()
        || !results.unconsumed_workspace_exports.is_empty()
        || !results.unused_package_imports.is_empty()
        || !results.missing_package_targets.is_empty()
        || !results.low_signal_tests.is_empty()
        || !results.writes_outside_transaction.is_empty()
        || !results.missing_unique_constraints.is_empty()
}

fn class_member_level(results: &AnalysisResults, rules: &RulesConfig) -> Level {
    match results
        .unused_class_members
        .iter()
        .filter_map(|m| m.effective_severity)
        .max_by_key(|level| *level == EffectiveSeverity::Error)
    {
        Some(EffectiveSeverity::Error) => Level::Error,
        Some(EffectiveSeverity::Warn) => Level::Warn,
        None => severity_to_level(rules.unused_class_members),
    }
}

pub(super) fn build_unused_member_sections(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    let has_fixable_enum_member = results
        .unused_enum_members
        .iter()
        .flat_map(|finding| &finding.actions)
        .any(fallow_types::output::FindingAction::is_auto_fixable);
    build_human_grouped_section_with_fixability(
        GroupedSectionInput {
            lines,
            items: &results.unused_enum_members,
            title: "Unused enum members",
            level: severity_to_level(rules.unused_enum_members),
            root,
            max_files: max_grouped_files,
            get_path: |m| m.member.path.as_path(),
            format_detail: &|m: &UnusedEnumMemberFinding| {
                format_unused_member(&m.member, &m.reachability_caveats)
            },
        },
        has_fixable_enum_member,
    );

    let has_fixable_class_member = results
        .unused_class_members
        .iter()
        .flat_map(|finding| &finding.actions)
        .any(fallow_types::output::FindingAction::is_auto_fixable);
    build_human_grouped_section_with_fixability(
        GroupedSectionInput {
            lines,
            items: &results.unused_class_members,
            title: "Unused class members",
            level: class_member_level(results, rules),
            root,
            max_files: max_grouped_files,
            get_path: |m| m.member.path.as_path(),
            format_detail: &|m: &UnusedClassMemberFinding| {
                format_unused_member(&m.member, &m.reachability_caveats)
            },
        },
        has_fixable_class_member,
    );

    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unused_store_members,
        title: "Unused store members",
        level: severity_to_level(rules.unused_store_members),
        root,
        max_files: max_grouped_files,
        get_path: |m| m.member.path.as_path(),
        format_detail: &|m: &UnusedStoreMemberFinding| {
            format_unused_member(&m.member, &m.reachability_caveats)
        },
    });
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unused_namespace_members,
        title: "Unused namespace members",
        level: severity_to_level(rules.unused_namespace_members),
        root,
        max_files: max_grouped_files,
        get_path: |m| m.member.path.as_path(),
        format_detail: &|m: &UnusedNamespaceMemberFinding| {
            format_unused_member(&m.member, &m.reachability_caveats)
        },
    });
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unused_protected_class_members,
        title: "Unused protected class members",
        level: severity_to_level(rules.unused_protected_class_members),
        root,
        max_files: max_grouped_files,
        get_path: |m| m.member.path.as_path(),
        format_detail: &|m: &UnusedProtectedClassMemberFinding| {
            format_unused_member(&m.member, &m.reachability_caveats)
        },
    });
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unused_frozen_object_members,
        title: "Unused frozen object members",
        level: severity_to_level(rules.unused_frozen_object_members),
        root,
        max_files: max_grouped_files,
        get_path: |m| m.member.path.as_path(),
        format_detail: &|m: &UnusedFrozenObjectMemberFinding| {
            format_unused_member(&m.member, &m.reachability_caveats)
        },
    });
    build_namespace_escape_section(lines, results, root, rules, max_grouped_files);
    build_test_only_export_section(lines, results, root, rules, max_grouped_files);
    build_test_only_file_section(lines, results, root, rules, max_grouped_files);
    build_unconsumed_workspace_export_section(lines, results, root, rules, max_grouped_files);
    build_unused_package_import_section(lines, results, root, rules, max_grouped_files);
    build_missing_package_target_section(lines, results, root, rules, max_grouped_files);
    build_low_signal_test_section(lines, results, root, rules, max_grouped_files);
    build_missing_unique_constraint_section(lines, results, root, rules, max_grouped_files);
    build_write_outside_transaction_section(lines, results, root, rules, max_grouped_files);
}

fn build_namespace_escape_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.namespace_escapes,
        title: "Namespace escapes",
        level: severity_to_level(rules.namespace_escapes),
        root,
        max_files: max_grouped_files,
        get_path: |e| e.escape.path.as_path(),
        format_detail: &|e: &NamespaceEscapeFinding| {
            let escape = &e.escape;
            let module = format_display_path(&escape.module, root);
            format!(
                "{} {}",
                format!(":{}", escape.line).dimmed(),
                escape.message(&module)
            )
        },
    });
}

fn build_test_only_export_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.test_only_exports,
        title: "Test-only exports",
        level: severity_to_level(rules.test_only_exports),
        root,
        max_files: max_grouped_files,
        get_path: |t| t.export.path.as_path(),
        format_detail: &|t: &TestOnlyExportFinding| {
            let export = &t.export;
            format!(
                "{} {}",
                format!(":{}", export.line).dimmed(),
                export.message()
            )
        },
    });
}

fn build_test_only_file_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.test_only_files,
        title: "Test-only files",
        level: severity_to_level(rules.test_only_files),
        root,
        max_files: max_grouped_files,
        get_path: |t| t.file.path.as_path(),
        format_detail: &|t: &TestOnlyFileFinding| t.file.message(),
    });
}

fn build_unconsumed_workspace_export_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unconsumed_workspace_exports,
        title: "Unconsumed workspace exports",
        level: severity_to_level(rules.unconsumed_workspace_exports),
        root,
        max_files: max_grouped_files,
        get_path: |u| u.export.path.as_path(),
        format_detail: &|u: &UnconsumedWorkspaceExportFinding| {
            let export = &u.export;
            format!(
                "{} {}",
                format!(":{}", export.line).dimmed(),
                export.message()
            )
        },
    });
}

fn build_unused_package_import_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.unused_package_imports,
        title: "Unused package imports",
        level: severity_to_level(rules.unused_package_imports),
        root,
        max_files: max_grouped_files,
        get_path: |u| u.import.path.as_path(),
        format_detail: &|u: &UnusedPackageImportFinding| {
            let import = &u.import;
            format!(
                "{} {}",
                format!(":{}", import.line).dimmed(),
                import.message()
            )
        },
    });
}

fn build_missing_package_target_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.missing_package_targets,
        title: "Missing package targets",
        level: severity_to_level(rules.missing_package_targets),
        root,
        max_files: max_grouped_files,
        get_path: |m| m.target.path.as_path(),
        format_detail: &|m: &MissingPackageTargetFinding| {
            let target = &m.target;
            format!(
                "{} {}",
                format!(":{}", target.line).dimmed(),
                target.message()
            )
        },
    });
}

pub(super) fn collect_test_and_package_rules(
    rules: &mut rustc_hash::FxHashSet<String>,
    results: &AnalysisResults,
    root: &Path,
    resolver: &crate::report::grouping::OwnershipResolver,
) {
    for m in &results.unused_protected_class_members {
        insert_matching_rule(rules, &m.member.path, root, resolver);
    }
    for m in &results.unused_frozen_object_members {
        insert_matching_rule(rules, &m.member.path, root, resolver);
    }
    for t in &results.test_only_files {
        insert_matching_rule(rules, &t.file.path, root, resolver);
    }
    for u in &results.unconsumed_workspace_exports {
        insert_matching_rule(rules, &u.export.path, root, resolver);
    }
    for u in &results.unused_package_imports {
        insert_matching_rule(rules, &u.import.path, root, resolver);
    }
    for m in &results.missing_package_targets {
        insert_matching_rule(rules, &m.target.path, root, resolver);
    }
    for m in &results.missing_unique_constraints {
        insert_matching_rule(rules, &m.create.path, root, resolver);
    }
}

fn build_low_signal_test_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.low_signal_tests,
        title: "Low-signal tests",
        level: severity_to_level(rules.low_signal_tests),
        root,
        max_files: max_grouped_files,
        get_path: |t| t.test.path.as_path(),
        format_detail: &|t: &LowSignalTestFinding| {
            let test = &t.test;
            format!("{} {}", format!(":{}", test.line).dimmed(), test.message())
        },
    });
}

fn build_write_outside_transaction_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.writes_outside_transaction,
        title: "Writes outside a transaction",
        level: severity_to_level(rules.writes_outside_transaction),
        root,
        max_files: max_grouped_files,
        get_path: |w| w.write.path.as_path(),
        format_detail: &|w: &WriteOutsideTransactionFinding| {
            let write = &w.write;
            let fix = write
                .replacement()
                .map_or_default(|replacement| format!(" (use {replacement})"));
            format!(
                "{} {} {}",
                format!(":{}", write.line).dimmed(),
                write.callee.bold(),
                format!(
                    "runs outside the transaction from line {}{fix}",
                    write.transaction_line
                )
                .dimmed(),
            )
        },
    });
}

fn build_missing_unique_constraint_section(
    lines: &mut Vec<String>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    max_grouped_files: usize,
) {
    build_human_grouped_section(GroupedSectionInput {
        lines,
        items: &results.missing_unique_constraints,
        title: "Missing unique constraints",
        level: severity_to_level(rules.missing_unique_constraints),
        root,
        max_files: max_grouped_files,
        get_path: |t| t.create.path.as_path(),
        format_detail: &|t: &MissingUniqueConstraintFinding| {
            let create = &t.create;
            format!(
                "{} {}",
                format!(":{}", create.line).dimmed(),
                create.message()
            )
        },
    });
}

pub(super) fn check_summary_member_categories(
    results: &AnalysisResults,
    rules: &RulesConfig,
) -> Vec<(&'static str, usize, Level)> {
    vec![
        (
            "Unused enum members",
            results.unused_enum_members.len(),
            severity_to_level(rules.unused_enum_members),
        ),
        (
            "Unused class members",
            results.unused_class_members.len(),
            class_member_level(results, rules),
        ),
        (
            "Unused store members",
            results.unused_store_members.len(),
            severity_to_level(rules.unused_store_members),
        ),
        (
            "Unused namespace members",
            results.unused_namespace_members.len(),
            severity_to_level(rules.unused_namespace_members),
        ),
        (
            "Unused protected class members",
            results.unused_protected_class_members.len(),
            severity_to_level(rules.unused_protected_class_members),
        ),
        (
            "Unused frozen object members",
            results.unused_frozen_object_members.len(),
            severity_to_level(rules.unused_frozen_object_members),
        ),
        (
            "Namespace escapes",
            results.namespace_escapes.len(),
            severity_to_level(rules.namespace_escapes),
        ),
        (
            "Test-only exports",
            results.test_only_exports.len(),
            severity_to_level(rules.test_only_exports),
        ),
        (
            "Test-only files",
            results.test_only_files.len(),
            severity_to_level(rules.test_only_files),
        ),
        (
            "Unconsumed workspace exports",
            results.unconsumed_workspace_exports.len(),
            severity_to_level(rules.unconsumed_workspace_exports),
        ),
        (
            "Unused package imports",
            results.unused_package_imports.len(),
            severity_to_level(rules.unused_package_imports),
        ),
        (
            "Missing package targets",
            results.missing_package_targets.len(),
            severity_to_level(rules.missing_package_targets),
        ),
        (
            "Low-signal tests",
            results.low_signal_tests.len(),
            severity_to_level(rules.low_signal_tests),
        ),
        (
            "Writes outside a transaction",
            results.writes_outside_transaction.len(),
            severity_to_level(rules.writes_outside_transaction),
        ),
        (
            "Missing unique constraints",
            results.missing_unique_constraints.len(),
            severity_to_level(rules.missing_unique_constraints),
        ),
        (
            "Unresolved imports",
            results.unresolved_imports.len(),
            severity_to_level(rules.unresolved_imports),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::super::plain;
    use super::*;
    use fallow_types::results::{NamespaceEscape, NamespaceEscapeReason};
    use std::path::PathBuf;

    fn escape(root: &Path, file: &str, line: u32, hidden_exports: u32) -> NamespaceEscapeFinding {
        NamespaceEscapeFinding::with_actions(NamespaceEscape {
            path: root.join(file),
            line,
            col: 7,
            local_name: "Formats".to_string(),
            module: root.join("src/formats.ts"),
            hidden_exports,
            reason: NamespaceEscapeReason::WholeObjectUse,
        })
    }

    #[test]
    fn namespace_escapes_group_by_file_under_the_file_cap() {
        let root = PathBuf::from("/project");
        let mut results = AnalysisResults::default();
        results
            .namespace_escapes
            .push(escape(&root, "src/a.ts", 3, 1));
        results
            .namespace_escapes
            .push(escape(&root, "src/a.ts", 9, 2));
        results
            .namespace_escapes
            .push(escape(&root, "src/b.ts", 4, 2));
        let rules = RulesConfig::default();

        let text = plain(&build_human_lines(&results, &root, &rules, Some(1)));

        assert!(text.contains("src/a.ts"), "{text}");
        assert!(
            text.contains(
                ":3 namespace Formats is used as a whole value; 1 export of src/formats.ts is not checked"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                ":9 namespace Formats is used as a whole value; 2 exports of src/formats.ts are not checked"
            ),
            "{text}"
        );
        assert!(!text.contains(":4 namespace Formats"), "{text}");
    }
}
