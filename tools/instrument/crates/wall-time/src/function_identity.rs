//! The `x_fallow_functionMap` overlay: a stable identity for each `fnMap`
//! entry.
//!
//! This module is the only user of the `sha2` dependency.

use std::{collections::BTreeMap, fmt::Write};

use sha2::{Digest, Sha256};

use oxc_coverage_instrument::CoverageMapFacts;
use oxc_coverage_types::{FileCoverage, FnEntry, FunctionIdentity};

/// Add the `x_fallow_functionMap` overlay to `coverage_map`.
///
/// A composed input source map can fold two functions with different
/// identities onto one declaration. The merge of a deferred remap drops the
/// whole overlay for that conflict, and so does this function.
pub fn add_overlay(coverage_map: &mut FileCoverage, facts: CoverageMapFacts) {
    coverage_map.x_fallow_function_map = (!facts.conflicting_function_fold)
        .then(|| build_function_identity_map(&coverage_map.path, &coverage_map.fn_map));
}

/// Compute the optional `x_fallow_functionMap` overlay from a populated
/// `fn_map`. Each entry's id is `fallow:fn:<8 hex>` derived from
/// `SHA-256(path + name + start_line + "function")` truncated to the first
/// 4 bytes. The byte-equal formula lives in `fallow-cov-protocol` as
/// `function_identity_id`; matching it lets the overlay serve as a
/// cross-surface join key against V8 / Istanbul / source-mapped findings
/// in the fallow ecosystem (protocol invariant: "two producers observing
/// the same function with different positional fidelity MUST produce the
/// same `stable_id`").
///
/// `decl.start.line` is the canonical line input. A rename or moving the
/// function to a different line changes the id; a body edit on the same
/// line does not. Columns survive on the overlay's `decl` / `loc` fields
/// for display and same-line disambiguation, but stay out of the hash so
/// positional fidelity differences between producers cannot fork the join
/// key.
///
/// The path enters the hash verbatim from the `filename` argument passed
/// to `instrument()`; consumers that need stable ids across tools must
/// normalise paths first (`./app.js`, `app.js`, and `/abs/repo/app.js`
/// all hash differently).
fn build_function_identity_map(
    path: &str,
    fn_map: &BTreeMap<String, FnEntry>,
) -> BTreeMap<String, FunctionIdentity> {
    fn_map
        .iter()
        .map(|(key, entry)| {
            (
                key.clone(),
                FunctionIdentity {
                    id: function_identity_id(path, entry),
                    name: entry.name.clone(),
                    path: path.to_string(),
                    decl: entry.decl.clone(),
                    loc: entry.loc.clone(),
                },
            )
        })
        .collect()
}

/// Compute the `fallow:fn:<8 hex>` id for a single `(path, FnEntry)` pair.
/// Bit-equal to `fallow_cov_protocol::function_identity_id(path, name,
/// start_line)`; see [`build_function_identity_map`] for the rationale.
fn function_identity_id(path: &str, entry: &FnEntry) -> String {
    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(entry.name.as_bytes());
    hasher.update(entry.decl.start.line.to_string().as_bytes());
    hasher.update(b"function");
    let digest = hasher.finalize();
    let mut hex = String::with_capacity("fallow:fn:".len() + 8);
    hex.push_str("fallow:fn:");
    for byte in &digest[..4] {
        // `{:02x}` keeps the leading zero on bytes < 0x10 so the suffix is
        // always exactly 8 hex chars, which the protocol's wire contract
        // requires.
        write!(&mut hex, "{byte:02x}").expect("writing to String is infallible");
    }
    hex
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use sha2::{Digest, Sha256};

    use oxc_coverage_types::{FnEntry, Location, Position};

    use super::function_identity_id;

    fn entry(name: &str, start_line: u32) -> FnEntry {
        let pos = |line, column| Position { line, column };
        FnEntry {
            name: name.to_string(),
            line: start_line,
            decl: Location {
                start: pos(start_line, 0),
                end: pos(start_line, 10),
            },
            loc: Location {
                start: pos(start_line, 0),
                end: pos(start_line, 10),
            },
        }
    }

    /// `fallow_cov_protocol::function_identity_id`, reimplemented here so the
    /// byte-equality assertion below needs no dependency on the protocol crate
    /// (which would cycle if the protocol ever depended on
    /// `oxc_coverage_types`). Drift between this and the canonical formula
    /// breaks the cross-surface join; change both together.
    fn protocol_function_identity_id(file: &str, name: &str, start_line: u32) -> String {
        let mut hasher = Sha256::new();
        hasher.update(file.as_bytes());
        hasher.update(name.as_bytes());
        hasher.update(start_line.to_string().as_bytes());
        hasher.update(b"function");
        let digest = hasher.finalize();
        let mut out = String::from("fallow:fn:");
        for byte in &digest[..4] {
            write!(&mut out, "{byte:02x}").unwrap();
        }
        out
    }

    #[test]
    fn function_identity_id_matches_fallow_cov_protocol() {
        for (path, name, line) in [
            ("src/app.ts", "handler", 1u32),
            ("src/app.ts", "handler", 42),
            ("a/b/c.ts", "(anonymous_0)", 7),
            ("computed.ts", "x|y", 3),
        ] {
            let ours = function_identity_id(path, &entry(name, line));
            let theirs = protocol_function_identity_id(path, name, line);
            assert_eq!(
                ours, theirs,
                "x_fallow_functionMap.id must match fallow-cov-protocol \
                 function_identity_id({path:?}, {name:?}, {line})",
            );
        }
    }

    #[test]
    fn function_identity_id_has_fixed_8_hex_suffix() {
        let id = function_identity_id("src/app.ts", &entry("handler", 1));
        assert_eq!(id.len(), "fallow:fn:".len() + 8, "got {id:?}");
        assert!(id.starts_with("fallow:fn:"));
        let hex = &id["fallow:fn:".len()..];
        assert!(
            hex.chars()
                .all(|c| c.is_ascii_hexdigit() && (c.is_ascii_digit() || c.is_lowercase())),
            "suffix must be lowercase hex: {hex:?}",
        );
    }
}
