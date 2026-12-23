//! Top-level `bannedDependencies` configuration, validation, and scope matching.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fallow_types::suppress::banned_dependency_pattern_error;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Deserializer, Serialize};

use super::boundaries::BoundaryConfig;
use super::glob_validation::{compile_path_glob, compile_user_glob, try_compile_matcher};
use super::resolution::ResolvedConfig;
use super::rules::Severity;
use crate::workspace::WorkspaceInfo;
use crate::{PathMatcher, WorkspaceOwners};

/// A `package.json` dependency section that `bannedDependencies` checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum BannedDependencySection {
    /// Runtime `dependencies`.
    Dependencies,
    /// Development `devDependencies`.
    DevDependencies,
    /// Peer `peerDependencies`.
    PeerDependencies,
    /// Optional `optionalDependencies`.
    OptionalDependencies,
}

impl BannedDependencySection {
    /// All four manifest dependency sections in deterministic order.
    pub const ALL: [Self; 4] = [
        Self::Dependencies,
        Self::DevDependencies,
        Self::PeerDependencies,
        Self::OptionalDependencies,
    ];

    /// Top-level `package.json` key name for this section.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dependencies => "dependencies",
            Self::DevDependencies => "devDependencies",
            Self::PeerDependencies => "peerDependencies",
            Self::OptionalDependencies => "optionalDependencies",
        }
    }
}

/// Structured policy options for one banned package entry under `bannedDependencies`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BannedDependencyRule {
    /// Human-readable reason why this dependency is banned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Suggested replacement package or API (for example `"date-fns"` or
    /// `"native fetch"`). Rendered in messages and populated on
    /// `actions[].suggested_target`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    /// Per-entry severity (`error`, `warn`, or `off`). Defaults to `error`
    /// unless a matching per-file `overrides` rule sets `policy-violation`.
    /// Setting `off` disables this entry (useful to override an inherited ban
    /// or carve out a specific package under a `@scope/*` ban).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    /// Optional project-root-relative include globs (empty means the entire
    /// project). Applies to both source files and `package.json` manifests. A
    /// single `*` matches within one path segment; use `**` across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Optional project-root-relative exclude globs applied after `files`.
    /// Applies to both source files and `package.json` manifests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Optional boundary zones this ban applies to (requires configured
    /// `boundaries.zones`). Combines with `files`, `exclude`, `workspaces`, and
    /// `allowWorkspaces` using AND.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<String>,
    /// Optional workspace package names or workspace path globs where this ban
    /// applies (empty means the root package and every workspace). Matches the
    /// workspace package `name` or its project-root-relative path (use `"."` to
    /// match the root package).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    /// Optional workspace package names or workspace path globs exempt from
    /// this ban (takes precedence over `workspaces`). Use `"."` to exempt the
    /// root package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_workspaces: Vec<String>,
    /// Optional `package.json` dependency sections to check (empty checks all
    /// four: `dependencies`, `devDependencies`, `peerDependencies`, and
    /// `optionalDependencies`). Applies only to manifest checks; source imports
    /// are still checked unless narrowed with `exclude` or `--production`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<BannedDependencySection>,
    /// When `true`, skip type-only imports (`import type`), type-only
    /// re-exports (`export type ... from`), and `import type X = require(...)`.
    /// Defaults to `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_type_only: bool,
}

impl BannedDependencyRule {
    /// The severity of this entry when no `overrides` rule applies: `error`
    /// unless the entry sets one.
    #[must_use]
    pub fn severity_or_default(&self) -> Severity {
        self.severity.unwrap_or(Severity::Error)
    }
}

impl BannedDependencyRule {
    /// Format `reason` and `replacement` into a single human-readable message.
    #[must_use]
    pub fn formatted_message(&self) -> Option<String> {
        let reason = self
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let replacement = self
            .replacement
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (reason, replacement) {
            (Some(reason), Some(replacement)) => {
                if reason.ends_with(['.', '!', '?']) {
                    Some(format!("{reason} Use `{replacement}` instead."))
                } else {
                    Some(format!("{reason}. Use `{replacement}` instead."))
                }
            }
            (Some(reason), None) => Some(reason.to_owned()),
            (None, Some(replacement)) => Some(format!("Use `{replacement}` instead.")),
            (None, None) => None,
        }
    }

    /// Trimmed `replacement` hint, if configured.
    #[must_use]
    pub fn trimmed_replacement(&self) -> Option<&str> {
        self.replacement
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// One value in the `bannedDependencies` map: either a shorthand reason string
/// or a structured [`BannedDependencyRule`] object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum BannedDependencyEntry {
    /// Shorthand reason string (empty string bans the dependency with no
    /// custom message).
    Reason(String),
    /// Structured rule with optional reason, replacement, severity, and scopes.
    Detailed(Box<BannedDependencyRule>),
}

impl Default for BannedDependencyEntry {
    fn default() -> Self {
        Self::Detailed(Box::default())
    }
}

impl<'de> Deserialize<'de> for BannedDependencyEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct EntryVisitor;

