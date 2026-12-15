//! The v4 form of a v3 suppression token.
//!
//! In v4, the report code (the `rule` value of a JSON finding) is the only
//! name of a rule. `rule_codes` holds the codes that v4 renames.

use fallow_types::issue_meta::issue_meta_for_token;

use super::rule_codes::{boundary_codes, v4_code};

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
    if token.starts_with(POLICY_SCOPE) || token.starts_with(POLICY_SCOPE_ALIAS) {
        if fallow_types::suppress::parse_policy_rule_suppression_token(token).is_none() {
            return TokenRewrite::Unknown;
        }
        return match token.strip_prefix(POLICY_SCOPE_ALIAS) {
            Some(identity) => TokenRewrite::Replace(format!("{POLICY_SCOPE}{identity}")),
            None => TokenRewrite::Keep,
        };
    }
    if fallow_types::security_rules::is_security_rule_code(token) {
        return TokenRewrite::Keep;
    }
    let Some(meta) = issue_meta_for_token(token).filter(|meta| meta.kind.is_some()) else {
        return TokenRewrite::Unknown;
    };
    let code = v4_code(meta.code);
    if boundary_codes().contains(&code) {
        TokenRewrite::Boundary(code.to_owned())
    } else if code == token {
        TokenRewrite::Keep
    } else {
        TokenRewrite::Replace(code.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use fallow_types::suppress::{IssueKind, KNOWN_ISSUE_KIND_NAMES};

    use super::*;

    #[test]
    fn a_rewritten_token_suppresses_the_same_kind() {
        for token in KNOWN_ISSUE_KIND_NAMES.iter() {
            let new = match suppression_token(token) {
                TokenRewrite::Replace(new) | TokenRewrite::Boundary(new) => new,
                TokenRewrite::Keep => (*token).to_owned(),
                TokenRewrite::Unknown => panic!("{token} is known"),
            };
            assert_eq!(IssueKind::parse(&new), IssueKind::parse(token), "{token}");
            let is_v4_code = fallow_types::issue_meta::ALL_RULES
                .iter()
                .any(|rule| v4_code(rule.meta().code) == new);
            assert!(is_v4_code, "{token} -> {new}");
        }
    }

    #[test]
    fn tokens_map_to_report_codes() {
        assert_eq!(suppression_token("unused-export"), TokenRewrite::Keep);
        assert_eq!(suppression_token("coverage-gaps"), TokenRewrite::Keep);
        assert_eq!(
            suppression_token("coverage-gap"),
            TokenRewrite::Replace("coverage-gaps".into())
        );
        assert_eq!(suppression_token("complexity"), TokenRewrite::Keep);
        assert_eq!(
            suppression_token("security-sink"),
            TokenRewrite::Replace("security-sinks".into())
        );
        assert_eq!(suppression_token("security-sinks"), TokenRewrite::Keep);
        assert_eq!(
            suppression_token("security-client-server-leak"),
            TokenRewrite::Replace("server-leaks".into())
        );
        assert_eq!(suppression_token("server-leaks"), TokenRewrite::Keep);
        assert_eq!(suppression_token("sql-injection"), TokenRewrite::Keep);
        assert_eq!(suppression_token("hardcoded-secret"), TokenRewrite::Keep);
        assert_eq!(suppression_token("client-server-leak"), TokenRewrite::Keep);
        assert_eq!(suppression_token("server-only-import"), TokenRewrite::Keep);
        assert_eq!(
            suppression_token("weakened-tests"),
            TokenRewrite::Replace("weakened-test".into())
        );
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
