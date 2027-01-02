//! Changes of the keys that control the audit gates and the seal of a config
//! source.
//!
//! The detector compares these keys between the base and the head config
//! chain (see [`super::config_chain`]):
//!
//! - `audit.failOnWeakening`, as the set of armed kinds. `true` arms every
//!   kind, and `false` or no value arms none. A base kind that the head does
//!   not arm relaxes the gate, also when the head arms another kind.
//! - `audit.gate`. A move from `all` to `new-only` relaxes the gate, because
//!   `new-only` checks fewer findings.
//! - `audit.failOnFindings` and `audit.failOnBaselineGrowth`. A move from
//!   `true` to `false` relaxes the gate.
//! - `baselines.deadCode`, `baselines.health` and `baselines.duplication`. A
//!   move to another file relaxes the baseline growth gate, because the gate
//!   accepts a file that the base does not have. A first path and a removed
//!   path are edits.
//! - `sealed`, per source file. The loader reads `sealed` from each source
//!   and does not merge it, so a child with `sealed: false` does not unseal
//!   its parent. A source that drops its seal, or leaves the chain with its
//!   seal, relaxes the chain.
//!
//! Each other change of a value is an edit. When a source that the detector
//! cannot read can set a key, the value of the key is unknown. The record is
//! then `unknown`. No record comes when the unreadable sources and the
//! readable values are the same on both sides, or when the known base value
//! is the default: a change cannot make that value less strict. An `npm:`
//! source counts as changed when a changed `package.json` or lockfile names
//! its package, because the change can install other content.

use std::path::{Path, PathBuf};

use fallow_config::WeakeningKind;
use fallow_output::{PolicyChange, PolicyChangeClassification};
use rustc_hash::FxHashSet;
use serde_json::{Map, Value};

use super::config_chain::{ConfigChain, Lookup};
use super::config_change::{nested, rel_path};

/// One merged key that the detector compares.
struct PolicyKey {
    /// The name in the record, with a `.` between nested keys.
    name: &'static str,
    path: &'static [&'static str],
    /// Optional fallback key that this key inherits when unset in a chain.
    fallback: Option<&'static [&'static str]>,
    /// The normalized value, `None` for a value of a type that the loader
    /// rejects. `None` as input is a key that no source sets.
    normalize: fn(Option<&Value>) -> Option<Normalized>,
    /// Whether a value that only an unreadable source can set gives an
    /// `unknown` record. Without it, a key that no readable source sets gives
    /// no record: most shared configs do not set such a key, and each
    /// `unknown` record fails an armed gate. A first baseline path gives no
    /// record either.
    opaque: bool,
    /// The evidence of a change and whether the change relaxes the gate.
    compare: fn(&str, &Normalized, &Normalized) -> (String, bool),
}

/// A normalized key value.
#[derive(PartialEq, Eq)]
enum Normalized {
    Kinds(Vec<String>),
    Text(String),
    Flag(bool),
    /// `audit.worsened` strictness: `0` = `"off"`, `1` = `"warn"`, `2` = `"error"`.
    Worsened(u8),
    /// A file path, `None` when no source sets the key.
    File(Option<String>),
}

impl Normalized {
    /// Whether the value is the least strict value of the key.
    fn is_least_strict(&self) -> bool {
        match self {
            Self::Kinds(kinds) => kinds.is_empty(),
            Self::Text(mode) => mode == "new-only",
            Self::Flag(on) => !on,
            Self::Worsened(level) => *level == 0,
            Self::File(path) => path.is_none(),
        }
    }

    /// Whether the value is the most strict value of the key.
    fn is_strictest(&self) -> bool {
        match self {
            Self::Kinds(kinds) => WeakeningKind::ALL
                .iter()
                .all(|kind| kinds.iter().any(|armed| armed == kind.as_str())),
            Self::Text(mode) => mode == "all",
            Self::Flag(on) => *on,
            Self::Worsened(level) => *level == 2,
            Self::File(_) => false,
        }
    }

    fn display(&self) -> String {
        match self {
            Self::Kinds(kinds) if kinds.is_empty() => "off".to_owned(),
            Self::Kinds(kinds) => kinds.join(", "),
            Self::Text(mode) => mode.clone(),
            Self::Flag(on) => on.to_string(),
            Self::Worsened(0) => "off".to_owned(),
            Self::Worsened(1) => "warn".to_owned(),
            Self::Worsened(_) => "error".to_owned(),
            Self::File(path) => path.clone().unwrap_or_else(|| "none".to_owned()),
        }
    }
}

