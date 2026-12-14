use serde::{Deserialize, Serialize};

/// Module resolution settings.
///
/// Controls how fallow resolves import specifiers against `package.json`
/// `exports` and `imports` fields and `tsconfig.json` paths. Set under the
/// `resolve` section of the config file (`.fallowrc.json`, `.fallowrc.jsonc`,
/// `fallow.toml`, or `.fallow.toml`).
///
/// # Examples
///
/// ```json
/// {
///   "resolve": {
///     "conditions": ["development", "worker"]
///   }
/// }
/// ```
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResolveConfig {
    /// Extra `exports` and `imports` condition names to match during module
    /// resolution.
    ///
    /// These are merged with fallow's built-in conditions (`development`,
    /// `import`, `require`, `default`, `types`, `node`; plus `react-native`
    /// and `browser` when the React Native or Expo plugin is active). Listed
    /// conditions take priority over the built-in ones, so a `package.json`
    /// `exports` entry like:
    ///
    /// ```json
    /// { "./api": { "worker": "./src/api.worker.ts", "import": "./dist/api.js" } }
    /// ```
    ///
    /// resolves to `./src/api.worker.ts` when `"worker"` is listed here.
    ///
    /// See the [Node.js community conditions](https://nodejs.org/api/packages.html#community-conditions-definitions)
    /// for standard condition names defined by tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<String>,
}
