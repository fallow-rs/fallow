//! SARIF results for unused member findings.

use super::*;

pub(super) fn push_member_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;

    push_sarif_results(sarif_results, &results.unused_enum_members, snippets, |m| {
        with_caveats(
            sarif_member_fields(
                &m.member,
                root,
                "fallow/unused-enum-member",
                finding_level(m, rules.unused_enum_members),
                "Enum",
            ),
            &m.reachability_caveats,
        )
    });
    push_sarif_results(
        sarif_results,
        &results.unused_class_members,
        snippets,
        |m| {
            with_caveats(
                sarif_member_fields(
                    &m.member,
                    root,
                    "fallow/unused-class-member",
                    finding_level(m, rules.unused_class_members),
                    "Class",
                ),
                &m.reachability_caveats,
            )
        },
    );
    push_sarif_results(
        sarif_results,
        &results.unused_store_members,
        snippets,
        |m| {
            with_caveats(
                sarif_member_fields(
                    &m.member,
                    root,
                    "fallow/unused-store-member",
                    finding_level(m, rules.unused_store_members),
                    "Store",
                ),
                &m.reachability_caveats,
            )
        },
    );
    push_sarif_results(
        sarif_results,
        &results.unused_namespace_members,
        snippets,
        |m| {
            with_caveats(
                sarif_member_fields(
                    &m.member,
                    root,
                    "fallow/unused-namespace-member",
                    finding_level(m, rules.unused_namespace_members),
                    "Namespace",
                ),
                &m.reachability_caveats,
            )
        },
    );
    push_sarif_results(
        sarif_results,
        &results.unused_protected_class_members,
        snippets,
        |m| {
            with_caveats(
                sarif_member_fields(
                    &m.member,
                    root,
                    "fallow/unused-protected-class-member",
                    finding_level(m, rules.unused_protected_class_members),
                    "Protected class",
                ),
                &m.reachability_caveats,
            )
        },
    );
    push_frozen_object_member_sarif_results(sarif_results, ctx, snippets);
    push_namespace_escape_sarif_results(sarif_results, ctx, snippets);
    push_test_only_export_sarif_results(sarif_results, ctx, snippets);
    push_low_signal_test_sarif_results(sarif_results, ctx, snippets);
    push_write_outside_transaction_sarif_results(sarif_results, ctx, snippets);
    push_missing_unique_constraint_sarif_results(sarif_results, ctx, snippets);
}

fn push_frozen_object_member_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;
    push_sarif_results(
        sarif_results,
        &results.unused_frozen_object_members,
        snippets,
        |m| {
            with_caveats(
                sarif_member_fields(
                    &m.member,
                    root,
                    "fallow/unused-frozen-object-member",
                    finding_level(m, rules.unused_frozen_object_members),
                    "Frozen object",
                ),
                &m.reachability_caveats,
            )
        },
    );
}

fn push_namespace_escape_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;

    push_sarif_results(sarif_results, &results.namespace_escapes, snippets, |e| {
        let escape = &e.escape;
        SarifFields {
            rule_id: "fallow/namespace-escape",
            level: finding_level(e, rules.namespace_escapes),
            message: escape.message(&relative_uri(&escape.module, root)),
            uri: relative_uri(&escape.path, root),
            region: Some((escape.line, escape.col + 1)),
            source_path: Some(escape.path.clone()),
            properties: None,
        }
    });
}

fn push_test_only_export_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;
    push_sarif_results(sarif_results, &results.test_only_exports, snippets, |t| {
        let export = &t.export;
        SarifFields {
            rule_id: "fallow/test-only-export",
            level: finding_level(t, rules.test_only_exports),
            message: export.message(),
            uri: relative_uri(&export.path, root),
            region: Some((export.line, export.col + 1)),
            source_path: Some(export.path.clone()),
            properties: None,
        }
    });
    push_sarif_results(sarif_results, &results.test_only_files, snippets, |t| {
        let file = &t.file;
        SarifFields {
            rule_id: "fallow/test-only-file",
            level: finding_level(t, rules.test_only_files),
            message: file.message(),
            uri: relative_uri(&file.path, root),
            region: None,
            source_path: None,
            properties: None,
        }
    });
    push_sarif_results(
        sarif_results,
        &results.unconsumed_workspace_exports,
        snippets,
        |u| {
            let export = &u.export;
            SarifFields {
                rule_id: "fallow/unconsumed-workspace-export",
                level: finding_level(u, rules.unconsumed_workspace_exports),
                message: export.message(),
                uri: relative_uri(&export.path, root),
                region: Some((export.line, 1)),
                source_path: Some(export.path.clone()),
                properties: None,
            }
        },
    );
    push_sarif_results(
        sarif_results,
        &results.unused_package_imports,
        snippets,
        |u| {
            let import = &u.import;
            SarifFields {
                rule_id: "fallow/unused-package-import",
                level: finding_level(u, rules.unused_package_imports),
                message: import.message(),
                uri: relative_uri(&import.path, root),
                region: Some((import.line, 1)),
                source_path: Some(import.path.clone()),
                properties: None,
            }
        },
    );
    push_sarif_results(
        sarif_results,
        &results.missing_package_targets,
        snippets,
        |m| {
            let target = &m.target;
            SarifFields {
                rule_id: "fallow/missing-package-target",
                level: finding_level(m, rules.missing_package_targets),
                message: target.message(),
                uri: relative_uri(&target.path, root),
                region: Some((target.line, 1)),
                source_path: Some(target.path.clone()),
                properties: None,
            }
        },
    );
}

fn push_low_signal_test_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;
    push_sarif_results(sarif_results, &results.low_signal_tests, snippets, |t| {
        let test = &t.test;
        SarifFields {
            rule_id: "fallow/low-signal-test",
            level: finding_level(t, rules.low_signal_tests),
            message: test.message(),
            uri: relative_uri(&test.path, root),
            region: Some((test.line, test.col + 1)),
            source_path: Some(test.path.clone()),
            properties: None,
        }
    });
}

fn push_write_outside_transaction_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;
    push_sarif_results(
        sarif_results,
        &results.writes_outside_transaction,
        snippets,
        |f| {
            let write = &f.write;
            SarifFields {
                rule_id: "fallow/write-outside-transaction",
                level: finding_level(f, rules.writes_outside_transaction),
                message: write.message(),
                uri: relative_uri(&write.path, root),
                region: Some((write.line, write.col + 1)),
                source_path: Some(write.path.clone()),
                properties: None,
            }
        },
    );
}

fn push_missing_unique_constraint_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    let SarifCtx {
        results,
        root,
        rules,
    } = *ctx;
    push_sarif_results(
        sarif_results,
        &results.missing_unique_constraints,
        snippets,
        |t| {
            let create = &t.create;
            SarifFields {
                rule_id: "fallow/missing-unique-constraint",
                level: finding_level(t, rules.missing_unique_constraints),
                message: create.message(),
                uri: relative_uri(&create.path, root),
                region: Some((create.line, create.col + 1)),
                source_path: Some(create.path.clone()),
                properties: None,
            }
        },
    );
}
