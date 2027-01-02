//! Changes of the Fallow config that make the analysis less strict.
//!
//! The detector resolves the config chain of the base and the head (see
//! [`super::config_chain`]) and compares the resolved values:
//!
//! - a lower rule severity gives the `rule-severity` kind;
//! - a new or broader entry of a key that removes files or findings from the
//!   analysis, or makes code count as used, gives the `ignore-pattern` kind.
//!   `ignorePatterns`, `entry` and `ignoreDependencies` are examples. A
//!   removed `!` exception of `ignorePatterns` or `ignoreFindings` also gives
//!   this kind.
//!
//! A finding goes on the changed file that sets the new value, on the line
//! that the change added. When no changed file sets it, the finding goes on
//! the root config file.

use std::path::{Component, Path, PathBuf};

use fallow_config::PathMatcher;
use fallow_config::Severity;
use fallow_output::WeakenedTestKind;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use super::config_chain::{ConfigChain, Lookup};
use super::rule_severity::{is_v3, names_key};
use super::text::added_lines;

/// A path segment that no real glob names as a literal. A head glob whose
/// sample path, with each wildcard replaced by this segment, matches a base
/// glob is not broader than that base glob.
const SAMPLE_SEGMENT: &str = "__fallow_sample__";

/// One change of the config that makes the analysis less strict.
pub struct Weakening {
    pub kind: WeakenedTestKind,
    pub evidence: String,
    /// The message of the finding.
    pub message: String,
    /// The head file that sets the new value, `None` for a default.
    pub head_file: Option<PathBuf>,
    /// The base file that set the old value, `None` for a default.
    pub base_file: Option<PathBuf>,
    pub line_match: LineMatch,
}

/// How to find the added line of a weakening.
pub enum LineMatch {
    /// A line that names the rule, preferably with the new severity.
    Rule { key: String, head: Severity },
    /// A line that holds one of these texts in quotes, tried in order. A
    /// line that also names the key, with a `.` between nested keys, comes
    /// first.
    Quoted {
        key: &'static str,
        texts: Vec<String>,
    },
    /// A line that names a config key, preferably with the given scalar text.
    Key {
        key: &'static str,
        value: Option<String>,
    },
    /// No added line shows a removal.
    None,
}

/// One weakening with its location.
pub struct ConfigHit {
    pub kind: WeakenedTestKind,
    /// Path relative to the analysis root.
    pub path: String,
    pub line: Option<u32>,
    pub evidence: String,
    pub message: String,
}

/// The base and head chains of one change.
pub struct ConfigSides {
    pub base: ConfigChain,
    pub head: ConfigChain,
}

impl ConfigSides {
    /// Whether the change touches a file of either chain.
    #[must_use]
    pub fn touched_by(&self, changed: &FxHashSet<PathBuf>) -> bool {
        self.base
            .files()
            .chain(self.head.files())
            .any(|file| changed.contains(file))
    }

    /// Every weakening of the change, with its location. `read_base` reads
    /// the base text of a head file that the base chain did not read.
    pub fn hits(
        &self,
        root: &Path,
        read_base: &mut dyn FnMut(&Path) -> Option<String>,
    ) -> Vec<ConfigHit> {
        let mut weakenings = super::rule_severity::rule_weakenings(&self.base, &self.head);
        weakenings.extend(ignore_weakenings(root, &self.base, &self.head));
        weakenings.extend(ignore_exports_used_in_file_weakenings(
            &self.base, &self.head,
        ));
        weakenings.extend(threshold_weakenings(&self.base, &self.head));
        let mut used: FxHashMap<PathBuf, FxHashSet<u32>> = FxHashMap::default();
        weakenings
            .into_iter()
            .filter_map(|weakening| self.locate(root, weakening, read_base, &mut used))
            .collect()
    }

