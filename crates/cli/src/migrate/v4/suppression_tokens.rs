//! The v4 form of a v3 suppression token.
//!
//! In v4, the report code (the `rule` value of a JSON finding) is the only
//! name of a rule. v4 renames two report codes.

use super::rule_codes::BOUNDARY_CODES;
use fallow_types::rules::Rule;

/// Only the migration reads the v3 spellings. Config keys and selection
/// groups that were never suppression tokens must stay unknown.
const V3_TOKENS: &[(&str, &str)] = &[
    ("unused-dev-deps", "unused-dev-dependency"),
    ("unused-dev-dependencies", "unused-dev-dependency"),
    (
        "unused-protected-class-members",
        "unused-protected-class-member",
    ),
    ("namespace-escapes", "namespace-escape"),
    ("test-only-exports", "test-only-export"),
    ("low-signal-tests", "low-signal-test"),
    ("unused-namespace-members", "unused-namespace-member"),
    ("unused-store-members", "unused-store-member"),
    ("duplicate-export-aliases", "duplicate-export-alias"),
    ("circular-dependencies", "circular-dependency"),
    ("re-export-cycles", "re-export-cycle"),
    ("reexport-cycle", "re-export-cycle"),
    ("reexport-cycles", "re-export-cycle"),
    ("package-cycles", "package-cycle"),
    ("boundary-coverage-violations", "boundary-coverage"),
    ("boundary-calls", "boundary-call-violation"),
    ("boundary-call-violations", "boundary-call-violation"),
    ("policy-violations", "policy-violation"),
    ("invalid-client-exports", "invalid-client-export"),
    ("mixed-client-server-barrels", "mixed-client-server-barrel"),
    ("misplaced-directives", "misplaced-directive"),
    ("unprovided-injects", "unprovided-inject"),
    ("unrendered-components", "unrendered-component"),
    ("unused-component-props", "unused-component-prop"),
    ("absent-component-props", "absent-component-prop"),
    ("constant-parameters", "constant-parameter"),
    ("unused-component-emits", "unused-component-emit"),
    ("unused-component-inputs", "unused-component-input"),
    ("unused-component-outputs", "unused-component-output"),
    ("unused-svelte-events", "unused-svelte-event"),
    ("unused-server-actions", "unused-server-action"),
    ("unused-load-data-keys", "unused-load-data-key"),
    ("unused-effect-layers", "unused-effect-layer"),
    ("unused-tagged-errors", "unused-tagged-error"),
    ("unproduced-catch-tags", "unproduced-catch-tag"),
    ("route-collisions", "route-collision"),
    (
        "dynamic-segment-name-conflicts",
        "dynamic-segment-name-conflict",
    ),
    ("missing-suppression-reasons", "missing-suppression-reason"),
    ("catalog", "unused-catalog-entry"),
    ("unused-catalog-entries", "unused-catalog-entry"),
    ("empty-catalog", "empty-catalog-group"),
    ("empty-catalog-groups", "empty-catalog-group"),
    ("unresolved-catalog", "unresolved-catalog-reference"),
    (
        "unresolved-catalog-references",
        "unresolved-catalog-reference",
    ),
    ("unused-dependency-overrides", "unused-dependency-override"),
    ("unused-override", "unused-dependency-override"),
    ("unused-overrides", "unused-dependency-override"),
    (
        "misconfigured-dependency-overrides",
        "misconfigured-dependency-override",
    ),
    (
        "misconfigured-override",
        "misconfigured-dependency-override",
    ),
    (
        "misconfigured-overrides",
        "misconfigured-dependency-override",
    ),
    ("coverage-gap", "coverage-gaps"),
    ("security-sink", "security-sinks"),
    ("security-client-server-leak", "server-leaks"),
    ("thin-wrappers", "thin-wrapper"),
    ("duplicate-prop-shapes", "duplicate-prop-shape"),
    ("weakened-tests", "weakened-test"),
];

/// The scoped form of a policy suppression token.
const POLICY_SCOPE: &str = "policy-violation:";
const POLICY_SCOPE_ALIAS: &str = "policy-violations:";

/// What the migration does with one suppression token.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TokenRewrite {
    /// The token is a v4 code.
    Keep,
    /// The token becomes this v4 code. v3.59 reads both the same way.
    Replace(String),
    /// A boundary token and its v4 code. v3 applies the token to all three
    /// boundary rules, v4 only to the rule of its code.
    Boundary(String),
    /// No v3 rule has this token.
    Unknown,
}

/// The v4 form of a v3 suppression token.
pub(super) fn suppression_token(token: &str) -> TokenRewrite {
    if let Some(identity) = token.strip_prefix(POLICY_SCOPE_ALIAS) {
        let corrected = format!("{POLICY_SCOPE}{identity}");
        return if fallow_types::suppress::parse_policy_rule_suppression_token(&corrected).is_some()
        {
            TokenRewrite::Replace(corrected)
        } else {
            TokenRewrite::Unknown
        };
    }
    if fallow_types::suppress::parse_policy_rule_suppression_token(token).is_some() {
        return TokenRewrite::Keep;
    }
    let code = V3_TOKENS
        .iter()
        .find(|(old, _)| *old == token)
        .map_or(token, |(_, new)| *new);
    if BOUNDARY_CODES.contains(&code) {
        TokenRewrite::Boundary(code.to_owned())
    } else if code != token {
        TokenRewrite::Replace(code.to_owned())
    } else if Rule::from_code(code).is_some()
        || fallow_types::suppress::RuleGroup::parse(code).is_some()
    {
        TokenRewrite::Keep
    } else {
        TokenRewrite::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_retired_token_has_a_report_code_and_a_stable_second_pass() {
        for &(token, code) in V3_TOKENS {
            let new = match suppression_token(token) {
                TokenRewrite::Replace(new) | TokenRewrite::Boundary(new) => new,
                other => panic!("{token}: {other:?}"),
            };
            assert_eq!(new, code);
            assert!(
                Rule::from_code(code).is_some()
                    || fallow_types::suppress::RuleGroup::parse(code).is_some(),
                "{token} -> {new}"
            );
            assert!(matches!(
                suppression_token(code),
                TokenRewrite::Keep | TokenRewrite::Boundary(_)
            ));
        }
    }

    #[test]
    fn tokens_map_to_report_codes() {
        assert_eq!(suppression_token("unused-export"), TokenRewrite::Keep);
        assert_eq!(suppression_token("coverage-gaps"), TokenRewrite::Keep);
        assert_eq!(
            suppression_token("policy-violations:pack/rule"),
            TokenRewrite::Replace("policy-violation:pack/rule".into())
        );
        assert_eq!(
            suppression_token("policy-violation:pack/rule"),
            TokenRewrite::Keep
        );
        assert_eq!(
            suppression_token("boundary-calls"),
            TokenRewrite::Boundary("boundary-call-violation".into())
        );
        assert_eq!(suppression_token("unused-exprt"), TokenRewrite::Unknown);
        assert_eq!(
            suppression_token("policy-violations:oops"),
            TokenRewrite::Unknown
        );
    }
}
