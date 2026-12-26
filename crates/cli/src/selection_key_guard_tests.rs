//! `fallow_config::plan_run` is the one rule that decides which of the dead
//! code, duplication and health analyses a run executes. A surface that reads
//! a selection key itself can apply another precedence, so these tests reject
//! each such read outside the `fallow-config` crate.
//!
//! The selection keys are `duplication.enabled` and the `audit.deadCode`,
//! `audit.health` and `audit.duplication` keys.
//!
//! Two checks cover the keys:
//! - A text needle finds `.duplication.enabled` in every Rust file, test files
//!   and macro bodies included.
//! - A syntax visitor finds each read of a selection key in production code.
//!
//! The visitor knows that a binding holds a config section from one of these:
//! - the declared type of the binding,
//! - an untyped `let` whose value is a section, such as `config.audit`,
//! - a destructure of a `duplication` or `audit` field, such as
//!   `let ResolvedConfig { duplication, .. } = config`,
//! - an untyped closure parameter of a method on a value that wraps a
//!   section, such as `config.map(|c| &c.audit).and_then(|audit| audit.duplication)`.
//!
//! Known limit: the visitor cannot see the return type of a method, so
//! `let audit = config.audit_section(); audit.duplication` passes the guard.

use std::borrow::Cow;
use std::ops::Range;

use rustc_hash::{FxHashMap, FxHashSet};
use syn::visit::{self, Visit};

use super::{config_load_guard_tests, env_read_guard_tests, runs_by_default_owner_tests};
use crate::architecture_boundaries::rust_sources_under;

/// A production file outside `fallow-config` that may read a selection key.
struct SelectionKeyOwner {
    path: &'static str,
    /// Each read that the file owns, as `<base>.<field>`, once for each read.
    reads: &'static [&'static str],
    fact: &'static str,
}

const SELECTION_KEY_OWNERS: &[SelectionKeyOwner] = &[];

/// The owner entries of the self-tests of the guard.
const TEST_OWNERS: &[SelectionKeyOwner] = &[SelectionKeyOwner {
    path: "crates/lsp/src/initialization.rs",
    reads: &["config.enabled"],
    fact: "a read for the self-tests of the guard",
}];

#[derive(Default)]
struct WorkspaceGuardScan {
    dup_enabled_offenders: Vec<String>,
    selection_offenders: Vec<String>,
    selection_reads_by_owner: FxHashMap<String, Vec<String>>,
    runs_by_default_found: FxHashMap<String, usize>,
    config_load_found: FxHashMap<String, usize>,
    env_read_found: FxHashMap<String, usize>,
}

#[derive(Clone, Copy)]
struct GuardMask(u8);

impl GuardMask {
    const SELECTION: u8 = 1 << 0;
    const RUNS_BY_DEFAULT: u8 = 1 << 1;
    const CONFIG_LOAD: u8 = 1 << 2;
    const ENV_READ: u8 = 1 << 3;

    fn for_file(
        source_path: &str,
        outside_config: bool,
        prod_source: &str,
        quoted_env_variables: &[String],
    ) -> Self {
        let is_src = source_path.split('/').nth(2) == Some("src");
        let mut bits = 0u8;
        if outside_config && may_read_selection_key(prod_source) {
            bits |= Self::SELECTION;
        }
        if outside_config && is_src && runs_by_default_owner_tests::may_match(prod_source) {
            bits |= Self::RUNS_BY_DEFAULT;
        }
        if source_path.starts_with("crates/cli/src/")
            && config_load_guard_tests::may_match(prod_source)
        {
            bits |= Self::CONFIG_LOAD;
        }
        if is_src && env_read_guard_tests::may_match(prod_source, quoted_env_variables) {
            bits |= Self::ENV_READ;
        }
        Self(bits)
    }

    const fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }

    const fn any(self) -> bool {
        self.0 != 0
    }
}

