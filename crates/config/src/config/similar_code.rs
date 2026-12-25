use serde::{Deserialize, Deserializer, Serialize};

const fn default_threshold() -> f64 {
    0.80
}

const fn default_min_lines() -> usize {
    3
}

fn deserialize_threshold<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = f64::deserialize(deserializer)?;
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            format!("similarCode.threshold must be finite and between 0 and 1 (got {value})"),
        )));
    }
    Ok(value)
}

fn deserialize_min_lines<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: Deserializer<'de>,
{
    let value = usize::deserialize(deserializer)?;
    if value == 0 {
        return Err(serde::de::Error::custom(crate::parse_error::own_message(
            "similarCode.minLines must be at least 1",
        )));
    }
    Ok(value)
}

/// Project settings for `fallow similar-code`.
///
/// Provider selection, executable discovery, model setup, credentials, and
/// consent are intentionally excluded: the config file cannot choose external
/// endpoints or authorize model downloads.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SimilarCodeConfig {
    /// Minimum cosine similarity (0 to 1) required to report a pair as an
    /// unverified candidate. Defaults to `0.80`.
    ///
    /// Scores are model-specific and are neither probabilities nor guarantees
    /// that two functions can be merged safely.
    #[serde(default = "default_threshold")]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 1.0)))]
    pub threshold: f64,

    /// Minimum number of source lines a function must have to be included in
    /// similarity analysis. Must be at least `1`. Defaults to `3`.
    #[serde(default = "default_min_lines")]
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub min_lines: usize,

    /// Extra project-root-relative globs excluded from similar-code analysis
    /// only. Global `ignorePatterns` still apply first.
    ///
    /// A single `*` matches within one path segment; use `**` to match across
    /// directories.
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SimilarCodeConfigObject {
    #[serde(
        default = "default_threshold",
        deserialize_with = "deserialize_threshold"
    )]
    threshold: f64,
    #[serde(
        default = "default_min_lines",
        deserialize_with = "deserialize_min_lines"
    )]
    min_lines: usize,
    #[serde(default)]
    ignore: Vec<String>,
}

impl<'de> Deserialize<'de> for SimilarCodeConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SimilarCodeConfigVisitor;

        impl<'de> serde::de::Visitor<'de> for SimilarCodeConfigVisitor {
            type Value = SimilarCodeConfig;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a similarCode configuration object")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let raw = SimilarCodeConfigObject::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                Ok(SimilarCodeConfig {
                    threshold: raw.threshold,
                    min_lines: raw.min_lines,
                    ignore: raw.ignore,
                })
            }
        }

        // Require a map/object so positional JSON/TOML arrays such as `[0.9, 1, []]`
        // are rejected rather than accepted as tuple-struct fields.
        deserializer.deserialize_map(SimilarCodeConfigVisitor)
    }
}

impl Default for SimilarCodeConfig {
    fn default() -> Self {
        Self {
            threshold: default_threshold(),
            min_lines: default_min_lines(),
            ignore: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_candidate_only_calibration() {
        let config = SimilarCodeConfig::default();
        assert!((config.threshold - 0.80).abs() < f64::EPSILON);
        assert_eq!(config.min_lines, 3);
        assert!(config.ignore.is_empty());
    }

    #[test]
    fn invalid_threshold_and_line_floor_fail_loud() {
        let threshold = serde_json::from_str::<SimilarCodeConfig>(r#"{"threshold":1.1}"#)
            .unwrap_err()
            .to_string();
        assert!(threshold.contains("between 0 and 1"));
        let lines = serde_json::from_str::<SimilarCodeConfig>(r#"{"minLines":0}"#)
            .unwrap_err()
            .to_string();
        assert!(lines.contains("at least 1"));
    }

    #[test]
    fn positional_arrays_and_non_objects_are_rejected() {
        for raw in ["[0.9, 1, []]", "[]", "0.9", "true", r#""strict""#, "null"] {
            let err = serde_json::from_str::<SimilarCodeConfig>(raw)
                .expect_err(&format!("non-object `{raw}` must be rejected"))
                .to_string();
            assert!(
                err.contains("similarCode configuration object"),
                "unexpected error for `{raw}`: {err}"
            );
        }

        let toml_err = toml::from_str::<toml::Value>("similarCode = [0.9, 1, []]")
            .expect("valid TOML array")
            .get("similarCode")
            .cloned()
            .expect("similarCode key");
        let err = SimilarCodeConfig::deserialize(toml_err)
            .expect_err("TOML array for similarCode must be rejected")
            .to_string();
        assert!(
            err.contains("similarCode configuration object"),
            "unexpected TOML error: {err}"
        );
    }

    #[test]
    fn valid_object_preserves_defaults_and_rejects_unknown_fields() {
        let defaults: SimilarCodeConfig = serde_json::from_str("{}").expect("empty object");
        assert!((defaults.threshold - 0.80).abs() < f64::EPSILON);
        assert_eq!(defaults.min_lines, 3);
        assert!(defaults.ignore.is_empty());

        let custom: SimilarCodeConfig =
            serde_json::from_str(r#"{"threshold":0.9,"minLines":5,"ignore":["dist/**"]}"#)
                .expect("valid object");
        assert!((custom.threshold - 0.9).abs() < f64::EPSILON);
        assert_eq!(custom.min_lines, 5);
        assert_eq!(custom.ignore, vec!["dist/**".to_owned()]);

        let unknown = serde_json::from_str::<SimilarCodeConfig>(r#"{"provider":"openai"}"#)
            .expect_err("unknown field must fail")
            .to_string();
        assert!(
            unknown.contains("unknown field"),
            "unexpected error: {unknown}"
        );
    }
}