        impl<'de> serde::de::Visitor<'de> for EntryVisitor {
            type Value = BannedDependencyEntry;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a reason string or a banned dependency rule object")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(BannedDependencyEntry::Reason(value.to_owned()))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                BannedDependencyRule::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(|rule| BannedDependencyEntry::Detailed(Box::new(rule)))
            }
        }

        deserializer.deserialize_any(EntryVisitor)
    }
}

impl BannedDependencyEntry {
    /// Materialize this entry as a [`BannedDependencyRule`].
    #[must_use]
    pub fn to_rule(&self) -> Cow<'_, BannedDependencyRule> {
        match self {
            Self::Reason(reason) => Cow::Owned(BannedDependencyRule {
                reason: (!reason.is_empty()).then(|| reason.clone()),
                ..BannedDependencyRule::default()
            }),
            Self::Detailed(rule) => Cow::Borrowed(rule),
        }
    }

    /// Configured entry severity, when explicitly set.
    #[must_use]
    pub fn severity(&self) -> Option<Severity> {
        match self {
            Self::Reason(_) => None,
            Self::Detailed(rule) => rule.severity,
        }
    }

    /// Configured replacement hint, when set.
    #[must_use]
    pub fn replacement(&self) -> Option<&str> {
        match self {
            Self::Reason(_) => None,
            Self::Detailed(rule) => rule.trimmed_replacement(),
        }
    }
}

/// Top-level `bannedDependencies` configuration.
///
/// Accepts either a list of banned package patterns (`["moment", "@legacy/*"]`)
/// or an object map keyed by package pattern whose values are shorthand reason
/// strings or structured [`BannedDependencyRule`] objects.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BannedDependenciesConfig {
    /// Banned dependency entries keyed by package pattern, in deterministic
    /// sorted order.
    pub entries: BTreeMap<String, BannedDependencyEntry>,
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for BannedDependenciesConfig {
    fn schema_name() -> Cow<'static, str> {
        "BannedDependenciesConfig".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let entry_schema = generator.subschema_for::<BannedDependencyEntry>();
        schemars::json_schema!({
            "anyOf": [
                {
                    "type": "array",
                    "description": "List of banned package patterns (for example `[\"moment\", \"@legacy/*\"]`).",
                    "items": { "type": "string" }
                },
                {
                    "type": "object",
                    "description": "Map from package pattern to a reason string or structured rule object.",
                    "additionalProperties": entry_schema
                }
            ]
        })
    }
}

impl<'de> Deserialize<'de> for BannedDependenciesConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct BannedDependenciesVisitor;

        impl<'de> serde::de::Visitor<'de> for BannedDependenciesVisitor {
            type Value = BannedDependenciesConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(
                    "an array of banned package names or an object mapping package names to reason strings or rule objects",
                )
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut entries = BTreeMap::new();
                while let Some(pattern) = seq.next_element::<String>()? {
                    if entries
                        .insert(pattern.clone(), BannedDependencyEntry::default())
                        .is_some()
                    {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate entry '{pattern}' in `bannedDependencies`"
                        )));
                    }
                }
                Ok(BannedDependenciesConfig { entries })
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut entries = BTreeMap::new();
                while let Some((pattern, entry)) =
                    map.next_entry::<String, BannedDependencyEntry>()?
                {
                    if entries.insert(pattern.clone(), entry).is_some() {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate entry '{pattern}' in `bannedDependencies`"
                        )));
                    }
                }
                Ok(BannedDependenciesConfig { entries })
            }
        }

        deserializer.deserialize_any(BannedDependenciesVisitor)
    }
}

impl BannedDependenciesConfig {
    /// Whether no banned dependencies are configured.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of configured banned dependency entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether an entry with the exact pattern key exists (regardless of its
    /// `severity`).
    #[must_use]
    pub fn contains(&self, pattern: &str) -> bool {
        self.entries.contains_key(pattern)
    }

    /// Whether an entry exists and is explicitly disabled with `severity: "off"`.
    #[must_use]
    pub fn is_disabled(&self, pattern: &str) -> bool {
        self.entries
            .get(pattern)
            .is_some_and(|entry| entry.severity() == Some(Severity::Off))
    }

    /// Look up the trimmed `replacement` hint for a configured pattern key.
    #[must_use]
    pub fn replacement_for(&self, pattern: &str) -> Option<&str> {
        self.entries
            .get(pattern)
            .and_then(BannedDependencyEntry::replacement)
    }

    /// Validate all configured entries (package patterns, messages, file globs,
    /// and workspace selectors). Returns one error message per problem.
    #[must_use]
    pub fn validate_entries(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (pattern, entry) in &self.entries {
            if let Some(reason) = banned_dependency_pattern_error(pattern) {
                errors.push(format!("bannedDependencies['{pattern}']: {reason}"));
            }
            match entry {
                BannedDependencyEntry::Reason(reason) => {
                    if !reason.is_empty() && reason.trim().is_empty() {
                        errors.push(format!(
                            "bannedDependencies['{pattern}']: reason string must not be whitespace-only"
                        ));
                    }
                }
                BannedDependencyEntry::Detailed(rule) => {
                    validate_rule_fields(pattern, rule, &mut errors);
                }
            }
        }
        errors
    }
}

