//! Nearest-name suggestion for refused selectors.
//!
//! `fallow_config::levenshtein::closest_match` answers the typo case: an edit distance of at
//! most two, which is what a slipped keystroke costs. It is deliberately silent
//! past that, so it cannot help the other common miss, a caller who spelled out
//! a name fallow abbreviates (`unused-dependencies` for `unused-deps`, seven
//! edits apart). This module scores that second case structurally: names here
//! are word lists, so it aligns the candidate's words against the caller's
//! rather than comparing the two strings as opaque byte runs.

/// One exactly shared word. The strongest signal a caller meant this name.
const WORD_WEIGHT: i64 = 8;

/// One word that is an abbreviation or extension of a caller word
/// (`deps`/`dependencies`, `helth`/`health`).
const PARTIAL_WORD_WEIGHT: i64 = 5;

/// Shortest leading run two words must share to count as the same word
/// abbreviated. Two is noise (`t` in `types` and `teleport`); three is a stem.
const MIN_PARTIAL_WORD_PREFIX: usize = 3;

/// Whole-token containment in either direction, which catches a caller who
/// named the distinctive half of a compound (`health` for `check_health`).
const SUBSTRING_WEIGHT: i64 = 4;

/// A candidate word the caller never named. A suggestion that introduces a
/// concept nobody asked about is a worse guess than one that does not, and
/// without this the longest name that happens to share a prefix wins:
/// `unused-dependencies` resolved to `unused-dependency-overrides` rather than
/// to `unused-deps`.
const EXTRA_WORD_PENALTY: i64 = 4;

/// The score a candidate needs before it is offered as a suggestion.
///
/// One exactly shared word, and nothing else, is the floor. Below it the only
/// remaining signals are accidental: two unrelated names share a leading letter
/// (`teleport` and `types`), and a wrong suggestion costs a caller more than no
/// suggestion.
pub const MIN_AFFINITY: usize = WORD_WEIGHT as usize;

/// How well `known` answers `token`, as a word-aligned score. Both sides split
/// on `-` and `_`, so the scorer works for snake_case tool names and
/// kebab-case selectors alike. Zero means "nothing in common worth saying".
#[must_use]
pub fn name_affinity(known: &str, token: &str) -> usize {
    let normalized = token.trim().to_ascii_lowercase();
    let token_words: Vec<&str> = split_name(&normalized).collect();

    let mut score = 0_i64;
    for word in split_name(known) {
        score += match best_word_match(word, &token_words) {
            WordMatch::Exact => WORD_WEIGHT,
            WordMatch::Partial => PARTIAL_WORD_WEIGHT,
            WordMatch::None => -EXTRA_WORD_PENALTY,
        };
    }
    if !normalized.is_empty() && (known.contains(&normalized) || normalized.contains(known)) {
        score += SUBSTRING_WEIGHT;
    }

    usize::try_from(score.max(0)).unwrap_or(0)
}

enum WordMatch {
    Exact,
    Partial,
    None,
}

fn best_word_match(word: &str, token_words: &[&str]) -> WordMatch {
    if token_words.contains(&word) {
        return WordMatch::Exact;
    }
    if token_words
        .iter()
        .any(|candidate| shared_prefix(word, candidate) >= MIN_PARTIAL_WORD_PREFIX)
    {
        return WordMatch::Partial;
    }
    WordMatch::None
}

fn shared_prefix(left: &str, right: &str) -> usize {
    left.bytes()
        .zip(right.bytes())
        .take_while(|(left, right)| left == right)
        .count()
}

fn split_name(name: &str) -> impl Iterator<Item = &str> {
    name.split(['-', '_']).filter(|word| !word.is_empty())
}

/// The candidates closest to `token`, best first, capped at `max` and filtered
/// by [`MIN_AFFINITY`]. Ties break on the candidate name so the list is stable.
///
/// When word alignment finds nothing, the typo matcher gets the last word: a
/// misspelling inside a word (`check_helth`) breaks the stem this scorer aligns
/// on, and edit distance is the right tool for it. The two are complementary,
/// so both callers get both without either duplicating the fallback.
pub fn nearest_names<'a, I>(token: &str, candidates: I, max: usize) -> Vec<&'a str>
where
    I: IntoIterator<Item = &'a str> + Clone,
{
    let mut scored: Vec<(usize, &'a str)> = candidates
        .clone()
        .into_iter()
        .filter_map(|candidate| {
            let score = name_affinity(candidate, token);
            (score >= MIN_AFFINITY).then_some((score, candidate))
        })
        .collect();
    if scored.is_empty() {
        return fallow_config::levenshtein::closest_match(token, candidates)
            .into_iter()
            .take(max)
            .collect();
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1)));
    scored
        .into_iter()
        .take(max)
        .map(|(_, candidate)| candidate)
        .collect()
}

#[cfg(test)]
/// The single closest candidate, or `None` when nothing is close enough to say.
#[must_use]
fn nearest_name<'a, I>(token: &str, candidates: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a str> + Clone,
{
    nearest_names(token, candidates, 1).into_iter().next()
}

/// Migration instructions for names that still accept calls.
pub const RETAINED: &[(&str, &str)] = &[
    (
        "analyze",
        "For the v3 dead-code report, set kind to dead-code. The default runs combined checks.",
    ),
    (
        "audit",
        "For the v3 audit report, set view to report. Use only_analyses or skip_analyses to limit the checks.",
    ),
    (
        "code_execute",
        "Use the v4 tool names in scripts. Replace the v3 combined call with fallow.analyze({}).",
    ),
    (
        "fix_preview",
        "Keep the v3 tool name. Review the report and pass it as plan to fix_apply.",
    ),
    (
        "fix_apply",
        "Replace a v3 call without a plan with the complete fix_preview report in plan.",
    ),
    (
        "guard",
        "Keep the v3 tool name and supply the paths in files.",
    ),
];