    fn locate(
        &self,
        root: &Path,
        weakening: Weakening,
        read_base: &mut dyn FnMut(&Path) -> Option<String>,
        used: &mut FxHashMap<PathBuf, FxHashSet<u32>>,
    ) -> Option<ConfigHit> {
        let fallback = self.head.root().or_else(|| self.base.root());
        let target = [
            weakening.head_file.as_deref(),
            weakening.base_file.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find(|file| self.head.text(file).is_some() && self.changed(file, read_base))
        .or(fallback);
        // A side without a config file has no chain file, so the change
        // touches a chain only when one side has a root file.
        let target = target?;
        let head_text = self.head.text(target).unwrap_or("");
        let base_text = self.base_text(target, read_base);
        let added = added_lines(&base_text, head_text);
        let used_lines = used.entry(target.to_path_buf()).or_default();
        let mut line = find_line(&added, &weakening.line_match, used_lines);
        if line.is_none() && Some(target) == self.head.root() {
            line = added
                .iter()
                .find(|(line, text)| !used_lines.contains(line) && names_key(text, "extends"))
                .map(|(line, _)| *line);
        }
        if let Some(line) = line {
            used_lines.insert(line);
        }
        Some(ConfigHit {
            kind: weakening.kind,
            path: rel_path(target, root),
            line,
            evidence: weakening.evidence,
            message: weakening.message,
        })
    }

    /// The base text that a head file compares with. The head root config
    /// compares with the base root config, so a rename from `.fallowrc.json`
    /// to `fallow.toml` compares the two texts.
    fn base_text(&self, file: &Path, read_base: &mut dyn FnMut(&Path) -> Option<String>) -> String {
        if let Some(text) = self.base.text(file) {
            return text.to_owned();
        }
        if Some(file) == self.head.root()
            && let Some(text) = self.base.root().and_then(|root| self.base.text(root))
        {
            return text.to_owned();
        }
        read_base(file).unwrap_or_default()
    }

    fn changed(&self, file: &Path, read_base: &mut dyn FnMut(&Path) -> Option<String>) -> bool {
        self.head.text(file) != Some(self.base_text(file, read_base).as_str())
    }
}

/// The path of `file` relative to `root`. The loader also reads a config
/// file in a parent directory of the root, which gets a `../` path.
pub fn rel_path(file: &Path, root: &Path) -> String {
    if file.starts_with(root) {
        return crate::module_graph::relative_key_path(file, root);
    }
    let file_parts: Vec<Component<'_>> = file.components().collect();
    let root_parts: Vec<Component<'_>> = root.components().collect();
    let common = file_parts
        .iter()
        .zip(&root_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = vec!["..".to_owned(); root_parts.len() - common];
    parts.extend(
        file_parts[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

/// The first free added line that matches.
fn find_line(added: &[(u32, &str)], line_match: &LineMatch, used: &FxHashSet<u32>) -> Option<u32> {
    let free = |line: &u32| !used.contains(line);
    match line_match {
        LineMatch::Rule { key, head } => {
            let names_rule = |text: &str| names_key(text, key);
            let head_value = format!("\"{head}\"");
            added
                .iter()
                .find(|(line, text)| free(line) && names_rule(text) && text.contains(&head_value))
                .or_else(|| {
                    added
                        .iter()
                        .find(|(line, text)| free(line) && names_rule(text))
                })
                .map(|(line, _)| *line)
        }
        LineMatch::Quoted { key, texts } => {
            let holds = |text: &str, entry: &str| {
                // The comparison strips a leading `./`, so the line can hold
                // either form.
                let (negation, body) = entry
                    .strip_prefix('!')
                    .map_or(("", entry), |body| ("!", body));
                [
                    format!("\"{entry}\""),
                    format!("'{entry}'"),
                    format!("\"{negation}./{body}\""),
                    format!("'{negation}./{body}'"),
                ]
                .iter()
                .any(|form| text.contains(form))
            };
            // Three keys end in `ignore`, so a line that names every segment
            // of the key comes first, then a line that names the last one.
            let segments: Vec<&str> = key.split('.').collect();
            let last = segments.last().copied().unwrap_or(key);
            let names: [&[&str]; 3] = [&segments, &[last], &[]];
            names.iter().find_map(|names| {
                texts.iter().find_map(|entry| {
                    added
                        .iter()
                        .find(|(line, text)| {
                            free(line)
                                && names.iter().all(|name| names_key(text, name))
                                && holds(text, entry)
                        })
                        .map(|(line, _)| *line)
                })
            })
        }
        LineMatch::Key { key, value } => {
            let segments: Vec<&str> = key.split('.').collect();
            let last = segments.last().copied().unwrap_or(key);
            let names: [&[&str]; 2] = [&segments, &[last]];
            if let Some(value) = value
                && let Some(line) = names.iter().find_map(|names| {
                    added
                        .iter()
                        .find(|(line, text)| {
                            free(line)
                                && names.iter().all(|name| names_key(text, name))
                                && text.contains(value.as_str())
                        })
                        .map(|(line, _)| *line)
                })
            {
                return Some(line);
            }
            names.iter().find_map(|names| {
                added
                    .iter()
                    .find(|(line, text)| {
                        free(line) && names.iter().all(|name| names_key(text, name))
                    })
                    .map(|(line, _)| *line)
            })
        }
        LineMatch::None => None,
    }
}

/// What a new entry of a list key does to the analysis.
#[derive(Clone, Copy)]
enum Effect {
    /// The entry removes files from the analysis.
    Drop,
    /// The entry hides findings.
    Hide,
    /// The entry makes code count as used.
    Use,
}

impl Effect {
    fn message(self, evidence: &str) -> String {
        match self {
            Self::Drop => format!("The change removes paths from the analysis ({evidence})"),
            Self::Hide => format!("The change hides findings ({evidence})"),
            Self::Use => format!("The change makes more code count as used ({evidence})"),
        }
    }
}

/// One config key whose entries remove files or findings from the analysis.
struct ListKey {
    /// The name in the evidence, with a `.` between nested keys.
    name: &'static str,
    /// The object path of the key.
    path: &'static [&'static str],
    effect: Effect,
    /// Whether a `!` entry is an exception.
    negatable: bool,
}

const fn key(
    name: &'static str,
    path: &'static [&'static str],
    effect: Effect,
    negatable: bool,
) -> ListKey {
    ListKey {
        name,
        path,
        effect,
        negatable,
    }
}

/// The list keys that the detector compares. The `overrides` entries accept
/// only `files` and `rules`, so no list key is in an override.
const LIST_KEYS: &[ListKey] = &[
    key("ignorePatterns", &["ignorePatterns"], Effect::Drop, true),
    key(
        "ignoreWorkspaces",
        &["ignoreWorkspaces"],
        Effect::Drop,
        true,
    ),
    key("ignoreFindings", &["ignoreFindings"], Effect::Hide, true),
    key(
        "production.ignore",
        &["production", "ignore"],
        Effect::Drop,
        false,
    ),
    key("health.ignore", &["health", "ignore"], Effect::Drop, false),
    key(
        "duplication.ignore",
        &["duplication", "ignore"],
        Effect::Drop,
        false,
    ),
    key("entry", &["entry"], Effect::Use, false),
    key("supportEntry", &["supportEntry"], Effect::Use, false),
    key(
        "dynamicallyLoaded",
        &["dynamicallyLoaded"],
        Effect::Use,
        false,
    ),
    key(
        "contractConsumers",
        &["contractConsumers"],
        Effect::Use,
        false,
    ),
    key("publicPackages", &["publicPackages"], Effect::Use, false),
    key(
        "usedClassMembers",
        &["usedClassMembers"],
        Effect::Use,
        false,
    ),
    key(
        "ignoreDependencies",
        &["ignoreDependencies"],
        Effect::Hide,
        false,
    ),
    key("ignoreBinaries", &["ignoreBinaries"], Effect::Hide, false),
    key(
        "ignoreUnresolvedImports",
        &["ignoreUnresolvedImports"],
        Effect::Hide,
        false,
    ),
    key("ignoreExports", &["ignoreExports"], Effect::Hide, false),
    key(
        "ignoreCatalogReferences",
        &["ignoreCatalogReferences"],
        Effect::Hide,
        false,
    ),
    key(
        "ignoreDependencyOverrides",
        &["ignoreDependencyOverrides"],
        Effect::Hide,
        false,
    ),
    key(
        "duplication.ignoredClones",
        &["duplication", "ignoredClones"],
        Effect::Hide,
        false,
    ),
    key(
        "boundaries.coverage.allowUnmatched",
        &["boundaries", "coverage", "allowUnmatched"],
        Effect::Hide,
        false,
    ),
    key(
        "audit.approvedDependencies",
        &["audit", "approvedDependencies"],
        Effect::Hide,
        false,
    ),
];

/// The value that a source gives a nested key when it sets a parent key to a
/// value that is not an object. The loader merge replaces the parent object
/// then, so the nested list is empty.
static NOT_AN_OBJECT: Value = Value::Null;

/// The value of a nested key in one source, `None` when the source does not
/// set it.
pub(super) fn nested<'a>(map: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let (last, parents) = path.split_last()?;
    let mut current = map;
    for parent in parents {
        match current.get(*parent)? {
            Value::Object(inner) => current = inner,
            _ => return Some(&NOT_AN_OBJECT),
        }
    }
    current.get(*last)
}

/// A base revision can predate v4. Compare its duplication lists under the
/// current name so a section rename alone does not count as a new exclusion.
fn base_value<'a>(base: &'a ConfigChain, path: &[&str]) -> Lookup<'a> {
    base.lookup(|map| match path {
        ["duplication", field @ ..] if !map.contains_key("duplication") => map
            .get("duplicates")
            .and_then(Value::as_object)
            .and_then(|section| nested(section, field)),
        _ => nested(map, path),
    })
}

/// The entries of one list key, `None` when an opaque source can set it.
fn list_entries(value: &Lookup<'_>) -> Option<(Vec<Value>, Option<PathBuf>)> {
    match value {
        Lookup::Unknown => None,
        Lookup::Unset => Some((Vec::new(), None)),
        Lookup::Set { value, abs } => Some((
            value.as_array().map_or_default(|entries| {
                entries
                    .iter()
                    .map(|entry| match entry {
                        Value::String(text) => Value::String(normalize(text)),
                        other => other.clone(),
                    })
                    .collect()
            }),
            Some(abs.to_path_buf()),
        )),
    }
}

fn normalize(entry: &str) -> String {
    match entry.strip_prefix('!') {
        Some(body) => format!("!{}", body.strip_prefix("./").unwrap_or(body)),
        None => entry.strip_prefix("./").unwrap_or(entry).to_owned(),
    }
}

/// The test files that v3 left out of duplication with its built-in ignores.
/// V4 leaves them out through `duplication.tests.ignore`.
const DUPLICATION_TEST_PATTERNS: [&str; 4] = [
    "**/*.test.*",
    "**/*.spec.*",
    "**/__tests__/**",
    "**/__mocks__/**",
];

/// The built-in globs that hide paths on the base side for one key.
fn base_defaults(key: &ListKey, base: &ConfigChain) -> Vec<&'static str> {
    match key.name {
        "ignorePatterns" => fallow_config::DEFAULT_IGNORE_PATTERNS.to_vec(),
        "duplication.ignore" => {
            let is_off = |path: &[&str]| {
                matches!(
                    base_value(base, path),
                    Lookup::Set {
                        value: Value::Bool(false),
                        ..
                    }
                )
            };
            let defaults_off = is_off(&["duplication", "ignoreDefaults"]);
            let tests_read = if is_v3(base) {
                defaults_off
            } else {
                is_off(&["duplication", "tests", "ignore"])
            };
            let mut patterns = Vec::new();
            if !defaults_off {
                patterns.extend_from_slice(crate::duplication::DUPLICATION_DEFAULT_IGNORES);
            }
            if !tests_read {
                patterns.extend(DUPLICATION_TEST_PATTERNS);
            }
            patterns
        }
        _ => Vec::new(),
    }
}