const POLICY_KEYS: &[PolicyKey] = &[
    PolicyKey {
        name: "audit.failOnWeakening",
        path: &["audit", "failOnWeakening"],
        fallback: None,
        normalize: armed_kinds,
        opaque: true,
        compare: compare_kinds,
    },
    PolicyKey {
        name: "audit.gate",
        path: &["audit", "gate"],
        fallback: None,
        normalize: gate_mode,
        opaque: true,
        compare: compare_gate,
    },
    PolicyKey {
        name: "audit.failOnFindings",
        path: &["audit", "failOnFindings"],
        fallback: None,
        normalize: flag,
        opaque: true,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.failOnBaselineGrowth",
        path: &["audit", "failOnBaselineGrowth"],
        fallback: None,
        normalize: flag,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.deadCode",
        path: &["audit", "deadCode"],
        fallback: None,
        normalize: flag_default_true,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.health",
        path: &["audit", "health"],
        fallback: None,
        normalize: flag_default_true,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.duplication",
        path: &["audit", "duplication"],
        fallback: Some(&["duplication", "enabled"]),
        normalize: flag_default_true,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "duplication.enabled",
        path: &["duplication", "enabled"],
        fallback: None,
        normalize: flag_default_true,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.worsened",
        path: &["audit", "worsened"],
        fallback: None,
        normalize: worsened_mode,
        opaque: false,
        compare: compare_worsened,
    },
    PolicyKey {
        name: "audit.gateTestFiles",
        path: &["audit", "gateTestFiles"],
        fallback: None,
        normalize: flag,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "audit.typeAware",
        path: &["audit", "typeAware"],
        fallback: Some(&["typeAware", "enabled"]),
        normalize: flag,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "typeAware.enabled",
        path: &["typeAware", "enabled"],
        fallback: None,
        normalize: flag,
        opaque: false,
        compare: compare_flag,
    },
    PolicyKey {
        name: "baselines.deadCode",
        path: &["baselines", "deadCode"],
        fallback: None,
        normalize: file_path,
        opaque: false,
        compare: compare_file,
    },
    PolicyKey {
        name: "baselines.health",
        path: &["baselines", "health"],
        fallback: None,
        normalize: file_path,
        opaque: false,
        compare: compare_file,
    },
    PolicyKey {
        name: "baselines.duplication",
        path: &["baselines", "duplication"],
        fallback: None,
        normalize: file_path,
        opaque: false,
        compare: compare_file,
    },
];

/// The key name of the seal records.
const SEALED: &str = "sealed";

fn armed_kinds(value: Option<&Value>) -> Option<Normalized> {
    let mut kinds: Vec<String> = match value {
        None | Some(Value::Null | Value::Bool(false)) => Vec::new(),
        Some(Value::Bool(true)) => WeakeningKind::ALL
            .iter()
            .map(|kind| kind.as_str().to_owned())
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
        Some(_) => return None,
    };
    kinds.sort_unstable();
    kinds.dedup();
    Some(Normalized::Kinds(kinds))
}

fn gate_mode(value: Option<&Value>) -> Option<Normalized> {
    match value {
        None | Some(Value::Null) => Some(Normalized::Text("new-only".to_owned())),
        Some(Value::String(mode)) if mode == "new-only" || mode == "all" => {
            Some(Normalized::Text(mode.clone()))
        }
        Some(_) => None,
    }
}

fn flag(value: Option<&Value>) -> Option<Normalized> {
    match value {
        None | Some(Value::Null) => Some(Normalized::Flag(false)),
        Some(Value::Bool(on)) => Some(Normalized::Flag(*on)),
        Some(_) => None,
    }
}

fn flag_default_true(value: Option<&Value>) -> Option<Normalized> {
    match value {
        None | Some(Value::Null) => Some(Normalized::Flag(true)),
        Some(Value::Bool(on)) => Some(Normalized::Flag(*on)),
        Some(_) => None,
    }
}

fn worsened_mode(value: Option<&Value>) -> Option<Normalized> {
    match value {
        None | Some(Value::Null) => Some(Normalized::Worsened(1)),
        Some(Value::String(mode)) => match mode.as_str() {
            "off" => Some(Normalized::Worsened(0)),
            "warn" => Some(Normalized::Worsened(1)),
            "error" => Some(Normalized::Worsened(2)),
            _ => None,
        },
        Some(_) => None,
    }
}

fn file_path(value: Option<&Value>) -> Option<Normalized> {
    match value {
        None | Some(Value::Null) => Some(Normalized::File(None)),
        Some(Value::String(path)) => {
            let path = path.replace('\\', "/");
            Some(Normalized::File(Some(
                path.trim_start_matches("./").to_owned(),
            )))
        }
        Some(_) => None,
    }
}

