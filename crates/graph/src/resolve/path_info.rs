//! Specifier classification: bare specifiers, path aliases, and package name extraction.

/// Check if a bare specifier looks like a path alias rather than an npm package.
///
/// Path aliases (e.g., `@/components`, `~/lib`, `#internal`, `~~/utils`) are resolved
/// via tsconfig.json `paths` or package.json `imports`. They should not be cached
/// (resolution depends on the importing file's tsconfig context) and should return
/// `Unresolvable` (not `NpmPackage`) when resolution fails.
#[must_use]
pub fn is_path_alias(specifier: &str) -> bool {
    if specifier.starts_with('#') {
        return true;
    }
    if specifier.starts_with("~/") || specifier.starts_with("~~/") || specifier.starts_with("@@/") {
        return true;
    }
    if specifier.starts_with("@/") {
        return true;
    }
    if specifier.starts_with('@') {
        let scope = specifier.split('/').next().unwrap_or(specifier);
        if scope.len() > 1 && scope.chars().nth(1).is_some_and(|c| c.is_ascii_uppercase()) {
            return true;
        }
    }

    false
}

/// Check if a specifier is a bare specifier (npm package or Node.js imports map entry).
#[must_use]
pub fn is_bare_specifier(specifier: &str) -> bool {
    !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !specifier.contains("://")
        && !specifier.starts_with("data:")
}

/// Whether a specifier starts with a URL scheme such as `cloudflare:` or
/// `node:`. One letter before a slash is a Windows drive, not a scheme.
#[must_use]
pub fn has_url_scheme(specifier: &str) -> bool {
    let Some((scheme, rest)) = specifier.split_once(':') else {
        return false;
    };
    let is_drive = scheme.len() == 1 && (rest.is_empty() || rest.starts_with(['/', '\\']));
    !is_drive
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Whether a specifier has a scheme that a bundler plugin or a loader defines,
/// such as `directcss:./index.directcss`. An npm package name cannot contain a
/// colon, so no install satisfies the import. Node.js owns the `node:` scheme,
/// so an unknown `node:` module is an error in the source and does not count.
#[must_use]
pub fn has_custom_scheme(specifier: &str) -> bool {
    has_url_scheme(specifier) && !specifier.starts_with("node:")
}

/// Check if a string looks like a valid npm package name.
///
/// Rejects strings that are clearly not packages: shell variables (`$X`),
/// pure numbers, strings starting with `!`, empty strings, etc.
/// This prevents false "unlisted dependency" reports for test fixture
/// artifacts like `$DIR` or `1`.
#[must_use]
pub fn is_valid_package_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let first = name.as_bytes()[0];
    if first == b'$' || first == b'!' || first == b'#' {
        return false;
    }
    if name.contains('?') || name.contains('!') || name.starts_with("__") {
        return false;
    }
    if name.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if !name.bytes().any(|b| b.is_ascii_alphabetic() || b == b'@') {
        return false;
    }
    !name.contains(' ') && !name.contains('\\')
}

/// Extract the npm package name from a specifier.
/// `@scope/pkg/foo/bar` -> `@scope/pkg`
/// `lodash/merge` -> `lodash`
#[must_use]
pub fn extract_package_name(specifier: &str) -> String {
    if specifier.starts_with('@') {
        let parts: Vec<&str> = specifier.splitn(3, '/').collect();
        if parts.len() >= 2 {
            format!("{}/{}", parts[0], parts[1])
        } else {
            specifier.to_string()
        }
    } else {
        specifier.split('/').next().unwrap_or(specifier).to_string()
    }
}

