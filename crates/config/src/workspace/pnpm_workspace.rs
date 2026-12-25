//! The parsed model of `pnpm-workspace.yaml`.
//!
//! One YAML parse gives the `packages` patterns, the catalogs and the
//! overrides, with the source position of each key. The default catalog
//! and the overrides can use the flat form or the grouped form of pnpm 12
//! (`catalog.entries`, `overrides.rules`).

use std::path::{Component, Path, PathBuf};

use super::pnpm_catalog::{
    LoadedPnpmCatalogs, PnpmCatalog, PnpmCatalogData, PnpmCatalogEntry, PnpmCatalogGroup,
};
pub use super::pnpm_overrides::split_pkg_and_selector;
use super::pnpm_overrides::{PnpmOverrideData, PnpmOverrideEntry, parse_override_key};
use crate::yaml::{self, YamlError, YamlMapping, YamlNode};

/// One entry of the top-level `include` mapping in `pnpm-workspace.yaml`.
///
/// pnpm 12 maps a relative YAML file path to the setting selectors that
/// the file may contribute (for example `"catalog"`, `"catalog.entries"`,
/// `"catalogs"`, or `"catalogs.react18"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnpmWorkspaceInclude {
    /// Relative path to the included YAML file, as written.
    pub path: String,
    /// Setting selectors allowed from that file.
    pub selectors: Vec<String>,
}

impl PnpmWorkspaceInclude {
    /// Whether a selector allows the entry `key` of the mapping `section`.
    /// The selector is `*`, the name of the section, or the name of the
    /// section and the key. In the grouped form of `overrides`, the entries
    /// are below `rules`.
    #[must_use]
    pub fn selects(&self, section: &str, key: &str) -> bool {
        self.selectors.iter().any(|selector| {
            if selector == "*" || selector == section {
                return true;
            }
            let Some(entry) = selector
                .strip_prefix(section)
                .and_then(|rest| rest.strip_prefix('.'))
            else {
                return false;
            };
            entry == key
                || (section == "overrides"
                    && entry
                        .strip_prefix(GROUPED_OVERRIDES_KEY)
                        .is_some_and(|rest| rest.is_empty() || rest.strip_prefix('.') == Some(key)))
        })
    }
}

/// Where the key of a `pnpm-workspace.yaml` entry is in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyLocation {
    /// The key is the first token of its line in a block mapping. The
    /// entry owns the lines `line` to `end_line` (1-based, inclusive).
    Block {
        /// The 1-based line of the key.
        line: u32,
        /// The 1-based last line of the value.
        end_line: u32,
    },
    /// The key is inside a flow mapping (`{ ... }`) and shares line
    /// `line` (1-based) with other keys.
    Flow {
        /// The 1-based line of the key.
        line: u32,
    },
    /// The source position is not known, or the entry comes from an
    /// alias, a merge key or a `package.json` file.
    #[default]
    Unknown,
}

/// The facts that fallow reads from one `pnpm-workspace.yaml` source.
#[derive(Debug, Clone, Default)]
pub struct PnpmWorkspaceDoc {
    packages: Vec<String>,
    catalogs: PnpmCatalogData,
    overrides: PnpmOverrideData,
    includes: Vec<PnpmWorkspaceInclude>,
    patched_dependencies: Vec<String>,
}

impl PnpmWorkspaceDoc {
    /// Parse the text of a `pnpm-workspace.yaml` file.
    ///
    /// # Errors
    ///
    /// Returns an error when `source` is not valid YAML, holds more than
    /// one document, or has a duplicate mapping key.
    pub fn parse(source: &str) -> Result<Self, YamlError> {
        let document = yaml::parse_with_locations(source)?;
        let root = document.root();
        let lines = LineStarts::of(source);
        Ok(Self {
            packages: packages_of(root),
            catalogs: catalogs_of(source, &lines, root),
            overrides: overrides_of(source, &lines, root),
            includes: includes_of(root),
            patched_dependencies: patched_dependencies_of(root),
        })
    }

    /// The entries of the top-level `packages` sequence, as written.
    #[must_use]
    pub fn packages(&self) -> &[String] {
        &self.packages
    }

    /// The top-level `include` file-to-selectors entries.
    #[must_use]
    pub fn includes(&self) -> &[PnpmWorkspaceInclude] {
        &self.includes
    }

    /// The keys of the top-level `patchedDependencies` mapping, as written.
    #[must_use]
    pub fn patched_dependencies(&self) -> &[String] {
        &self.patched_dependencies
    }

    /// The default catalog and the named catalogs.
    #[must_use]
    pub fn catalogs(&self) -> &PnpmCatalogData {
        &self.catalogs
    }

    /// The catalogs, by value.
    #[must_use]
    pub fn into_catalogs(self) -> PnpmCatalogData {
        self.catalogs
    }

    /// The entries of the top-level `overrides` mapping.
    #[must_use]
    pub fn overrides(&self) -> &PnpmOverrideData {
        &self.overrides
    }

    /// The overrides, by value.
    #[must_use]
    pub fn into_overrides(self) -> PnpmOverrideData {
        self.overrides
    }
}

/// The byte offset of the start of each line of one source text.
struct LineStarts(Vec<usize>);

impl LineStarts {
    fn of(source: &str) -> Self {
        Self(
            std::iter::once(0)
                .chain(source.match_indices('\n').map(|(index, _)| index + 1))
                .collect(),
        )
    }

