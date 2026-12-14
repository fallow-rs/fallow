//! Approved dependency additions for `fallow audit`'s `added-dependency` rule.

use serde::{Deserialize, Serialize};

use super::banned_dependencies::BannedDependencySection;
use super::glob_validation::validate_user_path;

/// One reviewed dependency addition exempted from the `added-dependency` diff-risk rule.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ApprovedDependencyRule {
    /// Exact package name to approve (for example `"zod"` or `"@acme/ui"`).
    ///
    /// Matched by exact string equality. Wildcards, subpaths, protocols, and
    /// version ranges fail config load.
    pub package: String,

    /// Optional project-root-relative path to the `package.json` manifest
    /// where this addition is approved (for example `"package.json"` or
    /// `"packages/web/package.json"`).
    ///
    /// Matched by exact path after normalizing `\` to `/` and stripping a
    /// leading `./`. Omit to approve the package in any manifest. Globs,
    /// absolute paths, and `..` segments fail config load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,

    /// Optional `package.json` dependency section where this addition is
    /// approved (`"dependencies"`, `"devDependencies"`, `"peerDependencies"`,
    /// or `"optionalDependencies"`).
    ///
    /// Omit to approve the package in any dependency section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<BannedDependencySection>,

    /// Optional human-readable review reason for approving this dependency
    /// addition. Stored for code review and auditability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ApprovedDependencyRule {
    /// Whether this approval covers an added dependency in `manifest_rel`.
    #[must_use]
    pub fn matches(&self, manifest_rel: &str, package_name: &str, section: &str) -> bool {
        if self.package != package_name {
            return false;
        }
        if let Some(expected_manifest) = &self.manifest
            && normalize_manifest_path(expected_manifest) != normalize_manifest_path(manifest_rel)
        {
            return false;
        }
        if let Some(expected_section) = self.section
            && expected_section.as_str() != section
        {
            return false;
        }
        true
    }
}

fn normalize_manifest_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut trimmed = normalized.as_str();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    trimmed.to_owned()
}

/// Validate every entry in `audit.approvedDependencies`.
#[must_use]
pub(super) fn validate_approved_dependencies(rules: &[ApprovedDependencyRule]) -> Vec<String> {
    let mut errors = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let prefix = format!("audit.approvedDependencies[{index}]");
        if let Some(reason) = exact_package_name_error(&rule.package) {
            errors.push(format!("{prefix}.package '{}': {reason}", rule.package));
        }
        if let Some(manifest) = &rule.manifest
            && let Some(reason) = manifest_path_error(manifest)
        {
            errors.push(format!("{prefix}.manifest '{manifest}': {reason}"));
        }
        if let Some(reason) = &rule.reason
            && !reason.is_empty()
            && reason.trim().is_empty()
        {
            errors.push(format!(
                "{prefix}.reason must not be whitespace-only; omit the field or give a short review reason"
            ));
        }
    }
    errors
}

fn exact_package_name_error(value: &str) -> Option<&'static str> {
    if value.is_empty() || value != value.trim() {
        return Some("must be a non-empty package name without leading or trailing whitespace");
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("must not contain whitespace or control characters");
    }
    if value.contains(':') {
        return Some("must not contain `:`; list the bare package name without a protocol prefix");
    }
    if value.contains(',') {
        return Some("must not contain `,`; list one package per entry");
    }
    if value.contains('\\') {
        return Some("must use `/` as the separator, not `\\`");
    }
    if value.contains(['*', '?', '[', '{']) {
        return Some("must be an exact package name without glob wildcards");
    }
    if value.starts_with('/') || value.ends_with('/') || value.contains("//") {
        return Some("must not start or end with `/` or contain empty path segments");
    }
    if value
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Some("must be a package name, not a relative path");
    }
    if let Some(scoped) = value.strip_prefix('@') {
        return scoped_package_name_error(scoped);
    }
    if value.contains('/') {
        return Some("must be a package name without a subpath");
    }
    if value.contains('@') {
        return Some("must not specify a version range; list the package name only");
    }
    None
}

fn scoped_package_name_error(scoped: &str) -> Option<&'static str> {
    let Some((scope, name)) = scoped.split_once('/') else {
        return Some("scoped package name must have the form `@scope/package`");
    };
    if scope.is_empty() || scope.contains('@') {
        return Some("scope segment must be non-empty and contain no `@`");
    }
    if name.contains('/') {
        return Some("scoped package name must not include a subpath");
    }
    if name.contains('@') {
        return Some("must not specify a version range; list the package name only");
    }
    None
}