/// Normalize the body of a Deno `npm:` specifier into a plain npm package
/// reference by dropping the `@<version>` selector while preserving the package
/// name (including scope) and any subpath.
///
/// `rest` is the substring after the `npm:` scheme. Deno `npm:` specifiers are
/// `<package>[@<version>][/<subpath>]`, so the version selector is the first
/// `@` that follows the package name (after the scope's own `@scope/` for
/// scoped packages). Examples:
/// `@supabase/supabase-js@2` -> `@supabase/supabase-js`,
/// `preact@10/hooks` -> `preact/hooks`, `express@^4.18.0` -> `express`,
/// `foo` -> `foo`.
#[must_use]
pub fn normalize_npm_specifier(rest: &str) -> String {
    let search_from = if rest.starts_with('@') {
        match rest.find('/') {
            Some(slash) => slash + 1,
            None => return rest.to_string(),
        }
    } else {
        0
    };

    let Some(at_rel) = rest[search_from..].find('@') else {
        return rest.to_string();
    };
    let at = search_from + at_rel;
    let end = rest[at..].find('/').map_or(rest.len(), |slash| at + slash);
    let mut out = String::with_capacity(rest.len() - (end - at));
    out.push_str(&rest[..at]);
    out.push_str(&rest[end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_package_name() {
        assert_eq!(extract_package_name("react"), "react");
        assert_eq!(extract_package_name("lodash/merge"), "lodash");
        assert_eq!(extract_package_name("@scope/pkg"), "@scope/pkg");
        assert_eq!(extract_package_name("@scope/pkg/foo"), "@scope/pkg");
        assert_eq!(extract_package_name("React"), "React");
        assert_eq!(extract_package_name("@Scope/Package"), "@Scope/Package");
    }

    #[test]
    fn a_drive_and_a_scoped_name_are_not_a_url_scheme() {
        for specifier in ["directcss:./a b.css", "x:icons", "node:fs", "web+app:x"] {
            assert!(has_url_scheme(specifier), "{specifier}");
        }
        for specifier in ["C:/a.js", "C:\\a.js", "c:", "@icons:a/b", "1x:a", "plain"] {
            assert!(!has_url_scheme(specifier), "{specifier}");
        }
        assert!(!has_custom_scheme("node:nope"));
    }

    #[test]
    fn normalize_npm_specifier_scoped_with_version() {
        assert_eq!(
            normalize_npm_specifier("@supabase/supabase-js@2"),
            "@supabase/supabase-js"
        );
    }

    #[test]
    fn normalize_npm_specifier_unscoped_with_version() {
        assert_eq!(normalize_npm_specifier("express@^4.18.0"), "express");
    }

    #[test]
    fn normalize_npm_specifier_version_then_subpath() {
        assert_eq!(normalize_npm_specifier("preact@10/hooks"), "preact/hooks");
        assert_eq!(
            normalize_npm_specifier("@scope/name@1.2.3/sub"),
            "@scope/name/sub"
        );
    }

    #[test]
    fn normalize_npm_specifier_no_version() {
        assert_eq!(normalize_npm_specifier("foo"), "foo");
        assert_eq!(normalize_npm_specifier("lodash/merge"), "lodash/merge");
        assert_eq!(normalize_npm_specifier("@scope/pkg/sub"), "@scope/pkg/sub");
    }

    #[test]
    fn normalize_npm_specifier_scope_only() {
        assert_eq!(normalize_npm_specifier("@scope"), "@scope");
    }

    #[test]
    fn normalize_npm_specifier_empty() {
        assert_eq!(normalize_npm_specifier(""), "");
    }

    #[test]
    fn test_is_bare_specifier() {
        assert!(is_bare_specifier("react"));
        assert!(is_bare_specifier("@scope/pkg"));
        assert!(is_bare_specifier("#internal/module"));
        assert!(!is_bare_specifier("./utils"));
        assert!(!is_bare_specifier("../lib"));
        assert!(!is_bare_specifier("/absolute"));
    }

    #[test]
    fn test_is_bare_specifier_url_specifiers() {
        assert!(!is_bare_specifier("https://cdn.example.com/lib.js"));
        assert!(!is_bare_specifier("http://example.com/module"));
        assert!(!is_bare_specifier("data:text/javascript,export default 42"));
    }

    #[test]
    fn path_alias_hash_prefix() {
        assert!(is_path_alias("#internal/module"));
        assert!(is_path_alias("#shared"));
    }

    #[test]
    fn path_alias_tilde_prefix() {
        assert!(is_path_alias("~/components/Button"));
        assert!(is_path_alias("~~/utils/helpers"));
        assert!(is_path_alias("@@/shared/utils"));
    }

    #[test]
    fn path_alias_at_slash_prefix() {
        assert!(is_path_alias("@/components/Button"));
        assert!(is_path_alias("@/lib"));
    }

    #[test]
    fn path_alias_pascal_case_scope() {
        assert!(is_path_alias("@Components/Button"));
        assert!(is_path_alias("@Hooks/useApi"));
        assert!(is_path_alias("@Services/auth"));
    }

    #[test]
    fn path_alias_lowercase_scope_is_not_alias() {
        assert!(!is_path_alias("@babel/core"));
        assert!(!is_path_alias("@types/react"));
        assert!(!is_path_alias("@scope/pkg"));
    }

    #[test]
    fn path_alias_plain_specifier_is_not_alias() {
        assert!(!is_path_alias("react"));
        assert!(!is_path_alias("lodash/merge"));
        assert!(!is_path_alias("my-utils"));
    }

    #[test]
    fn path_alias_tilde_without_slash_is_not_alias() {
        assert!(!is_path_alias("~something"));
    }

    #[test]
    fn valid_package_names() {
        assert!(is_valid_package_name("react"));
        assert!(is_valid_package_name("@scope/pkg"));
        assert!(is_valid_package_name("lodash.get"));
        assert!(is_valid_package_name("my-pkg"));
        assert!(is_valid_package_name("@babel/core"));
        assert!(is_valid_package_name("3d-view")); // starts with digit but has letters
    }

    #[test]
    fn invalid_package_names() {
        assert!(!is_valid_package_name("$DIR"));
        assert!(!is_valid_package_name("$ENV_VAR"));
        assert!(!is_valid_package_name("1"));
        assert!(!is_valid_package_name("123"));
        assert!(!is_valid_package_name(""));
        assert!(!is_valid_package_name("!important"));
        assert!(!is_valid_package_name("has spaces"));
        assert!(!is_valid_package_name("back\\slash"));
    }

    #[test]
    fn extract_package_name_bare_scope_only() {
        assert_eq!(extract_package_name("@scope"), "@scope");
    }
}