/// Replacement for each retired MCP name. These names do not register routes.
pub const REMOVED: &[(&str, &str)] = &[
    ("check_architecture", "analyze with kind = architecture"),
    ("find_dupes", "analyze with kind = duplication"),
    ("check_health", "analyze with kind = health"),
    ("feature_flags", "analyze with kind = flags"),
    ("decision_surface", "audit with view = decision-surface"),
    ("inspect_target", "inspect with kind = target"),
    ("trace_file", "inspect with kind = file"),
    ("trace_export", "inspect with kind = export"),
    ("impact_closure", "inspect with kind = impact-closure"),
    ("trace_symbol", "trace with kind = symbol"),
    ("trace_import_path", "trace with kind = import-path"),
    ("trace_dependency", "trace with kind = dependency"),
    ("trace_clone", "trace with kind = clone"),
    ("trace_error", "trace with kind = error"),
    ("symbol_impact", "trace with kind = symbol-impact"),
    ("fallow_explain", "explain with rule"),
    ("security_candidates", "security with candidates = true"),
    ("mutation_plan", "mutation with action = plan"),
    ("mutation_inspect", "mutation with action = inspect"),
    ("mutation_tasks", "mutation with action = tasks"),
    ("find_similar_code", "similar_code with action = find"),
    ("inspect_similar_code", "similar_code with action = inspect"),
    ("check_runtime_coverage", "coverage with view = summary"),
    ("get_hot_paths", "coverage with view = hot-paths"),
    ("get_blast_radius", "coverage with view = blast-radius"),
    ("get_importance", "coverage with view = importance"),
    (
        "get_cleanup_candidates",
        "coverage with view = cleanup-candidates",
    ),
    (
        "get_cloud_runtime_context",
        "coverage with view = cloud-context",
    ),
    (
        "get_cloud_review_packet",
        "coverage with view = cloud-review-packet",
    ),
    (
        "get_cloud_deployment_changes",
        "coverage with view = cloud-deployment-changes",
    ),
    ("project_info", "project with view = info"),
    ("list_boundaries", "project with view = boundaries"),
    ("list_suppressions", "project with view = suppressions"),
    ("submit_feedback", "feedback"),
    (
        "check_changed",
        "analyze with kind = dead-code and changed_since",
    ),
    (
        "get_token_blast_radius",
        "analyze with kind = health and css = true",
    ),
    ("impact", "the CLI command fallow project impact"),
    ("impact_all", "the CLI command fallow project impact --all"),
    ("recommend", "the CLI command fallow setup recommend"),
];

pub fn removed_tool(name: &str) -> Option<String> {
    REMOVED
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, replacement)| format!("Tool '{name}' was removed in v4. Use {replacement}."))
}

/// Static v4 `(tool, operation)` replacement for a retired v3 MCP tool name.
/// Returns `None` for CLI-only replacements and unknown names so telemetry
/// records only manifest-allowlisted static identifiers.
#[must_use]
pub fn removed_tool_replacement(name: &str) -> Option<(&'static str, &'static str)> {
    let (_, replacement) = REMOVED.iter().find(|(old, _)| *old == name)?;
    let tool_candidate = replacement.split_whitespace().next()?;
    let tool_entry = fallow_types::mcp_manifest::MCP_TOOLS
        .iter()
        .find(|entry| entry.name == tool_candidate)?;
    let operation = replacement
        .split_once(" = ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|candidate| {
            tool_entry
                .cli_commands
                .iter()
                .map(|(key, _)| *key)
                .find(|key| *key == candidate)
        })
        .unwrap_or("");
    Some((tool_entry.name, operation))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The miss this module exists for: the long form of an abbreviated name is
    /// far outside edit distance two, so the typo matcher stays silent.
    #[test]
    fn a_long_form_selector_resolves_to_the_abbreviation() {
        let candidates = [
            "unused-files",
            "unused-exports",
            "unused-deps",
            "unused-dependency-overrides",
            "circular-deps",
        ];

        assert_eq!(
            nearest_name("unused-dependencies", candidates),
            Some("unused-deps"),
            "a longer name that merely shares a prefix must not outrank the abbreviation"
        );
        assert_eq!(
            fallow_config::levenshtein::closest_match("unused-dependencies", candidates),
            None,
            "the typo matcher is expected to stay silent here; that is why this scorer exists"
        );
    }

    #[test]
    fn a_novel_token_gets_no_suggestion() {
        let candidates = ["unused-files", "unused-exports", "types", "unused-deps"];

        assert_eq!(nearest_name("teleport", candidates), None);
    }

    /// A misspelled word inside an otherwise correct name breaks the stem word
    /// alignment needs, so the typo matcher has to answer it. The tool-guide
    /// resource relies on this.
    #[test]
    fn a_misspelled_word_still_resolves() {
        assert_eq!(name_affinity("check_health", "check_helth"), 4);
        assert_eq!(
            nearest_name("check_helth", ["check_health", "find_duplication"]),
            Some("check_health")
        );
    }

    /// Naming the distinctive half of a compound is a real request, not noise.
    #[test]
    fn a_partial_name_resolves_through_containment() {
        assert_eq!(
            nearest_name("health", ["check_health", "find_duplication"]),
            Some("check_health")
        );
    }

    #[test]
    fn suggestions_are_ranked_and_capped() {
        let candidates = ["unused-deps", "unused-exports", "unused-export-types"];

        assert_eq!(
            nearest_names("unused-export", candidates, 2),
            vec!["unused-exports", "unused-export-types"]
        );
    }
}
