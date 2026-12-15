//! Shared vocabulary for security rule codes and groups.
//!
//! `fallow-types` sits at the bottom of the workspace dependency graph so
//! `fallow-config`, `fallow-extract`, `fallow-security`, `fallow-core`,
//! `fallow-engine`, `fallow-api`, and `fallow-cli` share one canonical table
//! of all 50 security rule codes and the two group names (`security-sinks`
//! and `server-leaks`).

/// The 48 sink rule codes: 47 catalogue matchers plus `hardcoded-secret`,
/// sorted alphabetically.
pub const SECURITY_SINK_CODES: &[&str] = &[
    "angular-trusted-html",
    "cleartext-transport",
    "code-injection",
    "command-injection",
    "dangerous-html",
    "deprecated-cipher",
    "dom-document-write",
    "dynamic-module-load",
    "dynamic-regex",
    "electron-unsafe-webpreferences",
    "hardcoded-secret",
    "header-injection",
    "insecure-cookie",
    "insecure-randomness",
    "insecure-temp-file",
    "jquery-html",
    "jwt-alg-none",
    "jwt-verify-missing-algorithms",
    "llm-call-injection",
    "mass-assignment",
    "mysql-multiple-statements",
    "nextjs-open-redirect",
    "nosql-injection",
    "open-redirect",
    "path-traversal",
    "permissive-cors",
    "postmessage-wildcard-origin",
    "prototype-pollution",
    "react-router-open-redirect",
    "redos-regex",
    "remix-open-redirect",
    "resource-amplification",
    "route-send-file",
    "secret-pii-log",
    "secret-to-network",
    "sql-injection",
    "ssrf",
    "ssti",
    "template-escape-bypass",
    "tls-validation-disabled",
    "unsafe-buffer-alloc",
    "unsafe-deserialization",
    "weak-crypto",
    "webview-injection",
    "world-writable-permission",
    "xpath-injection",
    "xxe",
    "zip-slip",
];

/// The 2 graph-structural server-leak rule codes.
pub const SERVER_LEAK_CODES: &[&str] = &["client-server-leak", "server-only-import"];

/// Opt-in security rule codes. A group (`security-sinks`) never enables these;
/// only naming the code directly turns them on.
pub const SECURITY_OPT_IN_CODES: &[&str] = &["hardcoded-secret", "secret-to-network"];

/// Group name covering the 48 sink rule codes.
pub const SECURITY_SINKS_GROUP: &str = "security-sinks";

/// Group name covering the 2 server-leak rule codes.
pub const SERVER_LEAKS_GROUP: &str = "server-leaks";

/// Legacy v3 rule key for tainted-sink findings.
pub const LEGACY_SECURITY_SINK_KEY: &str = "security-sink";

/// Legacy v3 rule key for client-server leak findings.
pub const LEGACY_SERVER_LEAK_KEY: &str = "security-client-server-leak";

/// Whether `name` is one of the 48 sink rule codes.
#[must_use]
pub fn is_security_sink_code(name: &str) -> bool {
    SECURITY_SINK_CODES.binary_search(&name).is_ok()
}

/// Whether `name` is one of the 2 server-leak rule codes.
#[must_use]
pub fn is_server_leak_code(name: &str) -> bool {
    SERVER_LEAK_CODES.contains(&name)
}

/// Whether `name` is one of the 50 security rule codes.
#[must_use]
pub fn is_security_rule_code(name: &str) -> bool {
    is_security_sink_code(name) || is_server_leak_code(name)
}

/// Return the canonical `&'static str` for a security rule code, or `None`.
#[must_use]
pub fn canonical_security_rule_code(name: &str) -> Option<&'static str> {
    if let Ok(index) = SECURITY_SINK_CODES.binary_search(&name) {
        return Some(SECURITY_SINK_CODES[index]);
    }
    SERVER_LEAK_CODES.iter().copied().find(|&code| code == name)
}

/// Whether `name` is an opt-in security rule code (`hardcoded-secret` or
/// `secret-to-network`).
#[must_use]
pub fn is_security_opt_in_code(name: &str) -> bool {
    SECURITY_OPT_IN_CODES.contains(&name)
}

/// Whether `name` is one of the two v4 security group names.
#[must_use]
pub fn is_security_rule_group(name: &str) -> bool {
    matches!(name, SECURITY_SINKS_GROUP | SERVER_LEAKS_GROUP)
}

/// Whether `name` is a v4 security rule name (one of the 50 codes or 2 groups).
#[must_use]
pub fn is_v4_security_rule_name(name: &str) -> bool {
    is_security_rule_group(name) || is_security_rule_code(name)
}

/// Whether `name` is one of the two legacy v3 security rule keys.
#[must_use]
pub fn is_legacy_security_rule_key(name: &str) -> bool {
    matches!(name, LEGACY_SECURITY_SINK_KEY | LEGACY_SERVER_LEAK_KEY)
}

/// Expand a v4 security group to all member codes.
#[must_use]
pub fn expand_security_group(group: &str) -> Option<&'static [&'static str]> {
    match group {
        SECURITY_SINKS_GROUP => Some(SECURITY_SINK_CODES),
        SERVER_LEAKS_GROUP => Some(SERVER_LEAK_CODES),
        _ => None,
    }
}

/// Iterate over all 50 canonical security rule codes.
pub fn all_security_rule_codes() -> impl Iterator<Item = &'static str> {
    SECURITY_SINK_CODES
        .iter()
        .copied()
        .chain(SERVER_LEAK_CODES.iter().copied())
}

/// Iterate over all 52 v4 security rule names (50 codes plus 2 groups).
pub fn all_v4_security_rule_names() -> impl Iterator<Item = &'static str> {
    all_security_rule_codes().chain([SECURITY_SINKS_GROUP, SERVER_LEAKS_GROUP])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_codes_are_sorted_unique_and_have_expected_count() {
        assert_eq!(SECURITY_SINK_CODES.len(), 48);
        assert_eq!(SERVER_LEAK_CODES.len(), 2);
        for window in SECURITY_SINK_CODES.windows(2) {
            assert!(window[0] < window[1], "not strictly sorted: {window:?}");
        }
        for code in all_security_rule_codes() {
            assert_eq!(canonical_security_rule_code(code), Some(code));
            assert!(is_security_rule_code(code));
            assert!(is_v4_security_rule_name(code));
        }
        for opt_in in SECURITY_OPT_IN_CODES {
            assert!(is_security_sink_code(opt_in), "{opt_in}");
        }
    }
}
