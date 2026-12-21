//! Deep-merging of config JSON documents and per-analysis `production` provenance.

use std::path::{Path, PathBuf};

use super::ProductionAnalysis;

/// Provenance of one analysis's `production` setting from a config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionSource {
    /// Local config file that supplied the setting, or `None` when a remote `extends` target supplied it.
    pub file: Option<PathBuf>,
    /// `true` when supplied by global `production: bool`, `false` when supplied by `production.<analysis>`.
    pub global: bool,
}

/// Per-analysis provenance of `production` settings from loaded config files.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProductionSources {
    /// Provenance of `production` or `production.deadCode`.
    pub dead_code: Option<ProductionSource>,
    /// Provenance of `production` or `production.health`.
    pub health: Option<ProductionSource>,
    /// Provenance of `production` or `production.duplication`.
    pub duplication: Option<ProductionSource>,
}

impl ProductionSources {
    /// Provenance of `analysis`, if a config file explicitly set it.
    #[must_use]
    pub const fn for_analysis(&self, analysis: ProductionAnalysis) -> Option<&ProductionSource> {
        match analysis {
            ProductionAnalysis::DeadCode => self.dead_code.as_ref(),
            ProductionAnalysis::Health => self.health.as_ref(),
            ProductionAnalysis::Duplication => self.duplication.as_ref(),
        }
    }

    /// Extract `production` provenance from a raw config document before merging.
    #[must_use]
    pub fn from_raw_value(value: &serde_json::Value, file: Option<&Path>) -> Self {
        let Some(production) = value.get("production") else {
            return Self::default();
        };
        Self::from_production_value(production, file)
    }

    /// Extract `production` provenance from the value of the `production` key itself.
    #[must_use]
    pub fn from_production_value(production: &serde_json::Value, file: Option<&Path>) -> Self {
        let file = file.map(Path::to_path_buf);
        match production {
            serde_json::Value::Bool(_) => {
                let source = ProductionSource { file, global: true };
                Self {
                    dead_code: Some(source.clone()),
                    health: Some(source.clone()),
                    duplication: Some(source),
                }
            }
            serde_json::Value::Object(map) => {
                let entry = |key: &str| {
                    map.contains_key(key).then(|| ProductionSource {
                        file: file.clone(),
                        global: false,
                    })
                };
                Self {
                    dead_code: entry("deadCode"),
                    health: entry("health"),
                    duplication: entry("duplication"),
                }
            }
            _ => Self::default(),
        }
    }

    /// Update provenance in lockstep with [`deep_merge_json`] before `overlay` is merged into `base`.
    pub(super) fn merge_from(
        &mut self,
        base_value: &serde_json::Value,
        overlay_value: &serde_json::Value,
        overlay: Self,
    ) {
        match overlay_value.get("production") {
            None => {}
            Some(serde_json::Value::Object(_))
                if base_value
                    .get("production")
                    .is_some_and(serde_json::Value::is_object) =>
            {
                if let Some(source) = overlay.dead_code {
                    self.dead_code = Some(source);
                }
                if let Some(source) = overlay.health {
                    self.health = Some(source);
                }
                if let Some(source) = overlay.duplication {
                    self.duplication = Some(source);
                }
            }
            Some(_) => {
                *self = overlay;
            }
        }
    }

    /// Merge `overlay` into `base` and update `self` in lockstep.
    pub(super) fn merge_into(
        &mut self,
        base: &mut serde_json::Value,
        overlay: serde_json::Value,
        overlay_sources: Self,
    ) {
        self.merge_from(base, &overlay, overlay_sources);
        deep_merge_json(base, overlay);
    }

    /// Take provenance from `slot`, merge `overlay` into `base`, and update `self`.
    pub(super) fn take_and_merge(
        &mut self,
        base: &mut serde_json::Value,
        overlay: serde_json::Value,
        slot: &mut Self,
    ) {
        let overlay_sources = std::mem::take(slot);
        self.merge_into(base, overlay, overlay_sources);
    }
}

/// Deep-merge two JSON values. `base` is lower-priority, `overlay` is higher.
/// Objects: merge field by field. Arrays/scalars: overlay replaces base.
pub(super) fn deep_merge_json(base: &mut serde_json::Value, overlay: serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(overlay_map)) => {
            super::rule_groups::apply_sink_group(base_map, &overlay_map);
            for (key, value) in overlay_map {
                if let Some(base_value) = base_map.get_mut(&key) {
                    deep_merge_json(base_value, value);
                } else {
                    base_map.insert(key, value);
                }
            }
        }
        (base, overlay) => {
            *base = overlay;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_raw_value_omits_absent_and_ignore_only_production_keys() {
        let path = Path::new("project/.fallowrc.json");
        assert_eq!(
            ProductionSources::from_raw_value(&serde_json::json!({ "rules": {} }), Some(path)),
            ProductionSources::default()
        );
        assert_eq!(
            ProductionSources::from_raw_value(
                &serde_json::json!({ "production": { "ignore": ["scripts/**"] } }),
                Some(path),
            ),
            ProductionSources::default()
        );
    }

    #[test]
    fn merge_into_replaces_global_bool_when_child_uses_object_form() {
        let base_path = Path::new("project/base.json");
        let child_path = Path::new("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": true });
        let mut sources = ProductionSources::from_raw_value(&merged, Some(base_path));

        let child = serde_json::json!({ "production": { "health": true } });
        let child_sources = ProductionSources::from_raw_value(&child, Some(child_path));
        sources.merge_into(&mut merged, child, child_sources);

        assert_eq!(sources.dead_code, None);
        assert_eq!(sources.duplication, None);
        assert_eq!(
            sources.health,
            Some(ProductionSource {
                file: Some(child_path.to_path_buf()),
                global: false,
            })
        );
    }

    #[test]
    fn merge_into_replaces_object_form_when_child_uses_global_bool() {
        let base_path = Path::new("project/base.json");
        let child_path = Path::new("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": { "deadCode": true } });
        let mut sources = ProductionSources::from_raw_value(&merged, Some(base_path));

        let child = serde_json::json!({ "production": false });
        let child_sources = ProductionSources::from_raw_value(&child, Some(child_path));
        sources.merge_into(&mut merged, child, child_sources);

        let expected = Some(ProductionSource {
            file: Some(child_path.to_path_buf()),
            global: true,
        });
        assert_eq!(sources.dead_code, expected);
        assert_eq!(sources.health, expected);
        assert_eq!(sources.duplication, expected);
    }

    #[test]
    fn merge_into_preserves_distinct_supplying_files_across_object_merge() {
        let base_path = Path::new("project/base.json");
        let child_path = Path::new("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": { "deadCode": true } });
        let mut sources = ProductionSources::from_raw_value(&merged, Some(base_path));

        let child = serde_json::json!({ "production": { "health": true } });
        let child_sources = ProductionSources::from_raw_value(&child, Some(child_path));
        sources.merge_into(&mut merged, child, child_sources);

        assert_eq!(
            sources.dead_code,
            Some(ProductionSource {
                file: Some(base_path.to_path_buf()),
                global: false,
            })
        );
        assert_eq!(
            sources.health,
            Some(ProductionSource {
                file: Some(child_path.to_path_buf()),
                global: false,
            })
        );
        assert_eq!(sources.duplication, None);
    }
}
