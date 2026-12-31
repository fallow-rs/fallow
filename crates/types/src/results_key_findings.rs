//! Per-key finding check over the counted result arrays.
//!
//! `results.rs` declares this module after its field macros, which it uses.

use super::AnalysisResults;
use crate::finding_meta::FINDING_RESULT_META;
use crate::rules::Rule;
use std::sync::LazyLock;

static RESULT_KEYS: LazyLock<[Option<&str>; Rule::COUNT]> = LazyLock::new(|| {
    let mut keys = [None; Rule::COUNT];
    for meta in FINDING_RESULT_META {
        let Some(rule) = Rule::from_code(meta.code) else {
            unreachable!("unknown result code {}", meta.code)
        };
        keys[rule as usize] = Some(meta.result_key);
    }
    keys
});

macro_rules! with_result_field {
    (($results:expr, $key:expr, $method:ident), $($field:ident => $name:literal,)+) => {
        match $key {
            $($name => Some($results.$field.$method()),)+
            "prop_drilling_chains" => Some($results.prop_drilling_chains.$method()),
            "thin_wrappers" => Some($results.thin_wrappers.$method()),
            "duplicate_prop_shapes" => Some($results.duplicate_prop_shapes.$method()),
            _ => None,
        }
    };
}

impl AnalysisResults {
    /// Clear this rule's result array and its dependent report data.
    pub fn clear_rule(&mut self, rule: Rule) {
        // Both suppression checks write to the same result array.
        if matches!(
            rule,
            Rule::StaleSuppression | Rule::MissingSuppressionReason
        ) {
            let stale = rule == Rule::StaleSuppression;
            self.stale_suppressions
                .retain(|entry| entry.missing_reason == stale);
            if stale {
                self.suppressed_semantic_groups.clear();
            }
            return;
        }
        if let Some(key) = RESULT_KEYS[rule as usize] {
            let cleared = counted_analysis_result_fields!(with_result_field, (self, key, clear));
            debug_assert!(cleared.is_some(), "unknown result key {key}");
        }
        if rule == Rule::UnusedFile {
            self.cascade.suppressed_unused_files.clear();
        }
        if rule == Rule::UnusedExport {
            self.cascade.suppressed_unused_exports.clear();
        }
    }

    /// Whether the serialized result array `key` holds at least one entry.
    ///
    /// `key` is a name from [`super::TOTAL_FINDING_RESULT_KEYS`]. Returns `None` for
    /// any other name. Advisory entries count, also when they do not count
    /// toward [`Self::total_findings`].
    #[must_use]
    pub fn result_key_has_findings(&self, key: &str) -> Option<bool> {
        counted_analysis_result_fields!(with_result_field, (self, key, is_empty))
            .map(|empty| !empty)
    }
}