fn validate_rule_fields(pattern: &str, rule: &BannedDependencyRule, errors: &mut Vec<String>) {
    if let Some(reason) = &rule.reason
        && !reason.is_empty()
        && reason.trim().is_empty()
    {
        errors.push(format!(
            "bannedDependencies['{pattern}'].reason: must not be whitespace-only"
        ));
    }
    if let Some(replacement) = &rule.replacement
        && replacement.trim().is_empty()
    {
        errors.push(format!(
            "bannedDependencies['{pattern}'].replacement: must not be empty or whitespace-only"
        ));
    }
    validate_file_globs(
        pattern,
        "files",
        "bannedDependencies.*.files",
        &rule.files,
        errors,
    );
    validate_file_globs(
        pattern,
        "exclude",
        "bannedDependencies.*.exclude",
        &rule.exclude,
        errors,
    );
    validate_workspace_selectors(pattern, "workspaces", &rule.workspaces, errors);
    validate_workspace_selectors(pattern, "allowWorkspaces", &rule.allow_workspaces, errors);
}

fn validate_file_globs(
    pattern: &str,
    field: &str,
    static_field: &'static str,
    globs: &[String],
    errors: &mut Vec<String>,
) {
    for glob in globs {
        if glob.trim().is_empty() {
            errors.push(format!(
                "bannedDependencies['{pattern}'].{field}: glob must not be empty"
            ));
            continue;
        }
        if let Err(err) = compile_user_glob(glob, static_field) {
            errors.push(format!(
                "bannedDependencies['{pattern}'].{field}: invalid glob `{glob}`: {err}"
            ));
        }
    }
}

fn validate_workspace_selectors(
    pattern: &str,
    field: &str,
    selectors: &[String],
    errors: &mut Vec<String>,
) {
    for selector in selectors {
        let trimmed = selector.trim();
        if trimmed.is_empty() {
            errors.push(format!(
                "bannedDependencies['{pattern}'].{field}: selector must not be empty"
            ));
            continue;
        }
        if !trimmed.contains(['*', '?', '[', '{']) {
            continue;
        }
        let result = compile_path_glob(trimmed)
            .map_err(|err| err.to_string())
            .and_then(|glob| try_compile_matcher(&glob).map_err(|err| err.to_string()));
        if let Err(err) = result {
            errors.push(format!(
                "bannedDependencies['{pattern}'].{field}: invalid glob `{selector}`: {err}"
            ));
        }
    }
}

/// Canonicalize `bannedDependencies` inside a parsed config JSON value before
/// `extends` merging so cross-form overrides (`array` / `string` / `object`)
/// merge entry-by-entry and field-by-field instead of wiping parent entries.
///
/// # Errors
///
/// Returns an error string when an array-form `bannedDependencies` in one file
/// repeats the same package pattern.
/// Canonicalize `bannedDependencies` in a local config value, masking error
/// details for files outside the project root.
pub fn canonicalize_local_value(
    value: &mut serde_json::Value,
    path: &Path,
    inside: bool,
) -> Result<(), miette::Report> {
    canonicalize_banned_dependencies_value(value).map_err(|msg| {
        if inside {
            miette::miette!("invalid config at {}: {msg}", path.display())
        } else {
            super::parsing::extends_entry::outside_extends_error(path)
        }
    })
}

/// Canonicalize `bannedDependencies` in a remote config value.
pub fn canonicalize_remote_value(
    value: &mut serde_json::Value,
    display: &str,
) -> Result<(), miette::Report> {
    canonicalize_banned_dependencies_value(value)
        .map_err(|msg| miette::miette!("invalid remote config {display}: {msg}"))
}

