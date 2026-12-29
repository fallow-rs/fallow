//! CSS custom property locations and project-wide references.

use super::keyframe_hints::{blank_comments, blank_strings_and_urls, statements};
use super::{CssTokenSets, ThemeTokenDefinition, saturate_len};
use fallow_output::{
    CssCandidateAction, CssCandidateActionType, CssPropertyLocation, UnreferencedCustomProperty,
};
use fallow_types::sort_rows;
use rustc_hash::FxHashMap;

/// Keep one path per stylesheet until the report needs a location.
#[derive(Clone, Debug)]
pub(super) struct PropertySites {
    pub(super) path: String,
    pub(super) declarations: Vec<(String, u32)>,
}

/// Custom property reads extracted from a Sass/Less or non-CSS SFC source
/// before lowering.
#[derive(Default)]
pub(super) struct PreprocessorPropertyReads {
    reads: Vec<String>,
    prefixes: Vec<String>,
}

impl PreprocessorPropertyReads {
    pub(super) fn extend_reads(&mut self, reads: impl IntoIterator<Item = String>) {
        self.reads.extend(reads);
    }
}

/// Custom property reads and declaration lines of a Sass/Less source. The
/// lowered stylesheet leaves out mixins, functions, variables and interpolated
/// values, and joins a declaration after a nested rule to an earlier line.
#[derive(Default)]
pub(super) struct PreprocessorProperties {
    pub(super) reads: PreprocessorPropertyReads,
    lines: FxHashMap<String, Vec<u32>>,
}

impl PreprocessorProperties {
    pub(super) fn scan(source: &str) -> Self {
        if !source.contains("--") {
            return Self::default();
        }
        let comment_free = blank_comments(source);
        let code_only = blank_strings_and_urls(&comment_free);
        let (mut reads, prefixes) = scan_var_reads(&code_only);
        if fallow_extract::css_metrics::has_condition_property_syntax(&comment_free) {
            reads.extend(
                fallow_extract::css_metrics::preprocessor_custom_property_reads(&comment_free),
            );
        }
        let offsets = fallow_types::extract::compute_line_offsets(&comment_free);
        let mut lines: FxHashMap<String, Vec<u32>> = FxHashMap::default();
        for (statement, terminator) in statements(&comment_free) {
            let statement = statement.trim();
            if terminator != b'{'
                && let Some(name) = declaration_property_name(statement)
                && let Some(span) = comment_free.substr_range(statement)
                && let Ok(offset) = u32::try_from(span.start)
            {
                let line = fallow_types::extract::byte_offset_to_line_col(&offsets, offset).0;
                lines.entry(name.to_owned()).or_default().push(line);
            }
        }
        Self {
            reads: PreprocessorPropertyReads { reads, prefixes },
            lines,
        }
    }

    /// Replace lowered declaration lines with the lines of the source.
    pub(super) fn relocate(&self, analytics: &mut fallow_types::extract::CssAnalytics) {
        analytics
            .custom_property_locations
            .retain(|(name, _)| !self.lines.contains_key(name));
        for name in &analytics.defined_custom_properties {
            for line in self.lines.get(name).into_iter().flatten() {
                analytics
                    .custom_property_locations
                    .push((name.clone(), *line));
            }
        }
    }
}

/// Extract literal custom property reads from non-CSS SFC `<style>` blocks
/// such as `lang="postcss"` or `lang="stylus"`.
pub(super) fn sfc_extra_property_reads(source: &str) -> Vec<String> {
    if !source.contains("--") || !source.contains('(') {
        return Vec::new();
    }
    fallow_extract::sfc_css::non_css_style_bodies(source)
        .filter(|body| body.contains("--") && body.contains('('))
        .flat_map(|body| {
            let clean = blank_comments(body);
            fallow_extract::css_metrics::preprocessor_custom_property_reads(&clean)
        })
        .collect()
}

/// Property name of a `--name: value` declaration, skipping backslash escapes
/// before the separating `:`.
fn declaration_property_name(statement: &str) -> Option<&str> {
    if !statement.starts_with("--") {
        return None;
    }
    let bytes = statement.as_bytes();
    let mut i = 2;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if let Some(ch) = statement[i..].chars().next() {
                    i += ch.len_utf8();
                }
            }
            b':' => return Some(statement[..i].trim_end()),
            _ => i += 1,
        }
    }
    None
}

enum VarRead {
    Exact(String),
    Prefix(String),
}

