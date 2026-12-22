pub mod diff_filter;
pub mod pr_comment;
pub mod review;
pub(crate) mod suggestion;

pub(crate) const TYPE_AWARE_INCOMPLETE_MESSAGE: &str =
    "Required type-aware analysis was incomplete; this result is not a clean semantic report.";

const SAVED_TYPE_AWARE_META_POINTERS: [&str; 5] = [
    "/_meta/type_aware",
    "/_meta/check/type_aware",
    "/_meta/health/type_aware",
    "/check/_meta/type_aware",
    "/dead_code/_meta/type_aware",
];

pub(crate) fn saved_type_aware_metadata(
    envelope: &serde_json::Value,
) -> Result<Vec<fallow_types::envelope::TypeAwareMeta>, String> {
    let mut metadata = Vec::new();
    for pointer in SAVED_TYPE_AWARE_META_POINTERS {
        let Some(value) = envelope.pointer(pointer).filter(|value| !value.is_null()) else {
            continue;
        };
        let meta = serde::Deserialize::deserialize(value).map_err(|error| {
            format!(
                "saved type-aware metadata at `{pointer}` is incompatible with this Fallow version: {error}"
            )
        })?;
        metadata.push(meta);
    }
    Ok(metadata)
}

pub(crate) use fallow_engine::programmatic::gates::required_type_aware_incomplete;

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::envelope::TypeAwareMeta;
    use fallow_types::semantic::SemanticCompletenessRequirement;

    #[test]
    fn sarif_fingerprint_is_stable_for_whitespace_only_snippet_changes() {
        let a = fallow_output::sarif_finding_fingerprint(
            "fallow/unused-export",
            "src/a.ts",
            "  export const x = 1;  ",
            14,
        );
        let b = fallow_output::sarif_finding_fingerprint(
            "fallow/unused-export",
            "src/a.ts",
            "\nexport const x = 1;\n",
            14,
        );
        assert_eq!(a, b);
    }

    #[test]
    fn required_type_aware_metadata_without_identity_is_incomplete() {
        let meta = TypeAwareMeta {
            required_completeness: Some(SemanticCompletenessRequirement::Complete),
            ..TypeAwareMeta::default()
        };
        assert!(required_type_aware_incomplete(Some(&meta)));
    }
}
