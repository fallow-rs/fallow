//! Version and schema gating for `js-yaml` `load()` / `loadAll()` sinks (issue #6397).
//!
//! `js-yaml` 4.0.0 switched `load()` / `loadAll()`'s default schema to
//! `DEFAULT_SCHEMA`, which is JSON/YAML-safe and does not execute embedded JS
//! types (`!!js/function`, etc.). Unadorned `load(input)` / `loadAll(input)`
//! calls in projects resolved or declared at `js-yaml >= 4` are therefore not
//! unsafe-deserialization candidates unless an explicit custom/unsafe `schema`
//! option is passed.

use std::path::{Path, PathBuf};

use fallow_config::{PackageJson, PnpmCatalogData, WorkspaceInfo};
use fallow_security::Matcher;
use fallow_types::extract::{SinkCallOptions, SinkLiteralValue, SinkSite};

use super::super::policy::load_root_catalogs;

const JS_YAML_PKG: &str = "js-yaml";
const UNSAFE_DESERIALIZATION_ID: &str = "unsafe-deserialization";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecV4Status {
    /// Every alternative in the spec guarantees `js-yaml >= 4.0.0`.
    V4,
    /// The spec explicitly allows a version `< 4.0.0` (or a non-semver target).
    NotV4,
    /// Unpinned wildcard/protocol (`*`, `latest`, `workspace:*`, unresolved `catalog:`).
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComparatorOp {
    Lt,
    Lte,
    Gte,
    Gt,
    Caret,
    Tilde,
    Exact,
}

/// Pre-resolved `js-yaml` major-version guarantees (`>= 4`) for the root
/// project and each workspace package directory.
pub(super) struct JsYamlVersionResolver {
    root_is_v4: bool,
    workspace_v4: Vec<(PathBuf, Option<bool>)>,
}

impl JsYamlVersionResolver {
    pub(super) fn load(root: &Path, workspaces: &[WorkspaceInfo]) -> Self {
        let catalogs = load_root_catalogs(root);
        let root_installed = installed_js_yaml_is_v4(root);
        let root_is_v4 = root_installed
            .or_else(|| {
                manifest_js_yaml_status(root, catalogs.as_ref())
                    .map(|status| status == SpecV4Status::V4)
            })
            .unwrap_or(false);

        let workspace_v4 = workspaces
            .iter()
            .filter(|ws| ws.root != root)
            .map(|ws| {
                let is_v4 = installed_js_yaml_is_v4(&ws.root).or_else(|| {
                    manifest_js_yaml_status(&ws.root, catalogs.as_ref()).and_then(|status| {
                        match status {
                            SpecV4Status::V4 => Some(true),
                            SpecV4Status::NotV4 => Some(false),
                            SpecV4Status::Ambiguous => None,
                        }
                    })
                });
                (ws.root.clone(), is_v4)
            })
            .collect();

        Self {
            root_is_v4,
            workspace_v4,
        }
    }

    pub(super) fn module_uses_v4(&self, module_path: &Path) -> bool {
        let best_workspace = self
            .workspace_v4
            .iter()
            .filter(|(ws_root, _)| module_path.starts_with(ws_root))
            .max_by_key(|(ws_root, _)| ws_root.components().count());
        best_workspace
            .and_then(|(_, flag)| *flag)
            .unwrap_or(self.root_is_v4)
    }
}

fn manifest_js_yaml_status(dir: &Path, catalogs: Option<&PnpmCatalogData>) -> Option<SpecV4Status> {
    let raw_spec = declared_js_yaml_spec(dir)?;
    let spec = resolve_catalog_spec(raw_spec.as_str(), catalogs);
    Some(classify_js_yaml_spec(spec))
}

fn resolve_catalog_spec<'a>(spec: &'a str, catalogs: Option<&'a PnpmCatalogData>) -> &'a str {
    catalogs
        .and_then(|data| data.resolve_reference(JS_YAML_PKG, spec))
        .unwrap_or(spec)
}

fn installed_js_yaml_is_v4(dir: &Path) -> Option<bool> {
    let pkg = fallow_config::load_dir_package_json(&dir.join("node_modules").join(JS_YAML_PKG))?;
    pkg.version.as_deref().map(version_guarantees_js_yaml_v4)
}

fn declared_js_yaml_spec(dir: &Path) -> Option<String> {
    let pkg = fallow_config::load_dir_package_json(dir)?;
    first_dependency_spec(&pkg, JS_YAML_PKG)
}

fn first_dependency_spec(pkg: &PackageJson, name: &str) -> Option<String> {
    [
        &pkg.dependencies,
        &pkg.dev_dependencies,
        &pkg.optional_dependencies,
        &pkg.peer_dependencies,
    ]
    .into_iter()
    .flatten()
    .find_map(|map| map.get(name).cloned())
}

fn classify_js_yaml_spec(spec: &str) -> SpecV4Status {
    let trimmed = spec.trim();
    if is_ambiguous_spec(trimmed) {
        return SpecV4Status::Ambiguous;
    }
    if version_guarantees_js_yaml_v4(trimmed) {
        SpecV4Status::V4
    } else {
        SpecV4Status::NotV4
    }
}

fn is_ambiguous_spec(trimmed: &str) -> bool {
    if trimmed.is_empty() || matches!(trimmed, "*" | "x" | "X") {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(lower.as_str(), "latest" | "next" | "canary" | "beta")
        || lower.starts_with("workspace:")
        || lower.starts_with("catalog:")
}

/// Returns `true` only when every `||`-alternative in `spec` proves a `js-yaml`
/// version `>= 4.0.0`.
fn version_guarantees_js_yaml_v4(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return false;
    }
    let spec = if let Some(npm_alias) = trimmed.strip_prefix("npm:") {
        let Some(rest) = npm_alias.strip_prefix("js-yaml@") else {
            return false;
        };
        rest.trim()
    } else {
        trimmed
    };
    if matches_non_semver_protocol(spec) {
        return false;
    }
    spec.split("||").all(branch_guarantees_major_at_least_4)
}

fn matches_non_semver_protocol(spec: &str) -> bool {
    let lower = spec.to_ascii_lowercase();
    lower.starts_with("workspace:")
        || lower.starts_with("catalog:")
        || lower.starts_with("file:")
        || lower.starts_with("link:")
        || lower.starts_with("git")
        || lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("github:")
}

fn parse_op_prefix(token: &str) -> Option<(ComparatorOp, &str)> {
    const PREFIXES: [(&str, ComparatorOp); 7] = [
        (">=", ComparatorOp::Gte),
        ("<=", ComparatorOp::Lte),
        (">", ComparatorOp::Gt),
        ("<", ComparatorOp::Lt),
        ("=", ComparatorOp::Exact),
        ("^", ComparatorOp::Caret),
        ("~", ComparatorOp::Tilde),
    ];
    PREFIXES
        .into_iter()
        .find_map(|(prefix, op)| token.strip_prefix(prefix).map(|rest| (op, rest)))
}

fn parse_comparator<'a>(tokens: &[&'a str], idx: usize) -> Option<(ComparatorOp, &'a str, usize)> {
    let token = tokens[idx];
    if let Some((op, rest)) = parse_op_prefix(token) {
        if rest.is_empty() {
            let next = *tokens.get(idx + 1)?;
            return Some((op, next, idx + 2));
        }
        return Some((op, rest, idx + 1));
    }
    Some((ComparatorOp::Exact, token, idx + 1))
}

