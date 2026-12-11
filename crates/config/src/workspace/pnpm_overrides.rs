//! Parser for the `overrides:` section of `pnpm-workspace.yaml` and the
//! `pnpm.overrides` section of a root `package.json`.
//!
//! pnpm supports forcing transitive dependency versions through two equivalent
//! locations:
//!
//! ```yaml
//! # pnpm-workspace.yaml (pnpm 9+, canonical)
//! overrides:
//!   axios: ^1.6.0
//!   "@types/react@<18": "18.0.0"
//!   "react>react-dom": ^17
//! ```
//!
//! ```yaml
//! # pnpm-workspace.yaml (pnpm 12.24.0+, grouped form)
//! overrides:
//!   rules:
//!     axios: ^1.6.0
//!   unused: warn
//! ```
//!
//! In the grouped form, the entries are in `overrides.rules` and `unused` is
//! a setting. pnpm uses this form only when `rules` holds a mapping.
//!
//! ```json
//! // package.json (legacy form, still supported)
//! { "pnpm": { "overrides": { "axios": "^1.6.0" } } }
//! ```
//!
//! For the unused-dependency-override and misconfigured-dependency-override
//! detectors we need both the structured map of entries and the 1-based line
//! number of each entry in the source so findings can point users to the exact
//! line. The `pnpm_workspace` module parses the YAML form and gives the line
//! of each key. The `package.json` form uses a line scan.
//!
//! The detector treats the following key shapes as valid pnpm syntax:
//! - `axios` (bare package)
//! - `@scope/pkg` (scoped package)
//! - `axios@>=1.0.0` (version selector on the overridden package)
//! - `react>react-dom` (parent matcher; override `react-dom` only inside `react`'s subtree)
//! - `react@1>zoo` (parent matcher with version selector on the parent)
//! - `@scope/parent>@scope/child` (scoped packages on both sides)
//! - `canvg:optional`, `foo@^1:prod`, `react>react-dom:peer` (pnpm 12: a
//!   `:prod`, `:optional` or `:peer` suffix restricts the target to one
//!   dependency group; a suffix on the parent is invalid)
//! - `@babel/*`, `@mui/*>react` (pnpm 12: a `*` wildcard in a name)
//!
//! pnpm rejects a key with more than one parent, a range that contains `:`,
//! and a name that npm does not accept for an old package. Such a key does
//! not parse here either.
//!
//! Special values that are valid pnpm syntax and must NOT be flagged as
//! misconfigured: `-` (removal), `$ref` (self-reference to a workspace dep),
//! `npm:alias@^1` (npm-protocol alias).

use std::path::Path;

use super::pnpm_workspace::{KeyLocation, PnpmWorkspaceDoc};

/// Where an override entry was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverrideSource {
    /// Top-level `overrides:` in `pnpm-workspace.yaml`.
    PnpmWorkspaceYaml,
    /// `pnpm.overrides` in a root `package.json`.
    PnpmPackageJson,
}

/// Structured override data extracted from one source.
#[derive(Debug, Clone, Default)]
pub struct PnpmOverrideData {
    /// Entries declared in source order.
    pub entries: Vec<PnpmOverrideEntry>,
}

/// A single override entry.
#[derive(Debug, Clone)]
pub struct PnpmOverrideEntry {
    /// The full original key as written in the source (e.g.
    /// `"react>react-dom"`, `"@types/react@<18"`). Preserved for round-trip
    /// reporting so agents see the unmodified spelling.
    pub raw_key: String,
    /// Parsed structure of the key. `None` when the key cannot be parsed into
    /// a pnpm-recognised shape; in that case the entry is reported as
    /// misconfigured rather than checked for usage.
    pub parsed_key: Option<ParsedOverrideKey>,
    /// The right-hand side of the entry (the version pnpm should force).
    /// `None` when the value is missing or unparsable.
    pub raw_value: Option<String>,
    /// 1-based line of the key, for reports. It is 1 when the position is
    /// not known.
    pub line: u32,
    /// Where the key of the entry is in the source. A fix can edit the
    /// entry by line only when this is [`KeyLocation::Block`].
    pub location: KeyLocation,
}

