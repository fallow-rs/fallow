//! Recognize suppression comments using the same YAML parser as catalog discovery.

use std::fmt::Write;
use std::path::Path;

use fallow_config::PnpmCatalogData;
use fallow_config::yaml::{self, YamlNode};
use fallow_types::suppress::{Rule, UnknownSuppressionKind};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub(super) struct CatalogSuppressions {
    pub(super) entries: FxHashSet<u32>,
    pub(super) unknown: Vec<UnknownSuppressionKind>,
}

const MARKER_PREFIX: &str = "fallow_yaml_comment_";

#[cfg(test)]
fn suppressed_yaml_catalog_entries(source: &str, data: &PnpmCatalogData) -> CatalogSuppressions {
    suppressed_yaml_catalog_entries_for_source(source, data, None)
}

pub(super) fn suppressed_yaml_catalog_entries_for_source(
    source: &str,
    data: &PnpmCatalogData,
    delegated_source: Option<&Path>,
) -> CatalogSuppressions {
    let candidates = suppression_candidates(source, data, delegated_source);
    if candidates.is_empty() {
        return CatalogSuppressions::default();
    }
    let Ok(original) = yaml::parse(source) else {
        return CatalogSuppressions::default();
    };
    let mut used_nonces = value_marker_ids(original.root(), MARKER_PREFIX);
    used_nonces.extend(marker_ids(source, MARKER_PREFIX));
    let nonce = (0..=used_nonces.len())
        .find(|nonce| !used_nonces.contains(nonce))
        .unwrap_or(used_nonces.len());
    let prefix = format!("{MARKER_PREFIX}{nonce}_");

    // Actual comments disappear during YAML parsing; marker text inside any
    // scalar survives. One instrumented parse handles every candidate without
    // per-directive reparsing or a separate YAML grammar.
    let marked = mark_candidates(source, &candidates, &prefix);
    let Ok(parsed) = yaml::parse(&marked) else {
        return CatalogSuppressions::default();
    };
    let scalar_lines = value_marker_ids(parsed.root(), &prefix);
    let mut result = CatalogSuppressions::default();
    for (line, parsed) in candidates {
        if scalar_lines.contains(&(line as usize)) {
            continue;
        }
        if parsed.suppressions.iter().any(|suppression| {
            suppression.line != 0
                && suppression.matches_finding_kind(suppression.line, Rule::UnusedCatalogEntry)
        }) {
            result.entries.insert(line);
        }
        for mut unknown in parsed.unknown_kinds {
            unknown.comment_line = line - 1;
            result.unknown.push(unknown);
        }
    }
    result.unknown.sort_by_key(|target| target.comment_line);
    result
}

// Multiple entries on a YAML flow line share one comment.
type Candidates = FxHashMap<u32, fallow_extract::suppress::ParsedSuppressions>;

fn suppression_candidates(
    source: &str,
    data: &PnpmCatalogData,
    delegated_source: Option<&Path>,
) -> Candidates {
    let lines: Vec<&str> = source.lines().collect();
    data.catalogs
        .iter()
        .flat_map(|catalog| &catalog.entries)
        .filter(|entry| entry.delegated_source.as_deref() == delegated_source)
        .filter_map(|entry| {
            let comment_index = (entry.line as usize).checked_sub(2)?;
            let comment = lines.get(comment_index)?.trim_start().strip_prefix('#')?;
            let parsed =
                fallow_extract::suppress::parse_suppressions_from_source(&format!("//{comment}"));
            (!parsed.suppressions.is_empty() || !parsed.unknown_kinds.is_empty())
                .then_some((entry.line, parsed))
        })
        .collect()
}

fn mark_candidates(source: &str, candidates: &Candidates, prefix: &str) -> String {
    let mut marked = String::with_capacity(source.len());
    for (index, line) in source.split_inclusive('\n').enumerate() {
        let entry_line = u32::try_from(index)
            .ok()
            .and_then(|line| line.checked_add(2));
        if let Some(entry_line) = entry_line
            && candidates.contains_key(&entry_line)
            && let Some(hash) = line.find('#')
        {
            marked.push_str(&line[..=hash]);
            let _ = write!(marked, "{prefix}{entry_line}_");
            marked.push_str(&line[hash + 1..]);
        } else {
            marked.push_str(line);
        }
    }
    marked
}

