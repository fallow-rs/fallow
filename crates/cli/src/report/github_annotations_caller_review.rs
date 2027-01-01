//! GitHub annotations for findings that inspect the callers of a declaration.

use super::*;

pub(super) fn collect_caller_review(env: &Value, out: &mut Vec<Annotation>) {
    collect_constant_parameters(env, out);
    collect_unused_return_keys(env, out);
    collect_unused_argument_keys(env, out);
    collect_absent_component_slots(env, out);
    collect_absent_component_listeners(env, out);
    collect_absent_component_props(env, out);
}

fn collect_constant_parameters(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "constant_parameters",
        "Constant parameter",
        Anchor::line_col,
        |it| {
            format!(
                "Parameter '{}' of '{}' is passed in one way by each visible call ({}). {}",
                crate::report::github::constant_parameter_label(it),
                s(it, "function_name"),
                s(it, "reason"),
                s(it, "explanation")
            )
        },
    );
}

fn collect_unused_return_keys(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "unused_return_keys",
        "Unused return key",
        Anchor::line_col,
        |it| {
            format!(
                "No caller of '{}' reads the returned key '{}'. Check the value for side effects before removal.",
                s(it, "function_name"),
                s(it, "key_name")
            )
        },
    );
}

fn collect_unused_argument_keys(env: &Value, out: &mut Vec<Annotation>) {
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

fn collect_absent_component_slots(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "absent_component_slots",
        "Absent component slot",
        Anchor::line_col,
        |it| {
            format!(
                "No inspected caller of '{}' fills the slot '{}'. {}",
                s(it, "component_name"),
                s(it, "slot_name"),
                s(it, "explanation")
            )
        },
    );
}

fn collect_absent_component_listeners(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "absent_component_listeners",
        "Absent component listener",
        Anchor::line_col,
        |it| {
            format!(
                "'{}' emits '{}', but no inspected caller listens to it. {}",
                s(it, "component_name"),
                s(it, "emit_name"),
                s(it, "explanation")
            )
        },
    );
}

fn collect_absent_component_props(env: &Value, out: &mut Vec<Annotation>) {
    push_each(
        out,
        env,
        "absent_component_props",
        "Absent optional component prop",
        Anchor::line_col,
        |it| {
            format!(
                "Optional prop '{}.{}' is absent from inspected callers. {}",
                s(it, "component_name"),
                s(it, "prop_name"),
                s(it, "explanation")
            )
        },
    );
}