/// Parsed structure of an override key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedOverrideKey {
    /// Optional parent package (left side of `>`). `None` for bare-target keys.
    pub parent_package: Option<String>,
    /// Optional version selector on the parent (e.g. `react@1>zoo` has
    /// `parent_version_selector = Some("1")`).
    pub parent_version_selector: Option<String>,
    /// The target package name (the entry pnpm rewrites).
    pub target_package: String,
    /// Optional version selector on the target (e.g. `@types/react@<18` has
    /// `target_version_selector = Some("<18")`).
    pub target_version_selector: Option<String>,
    /// The dependency group that a pnpm 12 `:prod`, `:optional` or `:peer`
    /// suffix restricts the target to. `None` for an untyped key.
    pub target_dependency_group: Option<OverrideDependencyGroup>,
}

/// The dependency group of a pnpm 12 override pseudo-selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideDependencyGroup {
    /// `:prod`, the `dependencies` map.
    Prod,
    /// `:optional`, the `optionalDependencies` map.
    Optional,
    /// `:peer`, the `peerDependencies` map.
    Peer,
}

const DEPENDENCY_GROUP_SUFFIXES: [(&str, OverrideDependencyGroup); 3] = [
    (":prod", OverrideDependencyGroup::Prod),
    (":optional", OverrideDependencyGroup::Optional),
    (":peer", OverrideDependencyGroup::Peer),
];

/// Split a trailing dependency-group pseudo-selector off a selector segment.
/// pnpm keeps the suffix when the rest is empty or ends with `@`, because
/// the text after `@` is a version range.
fn strip_dependency_group(segment: &str) -> (&str, Option<OverrideDependencyGroup>) {
    DEPENDENCY_GROUP_SUFFIXES
        .iter()
        .find_map(|(suffix, group)| {
            segment
                .strip_suffix(suffix)
                .filter(|rest| !rest.is_empty() && !rest.ends_with('@'))
                .map(|rest| (rest, Some(*group)))
        })
        .unwrap_or((segment, None))
}

/// Parse the `overrides:` section of `pnpm-workspace.yaml`. Returns an empty
/// `PnpmOverrideData` when the file has no overrides or when the section is
/// present but empty. Malformed YAML is an `Err` carrying the parse error text
/// so callers can surface a workspace diagnostic instead of silently dropping
/// every entry.
pub fn parse_pnpm_workspace_overrides(source: &str) -> Result<PnpmOverrideData, String> {
    PnpmWorkspaceDoc::parse(source)
        .map(PnpmWorkspaceDoc::into_overrides)
        .map_err(|error| error.to_string())
}

/// Parse the `pnpm.overrides` section of a root `package.json`. Returns an
/// empty `PnpmOverrideData` when the file has no overrides, when the JSON is
/// malformed, or when the section is present but empty.
#[must_use]
pub fn parse_pnpm_package_json_overrides(source: &str) -> PnpmOverrideData {
    let value: serde_json::Value = match serde_json::from_str(source) {
        Ok(v) => v,
        Err(_) => return PnpmOverrideData::default(),
    };
    let Some(overrides) = value.get("pnpm").and_then(|p| p.get("overrides")) else {
        return PnpmOverrideData::default();
    };
    let Some(overrides_obj) = overrides.as_object() else {
        return PnpmOverrideData::default();
    };

    let line_index = build_package_json_line_index(source);
    let entries = overrides_obj
        .iter()
        .filter_map(|(raw_key, v)| {
            let raw_value = match v {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Null => None,
                other => Some(other.to_string()),
            };
            let line = line_index.line_for(raw_key)?;
            let parsed_key = parse_override_key(raw_key);
            Some(PnpmOverrideEntry {
                raw_key: raw_key.clone(),
                parsed_key,
                raw_value,
                line,
                location: KeyLocation::Unknown,
            })
        })
        .collect();

    PnpmOverrideData { entries }
}

