//! The root `package.json` part of the result cache key.
//!
//! The key hashes the fields of the root manifest that a test run can read.
//! A script edit or a new repository link changes the manifest, but no test
//! run reads these fields, so such an edit keeps the stored results. Each
//! field that is not in [`UNREAD_FIELDS`] stays in the key, also a field
//! that Fallow does not know, so a new runner config field changes the key.

use std::path::Path;

use sha2::{Digest, Sha256};

use super::{ABSENT, feed, hex};
use crate::mutation::node_args::manifest_node_test_args;

/// The name of the manifest at the root.
pub const MANIFEST: &str = "package.json";

/// The top-level fields that the key leaves out. A package manager, a
/// registry or a publish step reads them. A runner, Node and a bundler do
/// not read them to load or run a test.
///
/// `name`, `version`, `description` and `engines` stay in the key: a CLI
/// library can read the nearest manifest at run time to print a version or
/// a help text, or to check the Node version. The key cannot see such a
/// read. A test that reads a left-out field at run time is a `file-reads`
/// input, which the key does not hash. A static import of the root manifest
/// sets [`KeyFiles::imports_root_manifest`](super::KeyFiles), and the key
/// then hashes the full file.
///
/// `scripts` gives only the flags of the `node --test` command that the
/// `node:test` adapter passes to each test process.
const UNREAD_FIELDS: [&str; 13] = [
    "keywords",
    "author",
    "contributors",
    "maintainers",
    "license",
    "homepage",
    "bugs",
    "repository",
    "funding",
    "private",
    "publishConfig",
    "files",
    "scripts",
];

/// The key hash of the manifest at `path`. A manifest that is not a JSON
/// object, or that maps an `imports` or `exports` entry to a manifest,
/// gives the hash of its bytes: a module can then import the manifest
/// through a specifier that does not name it. A missing manifest gives
/// [`ABSENT`].
pub fn manifest_hash(path: &Path) -> String {
    let Ok(bytes) = fallow_io::read_guard::read_regular_file(path) else {
        return ABSENT.to_owned();
    };
    let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return hex(&Sha256::digest(&bytes));
    };
    let node_test_args = manifest_node_test_args(&manifest);
    let serde_json::Value::Object(fields) = manifest else {
        return hex(&Sha256::digest(&bytes));
    };
    if ["imports", "exports"]
        .iter()
        .filter_map(|field| fields.get(*field))
        .any(maps_to_a_manifest)
    {
        return hex(&Sha256::digest(&bytes));
    }
    // A filter keeps the order of the other fields. `Map::remove` moves the
    // last field into the gap, so the order would depend on the left-out
    // fields.
    let fields: serde_json::Map<String, serde_json::Value> = fields
        .into_iter()
        .filter(|(name, _)| !UNREAD_FIELDS.contains(&name.as_str()))
        .collect();
    let mut hasher = Sha256::new();
    feed(&mut hasher, "fields");
    feed(
        &mut hasher,
        &serde_json::to_string(&fields).unwrap_or_default(),
    );
    feed(&mut hasher, "node --test flags");
    hasher.update((node_test_args.len() as u64).to_le_bytes());
    for arg in &node_test_args {
        feed(&mut hasher, arg);
    }
    hex(&hasher.finalize())
}

/// True when a target of a package `imports` or `exports` map is a
/// `package.json` file.
fn maps_to_a_manifest(map: &serde_json::Value) -> bool {
    match map {
        serde_json::Value::String(target) => target.rsplit('/').next() == Some(MANIFEST),
        serde_json::Value::Array(targets) => targets.iter().any(maps_to_a_manifest),
        serde_json::Value::Object(entries) => entries.values().any(maps_to_a_manifest),
        _ => false,
    }
}
