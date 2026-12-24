//! The lockfile part of the result cache key.
//!
//! `bun.lock`, `package-lock.json` and `npm-shrinkwrap.json` record the
//! `version` of each workspace package, and the range of each dependency
//! between two workspace packages. The package manager links such a package
//! from its source folder, so these fields select no code. A release changes
//! them and leaves each resolved package equal, so the key leaves them out.
//! The `name` stays in the key, because a module can import its own package
//! by name. The entry that links the package stays in the key too.
//!
//! `pnpm-lock.yaml` and `yarn.lock` do not record the version of a workspace
//! package, so the key hashes their bytes. The same applies to the binary
//! `bun.lockb`, to a lockfile that does not parse, to one with a duplicate
//! key and to one with an unknown `lockfileVersion`.

use std::fmt;
use std::path::Path;

use rustc_hash::FxHashSet;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::{ABSENT, feed, hex};

/// The lockfile names.
const LOCKFILES: [&str; 6] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

/// The fields of a package entry that map a dependency to its range.
const DEPENDENCY_FIELDS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

/// The `lockfileVersion` values of `bun.lock` that [`bun_resolved`] knows.
const BUN_VERSIONS: std::ops::RangeInclusive<u64> = 0..=2;

/// The `lockfileVersion` values of npm that [`npm_resolved`] knows.
const NPM_VERSIONS: std::ops::RangeInclusive<u64> = 2..=3;

/// The lockfile digest: the lockfiles of `root` and of each directory above
/// it. A module below `root` can resolve a package from the `node_modules`
/// folder of each of these directories.
pub fn lockfile_digest(root: &Path) -> String {
    let mut hasher = Sha256::new();
    for dir in root.ancestors() {
        for name in LOCKFILES {
            let path = dir.join(name);
            if path.is_file() {
                feed(&mut hasher, name);
                feed(&mut hasher, &lockfile_hash(&path, name));
            }
        }
    }
    hex(&hasher.finalize())
}

/// The key hash of the lockfile `name` at `path`.
fn lockfile_hash(path: &Path, name: &str) -> String {
    let Ok(bytes) = fallow_io::read_guard::read_regular_file(path) else {
        return ABSENT.to_owned();
    };
    let resolved = match name {
        "bun.lock" => bun_resolved(&bytes),
        "package-lock.json" | "npm-shrinkwrap.json" => npm_resolved(&bytes),
        _ => None,
    };
    match resolved {
        Some(resolved) => {
            let mut hasher = Sha256::new();
            feed(&mut hasher, "resolved");
            feed(&mut hasher, &resolved);
            hex(&hasher.finalize())
        }
        None => hex(&Sha256::digest(&bytes)),
    }
}

/// The text of a `bun.lock` without the release fields of each entry in
/// `workspaces`. An entry of `packages` is an array that starts with
/// `<name>@workspace:<path>` for a linked package.
fn bun_resolved(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let UniqueKeys(mut lock) = fallow_config::jsonc::parse_to_value(text).ok()?;
    if !BUN_VERSIONS.contains(&lock.get("lockfileVersion")?.as_u64()?) {
        return None;
    }
    let linked: FxHashSet<String> = lock
        .get("packages")?
        .as_object()?
        .iter()
        .filter(|(name, package)| {
            package
                .get(0)
                .and_then(Value::as_str)
                .and_then(|id| id.strip_prefix(name.as_str()))
                .is_some_and(|source| source.starts_with("@workspace:"))
        })
        .map(|(name, _)| name.clone())
        .collect();
    for workspace in lock.get_mut("workspaces")?.as_object_mut()?.values_mut() {
        remove_release_fields(workspace.as_object_mut()?, &linked);
    }
    serde_json::to_string(&lock).ok()
}

/// The text of an npm lockfile without the release fields of the root
/// package and of each workspace package. The `packages` map keys an
/// installed package by a path with a `node_modules` folder, and a linked
/// package by its source folder. The root package is the empty path.
fn npm_resolved(bytes: &[u8]) -> Option<String> {
    let UniqueKeys(mut lock) = serde_json::from_slice(bytes).ok()?;
    if !NPM_VERSIONS.contains(&lock.get("lockfileVersion")?.as_u64()?) {
        return None;
    }
    let packages = lock.get_mut("packages")?.as_object_mut()?;
    let linked: FxHashSet<String> = packages
        .iter()
        .filter(|(_, package)| package.get("link") == Some(&Value::Bool(true)))
        .filter_map(|(path, _)| path.strip_prefix("node_modules/").map(str::to_owned))
        .collect();
    for (path, package) in packages {
        if !path.split('/').any(|folder| folder == "node_modules") {
            remove_release_fields(package.as_object_mut()?, &linked);
        }
    }
    remove_version(lock.as_object_mut()?);
    serde_json::to_string(&lock).ok()
}

/// Removes the `version` of a package. `retain` keeps the order of the other
/// fields.
fn remove_version(package: &mut Map<String, Value>) {
    package.retain(|field, _| field != "version");
}

/// Removes the `version` of a workspace package, and clears the range of
/// each dependency on a `linked` package.
fn remove_release_fields(package: &mut Map<String, Value>, linked: &FxHashSet<String>) {
    remove_version(package);
    for field in DEPENDENCY_FIELDS {
        let Some(Value::Object(ranges)) = package.get_mut(field) else {
            continue;
        };
        for (name, range) in ranges {
            if linked.contains(name) {
                *range = Value::Null;
            }
        }
    }
}

/// A JSON value in which no object has the same key two times. Bun installs
/// from the first of two equal keys and [`Value`] keeps the last one, so a
/// file with a duplicate key must not parse.
struct UniqueKeys(Value);

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueKeysVisitor).map(Self)
    }
}

struct UniqueKeysVisitor;

impl<'de> Visitor<'de> for UniqueKeysVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value without a duplicate key")
    }

    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        let mut array = Vec::new();
        while let Some(UniqueKeys(item)) = items.next_element()? {
            array.push(item);
        }
        Ok(Value::Array(array))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some((key, UniqueKeys(value))) = entries.next_entry::<String, _>()? {
            if object.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate key"));
            }
        }
        Ok(Value::Object(object))
    }
}