fn compare_kinds(name: &str, base: &Normalized, head: &Normalized) -> (String, bool) {
    let (Normalized::Kinds(base), Normalized::Kinds(head)) = (base, head) else {
        return (String::new(), false);
    };
    let removed: Vec<String> = base
        .iter()
        .filter(|kind| !head.contains(kind))
        .map(|kind| format!("- {kind}"))
        .collect();
    let added = head
        .iter()
        .filter(|kind| !base.contains(kind))
        .map(|kind| format!("+ {kind}"));
    let relaxed = !removed.is_empty();
    let parts: Vec<String> = removed.into_iter().chain(added).collect();
    (format!("{name}: {}", parts.join(", ")), relaxed)
}

fn compare_gate(name: &str, base: &Normalized, head: &Normalized) -> (String, bool) {
    let (Normalized::Text(base), Normalized::Text(head)) = (base, head) else {
        return (String::new(), false);
    };
    (
        format!("{name}: {base} -> {head}"),
        base == "all" && head == "new-only",
    )
}

fn compare_flag(name: &str, base: &Normalized, head: &Normalized) -> (String, bool) {
    let (Normalized::Flag(base), Normalized::Flag(head)) = (base, head) else {
        return (String::new(), false);
    };
    (format!("{name}: {base} -> {head}"), *base && !*head)
}

fn compare_worsened(name: &str, base: &Normalized, head: &Normalized) -> (String, bool) {
    let (Normalized::Worsened(base_level), Normalized::Worsened(head_level)) = (base, head) else {
        return (String::new(), false);
    };
    (
        format!("{name}: {} -> {}", base.display(), head.display()),
        head_level < base_level,
    )
}

fn compare_file(name: &str, base: &Normalized, head: &Normalized) -> (String, bool) {
    let relaxed = matches!(
        (base, head),
        (Normalized::File(Some(_)), Normalized::File(Some(_)))
    );
    (
        format!("{name}: {} -> {}", base.display(), head.display()),
        relaxed,
    )
}

/// The value of one key on one side. `raw` and `file` are `None` when no
/// source sets the key, or when the value is unknown.
#[derive(Clone, Copy)]
struct Side<'a> {
    known: bool,
    raw: Option<&'a Value>,
    file: Option<&'a Path>,
}

impl<'a> Side<'a> {
    const UNSET: Self = Self {
        known: true,
        raw: None,
        file: None,
    };

    fn of(chain: &'a ConfigChain, path: &[&str]) -> Self {
        match chain.lookup(|map| policy_value(map, path)) {
            Lookup::Unknown => Self {
                known: false,
                ..Self::UNSET
            },
            Lookup::Unset => Self::UNSET,
            Lookup::Set { value, abs } => Self {
                known: true,
                raw: Some(value),
                file: Some(abs),
            },
        }
    }
}

/// Builds the records with paths relative to the analysis root.
struct Records<'a> {
    root: &'a Path,
    out: Vec<PolicyChange>,
}

impl Records<'_> {
    fn push(
        &mut self,
        key: &str,
        sides: (Side<'_>, Side<'_>),
        classification: PolicyChangeClassification,
        evidence: String,
    ) {
        let (base, head) = sides;
        self.out.push(PolicyChange {
            key: key.to_owned(),
            base_path: base.file.map(|file| rel_path(file, self.root)),
            head_path: head.file.map(|file| rel_path(file, self.root)),
            before: base.raw.cloned().unwrap_or(Value::Null),
            after: head.raw.cloned().unwrap_or(Value::Null),
            base_known: base.known,
            head_known: head.known,
            classification,
            evidence,
            witness: None,
        });
    }
}

/// The package name of an `npm:` extends entry, as the loader reads it:
/// `npm:@acme/config/strict.json` names `@acme/config`.
pub fn npm_package(entry: &str) -> Option<&str> {
    let specifier = entry
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("npm:"))
        .and_then(|_| entry.get(4..))?;
    let end = if specifier.starts_with('@') {
        specifier
            .match_indices('/')
            .nth(1)
            .map_or(specifier.len(), |(index, _)| index)
    } else {
        specifier.find('/').unwrap_or(specifier.len())
    };
    Some(&specifier[..end]).filter(|name| !name.is_empty())
}

/// Every change of a policy key between the base and the head chain.
/// `packages_changed` tells that the change can install other content for
/// an `npm:` source of either chain.
pub fn policy_changes(
    base: &ConfigChain,
    head: &ConfigChain,
    root: &Path,
    packages_changed: bool,
) -> Vec<PolicyChange> {
    let mut records = Records {
        root,
        out: Vec::new(),
    };
    for key in POLICY_KEYS {
        compare_key(key, base, head, packages_changed, &mut records);
    }
    compare_seals(base, head, packages_changed, &mut records);
    records.out
}

