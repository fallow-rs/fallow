//! The parameters that make the output of one tool smaller.
//!
//! An over-limit refusal carries this list as `narrow`, so an agent that got
//! no result can retry with a smaller request instead of guessing which
//! parameter to change. A drift test checks each name against the input
//! schema of its tool.

/// Narrowing parameters per tool, the most effective first. A tool that is
/// not listed has no parameter that reduces its output, and its refusal
/// omits `narrow`.
const NARROW_PARAMS: &[(&str, &[&str])] = &[
    (
        "analyze",
        &["kind", "files", "workspace", "top", "changed_since"],
    ),
    ("audit", &["workspace"]),
    (
        "similar_code",
        &["top", "changed_since", "files", "workspace", "min_lines"],
    ),
    ("coverage", &["top", "workspace", "limit"]),
    ("project", &["changed_since", "files", "workspace"]),
    ("security", &["changed_since", "files", "workspace"]),
    ("trace", &["limit"]),
];

/// The narrowing parameters of `tool`, or `None` when it has none.
pub(super) fn narrow_params(tool: &str) -> Option<&'static [&'static str]> {
    NARROW_PARAMS
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, params)| *params)
}

/// Every tool with narrowing parameters, for the schema drift test.
#[cfg(test)]
pub fn all_narrow_params() -> &'static [(&'static str, &'static [&'static str])] {
    NARROW_PARAMS
}