/// New or broader entries of each list key, and removed `!` exceptions.
fn ignore_weakenings(root: &Path, base: &ConfigChain, head: &ConfigChain) -> Vec<Weakening> {
    let mut changes = Vec::new();
    for key in LIST_KEYS {
        let (Some((base_entries, base_file)), Some((head_entries, head_file))) = (
            list_entries(&base_value(base, key.path)),
            list_entries(&head.lookup(|map| nested(map, key.path))),
        ) else {
            continue;
        };
        let base_list = IgnoreList::new(key, &base_entries);
        let head_list = IgnoreList::new(key, &head_entries);
        let defaults = base_defaults(key, base);
        let mut entry_changes = list_changes(key.name, &defaults, &base_list, &head_list);
        if key.name == "ignoreWorkspaces" {
            append_workspace_exception_weakenings(
                root,
                head,
                (&base_entries, &head_entries),
                (&base_list, &head_list),
                &mut entry_changes,
            );
        }
        changes.extend(
            entry_changes
                .into_iter()
                .map(|(evidence, line_match)| Weakening {
                    kind: WeakenedTestKind::IgnorePattern,
                    message: key.effect.message(&evidence),
                    evidence,
                    head_file: head_file.clone(),
                    base_file: base_file.clone(),
                    line_match,
                }),
        );
    }
    changes
}

/// Detect removed `!` exceptions in `ignoreWorkspaces` that newly exclude a
/// workspace across the name/path namespaces (for example removing `!@app/api`
/// when `services/*` matches `services/api`, whose syntactic string check
/// `is_covered("@app/api", ["services/*"])` is false).
fn append_workspace_exception_weakenings(
    root: &Path,
    head: &ConfigChain,
    (base_entries, head_entries): (&[Value], &[Value]),
    (base_list, head_list): (&IgnoreList<'_>, &IgnoreList<'_>),
    changes: &mut Vec<(String, LineMatch)>,
) {
    let removed_exceptions: Vec<&str> = base_list
        .kept
        .iter()
        .copied()
        .filter(|entry| !head_list.kept.contains(entry))
        .filter(|entry| {
            let evidence = format!("ignoreWorkspaces: - !{entry}");
            !changes.iter().any(|(existing, _)| existing == &evidence)
        })
        .collect();
    if removed_exceptions.is_empty() || head_list.hidden.is_empty() {
        return;
    }
    let head_ws_patterns: Vec<String> = list_entries(
        &head.lookup(|map| nested(map, &["workspaces", "patterns"])),
    )
    .map_or_default(|(entries, _)| {
        entries
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    });
    let workspaces = fallow_config::discover_workspaces_with_patterns(root, &head_ws_patterns);
    if workspaces.is_empty() {
        return;
    }
    let base_raw: Vec<String> = base_entries
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let head_raw: Vec<String> = head_entries
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let base_matcher = fallow_config::IgnoreWorkspacesMatcher::compile(&base_raw);
    let head_matcher = fallow_config::IgnoreWorkspacesMatcher::compile(&head_raw);
    let newly_excluded: Vec<&fallow_config::WorkspaceInfo> = workspaces
        .iter()
        .filter(|ws| {
            !base_matcher.matches_workspace(root, ws) && head_matcher.matches_workspace(root, ws)
        })
        .collect();
    if newly_excluded.is_empty() {
        return;
    }
    for entry in removed_exceptions {
        let entry_matcher = fallow_config::IgnoreWorkspacesMatcher::compile(&[entry.to_owned()]);
        if newly_excluded
            .iter()
            .any(|ws| entry_matcher.matches_workspace(root, ws))
        {
            changes.push((format!("ignoreWorkspaces: - !{entry}"), LineMatch::None));
        }
    }
}

/// The entries of one ignore list.
struct IgnoreList<'a> {
    /// The positive string entries.
    hidden: Vec<&'a str>,
    /// The bodies of the `!` entries.
    kept: Vec<&'a str>,
    /// The object entries, such as an `ignoreExports` rule.
    objects: Vec<&'a Map<String, Value>>,
    /// An `ignoreFindings` list of only `!` entries hides every path outside
    /// them.
    hides_rest: bool,
}

impl<'a> IgnoreList<'a> {
    fn new(key: &ListKey, entries: &'a [Value]) -> Self {
        let mut hidden = Vec::new();
        let mut kept = Vec::new();
        let mut objects = Vec::new();
        for entry in entries {
            match entry {
                Value::String(text) => match text.strip_prefix('!').filter(|_| key.negatable) {
                    Some(body) => kept.push(body),
                    None => hidden.push(text.as_str()),
                },
                Value::Object(object) => objects.push(object),
                _ => {}
            }
        }
        let hides_rest = key.name == "ignoreFindings"
            && hidden.is_empty()
            && objects.is_empty()
            && !kept.is_empty();
        Self {
            hidden,
            kept,
            objects,
            hides_rest,
        }
    }
}

/// The evidence and the line match of each change that hides more paths.
///
/// A base `ignoreFindings` list of only `!` entries hides every path outside
/// them. A head list with a positive entry hides only the paths of its
/// positive entries outside the same exceptions, so a new positive entry does
/// not hide more.
fn list_changes(
    key: &'static str,
    defaults: &[&str],
    base: &IgnoreList<'_>,
    head: &IgnoreList<'_>,
) -> Vec<(String, LineMatch)> {
    if let Some(first) = head
        .kept
        .first()
        .filter(|_| head.hides_rest && !base.hides_rest)
    {
        return vec![(
            format!("{key}: + !{first} (hides every other path)"),
            LineMatch::Quoted {
                key,
                texts: vec![format!("!{first}")],
            },
        )];
    }
    let mut changes = Vec::new();
    if !base.hides_rest {
        let base_matchers = matchers(&base.hidden, defaults);
        changes.extend(
            head.hidden
                .iter()
                .filter(|entry| !base.hidden.contains(entry) && !is_covered(entry, &base_matchers))
                .map(|entry| {
                    (
                        format!("{key}: + {entry}"),
                        LineMatch::Quoted {
                            key,
                            texts: vec![(*entry).to_owned()],
                        },
                    )
                }),
        );
        changes.extend(
            head.objects
                .iter()
                .filter(|object| !object_is_covered(object, base, &base_matchers))
                .map(|object| {
                    let text = Value::Object((*object).clone()).to_string();
                    (
                        format!("{key}: + {text}"),
                        LineMatch::Quoted {
                            key,
                            texts: object_strings(object),
                        },
                    )
                }),
        );
    }
    // A removed `!` exception hides its paths only when a head entry or a
    // default still matches them.
    let head_matchers = matchers(&head.hidden, defaults);
    changes.extend(
        base.kept
            .iter()
            .filter(|entry| !head.kept.contains(entry))
            .filter(|entry| head.hides_rest || is_covered(entry, &head_matchers))
            .map(|entry| (format!("{key}: - !{entry}"), LineMatch::None)),
    );
    changes
}