/// Resolve the base and head sides of `key`, applying `key.fallback` when at
/// least one side sets `key.path` explicitly (returning `None` when both sides
/// leave `key.path` unset so the fallback key owns the comparison).
fn resolve_key_sides<'a>(
    key: &PolicyKey,
    base: &'a ConfigChain,
    head: &'a ConfigChain,
) -> Option<(Side<'a>, Side<'a>)> {
    let direct_base = Side::of(base, key.path);
    let direct_head = Side::of(head, key.path);
    let Some(fallback) = key.fallback else {
        return Some((direct_base, direct_head));
    };
    let base_unset = direct_base.known && direct_base.raw.is_none();
    let head_unset = direct_head.known && direct_head.raw.is_none();
    if base_unset && head_unset {
        return None;
    }
    let base_eff = if base_unset {
        Side::of(base, fallback)
    } else {
        direct_base
    };
    let head_eff = if head_unset {
        Side::of(head, fallback)
    } else {
        direct_head
    };
    Some((base_eff, head_eff))
}

fn compare_key(
    key: &PolicyKey,
    base: &ConfigChain,
    head: &ConfigChain,
    packages_changed: bool,
    records: &mut Records<'_>,
) {
    let Some(sides) = resolve_key_sides(key, base, head) else {
        return;
    };
    let (base_side, head_side) = sides;
    let before = base_side
        .known
        .then(|| (key.normalize)(base_side.raw))
        .flatten();
    // A change cannot make the least strict base value less strict, so an
    // unknown head value of such a base gives no record.
    let base_is_least_strict = before.as_ref().is_some_and(Normalized::is_least_strict);
    let after = head_side
        .known
        .then(|| (key.normalize)(head_side.raw))
        .flatten();
    if !base_side.known || !head_side.known {
        let same_sources = !packages_changed
            && base.opaque_entries() == head.opaque_entries()
            && local_value(base, key.path) == local_value(head, key.path);
        let first_file = matches!(after, Some(Normalized::File(Some(_))));
        let is_unused = !key.opaque
            && local_value(base, key.path).is_none()
            && (first_file || local_value(head, key.path).is_none());
        if same_sources || base_is_least_strict || is_unused {
            return;
        }
        // A head value that is the most strict value cannot relax the gate.
        if let Some(after) = after.as_ref().filter(|after| after.is_strictest()) {
            records.push(
                key.name,
                sides,
                PolicyChangeClassification::Edited,
                format!("{}: unknown -> {}", key.name, after.display()),
            );
        } else {
            records.push(
                key.name,
                sides,
                PolicyChangeClassification::Unknown,
                format!(
                    "{}: an `extends` source that Fallow cannot read can set the value",
                    key.name
                ),
            );
        }
        return;
    }
    match (before, after) {
        (Some(before), Some(after)) => {
            if before == after {
                return;
            }
            let (evidence, relaxed) = (key.compare)(key.name, &before, &after);
            let classification = if relaxed {
                PolicyChangeClassification::Relaxed
            } else {
                PolicyChangeClassification::Edited
            };
            records.push(key.name, sides, classification, evidence);
        }
        _ if base_side.raw == head_side.raw || base_is_least_strict => {}
        _ => records.push(
            key.name,
            sides,
            PolicyChangeClassification::Unknown,
            format!("{}: a value of an unsupported type", key.name),
        ),
    }
}

/// A base revision can predate v4. A key rename alone keeps the same policy.
fn policy_value<'a>(map: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    match path {
        ["audit", "failOnFindings"] => {
            nested(map, path).or_else(|| nested(map, &["audit", "failOnWarnings"]))
        }
        ["duplication", "enabled"] => nested(map, path).or_else(|| {
            (!map.contains_key("duplication"))
                .then(|| nested(map, &["duplicates", "enabled"]))
                .flatten()
        }),
        _ => nested(map, path),
    }
}

/// The value of a key from the readable sources only.
fn local_value<'a>(chain: &'a ConfigChain, path: &[&str]) -> Option<&'a Value> {
    chain
        .local_sources()
        .rev()
        .find_map(|(_, map)| policy_value(map, path))
}

fn is_sealed(map: &Map<String, Value>) -> bool {
    map.get(SEALED).and_then(Value::as_bool).unwrap_or(false)
}

