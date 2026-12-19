//! Check that a tool maps its shared params to the analysis options.
//!
//! Each tool with an options builder has the same root, config, cache,
//! threads and remote-extends params. Some tools also have `production` and
//! `workspace`. [`assert_shared_settings`] sends every param to the options
//! builder and compares the result with the value of the param, so a field
//! that the builder drops fails a test.

use std::path::PathBuf;

use fallow_engine::programmatic::AnalysisOptions;
use serde::de::DeserializeOwned;

/// The production values a call can send: on, an explicit off, and unset.
const PRODUCTION_CASES: [Option<bool>; 3] = [Some(true), Some(false), None];

/// The optional shared params that a tool has.
#[derive(Clone, Copy)]
pub(super) struct Scope {
    pub(super) production: bool,
    pub(super) workspace: bool,
}

impl Scope {
    pub(super) const ALL: Self = Self {
        production: true,
        workspace: true,
    };
    pub(super) const PRODUCTION: Self = Self {
        production: true,
        workspace: false,
    };
    pub(super) const WORKSPACE: Self = Self {
        production: false,
        workspace: true,
    };
    pub(super) const NONE: Self = Self {
        production: false,
        workspace: false,
    };
}

/// Params with every shared setting off its default, or with the string
/// settings blank, merged with the fields the tool itself requires. The string
/// values contain spaces, because a path or a package name can contain them.
fn params<P: DeserializeOwned>(
    required: &serde_json::Value,
    production: Option<bool>,
    blank: bool,
) -> P {
    let text = |value: &str| {
        if blank {
            String::new()
        } else {
            value.to_string()
        }
    };
    let mut value = serde_json::json!({
        "root": text("/shared root/with spaces"),
        "config": text("my config.json"),
        "allow_remote_extends": true,
        "no_cache": true,
        "threads": 3,
        "workspace": text("my package, admin"),
    });
    let fields = value.as_object_mut().expect("params object");
    if let Some(production) = production {
        fields.insert("production".to_string(), production.into());
    }
    for (key, field) in required.as_object().expect("required fields object") {
        fields.insert(key.clone(), field.clone());
    }
    serde_json::from_value(value).expect("shared params deserialize")
}

/// Assert that the options of `tool` carry each shared param. `required`
/// holds the mandatory fields of the tool. A blank string counts as not set.
#[track_caller]
pub(super) fn assert_shared_settings<P: DeserializeOwned>(
    tool: &str,
    required: &serde_json::Value,
    scope: Scope,
    options: impl Fn(&P) -> AnalysisOptions,
) {
    for blank in [false, true] {
        for production in PRODUCTION_CASES {
            let analysis = options(&params(required, production, blank));
            let context = format!("{tool}: production {production:?}, blank strings {blank}");
            let path = |value: &str| (!blank).then(|| PathBuf::from(value));
            assert_eq!(
                analysis.root,
                path("/shared root/with spaces"),
                "root, {context}"
            );
            assert_eq!(
                analysis.config_path,
                path("my config.json"),
                "config, {context}"
            );
            assert!(analysis.no_cache, "no_cache, {context}");
            assert_eq!(analysis.threads, Some(3), "threads, {context}");
            assert!(
                analysis.allow_remote_extends,
                "allow_remote_extends, {context}"
            );
            assert_eq!(
                analysis.production_override,
                production.filter(|_| scope.production),
                "production, {context}"
            );
            assert_eq!(
                analysis.workspace,
                (scope.workspace && !blank)
                    .then(|| vec!["my package".to_string(), "admin".to_string()]),
                "workspace, {context}"
            );
        }
    }
}