/// Scan `var(--name)` and interpolated `var(--prefix#{$x})` / `var(--prefix@{x})`
/// references in comment- and string-blanked Sass/Less code.
fn scan_var_reads(clean: &str) -> (Vec<String>, Vec<String>) {
    let bytes = clean.as_bytes();
    let mut reads = Vec::new();
    let mut prefixes = Vec::new();
    let mut i = 0;
    while i + 6 <= bytes.len() {
        if bytes[i..i + 4].eq_ignore_ascii_case(b"var(")
            && (i == 0 || !is_var_prefix_ident_byte(bytes[i - 1]))
        {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j..j + 2) == Some(b"--")
                && let Some((read, end)) = parse_dashed_ident(clean, j)
            {
                match read {
                    VarRead::Exact(name) => reads.push(name),
                    VarRead::Prefix(prefix) => prefixes.push(prefix),
                }
                i = end;
                continue;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    (reads, prefixes)
}

fn is_var_prefix_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || !byte.is_ascii()
}

/// Parse `--ident` at `start`, returning either an exact custom property name
/// or an interpolated literal prefix (`--color-` from `var(--color-#{$c})`) and
/// the byte offset to resume scanning from.
fn parse_dashed_ident(source: &str, start: usize) -> Option<(VarRead, usize)> {
    let rest = &source[start + 2..];
    let mut name = String::from("--");
    let mut chars = rest.char_indices().peekable();
    while let Some((offset, ch)) = chars.next() {
        if ch == '\\' {
            let (_, escaped) = chars.next()?;
            if escaped == '\n' || escaped == '\r' || escaped.is_ascii_hexdigit() {
                return None;
            }
            name.push(escaped);
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') || !ch.is_ascii() {
            name.push(ch);
        } else if ch.is_ascii_whitespace() || matches!(ch, ',' | ')') {
            return (name.len() > 2).then_some((VarRead::Exact(name), start + 2 + offset));
        } else if matches!(ch, '#' | '@') && chars.peek().is_some_and(|&(_, next)| next == '{') {
            return (name.len() > 2).then_some((VarRead::Prefix(name), start + 2 + offset));
        } else {
            return None;
        }
    }
    None
}

impl CssTokenSets {
    pub(super) fn record_preprocessor_properties(
        &mut self,
        reads: PreprocessorPropertyReads,
        path: &str,
        declarations: Vec<(String, u32)>,
    ) {
        self.advisory_reads.extend(reads.reads);
        self.advisory_read_prefixes.extend(reads.prefixes);
        if !declarations.is_empty() {
            self.property_sites.push(PropertySites {
                path: path.to_owned(),
                declarations,
            });
        }
    }

    pub(super) fn record_custom_properties(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        self.defined_custom_props
            .extend(analytics.defined_custom_properties.iter().cloned());
        for token in &analytics.custom_property_definitions {
            self.custom_property_definers
                .entry(token.name.clone())
                .or_insert_with(|| ThemeTokenDefinition {
                    path: rel.to_owned(),
                    line: token.line,
                    value: token.value.clone(),
                });
        }
        self.referenced_custom_props
            .extend(analytics.referenced_custom_properties.iter().cloned());
        self.record_container_style_reads(analytics, rel);
        self.advisory_reads
            .extend(analytics.advisory_custom_property_reads.iter().cloned());
        for name in &analytics.registered_custom_properties {
            self.registered_custom_props.insert(name.clone());
            self.property_registrars
                .entry(name.clone())
                .or_insert_with(|| rel.to_owned());
        }
    }

    pub(super) fn summarize_custom_properties(
        &self,
        summary: &mut fallow_output::CssAnalyticsSummary,
    ) {
        summary.custom_properties_defined = saturate_len(self.defined_custom_props.len());
        summary.custom_properties_unreferenced = saturate_len(
            self.defined_custom_props
                .iter()
                .filter(|name| !self.has_property_read(name))
                .count(),
        );
        // Undefined names use the same reads as registration checks.
        summary.custom_properties_undefined = saturate_len(
            self.referenced_custom_props
                .difference(&self.defined_custom_props)
                .count(),
        );
    }

    fn has_property_read(&self, name: &str) -> bool {
        self.referenced_custom_props.contains(name)
            || self.advisory_reads.contains(name)
            || self
                .advisory_read_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix))
    }

    pub(super) fn unreferenced_custom_properties(&self) -> Vec<UnreferencedCustomProperty> {
        let mut groups: FxHashMap<&str, Vec<CssPropertyLocation>> = FxHashMap::default();
        for sheet in &self.property_sites {
            for (name, line) in &sheet.declarations {
                if !self.has_property_read(name) {
                    groups.entry(name).or_default().push(CssPropertyLocation {
                        path: sheet.path.clone(),
                        line: *line,
                    });
                }
            }
        }
        let mut rows = Vec::with_capacity(groups.len());
        for (name, mut declarations) in groups {
            declarations.sort_unstable();
            declarations.dedup();
            rows.push(UnreferencedCustomProperty {
                name: name.to_owned(),
                declarations,
                actions: vec![CssCandidateAction {
                    kind: CssCandidateActionType::VerifyUnused,
                    auto_fixable: false,
                    description: "Check markup, JavaScript and external consumers before removal."
                        .to_owned(),
                    command: None,
                }],
            });
        }
        sort_rows(&mut rows, |a, b| a.name.cmp(&b.name));
        rows
    }
}