/// Compare the seal of each source. A head source pairs with the base
/// source of the same path. When the base root config left the head chain,
/// it pairs with the head root config, so a rename of the root file keeps
/// its seal.
fn compare_seals(
    base: &ConfigChain,
    head: &ConfigChain,
    packages_changed: bool,
    records: &mut Records<'_>,
) {
    let head_sources: Vec<(&Path, &Map<String, Value>)> = head.local_sources().collect();
    let in_head = |file: &Path| head_sources.iter().find(|(path, _)| *path == file).copied();
    let head_of = |file: &Path| {
        in_head(file).or_else(|| {
            (Some(file) == base.root())
                .then(|| head.root().and_then(&in_head))
                .flatten()
        })
    };
    let mut paired: FxHashSet<PathBuf> = FxHashSet::default();
    for (file, map) in base.local_sources() {
        let head_source = head_of(file);
        if let Some((head_file, _)) = head_source {
            paired.insert(head_file.to_path_buf());
        }
        let before = is_sealed(map);
        let after = head_source.is_some_and(|(_, map)| is_sealed(map));
        if before == after {
            continue;
        }
        let (classification, evidence) = match head_source {
            None => (
                PolicyChangeClassification::Relaxed,
                "sealed: the sealed source left the config chain".to_owned(),
            ),
            Some(_) if before => (
                PolicyChangeClassification::Relaxed,
                "sealed: true -> false".to_owned(),
            ),
            Some(_) => (
                PolicyChangeClassification::Edited,
                "sealed: false -> true".to_owned(),
            ),
        };
        let head_side = head_source.map_or(Side::UNSET, |(path, map)| Side {
            known: true,
            raw: map.get(SEALED),
            file: Some(path),
        });
        records.push(
            SEALED,
            (
                Side {
                    known: true,
                    raw: map.get(SEALED),
                    file: Some(file),
                },
                head_side,
            ),
            classification,
            evidence,
        );
    }
    for (file, map) in &head_sources {
        if is_sealed(map) && !paired.contains(*file) {
            records.push(
                SEALED,
                (
                    Side::UNSET,
                    Side {
                        known: true,
                        raw: map.get(SEALED),
                        file: Some(file),
                    },
                ),
                PolicyChangeClassification::Edited,
                "sealed: a new source with a seal".to_owned(),
            );
        }
    }
    // A source that Fallow cannot read can hold a seal. When such a source
    // leaves the chain, or a package change can replace it, its seal can be
    // gone.
    let lost = base.opaque_entries().iter().find(|entry| {
        !head.opaque_entries().contains(entry) || (packages_changed && npm_package(entry).is_some())
    });
    if let Some(entry) = lost {
        let unknown = Side {
            known: false,
            ..Side::UNSET
        };
        records.push(
            SEALED,
            (unknown, unknown),
            PolicyChangeClassification::Unknown,
            format!("sealed: the `extends` source `{entry}` that Fallow cannot read changed"),
        );
    }
}

