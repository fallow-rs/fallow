//! Recognition of the baseline files that fallow saves.

use super::{BaselineData, BaselineKind, DuplicationBaselineData, HealthBaselineData};

pub use super::prune::check_v4_settings;
/// Read a v4 baseline file as the v3 file of one analysis.
pub(crate) use super::v4_read::v3_view;

/// Whether `json` is a baseline that `fallow dead-code`, `fallow dupes` or
/// `fallow health` saves. A surface that takes a save path from a client uses
/// it to refuse a path that names some other existing file.
///
/// A file with a `kind` must load as the format that the `kind` names. A file
/// without one is a baseline of an older version: it must load as one format,
/// and for the duplication and health formats it must carry only keys of
/// that format, because their keys have serde defaults and a common name such
/// as `findings` also occurs in unrelated reports. The dead-code format has
/// required keys, so a successful load identifies it.
#[must_use]
pub fn is_saved_baseline(json: &str) -> bool {
    if super::v4_read::is_container(json) {
        return true;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let loads_as = |kind: BaselineKind| match kind {
        BaselineKind::DeadCode => serde_json::from_value::<BaselineData>(value.clone()).is_ok(),
        BaselineKind::Dupes => {
            serde_json::from_value::<DuplicationBaselineData>(value.clone()).is_ok()
        }
        BaselineKind::Health => serde_json::from_value::<HealthBaselineData>(value.clone()).is_ok(),
    };
    match object.get("kind") {
        Some(serde_json::Value::String(token)) => [
            BaselineKind::DeadCode,
            BaselineKind::Dupes,
            BaselineKind::Health,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == token)
        .is_some_and(loads_as),
        Some(_) => false,
        None => {
            let only_keys_of = |declared: &[&str]| {
                !object.is_empty()
                    && object
                        .keys()
                        .all(|key| key == "scope_reasons" || declared.contains(&key.as_str()))
            };
            loads_as(BaselineKind::DeadCode)
                || (only_keys_of(DuplicationBaselineData::DECLARED_KEYS)
                    && loads_as(BaselineKind::Dupes))
                || (only_keys_of(HealthBaselineData::DECLARED_KEYS)
                    && loads_as(BaselineKind::Health))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_baselines_are_recognised_and_lookalikes_are_not() {
        let dead_code = serde_json::to_string(&BaselineData::from_results(
            &crate::results::AnalysisResults::default(),
            std::path::Path::new("/project"),
        ))
        .expect("baseline serializes");
        let dupes = serde_json::to_string(&DuplicationBaselineData {
            kind: Some(BaselineKind::Dupes),
            clone_groups: vec!["src/a.ts:1-10".to_owned()],
            ..DuplicationBaselineData::default()
        })
        .expect("baseline serializes");
        let health = serde_json::to_string(&HealthBaselineData {
            kind: Some(BaselineKind::Health),
            findings: vec!["src/a.ts:run:1".to_owned()],
            ..HealthBaselineData::default()
        })
        .expect("baseline serializes");
        for saved in [
            dead_code.as_str(),
            dupes.as_str(),
            health.as_str(),
            r#"{"clone_groups":[]}"#,
            r#"{"findings":["src/a.ts:run:1"],"target_keys":[]}"#,
        ] {
            assert!(is_saved_baseline(saved), "{saved}");
        }
        for other in [
            r#"{"name":"app","version":"1.0.0"}"#,
            r#"{"findings":[],"summary":{"files_analyzed":3},"vital_signs":{}}"#,
            r#"{"findings":5}"#,
            r#"{"kind":"health","findings":5}"#,
            r#"{"kind":"security"}"#,
            r#"{"kind":7,"clone_groups":[]}"#,
            "{}",
            "[]",
            "export const a = 1;",
        ] {
            assert!(!is_saved_baseline(other), "{other}");
        }
    }
}
