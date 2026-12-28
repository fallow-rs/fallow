//! The function inventory of a source file with the identities that the
//! runtime coverage instrumenter gives.
//!
//! Production data carries the name and the line that
//! `oxc-coverage-instrument` writes into its `fnMap`. The instrumenter gives
//! no entry to a `#private` method or to a function behind an ignore
//! directive, and the number in `(anonymous_N)` counts only the functions
//! that have an entry. [`walk_instrumented_source`] applies the same rules to
//! the walked inventory.
//!
//! The function map comes from `v8_to_istanbul`. It reads the ignore
//! directives as `instrument` does and generates no code. A call to
//! `instrument` would link the transformer and the code generator into the
//! binary.

use std::path::Path;

use fallow_extract::inventory::InventoryEntry as WalkedEntry;
use oxc_coverage_instrument::{FnEntry, Position, v8_to_istanbul};
use rustc_hash::FxHashMap;

use crate::source::inventory::{InventoryComplexity, InventoryEntry};

/// Return the functions of `source` that the instrumenter counts, with the
/// name and the line that it gives them, and a `source_hash` to complexity
/// map.
///
/// A source that the instrumenter cannot parse keeps the walked entries. Such
/// a file has no production data. A Vue, Svelte or Astro component also keeps the
/// walked entries, because its markup does not parse as a script.
#[must_use]
pub fn walk_instrumented_source(
    path: &Path,
    source: &str,
) -> (Vec<InventoryEntry>, FxHashMap<String, InventoryComplexity>) {
    let (entries, complexity) =
        fallow_extract::inventory::walk_source_with_complexity(path, source);
    let functions = if entries.is_empty() {
        None
    } else {
        instrumented_functions(path, source)
    };
    let entries = match functions {
        Some(functions) => with_instrumented_identities(entries, &functions),
        None => entries.into_iter().map(InventoryEntry::from).collect(),
    };
    let complexity = complexity
        .into_iter()
        .map(|(hash, metrics)| (hash, InventoryComplexity::from(metrics)))
        .collect();
    (entries, complexity)
}

/// The `fnMap` entries of `source`, keyed on the byte offset of the function
/// body. Two functions never have the same body start.
fn instrumented_functions(path: &Path, source: &str) -> Option<FxHashMap<u32, FnEntry>> {
    let coverage = fallow_extract::parse_bounded(source, || {
        v8_to_istanbul(source, &parsed_filename(path), &[], 0).ok()
    })??;
    Some(key_by_body_offset(
        source,
        coverage.fn_map.into_values().collect(),
    ))
}

/// The filename that selects the syntax for the parser. `@fallow-cli/beacon`
/// parses each JavaScript file as JSX.
fn parsed_filename(path: &Path) -> String {
    let is_javascript = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["js", "jsx", "mjs", "cjs"]
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        });
    if is_javascript {
        "source.jsx".to_owned()
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// Keep the entries that production data can have. Number the anonymous
/// functions again, because `(anonymous_N)` counts only the kept entries.
fn with_instrumented_identities(
    entries: Vec<WalkedEntry>,
    functions: &FxHashMap<u32, FnEntry>,
) -> Vec<InventoryEntry> {
    let mut kept: Vec<InventoryEntry> = Vec::with_capacity(entries.len());
    for walked in entries {
        let Some(function) = functions.get(&walked.body_offset) else {
            continue;
        };
        let mut entry = InventoryEntry::from(walked);
        let anonymous = is_anonymous(&entry.name);
        if anonymous && is_private_method(function) {
            continue;
        }
        if anonymous {
            entry.name = format!("(anonymous_{})", kept.len());
        }
        // A declaration takes the line of its name, which can be below the
        // `function` keyword. The start column then moves with the line.
        // `declaration_line` keeps the line of the keyword.
        let start = &function.decl.start;
        if entry.line != start.line {
            entry.line = start.line;
            entry.start_column = start.column + 1;
        }
        kept.push(entry);
    }
    kept
}

/// `v8_to_istanbul` gives a private method the name `#name`, and a private
/// accessor the name `get #name` or `set #name`. The walk gives them no name. A
/// method with the string key `"#name"` has a name in both.
fn is_private_method(function: &FnEntry) -> bool {
    let name = function.name.as_str();
    name.strip_prefix("get ")
        .or_else(|| name.strip_prefix("set "))
        .unwrap_or(name)
        .starts_with('#')
}

/// Convert the body position of each function to a byte offset, in one pass
/// over `source`. The instrumenter counts lines by the ECMAScript line
/// terminators and columns in UTF-16 code units.
fn key_by_body_offset(source: &str, mut functions: Vec<FnEntry>) -> FxHashMap<u32, FnEntry> {
    functions.sort_unstable_by_key(|function| position_key(&function.loc.start));
    let mut keyed = FxHashMap::default();
    let mut pending = functions.into_iter().peekable();
    let (mut line, mut column) = (1_u32, 0_u32);
    let mut chars = source.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        while let Some(function) =
            pending.next_if(|function| position_key(&function.loc.start) <= (line, column))
        {
            keyed.insert(offset as u32, function);
        }
        if pending.peek().is_none() {
            break;
        }
        let ends_line = match ch {
            '\r' => chars.peek().is_none_or(|&(_, next)| next != '\n'),
            '\n' | '\u{2028}' | '\u{2029}' => true,
            _ => false,
        };
        if ends_line {
            line += 1;
            column = 0;
        } else {
            column += ch.len_utf16() as u32;
        }
    }
    keyed
}