fn branch_guarantees_major_at_least_4(branch: &str) -> bool {
    let branch = branch.trim();
    if branch.is_empty() || branch.contains(" - ") {
        return false;
    }
    let tokens: Vec<&str> = branch
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|tok| !tok.is_empty())
        .collect();
    if tokens.is_empty() {
        return false;
    }

    let mut has_v4_lower_bound = false;
    let mut i = 0;
    while i < tokens.len() {
        let Some((op, ver_str, next_i)) = parse_comparator(&tokens, i) else {
            return false;
        };
        i = next_i;
        let Some(major) = parse_major_component(ver_str) else {
            return false;
        };
        if major < 4 {
            return false;
        }
        if !matches!(op, ComparatorOp::Lt | ComparatorOp::Lte) {
            has_v4_lower_bound = true;
        }
    }
    has_v4_lower_bound
}

fn parse_major_component(raw: &str) -> Option<u64> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let head = trimmed.split(['.', '-', '+']).next()?;
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse::<u64>().ok()
}

pub(super) fn matcher_is_js_yaml_deserialization(matcher: &Matcher) -> bool {
    matcher.id == UNSAFE_DESERIALIZATION_ID
        && matcher.import_provenance.as_deref() == Some(JS_YAML_PKG)
}

fn static_schema_value(options: &SinkCallOptions) -> Option<&str> {
    if !options.keys_complete {
        return None;
    }
    options.properties.iter().find_map(|prop| {
        if prop.key == "schema"
            && let SinkLiteralValue::String(value) = &prop.value
        {
            Some(value.as_str())
        } else {
            None
        }
    })
}