/// Turn each list or text form of `bannedDependencies` in a config value into
/// the object form, so the `extends` merge combines the bans of all sources.
///
/// # Errors
///
/// Returns a message when the value has an invalid form.
pub fn canonicalize_banned_dependencies_value(value: &mut serde_json::Value) -> Result<(), String> {
    let Some(root) = value.as_object_mut() else {
        return Ok(());
    };
    let Some(slot) = root.get_mut("bannedDependencies") else {
        return Ok(());
    };
    match slot {
        serde_json::Value::Array(items) => {
            if !items.iter().all(serde_json::Value::is_string) {
                return Ok(());
            }
            let mut map = serde_json::Map::with_capacity(items.len());
            for item in items.iter() {
                let Some(pattern) = item.as_str() else {
                    continue;
                };
                if map
                    .insert(
                        pattern.to_owned(),
                        serde_json::Value::Object(serde_json::Map::new()),
                    )
                    .is_some()
                {
                    return Err(format!(
                        "duplicate entry '{pattern}' in `bannedDependencies`"
                    ));
                }
            }
            *slot = serde_json::Value::Object(map);
        }
        serde_json::Value::Object(map) => {
            for entry in map.values_mut() {
                if let serde_json::Value::String(reason) = entry {
                    let mut obj = serde_json::Map::new();
                    if !reason.is_empty() {
                        obj.insert(
                            "reason".to_owned(),
                            serde_json::Value::String(reason.clone()),
                        );
                    }
                    *entry = serde_json::Value::Object(obj);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Validate that `bannedDependencies.*.zones` references point at configured
/// boundary zones.
#[must_use]
pub fn validate_banned_dependency_zones(
    root: &Path,
    boundaries: &BoundaryConfig,
    banned: &BannedDependenciesConfig,
) -> Vec<String> {
    let any_zones = banned
        .entries
        .values()
        .any(|entry| !entry.to_rule().zones.is_empty());
    if !any_zones {
        return Vec::new();
    }
    let zone_names = crate::rule_pack::expanded_zone_names(boundaries.clone(), root);
    let configured_zones: FxHashSet<&str> = zone_names.iter().map(String::as_str).collect();
    let configured_list = crate::rule_pack::configured_zone_list(&configured_zones);

    let mut errors = Vec::new();
    for (pattern, entry) in &banned.entries {
        let rule = entry.to_rule();
        if rule.zones.is_empty() {
            continue;
        }
        if configured_zones.is_empty() {
            errors.push(format!(
                "bannedDependencies['{pattern}'].zones: requires configured boundary zones, but none are configured"
            ));
            continue;
        }
        let mut seen_unknown: FxHashSet<&str> = FxHashSet::default();
        for zone in &rule.zones {
            if !configured_zones.contains(zone.as_str()) && seen_unknown.insert(zone) {
                errors.push(format!(
                    "bannedDependencies['{pattern}'].zones: unknown zone '{zone}'; configured zones: {configured_list}"
                ));
            }
        }
    }
    errors
}

/// Specificity tier of a parsed banned-dependency pattern.
///
/// Higher specificity wins when multiple in-scope patterns match the same
/// dependency or import specifier, so a more specific entry (including one with
/// `severity: "off"`) overrides a broader wildcard or package ban.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BannedPatternSpecificity {
    /// Scope wildcard (`@legacy/*`).
    ScopeWildcard = 1,
    /// Exact package (`moment`, `@aws-sdk/client-s3`).
    ExactPackage = 2,
    /// Exact subpath (`lodash/fp`, `@org/ui/internal`).
    ExactSubpath = 3,
}

/// Parsed form of a `bannedDependencies` key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannedDependencyPattern {
    /// Scope wildcard (`@legacy/*`) storing `"@legacy/"`.
    ScopeWildcard(String),
    /// Exact package name (`moment`, `@aws-sdk/client-s3`).
    ExactPackage(String),
    /// Exact subpath prefix (`lodash/fp`, `@org/ui/internal`).
    ExactSubpath(String),
}

impl BannedDependencyPattern {
    /// Parse a validated `bannedDependencies` key into its matcher form.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        if let Some(scoped) = raw.strip_prefix('@') {
            if let Some((scope, rest)) = scoped.split_once('/') {
                if rest == "*" {
                    return Self::ScopeWildcard(format!("@{scope}/"));
                }
                if rest.contains('/') {
                    return Self::ExactSubpath(raw.to_owned());
                }
                return Self::ExactPackage(raw.to_owned());
            }
            return Self::ExactPackage(raw.to_owned());
        }
        if raw.contains('/') {
            Self::ExactSubpath(raw.to_owned())
        } else {
            Self::ExactPackage(raw.to_owned())
        }
    }

    /// Specificity tier used for overlap precedence.
    #[must_use]
    pub const fn specificity(&self) -> BannedPatternSpecificity {
        match self {
            Self::ScopeWildcard(_) => BannedPatternSpecificity::ScopeWildcard,
            Self::ExactPackage(_) => BannedPatternSpecificity::ExactPackage,
            Self::ExactSubpath(_) => BannedPatternSpecificity::ExactSubpath,
        }
    }

    /// Whether this pattern can match a `package.json` manifest dependency.
    #[must_use]
    pub const fn applies_to_manifest(&self) -> bool {
        !matches!(self, Self::ExactSubpath(_))
    }

    /// Whether this pattern matches a `package.json` package name.
    #[must_use]
    pub fn matches_manifest_package(&self, package_name: &str) -> bool {
        match self {
            Self::ScopeWildcard(prefix) => {
                package_name.starts_with(prefix) && package_name.len() > prefix.len()
            }
            Self::ExactPackage(pkg) => package_name == pkg,
            Self::ExactSubpath(_) => false,
        }
    }

    /// Whether this pattern matches a raw source import/require specifier.
    ///
    /// Normalizes Deno/Bun `npm:<pkg>[@ver][/subpath]` specifiers and Node
    /// `node:<builtin>` specifiers so protocol prefixes cannot bypass a ban.
    #[must_use]
    pub fn matches_source_specifier(&self, raw_specifier: &str) -> bool {
        let normalized = normalize_source_specifier(raw_specifier);
        match self {
            Self::ScopeWildcard(prefix) => {
                normalized.starts_with(prefix) && normalized.len() > prefix.len()
            }
            Self::ExactPackage(pkg) | Self::ExactSubpath(pkg) => {
                normalized == pkg.as_str()
                    || normalized
                        .strip_prefix(pkg.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        }
    }
}

/// Normalize a source specifier by stripping `npm:<pkg>[@ver]` or `node:`
/// prefixes while preserving any subpath.
fn normalize_source_specifier(raw: &str) -> Cow<'_, str> {
    if let Some(rest) = raw.strip_prefix("node:") {
        return Cow::Borrowed(rest);
    }
    let Some(rest) = raw.strip_prefix("npm:") else {
        return Cow::Borrowed(raw);
    };
    // `npm:@scope/pkg@1.2.3/sub` -> `@scope/pkg/sub`, `npm:moment@2/locale` -> `moment/locale`.
    if let Some(scoped) = rest.strip_prefix('@') {
        let Some((scope, after_scope)) = scoped.split_once('/') else {
            return Cow::Borrowed(rest);
        };
        let (pkg_part, subpath) = match after_scope.split_once('/') {
            Some((pkg, sub)) => (pkg, Some(sub)),
            None => (after_scope, None),
        };
        let pkg_name = pkg_part.split_once('@').map_or(pkg_part, |(name, _)| name);
        match subpath {
            Some(sub) => Cow::Owned(format!("@{scope}/{pkg_name}/{sub}")),
            None => Cow::Owned(format!("@{scope}/{pkg_name}")),
        }
    } else {
        let (pkg_part, subpath) = match rest.split_once('/') {
            Some((pkg, sub)) => (pkg, Some(sub)),
            None => (rest, None),
        };
        let pkg_name = pkg_part.split_once('@').map_or(pkg_part, |(name, _)| name);
        match subpath {
            Some(sub) => Cow::Owned(format!("{pkg_name}/{sub}")),
            None => Cow::Owned(pkg_name.to_owned()),
        }
    }
}

/// Compiled workspace selector matching either a workspace package name or a
/// normalized project-root-relative workspace path.
#[derive(Debug, Clone)]
enum CompiledWorkspaceSelector {
    Exact {
        raw: String,
        normalized_path: String,
    },
    Glob {
        raw: String,
        matcher: PathMatcher,
    },
}

impl CompiledWorkspaceSelector {
    fn compile(selector: &str) -> Option<Self> {
        let trimmed = selector.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.contains(['*', '?', '[', '{']) {
            let glob = compile_path_glob(trimmed).ok()?;
            let matcher = try_compile_matcher(&glob).ok()?;
            Some(Self::Glob {
                raw: trimmed.to_owned(),
                matcher,
            })
        } else {
            Some(Self::Exact {
                raw: trimmed.to_owned(),
                normalized_path: normalize_workspace_rel_path(trimmed),
            })
        }
    }

    fn raw(&self) -> &str {
        match self {
            Self::Exact { raw, .. } | Self::Glob { raw, .. } => raw,
        }
    }

    fn matches(&self, ws_name: Option<&str>, ws_rel_root: &str) -> bool {
        match self {
            Self::Exact {
                raw,
                normalized_path,
            } => ws_rel_root == normalized_path || ws_name == Some(raw.as_str()),
            Self::Glob { matcher, .. } => {
                matcher.is_match(ws_rel_root) || ws_name.is_some_and(|name| matcher.is_match(name))
            }
        }
    }
}

fn normalize_workspace_rel_path(path: &str) -> String {
    let replaced = path.trim().replace('\\', "/");
    let stripped = replaced.trim_start_matches("./").trim_end_matches('/');
    if stripped.is_empty() {
        ".".to_owned()
    } else {
        stripped.to_owned()
    }
}

/// Workspace ownership index for `bannedDependencies` scope evaluation.
#[derive(Debug, Clone)]
pub struct BannedDependencyWorkspaceIndex {
    root_name: Option<String>,
    workspaces: Vec<WorkspaceEntry>,
    owners: WorkspaceOwners,
}

#[derive(Debug, Clone)]
struct WorkspaceEntry {
    root: PathBuf,
    rel_root: String,
    name: Option<String>,
}

impl BannedDependencyWorkspaceIndex {
    /// Build a deepest-workspace ownership index from discovered workspaces.
    #[must_use]
    pub fn new(root: &Path, root_name: Option<String>, workspaces: &[WorkspaceInfo]) -> Self {
        let entries: Vec<WorkspaceEntry> = workspaces
            .iter()
            .filter_map(|ws| {
                let rel = ws
                    .root
                    .strip_prefix(root)
                    .ok()
                    .map(|p| normalize_workspace_rel_path(&p.to_string_lossy()))?;
                if rel == "." {
                    return None;
                }
                Some(WorkspaceEntry {
                    root: ws.root.clone(),
                    rel_root: rel,
                    name: (!ws.name.is_empty()).then(|| ws.name.clone()),
                })
            })
            .collect();
        let owners = WorkspaceOwners::from_roots(entries.iter().map(|entry| entry.root.as_path()));
        Self {
            root_name,
            workspaces: entries,
            owners,
        }
    }

    /// Resolve the deepest owning workspace's `(package_name, rel_root)` for
    /// `abs_path`. Paths outside child workspaces belong to root (`"."`).
    #[must_use]
    pub fn owner_of(&self, abs_path: &Path) -> (Option<&str>, &str) {
        if let Some(index) = self.owners.owner_of(abs_path)
            && let Some(entry) = self.workspaces.get(index)
        {
            return (entry.name.as_deref(), entry.rel_root.as_str());
        }
        (self.root_name.as_deref(), ".")
    }

    /// Whether `rel_path` (project-root-relative, forward slashes) is the root
    /// `package.json` or a discovered workspace's `package.json`.
    #[must_use]
    pub fn is_checked_manifest(&self, rel_path: &str) -> bool {
        if rel_path == "package.json" {
            return true;
        }
        rel_path
            .strip_suffix("/package.json")
            .is_some_and(|dir| self.workspaces.iter().any(|ws| ws.rel_root.as_str() == dir))
    }

    fn selector_matches_any(&self, selector: &CompiledWorkspaceSelector) -> bool {
        if selector.matches(self.root_name.as_deref(), ".") {
            return true;
        }
        self.workspaces
            .iter()
            .any(|ws| selector.matches(ws.name.as_deref(), ws.rel_root.as_str()))
    }
}

/// One compiled `bannedDependencies` rule ready for evaluation across analysis
/// and `fallow guard`.
#[derive(Debug, Clone)]
pub struct CompiledBannedDependencyRule {
    /// Raw configured key (also used as `PolicyViolation.rule_id`).
    pub key: String,
    /// Parsed package or subpath matcher.
    pub pattern: BannedDependencyPattern,
    /// Materialized rule options.
    pub rule: BannedDependencyRule,
    /// Pre-formatted remediation message.
    pub message: Option<String>,
    files: Vec<PathMatcher>,
    exclude: Vec<PathMatcher>,
    zones: FxHashSet<String>,
    workspaces: Vec<CompiledWorkspaceSelector>,
    allow_workspaces: Vec<CompiledWorkspaceSelector>,
    sections: FxHashSet<BannedDependencySection>,
}

impl CompiledBannedDependencyRule {
    /// Whether this rule's path, zone, and workspace scopes apply to a target.
    #[must_use]
    pub fn scope_applies(
        &self,
        relative_path: &str,
        zone: Option<&str>,
        owner_name: Option<&str>,
        owner_rel_root: &str,
    ) -> bool {
        let files_ok =
            self.files.is_empty() || self.files.iter().any(|m| m.is_match(relative_path));
        if !files_ok || self.exclude.iter().any(|m| m.is_match(relative_path)) {
            return false;
        }
        if !self.zones.is_empty() && !zone.is_some_and(|z| self.zones.contains(z)) {
            return false;
        }
        if !self.workspaces.is_empty()
            && !self
                .workspaces
                .iter()
                .any(|sel| sel.matches(owner_name, owner_rel_root))
        {
            return false;
        }
        if self
            .allow_workspaces
            .iter()
            .any(|sel| sel.matches(owner_name, owner_rel_root))
        {
            return false;
        }
        true
    }

    /// Whether this rule checks the given `package.json` dependency section.
    #[must_use]
    pub fn checks_section(&self, section: BannedDependencySection) -> bool {
        self.sections.is_empty() || self.sections.contains(&section)
    }

    /// Resolve effective severity for this rule at `abs_path`.
    ///
    /// Top-level or per-file override `policy-violation: "off"` disables the
    /// rule. An explicit entry `severity` wins next. Otherwise, a per-file
    /// override for `policy-violation` applies, falling back to `Error`.
    #[must_use]
    pub fn effective_severity(&self, config: &ResolvedConfig, abs_path: &Path) -> Severity {
        if config.resolve_rules_for_path(abs_path).policy_violation == Severity::Off {
            return Severity::Off;
        }
        if let Some(severity) = self.rule.severity {
            return severity;
        }
        config
            .override_severity_for_path(abs_path, |rules| rules.policy_violation)
            .unwrap_or_else(|| self.rule.severity_or_default())
    }
}

/// Compiled set of `bannedDependencies` rules with shared precedence and
/// scope resolution.
#[derive(Debug, Default, Clone)]
pub struct CompiledBannedDependencies {
    rules: Vec<CompiledBannedDependencyRule>,
}

impl CompiledBannedDependencies {
    /// Compile every entry from `config.banned_dependencies` (including
    /// `severity: "off"` entries so more-specific exceptions override broader
    /// `@scope/*` rules).
    #[must_use]
    pub fn compile(config: &BannedDependenciesConfig) -> Self {
        let rules = config
            .entries
            .iter()
            .map(|(key, entry)| {
                let rule = entry.to_rule().into_owned();
                let message = rule.formatted_message();
                let files = compile_globs(&rule.files);
                let exclude = compile_globs(&rule.exclude);
                let zones = rule.zones.iter().cloned().collect();
                let workspaces = rule
                    .workspaces
                    .iter()
                    .filter_map(|sel| CompiledWorkspaceSelector::compile(sel))
                    .collect();
                let allow_workspaces = rule
                    .allow_workspaces
                    .iter()
                    .filter_map(|sel| CompiledWorkspaceSelector::compile(sel))
                    .collect();
                let sections = rule.sections.iter().copied().collect();
                CompiledBannedDependencyRule {
                    key: key.clone(),
                    pattern: BannedDependencyPattern::parse(key),
                    rule,
                    message,
                    files,
                    exclude,
                    zones,
                    workspaces,
                    allow_workspaces,
                    sections,
                }
            })
            .collect();
        Self { rules }
    }

    /// Whether no rules are compiled.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// All compiled rules in deterministic key order.
    #[must_use]
    pub fn rules(&self) -> &[CompiledBannedDependencyRule] {
        &self.rules
    }

    /// Warn about any `workspaces` or `allowWorkspaces` selector that matches
    /// neither root nor any discovered workspace.
    pub fn warn_unmatched_workspace_selectors(&self, index: &BannedDependencyWorkspaceIndex) {
        for rule in &self.rules {
            for (field, selectors) in [
                ("workspaces", &rule.workspaces),
                ("allowWorkspaces", &rule.allow_workspaces),
            ] {
                for sel in selectors {
                    if !index.selector_matches_any(sel) {
                        tracing::warn!(
                            "bannedDependencies['{}'].{}: selector '{}' matched no workspace",
                            rule.key,
                            field,
                            sel.raw()
                        );
                    }
                }
            }
        }
    }

    /// Return the winning in-scope rule for a `package.json` dependency, or
    /// `None` if no rule matches or the most-specific matching rule resolves to
    /// `Severity::Off`.
    #[must_use]
    pub fn match_manifest_dependency<'a>(
        &'a self,
        package_name: &str,
        section: BannedDependencySection,
        in_scope: &[usize],
        config: &ResolvedConfig,
        manifest_path: &Path,
    ) -> Option<(&'a CompiledBannedDependencyRule, Severity)> {
        let winning = in_scope
            .iter()
            .filter_map(|&index| self.rules.get(index))
            .filter(|rule| {
                rule.checks_section(section) && rule.pattern.matches_manifest_package(package_name)
            })
            .max_by(|a, b| {
                a.pattern
                    .specificity()
                    .cmp(&b.pattern.specificity())
                    .then_with(|| a.key.len().cmp(&b.key.len()))
                    .then_with(|| b.key.cmp(&a.key))
            })?;
        let severity = winning.effective_severity(config, manifest_path);
        (severity != Severity::Off).then_some((winning, severity))
    }

    /// Return the winning in-scope rule for a source import/require specifier,
    /// or `None` if no rule matches, if `is_type_only` is ignored by the winning
    /// rule, or if the winning rule resolves to `Severity::Off`.
    #[must_use]
    pub fn match_source_specifier<'a>(
        &'a self,
        raw_specifier: &str,
        is_type_only: bool,
        in_scope: &[usize],
        config: &ResolvedConfig,
        source_path: &Path,
    ) -> Option<(&'a CompiledBannedDependencyRule, Severity)> {
        let winning = in_scope
            .iter()
            .filter_map(|&index| self.rules.get(index))
            .filter(|rule| rule.pattern.matches_source_specifier(raw_specifier))
            .max_by(|a, b| {
                a.pattern
                    .specificity()
                    .cmp(&b.pattern.specificity())
                    .then_with(|| a.key.len().cmp(&b.key.len()))
                    .then_with(|| b.key.cmp(&a.key))
            })?;
        if winning.rule.ignore_type_only && is_type_only {
            return None;
        }
        let severity = winning.effective_severity(config, source_path);
        (severity != Severity::Off).then_some((winning, severity))
    }

    /// Indices of all rules whose path, zone, and workspace scopes apply to a
    /// target path.
    #[must_use]
    pub fn rules_in_scope(
        &self,
        relative_path: &str,
        zone: Option<&str>,
        owner_name: Option<&str>,
        owner_rel_root: &str,
    ) -> Vec<usize> {
        self.rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.scope_applies(relative_path, zone, owner_name, owner_rel_root))
            .map(|(index, _)| index)
            .collect()
    }
}