fn scan_production_ast(
    scan: &mut WorkspaceGuardScan,
    source_path: &str,
    parsed: &syn::File,
    mask: GuardMask,
    env_variables: &[&'static str],
) {
    if mask.has(GuardMask::SELECTION) {
        let reads = selection_key_reads_in_ast(parsed);
        if SELECTION_KEY_OWNERS
            .iter()
            .any(|owner| owner.path == source_path)
        {
            scan.selection_reads_by_owner
                .insert(source_path.to_owned(), reads.clone());
        }
        scan.selection_offenders
            .extend(unowned_reads(source_path, reads, SELECTION_KEY_OWNERS));
    }

    if mask.has(GuardMask::RUNS_BY_DEFAULT) {
        let calls = runs_by_default_owner_tests::calls_in_file(parsed);
        if calls > 0 {
            scan.runs_by_default_found
                .insert(source_path.to_owned(), calls);
        }
    }

    if mask.has(GuardMask::CONFIG_LOAD) {
        let calls = config_load_guard_tests::load_calls_in_file(parsed);
        if calls > 0 {
            scan.config_load_found.insert(source_path.to_owned(), calls);
        }
    }

    if mask.has(GuardMask::ENV_READ) {
        let names = env_read_guard_tests::variable_names_in_file(parsed, env_variables);
        if names > 0 {
            scan.env_read_found.insert(source_path.to_owned(), names);
        }
    }
}

fn scan_workspace_guards(
    root: &std::path::Path,
    all_sources: &[String],
    test_sources: &FxHashSet<String>,
) -> WorkspaceGuardScan {
    let duplication_needle = concat!(".duplication", ".enabled");
    let env_variables = env_read_guard_tests::run_variable_names();
    let quoted_env_variables = env_read_guard_tests::quoted_variable_names(&env_variables);
    let mut scan = WorkspaceGuardScan::default();

    for source_path in all_sources {
        let source = std::fs::read_to_string(root.join(source_path))
            .unwrap_or_else(|error| panic!("read {source_path}: {error}"));
        let outside_config = !source_path.starts_with("crates/config/");

        if outside_config && has_duplication_enabled_needle(&source, duplication_needle) {
            scan.dup_enabled_offenders.push(source_path.clone());
        }
        if test_sources.contains(source_path) {
            continue;
        }

        let prod_source = strip_cfg_test_modules(&source);
        let mask = GuardMask::for_file(
            source_path,
            outside_config,
            &prod_source,
            &quoted_env_variables,
        );
        if !mask.any() {
            continue;
        }

        let parsed = syn::parse_file(&prod_source)
            .unwrap_or_else(|error| panic!("parse {source_path}: {error}"));
        scan_production_ast(&mut scan, source_path, &parsed, mask, &env_variables);
    }

    scan
}

#[test]
fn workspace_source_guards_hold() {
    let root = workspace_root();
    let all_sources = rust_sources_under(["crates"]);
    let test_sources = collect_test_sources(&root, &all_sources);
    let mut failures = Vec::new();

    verify_test_sources_classification(&test_sources, &mut failures);
    let scan = scan_workspace_guards(&root, &all_sources, &test_sources);

    if !scan.dup_enabled_offenders.is_empty() {
        failures.push(format!(
            "duplication.enabled text guard: decide the duplication analysis with fallow_config::plan_run, not with the enabled field: {:?}",
            scan.dup_enabled_offenders
        ));
    }

    if !scan.selection_offenders.is_empty() {
        failures.push(format!(
            "selection_key guard: decide the analyses of a run with fallow_config::plan_run, not with a selection key, or name the read and the fact the file owns in SELECTION_KEY_OWNERS: {:#?}",
            scan.selection_offenders
        ));
    }

    for owner in SELECTION_KEY_OWNERS {
        if owner.fact.is_empty() {
            failures.push(format!(
                "selection_key guard: {} must state the fact it owns",
                owner.path
            ));
        }
        let reads = scan
            .selection_reads_by_owner
            .get(owner.path)
            .map_or(&[][..], Vec::as_slice);
        let missing = missing_owned_reads(owner, reads);
        if !missing.is_empty() {
            failures.push(format!(
                "selection_key guard: {} no longer reads {missing:?}; remove the read from its SELECTION_KEY_OWNERS entry",
                owner.path
            ));
        }
    }

    let runs_by_default_mismatches =
        runs_by_default_owner_tests::verify_callers(&scan.runs_by_default_found);
    if !runs_by_default_mismatches.is_empty() {
        failures.push(format!(
            "runs_by_default guard: {runs_by_default_mismatches:#?}"
        ));
    }

    let config_load_mismatches =
        config_load_guard_tests::verify_open_sites(&scan.config_load_found);
    if !config_load_mismatches.is_empty() {
        failures.push(format!("config_load guard: {config_load_mismatches:#?}"));
    }

    let env_read_mismatches = env_read_guard_tests::verify_name_owners(&scan.env_read_found);
    if !env_read_mismatches.is_empty() {
        failures.push(format!("env_read guard: {env_read_mismatches:#?}"));
    }

    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn has_duplication_enabled_needle(source: &str, needle: &str) -> bool {
    if !source.contains("duplication") || !source.contains("enabled") {
        return false;
    }
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect::<String>()
        .contains(needle)
}

fn verify_test_sources_classification(
    test_sources: &FxHashSet<String>,
    failures: &mut Vec<String>,
) {
    for path in [
        "crates/lsp/src/tests.rs",
        "crates/lsp/src/tests_clone_columns.rs",
        "crates/graph/src/graph/re_exports/tests_name_search.rs",
        "crates/core/src/analyze/unused_deps_tests/mod.rs",
        "crates/core/src/analyze/unused_deps_tests/helpers.rs",
        "crates/cli/src/selection_key_guard_tests.rs",
        "crates/cli/tests/integration/main.rs",
        "crates/extract/src/cache/tests.rs",
    ] {
        if !test_sources.contains(path) {
            failures.push(format!("test_sources guard: {path} is a test source"));
        }
    }
    for path in [
        "crates/cli/src/dispatch_audit_inputs.rs",
        "crates/lsp/src/initialization.rs",
        "crates/graph/src/graph/re_exports/propagate.rs",
    ] {
        if test_sources.contains(path) {
            failures.push(format!("test_sources guard: {path} is production code"));
        }
    }
}

/// Each read in `reads` of the file `source_path` that no owner entry names,
/// as `<path>:<line>: <base>.<field>`. An entry names one read only, so a
/// second read with the same text is not owned.
fn unowned_reads(
    source_path: &str,
    reads: Vec<String>,
    owners: &[SelectionKeyOwner],
) -> Vec<String> {
    let mut owned: Vec<&str> = owners
        .iter()
        .filter(|owner| owner.path == source_path)
        .flat_map(|owner| owner.reads.iter().copied())
        .collect();
    reads
        .into_iter()
        .filter(|read| {
            let Some(index) = owned.iter().position(|key| *key == read_key(read)) else {
                return true;
            };
            owned.swap_remove(index);
            false
        })
        .map(|read| format!("{source_path}:{read}"))
        .collect()
}

/// Each read that `owner` names and that `reads` does not hold.
fn missing_owned_reads(owner: &SelectionKeyOwner, reads: &[String]) -> Vec<&'static str> {
    let mut found: Vec<&str> = reads.iter().map(|read| read_key(read)).collect();
    owner
        .reads
        .iter()
        .copied()
        .filter(|key| {
            let Some(index) = found.iter().position(|read| read == key) else {
                return true;
            };
            found.swap_remove(index);
            false
        })
        .collect()
}

/// The `<base>.<field>` part of a `<line>: <base>.<field>` read.
fn read_key(read: &str) -> &str {
    read.split_once(": ").map_or(read, |(_, key)| key)
}

/// Each Rust file under `crates` that holds tests only: a file in a `tests`
/// folder, a file with `#![cfg(test)]`, and each file that a `#[cfg(test)]`
/// module declaration pulls in, with the files that it declares in turn.
fn collect_test_sources(root: &std::path::Path, all_sources: &[String]) -> FxHashSet<String> {
    let mut test_sources = FxHashSet::default();
    let mut pending = Vec::new();
    let mut parsed_files: FxHashMap<String, Vec<ModDecl>> = FxHashMap::default();
    for source_path in all_sources {
        if is_test_source(source_path) {
            pending.push(source_path.clone());
            continue;
        }
        let Ok(source) = std::fs::read_to_string(root.join(source_path)) else {
            continue;
        };
        if !source.contains("cfg")
            || !source.contains("test")
            || (!has_inner_cfg_attr(&source) && !has_external_mod_decl(&source))
        {
            continue;
        }
        let outline = parse_module_outline(&source);
        if is_cfg_test(&outline.attrs) {
            parsed_files.insert(source_path.clone(), outline.modules);
            pending.push(source_path.clone());
            continue;
        }
        pending.extend(declared_module_files(source_path, &outline.modules, false));
    }
    while let Some(source_path) = pending.pop() {
        if !test_sources.insert(source_path.clone()) {
            continue;
        }
        if let Some(modules) = parsed_files.remove(&source_path) {
            pending.extend(declared_module_files(&source_path, &modules, true));
            continue;
        }
        let Ok(source) = std::fs::read_to_string(root.join(&source_path)) else {
            continue;
        };
        if !has_external_mod_decl(&source) {
            continue;
        }
        let outline = parse_module_outline(&source);
        pending.extend(declared_module_files(&source_path, &outline.modules, true));
    }
    test_sources
}

struct ModuleOutline {
    attrs: Vec<syn::Attribute>,
    modules: Vec<ModDecl>,
}

struct ModDecl {
    attrs: Vec<syn::Attribute>,
    ident: String,
    content: Option<Vec<ModDecl>>,
}

/// Extract inner `cfg` attributes and `mod` declarations by scanning Rust
/// lexical structure directly, avoiding full-file `proc_macro2` tokenization.
fn parse_module_outline(source: &str) -> ModuleOutline {
    let bytes = source.as_bytes();
    let (start, attrs) = parse_inner_attrs(source, bytes, 0, bytes.len(), true);
    let modules = parse_mod_decls_fast(source, bytes, start, bytes.len(), None);
    ModuleOutline { attrs, modules }
}

/// Blank top-level `#[cfg(test)] mod <name> { ... }` blocks with spaces while
/// preserving every newline so AST line numbers remain unchanged.
fn strip_cfg_test_modules(source: &str) -> Cow<'_, str> {
    if !source.contains("cfg") || !source.contains("mod") {
        return Cow::Borrowed(source);
    }
    let bytes = source.as_bytes();
    let (start, _) = parse_inner_attrs(source, bytes, 0, bytes.len(), true);
    let mut ranges = Vec::new();
    let _ = parse_mod_decls_fast(source, bytes, start, bytes.len(), Some(&mut ranges));
    if ranges.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut out = source.as_bytes().to_vec();
    for range in ranges {
        for byte in &mut out[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    Cow::Owned(String::from_utf8(out).expect("blanked ASCII ranges keep valid UTF-8"))
}

fn skip_shebang(bytes: &[u8], end: usize) -> usize {
    if !bytes.starts_with(b"#!") {
        return 0;
    }
    let after = skip_ws_and_comments(bytes, 2);
    if after < end && bytes[after] == b'[' {
        return 0;
    }
    bytes[..end]
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(end)
}

fn next_inner_attr_end(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    if index >= end || bytes[index] != b'#' {
        return None;
    }
    let bang = skip_ws_and_comments(bytes, index + 1);
    if bang >= end || bytes[bang] != b'!' {
        return None;
    }
    let bracket = skip_ws_and_comments(bytes, bang + 1);
    if bracket >= end || bytes[bracket] != b'[' {
        return None;
    }
    skip_balanced(bytes, bracket, end, b'[', b']')
}

fn parse_inner_attrs(
    source: &str,
    bytes: &[u8],
    mut index: usize,
    end: usize,
    allow_shebang: bool,
) -> (usize, Vec<syn::Attribute>) {
    if allow_shebang && index == 0 {
        index = skip_shebang(bytes, end);
    }
    let mut attrs = Vec::new();
    loop {
        index = skip_ws_and_comments(bytes, index);
        let Some(attr_end) = next_inner_attr_end(bytes, index, end) else {
            break;
        };
        let slice = &source[index..attr_end];
        if slice.contains("cfg")
            && let Ok(parsed) = syn::parse::Parser::parse_str(syn::Attribute::parse_inner, slice)
        {
            attrs.extend(parsed);
        }
        index = attr_end;
    }
    (index, attrs)
}

fn parse_outer_attrs(
    source: &str,
    bytes: &[u8],
    mut index: usize,
    end: usize,
) -> (usize, Vec<syn::Attribute>) {
    let mut attrs = Vec::new();
    loop {
        index = skip_ws_and_comments(bytes, index);
        if index >= end || bytes[index] != b'#' {
            break;
        }
        let bracket = skip_ws_and_comments(bytes, index + 1);
        if bracket >= end || bytes[bracket] != b'[' {
            break;
        }
        let Some(attr_end) = skip_balanced(bytes, bracket, end, b'[', b']') else {
            break;
        };
        let slice = &source[index..attr_end];
        if (slice.contains("cfg") || slice.contains("path"))
            && let Ok(parsed) = syn::parse::Parser::parse_str(syn::Attribute::parse_outer, slice)
        {
            attrs.extend(parsed);
        }
        index = attr_end;
    }
    (index, attrs)
}

fn is_keyword(bytes: &[u8], index: usize, end: usize, keyword: &[u8]) -> bool {
    let kw_end = index + keyword.len();
    kw_end <= end
        && &bytes[index..kw_end] == keyword
        && (kw_end == end || !is_ident_byte(bytes[kw_end]))
}

fn skip_visibility(bytes: &[u8], mut index: usize, end: usize) -> usize {
    index = skip_ws_and_comments(bytes, index);
    if is_keyword(bytes, index, end, b"pub") {
        index = skip_ws_and_comments(bytes, index + 3);
        if index < end
            && bytes[index] == b'('
            && let Some(after) = skip_balanced(bytes, index, end, b'(', b')')
        {
            index = after;
        }
    }
    index
}

fn read_ident(source: &str, bytes: &[u8], index: usize, end: usize) -> Option<(String, usize)> {
    let mut cursor = skip_ws_and_comments(bytes, index);
    if cursor + 1 < end && bytes[cursor] == b'r' && bytes[cursor + 1] == b'#' {
        cursor += 2;
    }
    let start = cursor;
    while cursor < end && is_ident_byte(bytes[cursor]) {
        cursor += 1;
    }
    (cursor > start).then(|| (source[start..cursor].to_owned(), cursor))
}

fn parse_mod_item(
    source: &str,
    cursor: usize,
    end: usize,
    trivia_start: usize,
    mut attrs: Vec<syn::Attribute>,
    cfg_test_ranges: Option<&mut Vec<Range<usize>>>,
) -> Option<(usize, Option<ModDecl>)> {
    let bytes = source.as_bytes();
    if !is_keyword(bytes, cursor, end, b"mod") {
        return None;
    }
    let (ident, name_end) = read_ident(source, bytes, cursor + 3, end)?;
    let after_ident = skip_ws_and_comments(bytes, name_end);
    if after_ident < end && bytes[after_ident] == b';' {
        return Some((
            after_ident + 1,
            Some(ModDecl {
                attrs,
                ident,
                content: None,
            }),
        ));
    }
    if after_ident >= end || bytes[after_ident] != b'{' {
        return None;
    }
    let brace_end = skip_balanced(bytes, after_ident, end, b'{', b'}')?;
    if let Some(ranges) = cfg_test_ranges
        && is_cfg_test(&attrs)
    {
        ranges.push(trivia_start..brace_end);
        return Some((brace_end, None));
    }
    let (inner_start, inner_attrs) =
        parse_inner_attrs(source, bytes, after_ident + 1, brace_end - 1, false);
    attrs.extend(inner_attrs);
    let inner_mods = parse_mod_decls_fast(source, bytes, inner_start, brace_end - 1, None);
    Some((
        brace_end,
        Some(ModDecl {
            attrs,
            ident,
            content: Some(inner_mods),
        }),
    ))
}

fn skip_trivia_or_literal(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    let next = skip_ws_and_comments(bytes, index);
    if next != index {
        return Some(next);
    }
    skip_string_or_char(bytes, index, end)
}

fn skip_non_mod_item(bytes: &[u8], mut cursor: usize, end: usize) -> usize {
    while cursor < end {
        if let Some(next) = skip_trivia_or_literal(bytes, cursor, end) {
            cursor = next;
            continue;
        }
        match bytes[cursor] {
            b';' => return cursor + 1,
            b'{' => return skip_balanced(bytes, cursor, end, b'{', b'}').unwrap_or(end),
            b'(' => cursor = skip_balanced(bytes, cursor, end, b'(', b')').unwrap_or(end),
            b'[' => cursor = skip_balanced(bytes, cursor, end, b'[', b']').unwrap_or(end),
            _ => cursor += 1,
        }
    }
    cursor
}

fn parse_mod_decls_fast(
    source: &str,
    bytes: &[u8],
    mut index: usize,
    end: usize,
    mut cfg_test_ranges: Option<&mut Vec<Range<usize>>>,
) -> Vec<ModDecl> {
    let mut modules = Vec::new();
    while index < end {
        let trivia_start = index;
        index = skip_ws_and_comments(bytes, index);
        if index >= end {
            break;
        }
        if bytes[index] == b';' {
            index += 1;
            continue;
        }
        let (after_attrs, attrs) = parse_outer_attrs(source, bytes, index, end);
        let cursor = skip_ws_and_comments(bytes, skip_visibility(bytes, after_attrs, end));
        if let Some((next_index, decl)) = parse_mod_item(
            source,
            cursor,
            end,
            trivia_start,
            attrs,
            cfg_test_ranges.as_deref_mut(),
        ) {
            if let Some(decl) = decl {
                modules.push(decl);
            }
            index = next_index;
            continue;
        }
        index = skip_non_mod_item(bytes, cursor, end);
    }
    modules
}

fn skip_balanced(bytes: &[u8], open_idx: usize, end: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open_idx + 1;
    while index < end && depth > 0 {
        if let Some(next) = skip_trivia_or_literal(bytes, index, end) {
            index = next;
            continue;
        }
        if bytes[index] == open {
            depth += 1;
        } else if bytes[index] == close {
            depth -= 1;
        }
        index += 1;
    }
    (depth == 0).then_some(index)
}

fn skip_prefixed_literal(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    let next = *bytes.get(index + 1)?;
    let byte = bytes[index];
    if matches!(byte, b'b' | b'c') && next == b'"' {
        return Some(skip_quoted(bytes, index + 2, end, b'"'));
    }
    if byte == b'b' && next == b'\'' {
        return Some(skip_quoted(bytes, index + 2, end, b'\''));
    }
    None
}

fn skip_raw_string_start(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    let byte = bytes[index];
    let r_pos = if byte == b'r' {
        index
    } else if matches!(byte, b'b' | b'c') && bytes.get(index + 1) == Some(&b'r') {
        index + 1
    } else {
        return None;
    };
    let mut hashes = 0usize;
    let mut cursor = r_pos + 1;
    while cursor < end && bytes[cursor] == b'#' {
        hashes += 1;
        cursor += 1;
    }
    (cursor < end && bytes[cursor] == b'"').then(|| skip_raw_string(bytes, cursor + 1, end, hashes))
}

fn skip_char_literal(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    let next = *bytes.get(index + 1)?;
    if next == b'\\' {
        return Some(skip_quoted(bytes, index + 1, end, b'\''));
    }
    if next == b'\'' {
        return None;
    }
    let close = index + 1 + utf8_char_len(next);
    (close < end && bytes[close] == b'\'').then_some(close + 1)
}

fn skip_string_or_char(bytes: &[u8], index: usize, end: usize) -> Option<usize> {
    let byte = bytes[index];
    if byte == b'"' {
        return Some(skip_quoted(bytes, index + 1, end, b'"'));
    }
    if byte == b'\'' {
        return skip_char_literal(bytes, index, end);
    }
    let prev_ident = index > 0 && is_ident_byte(bytes[index - 1]);
    if prev_ident {
        return None;
    }
    skip_prefixed_literal(bytes, index, end).or_else(|| skip_raw_string_start(bytes, index, end))
}

const fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if first_byte < 0xE0 {
        2
    } else if first_byte < 0xF0 {
        3
    } else {
        4
    }
}

fn skip_quoted(bytes: &[u8], mut index: usize, end: usize, quote: u8) -> usize {
    while index < end {
        if bytes[index] == b'\\' {
            index = (index + 2).min(end);
            continue;
        }
        if bytes[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    end
}

fn skip_raw_string(bytes: &[u8], mut index: usize, end: usize, hashes: usize) -> usize {
    while index < end {
        if bytes[index] == b'"' && index + hashes < end {
            let mut matched = true;
            for offset in 1..=hashes {
                if bytes[index + offset] != b'#' {
                    matched = false;
                    break;
                }
            }
            if matched {
                return index + hashes + 1;
            }
        }
        index += 1;
    }
    end
}

/// Skip whitespace and Rust comments starting at byte offset `index`.
fn skip_ws_and_comments(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'/' {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if index + 1 < bytes.len() && bytes[index] == b'/' && bytes[index + 1] == b'*' {
            index += 2;
            let mut depth = 1usize;
            while index + 1 < bytes.len() && depth > 0 {
                if bytes[index] == b'/' && bytes[index + 1] == b'*' {
                    depth += 1;
                    index += 2;
                } else if bytes[index] == b'*' && bytes[index + 1] == b'/' {
                    depth -= 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            continue;
        }
        break;
    }
    index
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

/// Whether `source` contains an inner `cfg` attribute (`#![cfg(...)]`).
fn has_inner_cfg_attr(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'#' {
            let bang = skip_ws_and_comments(bytes, index + 1);
            if bang < bytes.len() && bytes[bang] == b'!' {
                let bracket = skip_ws_and_comments(bytes, bang + 1);
                if bracket < bytes.len() && bytes[bracket] == b'[' {
                    let ident = skip_ws_and_comments(bytes, bracket + 1);
                    if bytes[ident..].starts_with(b"cfg")
                        && (ident + 3 >= bytes.len() || !is_ident_byte(bytes[ident + 3]))
                    {
                        return true;
                    }
                }
            }
        }
        index += 1;
    }
    false
}

/// Whether `source` contains an external module declaration (`mod <ident>;`).
fn has_external_mod_decl(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut search = 0;
    while let Some(offset) = source[search..].find("mod") {
        let start = search + offset;
        let end = start + 3;
        search = end;
        if start > 0 && is_ident_byte(bytes[start - 1]) {
            continue;
        }
        if end < bytes.len() && is_ident_byte(bytes[end]) {
            continue;
        }
        let mut cursor = skip_ws_and_comments(bytes, end);
        if cursor + 1 < bytes.len() && bytes[cursor] == b'r' && bytes[cursor + 1] == b'#' {
            cursor += 2;
        }
        let ident_start = cursor;
        while cursor < bytes.len() && is_ident_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor == ident_start {
            continue;
        }
        cursor = skip_ws_and_comments(bytes, cursor);
        if cursor < bytes.len() && bytes[cursor] == b';' {
            return true;
        }
    }
    false
}

/// The files of the module declarations in `modules` of the file `source_path`.
/// With `all`, each declaration counts. Otherwise only a declaration under
/// `#[cfg(test)]` counts.
fn declared_module_files(source_path: &str, modules: &[ModDecl], all: bool) -> Vec<String> {
    let (dir, file_name) = source_path.rsplit_once('/').unwrap_or(("", source_path));
    let own_dir = if matches!(file_name, "mod.rs" | "lib.rs" | "main.rs") {
        dir.to_owned()
    } else {
        format!("{dir}/{}", file_name.trim_end_matches(".rs"))
    };
    let mut files = Vec::new();
    collect_declared_module_files(dir, &own_dir, modules, all, &mut files);
    files
}

/// `dir` is the folder of the declaring file, for a `#[path]` attribute.
/// `module_dir` is the folder of the child modules of `modules`.
fn collect_declared_module_files(
    dir: &str,
    module_dir: &str,
    modules: &[ModDecl],
    all: bool,
    out: &mut Vec<String>,
) {
    for module in modules {
        let counts = all || is_cfg_test(&module.attrs);
        let name = module.ident.as_str();
        if let Some(inner) = &module.content {
            let inner_dir = format!("{module_dir}/{name}");
            collect_declared_module_files(&inner_dir, &inner_dir, inner, counts, out);
            continue;
        }
        if !counts {
            continue;
        }
        let candidates = match path_attribute(&module.attrs) {
            Some(path) => vec![format!("{dir}/{path}")],
            None => vec![
                format!("{module_dir}/{name}.rs"),
                format!("{module_dir}/{name}/mod.rs"),
                format!("{dir}/{name}.rs"),
                format!("{dir}/{name}/mod.rs"),
            ],
        };
        if let Some(file) = candidates
            .into_iter()
            .map(|candidate| normalize_path(&candidate))
            .find(|candidate| workspace_root().join(candidate).is_file())
        {
            out.push(file);
        }
    }
}

/// The value of a `#[path = "..."]` attribute.
fn path_attribute(attrs: &[syn::Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        let syn::Meta::NameValue(name_value) = &attr.meta else {
            return None;
        };
        if !name_value.path.is_ident("path") {
            return None;
        }
        let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) = &name_value.value
        else {
            return None;
        };
        Some(value.value())
    })
}

/// `path` without `.` parts, and with each `..` part applied.
fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

fn may_read_selection_key(source: &str) -> bool {
    let may_read_audit = (source.contains("AuditConfig")
        && (source.contains("dead_code")
            || source.contains("health")
            || source.contains("duplication")))
        || (source.contains("audit")
            && has_dot_field(source, &["dead_code", "health", "duplication"]));
    let may_read_duplication = (source.contains("DuplicationConfig") && source.contains("enabled"))
        || (source.contains("duplication") && has_dot_field(source, &["enabled"]));
    may_read_audit || may_read_duplication
}

fn has_dot_field(source: &str, fields: &[&str]) -> bool {
    let bytes = source.as_bytes();
    let mut search = 0;
    while let Some(offset) = source[search..].find('.') {
        let dot = search + offset;
        search = dot + 1;
        let mut cursor = skip_ws_and_comments(bytes, dot + 1);
        if cursor + 1 < bytes.len() && bytes[cursor] == b'r' && bytes[cursor + 1] == b'#' {
            cursor += 2;
        }
        let ident_start = cursor;
        while cursor < bytes.len() && is_ident_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor > ident_start && fields.contains(&&source[ident_start..cursor]) {
            return true;
        }
    }
    false
}

fn selection_key_reads_in_ast(file: &syn::File) -> Vec<String> {
    let mut visitor = SelectionKeyVisitor::default();
    visitor.visit_file(file);
    visitor.reads
}

fn workspace_root() -> std::path::PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .join("../..")
}

/// Whether a file is in a `tests` folder. Cargo builds such a file as an
/// integration test, without a module declaration in production code.
fn is_test_source(source_path: &str) -> bool {
    source_path.split('/').any(|part| part == "tests")
}

/// Each read of a selection key in `source`, as `<line>: <base>.<field>`.
fn selection_key_reads(source: &str) -> syn::Result<Vec<String>> {
    let file = syn::parse_file(source)?;
    Ok(selection_key_reads_in_ast(&file))
}

/// A config section that holds selection keys.
#[derive(Clone, Copy)]
enum Section {
    Audit,
    Duplication,
}

impl Section {
    /// The section that a field access with this name gives, as in
    /// `config.audit`.
    fn from_field(name: &str) -> Option<Self> {
        match name {
            "audit" => Some(Self::Audit),
            "duplication" => Some(Self::Duplication),
            _ => None,
        }
    }

    /// The section of a declared type, as in `cfg: &fallow_config::AuditConfig`.
    fn from_type(ty: &syn::Type) -> Option<Self> {
        match ty {
            syn::Type::Reference(reference) => Self::from_type(&reference.elem),
            syn::Type::Paren(paren) => Self::from_type(&paren.elem),
            syn::Type::Path(type_path) => Self::from_path(&type_path.path),
            _ => None,
        }
    }

    fn from_path(path: &syn::Path) -> Option<Self> {
        let name = path.segments.last()?.ident.to_string();
        if name.ends_with("AuditConfig") {
            Some(Self::Audit)
        } else if name.ends_with("DuplicationConfig") {
            Some(Self::Duplication)
        } else {
            None
        }
    }

    fn covers(self, field: &str) -> bool {
        match self {
            Self::Audit => matches!(field, "dead_code" | "health" | "duplication"),
            Self::Duplication => field == "enabled",
        }
    }
}

/// The methods that give the section of their receiver.
const KEEP_SECTION_METHODS: &[&str] = &[
    "as_deref",
    "as_mut",
    "as_ref",
    "clone",
    "cloned",
    "copied",
    "expect",
    "filter",
    "inspect",
    "into_iter",
    "iter",
    "ok",
    "unwrap",
    "unwrap_or_default",
];

/// The methods that give the section of their closure value.
const MAP_SECTION_METHODS: &[&str] = &["and_then", "filter_map", "flat_map", "map"];

#[derive(Default)]
struct SelectionKeyVisitor {
    /// The bindings of a config section in each open function, innermost last.
    scopes: Vec<FxHashMap<String, Section>>,
    reads: Vec<String>,
}

impl SelectionKeyVisitor {
    fn binding(&self, name: &str) -> Option<Section> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn bind(&mut self, name: String, section: Section) {
        if self.scopes.is_empty() {
            self.scopes.push(FxHashMap::default());
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, section);
        }
    }

    /// The section that `expr` gives, when `expr` is a section field access or
    /// a section binding.
    fn section_of(&self, expr: &syn::Expr) -> Option<Section> {
        match expr {
            syn::Expr::Field(field) => match &field.member {
                syn::Member::Named(name) => Section::from_field(&name.to_string()),
                syn::Member::Unnamed(_) => None,
            },
            syn::Expr::Path(path) if path.qself.is_none() => {
                let ident = path.path.get_ident()?;
                self.binding(&ident.to_string())
            }
            syn::Expr::Reference(reference) => self.section_of(&reference.expr),
            syn::Expr::Paren(paren) => self.section_of(&paren.expr),
            syn::Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
                self.section_of(&unary.expr)
            }
            syn::Expr::MethodCall(call) => self.section_of_method_call(call),
            _ => None,
        }
    }

    /// The section that a value which wraps a section gives, as in
    /// `config.map(|c| &c.audit)` or `audit.as_ref()`.
    fn section_of_method_call(&self, call: &syn::ExprMethodCall) -> Option<Section> {
        let method = call.method.to_string();
        if KEEP_SECTION_METHODS.contains(&method.as_str()) {
            return self.section_of(&call.receiver);
        }
        if !MAP_SECTION_METHODS.contains(&method.as_str()) {
            return None;
        }
        call.args.iter().find_map(|arg| match arg {
            syn::Expr::Closure(closure) => self.section_of(&closure.body),
            _ => None,
        })
    }

    fn record(&mut self, line: usize, base: &str, field: &str) {
        self.reads.push(format!("{line}: {base}.{field}"));
    }

    fn in_scope(&mut self, walk: impl FnOnce(&mut Self)) {
        self.scopes.push(FxHashMap::default());
        walk(self);
        self.scopes.pop();
    }

    /// Scan the tokens of a macro body for `<base> . <field>`. A base after a
    /// `.` is a field access, and other bases are bindings.
    fn scan_tokens(&mut self, cursor: syn::buffer::Cursor<'_>) {
        let mut tokens: Vec<Token> = Vec::new();
        let mut cursor = cursor;
        while !cursor.eof() {
            if let Some((ident, next)) = cursor.ident() {
                tokens.push(Token::Ident(ident.to_string(), ident.span().start().line));
                cursor = next;
            } else if let Some((punct, next)) = cursor.punct() {
                tokens.push(if punct.as_char() == '.' {
                    Token::Dot
                } else {
                    Token::Other
                });
                cursor = next;
            } else if let Some((inside, _, _, next)) = cursor.any_group() {
                self.scan_tokens(inside);
                tokens.push(Token::Other);
                cursor = next;
            } else if let Some((_, next)) = cursor.token_tree() {
                tokens.push(Token::Other);
                cursor = next;
            } else {
                break;
            }
        }
        for (index, window) in tokens.windows(3).enumerate() {
            let [Token::Ident(base, line), Token::Dot, Token::Ident(field, _)] = window else {
                continue;
            };
            let after_dot = index > 0 && matches!(tokens[index - 1], Token::Dot);
            let section = if after_dot {
                Section::from_field(base)
            } else {
                self.binding(base)
            };
            if section.is_some_and(|section| section.covers(field)) {
                self.record(*line, base, field);
            }
        }
    }
}