const fn position_key(position: &Position) -> (u32, u32) {
    (position.line, position.column)
}

fn is_anonymous(name: &str) -> bool {
    name.starts_with("(anonymous_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identities(path: &str, source: &str) -> Vec<(String, u32)> {
        walk_instrumented_source(Path::new(path), source)
            .0
            .into_iter()
            .map(|entry| (entry.name, entry.line))
            .collect()
    }

    /// Each expected list is the `fnMap` of `oxc-coverage-instrument` with the
    /// options of the beacon. A name or a line that differs has no production
    /// data, so the function reads as untracked.
    #[test]
    fn the_inventory_has_the_identities_of_the_instrumenter() {
        type Case<'a> = (&'a str, &'a str, &'a [(&'a str, u32)]);
        let cases: [Case<'_>; 8] = [
            (
                "private.ts",
                "class A {\n  #m() { return 1; }\n  run() { return this.#m(); }\n  \"#s\"() {}\n}\n(() => new A().run())();\n",
                &[("run", 3), ("#s", 4), ("(anonymous_2)", 6)],
            ),
            (
                "private-accessors.js",
                "class A {\n  get #x() { return 1; }\n  set #x(v) {}\n  static get #y() { return 2; }\n  get \"#s\"() { return 3; }\n}\n(() => new A())();\n",
                &[("get #s", 5), ("(anonymous_1)", 7)],
            ),
            (
                "directive.ts",
                "/* istanbul ignore next */\nfunction skipped() { return () => 1; }\n(() => 2)();\n",
                &[("(anonymous_0)", 3)],
            ),
            (
                "file-directive.js",
                "/* istanbul ignore file */\nexport const all = () => 1;\n",
                &[],
            ),
            (
                "name-line.ts",
                "function\n save() {}\nfunction load() {}\n",
                &[("save", 2), ("load", 3)],
            ),
            ("optional-call.ts", "foo?.(() => 1);\n", &[("foo", 1)]),
            (
                "line-terminators.ts",
                "const a = '\u{1F600}'; const b = () => (1);\r\n// x\u{2028}const c = () => ({ d() {} });\n",
                &[("b", 1), ("c", 3), ("d", 3)],
            ),
            (
                "ts-wrappers.ts",
                concat!(
                    "type F = () => number;\n",
                    "const cast = (() => 1) as F;\n",
                    "const sat = (() => 1) satisfies F;\n",
                    "const nn = (() => 1)!;\n",
                    "const angle = <F>(() => 1);\n",
                    "const obj = { prop: (() => 1) as F };\n",
                    "let assigned: F; assigned = (() => 1) as F;\n",
                    "declare function foo(cb: F): void;\n",
                    "foo((() => 1) as F);\n",
                ),
                &[
                    ("cast", 2),
                    ("sat", 3),
                    ("nn", 4),
                    ("angle", 5),
                    ("prop", 6),
                    ("assigned", 7),
                    ("(anonymous_6)", 9),
                ],
            ),
        ];
        for (path, source, expected) in cases {
            let expected: Vec<(String, u32)> = expected
                .iter()
                .map(|&(name, line)| (name.to_owned(), line))
                .collect();
            assert_eq!(identities(path, source), expected, "{path}");
        }
    }

    /// A map of the whole component has no function of its scripts, so a parser
    /// that accepts the markup would empty the inventory.
    #[test]
    fn a_component_keeps_the_functions_of_its_scripts() {
        let cases = [
            ("a.vue", "<script>const run = () => 1;</script>\n", "run", 1),
            (
                "a.svelte",
                "<script>const run = () => 1;</script>\n",
                "run",
                1,
            ),
            (
                "a.astro",
                "---\n(() => 1)();\n---\n<p />\n",
                "(anonymous_0)",
                2,
            ),
        ];
        for (path, source, name, line) in cases {
            assert_eq!(
                identities(path, source),
                [(name.to_owned(), line)],
                "{path}"
            );
        }
    }

    /// The rows keep the facts of the walk that the instrumenter does not have.
    #[test]
    fn an_entry_keeps_its_hash_and_its_binding() {
        let source = "class A { #m() {} }\nexport const run = () => 1;\nfoo?.(() => 2);\n";
        let (entries, complexity) = walk_instrumented_source(Path::new("a.ts"), source);
        let facts: Vec<_> = entries
            .iter()
            .map(|entry| {
                let hash = entry
                    .source_hash
                    .as_deref()
                    .expect("a short function has a hash");
                assert!(complexity.contains_key(hash), "{}", entry.name);
                (
                    entry.name.as_str(),
                    entry.module_binding.as_deref(),
                    entry.is_callback,
                )
            })
            .collect();
        assert_eq!(facts, [("run", Some("run"), false), ("foo", None, true)]);
    }
}
