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
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SimilarCodeConfig {
    /// Minimum cosine similarity (0 to 1) required to report a pair as an
    /// unverified candidate. Defaults to `0.80`.
    ///
    /// Scores are model-specific and are neither probabilities nor guarantees
    /// that two functions can be merged safely.
    #[serde(
        default = "default_threshold",
        deserialize_with = "deserialize_threshold"
    )]
    #[cfg_attr(feature = "schema", schemars(range(min = 0.0, max = 1.0)))]
    pub threshold: f64,

    /// Minimum number of source lines a function must have to be included in
    /// similarity analysis. Must be at least `1`. Defaults to `3`.
    #[serde(
        default = "default_min_lines",
        deserialize_with = "deserialize_min_lines"
    )]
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
}
