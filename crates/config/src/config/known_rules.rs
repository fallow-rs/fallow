//! Known and retired rule key tables and typo suggestions.

/// Severity keys in project rules and file overrides.
pub const KNOWN_RULE_NAMES: &[&str] = &[
    "absent-component-prop",
    "added-dependency",
    "added-suppression",
    "angular-trusted-html",
    "boundaries",
    "boundary-call-violation",
    "boundary-coverage",
    "boundary-violation",
    "circular-dependency",
    "cleartext-transport",
    "client-server-leak",
    "code-duplication",
    "code-injection",
    "command-injection",
    "complexity",
    "constant-parameter",
    "coverage-gaps",
    "css-broken-reference",
    "css-dead-surface",
    "css-duplicate-block",
    "css-selector-complexity",
    "css-token-drift",
    "cycles",
    "dangerous-html",
    "deprecated-cipher",
    "deprecated-export-in-use",
    "dev-dependency-in-production",
    "diverged-clone-sibling",
    "dom-document-write",
    "dropped-mapped-column",
    "duplicate-export",
    "duplicate-export-alias",
    "duplicate-prop-shape",
    "dynamic-module-load",
    "dynamic-regex",
    "dynamic-segment-name-conflict",
    "electron-unsafe-webpreferences",
    "empty-catalog-group",
    "feature-flag",
    "hardcoded-secret",
    "header-injection",
    "high-cognitive-complexity",
    "high-crap-score",
    "high-cyclomatic-complexity",
    "insecure-cookie",
    "insecure-randomness",
    "insecure-temp-file",
    "introduced-clone-group",
    "invalid-client-export",
    "invalid-suppression-marker",
    "invalid-threshold-override",
    "jquery-html",
    "jwt-alg-none",
    "jwt-verify-missing-algorithms",
    "llm-call-injection",
    "long-file",
    "low-signal-test",
    "missing-unique-constraint",
    "mass-assignment",
    "misconfigured-dependency-override",
    "misplaced-deps",
    "misplaced-directive",
    "missing-package-target",
    "missing-suppression-reason",
    "mixed-client-server-barrel",
    "mysql-multiple-statements",
    "namespace-escape",
    "nextjs-open-redirect",
    "nosql-injection",
    "open-redirect",
    "package-cycle",
    "path-traversal",
    "permissive-cors",
    "policy-violation",
    "postmessage-wildcard-origin",
    "private-type-leak",
    "prop-drilling",
    "prototype-pollution",
    "re-export-cycle",
    "react-router-open-redirect",
    "redos-regex",
    "remix-open-redirect",
    "resource-amplification",
    "route-collision",
    "route-send-file",
    "secret-pii-log",
    "secret-to-network",
    "security-sinks",
    "server-leaks",
    "server-only-import",
    "sql-injection",
    "ssrf",
    "ssti",
    "stale-suppression",
    "suppressions",
    "template-escape-bypass",
    "test-only-branch",
    "test-only-dependency",
    "test-only-export",
    "test-only-file",
    "thin-wrapper",
    "tls-validation-disabled",
    "type-only-dependency",
    "unconsumed-workspace-export",
    "unlisted-binary",
    "unlisted-dependency",
    "unproduced-catch-tag",
    "unprovided-inject",
    "unrendered-component",
    "unresolved-catalog-reference",
    "unresolved-import",
    "unsafe-buffer-alloc",
    "unsafe-deserialization",
    "untested-export",
    "untested-file",
    "unused-catalog-entry",
    "unused-class-member",
    "unused-component-emit",
    "unused-component-input",
    "unused-component-output",
    "unused-component-prop",
    "unused-dependency",
    "unused-dependency-override",
    "unused-deps",
    "unused-dev-dependency",
    "unused-effect-layer",
    "unused-enum-member",
    "unused-export",
    "unused-file",
    "unused-frozen-object-member",
    "unused-load-data-key",
    "unused-namespace-member",
    "unused-optional-dependency",
    "unused-package-import",
    "unused-protected-class-member",
    "unused-return-key",
    "unused-argument-key",
    "absent-component-slot",
    "absent-component-listener",
    "unused-server-action",
    "unused-store-member",
    "unused-svelte-event",
    "unused-tagged-error",
    "unused-type",
    "weak-crypto",
    "weakened-test",
    "webview-injection",
    "world-writable-permission",
    "write-outside-transaction",
    "xpath-injection",
    "xxe",
    "zip-slip",
];

