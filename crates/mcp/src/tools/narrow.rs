//! The parameters that make the output of one tool smaller.
//!
//! An over-limit refusal carries this list as `narrow`, so an agent that got
//! no result can retry with a smaller request instead of guessing which
//! parameter to change. A drift test checks each name against the input
//! schema of its tool.

/// Narrowing parameters per `(tool, kind)`, the most effective first. An empty
/// `kind` acts as the fallback for any kind of `tool` without a specific row.
/// A tool that is not listed has no parameter that reduces its output, and its
/// refusal omits `narrow`.
const NARROW_PARAMS: &[(&str, &str, &[&str])] = &[
    (
        "analyze",
        "combined",
        &[
            "summary",
            "only_analyses",
            "kind",
            "workspace",
            "changed_since",
        ],
    ),
    (
        "analyze",
        "dead-code",
        &[
            "summary",
            "files",
            "workspace",
            "changed_since",
            "only_rules",
        ],
    ),
    (
        "analyze",
        "architecture",
        &[
            "summary",
            "files",
            "workspace",
            "changed_since",
            "only_rules",
        ],
    ),
    (
        "analyze",
        "duplication",
        &["summary", "top", "workspace", "changed_since"],
    ),
    (
        "analyze",
        "health",
        &["summary", "top", "workspace", "changed_since"],
    ),
    ("analyze", "flags", &["summary", "top", "workspace"]),
    (
        "analyze",
        "",
        &[
            "summary",
            "only_analyses",
            "kind",
            "workspace",
            "changed_since",
        ],
    ),
    ("audit", "", &["workspace"]),
    ("inspect", "query", &["queries"]),
    (
        "similar_code",
        "",
        &["top", "changed_since", "files", "workspace", "min_lines"],
    ),
    ("coverage", "summary", &["top", "workspace"]),
    ("coverage", "hot-paths", &["top", "workspace"]),
    ("coverage", "blast-radius", &["top", "workspace"]),
    ("coverage", "importance", &["top", "workspace"]),
    ("coverage", "cleanup-candidates", &["top", "workspace"]),
    ("coverage", "cloud-context", &["top"]),
    ("coverage", "cloud-review-packet", &["files"]),
    ("coverage", "cloud-deployment-changes", &["limit", "change"]),
    ("coverage", "", &["top", "workspace"]),
    ("project", "", &["changed_since", "files", "workspace"]),
    ("security", "", &["changed_since", "files", "workspace"]),
    (
        "trace",
        "symbol-chain",
        &["limit", "depth", "callers", "callees"],
    ),
    ("trace", "", &["limit"]),
];

/// The narrowing parameters of `(tool, kind)`, or `None` when it has none.
pub(super) fn narrow_params(tool: &str, kind: &str) -> Option<&'static [&'static str]> {
    if !kind.is_empty()
        && let Some((_, _, params)) = NARROW_PARAMS
            .iter()
            .find(|(name, variant, _)| *name == tool && *variant == kind)
    {
        return Some(*params);
    }
    NARROW_PARAMS
        .iter()
        .find(|(name, variant, _)| *name == tool && variant.is_empty())
        .map(|(_, _, params)| *params)
}

/// Every `(tool, kind)` entry with narrowing parameters, for the schema drift test.
#[cfg(test)]
pub fn all_narrow_params() -> &'static [(&'static str, &'static str, &'static [&'static str])] {
    NARROW_PARAMS
}
