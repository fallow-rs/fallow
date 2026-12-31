//! Impact records of member and namespace escape findings.

use super::*;

/// Push unused member, namespace escape and unprovided-inject findings.
pub(super) fn collect_member_findings(
    results: &AnalysisResults,
    push: &mut impl FnMut(&Path, &'static str, Option<String>),
) {
    for f in &results.unused_enum_members {
        push(
            &f.member.path,
            "unused-enum-member",
            Some(member_id(&f.member)),
        );
    }
    for f in &results.unused_class_members {
        push(
            &f.member.path,
            "unused-class-member",
            Some(member_id(&f.member)),
        );
    }
    for f in &results.unused_store_members {
        push(
            &f.member.path,
            "unused-store-member",
            Some(member_id(&f.member)),
        );
    }
    for f in &results.unused_namespace_members {
        push(
            &f.member.path,
            "unused-namespace-member",
            Some(member_id(&f.member)),
        );
    }
    for f in &results.unused_protected_class_members {
        push(
            &f.member.path,
            "unused-protected-class-member",
            Some(member_id(&f.member)),
        );
    }
    collect_frozen_object_member_findings(results, push);
    for f in &results.unprovided_injects {
        push(
            &f.inject.path,
            "unprovided-inject",
            Some(f.inject.key_name.clone()),
        );
    }
    for f in &results.writes_outside_transaction {
        push(
            &f.write.path,
            "write-outside-transaction",
            Some(f.write.callee.clone()),
        );
    }
    for f in &results.namespace_escapes {
        push(
            &f.escape.path,
            "namespace-escape",
            Some(f.escape.local_name.clone()),
        );
    }
    for f in &results.test_only_exports {
        push(
            &f.export.path,
            "test-only-export",
            Some(f.export.export_name.clone()),
        );
    }
    for f in &results.test_only_files {
        push(&f.file.path, "test-only-file", None);
    }
    for f in &results.unconsumed_workspace_exports {
        push(
            &f.export.path,
            "unconsumed-workspace-export",
            Some(f.export.subpath.clone()),
        );
    }
    for f in &results.unused_package_imports {
        push(
            &f.import.path,
            "unused-package-import",
            Some(f.import.specifier.clone()),
        );
    }
    for f in &results.missing_package_targets {
        push(
            &f.target.path,
            "missing-package-target",
            Some(format!("{} -> {}", f.target.specifier, f.target.target)),
        );
    }
    for f in &results.low_signal_tests {
        push(&f.test.path, "low-signal-test", Some(f.test.message()));
    }
    for f in &results.missing_unique_constraints {
        push(
            &f.create.path,
            "missing-unique-constraint",
            Some(f.create.message()),
        );
    }
}

fn member_id(member: &fallow_types::results::UnusedMember) -> String {
    format!("{}{ID_SEP}{}", member.parent_name, member.member_name)
}

fn collect_frozen_object_member_findings(
    results: &AnalysisResults,
    push: &mut impl FnMut(&Path, &'static str, Option<String>),
) {
    for f in &results.unused_frozen_object_members {
        push(
            &f.member.path,
            "unused-frozen-object-member",
            Some(member_id(&f.member)),
        );
    }
}
