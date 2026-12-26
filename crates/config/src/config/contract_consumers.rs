use serde::{Deserialize, Serialize};

use crate::PathMatcher;

use super::glob_validation::compile_config_matcher;

/// Configuration for crediting exported server handlers referenced by non-JS
/// clients through an OpenAPI 3.x or Swagger 2.x specification.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ContractConsumerConfig {
    /// Project-root-relative path to an OpenAPI 3.x or Swagger 2.x `.json`,
    /// `.yaml`, or `.yml` specification file.
    pub spec: String,
    /// Project-root-relative globs matching non-JS client files to scan for
    /// operation references (for example `["ios/**/*.swift", "crates/**/*.rs"]`).
    pub clients: Vec<String>,
    /// Optional project-root-relative globs restricting which TS/JS files can
    /// receive export credits (for example `["src/routes/**/*.ts"]`). When
    /// empty, matching exports in any project module can receive credits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = [])))]
    pub handlers: Vec<String>,
}

/// Resolved [`ContractConsumerConfig`] with pre-compiled handler matchers.
#[derive(Debug, Clone)]
pub struct ResolvedContractConsumer {
    /// Project-root-relative path to the OpenAPI specification file.
    pub spec: String,
    /// Project-root-relative globs matching non-JS client files to scan.
    pub clients: Vec<String>,
    /// Pre-compiled globs restricting which TS/JS handler files can receive
    /// export credits. When empty, any project module matches.
    pub handlers: Vec<PathMatcher>,
}

impl ResolvedContractConsumer {
    /// Compile raw [`ContractConsumerConfig`] entries into resolved entries.
    #[must_use]
    pub(super) fn compile_all(entries: Vec<ContractConsumerConfig>) -> Vec<Self> {
        entries
            .into_iter()
            .map(|entry| {
                let handlers = entry
                    .handlers
                    .iter()
                    .filter_map(|pattern| {
                        compile_config_matcher(pattern, "contractConsumers[].handlers")
                    })
                    .collect();
                Self {
                    spec: entry.spec,
                    clients: entry.clients,
                    handlers,
                }
            })
            .collect()
    }

    /// Return `true` when `relative_path` (project-root-relative, `/` separators)
    /// is eligible to receive export credits from this contract consumer.
    #[must_use]
    pub fn matches_handler(&self, relative_path: &str) -> bool {
        self.handlers.is_empty()
            || self
                .handlers
                .iter()
                .any(|matcher| matcher.is_match(relative_path))
    }
}
