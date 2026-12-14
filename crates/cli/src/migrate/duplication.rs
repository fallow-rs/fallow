use super::{MigrationResult, load_json_or_jsonc, read_config_text};
use std::path::Path;

fn normalization(
    options: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<&mut serde_json::Map<String, serde_json::Value>, String> {
    options
        .entry("normalization")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or_else(|| "expected a normalization object".to_owned())
}

/// Keep the comparison mode explicit for saved and reviewed groups and percentage gates.
pub(super) fn pin_duplication_mode(config: &mut serde_json::Value) {
    let needs_mode = config.pointer("/baselines/dupes").is_some()
        || config.pointer("/audit/dupesBaseline").is_some()
        || config.pointer("/duplicates/ignoredClones").is_some()
        || config
            .pointer("/duplicates/threshold")
            .and_then(serde_json::Value::as_f64)
            .is_some_and(|value| value > 0.0);
    if needs_mode && config["duplicates"]["mode"].is_null() {
        config["duplicates"]["mode"] = "exact".into();
    }
}

/// Import an explicitly selected Fallow config without overwriting the source.
pub(super) fn migrate_duplication_settings(path: &Path) -> Result<MigrationResult, String> {
    let mut config: serde_json::Value = if path.extension().is_some_and(|ext| ext == "toml") {
        fallow_config::toml_input::from_str(&read_config_text(None, path)?)
            .map_err(|error| error.to_string())?
    } else {
        load_json_or_jsonc(None, path)?
    };
    let object = config
        .as_object_mut()
        .ok_or("expected a Fallow config object")?;
    object.remove("$schema");
    if !object.contains_key("extends") || object.contains_key("duplicates") {
        let dupes = object
            .entry("duplicates")
            .or_insert_with(|| serde_json::json!({}));
        let previous = serde_json::from_value::<fallow_config::DuplicatesConfig>(dupes.clone())
            .map_err(|error| error.to_string())?;
        let options = dupes
            .as_object_mut()
            .ok_or("expected a duplicates object")?;
        if previous.ignore_defaults {
            let ignore = options
                .entry("ignore")
                .or_insert_with(|| serde_json::json!([]))
                .as_array_mut()
                .ok_or("expected an ignore array")?;
            for pattern in [
                "**/*.test.*",
                "**/*.spec.*",
                "**/__tests__/**",
                "**/__mocks__/**",
            ] {
                if !ignore.iter().any(|entry| entry == pattern) {
                    ignore.push(pattern.into());
                }
            }
        }
        options.entry("ignoreSymlinks").or_insert(false.into());
        if fallow_config::ResolvedNormalization::resolve(previous.mode, &previous.normalization)
            .ignore_identifiers
        {
            normalization(options)?
                .entry("consistentIdentifiers")
                .or_insert(false.into());
        }
        if options
            .get("threshold")
            .is_some_and(|value| value.is_null() || value.as_f64() == Some(0.0))
        {
            options.remove("threshold");
        }
        match options.get("mode").and_then(serde_json::Value::as_str) {
            Some("strict" | "mild") => {
                options.insert("mode".into(), "exact".into());
            }
            Some("semantic") => {
                options.insert("mode".into(), "loose".into());
            }
            Some("weak") => {
                options.insert("mode".into(), "exact".into());
                normalization(options)?
                    .entry("ignoreStringValues")
                    .or_insert(true.into());
            }
            _ => {}
        }
    }
    pin_duplication_mode(&mut config);
    Ok(MigrationResult {
        config,
        warnings: Vec::new(),
        sources: vec![path.display().to_string()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_preserves_the_comparison_mode_and_rejects_truncated_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".fallowrc.jsonc");
        for input in [
            r#"{"baselines":{"dupes":"dupes.json"}}"#,
            r#"{"duplicates":{"threshold":3}}"#,
            r#"{"duplicates":{"ignoredClones":["dup:0123456789abcdef:2"]}}"#,
        ] {
            std::fs::write(&path, input).unwrap();
            let result = migrate_duplication_settings(&path).unwrap();
            assert_eq!(result.config["duplicates"]["mode"], "exact");
        }
        std::fs::write(
            &path,
            r#"{"duplicates":{"ignoredClones":["dup:12345678:2"]}}"#,
        )
        .unwrap();
        assert!(
            migrate_duplication_settings(&path)
                .unwrap_err()
                .contains("16 hex digits")
        );
    }
}