fn marker_ids<'a>(text: &'a str, prefix: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(prefix)
        .filter_map(move |(index, _)| text[index + prefix.len()..].split_once('_')?.0.parse().ok())
}

fn value_marker_ids(value: YamlNode<'_>, prefix: &str) -> FxHashSet<usize> {
    let mut ids = FxHashSet::default();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        if let Some(text) = value.as_str() {
            ids.extend(marker_ids(text, prefix));
        } else if let Some(items) = value.as_sequence() {
            pending.extend(items);
        } else if let Some(mapping) = value.as_mapping() {
            pending.extend(
                mapping
                    .iter()
                    .flat_map(|(key, value)| <[YamlNode<'_>; 2]>::from((key, value))),
            );
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_above_a_flow_line_covers_its_entries() {
        let source = "catalogs:\n  # fallow-ignore-next-line unused-catalog-entry\n  ui: { react: \"18\", vue: \"3\" }\n";
        let data = fallow_config::parse_pnpm_catalog_data(source).expect("valid YAML");
        assert_eq!(
            suppressed_yaml_catalog_entries(source, &data).entries,
            FxHashSet::from_iter([3])
        );
    }

    #[test]
    fn a_flow_line_reports_each_invalid_token_once_and_keeps_valid_targets() {
        let source = "catalogs:\n  # fallow-ignore-next-line catalog, unused-catalog-entry, typo\n  ui: { react: \"18\", vue: \"3\" }\n";
        let data = fallow_config::parse_pnpm_catalog_data(source).unwrap();
        let parsed = suppressed_yaml_catalog_entries(source, &data);
        assert!(parsed.entries.contains(&3));
        assert_eq!(parsed.unknown.len(), 2);
        assert_eq!(parsed.unknown[0].comment_line, 2);
        assert_eq!(parsed.unknown[0].token, "catalog");
        assert_eq!(parsed.unknown[1].token, "typo");
    }

    #[test]
    fn comments_can_be_more_indented_than_the_catalog_entry() {
        let source =
            "catalog:\n    # fallow-ignore-next-line unused-catalog-entry\n  target: ^1.0.0\n";
        let data = fallow_config::parse_pnpm_catalog_data(source).expect("valid YAML");
        assert_eq!(
            suppressed_yaml_catalog_entries(source, &data).entries,
            FxHashSet::from_iter([3])
        );
    }

    #[test]
    fn multiline_quoted_scalar_text_does_not_suppress_the_next_entry() {
        for quote in ['\'', '"'] {
            let source = format!(
                "catalog:\n  scalar: {quote}hello\n    # fallow-ignore-next-line unused-catalog-entry -- reason{quote}\n  victim: ^1.0.0\n"
            );
            let data = fallow_config::parse_pnpm_catalog_data(&source).expect("valid YAML");
            assert!(
                suppressed_yaml_catalog_entries(&source, &data)
                    .entries
                    .is_empty()
            );
        }
    }

    #[test]
    fn escaped_marker_text_cannot_collide_with_instrumented_comments() {
        let source = concat!(
            "metadata: \"\\x66allow_yaml_comment_0_4_\"\n",
            "catalog:\n",
            "  # fallow-ignore-next-line unused-catalog-entry\n",
            "  target: ^1.0.0\n",
        );
        let data = fallow_config::parse_pnpm_catalog_data(source).expect("valid YAML");
        assert_eq!(
            suppressed_yaml_catalog_entries(source, &data).entries,
            FxHashSet::from_iter([4])
        );
    }

    #[test]
    fn marker_scan_covers_mapping_keys_sequences_and_tagged_values() {
        let document = yaml::parse(
            "fallow_yaml_comment_0_: [fallow_yaml_comment_1_, !custom fallow_yaml_comment_2_]\n",
        )
        .expect("valid YAML");
        assert_eq!(
            value_marker_ids(document.root(), MARKER_PREFIX),
            FxHashSet::from_iter([0, 1, 2])
        );
    }
}
