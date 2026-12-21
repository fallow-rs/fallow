//! Deep-merging of config JSON documents and per-analysis `production` provenance.

use std::path::{Path, PathBuf};

use super::ProductionAnalysis;

/// The config file or remote URL that supplied a setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigOrigin {
    /// A local config file path.
    Local(PathBuf),
    /// A sanitized remote `extends` URL without credentials, query, or fragment.
    Remote(String),
}

impl ConfigOrigin {
    /// Convert this origin into a `PathBuf` for [`fallow_types::sourced::Source::ConfigFile`].
    #[must_use]
    pub fn to_path_buf(&self) -> PathBuf {
        match self {
            Self::Local(path) => path.clone(),
            Self::Remote(url) => PathBuf::from(url),
        }
    }
}

/// Provenance of one analysis's `production` setting from a config source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductionSource {
    /// Local config file or sanitized remote `extends` URL that supplied the setting.
    pub origin: ConfigOrigin,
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

    /// Extract `production` provenance from a raw local config document.
    #[must_use]
    pub fn from_local_value(value: &serde_json::Value, path: &Path) -> Self {
        Self::from_raw_value(value, ConfigOrigin::Local(path.to_path_buf()))
    }

    /// Extract `production` provenance from a raw remote config document.
    #[must_use]
    pub fn from_remote_value(value: &serde_json::Value, url_display: &str) -> Self {
        Self::from_raw_value(value, ConfigOrigin::Remote(url_display.to_owned()))
    }

    /// Extract `production` provenance from a raw config document before merging.
    #[must_use]
    pub fn from_raw_value(value: &serde_json::Value, origin: ConfigOrigin) -> Self {
        let Some(production) = value.get("production") else {
            return Self::default();
        };
        Self::from_production_value(production, origin)
    }

    /// Extract `production` provenance from the value of the `production` key itself.
    #[must_use]
    pub fn from_production_value(production: &serde_json::Value, origin: ConfigOrigin) -> Self {
        match production {
            serde_json::Value::Bool(_) => {
                let source = ProductionSource {
                    origin,
                    global: true,
                };
                Self {
                    dead_code: Some(source.clone()),
                    health: Some(source.clone()),
                    duplication: Some(source),
                }
            }
            serde_json::Value::Object(map) => {
                let entry = |key: &str| {
                    map.contains_key(key).then(|| ProductionSource {
                        origin: origin.clone(),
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

    fn local(path: &str) -> ConfigOrigin {
        ConfigOrigin::Local(PathBuf::from(path))
    }

    #[test]
    fn from_raw_value_omits_absent_and_ignore_only_production_keys() {
        let origin = local("project/.fallowrc.json");
        assert_eq!(
            ProductionSources::from_raw_value(&serde_json::json!({ "rules": {} }), origin.clone()),
            ProductionSources::default()
        );
        assert_eq!(
            ProductionSources::from_raw_value(
                &serde_json::json!({ "production": { "ignore": ["scripts/**"] } }),
                origin,
            ),
            ProductionSources::default()
        );
    }

    #[test]
    fn merge_into_replaces_global_bool_when_child_uses_object_form() {
        let base_origin = local("project/base.json");
        let child_origin = local("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": true });
        let mut sources = ProductionSources::from_raw_value(&merged, base_origin);

        let child = serde_json::json!({ "production": { "health": true } });
        let child_sources = ProductionSources::from_raw_value(&child, child_origin.clone());
        sources.merge_into(&mut merged, child, child_sources);

        assert_eq!(sources.dead_code, None);
        assert_eq!(sources.duplication, None);
        assert_eq!(
            sources.health,
            Some(ProductionSource {
                origin: child_origin,
                global: false,
            })
        );
    }

    #[test]
    fn merge_into_replaces_object_form_when_child_uses_global_bool() {
        let base_origin = local("project/base.json");
        let child_origin = local("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": { "deadCode": true } });
        let mut sources = ProductionSources::from_raw_value(&merged, base_origin);

        let child = serde_json::json!({ "production": false });
        let child_sources = ProductionSources::from_raw_value(&child, child_origin.clone());
        sources.merge_into(&mut merged, child, child_sources);

        let expected = Some(ProductionSource {
            origin: child_origin,
            global: true,
        });
        assert_eq!(sources.dead_code, expected);
        assert_eq!(sources.health, expected);
        assert_eq!(sources.duplication, expected);
    }

    #[test]
    fn merge_into_preserves_distinct_supplying_files_across_object_merge() {
        let base_origin = local("project/base.json");
        let child_origin = local("project/.fallowrc.json");
        let mut merged = serde_json::json!({ "production": { "deadCode": true } });
        let mut sources = ProductionSources::from_raw_value(&merged, base_origin.clone());

        let child = serde_json::json!({ "production": { "health": true } });
        let child_sources = ProductionSources::from_raw_value(&child, child_origin.clone());
        sources.merge_into(&mut merged, child, child_sources);

        assert_eq!(
            sources.dead_code,
            Some(ProductionSource {
                origin: base_origin,
                global: false,
            })
        );
        assert_eq!(
            sources.health,
            Some(ProductionSource {
                origin: child_origin,
                global: false,
            })
        );
        assert_eq!(sources.duplication, None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "uses filesystem via tempfile")]
    fn remote_extends_preserves_sanitized_remote_origin() {
        use std::sync::Arc;
        use std::time::Duration;

        use crate::{ConfigLoadOptions, FallowConfig, RemoteExtendsFetcher};

        #[derive(Debug)]
        struct SingleRemoteFetcher {
            url: &'static str,
            body: serde_json::Value,
        }

        impl RemoteExtendsFetcher for SingleRemoteFetcher {
            fn fetch(&self, url: &str, _timeout: Duration) -> Result<serde_json::Value, String> {
                assert_eq!(url, self.url);
                Ok(self.body.clone())
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let url = "https://user:secret@example.com/shared.json?token=abc#frag";
        let config_path = dir.path().join(".fallowrc.json");
        std::fs::write(&config_path, format!(r#"{{"extends":"{url}"}}"#)).expect("write config");

        let fetcher = Arc::new(SingleRemoteFetcher {
            url,
            body: serde_json::json!({ "production": true }),
        });
        let loaded = FallowConfig::load_with_options(
            &config_path,
            ConfigLoadOptions::new(true).with_remote_fetcher(fetcher),
        )
        .expect("config loads");

        let expected = Some(ProductionSource {
            origin: ConfigOrigin::Remote("https://example.com/shared.json".to_owned()),
            global: true,
        });
        assert_eq!(loaded.production_sources.dead_code, expected);
        assert_eq!(loaded.production_sources.health, expected);
        assert_eq!(loaded.production_sources.duplication, expected);
    }
}
