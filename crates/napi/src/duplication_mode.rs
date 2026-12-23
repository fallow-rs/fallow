//! Parse and validate the `mode` option for NAPI duplication calls.

use napi::Status;

use super::{invalid_enum_value, normalize_enum_literal};

pub fn parse_duplication_mode(
    value: Option<String>,
) -> napi::Result<Option<fallow_config::DetectionMode>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let normalized = normalize_enum_literal(&value);
    match normalized.as_str() {
        "exact" => Ok(Some(fallow_config::DetectionMode::Exact)),
        "structural" => Ok(Some(fallow_config::DetectionMode::Structural)),
        "loose" => Ok(Some(fallow_config::DetectionMode::Loose)),
        _ => {
            if let Some(replacement) = fallow_config::removed_v3_mode_replacement(&normalized) {
                Err(napi::Error::new(
                    Status::InvalidArg,
                    format!(
                        "mode '{}' was removed in v4. Use {replacement}.",
                        value.trim()
                    ),
                ))
            } else {
                Err(invalid_enum_value(
                    "mode",
                    &value,
                    &["exact", "structural", "loose"],
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplication_options_reject_removed_v3_modes_with_exact_replacements() {
        for (mode, replacement) in [
            ("strict", "exact"),
            ("mild", "exact"),
            ("weak", "exact with normalization.ignoreStringValues: true"),
            (
                "semantic",
                "loose (set normalization.consistentIdentifiers: false to keep v3 matches)",
            ),
        ] {
            let err = parse_duplication_mode(Some(mode.to_string()))
                .expect_err(&format!("mode {mode} must fail"));
            assert_eq!(err.status, Status::InvalidArg);
            assert!(
                err.reason.contains(&format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )),
                "{mode}: {}",
                err.reason
            );
        }
    }
}