/// Parse an override key into `parent`, `target`, and optional version
/// selectors. Returns `None` for a key that pnpm rejects: an empty part,
/// more than one parent, a dependency-group suffix on the parent, a range
/// with `:`, or an invalid package name.
#[must_use]
pub fn parse_override_key(key: &str) -> Option<ParsedOverrideKey> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.starts_with('>') {
        return None;
    }

    let (parent_part, target_part) = match parent_delimiter(trimmed) {
        Some(idx) => (Some(trimmed[..idx].trim()), trimmed[idx + 1..].trim()),
        None => (None, trimmed),
    };
    if parent_delimiter(target_part).is_some() {
        return None;
    }

    let (target_part, target_dependency_group) = strip_dependency_group(target_part);
    let (target_package, target_version_selector) = split_selector_segment(target_part)?;

    let (parent_package, parent_version_selector) = match parent_part {
        Some(parent) => {
            if strip_dependency_group(parent).1.is_some() {
                return None;
            }
            let (pkg, selector) = split_selector_segment(parent)?;
            (Some(pkg), selector)
        }
        None => (None, None),
    };

    Some(ParsedOverrideKey {
        parent_package,
        parent_version_selector,
        target_package,
        target_version_selector,
        target_dependency_group,
    })
}

/// The index of the `>` that separates the parent from the target: the
/// first `>` after a byte that is not ` `, `|` or `@`. A `>` after one of
/// these bytes belongs to a version range, as in `parent@>=1>child`.
fn parent_delimiter(selector: &str) -> Option<usize> {
    let bytes = selector.as_bytes();
    (1..bytes.len())
        .find(|&index| bytes[index] == b'>' && !matches!(bytes[index - 1], b' ' | b'|' | b'@'))
}

/// Split one side of an override key and check it as pnpm does: the
/// package name must be valid and the range must not contain `:`.
fn split_selector_segment(segment: &str) -> Option<(String, Option<String>)> {
    let (package, selector) = split_pkg_and_selector(segment)?;
    if !is_valid_override_package_name(&package)
        || selector.as_deref().is_some_and(|range| range.contains(':'))
    {
        return None;
    }
    Some((package, selector))
}

/// Whether npm accepts `name` for an old package, which is the check pnpm
/// applies to the names of an override key. A `*` is valid, so pnpm 12 can
/// read it as a wildcard.
fn is_valid_override_package_name(name: &str) -> bool {
    let url_friendly = |part: &str| {
        part.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
                )
        })
    };
    if name.starts_with(['.', '-', '_'])
        || name.eq_ignore_ascii_case("node_modules")
        || name.eq_ignore_ascii_case("favicon.ico")
    {
        return false;
    }
    if url_friendly(name) {
        return true;
    }
    name.strip_prefix('@')
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(scope, package)| {
            !scope.is_empty()
                && !package.is_empty()
                && !package.starts_with('.')
                && url_friendly(scope)
                && url_friendly(package)
        })
}

/// Split a `pkg@selector` segment into `(package_name, Option<selector>)`.
/// Handles scoped packages (`@scope/name@<2`) by skipping the leading `@`.
/// Returns `None` when the package name is empty.
pub fn split_pkg_and_selector(segment: &str) -> Option<(String, Option<String>)> {
    let trimmed = segment.trim();
    if trimmed.is_empty() {
        return None;
    }

    let bytes = trimmed.as_bytes();
    let scoped = bytes.first().copied() == Some(b'@');
    let start = usize::from(scoped);
    let at_pos = trimmed[start..].find('@').map(|i| i + start);

    let (pkg, selector) = match at_pos {
        Some(pos) => (
            trimmed[..pos].to_string(),
            Some(trimmed[pos + 1..].to_string()),
        ),
        None => (trimmed.to_string(), None),
    };

    if pkg.is_empty() {
        return None;
    }
    Some((pkg, selector))
}

/// Check whether `value` is a valid pnpm override right-hand side, even if it
/// is not a semver range. Returns `false` when the value is empty, contains a
/// raw newline, or is otherwise garbage.
#[must_use]
pub fn is_valid_override_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains('\n') {
        return false;
    }
    true
}