    /// The 1-based line that holds the byte at `offset`.
    fn line_of(&self, offset: usize) -> u32 {
        let line = self.0.partition_point(|&start| start <= offset);
        u32::try_from(line).unwrap_or(u32::MAX)
    }

    /// The byte offset of the start of the line that holds `offset`.
    fn line_start(&self, offset: usize) -> usize {
        let line = self.0.partition_point(|&start| start <= offset);
        self.0[line.saturating_sub(1)]
    }
}

/// The reported line and the location of `key` in the mapping `parent`.
fn locate_key(
    source: &str,
    lines: &LineStarts,
    parent: YamlNode<'_>,
    key: YamlNode<'_>,
    value: YamlNode<'_>,
) -> (u32, KeyLocation) {
    let Some(key_range) = key.byte_range() else {
        return (1, KeyLocation::Unknown);
    };
    let line = lines.line_of(key_range.start);
    let Some(parent_range) = parent.byte_range() else {
        return (line, KeyLocation::Unknown);
    };
    if key_range.start < parent_range.start {
        return (line, KeyLocation::Unknown);
    }
    let Some(content) = source.get(parent_range.clone()).map(skip_node_properties) else {
        return (line, KeyLocation::Unknown);
    };
    if content.starts_with('{') {
        return (line, KeyLocation::Flow { line });
    }
    let before_key = source
        .get(lines.line_start(key_range.start)..key_range.start)
        .unwrap_or("x");
    if !before_key.bytes().all(|byte| byte == b' ') {
        return (line, KeyLocation::Unknown);
    }
    // Every key of a block mapping starts in the column of its first key. A
    // merge key (`<<: *x`) adds keys of a deeper anchored mapping, which
    // start in another column and do not own their lines in `parent`.
    let first_key = parent_range.end - content.len();
    if first_key - lines.line_start(first_key) != before_key.len() {
        return (line, KeyLocation::Unknown);
    }
    let end_line = if value.is_null() {
        line
    } else {
        match value.byte_range() {
            Some(range) if range.start >= key_range.end => lines
                .line_of(range.end.saturating_sub(1).max(range.start))
                .max(line),
            // An alias value has the position of the anchored node.
            Some(_) if value_on_key_line(source, key_range.end) => line,
            _ => return (line, KeyLocation::Unknown),
        }
    };
    (line, KeyLocation::Block { line, end_line })
}

/// The text of a node after its anchor, its tag and the comments before its
/// content. A flow mapping with an anchor (`&a { x: 1 }`) starts at `&`.
fn skip_node_properties(node_text: &str) -> &str {
    let mut rest = node_text;
    loop {
        rest = rest.trim_start();
        if let Some(comment) = rest.strip_prefix('#') {
            rest = comment.find('\n').map_or("", |end| &comment[end..]);
        } else if rest.starts_with(['&', '!']) {
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '[' | ']' | ','))
                .unwrap_or(rest.len());
            rest = &rest[end..];
        } else {
            return rest;
        }
    }
}

/// Whether the value of the key that ends at `key_end` starts on the line
/// of the key.
fn value_on_key_line(source: &str, key_end: usize) -> bool {
    let rest_of_line = source
        .get(key_end..)
        .and_then(|rest| rest.split('\n').next())
        .unwrap_or("");
    rest_of_line
        .trim_start()
        .strip_prefix(':')
        .map(str::trim)
        .is_some_and(|value| !value.is_empty() && !value.starts_with('#'))
}

/// The key node and the value node of the top-level key `name`.
fn top_level_entry<'a>(root: YamlNode<'a>, name: &str) -> Option<(YamlNode<'a>, YamlNode<'a>)> {
    root.as_mapping()?
        .iter()
        .find(|(key, _)| key.as_str() == Some(name))
}

/// The key under `overrides` that holds the entries of the grouped form.
const GROUPED_OVERRIDES_KEY: &str = "rules";

/// The key under `catalog` that holds the entries of the grouped form.
#[expect(
    clippy::redundant_pub_crate,
    reason = "workspace glob re-exports this module, so `pub` would leak the item into the public API; pnpm_catalog_edit shares it"
)]
pub(crate) const GROUPED_CATALOG_KEY: &str = "entries";

/// The key node and the mapping node of `nested_key` when `section` uses
/// the grouped form.
///
/// pnpm 12.24.0 and later accept a grouped form of `overrides` and
/// `catalog`: the entries are in the nested mapping `nested_key`, and the
/// other keys are settings such as `unused`. pnpm uses the grouped form only
/// when `nested_key` holds a mapping. Otherwise the section itself holds the
/// entries, and `nested_key` is an ordinary package name.
#[expect(
    clippy::redundant_pub_crate,
    reason = "workspace glob re-exports this module, so `pub` would leak the item into the public API; pnpm_catalog_edit shares it"
)]
pub(crate) fn grouped_entries<'a>(
    section: YamlNode<'a>,
    nested_key: &str,
) -> Option<(YamlNode<'a>, YamlNode<'a>)> {
    section
        .as_mapping()?
        .iter()
        .find(|(key, value)| key.as_str() == Some(nested_key) && value.as_mapping().is_some())
}