/// One token of a macro body. A group counts as one other token.
enum Token {
    Ident(String, usize),
    Dot,
    Other,
}

/// The cargo feature that only `[dev-dependencies]` enable. Code behind it
/// compiles only for tests and benches.
const TEST_SUPPORT_FEATURE: &str = "testing";

/// Whether a `cfg` attribute in `attrs` lets the item compile only in a test
/// build. Such an item is test code for the source guards.
pub(super) fn is_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr
                .parse_args::<syn::Meta>()
                .is_ok_and(|predicate| needs_test_build(&predicate))
    })
}

/// Whether the `cfg` predicate is false in each build without `test` and
/// without the test-support feature.
///
/// A `not(..)` gives `false`, because the guards must scan code that can
/// compile outside a test build. An unknown or unparsable form gives `false`
/// for the same reason.
fn needs_test_build(predicate: &syn::Meta) -> bool {
    match predicate {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) => {
            let Ok(operands) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                operands.iter().any(needs_test_build)
            } else if list.path.is_ident("any") {
                !operands.is_empty() && operands.iter().all(needs_test_build)
            } else {
                false
            }
        }
        syn::Meta::NameValue(pair) => {
            pair.path.is_ident("feature")
                && matches!(
                    &pair.value,
                    syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(name), .. })
                        if name.value() == TEST_SUPPORT_FEATURE
                )
        }
    }
}

const fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(item) => item.attrs.as_slice(),
        syn::Item::Enum(item) => item.attrs.as_slice(),
        syn::Item::ExternCrate(item) => item.attrs.as_slice(),
        syn::Item::Fn(item) => item.attrs.as_slice(),
        syn::Item::ForeignMod(item) => item.attrs.as_slice(),
        syn::Item::Impl(item) => item.attrs.as_slice(),
        syn::Item::Macro(item) => item.attrs.as_slice(),
        syn::Item::Mod(item) => item.attrs.as_slice(),
        syn::Item::Static(item) => item.attrs.as_slice(),
        syn::Item::Struct(item) => item.attrs.as_slice(),
        syn::Item::Trait(item) => item.attrs.as_slice(),
        syn::Item::TraitAlias(item) => item.attrs.as_slice(),
        syn::Item::Type(item) => item.attrs.as_slice(),
        syn::Item::Union(item) => item.attrs.as_slice(),
        syn::Item::Use(item) => item.attrs.as_slice(),
        _ => &[],
    }
}

const fn impl_item_attrs(item: &syn::ImplItem) -> &[syn::Attribute] {
    match item {
        syn::ImplItem::Const(item) => item.attrs.as_slice(),
        syn::ImplItem::Fn(item) => item.attrs.as_slice(),
        syn::ImplItem::Type(item) => item.attrs.as_slice(),
        syn::ImplItem::Macro(item) => item.attrs.as_slice(),
        _ => &[],
    }
}