/// Convenience: is this entry effectively a misconfiguration the user should
/// see as an error?
#[must_use]
pub fn override_misconfig_reason(entry: &PnpmOverrideEntry) -> Option<MisconfigReason> {
    if entry.parsed_key.is_none() {
        return Some(MisconfigReason::UnparsableKey);
    }
    match &entry.raw_value {
        None => Some(MisconfigReason::EmptyValue),
        Some(v) if !is_valid_override_value(v) => Some(MisconfigReason::EmptyValue),
        _ => None,
    }
}

/// Why an override entry is misconfigured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MisconfigReason {
    /// The override key cannot be parsed into a recognised pnpm shape.
    UnparsableKey,
    /// The override value is missing or empty.
    EmptyValue,
}

impl MisconfigReason {
    /// Human-readable description.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::UnparsableKey => "override key cannot be parsed",
            Self::EmptyValue => "override value is missing or empty",
        }
    }
}

struct YamlLineIndex {
    entries: Vec<(String, u32)>,
}

impl YamlLineIndex {
    fn line_for(&self, key: &str) -> Option<u32> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, line)| *line)
    }
}

/// Walk a raw `package.json` source string to map each `pnpm.overrides` entry
/// key to its 1-based line number. The scan tracks brace depth so nested
/// objects under unrelated keys (e.g., `dependenciesMeta`) cannot be misread
/// as override entries.
/// Char-by-char brace-depth scanner state for the `pnpm.overrides` line index.
#[derive(Default)]
struct OverridesJsonScan {
    entries: Vec<(String, u32)>,
    depth: i32,
    pnpm_depth: Option<i32>,
    in_overrides_depth: Option<i32>,
    in_string: bool,
    escape: bool,
    last_key: Option<String>,
    key_buf: String,
    collecting_key: bool,
}

impl OverridesJsonScan {
    /// Handle one character while inside a quoted string, buffering key text and
    /// closing the string on an unescaped quote.
    fn consume_in_string_char(&mut self, ch: char) {
        if self.escape {
            if self.collecting_key {
                self.key_buf.push(ch);
            }
            self.escape = false;
            return;
        }
        if ch == '\\' {
            self.escape = true;
            if self.collecting_key {
                self.key_buf.push(ch);
            }
            return;
        }
        if ch == '"' {
            self.in_string = false;
            if self.collecting_key {
                self.last_key = Some(std::mem::take(&mut self.key_buf));
                self.collecting_key = false;
            }
            return;
        }
        if self.collecting_key {
            self.key_buf.push(ch);
        }
    }

    /// Handle one structural character outside any string: brace depth, the
    /// `pnpm`/`overrides` section transitions, and entry recording on `:`.
    fn consume_structural_char(&mut self, ch: char, current_line: u32) {
        match ch {
            '"' => {
                self.in_string = true;
                self.collecting_key = true;
                self.key_buf.clear();
            }
            '{' => self.depth += 1,
            '}' => {
                if Some(self.depth) == self.in_overrides_depth {
                    self.in_overrides_depth = None;
                }
                if Some(self.depth) == self.pnpm_depth {
                    self.pnpm_depth = None;
                }
                self.depth -= 1;
            }
            ':' => self.record_key_after_colon(current_line),
            ',' => {
                self.last_key = None;
            }
            _ => {}
        }
    }

    /// On a `:`, enter the `pnpm` or `overrides` section, or record an override
    /// entry when the depth places the key inside `pnpm.overrides`.
    fn record_key_after_colon(&mut self, current_line: u32) {
        let Some(key) = self.last_key.take() else {
            return;
        };
        if self.pnpm_depth.is_none() && self.depth == 1 && key == "pnpm" {
            self.pnpm_depth = Some(self.depth);
        } else if self.in_overrides_depth.is_none()
            && self.pnpm_depth.is_some()
            && self.depth == self.pnpm_depth.unwrap_or(0) + 1
            && key == "overrides"
        {
            self.in_overrides_depth = Some(self.depth);
        } else if let Some(d) = self.in_overrides_depth
            && self.depth == d + 1
        {
            self.entries.push((key, current_line));
        }
    }
}