/// The `unknown` records when the base chain does not resolve, for example
/// because the base root config does not parse or is an unevaluated code config.
pub fn unresolved_base(head: &ConfigChain, base_file: &Path, root: &Path) -> Vec<PolicyChange> {
    let mut records = Records {
        root,
        out: Vec::new(),
    };
    let unknown = Side {
        known: false,
        raw: None,
        file: Some(base_file),
    };
    let file = rel_path(base_file, root);
    for key in POLICY_KEYS {
        records.push(
            key.name,
            (unknown, Side::of(head, key.path)),
            PolicyChangeClassification::Unknown,
            format!("{}: the base config `{file}` does not resolve", key.name),
        );
    }
    let head_root = head
        .local_sources()
        .find(|(path, _)| Some(*path) == head.root())
        .map_or(Side::UNSET, |(path, map)| Side {
            known: true,
            raw: map.get(SEALED),
            file: Some(path),
        });
    records.push(
        SEALED,
        (unknown, head_root),
        PolicyChangeClassification::Unknown,
        format!("sealed: the base config `{file}` does not resolve"),
    );
    records.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_risk::config_chain::ConfigRead;
    use rustc_hash::FxHashMap;

    fn chain(files: &[(&str, &str)]) -> ConfigChain {
        let files: FxHashMap<PathBuf, String> = files
            .iter()
            .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
            .collect();
        let mut read = |abs: &Path| match files.get(abs) {
            Some(text) => ConfigRead::Content(text.clone()),
            None => ConfigRead::Missing,
        };
        ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain")
    }

    /// `(key, classification, evidence)` of each record.
    fn changes(base: &[(&str, &str)], head: &[(&str, &str)]) -> Vec<(String, String, String)> {
        policy_changes(&chain(base), &chain(head), Path::new("/r"), false)
            .into_iter()
            .map(|change| {
                (
                    change.key,
                    change.classification.as_str().to_owned(),
                    change.evidence,
                )
            })
            .collect()
    }

    fn root(text: &str) -> [(&'static str, &str); 1] {
        [("/r/.fallowrc.json", text)]
    }

    fn one(key: &str, class: &str, evidence: &str) -> Vec<(String, String, String)> {
        vec![(key.to_owned(), class.to_owned(), evidence.to_owned())]
    }

    #[test]
    fn a_removed_kind_relaxes_even_with_an_added_kind() {
        assert_eq!(
            changes(
                &root(r#"{"audit": {"failOnWeakening": ["test-weakened"]}}"#),
                &root(r#"{"audit": {"failOnWeakening": ["suppression-added"]}}"#),
            ),
            one(
                "audit.failOnWeakening",
                "relaxed",
                "audit.failOnWeakening: - test-weakened, + suppression-added"
            )
        );
    }

    #[test]
    fn a_reorder_a_duplicate_or_an_equal_form_gives_no_record() {
        let all: Vec<String> = WeakeningKind::ALL
            .iter()
            .map(|kind| format!("\"{}\"", kind.as_str()))
            .collect();
        let list = format!(r#"{{"audit": {{"failOnWeakening": [{}]}}}}"#, all.join(","));
        for (base, head) in [
            (
                r#"{"audit": {"failOnWeakening": ["a-kind", "b-kind"]}}"#,
                r#"{"audit": {"failOnWeakening": ["b-kind", "a-kind", "a-kind"]}}"#,
            ),
            (r#"{"audit": {"failOnWeakening": true}}"#, list.as_str()),
            (r#"{"audit": {"failOnWeakening": false}}"#, "{}"),
            (r#"{"audit": {"gate": "new-only"}}"#, "{}"),
            (r#"{"audit": {"failOnFindings": false}}"#, "{}"),
            (
                r#"{"audit": {"failOnWarnings": true}}"#,
                r#"{"audit": {"failOnFindings": true}}"#,
            ),
        ] {
            assert!(
                changes(&root(base), &root(head)).is_empty(),
                "{base} {head}"
            );
        }
    }

    #[test]
    fn disabling_the_weakening_gate_relaxes_and_enabling_it_edits() {
        assert_eq!(
            changes(
                &root(r#"{"audit": {"failOnWeakening": true}}"#),
                &root(r#"{"audit": {"failOnWeakening": ["test-weakened"]}}"#),
            )[0]
            .1,
            "relaxed"
        );
        assert_eq!(
            changes(
                &root("{}"),
                &root(r#"{"audit": {"failOnWeakening": ["test-weakened"]}}"#),
            ),
            one(
                "audit.failOnWeakening",
                "edited",
                "audit.failOnWeakening: + test-weakened"
            )
        );
    }

    #[test]
    fn the_gate_and_the_warning_flag_relax_toward_the_default() {
        assert_eq!(
            changes(
                &root(r#"{"audit": {"gate": "all", "failOnFindings": true}}"#),
                &root("{}"),
            ),
            vec![
                (
                    "audit.gate".to_owned(),
                    "relaxed".to_owned(),
                    "audit.gate: all -> new-only".to_owned()
                ),
                (
                    "audit.failOnFindings".to_owned(),
                    "relaxed".to_owned(),
                    "audit.failOnFindings: true -> false".to_owned()
                ),
            ]
        );
        assert_eq!(
            changes(&root("{}"), &root(r#"{"audit": {"gate": "all"}}"#)),
            one("audit.gate", "edited", "audit.gate: new-only -> all")
        );
    }

    #[test]
    fn an_inherited_value_compares_with_the_value_of_the_head() {
        let shared = ("/r/shared.json", r#"{"audit": {"failOnFindings": true}}"#);
        let base = [
            ("/r/.fallowrc.json", r#"{"extends": "./shared.json"}"#),
            shared,
        ];
        assert!(changes(&base, &base).is_empty());
        let head = [
            (
                "/r/.fallowrc.json",
                r#"{"extends": "./shared.json", "audit": {"failOnFindings": false}}"#,
            ),
            shared,
        ];
        let records = policy_changes(&chain(&base), &chain(&head), Path::new("/r"), false);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].base_path.as_deref(), Some("shared.json"));
        assert_eq!(records[0].head_path.as_deref(), Some(".fallowrc.json"));
        assert_eq!(records[0].classification.as_str(), "relaxed");
    }

    #[test]
    fn a_removed_seal_relaxes_its_source_and_a_child_cannot_unseal_its_parent() {
        let parent = (
            "/r/cfg/parent.json",
            r#"{"sealed": true, "extends": "./leaf.json"}"#,
        );
        let leaf = ("/r/cfg/leaf.json", "{}");
        let base = [
            ("/r/.fallowrc.json", r#"{"extends": "./cfg/parent.json"}"#),
            parent,
            leaf,
        ];
        let child_false = [
            (
                "/r/.fallowrc.json",
                r#"{"sealed": false, "extends": "./cfg/parent.json"}"#,
            ),
            parent,
            leaf,
        ];
        assert!(changes(&base, &child_false).is_empty());
        let unsealed = [
            ("/r/.fallowrc.json", r#"{"extends": "./cfg/parent.json"}"#),
            ("/r/cfg/parent.json", r#"{"extends": "./leaf.json"}"#),
            leaf,
        ];
        assert_eq!(
            changes(&base, &unsealed),
            one("sealed", "relaxed", "sealed: true -> false")
        );
        let dropped = [("/r/.fallowrc.json", "{}")];
        assert_eq!(
            changes(&base, &dropped),
            one(
                "sealed",
                "relaxed",
                "sealed: the sealed source left the config chain"
            )
        );
    }

    #[test]
    fn a_seal_on_a_renamed_root_stays_paired() {
        let base = [("/r/.fallowrc.json", r#"{"sealed": true}"#)];
        let head = [("/r/.fallowrc.jsonc", r#"{"sealed": true}"#)];
        assert!(changes(&base, &head).is_empty());
        assert_eq!(
            changes(&base, &[("/r/.fallowrc.jsonc", "{}")]),
            one("sealed", "relaxed", "sealed: true -> false")
        );
        assert_eq!(
            changes(&[("/r/.fallowrc.json", "{}")], &base),
            one("sealed", "edited", "sealed: false -> true")
        );
    }

    #[test]
    fn an_opaque_parent_gives_unknown_only_when_the_sides_differ() {
        let npm = r#"{"extends": "npm:@acme/config"}"#;
        assert!(changes(&root(npm), &root(npm)).is_empty());
        let other = r#"{"extends": "npm:@acme/other"}"#;
        let records = changes(&root(npm), &root(other));
        assert_eq!(records.len(), 4, "{records:?}");
        assert!(records.iter().all(|(_, class, _)| class == "unknown"));
        // A head value that is the most strict value cannot relax the gate.
        assert_eq!(
            changes(
                &root(npm),
                &root(r#"{"extends": "npm:@acme/config", "audit": {"gate": "all"}}"#)
            ),
            one("audit.gate", "edited", "audit.gate: unknown -> all")
        );
        // An opaque head source cannot relax a base value that is the default.
        assert!(changes(&root("{}"), &root(other)).is_empty());
        // A removed local value that hid the opaque source is unknown.
        assert_eq!(
            changes(
                &root(r#"{"extends": "npm:@acme/config", "audit": {"gate": "all"}}"#),
                &root(npm),
            )[0]
            .1,
            "unknown"
        );
    }

    #[test]
    fn a_changed_package_makes_an_npm_source_unknown() {
        let npm = chain(&root(r#"{"extends": "npm:@acme/config"}"#));
        assert!(policy_changes(&npm, &npm, Path::new("/r"), false).is_empty());
        let records = policy_changes(&npm, &npm, Path::new("/r"), true);
        assert_eq!(records.len(), 4);
        assert!(
            records
                .iter()
                .all(|change| change.classification == PolicyChangeClassification::Unknown)
        );
    }

    /// A removed local value can uncover the value of the unreadable source.
    #[test]
    fn a_baseline_key_is_unknown_only_when_a_readable_source_sets_it() {
        let gates =
            r#""audit": {"failOnBaselineGrowth": true}, "baselines": {"deadCode": "a.json"}"#;
        let base = format!(r#"{{"extends": "npm:@acme/config", {gates}}}"#);
        let keys: Vec<String> = changes(&root(&base), &root(r#"{"extends": "npm:@acme/config"}"#))
            .into_iter()
            .map(|(key, class, _)| format!("{key} {class}"))
            .collect();
        assert_eq!(
            keys,
            [
                "audit.failOnBaselineGrowth unknown",
                "baselines.deadCode unknown"
            ]
        );
        let off = r#"{"extends": "npm:@acme/config", "audit": {"failOnBaselineGrowth": false}, "baselines": {"deadCode": "a.json"}}"#;
        let keys: Vec<String> = changes(&root(r#"{"extends": "npm:@acme/config"}"#), &root(off))
            .into_iter()
            .map(|(key, class, _)| format!("{key} {class}"))
            .collect();
        assert_eq!(keys, ["audit.failOnBaselineGrowth unknown"]);
    }

    #[test]
    fn a_reversed_order_of_opaque_parents_is_unknown() {
        let base = root(r#"{"extends": ["npm:@acme/a", "npm:@acme/b"]}"#);
        let head = root(r#"{"extends": ["npm:@acme/b", "npm:@acme/a"]}"#);
        let records = changes(&base, &head);
        assert_eq!(records.len(), 3, "{records:?}");
        assert!(records.iter().all(|(_, class, _)| class == "unknown"));
    }

    #[test]
    fn a_removed_opaque_parent_can_take_its_seal_along() {
        let explicit =
            r#""audit": {"gate": "all", "failOnFindings": false, "failOnWeakening": false}"#;
        let base = format!(r#"{{"extends": ["npm:@acme/sealed"], {explicit}}}"#);
        let head = format!("{{{explicit}}}");
        assert_eq!(
            changes(&root(&base), &root(&head)),
            one(
                "sealed",
                "unknown",
                "sealed: the `extends` source `npm:@acme/sealed` that Fallow cannot read changed"
            )
        );
    }

    #[test]
    fn a_new_root_that_extends_the_former_root_keeps_its_seal() {
        let sealed = ("/r/.fallowrc.jsonc", r#"{"sealed": true}"#);
        let head = [
            ("/r/.fallowrc.json", r#"{"extends": "./.fallowrc.jsonc"}"#),
            sealed,
        ];
        assert!(changes(&[sealed], &head).is_empty());
    }

    #[test]
    fn a_removed_seal_has_a_null_head_value() {
        let records = policy_changes(
            &chain(&root(r#"{"sealed": true}"#)),
            &chain(&root("{}")),
            Path::new("/r"),
            false,
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].before, Value::Bool(true));
        assert_eq!(records[0].after, Value::Null);
        assert!(records[0].head_known);
    }

    #[test]
    fn an_npm_entry_names_its_package() {
        assert_eq!(npm_package("npm:@acme/config"), Some("@acme/config"));
        assert_eq!(
            npm_package("NPM:@acme/config/strict.json"),
            Some("@acme/config")
        );
        assert_eq!(npm_package("npm:shared/base.json"), Some("shared"));
        assert_eq!(npm_package("npm:"), None);
        assert_eq!(npm_package("./local.json"), None);
    }

    #[test]
    fn a_value_of_an_unsupported_type_is_unknown() {
        assert_eq!(
            changes(
                &root(r#"{"audit": {"gate": "all"}}"#),
                &root(r#"{"audit": {"gate": 3}}"#)
            ),
            one(
                "audit.gate",
                "unknown",
                "audit.gate: a value of an unsupported type"
            )
        );
    }

    #[test]
    fn an_unresolved_base_gives_unknown_for_every_key() {
        let head = chain(&root("{}"));
        let records = unresolved_base(&head, Path::new("/r/.fallowrc.json"), Path::new("/r"));
        let keys: Vec<&str> = records.iter().map(|change| change.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "audit.failOnWeakening",
                "audit.gate",
                "audit.failOnFindings",
                "audit.failOnBaselineGrowth",
                "audit.deadCode",
                "audit.health",
                "audit.duplication",
                "duplication.enabled",
                "audit.worsened",
                "audit.gateTestFiles",
                "audit.typeAware",
                "typeAware.enabled",
                "baselines.deadCode",
                "baselines.health",
                "baselines.duplication",
                "sealed"
            ]
        );
        assert!(records.iter().all(|change| change.classification
            == PolicyChangeClassification::Unknown
            && change.base_path.as_deref() == Some(".fallowrc.json")));
    }

    #[test]
    fn disabling_audit_passes_and_relaxing_worsened_or_type_aware_relaxes() {
        assert_eq!(
            changes(&root("{}"), &root(r#"{"audit": {"deadCode": false}}"#)),
            one("audit.deadCode", "relaxed", "audit.deadCode: true -> false")
        );
        assert_eq!(
            changes(
                &root(r#"{"audit": {"worsened": "error"}}"#),
                &root(r#"{"audit": {"worsened": "off"}}"#)
            ),
            one("audit.worsened", "relaxed", "audit.worsened: error -> off")
        );
        assert_eq!(
            changes(&root("{}"), &root(r#"{"duplication": {"enabled": false}}"#)),
            one(
                "duplication.enabled",
                "relaxed",
                "duplication.enabled: true -> false"
            )
        );
        assert_eq!(
            changes(
                &root(r#"{"typeAware": {"enabled": true}}"#),
                &root(r#"{"typeAware": {"enabled": true}, "audit": {"typeAware": false}}"#)
            ),
            one(
                "audit.typeAware",
                "relaxed",
                "audit.typeAware: true -> false"
            )
        );
        // Setting audit.duplication: false when duplication.enabled is already false is a no-op.
        assert!(
            changes(
                &root(r#"{"duplication": {"enabled": false}}"#),
                &root(r#"{"duplication": {"enabled": false}, "audit": {"duplication": false}}"#)
            )
            .is_empty()
        );
        assert_eq!(
            changes(&root("{}"), &root(r#"{"audit": {"duplication": false}}"#)),
            one(
                "audit.duplication",
                "relaxed",
                "audit.duplication: true -> false"
            )
        );
        assert_eq!(
            changes(
                &root(r#"{"audit": {"gateTestFiles": true}}"#),
                &root(r#"{"audit": {"gateTestFiles": false}}"#)
            ),
            one(
                "audit.gateTestFiles",
                "relaxed",
                "audit.gateTestFiles: true -> false"
            )
        );
    }
}