fn is_safe_schema_in_v4(name: &str) -> bool {
    matches!(
        name,
        "DEFAULT_SCHEMA"
            | "FAILSAFE_SCHEMA"
            | "JSON_SCHEMA"
            | "CORE_SCHEMA"
            | "SAFE_SCHEMA"
            | "DEFAULT_SAFE_SCHEMA"
    )
}

fn is_safe_schema_in_v3(name: &str) -> bool {
    matches!(
        name,
        "SAFE_SCHEMA" | "DEFAULT_SAFE_SCHEMA" | "FAILSAFE_SCHEMA" | "JSON_SCHEMA" | "CORE_SCHEMA"
    )
}

/// Apply `#6397` major-version and `schema`-option gating for `js-yaml` `load()`
/// and `loadAll()`.
pub(super) fn js_yaml_sink_is_unsafe(sink: &SinkSite, js_yaml_is_v4: bool) -> bool {
    if js_yaml_is_v4 {
        let Some(options) = sink.call_options.as_deref() else {
            return false;
        };
        if !options.keys.iter().any(|key| key == "schema") {
            return false;
        }
        return !static_schema_value(options).is_some_and(is_safe_schema_in_v4);
    }
    sink.call_options
        .as_deref()
        .and_then(static_schema_value)
        .is_none_or(|name| !is_safe_schema_in_v3(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_guarantees_v4_handles_ranges_unions_and_aliases() {
        for safe in [
            "4.0.0",
            "4.3.2",
            "^4.0.0",
            "~4.3.1",
            ">=4.0.0",
            ">=4.0.0 <5.0.0",
            ">4.0.0",
            "4.x",
            "v4.1.0",
            "npm:js-yaml@^4.1.0",
            "^4.0.0 || ^5.0.0",
        ] {
            assert!(
                version_guarantees_js_yaml_v4(safe),
                "{safe:?} should guarantee js-yaml >= 4"
            );
        }

        for unsafe_or_unknown in [
            "",
            "3.14.1",
            "^3.14.1",
            ">=3.14.0",
            ">3.14.0",
            "<=4.0.0",
            "^3.0.0 || ^4.0.0",
            "*",
            "latest",
            "workspace:*",
            "catalog:",
            "npm:other-pkg@^4.0.0",
            "file:../js-yaml",
            "3.0.0 - 4.1.0",
        ] {
            assert!(
                !version_guarantees_js_yaml_v4(unsafe_or_unknown),
                "{unsafe_or_unknown:?} must not assume js-yaml >= 4"
            );
        }
    }

    #[test]
    fn classify_spec_distinguishes_explicit_v3_from_ambiguous_specs() {
        assert_eq!(classify_js_yaml_spec("^4.1.0"), SpecV4Status::V4);
        assert_eq!(classify_js_yaml_spec("^3.14.1"), SpecV4Status::NotV4);
        assert_eq!(
            classify_js_yaml_spec("file:../js-yaml"),
            SpecV4Status::NotV4
        );
        assert_eq!(classify_js_yaml_spec("*"), SpecV4Status::Ambiguous);
        assert_eq!(classify_js_yaml_spec("latest"), SpecV4Status::Ambiguous);
        assert_eq!(
            classify_js_yaml_spec("workspace:*"),
            SpecV4Status::Ambiguous
        );
        assert_eq!(classify_js_yaml_spec("catalog:"), SpecV4Status::Ambiguous);
    }
}