fn build_package_json_line_index(source: &str) -> YamlLineIndex {
    let mut scan = OverridesJsonScan::default();
    let mut current_line = 1u32;

    for ch in source.chars() {
        if ch == '\n' {
            current_line += 1;
        }

        if scan.in_string {
            scan.consume_in_string_char(ch);
        } else {
            scan.consume_structural_char(ch, current_line);
        }
    }

    YamlLineIndex {
        entries: scan.entries,
    }
}

/// Source-name string for diagnostics.
#[must_use]
pub fn override_source_label(source: OverrideSource, path: &Path) -> String {
    match source {
        OverrideSource::PnpmWorkspaceYaml => "pnpm-workspace.yaml".to_string(),
        OverrideSource::PnpmPackageJson => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scoped_target() {
        let parsed = parse_override_key("@types/react").unwrap();
        assert_eq!(parsed.target_package, "@types/react");
        assert!(parsed.target_version_selector.is_none());
    }

    #[test]
    fn parse_target_with_greater_than_version_selector() {
        let parsed = parse_override_key("a>b@>=1").unwrap();
        assert_eq!(parsed.parent_package.as_deref(), Some("a"));
        assert_eq!(parsed.target_package, "b");
        assert_eq!(parsed.target_version_selector.as_deref(), Some(">=1"));
    }

    #[test]
    fn parse_parent_chain() {
        let parsed = parse_override_key("react>react-dom").unwrap();
        assert_eq!(parsed.parent_package.as_deref(), Some("react"));
        assert_eq!(parsed.target_package, "react-dom");
    }

    #[test]
    fn parse_parent_chain_with_selectors() {
        let parsed = parse_override_key("react@1>zoo").unwrap();
        assert_eq!(parsed.parent_package.as_deref(), Some("react"));
        assert_eq!(parsed.parent_version_selector.as_deref(), Some("1"));
        assert_eq!(parsed.target_package, "zoo");
    }

    #[test]
    fn parse_scoped_parent_and_target() {
        let parsed = parse_override_key("@react-spring/web>@react-spring/core").unwrap();
        assert_eq!(parsed.parent_package.as_deref(), Some("@react-spring/web"));
        assert_eq!(parsed.target_package, "@react-spring/core");
    }

    #[test]
    fn parse_empty_returns_none() {
        assert!(parse_override_key("").is_none());
        assert!(parse_override_key("   ").is_none());
    }

    #[test]
    fn parse_dangling_separator_returns_none() {
        assert!(parse_override_key("react>").is_none());
        assert!(parse_override_key(">react-dom").is_none());
    }

    #[test]
    fn is_valid_override_value_accepts_pnpm_idioms() {
        assert!(is_valid_override_value("^1.6.0"));
        assert!(is_valid_override_value("-"));
        assert!(is_valid_override_value("$foo"));
        assert!(is_valid_override_value("npm:@scope/alias@^1.0.0"));
        assert!(is_valid_override_value("workspace:*"));
    }

    #[test]
    fn is_valid_override_value_rejects_empty_and_newline() {
        assert!(!is_valid_override_value(""));
        assert!(!is_valid_override_value("   "));
        assert!(!is_valid_override_value("^1\n^2"));
    }

    /// pnpm reads an override value as a string. A collection is a
    /// misconfiguration, as in npm `overrides` and bun `resolutions`. Writing
    /// a deep collection back as text ran out of memory in OSS-Fuzz issue
    /// 579182045.
    #[test]
    fn collection_values_have_no_raw_value() {
        let yaml = "overrides:\n  one:\n    a: 1\n  two:\n    a: 1\n    b: 2\n  list:\n    - x\n";
        let data = parse_pnpm_workspace_overrides(yaml).expect("valid yaml");
        assert_eq!(data.entries.len(), 3);
        assert!(data.entries.iter().all(|entry| entry.raw_value.is_none()));

        use std::fmt::Write as _;

        const DEPTH: usize = 2_000;
        let mut yaml = String::from("overrides:\n  deep:\n");
        for level in 0..DEPTH {
            let indent = " ".repeat(level + 4);
            write!(yaml, "{indent}? x\n{indent}:\n").expect("writing to a String cannot fail");
        }
        let data = parse_pnpm_workspace_overrides(&yaml).expect("valid yaml");
        assert_eq!(data.entries[0].raw_value, None);
    }

    #[test]
    fn parses_workspace_yaml_overrides() {
        let yaml = "packages:\n  - 'packages/*'\n\noverrides:\n  axios: ^1.6.0\n  \"@types/react@<18\": '18.0.0'\n  \"react>react-dom\": ^17\n";
        let data = parse_pnpm_workspace_overrides(yaml).expect("valid yaml");
        assert_eq!(data.entries.len(), 3);
        assert_eq!(data.entries[0].raw_key, "axios");
        assert_eq!(data.entries[0].line, 5);
        assert_eq!(data.entries[0].raw_value.as_deref(), Some("^1.6.0"));

        assert_eq!(data.entries[1].raw_key, "@types/react@<18");
        assert_eq!(data.entries[1].line, 6);
        assert_eq!(data.entries[1].raw_value.as_deref(), Some("18.0.0"));
        assert_eq!(
            data.entries[1]
                .parsed_key
                .as_ref()
                .and_then(|p| p.target_version_selector.as_deref()),
            Some("<18")
        );

        assert_eq!(data.entries[2].raw_key, "react>react-dom");
        assert_eq!(data.entries[2].line, 7);
        assert_eq!(
            data.entries[2]
                .parsed_key
                .as_ref()
                .map(|p| p.target_package.as_str()),
            Some("react-dom")
        );
    }

    #[test]
    fn parses_package_json_overrides() {
        let json = r#"{
  "name": "root",
  "pnpm": {
    "overrides": {
      "axios": "^1.6.0",
      "react>react-dom": "^17"
    }
  },
  "dependenciesMeta": {
    "shouldNotMatch": { "injected": true }
  }
}"#;
        let data = parse_pnpm_package_json_overrides(json);
        assert_eq!(data.entries.len(), 2);
        assert_eq!(data.entries[0].raw_key, "axios");
        assert_eq!(data.entries[0].raw_value.as_deref(), Some("^1.6.0"));
        assert_eq!(data.entries[0].line, 5);
        assert_eq!(data.entries[1].raw_key, "react>react-dom");
        assert_eq!(data.entries[1].line, 6);
    }

    #[test]
    fn empty_workspace_overrides_returns_no_entries() {
        let data = parse_pnpm_workspace_overrides("overrides: {}\n").expect("valid yaml");
        assert!(data.entries.is_empty());
    }

    #[test]
    fn plain_scalar_override_values_keep_their_source_text() {
        let yaml = "overrides:\n  axios: 1.10\n  lodash: 4\n  debug:\n  ms: '2.1.3'\n";
        let data = parse_pnpm_workspace_overrides(yaml).expect("valid yaml");
        let values: Vec<_> = data
            .entries
            .iter()
            .map(|entry| entry.raw_value.as_deref())
            .collect();
        assert_eq!(values, [Some("1.10"), Some("4"), None, Some("2.1.3")]);
    }

    #[test]
    fn malformed_yaml_returns_the_parse_error() {
        let error = parse_pnpm_workspace_overrides("{this is\nnot: valid: yaml")
            .expect_err("malformed yaml surfaces the error");
        assert!(!error.is_empty(), "error text names the syntax problem");
    }

    #[test]
    fn package_json_without_pnpm_overrides_returns_no_entries() {
        let data = parse_pnpm_package_json_overrides(r#"{"dependencies": {"axios": "^1"}}"#);
        assert!(data.entries.is_empty());
    }

    #[test]
    fn malformed_json_returns_no_entries() {
        let data = parse_pnpm_package_json_overrides("{not valid json");
        assert!(data.entries.is_empty());
    }

    #[test]
    fn unparsable_key_carries_misconfig_signal() {
        let yaml = "overrides:\n  \">@bad-key>\": ^1.0.0\n";
        let data = parse_pnpm_workspace_overrides(yaml).expect("valid yaml");
        assert_eq!(data.entries.len(), 1);
        assert!(data.entries[0].parsed_key.is_none());
        assert_eq!(
            override_misconfig_reason(&data.entries[0]),
            Some(MisconfigReason::UnparsableKey)
        );
    }
}