/// Whether the base list already hides every path or name of a head object.
/// A `usedClassMembers` rule for some classes is also covered when base
/// names cover each of its members. The check compares one base object at a
/// time, so a head object that joins two base objects reports.
fn object_is_covered(
    object: &Map<String, Value>,
    base: &IgnoreList<'_>,
    base_matchers: &[PathMatcher],
) -> bool {
    if base.objects.iter().any(|base| object_covers(base, object)) {
        return true;
    }
    object
        .get("members")
        .and_then(Value::as_array)
        .is_some_and(|members| {
            members.iter().all(|member| {
                member
                    .as_str()
                    .is_some_and(|name| is_covered(name, base_matchers))
            })
        })
}

/// Whether the base object hides every path or name of the head object. Each
/// base field must be in the head object with a value that the base value
/// covers. A field that only the head object has narrows it. Metadata-only
/// `reason` fields are ignored so editing a review note never trips a gate.
fn object_covers(base: &Map<String, Value>, head: &Map<String, Value>) -> bool {
    base.iter()
        .filter(|(field, _)| field.as_str() != "reason")
        .all(|(field, value)| {
            head.get(field)
                .is_some_and(|head| value_covers(field, value, head))
        })
}

/// The object fields that the loader matches as globs. The loader matches
/// the other string fields, such as `package` and `extends`, exactly.
const GLOB_FIELDS: &[&str] = &["file", "consumer"];

/// A base string covers a head string that it equals, or that it matches as
/// a glob in a glob field. A base array covers a head array when it covers
/// each head item. Array items are names or name globs, such as `exports`
/// and `members`.
fn value_covers(field: &str, base: &Value, head: &Value) -> bool {
    match (base, head) {
        (Value::String(base), Value::String(head)) => {
            base == head
                || (GLOB_FIELDS.contains(&field) && is_covered(head, &matchers(&[base], &[])))
        }
        (Value::Array(base), Value::Array(head)) => head.iter().all(|head| {
            base.iter().any(|base| match (base, head) {
                (Value::String(base), Value::String(head)) => {
                    base == head || is_covered(head, &matchers(&[base], &[]))
                }
                _ => base == head,
            })
        }),
        _ => base == head,
    }
}

