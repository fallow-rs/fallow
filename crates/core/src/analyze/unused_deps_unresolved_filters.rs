//! The checks that silence an unresolvable specifier in
//! `find_unresolved_imports`.

use std::path::Path;

use fallow_config::ResolvedConfig;
use fallow_types::discover::FileId;

use super::super::predicates::{is_builtin_module, is_virtual_module};
use super::{
    CompiledProvidedDependencyRule, LineOffsetsMap, byte_offset_to_line_col, import_is_provided,
    matches_virtual_prefix, relative_module_path,
};
use crate::plugins::CheckedAliasPrefix;
use crate::suppress::{Rule, SuppressionContext};

/// Plumbing for the per-spec skip checks in `find_unresolved_imports`.
pub(super) struct UnresolvedImportFilters<'a> {
    pub(super) config: &'a ResolvedConfig,
    pub(super) virtual_prefixes: &'a [&'a str],
    pub(super) generated_patterns: &'a [&'a str],
    pub(super) generated_type_prefixes: &'a [&'a str],
    pub(super) checked_alias_prefixes: &'a [CheckedAliasPrefix],
    pub(super) provided_rules: &'a [CompiledProvidedDependencyRule<'a>],
}

/// Whether a virtual module prefix of a plugin covers `spec` in `from_file`.
///
/// A checked alias points at a directory that a config names, so a missing
/// target under it is a broken import. Such a specifier is not virtual, also
/// when a broad virtual prefix such as the Nuxt `#` matches it.
fn is_plugin_virtual_spec(
    spec: &str,
    from_file: &Path,
    filters: &UnresolvedImportFilters<'_>,
) -> bool {
    filters
        .virtual_prefixes
        .iter()
        .any(|prefix| matches_virtual_prefix(prefix, spec))
        && !filters
            .checked_alias_prefixes
            .iter()
            .any(|checked| checked.covers(&filters.config.root, from_file, spec))
}

/// Whether `spec` starts with a generated type prefix. A generator such as
/// React Router typegen writes the `./+types/` directory beside each module,
/// so `../+types/layout` names the generated types of a module in a parent
/// directory and matches the `./+types/` prefix too.
fn matches_generated_type_prefix(spec: &str, prefix: &str) -> bool {
    if spec.starts_with(prefix) {
        return true;
    }
    let Some(sibling) = prefix.strip_prefix("./") else {
        return false;
    };
    let mut rest = spec;
    let mut climbed = false;
    while let Some(next) = rest.strip_prefix("../") {
        rest = next;
        climbed = true;
    }
    climbed && rest.starts_with(sibling)
}

/// Return `true` when the runtime or a tool provides the module of an
/// unresolvable specifier (builtin, virtual, generated artifact, or type-only
/// generated prefix). Such a specifier names no file of the project.
pub(super) fn spec_is_provided(
    spec: &str,
    from_file: &Path,
    is_type_only: bool,
    filters: &UnresolvedImportFilters<'_>,
) -> bool {
    if is_builtin_module(spec) || is_virtual_module(spec) {
        return true;
    }
    if is_plugin_virtual_spec(spec, from_file, filters) {
        return true;
    }
    if !filters.provided_rules.is_empty() {
        let relative_path = relative_module_path(from_file, &filters.config.root);
        if import_is_provided(filters.provided_rules, &relative_path, spec) {
            return true;
        }
    }
    if !filters.generated_patterns.is_empty() {
        let bare = spec
            .strip_suffix(".js")
            .or_else(|| spec.strip_suffix(".ts"))
            .unwrap_or(spec);
        if filters
            .generated_patterns
            .iter()
            .any(|pat| bare.ends_with(pat))
        {
            return true;
        }
    }
    is_type_only
        && filters
            .generated_type_prefixes
            .iter()
            .any(|prefix| matches_generated_type_prefix(spec, prefix))
}

/// Return `true` when `ignoreUnresolvedImports` covers `spec`.
pub(super) fn spec_is_ignored(spec: &str, config: &ResolvedConfig) -> bool {
    // Config compilation strips a single leading "./" from
    // ignoreUnresolvedImports globs (see #1385), so the specifier must be
    // stripped the same way or exact-path entries like "./generated/x.js"
    // never match. The raw form is still tried so wildcard patterns that
    // count the "./" segment keep matching.
    let normalized_spec = spec.strip_prefix("./").unwrap_or(spec);
    config
        .ignore_unresolved_imports
        .iter()
        .any(|matcher| matcher.is_match(spec) || matcher.is_match(normalized_spec))
}

pub(super) fn unresolved_import_suppressed(
    suppressions: &SuppressionContext<'_>,
    edge: &crate::resolve::ResolvedSourceEdge<'_>,
    file_id: FileId,
    anchor_line: u32,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> bool {
    let statement_span = edge.statement_span();
    let statement_line = if statement_span.end > statement_span.start {
        byte_offset_to_line_col(line_offsets_by_file, file_id, statement_span.start).0
    } else {
        byte_offset_to_line_col(line_offsets_by_file, file_id, edge.span().start).0
    };

    let first = statement_line.min(anchor_line);
    let last = statement_line.max(anchor_line);
    (first..=last).any(|line| suppressions.is_suppressed(file_id, line, Rule::UnresolvedImport))
}