/// The node that holds the entries of a section, in the grouped form or in
/// the flat form, and whether an alias gives that node. The lines of an
/// aliased node belong to the anchored node.
fn section_entries<'a>(
    section_key: YamlNode<'a>,
    section: YamlNode<'a>,
    nested_key: &str,
) -> (YamlNode<'a>, bool) {
    let section_aliased = is_alias(section_key, section);
    match grouped_entries(section, nested_key) {
        Some((key, entries)) => (entries, section_aliased || is_alias(key, entries)),
        None => (section, section_aliased),
    }
}

/// Whether `value` is an alias. An alias has the position of the
/// anchored node, which is before `key`.
fn is_alias(key: YamlNode<'_>, value: YamlNode<'_>) -> bool {
    match (key.byte_range(), value.byte_range()) {
        (Some(key_range), Some(value_range)) => value_range.start < key_range.end,
        _ => false,
    }
}

/// The entries of one catalog mapping. `aliased` is true when an alias
/// gives the mapping.
fn catalog_entries(
    source: &str,
    lines: &LineStarts,
    mapping_node: YamlNode<'_>,
    aliased: bool,
) -> Vec<PnpmCatalogEntry> {
    let Some(mapping) = mapping_node.as_mapping() else {
        return Vec::new();
    };
    mapping
        .iter()
        .filter_map(|(key, value)| {
            // pnpm reads a plain scalar key such as `123` as a package name.
            let package_name = key.scalar_text()?.to_string();
            let (line, location) = locate_key(source, lines, mapping_node, key, value);
            Some(PnpmCatalogEntry {
                package_name,
                specifier: value.scalar_text().map(str::to_string),
                line,
                location: if aliased {
                    KeyLocation::Unknown
                } else {
                    location
                },
                delegated_source: None,
            })
        })
        .collect()
}

fn catalogs_of(source: &str, lines: &LineStarts, root: YamlNode<'_>) -> PnpmCatalogData {
    let mut data = PnpmCatalogData::default();
    if let Some((section_key, section)) = top_level_entry(root, "catalog") {
        let (value, aliased) = section_entries(section_key, section, GROUPED_CATALOG_KEY);
        let entries = catalog_entries(source, lines, value, aliased);
        if !entries.is_empty() {
            data.catalogs.push(PnpmCatalog {
                name: "default".to_string(),
                entries,
            });
        }
    }
    let Some((_, named)) = top_level_entry(root, "catalogs") else {
        return data;
    };
    let Some(named_map) = named.as_mapping() else {
        return data;
    };
    for (name_key, value) in named_map.iter() {
        let Some(name) = name_key.scalar_text() else {
            continue;
        };
        if value.is_null() || value.as_mapping().is_some_and(YamlMapping::is_empty) {
            let (line, location) = locate_key(source, lines, named, name_key, value);
            data.empty_named_catalog_groups.push(PnpmCatalogGroup {
                name: name.to_string(),
                line,
                location,
                delegated_source: None,
            });
            continue;
        }
        let entries = catalog_entries(source, lines, value, is_alias(name_key, value));
        if !entries.is_empty() {
            data.catalogs.push(PnpmCatalog {
                name: name.to_string(),
                entries,
            });
        }
    }
    data
}

fn overrides_of(source: &str, lines: &LineStarts, root: YamlNode<'_>) -> PnpmOverrideData {
    let Some((section_key, section)) = top_level_entry(root, "overrides") else {
        return PnpmOverrideData::default();
    };
    let (node, aliased) = section_entries(section_key, section, GROUPED_OVERRIDES_KEY);
    let Some(mapping) = node.as_mapping() else {
        return PnpmOverrideData::default();
    };
    let entries = mapping
        .iter()
        .filter_map(|(key, value)| {
            let raw_key = key.scalar_text()?.to_string();
            let (line, location) = locate_key(source, lines, node, key, value);
            Some(PnpmOverrideEntry {
                parsed_key: parse_override_key(&raw_key),
                raw_key,
                raw_value: value.scalar_text().map(str::to_string),
                line,
                location: if aliased {
                    KeyLocation::Unknown
                } else {
                    location
                },
            })
        })
        .collect();
    PnpmOverrideData { entries }
}

fn packages_of(root: YamlNode<'_>) -> Vec<String> {
    let Some(items) = root.get("packages").and_then(YamlNode::as_sequence) else {
        return Vec::new();
    };
    items
        .filter_map(YamlNode::scalar_text)
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(str::to_string)
        .collect()
}