fn compile_globs(patterns: &[String]) -> Vec<PathMatcher> {
    patterns
        .iter()
        .filter_map(|pattern| compile_path_glob(pattern).ok())
        .filter_map(|glob| try_compile_matcher(&glob).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_array_and_map_forms() {
        let array: BannedDependenciesConfig =
            serde_json::from_str(r#"["moment", "@legacy/*"]"#).unwrap();
        assert_eq!(array.len(), 2);
        assert!(array.contains("moment"));
        assert!(array.contains("@legacy/*"));

        let map: BannedDependenciesConfig = serde_json::from_str(
            r#"{
                "moment": "Use date-fns.",
                "lodash": {
                    "reason": "Too large",
                    "replacement": "lodash-es",
                    "severity": "warn",
                    "workspaces": ["@acme/web"],
                    "allowWorkspaces": ["@acme/legacy"],
                    "sections": ["dependencies"],
                    "ignoreTypeOnly": true
                }
            }"#,
        )
        .unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.entries["moment"]
                .to_rule()
                .formatted_message()
                .as_deref(),
            Some("Use date-fns.")
        );
        assert_eq!(
            map.entries["lodash"]
                .to_rule()
                .formatted_message()
                .as_deref(),
            Some("Too large. Use `lodash-es` instead.")
        );
        assert_eq!(map.replacement_for("lodash"), Some("lodash-es"));
    }

    #[test]
    fn rejects_unknown_field_with_exact_name() {
        let err = serde_json::from_str::<BannedDependenciesConfig>(
            r#"{"moment": {"reason": "old", "typoField": true}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("typoField"), "expected field name in: {err}");
    }

    #[test]
    fn rejects_duplicate_array_entries() {
        let err = serde_json::from_str::<BannedDependenciesConfig>(r#"["moment", "moment"]"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
    }

    #[test]
    fn pattern_matching_handles_subpaths_scopes_npm_and_node_prefixes() {
        let moment = BannedDependencyPattern::parse("moment");
        assert!(moment.matches_manifest_package("moment"));
        assert!(!moment.matches_manifest_package("moment-timezone"));
        assert!(moment.matches_source_specifier("moment"));
        assert!(moment.matches_source_specifier("moment/locale/nl"));
        assert!(moment.matches_source_specifier("npm:moment@2.30.1"));
        assert!(moment.matches_source_specifier("npm:moment@2.30.1/locale/nl"));
        assert!(!moment.matches_source_specifier("moment-timezone"));

        let scoped = BannedDependencyPattern::parse("@aws-sdk/client-s3");
        assert!(scoped.matches_manifest_package("@aws-sdk/client-s3"));
        assert!(scoped.matches_source_specifier("@aws-sdk/client-s3"));
        assert!(scoped.matches_source_specifier("@aws-sdk/client-s3/dist"));
        assert!(scoped.matches_source_specifier("npm:@aws-sdk/client-s3@3.0.0/dist"));
        assert!(!scoped.matches_source_specifier("@aws-sdk/client-s3-extra"));

        let wildcard = BannedDependencyPattern::parse("@legacy/*");
        assert!(wildcard.matches_manifest_package("@legacy/foo"));
        assert!(wildcard.matches_source_specifier("@legacy/foo/bar"));
        assert!(!wildcard.matches_manifest_package("@legacy-other/foo"));

        let subpath = BannedDependencyPattern::parse("lodash/fp");
        assert!(!subpath.applies_to_manifest());
        assert!(!subpath.matches_manifest_package("lodash"));
        assert!(subpath.matches_source_specifier("lodash/fp"));
        assert!(subpath.matches_source_specifier("lodash/fp/map"));
        assert!(!subpath.matches_source_specifier("lodash"));

        let builtin = BannedDependencyPattern::parse("child_process");
        assert!(builtin.matches_source_specifier("node:child_process"));
        assert!(builtin.matches_source_specifier("child_process"));
    }

    #[test]
    fn canonicalize_value_normalizes_array_and_string_shorthand() {
        let mut val = serde_json::json!({
            "bannedDependencies": ["moment", "@legacy/*"]
        });
        canonicalize_banned_dependencies_value(&mut val).unwrap();
        assert_eq!(
            val,
            serde_json::json!({
                "bannedDependencies": {
                    "moment": {},
                    "@legacy/*": {}
                }
            })
        );

        let mut map_val = serde_json::json!({
            "bannedDependencies": {
                "moment": "Use date-fns.",
                "left-pad": ""
            }
        });
        canonicalize_banned_dependencies_value(&mut map_val).unwrap();
        assert_eq!(
            map_val,
            serde_json::json!({
                "bannedDependencies": {
                    "moment": { "reason": "Use date-fns." },
                    "left-pad": {}
                }
            })
        );
    }

    #[test]
    fn formatted_message_avoids_double_punctuation() {
        let with_dot = BannedDependencyRule {
            reason: Some("Too big.".to_owned()),
            replacement: Some("date-fns".to_owned()),
            ..BannedDependencyRule::default()
        };
        assert_eq!(
            with_dot.formatted_message().as_deref(),
            Some("Too big. Use `date-fns` instead.")
        );

        let without_dot = BannedDependencyRule {
            reason: Some("Too big".to_owned()),
            replacement: Some("date-fns".to_owned()),
            ..BannedDependencyRule::default()
        };
        assert_eq!(
            without_dot.formatted_message().as_deref(),
            Some("Too big. Use `date-fns` instead.")
        );

        let replacement_only = BannedDependencyRule {
            replacement: Some("date-fns".to_owned()),
            ..BannedDependencyRule::default()
        };
        assert_eq!(
            replacement_only.formatted_message().as_deref(),
            Some("Use `date-fns` instead.")
        );
    }

    #[test]
    fn nested_subpath_precedence_prefers_deeper_subpath() {
        let banned: BannedDependenciesConfig = serde_json::from_str(
            r#"{
                "pkg/api": { "severity": "off" },
                "pkg/api/private": { "severity": "error", "reason": "Private API." },
                "lodash/fp": "Avoid fp",
                "lodash/fp/map": { "severity": "off" }
            }"#,
        )
        .unwrap();
        let compiled = CompiledBannedDependencies::compile(&banned);
        let resolved = crate::FallowConfig::default().resolve(
            PathBuf::from("/proj"),
            crate::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let in_scope: Vec<usize> = (0..compiled.rules().len()).collect();
        let source_path = Path::new("/proj/src/index.ts");

        // Deeper `pkg/api/private` (error) beats shallower `pkg/api` (off).
        let (winning, sev) = compiled
            .match_source_specifier("pkg/api/private", false, &in_scope, &resolved, source_path)
            .expect("deeper subpath ban must win over shallower off rule");
        assert_eq!(winning.key, "pkg/api/private");
        assert_eq!(sev, Severity::Error);

        // Deeper `lodash/fp/map` (off) exempts under shallower `lodash/fp` (error).
        assert!(
            compiled
                .match_source_specifier("lodash/fp/map", false, &in_scope, &resolved, source_path)
                .is_none()
        );
    }
}