impl<'ast> Visit<'ast> for SelectionKeyVisitor {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !is_cfg_test(item_attrs(item)) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if !is_cfg_test(impl_item_attrs(item)) {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.in_scope(|visitor| visit::visit_item_fn(visitor, item));
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.in_scope(|visitor| visit::visit_impl_item_fn(visitor, item));
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        self.in_scope(|visitor| visit::visit_trait_item_fn(visitor, item));
    }

    fn visit_pat_type(&mut self, pat_type: &'ast syn::PatType) {
        if let syn::Pat::Ident(pat) = pat_type.pat.as_ref()
            && let Some(section) = Section::from_type(&pat_type.ty)
        {
            self.bind(pat.ident.to_string(), section);
        }
        visit::visit_pat_type(self, pat_type);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        visit::visit_local(self, local);
        if let syn::Pat::Ident(pat) = &local.pat
            && let Some(init) = &local.init
            && let Some(section) = self.section_of(&init.expr)
        {
            self.bind(pat.ident.to_string(), section);
        }
    }

    fn visit_expr_field(&mut self, expr: &'ast syn::ExprField) {
        if let syn::Member::Named(field) = &expr.member {
            let field_name = field.to_string();
            if self
                .section_of(&expr.base)
                .is_some_and(|section| section.covers(&field_name))
            {
                let base = match expr.base.as_ref() {
                    syn::Expr::Field(base) => match &base.member {
                        syn::Member::Named(name) => name.to_string(),
                        syn::Member::Unnamed(_) => String::new(),
                    },
                    syn::Expr::Path(path) => path
                        .path
                        .get_ident()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                self.record(field.span().start().line, &base, &field_name);
            }
        }
        visit::visit_expr_field(self, expr);
    }

    fn visit_pat_struct(&mut self, pat: &'ast syn::PatStruct) {
        for field in &pat.fields {
            if let syn::Member::Named(name) = &field.member
                && let Some(section) = Section::from_field(&name.to_string())
                && let syn::Pat::Ident(binding) = field.pat.as_ref()
            {
                self.bind(binding.ident.to_string(), section);
            }
        }
        if let Some(section) = Section::from_path(&pat.path) {
            for field in &pat.fields {
                let syn::Member::Named(name) = &field.member else {
                    continue;
                };
                let field_name = name.to_string();
                if section.covers(&field_name) && !matches!(field.pat.as_ref(), syn::Pat::Wild(_)) {
                    let type_name = pat
                        .path
                        .segments
                        .last()
                        .map(|segment| segment.ident.to_string())
                        .unwrap_or_default();
                    self.record(name.span().start().line, &type_name, &field_name);
                }
            }
        }
        visit::visit_pat_struct(self, pat);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let receiver_section = self.section_of(&call.receiver);
        for attr in &call.attrs {
            self.visit_attribute(attr);
        }
        self.visit_expr(&call.receiver);
        if let Some(turbofish) = &call.turbofish {
            self.visit_angle_bracketed_generic_arguments(turbofish);
        }
        for arg in &call.args {
            match (arg, receiver_section) {
                (syn::Expr::Closure(closure), Some(section)) => self.in_scope(|visitor| {
                    for input in &closure.inputs {
                        if let syn::Pat::Ident(param) = input {
                            visitor.bind(param.ident.to_string(), section);
                        }
                    }
                    visitor.visit_expr_closure(closure);
                }),
                _ => self.visit_expr(arg),
            }
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let buffer = syn::buffer::TokenBuffer::new2(mac.tokens.clone());
        self.scan_tokens(buffer.begin());
        visit::visit_macro(self, mac);
    }
}

fn reads(source: &str) -> Vec<String> {
    selection_key_reads(source).expect("inline source parses")
}

#[test]
fn guard_flags_a_read_through_an_untyped_section_binding() {
    let source = "fn f(config: FallowConfig) -> bool { let audit_cfg = config.audit; audit_cfg.duplication.is_some() }";
    assert_eq!(reads(source), ["1: audit_cfg.duplication"]);
}

#[test]
fn guard_flags_a_read_through_a_typed_binding() {
    let source = "fn f(cfg: &fallow_config::AuditConfig) -> bool {\n    cfg.health.is_some()\n}";
    assert_eq!(reads(source), ["2: cfg.health"]);
}

#[test]
fn guard_flags_a_read_through_a_section_field() {
    // The split literal keeps the text needle quiet on this file.
    let source = concat!(
        "fn f(config: &ResolvedConfig) -> bool { config.duplication",
        ".enabled && config.audit.dead_code.is_none() }"
    );
    assert_eq!(
        reads(source),
        ["1: duplication.enabled", "1: audit.dead_code"]
    );
}

#[test]
fn guard_flags_a_read_inside_a_macro() {
    let source = "fn f(config: &FallowConfig) -> bool { let audit_cfg = &config.audit; matches!(audit_cfg.duplication, Some(false)) }";
    assert_eq!(reads(source), ["1: audit_cfg.duplication"]);
    let source = "fn f(config: &FallowConfig) { assert!(config.audit.health.is_none()); }";
    assert_eq!(reads(source), ["1: audit.health"]);
}

#[test]
fn guard_flags_a_destructure_that_binds_a_key() {
    let source =
        "fn f(cfg: &AuditConfig) { let AuditConfig { duplication, health: h, .. } = cfg; }";
    assert_eq!(
        reads(source),
        ["1: AuditConfig.duplication", "1: AuditConfig.health"]
    );
    let source =
        "fn f(cfg: &AuditConfig) { let AuditConfig { duplication: _, health: _, .. } = cfg; }";
    assert!(reads(source).is_empty());
}

#[test]
fn guard_does_not_flag_a_struct_literal_write() {
    let source = "fn f() -> DuplicationConfig { DuplicationConfig { enabled: true, ..DuplicationConfig::default() } }";
    assert!(reads(source).is_empty());
}

#[test]
fn guard_skips_test_code() {
    let source = concat!(
        "#[cfg(test)]\nmod tests {\n    fn f(cfg: &AuditConfig) -> bool { cfg.duplication.is_some() }\n}\n",
        "impl X {\n    #[cfg(test)]\n    fn g(config: &FallowConfig) -> bool { config.duplication",
        ".enabled }\n}"
    );
    assert!(reads(source).is_empty());
    assert!(is_test_source("crates/cli/tests/integration/main.rs"));
    assert!(!is_test_source("crates/cli/src/dispatch_audit_inputs.rs"));
}

#[test]
fn guard_resolves_the_file_of_a_module_declaration() {
    let outline = parse_module_outline(concat!(
        "mod production;\n",
        "#[cfg(test)]\n#[path = \"run_plan_tests.rs\"]\nmod tests;\n",
        "#[cfg(test)]\nmod inline { mod nested; }\n",
    ));
    let source_path = "crates/config/src/config/run_plan.rs";
    assert_eq!(
        declared_module_files(source_path, &outline.modules, false),
        ["crates/config/src/config/run_plan_tests.rs"]
    );
    assert_eq!(normalize_path("crates/a/./b/../c.rs"), "crates/a/c.rs");
}

#[test]
fn guard_does_not_flag_fields_of_other_types() {
    let source = "fn f(analyses: AuditAnalysisSelection, args: &AuditDispatchArgs) -> bool { analyses.duplication || args.duplication || args.health.is_some() || format!(\"{}\", analyses.dead_code).is_empty() }";
    assert!(reads(source).is_empty());
}

#[test]
fn guard_flags_a_read_through_a_destructured_parent_config() {
    let source = "fn f(config: &ResolvedConfig) -> bool { let ResolvedConfig { duplication, .. } = config; duplication.enabled }";
    assert_eq!(reads(source), ["1: duplication.enabled"]);
    let source = "fn f(config: &FallowConfig) -> bool { let FallowConfig { audit: a, .. } = config; a.duplication.is_some() }";
    assert_eq!(reads(source), ["1: a.duplication"]);
}

#[test]
fn guard_flags_a_read_through_an_untyped_closure_parameter() {
    let source = "fn f(config: Option<&ResolvedConfig>) -> bool { config.map(|c| &c.audit).and_then(|audit| audit.duplication).unwrap_or(true) }";
    assert_eq!(reads(source), ["1: audit.duplication"]);
    let source = "fn f(load: Option<FallowConfig>) -> Option<bool> { let audit = load.map(|config| config.audit); audit.as_ref().and_then(|a| a.health) }";
    assert_eq!(reads(source), ["1: a.health"]);
}

#[test]
fn guard_does_not_bind_a_closure_parameter_of_another_value() {
    let source = "fn f(args: Option<&AuditDispatchArgs>) -> bool { args.map(|a| a.duplication).unwrap_or(false) }";
    assert!(reads(source).is_empty());
}

#[test]
fn guard_flags_a_read_in_an_owner_file_that_the_owner_does_not_name() {
    let owner = &TEST_OWNERS[0];
    let found = vec![
        "148: config.enabled".to_owned(),
        "200: cfg.duplication".to_owned(),
    ];
    assert_eq!(
        unowned_reads(owner.path, found, TEST_OWNERS),
        [format!("{}:200: cfg.duplication", owner.path)]
    );
    let twice = vec![
        "148: config.enabled".to_owned(),
        "300: config.enabled".to_owned(),
    ];
    assert_eq!(
        unowned_reads(owner.path, twice, TEST_OWNERS),
        [format!("{}:300: config.enabled", owner.path)]
    );
    assert!(
        unowned_reads(
            owner.path,
            vec!["9: config.enabled".to_owned()],
            TEST_OWNERS
        )
        .is_empty()
    );
}

#[test]
fn guard_reports_an_owned_read_that_the_file_no_longer_has() {
    let owner = &TEST_OWNERS[0];
    assert_eq!(
        missing_owned_reads(owner, &["148: other.enabled".to_owned()]),
        ["config.enabled"]
    );
    assert!(missing_owned_reads(owner, &["148: config.enabled".to_owned()]).is_empty());
}

#[test]
fn fast_scanner_handles_strings_comments_and_cfg_test_stripping() {
    let source = concat!(
        "#![cfg(test)]\n",
        "const FAKE: &str = r#\"#[cfg(test)] mod not_a_mod;\"#;\n",
        "/* nested /* #[cfg(test)] mod commented; */ */\n",
        "#[cfg(test)]\n",
        "pub(crate) mod real_tests;\n",
    );
    let outline = parse_module_outline(source);
    assert!(is_cfg_test(&outline.attrs));
    assert_eq!(outline.modules.len(), 1);
    assert_eq!(outline.modules[0].ident, "real_tests");

    let with_inline = concat!(
        "fn prod(cfg: &AuditConfig) -> bool {\n",
        "    cfg.health.is_some()\n",
        "}\n",
        "#[allow(dead_code)]\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    fn t(cfg: &AuditConfig) -> bool { cfg.duplication.is_some() }\n",
        "}\n",
        "fn after(cfg: &AuditConfig) -> bool {\n",
        "    cfg.dead_code.is_some()\n",
        "}\n",
    );
    let stripped = strip_cfg_test_modules(with_inline);
    assert_eq!(
        reads(&stripped),
        ["2: cfg.health", "10: cfg.dead_code"],
        "stripping #[cfg(test)] preserves line numbers and production reads"
    );

    assert!(may_read_selection_key(concat!(
        "fn f(c: &C) { c.audit\n /* ok */ .r#",
        "health }"
    )));
    assert!(may_read_selection_key(
        "fn f(c: &AuditConfig) { let AuditConfig { duplication, .. } = c; }"
    ));
    assert!(!may_read_selection_key(
        "fn f() { let audit_health = true; let duplication_enabled = false; }"
    ));

    let documented_eof = concat!(
        "fn prod(cfg: &AuditConfig) -> bool {\n",
        "    cfg.health.is_some()\n",
        "}\n",
        "\n",
        "/// Unit tests at the end of the file.\n",
        "#[cfg(test)]\n",
        "mod tests {\n",
        "    fn t(cfg: &AuditConfig) -> bool { cfg.duplication.is_some() }\n",
        "}\n",
        "/** Block doc on trailing test module. */\n",
        "#[cfg(test)]\n",
        "mod more_tests {\n",
        "    fn t2(cfg: &AuditConfig) -> bool { cfg.dead_code.is_some() }\n",
        "}\n",
    );
    let stripped_eof = strip_cfg_test_modules(documented_eof);
    let parsed = syn::parse_file(&stripped_eof).expect("blanked trailing doc comments parse");
    assert_eq!(
        selection_key_reads_in_ast(&parsed),
        ["2: cfg.health"],
        "trailing documented #[cfg(test)] modules blank cleanly and keep earlier line numbers"
    );
}

/// The attributes of an empty module that has `attrs` above it.
fn attrs_of(attrs: &str) -> Vec<syn::Attribute> {
    let file = syn::parse_file(&format!("{attrs}\nmod m {{}}\n")).expect("item parses");
    match file.items.into_iter().next() {
        Some(syn::Item::Mod(module)) => module.attrs,
        _ => panic!("one module item"),
    }
}

/// A `cfg` is a test gate when the item compiles only in a test build. A
/// `not(..)` beside `test` does not make the item compile outside a test
/// build, and an `any(..)` with another branch does. The `testing` feature
/// counts as a test build, because only `[dev-dependencies]` enable it.
#[test]
fn a_cfg_is_a_test_gate_when_the_item_needs_a_test_build() {
    for attrs in [
        "#[cfg(test)]",
        "#[cfg(all(test, not(miri)))]",
        "#[cfg(all(test, feature = \"x\"))]",
        "#[cfg(all(unix, all(test, not(miri))))]",
        "#[cfg(any(test, all(test, unix)))]",
        "#[cfg(any(test, feature = \"testing\"))]",
        "#[cfg(feature = \"testing\")]",
        "#[cfg(unix)]\n#[cfg(test)]",
        "#[doc = \"x\"]\n#[cfg(test)]",
    ] {
        assert!(is_cfg_test(&attrs_of(attrs)), "{attrs} is a test gate");
    }
    for attrs in [
        "#[cfg(not(test))]",
        "#[cfg(any(test, feature = \"x\"))]",
        "#[cfg(not(any(test, miri)))]",
        "#[cfg(unix)]",
        "#[cfg(any())]",
        "#[cfg(all())]",
        "#[cfg(all(test, 1))]",
        "#[cfg(feature = \"other\")]",
        "#[cfg(not(feature = \"testing\"))]",
        "#[cfg_attr(test, allow(dead_code))]",
        "#[doc = \"test\"]",
    ] {
        assert!(!is_cfg_test(&attrs_of(attrs)), "{attrs} is no test gate");
    }
}
