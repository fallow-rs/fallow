//! What a saved baseline file records about the run that saved it.

use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};

use super::{BaselineData, DuplicationBaselineData, HealthBaselineData};

impl BaselineData {
    pub(crate) const FINDING_FIELDS: &'static [&'static str] = {
        macro_rules! field_names {
            ($($field:ident),* $(,)?) => {
                &[$(stringify!($field)),*]
            };
        }
        with_baseline_fields!(field_names)
    };

    /// Record the channels that narrowed the saving run.
    #[must_use]
    pub fn with_scope_reasons(mut self, reasons: fallow_output::BaselineScopeReasons) -> Self {
        self.scope_reasons = reasons
            .iter()
            .map(|reason| reason.as_str().to_owned())
            .collect();
        self
    }
}

impl DuplicationBaselineData {
    /// The analysis mode recorded by the saving run.
    #[must_use]
    pub(crate) fn saved_mode(&self) -> fallow_output::BaselineMode {
        fallow_output::BaselineMode::from_saved_names(&self.scope_reasons)
    }

    /// Record whether the saving run used production mode.
    #[must_use]
    pub fn with_production(mut self, production: bool) -> Self {
        self.scope_reasons = production_reason(production);
        self
    }
}

impl HealthBaselineData {
    /// The analysis mode recorded by the saving run.
    #[must_use]
    pub(crate) fn saved_mode(&self) -> fallow_output::BaselineMode {
        fallow_output::BaselineMode::from_saved_names(&self.scope_reasons)
    }

    /// Record whether the saving run used production mode.
    #[must_use]
    pub(crate) fn with_production(mut self, production: bool) -> Self {
        self.scope_reasons = production_reason(production);
        self
    }
}

/// Health and duplication baselines record only production mode.
fn production_reason(production: bool) -> Vec<String> {
    if production {
        vec![fallow_output::ScopeReason::Production.as_str().to_owned()]
    } else {
        Vec::new()
    }
}

/// The non-empty finding categories of a dead-code baseline file, by field
/// name. Empty for a file that is not a JSON object.
#[must_use]
pub fn saved_finding_categories(json: &str) -> Vec<String> {
    // Only a dead-code file has finding categories. A version 4 file keeps
    // them in its `dead_code` section.
    let json = super::v4_read::v3_view(json, super::BaselineKind::DeadCode);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
        return Vec::new();
    };
    BaselineData::FINDING_FIELDS
        .iter()
        .copied()
        .filter(|field| {
            value
                .get(field)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|entries| !entries.is_empty())
        })
        .map(str::to_owned)
        .collect()
}

/// The `scope_reasons` a baseline file recorded when it was saved. Empty for a
/// whole-project save, a file saved before the file recorded its scope, or a
/// file that is not JSON.
#[must_use]
pub fn saved_scope_reasons(json: &str) -> Vec<String> {
    // A version 4 file records the mode in the settings of its section.
    let json = super::v4_read::v3_view_of_any(json);
    serde_json::from_str::<serde_json::Value>(&json)
        .ok()
        .and_then(|value| {
            value.get("scope_reasons")?.as_array().map(|reasons| {
                reasons
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// What the comparison of one run with one saved file found.
pub struct SavedBaselineComparison {
    /// The channels that stop this run from judging the file. Empty means the
    /// run can judge it.
    pub reasons: BaselineScopeReasons,
    /// The mode the file records.
    pub saved_mode: BaselineMode,
    /// The non-empty categories of the file that the filter does not report.
    pub uncovered_categories: Vec<String>,
}

/// Compare the channels of this run with the file, one channel at a time.
///
/// A saved `production` or `include-entry-exports` describes its channel
/// completely, so the channel counts only when one side uses it. An issue-type
/// filter counts only when the file holds a category that the filter does not
/// report. Every other channel always stays, because the file records its name
/// and not its value. A file with no record reads as a file saved without the
/// channel, which keeps a production run inert on an old file.
///
/// `reports_category` tells if the issue-type filters of this run report one
/// finding category of the file, for example `unused_exports`.
#[must_use]
pub fn compare_with_saved_baseline(
    content: &str,
    run: BaselineScopeReasons,
    reports_category: impl Fn(&str) -> bool,
) -> SavedBaselineComparison {
    let saved_names = saved_scope_reasons(content);
    let saved_mode = BaselineMode::from_saved_names(&saved_names);
    let run_mode = BaselineMode::from_reasons(run);
    let uncovered_categories: Vec<String> = if run.contains(ScopeReason::IssueTypeFilter) {
        saved_finding_categories(content)
            .into_iter()
            .filter(|category| !reports_category(category))
            .collect()
    } else {
        Vec::new()
    };
    let reasons = run
        .without(ScopeReason::Production)
        .without(ScopeReason::IncludeEntryExports)
        .insert_if(
            saved_mode.production != run_mode.production,
            ScopeReason::Production,
        )
        .insert_if(
            saved_mode.include_entry_exports != run_mode.include_entry_exports,
            ScopeReason::IncludeEntryExports,
        );
    let reasons = if uncovered_categories.is_empty() {
        reasons.without(ScopeReason::IssueTypeFilter)
    } else {
        reasons
    };
    SavedBaselineComparison {
        reasons,
        saved_mode,
        uncovered_categories,
    }
}

#[cfg(test)]
mod v4_file_tests {
    use super::*;

    /// A version 4 file keeps the dead-code categories and the mode in its
    /// `dead_code` section. A narrowed run must see them, or it judges the
    /// file as stale.
    #[test]
    fn a_version_4_file_gives_its_categories_and_mode() {
        let file = r#"{"version":4,"dead_code":{
            "settings":{"mode":"dead-code","production":true,"type_aware":false,
                "thresholds":{"include_entry_exports":false}},
            "unused_exports":["src/a.ts:a"],"unused_files":[]}}"#;
        assert_eq!(saved_finding_categories(file), ["unused_exports"]);
        assert_eq!(saved_scope_reasons(file), ["production"]);
        let comparison = compare_with_saved_baseline(
            file,
            BaselineScopeReasons::empty().with(ScopeReason::IssueTypeFilter),
            |category| category == "unused_files",
        );
        assert_eq!(comparison.uncovered_categories, ["unused_exports"]);
        assert!(comparison.reasons.contains(ScopeReason::IssueTypeFilter));
    }
}