fn manifest_path_error(manifest: &str) -> Option<String> {
    if manifest.is_empty() || manifest != manifest.trim() {
        return Some(
            "must be a non-empty manifest path without leading or trailing whitespace".to_owned(),
        );
    }
    if manifest.contains(['*', '?', '[', '{']) {
        return Some("must be an exact manifest path without glob wildcards".to_owned());
    }
    if let Err(error) = validate_user_path(manifest, "audit.approvedDependencies[].manifest") {
        return Some(error.to_string());
    }
    let normalized = normalize_manifest_path(manifest);
    if normalized.contains("//") || normalized.split('/').any(|seg| seg == ".") {
        return Some("must not contain empty or `.` path segments".to_owned());
    }
    if normalized != "package.json" && !normalized.ends_with("/package.json") {
        return Some("must point to a `package.json` manifest".to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(
        package: &str,
        manifest: Option<&str>,
        section: Option<BannedDependencySection>,
        reason: Option<&str>,
    ) -> ApprovedDependencyRule {
        ApprovedDependencyRule {
            package: package.to_owned(),
            manifest: manifest.map(str::to_owned),
            section,
            reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn matches_scopes_by_package_manifest_and_section() {
        let scoped = rule(
            "zod",
            Some("packages/web/package.json"),
            Some(BannedDependencySection::Dependencies),
            Some("Schema validation"),
        );
        assert!(scoped.matches("packages/web/package.json", "zod", "dependencies"));
        assert!(!scoped.matches("packages/web/package.json", "lodash", "dependencies"));
        assert!(!scoped.matches("package.json", "zod", "dependencies"));
        assert!(!scoped.matches("packages/web/package.json", "zod", "devDependencies"));

        let normalized = rule("zod", Some("./packages\\web\\package.json"), None, None);
        assert!(normalized.matches("packages/web/package.json", "zod", "devDependencies"));

        let any_manifest_or_section = rule("@acme/ui", None, None, None);
        assert!(any_manifest_or_section.matches("package.json", "@acme/ui", "peerDependencies"));
        assert!(any_manifest_or_section.matches(
            "apps/web/package.json",
            "@acme/ui",
            "optionalDependencies"
        ));
    }

    #[test]
    fn validates_exact_package_names_manifests_and_reasons() {
        let valid = vec![
            rule(
                "zod",
                Some("package.json"),
                Some(BannedDependencySection::Dependencies),
                Some("Approved in review"),
            ),
            rule(
                "@acme/ui",
                Some("packages/web/package.json"),
                Some(BannedDependencySection::DevDependencies),
                None,
            ),
            rule("left-pad", Some("./package.json"), None, None),
        ];
        assert!(validate_approved_dependencies(&valid).is_empty());

        let invalid_packages = [
            "",
            " zod",
            "zod ",
            "zod@^4.0.0",
            "@acme/ui@1.0.0",
            "*",
            "@acme/*",
            "zod*",
            "npm:zod",
            "workspace:@acme/ui",
            "zod,lodash",
            "lodash/fp",
            "@acme/ui/button",
            "@acme",
            "./zod",
            "../zod",
            "zod\u{00a0}pkg",
        ];
        for pkg in invalid_packages {
            let errors = validate_approved_dependencies(&[rule(pkg, None, None, None)]);
            assert!(
                !errors.is_empty(),
                "expected invalid package `{pkg}` to fail validation"
            );
            assert!(errors[0].starts_with("audit.approvedDependencies[0].package"));
        }

        let invalid_manifests = [
            "",
            " package.json",
            "foo-package.json",
            "packages/*/package.json",
            "../package.json",
            "/abs/package.json",
            "packages/web/tsconfig.json",
            "packages//web/package.json",
            "packages/./web/package.json",
        ];
        for manifest in invalid_manifests {
            let errors = validate_approved_dependencies(&[rule("zod", Some(manifest), None, None)]);
            assert!(
                !errors.is_empty(),
                "expected invalid manifest `{manifest}` to fail validation"
            );
            assert!(errors[0].starts_with("audit.approvedDependencies[0].manifest"));
        }

        let whitespace_reason =
            validate_approved_dependencies(&[rule("zod", None, None, Some("   "))]);
        assert_eq!(whitespace_reason.len(), 1);
        assert!(whitespace_reason[0].starts_with("audit.approvedDependencies[0].reason"));
    }

    #[test]
    fn parses_json_and_toml_and_marks_audit_config_non_empty() {
        let json = r#"{
            "audit": {
                "approvedDependencies": [
                    {
                        "package": "zod",
                        "manifest": "package.json",
                        "section": "dependencies",
                        "reason": "Schema validation"
                    }
                ]
            }
        }"#;
        let parsed: crate::FallowConfig = serde_json::from_str(json).expect("valid json config");
        assert!(!parsed.audit.is_empty());
        assert_eq!(parsed.audit.approved_dependencies.len(), 1);
        assert_eq!(parsed.audit.approved_dependencies[0].package, "zod");
        assert_eq!(
            parsed.audit.approved_dependencies[0].section,
            Some(BannedDependencySection::Dependencies)
        );
        let serialized = serde_json::to_value(&parsed).expect("serialize config");
        assert!(serialized.get("audit").is_some());

        let toml_src = r#"
[[audit.approvedDependencies]]
package = "@acme/ui"
manifest = "packages/web/package.json"
section = "devDependencies"
reason = "Component testing"
"#;
        let parsed_toml: crate::FallowConfig =
            crate::toml_input::from_str(toml_src).expect("valid toml config");
        assert!(!parsed_toml.audit.is_empty());
        assert_eq!(parsed_toml.audit.approved_dependencies.len(), 1);
        assert_eq!(
            parsed_toml.audit.approved_dependencies[0].package,
            "@acme/ui"
        );
        assert_eq!(
            parsed_toml.audit.approved_dependencies[0].section,
            Some(BannedDependencySection::DevDependencies)
        );
    }
}