/// Retired config spellings. Only diagnostics and migration use this table.
pub const RETIRED_RULE_KEYS: &[(&str, &str)] = &[
    ("complexity-cyclomatic", "high-cyclomatic-complexity"),
    ("complexity-cognitive", "high-cognitive-complexity"),
    ("complexity-crap", "high-crap-score"),
    ("complexity-file-lines", "long-file"),
    ("coverage-gap", "coverage-gaps"),
    ("security-sink", "security-sinks"),
    ("security-client-server-leak", "server-leaks"),
    ("weakened-tests", "weakened-test"),
    ("absent-component-props", "absent-component-prop"),
    ("added-dependencies", "added-dependency"),
    ("added-suppressions", "added-suppression"),
    ("boundary-violations", "boundary-violation"),
    ("circular-dependencies", "circular-dependency"),
    ("constant-parameters", "constant-parameter"),
    ("deprecated-exports-in-use", "deprecated-export-in-use"),
    (
        "dev-dependencies-in-production",
        "dev-dependency-in-production",
    ),
    ("diverged-clone-siblings", "diverged-clone-sibling"),
    ("duplicate-export-aliases", "duplicate-export-alias"),
    ("duplicate-exports", "duplicate-export"),
    ("duplicate-prop-shapes", "duplicate-prop-shape"),
    (
        "dynamic-segment-name-conflicts",
        "dynamic-segment-name-conflict",
    ),
    ("empty-catalog-groups", "empty-catalog-group"),
    ("feature-flags", "feature-flag"),
    ("introduced-clone-groups", "introduced-clone-group"),
    ("invalid-client-exports", "invalid-client-export"),
    ("low-signal-tests", "low-signal-test"),
    (
        "misconfigured-dependency-overrides",
        "misconfigured-dependency-override",
    ),
    ("misplaced-directives", "misplaced-directive"),
    ("mixed-client-server-barrels", "mixed-client-server-barrel"),
    ("namespace-escapes", "namespace-escape"),
    ("package-cycles", "package-cycle"),
    ("policy-violations", "policy-violation"),
    ("private-type-leaks", "private-type-leak"),
    ("re-export-cycles", "re-export-cycle"),
    ("reexport-cycle", "re-export-cycle"),
    ("reexport-cycles", "re-export-cycle"),
    ("require-suppression-reason", "missing-suppression-reason"),
    ("route-collisions", "route-collision"),
    ("stale-suppressions", "stale-suppression"),
    ("suppression-reason", "missing-suppression-reason"),
    ("test-only-branches", "test-only-branch"),
    ("test-only-dependencies", "test-only-dependency"),
    ("test-only-exports", "test-only-export"),
    ("thin-wrappers", "thin-wrapper"),
    ("type-only-dependencies", "type-only-dependency"),
    ("unlisted-binaries", "unlisted-binary"),
    ("unlisted-dependencies", "unlisted-dependency"),
    ("unproduced-catch-tags", "unproduced-catch-tag"),
    ("unprovided-injects", "unprovided-inject"),
    ("unrendered-components", "unrendered-component"),
    (
        "unresolved-catalog-references",
        "unresolved-catalog-reference",
    ),
    ("unresolved-imports", "unresolved-import"),
    ("unused-catalog-entries", "unused-catalog-entry"),
    ("unused-class-members", "unused-class-member"),
    ("unused-component-emits", "unused-component-emit"),
    ("unused-component-inputs", "unused-component-input"),
    ("unused-component-outputs", "unused-component-output"),
    ("unused-component-props", "unused-component-prop"),
    ("unused-dependencies", "unused-dependency"),
    ("unused-dependency-overrides", "unused-dependency-override"),
    ("unused-dev-dependencies", "unused-dev-dependency"),
    ("unused-effect-layers", "unused-effect-layer"),
    ("unused-enum-members", "unused-enum-member"),
    ("unused-exports", "unused-export"),
    ("unused-files", "unused-file"),
    ("unused-load-data-keys", "unused-load-data-key"),
    ("unused-namespace-members", "unused-namespace-member"),
    ("unused-optional-dependencies", "unused-optional-dependency"),
    (
        "unused-protected-class-members",
        "unused-protected-class-member",
    ),
    ("unused-return-keys", "unused-return-key"),
    ("unused-argument-keys", "unused-argument-key"),
    ("absent-component-slots", "absent-component-slot"),
    ("absent-component-listeners", "absent-component-listener"),
    ("unused-server-actions", "unused-server-action"),
    ("unused-store-members", "unused-store-member"),
    ("unused-svelte-events", "unused-svelte-event"),
    ("unused-tagged-errors", "unused-tagged-error"),
    ("unused-types", "unused-type"),
];

/// Return the exact replacement for a retired severity key.
pub fn replacement_rule_code(input: &str) -> Option<&'static str> {
    RETIRED_RULE_KEYS
        .iter()
        .find_map(|&(old, code)| (input == old).then_some(code))
}

/// Suggest the member keys for a retired group spelling.
pub fn group_rule_codes(input: &str) -> Option<Vec<&'static str>> {
    let group = match input {
        "boundary-violations" => "boundaries",
        _ => input,
    };
    fallow_types::rules::RULE_GROUPS
        .iter()
        .find(|(name, _)| *name == group)
        .map(|(_, rules)| rules.iter().map(|rule| rule.descriptor().code).collect())
}

/// Find the closest known rule name to `input` when it is plausibly a typo.
///
/// Thin wrapper over [`crate::levenshtein::closest_match`] that scopes the
/// candidate set to [`KNOWN_RULE_NAMES`]. The `'static` lifetime comes from that
/// slice, so the suggestion can be embedded in an error without
/// allocation. `closest_match` lowercases `input` itself.
#[must_use]
pub fn closest_known_rule_name(input: &str) -> Option<&'static str> {
    crate::levenshtein::closest_match(input, KNOWN_RULE_NAMES.iter().copied())
}

/// An unknown key found inside a `rules` (or `overrides[].rules`) object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownRuleKey {
    /// Human-readable source label, e.g. `"rules"` or `"overrides[2].rules"`.
    pub context: String,
    /// The unknown key as it appeared in the user's config.
    pub key: String,
    /// Closest known rule name when one is within plausible-typo distance.
    pub suggestion: Option<&'static str>,
}

/// Collect every unknown key from a `rules`-shaped JSON object.
///
/// Returns an empty `Vec` when `value` is not an object or every key is
/// a rule code. Called from
/// [`crate::config::parsing`] after `extends` merge and before
/// `serde_json::from_value::<FallowConfig>` so the error can name the section.
#[must_use]
pub fn find_unknown_rule_keys(value: &serde_json::Value, context: &str) -> Vec<UnknownRuleKey> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };

    map.keys()
        .filter(|key| !KNOWN_RULE_NAMES.contains(&key.as_str()))
        .map(|key| UnknownRuleKey {
            context: context.to_owned(),
            key: key.clone(),
            suggestion: replacement_rule_code(key).or_else(|| closest_known_rule_name(key)),
        })
        .collect()
}