fn patched_dependencies_of(root: YamlNode<'_>) -> Vec<String> {
    root.get("patchedDependencies")
        .and_then(YamlNode::as_mapping)
        .map(|mapping| {
            mapping
                .iter()
                .filter_map(|(key, _)| key.scalar_text().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn includes_of(root: YamlNode<'_>) -> Vec<PnpmWorkspaceInclude> {
    let Some(mapping) = root.get("include").and_then(YamlNode::as_mapping) else {
        return Vec::new();
    };
    mapping
        .iter()
        .filter_map(|(key, value)| {
            let path = key.scalar_text()?.trim();
            if path.is_empty() {
                return None;
            }
            let selectors: Vec<String> = if let Some(scalar) = value.scalar_text() {
                let trimmed = scalar.trim();
                if trimmed.is_empty() {
                    Vec::new()
                } else {
                    vec![trimmed.to_string()]
                }
            } else if let Some(seq) = value.as_sequence() {
                seq.filter_map(YamlNode::scalar_text)
                    .map(str::trim)
                    .filter(|selector| !selector.is_empty())
                    .map(str::to_string)
                    .collect()
            } else {
                Vec::new()
            };
            (!selectors.is_empty()).then(|| PnpmWorkspaceInclude {
                path: path.to_string(),
                selectors,
            })
        })
        .collect()
}

/// Normalize a relative pnpm `include:` path and reject unsafe or non-YAML targets.
///
/// Rejects empty strings, URLs, absolute paths, parent-directory escapes above
/// the workspace root, and paths that do not end with `.yaml` or `.yml`.
fn normalize_pnpm_include_relative_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
    {
        return None;
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if normalized.as_os_str().is_empty() {
        return None;
    }
    let ext = normalized.extension()?.to_str()?;
    if !ext.eq_ignore_ascii_case("yaml") && !ext.eq_ignore_ascii_case("yml") {
        return None;
    }
    Some(normalized)
}

/// Whether `selector` can admit any catalog entry or empty catalog group.
///
/// pnpm 12.30.1 recognizes `*`, `catalogs`, `catalog`, `catalogs.default`,
/// and `catalogs.<name>` (whole-catalog ownership).
fn selector_admits_any_catalog(selector: &str) -> bool {
    matches!(selector, "*" | "catalog" | "catalogs") || selector.starts_with("catalogs.")
}

/// Read an included pnpm YAML file with canonical containment inside `workspace_dir`.
#[expect(
    clippy::redundant_pub_crate,
    reason = "workspace glob re-exports this module, so `pub` would leak the item into the public API; install_references shares it"
)]
pub(crate) fn read_pnpm_include_file(workspace_dir: &Path, raw: &str) -> Option<(PathBuf, String)> {
    let relative = normalize_pnpm_include_relative_path(raw)?;
    match fallow_io::read_guard::read_to_string_inside(
        workspace_dir,
        &relative,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(content) => Some((relative, content)),
        Err(refusal) if refusal.is_not_found() => None,
        Err(refusal) => {
            tracing::warn!("{refusal}");
            None
        }
    }
}

/// Extract the catalog sections from an included YAML document that `selectors`
/// allow, stamping each entry and empty group with `delegated_source`.
fn selected_catalogs_of(
    source: &str,
    lines: &LineStarts,
    root: YamlNode<'_>,
    selectors: &[String],
    delegated_source: &Path,
) -> PnpmCatalogData {
    let mut data = PnpmCatalogData::default();
    if let Some(default_catalog) =
        selected_default_catalog(source, lines, root, selectors, delegated_source)
    {
        data.catalogs.push(default_catalog);
    }
    selected_named_catalogs(source, lines, root, selectors, delegated_source, &mut data);
    data
}

fn selects_default_catalog(selectors: &[String]) -> bool {
    selectors.iter().any(|s| {
        matches!(
            s.as_str(),
            "*" | "catalogs" | "catalog" | "catalogs.default"
        )
    })
}

fn selects_named_catalog(selectors: &[String], name: &str) -> bool {
    selectors.iter().any(|s| {
        s == "*"
            || s == "catalogs"
            || (name == "default" && s == "catalog")
            || s.strip_prefix("catalogs.") == Some(name)
    })
}

fn selected_default_catalog(
    source: &str,
    lines: &LineStarts,
    root: YamlNode<'_>,
    selectors: &[String],
    delegated_source: &Path,
) -> Option<PnpmCatalog> {
    if !selects_default_catalog(selectors) {
        return None;
    }
    let (section_key, section) = top_level_entry(root, "catalog")?;
    let (value, aliased) = section_entries(section_key, section, GROUPED_CATALOG_KEY);
    let entries: Vec<PnpmCatalogEntry> = catalog_entries(source, lines, value, aliased)
        .into_iter()
        .map(|mut entry| {
            entry.delegated_source = Some(delegated_source.to_path_buf());
            entry
        })
        .collect();
    (!entries.is_empty()).then(|| PnpmCatalog {
        name: "default".to_string(),
        entries,
    })
}

fn selected_named_catalogs(
    source: &str,
    lines: &LineStarts,
    root: YamlNode<'_>,
    selectors: &[String],
    delegated_source: &Path,
    data: &mut PnpmCatalogData,
) {
    let Some((_, named)) = top_level_entry(root, "catalogs") else {
        return;
    };
    let Some(named_map) = named.as_mapping() else {
        return;
    };
    for (name_key, value) in named_map.iter() {
        let Some(name) = name_key.scalar_text() else {
            continue;
        };
        if !selects_named_catalog(selectors, name) {
            continue;
        }
        if value.is_null() || value.as_mapping().is_some_and(YamlMapping::is_empty) {
            let (line, location) = locate_key(source, lines, named, name_key, value);
            data.empty_named_catalog_groups.push(PnpmCatalogGroup {
                name: name.to_string(),
                line,
                location,
                delegated_source: Some(delegated_source.to_path_buf()),
            });
            continue;
        }
        let entries: Vec<PnpmCatalogEntry> =
            catalog_entries(source, lines, value, is_alias(name_key, value))
                .into_iter()
                .map(|mut entry| {
                    entry.delegated_source = Some(delegated_source.to_path_buf());
                    entry
                })
                .collect();
        if !entries.is_empty() {
            data.catalogs.push(PnpmCatalog {
                name: name.to_string(),
                entries,
            });
        }
    }
}

fn merge_catalog_data(
    target: &mut PnpmCatalogData,
    owned_catalogs: &mut rustc_hash::FxHashSet<String>,
    incoming: PnpmCatalogData,
    delegated_source: &Path,
) -> Result<(), String> {
    for incoming_catalog in incoming.catalogs {
        if !owned_catalogs.insert(incoming_catalog.name.clone()) {
            return Err(format!(
                "overlapping catalog owner for '{}' in '{}'",
                incoming_catalog.name,
                delegated_source.display()
            ));
        }
        target.catalogs.push(incoming_catalog);
    }
    for group in incoming.empty_named_catalog_groups {
        if !owned_catalogs.insert(group.name.clone()) {
            return Err(format!(
                "overlapping catalog owner for '{}' in '{}'",
                group.name,
                delegated_source.display()
            ));
        }
        target.empty_named_catalog_groups.push(group);
    }
    Ok(())
}

/// Parse `pnpm-workspace.yaml` catalogs and merge any local `include:` catalog
/// delegates contained inside `workspace_dir`.
///
/// # Errors
///
/// Returns an error when `source` is not valid YAML or when two catalog
/// sources claim ownership of the same catalog name.
pub(super) fn load_pnpm_catalogs_with_includes(
    workspace_dir: &Path,
    source: &str,
) -> Result<LoadedPnpmCatalogs, String> {
    let doc = PnpmWorkspaceDoc::parse(source).map_err(|error| error.to_string())?;
    let includes = doc.includes.clone();
    let mut data = doc.into_catalogs();
    let mut owned_catalogs: rustc_hash::FxHashSet<String> = data
        .catalogs
        .iter()
        .map(|catalog| catalog.name.clone())
        .chain(
            data.empty_named_catalog_groups
                .iter()
                .map(|group| group.name.clone()),
        )
        .collect();
    let mut included_files: Vec<(PathBuf, String)> = Vec::new();

    for include in &includes {
        if !include
            .selectors
            .iter()
            .any(|selector| selector_admits_any_catalog(selector))
        {
            continue;
        }
        let Some((relative_path, inc_source)) =
            read_pnpm_include_file(workspace_dir, &include.path)
        else {
            continue;
        };
        let Ok(inc_doc) = yaml::parse_with_locations(&inc_source) else {
            continue;
        };
        let inc_lines = LineStarts::of(&inc_source);
        let selected = selected_catalogs_of(
            &inc_source,
            &inc_lines,
            inc_doc.root(),
            &include.selectors,
            &relative_path,
        );
        merge_catalog_data(&mut data, &mut owned_catalogs, selected, &relative_path)?;
        if !included_files
            .iter()
            .any(|(path, _)| path == &relative_path)
        {
            included_files.push((relative_path, inc_source));
        }
    }

    Ok(LoadedPnpmCatalogs {
        data,
        included_files,
    })
}

/// Relative paths of valid `include:` YAML files declared by `source`.
///
/// Paths that escape the workspace root or do not end with `.yaml`/`.yml` are
/// omitted. Files do not need to exist yet so cache snapshots detect when a
/// declared include file is created or removed.
#[must_use]
pub fn pnpm_workspace_include_paths_from_source(source: &str) -> Vec<PathBuf> {
    let Ok(doc) = PnpmWorkspaceDoc::parse(source) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for include in doc.includes() {
        if let Some(relative) = normalize_pnpm_include_relative_path(&include.path)
            && !paths.contains(&relative)
        {
            paths.push(relative);
        }
    }
    paths
}

/// Relative paths of valid `include:` YAML files declared by
/// `workspace_dir/pnpm-workspace.yaml`.
#[must_use]
pub fn pnpm_workspace_include_paths(workspace_dir: &Path) -> Vec<PathBuf> {
    read_pnpm_workspace(workspace_dir)
        .map(|source| pnpm_workspace_include_paths_from_source(&source))
        .unwrap_or_default()
}

/// The `packages` patterns of a `pnpm-workspace.yaml` source.
///
/// pnpm accepts some files that the YAML parser of fallow rejects. For
/// such a file a line scan reads the block list under `packages:`, so
/// workspace discovery does not lose every package.
#[must_use]
pub fn pnpm_workspace_packages(source: &str) -> Vec<String> {
    match PnpmWorkspaceDoc::parse(source) {
        Ok(doc) => doc.packages,
        Err(_) => packages_from_lines(source),
    }
}

fn packages_from_lines(content: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    let mut in_packages = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "packages:" {
            in_packages = true;
            continue;
        }
        if in_packages {
            if let Some(value) = trimmed.strip_prefix("- ") {
                let value = value.trim().trim_matches('\'').trim_matches('"');
                if !value.is_empty() {
                    patterns.push(value.to_string());
                }
            } else if !trimmed.is_empty() && !trimmed.starts_with('#') {
                break;
            }
        }
    }
    patterns
}

/// The text of the `pnpm-workspace.yaml` in `dir`, read with the bounded
/// read helper: the file must resolve inside `dir`, be a regular file and
/// fit the size limit. A missing file gives `None`. Each other refusal gives
/// `None` and a warning that names the path only.
pub fn read_pnpm_workspace(dir: &std::path::Path) -> Option<String> {
    match fallow_io::read_guard::read_to_string_inside(
        dir,
        std::path::Path::new("pnpm-workspace.yaml"),
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(content) => Some(content),
        Err(refusal) if refusal.is_not_found() => None,
        Err(refusal) => {
            tracing::warn!("{refusal}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_basic() {
        let yaml = "packages:\n  - 'packages/*'\n  - 'apps/*'\n";
        assert_eq!(pnpm_workspace_packages(yaml), vec!["packages/*", "apps/*"]);
    }

    #[test]
    fn packages_empty() {
        assert!(pnpm_workspace_packages("").is_empty());
    }

    #[test]
    fn packages_no_packages_key() {
        assert!(pnpm_workspace_packages("other:\n  - something\n").is_empty());
    }

    #[test]
    fn packages_with_comments() {
        let yaml = "packages:\n  # Comment\n  - 'packages/*'\n";
        assert_eq!(pnpm_workspace_packages(yaml), vec!["packages/*"]);
    }

    #[test]
    fn packages_stops_at_next_key() {
        let yaml = "packages:\n  - 'packages/*'\ncatalog:\n  react: ^18\n";
        assert_eq!(pnpm_workspace_packages(yaml), vec!["packages/*"]);
    }

    #[test]
    fn packages_malformed() {
        assert!(pnpm_workspace_packages(":::not yaml at all:::").is_empty());
    }

    #[test]
    fn packages_mixed_quotes() {
        let yaml = "packages:\n  - 'single/*'\n  - \"double/*\"\n  - bare/*\n";
        assert_eq!(
            pnpm_workspace_packages(yaml),
            vec!["single/*", "double/*", "bare/*"]
        );
    }

    #[test]
    fn packages_with_negation() {
        let yaml = "packages:\n  - 'packages/*'\n  - '!packages/test-*'\n";
        assert_eq!(
            pnpm_workspace_packages(yaml),
            vec!["packages/*", "!packages/test-*"]
        );
    }

    #[test]
    fn packages_reads_a_flow_sequence() {
        assert_eq!(
            pnpm_workspace_packages("packages: [packages/*, apps/*]\n"),
            vec!["packages/*", "apps/*"]
        );
    }

    #[test]
    fn packages_drops_a_trailing_comment() {
        assert_eq!(
            pnpm_workspace_packages("packages:\n  - packages/* # the libraries\n"),
            vec!["packages/*"]
        );
    }

    #[test]
    fn packages_keeps_a_quoted_hash() {
        assert_eq!(
            pnpm_workspace_packages("packages:\n  - 'pkgs/#internal/*'\n"),
            vec!["pkgs/#internal/*"]
        );
    }

    #[test]
    fn packages_accepts_a_comment_after_the_key() {
        assert_eq!(
            pnpm_workspace_packages("packages: # members\n  - 'a/*'\n"),
            vec!["a/*"]
        );
    }

    #[test]
    fn packages_ignores_a_nested_packages_key() {
        let yaml = "settings:\n  packages:\n    - nested/*\npackages:\n  - top/*\n";
        assert_eq!(pnpm_workspace_packages(yaml), vec!["top/*"]);
    }

    #[test]
    fn packages_falls_back_to_the_line_scan_for_rejected_yaml() {
        let yaml = "packages:\n  - packages/*\n\ncatalog:\n  is-odd: 3.0.1\n  unused-entry: 1.0.0\n\nonlyBuiltDependencies: [\nesbuild\n]\n";
        assert!(PnpmWorkspaceDoc::parse(yaml).is_err());
        assert_eq!(pnpm_workspace_packages(yaml), vec!["packages/*"]);
    }

    fn doc(source: &str) -> PnpmWorkspaceDoc {
        PnpmWorkspaceDoc::parse(source).expect("valid yaml")
    }

    fn catalog<'d>(doc: &'d PnpmWorkspaceDoc, name: &str) -> &'d PnpmCatalog {
        doc.catalogs()
            .catalogs
            .iter()
            .find(|catalog| catalog.name == name)
            .unwrap_or_else(|| panic!("no catalog {name}"))
    }

    fn empty_groups(doc: &PnpmWorkspaceDoc) -> Vec<(&str, u32, KeyLocation)> {
        doc.catalogs()
            .empty_named_catalog_groups
            .iter()
            .map(|group| (group.name.as_str(), group.line, group.location))
            .collect()
    }

    #[test]
    fn flow_style_group_is_not_empty() {
        let doc = doc("catalogs:\n  ui: { react: \"18\" }\n");
        let ui = catalog(&doc, "ui");
        assert_eq!(ui.entries.len(), 1);
        let entry = &ui.entries[0];
        assert_eq!(entry.package_name, "react");
        assert_eq!(entry.specifier.as_deref(), Some("18"));
        assert_eq!(entry.line, 2);
        assert_eq!(entry.location, KeyLocation::Flow { line: 2 });
        assert!(doc.catalogs().empty_named_catalog_groups.is_empty());
    }

    #[test]
    fn empty_groups_come_from_the_mapping() {
        let doc = doc(
            "catalogs:\n  react17: {}\n  legacy:\n    # note\n  vue3:\n    vue: ^3.4.0\n  last:\n",
        );
        assert_eq!(
            empty_groups(&doc),
            [
                (
                    "react17",
                    2,
                    KeyLocation::Block {
                        line: 2,
                        end_line: 2
                    }
                ),
                (
                    "legacy",
                    3,
                    KeyLocation::Block {
                        line: 3,
                        end_line: 3
                    }
                ),
                (
                    "last",
                    7,
                    KeyLocation::Block {
                        line: 7,
                        end_line: 7
                    }
                ),
            ]
        );
        assert_eq!(doc.catalogs().catalogs.len(), 1);
        assert_eq!(catalog(&doc, "vue3").entries[0].package_name, "vue");
    }

    #[test]
    fn flow_style_catalogs_mapping_keeps_groups() {
        let doc = doc("catalogs: { old: {}, ui: { react: \"18\" } }\n");
        assert_eq!(
            empty_groups(&doc),
            [("old", 1, KeyLocation::Flow { line: 1 })]
        );
        assert_eq!(catalog(&doc, "ui").entries[0].package_name, "react");
    }

    #[test]
    fn block_entries_own_their_lines() {
        let doc = doc("catalog:\n  react:\n    specifier: ^18.2.0\n  vue: ^3.4.0\n");
        let entries = &catalog(&doc, "default").entries;
        assert_eq!(
            entries[0].location,
            KeyLocation::Block {
                line: 2,
                end_line: 3
            }
        );
        assert_eq!(
            entries[1].location,
            KeyLocation::Block {
                line: 4,
                end_line: 4
            }
        );
    }

    #[test]
    fn quoted_top_level_key_is_read() {
        let doc = doc("\"catalog\":\n  react: ^18\n");
        let entries = &catalog(&doc, "default").entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].package_name, "react");
        assert_eq!(entries[0].line, 2);
        assert!(matches!(entries[0].location, KeyLocation::Block { .. }));
    }

    #[test]
    fn default_flow_catalog_is_read() {
        let doc = doc("catalog: { react: ^18 }\n");
        let entries = &catalog(&doc, "default").entries;
        assert_eq!(entries[0].package_name, "react");
        assert_eq!(entries[0].location, KeyLocation::Flow { line: 1 });
    }

    #[test]
    fn aliased_catalog_has_no_editable_location() {
        let doc = doc("catalogs:\n  base: &base\n    react: ^18\n  copy: *base\n");
        let copy = &catalog(&doc, "copy").entries;
        assert_eq!(copy[0].package_name, "react");
        assert_eq!(copy[0].location, KeyLocation::Unknown);
        let base = &catalog(&doc, "base").entries;
        assert_eq!(base[0].package_name, "react");
        assert_eq!(
            base[0].location,
            KeyLocation::Block {
                line: 3,
                end_line: 3
            }
        );
        assert!(doc.catalogs().empty_named_catalog_groups.is_empty());
    }

    #[test]
    fn many_keys_get_their_own_lines() {
        use std::fmt::Write as _;
        const COUNT: usize = 5_000;
        let mut source = String::from("catalog:\n");
        for index in 0..COUNT {
            writeln!(source, "  pkg-{index}: 1.0.0").expect("writing to a String cannot fail");
        }
        let doc = doc(&source);
        let entries = &catalog(&doc, "default").entries;
        assert_eq!(entries.len(), COUNT);
        for (index, entry) in entries.iter().enumerate() {
            assert_eq!(entry.line as usize, index + 2);
        }
    }

    #[test]
    fn flow_style_overrides_are_kept() {
        let doc = doc("overrides: {react: \"catalog:\"}\n");
        let entries = &doc.overrides().entries;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].raw_key, "react");
        assert_eq!(entries[0].raw_value.as_deref(), Some("catalog:"));
        assert_eq!(entries[0].line, 1);
        assert_eq!(entries[0].location, KeyLocation::Flow { line: 1 });
    }

    #[test]
    fn block_overrides_own_their_lines() {
        let doc = doc(
            "packages:\n  - 'packages/*'\n\noverrides:\n  axios: ^1.6.0\n  \"@types/react@<18\": '18.0.0'\n  \"react>react-dom\": ^17\n",
        );
        let locations: Vec<_> = doc
            .overrides()
            .entries
            .iter()
            .map(|entry| (entry.line, entry.location))
            .collect();
        assert_eq!(
            locations,
            [5, 6, 7].map(|line| (
                line,
                KeyLocation::Block {
                    line,
                    end_line: line
                }
            ))
        );
    }

    fn override_keys(doc: &PnpmWorkspaceDoc) -> Vec<(&str, u32, KeyLocation)> {
        doc.overrides()
            .entries
            .iter()
            .map(|entry| (entry.raw_key.as_str(), entry.line, entry.location))
            .collect()
    }

    fn block(line: u32) -> KeyLocation {
        KeyLocation::Block {
            line,
            end_line: line,
        }
    }

    #[test]
    fn grouped_overrides_read_the_rules_map() {
        let doc = doc(
            "overrides:\n  rules:\n    \"canvg:optional\": \"-\"\n    \"stale-pkg\": \"1.0.0\"\n  unused: warn\n",
        );
        assert_eq!(
            override_keys(&doc),
            [("canvg:optional", 3, block(3)), ("stale-pkg", 4, block(4))]
        );
    }

    #[test]
    fn overrides_without_a_rules_map_are_flat() {
        let scalar_rules = doc("overrides:\n  rules: \"1.0.0\"\n  unused: warn\n");
        assert_eq!(
            override_keys(&scalar_rules),
            [("rules", 2, block(2)), ("unused", 3, block(3))]
        );
        let lone_setting = doc("overrides:\n  unused: warn\n");
        assert_eq!(override_keys(&lone_setting), [("unused", 2, block(2))]);
    }

    #[test]
    fn grouped_default_catalog_reads_the_entries_map() {
        let doc = doc(
            "catalog:\n  entries:\n    react: ^18\n  mode: strict\n  defaultSaveTarget: catalog\n  unused: prune\n",
        );
        let entries: Vec<_> = catalog(&doc, "default")
            .entries
            .iter()
            .map(|entry| (entry.package_name.as_str(), entry.line, entry.location))
            .collect();
        assert_eq!(entries, [("react", 3, block(3))]);
        assert_eq!(
            doc.catalogs().resolve_reference("react", "catalog:"),
            Some("^18")
        );
    }

    #[test]
    fn default_catalog_without_an_entries_map_is_flat() {
        let doc = doc("catalog:\n  entries: 1.0.0\n  mode: 0.0.1\n");
        let names: Vec<_> = catalog(&doc, "default")
            .entries
            .iter()
            .map(|entry| entry.package_name.as_str())
            .collect();
        assert_eq!(names, ["entries", "mode"]);
    }

    #[test]
    fn grouped_section_behind_an_alias_has_no_editable_location() {
        let doc = doc(
            "catalogs: &preset\n  entries:\n    is-odd: 1.0.0\ncatalog: *preset\nshared: &rules\n  rules:\n    is-even: 1.0.0\noverrides: *rules\n",
        );
        let default = &catalog(&doc, "default").entries;
        assert_eq!(default[0].package_name, "is-odd");
        assert_eq!(default[0].location, KeyLocation::Unknown);
        assert_eq!(override_keys(&doc), [("is-even", 7, KeyLocation::Unknown)]);
    }

    #[test]
    fn numeric_keys_are_package_names() {
        let doc = doc(
            "overrides:\n  rules:\n    123: \"catalog:\"\ncatalog:\n  entries:\n    456: 0.0.1\ncatalogs:\n  2024:\n    789: 1.0.0\n",
        );
        assert_eq!(override_keys(&doc), [("123", 3, block(3))]);
        assert_eq!(catalog(&doc, "default").entries[0].package_name, "456");
        assert_eq!(catalog(&doc, "2024").entries[0].package_name, "789");
    }

    #[test]
    fn grouped_default_catalog_with_no_entries_is_absent() {
        let doc = doc("catalog:\n  entries: {}\n  mode: strict\n");
        assert!(doc.catalogs().catalogs.is_empty());
    }

    #[test]
    fn one_parse_gives_all_three_sections() {
        let doc = doc("packages:\n  - 'a/*'\ncatalog:\n  react: ^18\noverrides:\n  axios: ^1\n");
        assert_eq!(doc.packages(), ["a/*"]);
        assert_eq!(catalog(&doc, "default").entries.len(), 1);
        assert_eq!(doc.overrides().entries.len(), 1);
    }

    #[test]
    fn anchored_or_tagged_flow_mapping_keys_are_flow() {
        let doc = doc(
            "catalogs:\n  ui: &ui {\n    react: \"18\", vue: \"3\"\n    }\n  web: !!map {\n    next: \"15\"\n    }\n",
        );
        let locations: Vec<_> = ["ui", "web"]
            .iter()
            .flat_map(|name| catalog(&doc, name).entries.iter())
            .map(|entry| (entry.package_name.as_str(), entry.location))
            .collect();
        assert_eq!(
            locations,
            [
                ("react", KeyLocation::Flow { line: 3 }),
                ("vue", KeyLocation::Flow { line: 3 }),
                ("next", KeyLocation::Flow { line: 6 }),
            ]
        );
    }

    #[test]
    fn empty_flow_group_over_several_lines_has_its_extent() {
        let doc = doc("catalogs:\n  old: !!map {\n    }\n");
        assert_eq!(
            empty_groups(&doc),
            [(
                "old",
                2,
                KeyLocation::Block {
                    line: 2,
                    end_line: 3
                }
            )]
        );
    }

    #[test]
    fn merged_keys_have_no_editable_location() {
        let doc = doc("catalogs:\n  ui:\n    a: &x\n      b: 1\n    <<: *x\n");
        let locations: Vec<_> = catalog(&doc, "ui")
            .entries
            .iter()
            .map(|entry| (entry.package_name.as_str(), entry.location))
            .collect();
        assert!(
            locations.contains(&(
                "a",
                KeyLocation::Block {
                    line: 3,
                    end_line: 4
                }
            )),
            "{locations:?}"
        );
        assert!(
            locations.contains(&("b", KeyLocation::Unknown)),
            "{locations:?}"
        );
    }

    #[test]
    fn alias_value_on_the_key_line_owns_its_line() {
        let doc = doc("catalog:\n  react: &v ^18\n  vue: *v\n");
        let entries = &catalog(&doc, "default").entries;
        assert_eq!(entries[1].package_name, "vue");
        assert_eq!(entries[1].specifier.as_deref(), Some("^18"));
        assert_eq!(
            entries[1].location,
            KeyLocation::Block {
                line: 3,
                end_line: 3
            }
        );
    }

    #[test]
    fn packages_drops_an_unquoted_tag_item() {
        let yaml = "packages:\n  - packages/*\n  - !packages/test-*\n";
        assert_eq!(pnpm_workspace_packages(yaml), vec!["packages/*"]);
    }
}