/// The string values of an object, in field order, to find its added line.
fn object_strings(object: &Map<String, Value>) -> Vec<String> {
    let mut strings = Vec::new();
    for value in object.values() {
        match value {
            Value::String(text) => strings.push(text.clone()),
            Value::Array(items) => {
                strings.extend(items.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            _ => {}
        }
    }
    strings
}

pub(super) fn compile_matchers(globs: &[&str]) -> Vec<PathMatcher> {
    matchers(globs, &[])
}

pub(super) fn glob_is_covered(entry: &str, globs: &[PathMatcher]) -> bool {
    is_covered(entry, globs)
}

fn matchers(globs: &[&str], defaults: &[&str]) -> Vec<PathMatcher> {
    globs
        .iter()
        .chain(defaults)
        .filter_map(|glob| fallow_config::compile_path_glob(glob).ok())
        .filter_map(|glob| fallow_config::try_compile_matcher(&glob).ok())
        .collect()
}

/// Whether one glob of `globs` matches every path of `entry`. The check
/// builds sample paths from `entry`: a `**` becomes zero, one and two sample
/// segments, and a `*` becomes one sample segment. A glob that matches every
/// sample covers the entry. The check is a heuristic. An entry with other
/// glob syntax is never covered, so it reports.
fn is_covered(entry: &str, globs: &[PathMatcher]) -> bool {
    if entry.contains(['?', '[', ']', '{', '}', '\\']) {
        return false;
    }
    let one = SAMPLE_SEGMENT.to_owned();
    let two = format!("{SAMPLE_SEGMENT}/{SAMPLE_SEGMENT}");
    let mut samples: Vec<String> = [one.as_str(), two.as_str()]
        .iter()
        .map(|segments| entry.replace("**", segments).replace('*', SAMPLE_SEGMENT))
        .collect();
    if entry.contains("**/") {
        samples.push(entry.replace("**/", "").replace('*', SAMPLE_SEGMENT));
    }
    globs
        .iter()
        .any(|glob| samples.iter().all(|sample| glob.is_match(sample)))
}

const fn same_file_ignore_flags(cfg: fallow_config::IgnoreExportsUsedInFileConfig) -> [bool; 4] {
    let test_only = cfg.for_test_only_exports();
    [
        cfg.suppresses(false),
        cfg.suppresses(true),
        test_only.suppresses(false),
        test_only.suppresses(true),
    ]
}

/// Resolve `ignoreExportsUsedInFile` across a chain in merge order, returning
/// `None` when an opaque source can affect the value or the value is invalid.
fn resolve_ignore_exports_used_in_file(
    chain: &ConfigChain,
) -> Option<(
    fallow_config::IgnoreExportsUsedInFileConfig,
    Option<PathBuf>,
)> {
    let mut known = true;
    let mut merged: Option<Value> = None;
    let mut last_file: Option<PathBuf> = None;
    for source in chain.ordered_sources() {
        let Some((abs, map)) = source else {
            known = false;
            merged = None;
            continue;
        };
        let Some(value) = map.get("ignoreExportsUsedInFile") else {
            continue;
        };
        last_file = Some(abs.to_path_buf());
        match value {
            Value::Object(obj) => {
                if !known {
                    continue;
                }
                if let Some(Value::Object(existing)) = merged.as_mut() {
                    for (k, v) in obj {
                        existing.insert(k.clone(), v.clone());
                    }
                } else {
                    merged = Some(Value::Object(obj.clone()));
                }
            }
            other => {
                known = true;
                merged = Some(other.clone());
            }
        }
    }
    if !known {
        return None;
    }
    match merged {
        None => Some((
            fallow_config::IgnoreExportsUsedInFileConfig::default(),
            None,
        )),
        Some(value) => serde_json::from_value(value)
            .ok()
            .map(|cfg| (cfg, last_file)),
    }
}

/// Report when `ignoreExportsUsedInFile` enables same-file export suppression
/// for any rule or export kind that base did not suppress.
fn ignore_exports_used_in_file_weakenings(
    base: &ConfigChain,
    head: &ConfigChain,
) -> Vec<Weakening> {
    let (Some((base_cfg, base_file)), Some((head_cfg, head_file))) = (
        resolve_ignore_exports_used_in_file(base),
        resolve_ignore_exports_used_in_file(head),
    ) else {
        return Vec::new();
    };
    let [b_val, b_type, b_test_val, b_test_type] = same_file_ignore_flags(base_cfg);
    let [h_val, h_type, h_test_val, h_test_type] = same_file_ignore_flags(head_cfg);
    let val_added = !b_val && h_val;
    let type_added = !b_type && h_type;
    let test_val_added = !b_test_val && h_test_val;
    let test_type_added = !b_test_type && h_test_type;
    let all_added = val_added && type_added && test_val_added && test_type_added;
    let mut parts = Vec::new();
    if val_added {
        parts.push("unusedExports");
    }
    if type_added {
        parts.push("type");
    }
    if test_val_added || (test_type_added && !type_added) {
        parts.push("testOnlyExports");
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let evidence = if all_added {
        "ignoreExportsUsedInFile: false -> true".to_owned()
    } else {
        format!("ignoreExportsUsedInFile: + {}", parts.join(", "))
    };
    vec![Weakening {
        kind: WeakenedTestKind::IgnorePattern,
        message: Effect::Hide.message(&evidence),
        evidence,
        head_file,
        base_file,
        line_match: LineMatch::Key {
            key: "ignoreExportsUsedInFile",
            value: Some("true".to_owned()),
        },
    }]
}

/// Fallow config numeric thresholds that became less strict between `base` and
/// `head` (`health.maxFileLines`, `health.thresholdOverrides[].maxFileLines`,
/// and `duplication.{threshold,minTokens,minLines,minOccurrences}`).
fn threshold_weakenings(base: &ConfigChain, head: &ConfigChain) -> Vec<Weakening> {
    let mut changes = max_file_lines_weakenings(base, head);
    changes.extend(duplication_threshold_weakenings(base, head));
    changes
}

fn threshold_message(evidence: &str) -> String {
    format!("The change makes a threshold less strict ({evidence})")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineCeiling {
    Disabled,
    Limit(u64),
}

impl LineCeiling {
    const fn from_raw(value: u64) -> Self {
        if value == 0 {
            Self::Disabled
        } else {
            Self::Limit(value)
        }
    }

    const fn limit(self) -> Option<u64> {
        match self {
            Self::Disabled => None,
            Self::Limit(n) => Some(n),
        }
    }

    const fn weakened_to(self, head: Self) -> bool {
        match (self, head) {
            (Self::Limit(_), Self::Disabled) => true,
            (Self::Limit(b), Self::Limit(h)) => h > b,
            (Self::Disabled, _) => false,
        }
    }

    fn display(self) -> String {
        match self {
            Self::Limit(n) => n.to_string(),
            Self::Disabled => "0 (disabled)".to_owned(),
        }
    }

    fn scalar_text(self) -> String {
        match self {
            Self::Limit(n) => n.to_string(),
            Self::Disabled => "0".to_owned(),
        }
    }
}

/// Resolve an optional positive ceiling (`0` or unset means disabled).
/// Returns `None` when unknown or invalid.
fn resolve_max_file_lines(lookup: &Lookup<'_>) -> Option<(LineCeiling, Option<PathBuf>)> {
    match lookup {
        Lookup::Unknown => None,
        Lookup::Unset => Some((LineCeiling::Disabled, None)),
        Lookup::Set { value, abs } => match value {
            Value::Null => Some((LineCeiling::Disabled, Some(abs.to_path_buf()))),
            Value::Number(num) => {
                let n = num.as_u64()?;
                Some((LineCeiling::from_raw(n), Some(abs.to_path_buf())))
            }
            _ => None,
        },
    }
}

struct MaxFileLinesOverride {
    files: Vec<String>,
    ceiling: LineCeiling,
}

fn parse_max_file_lines_overrides(
    chain: &ConfigChain,
) -> Option<(Vec<MaxFileLinesOverride>, Option<PathBuf>)> {
    match chain.lookup(|map| nested(map, &["health", "thresholdOverrides"])) {
        Lookup::Unknown => None,
        Lookup::Unset => Some((Vec::new(), None)),
        Lookup::Set { value, abs } => {
            let entries = value.as_array().map_or_default(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let max = item.get("maxFileLines")?.as_u64()?;
                        let mut files: Vec<String> = item
                            .get("files")?
                            .as_array()?
                            .iter()
                            .filter_map(|glob| glob.as_str().map(str::to_owned))
                            .collect();
                        files.sort();
                        (!files.is_empty()).then_some(MaxFileLinesOverride {
                            files,
                            ceiling: LineCeiling::from_raw(max),
                        })
                    })
                    .collect()
            });
            Some((entries, Some(abs.to_path_buf())))
        }
    }
}

fn override_files_covered_by(needle: &[String], haystack: &[String]) -> bool {
    if needle == haystack {
        return true;
    }
    if needle.is_empty() || haystack.is_empty() {
        return false;
    }
    let refs: Vec<&str> = haystack.iter().map(String::as_str).collect();
    let compiled = compile_matchers(&refs);
    needle
        .iter()
        .all(|glob| haystack.contains(glob) || glob_is_covered(glob, &compiled))
}

fn effective_max_file_lines_override(
    overrides: &[MaxFileLinesOverride],
    target_files: &[String],
) -> Option<LineCeiling> {
    overrides
        .iter()
        .rev()
        .find(|entry| override_files_covered_by(target_files, &entry.files))
        .map(|entry| entry.ceiling)
}

fn max_file_lines_weakenings(base: &ConfigChain, head: &ConfigChain) -> Vec<Weakening> {
    let mut changes = Vec::new();
    let base_top =
        resolve_max_file_lines(&base.lookup(|map| nested(map, &["health", "maxFileLines"])));
    let head_top =
        resolve_max_file_lines(&head.lookup(|map| nested(map, &["health", "maxFileLines"])));
    let (Some((base_ceiling, base_top_file)), Some((head_ceiling, head_top_file))) =
        (base_top, head_top)
    else {
        return changes;
    };
    if base_ceiling.weakened_to(head_ceiling)
        && let Some(b) = base_ceiling.limit()
    {
        let evidence = format!("health.maxFileLines: {b} -> {}", head_ceiling.display());
        changes.push(Weakening {
            kind: WeakenedTestKind::CoverageThreshold,
            message: threshold_message(&evidence),
            evidence,
            head_file: head_top_file.clone(),
            base_file: base_top_file.clone(),
            line_match: LineMatch::Key {
                key: "health.maxFileLines",
                value: Some(head_ceiling.scalar_text()),
            },
        });
    }
    let (Some((base_overrides, base_ov_file)), Some((head_overrides, head_ov_file))) = (
        parse_max_file_lines_overrides(base),
        parse_max_file_lines_overrides(head),
    ) else {
        return changes;
    };
    append_max_file_lines_override_weakenings(
        (
            &base_overrides,
            base_ceiling,
            base_ov_file.as_ref(),
            base_top_file.as_ref(),
        ),
        (
            &head_overrides,
            head_ceiling,
            head_ov_file.as_ref(),
            head_top_file.as_ref(),
        ),
        &mut changes,
    );
    changes
}

fn is_line_ceiling_glob_shadowed(later: &[MaxFileLinesOverride], glob: &String) -> bool {
    let single = std::slice::from_ref(glob);
    later
        .iter()
        .any(|entry| override_files_covered_by(single, &entry.files))
}

fn append_max_file_lines_override_weakenings(
    (base_overrides, base_ceiling, base_ov_file, base_top_file): (
        &[MaxFileLinesOverride],
        LineCeiling,
        Option<&PathBuf>,
        Option<&PathBuf>,
    ),
    (head_overrides, head_ceiling, head_ov_file, head_top_file): (
        &[MaxFileLinesOverride],
        LineCeiling,
        Option<&PathBuf>,
        Option<&PathBuf>,
    ),
    changes: &mut Vec<Weakening>,
) {
    let mut forward_reported: Vec<String> = Vec::new();
    for (head_idx, entry) in head_overrides.iter().enumerate() {
        let later_head = &head_overrides[head_idx + 1..];
        let mut weakened_by_base: Vec<(u64, Vec<String>)> = Vec::new();
        for glob in &entry.files {
            if is_line_ceiling_glob_shadowed(later_head, glob) {
                continue;
            }
            let single = std::slice::from_ref(glob);
            let base_eff =
                effective_max_file_lines_override(base_overrides, single).unwrap_or(base_ceiling);
            if base_eff.weakened_to(entry.ceiling)
                && let Some(b) = base_eff.limit()
            {
                forward_reported.push(glob.clone());
                if let Some((_, globs)) = weakened_by_base.iter_mut().find(|(v, _)| *v == b) {
                    globs.push(glob.clone());
                } else {
                    weakened_by_base.push((b, vec![glob.clone()]));
                }
            }
        }
        for (b, globs) in weakened_by_base {
            let evidence = format!(
                "health.maxFileLines: {b} -> {} for {}",
                entry.ceiling.display(),
                globs.join(", ")
            );
            changes.push(Weakening {
                kind: WeakenedTestKind::CoverageThreshold,
                message: threshold_message(&evidence),
                evidence,
                head_file: head_ov_file.cloned(),
                base_file: base_ov_file.or(base_top_file).cloned(),
                line_match: LineMatch::Key {
                    key: "maxFileLines",
                    value: Some(entry.ceiling.scalar_text()),
                },
            });
        }
    }
    append_removed_max_file_lines_overrides(
        (base_overrides, base_ov_file),
        (head_overrides, head_ceiling, head_ov_file, head_top_file),
        &forward_reported,
        changes,
    );
}

fn append_removed_max_file_lines_overrides(
    (base_overrides, base_ov_file): (&[MaxFileLinesOverride], Option<&PathBuf>),
    (head_overrides, head_ceiling, head_ov_file, head_top_file): (
        &[MaxFileLinesOverride],
        LineCeiling,
        Option<&PathBuf>,
        Option<&PathBuf>,
    ),
    forward_reported: &[String],
    changes: &mut Vec<Weakening>,
) {
    for (idx, base_entry) in base_overrides.iter().enumerate() {
        let Some(b) = base_entry.ceiling.limit() else {
            continue;
        };
        let later_base = &base_overrides[idx + 1..];
        let mut uncovered: Vec<(LineCeiling, Vec<String>)> = Vec::new();
        for glob in &base_entry.files {
            if is_line_ceiling_glob_shadowed(later_base, glob) {
                continue;
            }
            let single = std::slice::from_ref(glob);
            let head_eff =
                effective_max_file_lines_override(head_overrides, single).unwrap_or(head_ceiling);
            if !base_entry.ceiling.weakened_to(head_eff)
                || forward_reported
                    .iter()
                    .any(|file| override_files_covered_by(single, std::slice::from_ref(file)))
            {
                continue;
            }
            if let Some((_, globs)) = uncovered.iter_mut().find(|(c, _)| *c == head_eff) {
                globs.push(glob.clone());
            } else {
                uncovered.push((head_eff, vec![glob.clone()]));
            }
        }
        for (head_eff, globs) in uncovered {
            let evidence = format!(
                "health.maxFileLines: {b} -> {} for {}",
                head_eff.display(),
                globs.join(", ")
            );
            changes.push(Weakening {
                kind: WeakenedTestKind::CoverageThreshold,
                message: threshold_message(&evidence),
                evidence,
                head_file: head_ov_file.or(head_top_file).cloned(),
                base_file: base_ov_file.cloned(),
                line_match: LineMatch::None,
            });
        }
    }
}

fn resolve_optional_f64(lookup: &Lookup<'_>) -> Option<(Option<f64>, Option<PathBuf>)> {
    match lookup {
        Lookup::Unknown => None,
        Lookup::Unset => Some((None, None)),
        Lookup::Set { value, abs } => match value {
            Value::Null => Some((None, Some(abs.to_path_buf()))),
            Value::Number(num) => {
                let n = num.as_f64().filter(|n| n.is_finite())?;
                Some((Some(n), Some(abs.to_path_buf())))
            }
            _ => None,
        },
    }
}

fn resolve_u64_default(lookup: &Lookup<'_>, default: u64) -> Option<(u64, Option<PathBuf>)> {
    match lookup {
        Lookup::Unknown => None,
        Lookup::Unset => Some((default, None)),
        Lookup::Set { value, abs } => match value {
            Value::Null => Some((default, Some(abs.to_path_buf()))),
            Value::Number(num) => Some((num.as_u64()?, Some(abs.to_path_buf()))),
            _ => None,
        },
    }
}

fn duplication_threshold_weakenings(base: &ConfigChain, head: &ConfigChain) -> Vec<Weakening> {
    let mut changes = Vec::new();
    let base_v3 = is_v3(base);
    let base_threshold = resolve_optional_f64(&base_value(base, &["duplication", "threshold"]))
        .map(|(val, file)| (val.filter(|&n| !(base_v3 && n == 0.0)), file));
    let head_threshold =
        resolve_optional_f64(&head.lookup(|map| nested(map, &["duplication", "threshold"])));
    if let (Some((Some(b), base_file)), Some((head_val, head_file))) =
        (base_threshold, head_threshold)
    {
        let weakened = match head_val {
            None => Some((
                "duplication.threshold",
                format!("duplication.threshold: {b} -> off"),
                LineMatch::None,
            )),
            Some(h) if h > b => Some((
                "duplication.threshold",
                format!("duplication.threshold: {b} -> {h}"),
                LineMatch::Key {
                    key: "duplication.threshold",
                    value: Some(h.to_string()),
                },
            )),
            Some(_) => None,
        };
        if let Some((_, evidence, line_match)) = weakened {
            changes.push(Weakening {
                kind: WeakenedTestKind::CoverageThreshold,
                message: threshold_message(&evidence),
                evidence,
                head_file,
                base_file,
                line_match,
            });
        }
    }
    for (name, field, default) in [
        ("duplication.minTokens", "minTokens", 50_u64),
        ("duplication.minLines", "minLines", 5_u64),
        ("duplication.minOccurrences", "minOccurrences", 2_u64),
    ] {
        let path = ["duplication", field];
        let (Some((b, base_file)), Some((h, head_file))) = (
            resolve_u64_default(&base_value(base, &path), default),
            resolve_u64_default(&head.lookup(|map| nested(map, &path)), default),
        ) else {
            continue;
        };
        if h > b {
            let evidence = format!("{name}: {b} -> {h}");
            changes.push(Weakening {
                kind: WeakenedTestKind::CoverageThreshold,
                message: threshold_message(&evidence),
                evidence,
                head_file,
                base_file,
                line_match: LineMatch::Key {
                    key: name,
                    value: Some(h.to_string()),
                },
            });
        }
    }
    changes
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    /// The hits of a change of one config file, with line 0 for no line.
    pub fn single_file_hits(base: &str, head: &str) -> Vec<(u32, String)> {
        let root = Path::new("/r");
        let file = root.join(".fallowrc.json");
        let (Some(base), Some(head)) = (
            ConfigChain::from_text(&file, base),
            ConfigChain::from_text(&file, head),
        ) else {
            return Vec::new();
        };
        let sides = ConfigSides { base, head };
        sides
            .hits(root, &mut |_| None)
            .into_iter()
            .map(|hit| (hit.line.unwrap_or(0), hit.evidence))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::test_support::single_file_hits;

    #[test]
    fn a_config_glob_that_does_not_compile_gives_no_matcher() {
        let nested = format!("{}b{}", "a{".repeat(130), "}".repeat(130));
        assert_eq!(super::matchers(&[nested.as_str(), "src/**"], &[]).len(), 1);
    }

    #[test]
    fn a_file_above_the_root_gets_a_parent_path() {
        assert_eq!(
            super::rel_path(
                Path::new("/repo/.fallowrc.json"),
                Path::new("/repo/packages/app")
            ),
            "../../.fallowrc.json"
        );
        assert_eq!(
            super::rel_path(Path::new("/repo/app/cfg/a.json"), Path::new("/repo/app")),
            "cfg/a.json"
        );
    }

    #[test]
    fn the_v3_test_patterns_hide_nothing_new() {
        let patterns =
            r#""ignore": ["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/__mocks__/**"]"#;
        let head = format!(
            r#"{{"duplication": {{"threshold": 5, "tests": {{"ignore": false}}, {patterns}}}}}"#
        );
        for base in [
            r#"{"duplicates": {"threshold": 5}}"#,
            r#"{"duplication": {"threshold": 5}}"#,
        ] {
            assert_eq!(single_file_hits(base, &head), [], "{base}");
        }
        // These configs analyze test files, so the patterns hide them.
        for base in [
            r#"{"duplicates": {"ignoreDefaults": false}}"#,
            r#"{"duplication": {"tests": {"ignore": false}}}"#,
        ] {
            assert_eq!(single_file_hits(base, &head).len(), 4, "{base}");
        }
    }

    #[test]
    fn a_new_ignore_entry_reports_on_its_line() {
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["dist/**"]}"#,
                "{\n  \"ignorePatterns\": [\"dist/**\",\n    \"src/a.test.ts\"]\n}\n"
            ),
            vec![(3, "ignorePatterns: + src/a.test.ts".to_owned())]
        );
    }

    #[test]
    fn a_narrower_equal_or_removed_entry_does_not_report() {
        let base = r#"{"ignorePatterns": ["src/**", "lib/*.ts"], "ignoreFindings": ["a/**"]}"#;
        for head in [
            r#"{"ignorePatterns": ["src/legacy/**", "lib/*.ts"], "ignoreFindings": ["a/**"]}"#,
            r#"{"ignorePatterns": ["./src/**", "src/a/*.test.ts"], "ignoreFindings": ["a/b/**"]}"#,
            r#"{"ignorePatterns": [], "ignoreFindings": ["a/**", "!a/keep.ts"]}"#,
            "{}",
        ] {
            assert!(single_file_hits(base, head).is_empty(), "{head}");
        }
    }

    #[test]
    fn a_dot_slash_entry_reports_on_its_line() {
        assert_eq!(
            single_file_hits("{}", "{\"ignorePatterns\": [\n\"./src/a.test.ts\"\n]}"),
            vec![(2, "ignorePatterns: + src/a.test.ts".to_owned())]
        );
    }

    #[test]
    fn a_broader_entry_reports() {
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["src/*"]}"#,
                r#"{"ignorePatterns": ["src/**"]}"#
            ),
            vec![(1, "ignorePatterns: + src/**".to_owned())]
        );
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["src/a.ts"]}"#,
                r#"{"ignorePatterns": ["src/*.ts"]}"#
            ),
            vec![(1, "ignorePatterns: + src/*.ts".to_owned())]
        );
    }

    #[test]
    fn a_new_entry_that_a_default_covers_does_not_report() {
        assert!(
            single_file_hits(
                "{}",
                r#"{"ignorePatterns": ["dist/**", "src/**/*.min.js"]}"#
            )
            .is_empty()
        );
        assert_eq!(
            single_file_hits("{}", r#"{"ignoreFindings": ["dist/**"]}"#),
            vec![(1, "ignoreFindings: + dist/**".to_owned())]
        );
    }

    #[test]
    fn a_glob_that_misses_a_shallow_path_does_not_cover() {
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["src/*/*"]}"#,
                r#"{"ignorePatterns": ["src/**"]}"#
            ),
            vec![(1, "ignorePatterns: + src/**".to_owned())]
        );
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["src/*/**"]}"#,
                r#"{"ignorePatterns": ["src/**/*.ts"]}"#
            ),
            vec![(1, "ignorePatterns: + src/**/*.ts".to_owned())]
        );
    }

    #[test]
    fn an_exception_removed_with_its_entry_does_not_report() {
        for head in [
            r#"{"ignorePatterns": []}"#,
            r#"{"ignorePatterns": ["lib/**"]}"#,
            r#"{"ignoreFindings": ["lib/**"]}"#,
        ] {
            let base = r#"{"ignorePatterns": ["src/**", "!src/keep/**"], "ignoreFindings": ["src/**", "!src/keep/**"]}"#;
            let hits = single_file_hits(base, head);
            assert!(
                hits.iter().all(|(_, evidence)| !evidence.contains(" - !")),
                "{head}: {hits:?}"
            );
        }
    }

    #[test]
    fn a_removed_exception_of_a_default_or_an_only_exceptions_list_reports() {
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["!src/coverage/**"]}"#,
                r#"{"ignorePatterns": []}"#
            ),
            vec![(0, "ignorePatterns: - !src/coverage/**".to_owned())]
        );
        assert_eq!(
            single_file_hits(
                r#"{"ignoreFindings": ["!src/a/**", "!src/b/**"]}"#,
                r#"{"ignoreFindings": ["!src/a/**"]}"#
            ),
            vec![(0, "ignoreFindings: - !src/b/**".to_owned())]
        );
    }

    #[test]
    fn a_removed_exception_reports_without_a_line() {
        assert_eq!(
            single_file_hits(
                r#"{"ignorePatterns": ["src/**", "!src/keep/**"]}"#,
                r#"{"ignorePatterns": ["src/**"]}"#
            ),
            vec![(0, "ignorePatterns: - !src/keep/**".to_owned())]
        );
        assert_eq!(
            single_file_hits(
                r#"{"ignoreWorkspaces": ["services/*", "!services/gateway"]}"#,
                r#"{"ignoreWorkspaces": ["services/*", "infra/cdk"]}"#
            ),
            vec![
                (1, "ignoreWorkspaces: + infra/cdk".to_owned()),
                (0, "ignoreWorkspaces: - !services/gateway".to_owned()),
            ]
        );
    }

    #[test]
    fn an_ignore_findings_list_of_only_exceptions_hides_the_rest() {
        assert_eq!(
            single_file_hits("{}", "{\"ignoreFindings\": [\n\"!src/core/**\"\n]}"),
            vec![(
                2,
                "ignoreFindings: + !src/core/** (hides every other path)".to_owned()
            )]
        );
        assert!(
            single_file_hits(
                r#"{"ignoreFindings": ["!src/core/**"]}"#,
                r#"{"ignoreFindings": ["!src/core/**", "!src/api/**"]}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn an_opaque_extends_target_hides_the_ignore_list() {
        assert!(
            single_file_hits(
                r#"{"extends": "npm:@acme/c"}"#,
                r#"{"extends": "npm:@acme/c", "rules": {}}"#
            )
            .is_empty()
        );
        assert_eq!(
            single_file_hits(
                r#"{"extends": "npm:@acme/c", "ignorePatterns": []}"#,
                r#"{"extends": "npm:@acme/c", "ignorePatterns": ["gen/**"]}"#
            ),
            vec![(1, "ignorePatterns: + gen/**".to_owned())]
        );
    }

    #[test]
    fn a_new_entry_in_a_name_list_reports_and_a_covered_one_does_not() {
        assert_eq!(
            single_file_hits(
                r#"{"ignoreBinaries": ["xcrun*"], "publicPackages": ["@acme/*"]}"#,
                r#"{"ignoreBinaries": ["xcrun-sim", "tailscale"], "publicPackages": ["@acme/ui"]}"#
            ),
            vec![(1, "ignoreBinaries: + tailscale".to_owned())]
        );
    }

    #[test]
    fn an_object_entry_reports_unless_a_base_object_covers_it() {
        let base = r#"{"ignoreCatalogReferences": [{"package": "react", "catalog": "next"}], "usedClassMembers": ["agInit"]}"#;
        assert!(
            single_file_hits(
                base,
                r#"{"ignoreCatalogReferences": [{"package": "react", "catalog": "next", "consumer": "apps/**"}], "usedClassMembers": [{"extends": "Base", "members": ["agInit"]}]}"#
            )
            .is_empty()
        );
        assert_eq!(
            single_file_hits(
                base,
                "{\"ignoreCatalogReferences\": [\n{\"package\": \"react\"}\n], \"usedClassMembers\": [\"agInit\", \"refresh\"]}"
            ),
            vec![
                (3, "usedClassMembers: + refresh".to_owned()),
                (
                    2,
                    r#"ignoreCatalogReferences: + {"package":"react"}"#.to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_nested_list_follows_the_merge_of_its_parent() {
        assert_eq!(
            single_file_hits(
                r#"{"boundaries": {"coverage": {"allowUnmatched": []}}}"#,
                r#"{"boundaries": {"coverage": {"allowUnmatched": ["scripts/**"]}}}"#
            ),
            vec![(
                1,
                "boundaries.coverage.allowUnmatched: + scripts/**".to_owned()
            )]
        );
        assert!(
            single_file_hits(
                r#"{"production": {"ignore": ["src/**"]}}"#,
                r#"{"production": false}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn migrating_duplication_reports_only_new_exclusions() {
        let base = r#"{"duplicates":{"ignore":["scripts/**"],"ignoredClones":["abc"],"ignoreDefaults":false}}"#;
        let head = r#"{"duplication":{"ignore":["scripts/**","src/.next/**"],"ignoredClones":["abc"],"ignoreDefaults":false}}"#;
        assert_eq!(
            single_file_hits(base, head),
            vec![(1, "duplication.ignore: + src/.next/**".to_owned())]
        );
    }

    #[test]
    fn a_duplication_entry_that_a_default_covers_reports_only_without_defaults() {
        let head = r#"{"duplication": {"ignore": ["src/.next/**"]}}"#;
        assert!(single_file_hits("{}", head).is_empty());
        assert_eq!(
            single_file_hits(
                r#"{"duplication": {"ignoreDefaults": false}}"#,
                r#"{"duplication": {"ignoreDefaults": false, "ignore": ["src/.next/**"]}}"#
            ),
            vec![(1, "duplication.ignore: + src/.next/**".to_owned())]
        );
        assert!(single_file_hits("{}", r#"{"ignoreFindings": []}"#).is_empty());
    }

    #[test]
    fn a_positive_entry_after_an_only_exceptions_list_hides_less() {
        assert!(
            single_file_hits(
                r#"{"ignoreFindings": ["!src/core/**"]}"#,
                r#"{"ignoreFindings": ["src/legacy/**", "!src/core/**"]}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn a_negated_entry_of_a_key_without_exceptions_is_a_plain_entry() {
        assert_eq!(
            single_file_hits("{}", r#"{"entry": ["!src/a.ts"]}"#),
            vec![(1, "entry: + !src/a.ts".to_owned())]
        );
    }

    #[test]
    fn keys_that_end_in_ignore_report_on_their_own_lines() {
        assert_eq!(
            single_file_hits(
                "{}",
                "{\n\"duplication\": {\"ignore\": [\"scripts/**\"]},\n\"health\": {\"ignore\": [\"scripts/**\"]}\n}"
            ),
            vec![
                (3, "health.ignore: + scripts/**".to_owned()),
                (2, "duplication.ignore: + scripts/**".to_owned()),
            ]
        );
    }

    #[test]
    fn an_exact_field_is_not_a_glob() {
        assert_eq!(
            single_file_hits(
                r#"{"ignoreCatalogReferences": [{"package": "@acme/*"}]}"#,
                r#"{"ignoreCatalogReferences": [{"package": "@acme/ui"}]}"#
            ),
            vec![(
                1,
                r#"ignoreCatalogReferences: + {"package":"@acme/ui"}"#.to_owned()
            )]
        );
    }

    #[test]
    fn removing_name_exception_under_path_glob_reports_weakening() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("services/api")).expect("create services/api");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"root","private":true,"workspaces":["services/*"]}"#,
        )
        .expect("write root package.json");
        std::fs::write(
            root.join("services/api/package.json"),
            r#"{"name":"@app/api"}"#,
        )
        .expect("write api package.json");

        let file = root.join(".fallowrc.json");
        let base = super::ConfigChain::from_text(
            &file,
            r#"{"ignoreWorkspaces": ["services/*", "!@app/api"]}"#,
        )
        .expect("parse base config");
        let head = super::ConfigChain::from_text(&file, r#"{"ignoreWorkspaces": ["services/*"]}"#)
            .expect("parse head config");
        let sides = super::ConfigSides { base, head };
        let evidence: Vec<String> = sides
            .hits(root, &mut |_| None)
            .into_iter()
            .map(|hit| hit.evidence)
            .collect();
        assert_eq!(evidence, vec!["ignoreWorkspaces: - !@app/api".to_owned()]);
    }

    #[test]
    fn ignore_exports_used_in_file_and_approved_dependencies_and_thresholds_report() {
        assert_eq!(
            single_file_hits("{}", r#"{"ignoreExportsUsedInFile": true}"#),
            vec![(1, "ignoreExportsUsedInFile: false -> true".to_owned())]
        );
        assert!(
            single_file_hits(
                r#"{"ignoreExportsUsedInFile": {"type": true}}"#,
                r#"{"ignoreExportsUsedInFile": {"interface": true}}"#
            )
            .is_empty()
        );
        assert!(
            single_file_hits(
                r#"{"audit": {"approvedDependencies": [{"package": "zod", "manifest": "package.json", "reason": "old"}]}}"#,
                r#"{"audit": {"approvedDependencies": [{"package": "zod", "manifest": "package.json", "reason": "new"}]}}"#
            )
            .is_empty()
        );
        assert_eq!(
            single_file_hits(
                r#"{"audit": {"approvedDependencies": [{"package": "zod", "manifest": "package.json"}]}}"#,
                r#"{"audit": {"approvedDependencies": [{"package": "zod"}]}}"#
            ),
            vec![(
                1,
                r#"audit.approvedDependencies: + {"package":"zod"}"#.to_owned()
            )]
        );
        assert_eq!(
            single_file_hits(
                r#"{"health": {"maxFileLines": 500}}"#,
                r#"{"health": {"maxFileLines": 0}}"#
            ),
            vec![(1, "health.maxFileLines: 500 -> 0 (disabled)".to_owned())]
        );
        assert!(
            single_file_hits(
                r#"{"health": {"maxFileLines": 0}}"#,
                r#"{"health": {"maxFileLines": 500}}"#
            )
            .is_empty()
        );
        assert_eq!(
            single_file_hits(
                r#"{"duplication": {"threshold": 5, "minTokens": 50}}"#,
                r#"{"duplication": {"minTokens": 200}}"#
            ),
            vec![
                (0, "duplication.threshold: 5 -> off".to_owned()),
                (1, "duplication.minTokens: 50 -> 200".to_owned()),
            ]
        );
        assert_eq!(
            single_file_hits(
                r#"{"health": {"maxFileLines": 500, "thresholdOverrides": [{"files": ["src/core/**"], "maxFileLines": 300}]}}"#,
                r#"{"health": {"maxFileLines": 500}}"#
            ),
            vec![(
                0,
                "health.maxFileLines: 300 -> 500 for src/core/**".to_owned()
            )]
        );
        // Unchanged shadowed thresholdOverrides must not report.
        let multi = r#"{"health": {"maxFileLines": 500, "thresholdOverrides": [{"files": ["src/**", "packages/**"], "maxFileLines": 300}, {"files": ["packages/**"], "maxFileLines": 500}]}}"#;
        assert!(single_file_hits(multi, multi).is_empty());
        let shadowed = r#"{"health": {"maxFileLines": 500, "thresholdOverrides": [{"files": ["src/gen/**"], "maxFileLines": 0}, {"files": ["src/**"], "maxFileLines": 300}]}}"#;
        assert!(single_file_hits(shadowed, shadowed).is_empty());
        // In v3, duplicates.threshold: 0 meant disabled; migrating to v4 must not report.
        assert!(
            single_file_hits(
                r#"{"duplicates": {"threshold": 0}}"#,
                r#"{"duplication": {}}"#
            )
            .is_empty()
        );
        assert!(
            single_file_hits(
                r#"{"duplicates": {"threshold": 0}}"#,
                r#"{"duplication": {"threshold": 5}}"#
            )
            .is_empty()
        );
    }
}
