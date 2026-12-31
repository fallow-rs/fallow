//! GitHub annotations for unused members and namespace escapes.

use super::*;
use fallow_types::results::{MissingUniqueConstraint, NamespaceEscapeReason};

pub(super) fn collect_check_members(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_enum_members",
        "Unused enum member",
        Anchor::line_col,
        |it| {
            format!(
                "Enum member '{}.{}' is never referenced in the codebase.\n\nRemove the member.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_class_members",
        "Unused class member",
        Anchor::line_col,
        |it| {
            format!(
                "Class member '{}.{}' is never referenced.\n\nRemove the member, or make it private.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_protected_class_members",
        "Unused protected class member",
        Anchor::line_col,
        |it| {
            format!(
                "Protected class member '{}.{}' is never referenced by its class or a subclass.\n\nRemove the member, or make it private.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
    collect_frozen_object_members(env, out);
    push_each(
        out,
        env,
        "unused_namespace_members",
        "Unused namespace member",
        Anchor::line_col,
        |it| {
            format!(
                "Namespace member '{}.{}' is never referenced.\n\nRemove the member, or remove its export keyword when only the namespace body uses it.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "unused_store_members",
        "Unused store member",
        Anchor::line_col,
        |it| {
            format!(
                "Store member '{}.{}' is never accessed by any consumer.\n\nRemove the unused state, getter or action.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
    push_each(
        out,
        env,
        "namespace_escapes",
        "Namespace escape",
        Anchor::line_col,
        |it| {
            format!(
                "{}.\n\nRead the members by name, or suppress the import with // fallow-ignore-next-line namespace-escape.",
                namespace_escape_message(it)
            )
        },
    );
    collect_test_only_exports(env, out);
    collect_test_only_files(env, out);
    collect_unconsumed_workspace_exports(env, out);
    collect_unused_package_imports(env, out);
    collect_missing_package_targets(env, out);
    collect_low_signal_tests(env, out);
    collect_writes_outside_transaction(env, out);
    collect_missing_unique_constraints(env, out);
}

fn collect_frozen_object_members(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_frozen_object_members",
        "Unused frozen object member",
        Anchor::line_col,
        |it| {
            format!(
                "Frozen object member '{}.{}' is never read.\n\nVerify the initializer has no side effects before removing the key.{}",
                s(it, "parent_name"),
                s(it, "member_name"),
                caveat_note(it),
            )
        },
    );
}

pub(super) fn collect_prop_drilling(env: &Value, out: &mut Vec<Annotation>) {
    for item in arr(env, "prop_drilling_chains") {
        if s(item, "effective_severity") != "error" {
            continue;
        }
        let Some(source) = arr(item, "hops").next() else {
            continue;
        };
        push(
            out,
            Rule::PropDrilling.report_id(),
            AnnotationLevel::Error,
            (
                s(source, "file"),
                Anchor {
                    line: Some(u(source, "line")),
                    col: None,
                    ..no_anchor(item)
                },
            ),
            "Prop drilling".to_owned(),
            format!(
                "Prop '{}' is forwarded unchanged through {} components. Review composition, colocation or context, or suppress the source prop declaration.",
                s(item, "prop"),
                u(item, "depth")
            ),
        );
    }
}

pub(super) fn collect_component_shapes(env: &Value, out: &mut Vec<Annotation>) {
    for (collection, title) in [
        ("thin_wrappers", "Thin wrapper"),
        ("duplicate_prop_shapes", "Duplicate prop shape"),
    ] {
        let rule =
            rule_for_result_key(collection).unwrap_or_else(|| panic!("no rule for {collection}"));
        for item in arr(env, collection).filter(|item| s(item, "effective_severity") == "error") {
            let description = if collection == "thin_wrappers" {
                format!(
                    "Component '{}' only forwards its props to '{}'. Inline it at its call sites.",
                    s(item, "component"),
                    s(item, "child_component")
                )
            } else {
                format!(
                    "Component '{}' shares its prop shape with {} components. Use one shared Props type.",
                    s(item, "component"),
                    u(item, "group_size").saturating_sub(1)
                )
            };
            push(
                out,
                rule.report_id(),
                AnnotationLevel::Error,
                (
                    s(item, "file"),
                    Anchor {
                        line: Some(u(item, "line")),
                        col: None,
                        ..no_anchor(item)
                    },
                ),
                title.to_owned(),
                description,
            );
        }
    }
}

fn collect_test_only_exports(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "test_only_exports",
        "Test-only export",
        Anchor::line_col,
        |it| {
            let advice = if it["is_type_only"] == true {
                "Derive the type from the public API or move it into test code."
            } else {
                "Remove the export and its tests, or test through the public interface of the module."
            };
            format!(
                "{}.\n\n{advice} To keep it, suppress the line with // fallow-ignore-next-line test-only-export.",
                test_only_export_message(it)
            )
        },
    );
}

fn collect_test_only_files(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "test_only_files",
        "Test-only file",
        no_anchor,
        |it| {
            let importers = &it["test_importers"];
            let count = importers["files"].as_array().map_or(0, Vec::len)
                + usize::try_from(u(importers, "remaining")).unwrap_or(0);
            let noun = if count == 1 { "file" } else { "files" };
            format!(
                "file is reachable only from {count} test-side {noun}.\n\nRemove the file and its tests, move it into a test directory, or suppress it with // fallow-ignore-file test-only-file."
            )
        },
    );
}

fn collect_unconsumed_workspace_exports(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unconsumed_workspace_exports",
        "Unconsumed workspace export",
        Anchor::line_only,
        |it| {
            format!(
                "workspace export '{}' in {} is not consumed by any other workspace.\n\nRemove the unused subpath entry from package.json#exports, or add the package to publicPackages.",
                s(it, "subpath"),
                s(it, "package_name"),
            )
        },
    );
}

fn collect_unused_package_imports(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_package_imports",
        "Unused package import",
        Anchor::line_only,
        |it| {
            format!(
                "package.json #imports key '{}' in {} is unused.\n\nRemove the unused entry from package.json#imports.",
                s(it, "specifier"),
                s(it, "package_name"),
            )
        },
    );
}

fn collect_missing_package_targets(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "missing_package_targets",
        "Missing package target",
        Anchor::line_only,
        |it| {
            format!(
                "package.json {} target '{}' for '{}' in {} does not exist.\n\nUpdate the target path, create the missing file, or remove the stale entry.",
                s(it, "field"),
                s(it, "target"),
                s(it, "specifier"),
                s(it, "package_name"),
            )
        },
    );
}

fn collect_low_signal_tests(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "low_signal_tests",
        "Low-signal test",
        Anchor::line_col,
        |it| {
            format!(
                "low-signal test ({}): {}.\n\nStrengthen the test assertion or timing, or suppress the line with // fallow-ignore-next-line low-signal-test.",
                s(it, "category"),
                s(it, "evidence")
            )
        },
    );
}

fn collect_writes_outside_transaction(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "writes_outside_transaction",
        "Write outside a transaction",
        Anchor::line_col,
        |it| {
            format!(
                "`{}` uses the client that opened the transaction on line {}, so a rollback does not undo it.\n\nCall the write on the transaction client. If the write must persist after a rollback, suppress the line with // fallow-ignore-next-line write-outside-transaction.",
                s(it, "callee"),
                num(it, "transaction_line"),
            )
        },
    );
}

fn collect_missing_unique_constraints(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "missing_unique_constraints",
        "Missing unique constraint",
        Anchor::line_col,
        |it| {
            format!(
                "{}.\n\nRemove duplicate rows, add a unique constraint on these fields to the schema, and handle the conflict, or suppress the line with // fallow-ignore-next-line missing-unique-constraint.",
                missing_unique_constraint_message(it)
            )
        },
    );
}

/// The text of `TestOnlyExport::message` for a JSON finding.
fn test_only_export_message(it: &Value) -> String {
    let importers = &it["test_importers"];
    let count = importers["files"].as_array().map_or(0, Vec::len)
        + usize::try_from(u(importers, "remaining")).unwrap_or(0);
    let noun = if count == 1 { "file" } else { "files" };
    let kind = if it["is_type_only"] == true {
        "type export"
    } else {
        "export"
    };
    format!(
        "{kind} {} is used only by {count} test-side {noun}",
        s(it, "export_name")
    )
}

/// The text of `MissingUniqueConstraint::message` for a JSON finding.
fn missing_unique_constraint_message(it: &Value) -> String {
    serde_json::from_value::<MissingUniqueConstraint>(it.clone()).map_or_else(
        |_| "Missing unique constraint".to_owned(),
        |create| create.message(),
    )
}

/// The text of `NamespaceEscape::message` for a JSON finding.
fn namespace_escape_message(it: &Value) -> String {
    let reason = it
        .get("reason")
        .cloned()
        .and_then(|value| serde_json::from_value::<NamespaceEscapeReason>(value).ok())
        .unwrap_or(NamespaceEscapeReason::WholeObjectUse);
    let count = u(it, "hidden_exports");
    let (noun, verb) = if count == 1 {
        ("export", "is")
    } else {
        ("exports", "are")
    };
    format!(
        "namespace {} {}; {count} {noun} of {} {verb} not checked",
        s(it, "local_name"),
        reason.description(),
        s(it, "module"),
    )
}

pub(super) fn collect_unused_argument_keys(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_argument_keys",
        "Unused argument key",
        Anchor::line_col,
        |it| {
            format!(
                "'{}' never reads the argument key '{}', which {} of {} calls pass. Check each value for side effects before removal.",
                s(it, "function_name"),
                s(it, "key_name"),
                u(it, "argument_field_count"),
                u(it, "call_site_count")
            )
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message_for(reason: &str, hidden_exports: u64) -> String {
        let env = serde_json::json!({
            "namespace_escapes": [{
                "path": "src/app.ts",
                "line": 3,
                "col": 7,
                "local_name": "Formats",
                "module": "src/formats.ts",
                "hidden_exports": hidden_exports,
                "reason": reason,
            }]
        });
        let mut out = Vec::new();
        collect_check_members(&env, &mut out);
        out.pop().expect("one annotation").message
    }

    #[test]
    fn namespace_escape_annotation_uses_singular_for_one_export() {
        assert!(
            message_for("whole-object-use", 1).starts_with(
                "namespace Formats is used as a whole value; 1 export of src/formats.ts is not checked.\n\n"
            )
        );
    }

    #[test]
    fn namespace_escape_annotation_names_the_reason() {
        assert!(message_for("re-exported-binding", 2).starts_with(
            "namespace Formats is re-exported as a whole object; 2 exports of src/formats.ts are not checked."
        ));
        assert!(message_for("no-member-read", 2).starts_with(
            "namespace Formats has no member read by name; 2 exports of src/formats.ts are not checked."
        ));
    }
}
