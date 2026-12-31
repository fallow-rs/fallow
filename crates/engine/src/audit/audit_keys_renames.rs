//! The file paths inside attribution keys, and the move of base keys onto the
//! head paths of renamed files.

use rustc_hash::{FxHashMap, FxHashSet};

/// Move plain attribution keys of the base onto the paths of renamed files,
/// so a finding on a renamed file matches its base counterpart.
///
/// `renames` maps root-relative old paths to root-relative new paths. The keys
/// (complexity, styling, duplication, cycles) hold a path as a whole
/// `:`-separated segment, or a sorted `|`-separated path list inside one
/// segment. A segment moves only when it is equal to an old path. A path list
/// is sorted again after the move. Dead-code keys escape their parts and also
/// hold names, see [`remap_dead_code_keys`].
#[must_use]
pub fn remap_keys_for_renames(
    keys: &FxHashSet<String>,
    renames: &FxHashMap<String, String>,
) -> FxHashSet<String> {
    keys.iter()
        .map(|key| remap_key_for_renames(key, renames))
        .collect()
}

/// Move one plain attribution key, see [`remap_keys_for_renames`].
pub fn remap_key_for_renames(key: &str, renames: &FxHashMap<String, String>) -> String {
    let renamed = |path: &str| renames.get(path).map_or(path, String::as_str).to_string();
    key.split(':')
        .map(|segment| {
            if !segment.contains('|') {
                return renamed(segment);
            }
            let mut paths: Vec<String> = segment.split('|').map(renamed).collect();
            paths.sort_unstable();
            paths.dedup();
            paths.join("|")
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// Move a public-export key (`<rel_path>::<name>`) onto the renamed path of
/// its entry. Only the path part moves: an export name never names a file.
pub fn remap_public_export_key(key: &str, renames: &FxHashMap<String, String>) -> String {
    key.split_once("::")
        .and_then(|(path, name)| {
            renames
                .get(path)
                .map(|renamed| format!("{renamed}::{name}"))
        })
        .unwrap_or_else(|| key.to_string())
}

/// Whether `key` names no use site: the finding stays the same finding when
/// its use moves to another file (`unlisted-dependency`, `unlisted-binary`,
/// `package-cycle` and `prop-drilling`).
pub fn key_omits_use_site(key: &str) -> bool {
    matches!(
        key.split(':').next(),
        Some("unlisted-dependency" | "unlisted-binary" | "package-cycle" | "prop-drilling")
    )
}

/// The file paths of a dead-code key, as positions of its `:`-separated
/// parts. Position 0 is the rule.
enum PathParts {
    /// The key names no file.
    None,
    /// Each part at these positions is one path.
    Single(&'static [usize]),
    /// The part at this position is a sorted path set.
    Set(usize),
}

/// The path positions of the keys of `rule`, as the `IdentifiedFinding`
/// implementations in `fallow_types::identity` build them.
fn path_parts(rule: &str) -> PathParts {
    match rule {
        // A package-cycle key holds package directories, and the other keys
        // hold package, binary or override names.
        "package-cycle"
        | "unlisted-dependency"
        | "unlisted-binary"
        | "unused-dependency-override"
        | "misconfigured-dependency-override" => PathParts::None,
        "circular-dependency" => PathParts::Set(1),
        "duplicate-export" | "re-export-cycle" => PathParts::Set(2),
        "boundary-violation" => PathParts::Single(&[1, 2]),
        "namespace-escape" => PathParts::Single(&[1, 3]),
        _ => PathParts::Single(&[1]),
    }
}

/// Move the dead-code keys of a base side onto the paths of renamed files.
///
/// Only the parts that hold a file path move. A symbol or a package can have
/// the name of a renamed root file, and its key must not change.
#[must_use]
pub fn remap_dead_code_keys(
    keys: &FxHashSet<String>,
    renames: &FxHashMap<String, String>,
) -> FxHashSet<String> {
    keys.iter()
        .map(|key| remap_dead_code_key(key, renames))
        .collect()
}

/// Move one dead-code key, see [`remap_dead_code_keys`].
pub fn remap_dead_code_key(key: &str, renames: &FxHashMap<String, String>) -> String {
    let mut parts: Vec<String> = key.split(':').map(str::to_string).collect();
    match path_parts(&parts[0]) {
        PathParts::None => {}
        PathParts::Single(positions) => {
            for &position in positions {
                if let Some(part) = parts.get_mut(position)
                    && let Some(renamed) = renames.get(&unescape_key_part(part))
                {
                    *part = escape_key_part(renamed);
                }
            }
        }
        PathParts::Set(position) => {
            let Some(part) = parts.get_mut(position) else {
                return key.to_string();
            };
            let plain = unescape_key_part(part);
            let mut members: Vec<String> = plain
                .split('|')
                .map(|member| {
                    renames
                        .get(&unescape_set_member(member))
                        .map_or_else(|| member.to_string(), |renamed| escape_set_member(renamed))
                })
                .collect();
            members.sort_unstable();
            members.dedup();
            *part = escape_key_part(&members.join("|"));
        }
    }
    parts.join(":")
}

/// The key of a finding about a set of files or packages, split into the text
/// before the set and the members. `None` for a finding about one symbol.
pub fn set_members(key: &str) -> Option<(&str, FxHashSet<&str>)> {
    let position = match key.split(':').next()? {
        "circular-dependency" | "package-cycle" => 1,
        "duplicate-export" | "re-export-cycle" => 2,
        _ => return None,
    };
    let set = key.split(':').nth(position)?;
    let prefix = key.split_inclusive(':').take(position).map(str::len).sum();
    Some((&key[..prefix], set.split('|').collect()))
}

/// The root-relative path of the file that the dead-code `key` names first.
/// `None` for a key without a path, and for a key about a set of files.
pub fn first_path(key: &str) -> Option<String> {
    let mut parts = key.split(':');
    match path_parts(parts.next()?) {
        PathParts::Single(_) => parts.next().map(unescape_key_part),
        PathParts::None | PathParts::Set(_) => None,
    }
}

/// A key part as the finding holds it: `%3A` is `:` and `%25` is `%`.
pub fn unescape_key_part(part: &str) -> String {
    part.replace("%3A", ":").replace("%25", "%")
}

/// A path as a dead-code key part holds it: `%` is `%25` and `:` is `%3A`.
pub fn escape_key_part(path: &str) -> String {
    path.replace('%', "%25").replace(':', "%3A")
}

/// A path as a member of a path set holds it: `%` is `%25` and `|` is `%7C`.
fn escape_set_member(path: &str) -> String {
    path.replace('%', "%25").replace('|', "%7C")
}

fn unescape_set_member(member: &str) -> String {
    member.replace("%7C", "|").replace("%25", "%")
}
