//! General tooling dependency detection.
//!
//! Known dev dependencies that are tooling (used by CLI/config, not imported in
//! application code). These complement the per-plugin `tooling_dependencies()`
//! lists with dependencies that aren't tied to any single plugin.
//!
//! The catalogue is community-maintainable: the prefix and exact lists live in
//! `crates/core/data/tooling.toml`, embedded via `include_str!` and parsed once
//! at startup. There is no regeneration step. To add a tool, edit one entry in
//! the TOML and open a PR. See `CONTRIBUTING.md`.

use rustc_hash::{FxHashMap, FxHashSet};

/// Embedded catalogue source. Because it is `include_str!`-embedded at compile
/// time, a green `catalogue_parses` test guarantees the released binary parses.
const CATALOGUE_TOML: &str = include_str!("../../data/tooling.toml");

/// Framework-plugin name markers. A package whose bare name OR whose
/// `@scope/`-stripped tail starts with one of these is a framework plugin and
/// must NOT be listed in the catalogue (its config-parsing plugin credits it
/// only when it actually appears in the config, avoiding a false negative). The
/// tail check catches scoped community forms like
/// `@ianvs/prettier-plugin-sort-imports`. Enforced by
/// `catalogue_rejects_framework_plugin_exact_entries`.
#[cfg(test)]
const FRAMEWORK_PLUGIN_FAMILY_PREFIXES: &[&str] = &[
    "vite-plugin-",
    "prettier-plugin-",
    "eslint-plugin-",
    "rollup-plugin-",
];

/// Official scoped framework-plugin namespaces, checked against the FULL name.
/// `@rollup/plugin-*` is Rollup's official plugin scope. This is deliberately
/// NOT generalized to `@scope/plugin-*`, because `@vitejs/plugin-react` and
/// peers are legitimately-kept tooling exacts.
#[cfg(test)]
const FRAMEWORK_PLUGIN_SCOPED_PREFIXES: &[&str] = &["@rollup/plugin-"];

#[derive(serde::Deserialize)]
struct ToolingCatalogue {
    #[serde(default)]
    prefix: Vec<PrefixEntry>,
    #[serde(default)]
    exact: Vec<ExactEntry>,
    #[serde(default)]
    ambient_types: Vec<AmbientTypesEntry>,
}

#[derive(serde::Deserialize)]
struct AmbientTypesEntry {
    /// Exact name of a type package that declares globals.
    name: String,
}

#[derive(serde::Deserialize)]
struct PrefixEntry {
    /// Match when `name.starts_with(pattern)`. Required and must be non-empty
    /// (an empty pattern would match every package, disabling unused-dep
    /// detection entirely).
    pattern: String,
    /// Optional human context; does not affect matching.
    #[expect(
        dead_code,
        reason = "documentation field, surfaced via the catalogue source"
    )]
    #[serde(default)]
    notes: Option<String>,
    /// Whether every package of the family is a command-line tool.
    #[serde(default)]
    cli: bool,
    /// Config file patterns of a command-line tool that no plugin covers.
    #[serde(default)]
    config: Vec<String>,
}

#[derive(serde::Deserialize)]
struct ExactEntry {
    /// Exact package name to credit as tooling.
    name: String,
    /// Optional grouping label; does not affect matching.
    #[expect(
        dead_code,
        reason = "documentation field, surfaced via the catalogue source"
    )]
    #[serde(default)]
    ecosystem: Option<String>,
    /// Whether the package is a command-line tool.
    #[serde(default)]
    cli: bool,
    /// Config file patterns of a command-line tool that no plugin covers.
    #[serde(default)]
    config: Vec<String>,
}

/// Parsed catalogue: ordered prefix patterns, an exact-match set, the
/// command-line tools with their config patterns, and the ambient global type
/// packages.
struct Catalogue {
    prefixes: Vec<String>,
    exact: FxHashSet<String>,
    cli_exact: FxHashMap<String, Vec<String>>,
    cli_prefixes: Vec<(String, Vec<String>)>,
    ambient_types: FxHashSet<String>,
}

/// Parse and cache the embedded catalogue once. Panics with a clear message if
/// the embedded TOML is malformed; this is unreachable in a released binary
/// because the bytes are compile-time-embedded and gated by `catalogue_parses`.
#[expect(
    clippy::expect_used,
    reason = "embedded tooling catalogue is compile-time data pinned by catalogue_parses"
)]
fn catalogue() -> &'static Catalogue {
    static CATALOGUE: std::sync::OnceLock<Catalogue> = std::sync::OnceLock::new();
    CATALOGUE.get_or_init(|| {
        let parsed: ToolingCatalogue = toml::from_str(CATALOGUE_TOML).expect(
            "embedded crates/core/data/tooling.toml must parse; run \
             `cargo test -p fallow-core catalogue_parses` to see the error",
        );
        let cli_exact = parsed
            .exact
            .iter()
            .filter(|e| e.cli)
            .map(|e| (e.name.clone(), e.config.clone()))
            .collect();
        let cli_prefixes = parsed
            .prefix
            .iter()
            .filter(|p| p.cli)
            .map(|p| (p.pattern.clone(), p.config.clone()))
            .collect();
        Catalogue {
            prefixes: parsed.prefix.into_iter().map(|p| p.pattern).collect(),
            exact: parsed.exact.into_iter().map(|e| e.name).collect(),
            cli_exact,
            cli_prefixes,
            ambient_types: parsed.ambient_types.into_iter().map(|e| e.name).collect(),
        }
    })
}

/// Check whether a package is a known tooling/dev dependency by name.
///
/// This is the single source of truth for general tooling detection.
/// Per-plugin tooling dependencies are declared via `Plugin::tooling_dependencies()`
/// and aggregated separately in `AggregatedPluginResult`.
#[must_use]
pub fn is_known_tooling_dependency(name: &str) -> bool {
    let catalogue = catalogue();
    catalogue
        .prefixes
        .iter()
        .any(|p| name.starts_with(p.as_str()))
        || catalogue.exact.contains(name)
}

/// The config file patterns of a command-line tool in the catalogue, or
/// `None` when the catalogue does not mark `name` as a command-line tool.
///
/// The unused devDependency check credits a command-line tool only when a
/// script, a CI workflow or a git hook runs it, when one of these config files
/// exists, or when a plugin credits it. An empty slice means the tool has no
/// config file of its own that no plugin covers.
#[must_use]
pub fn cli_tooling_config_patterns(name: &str) -> Option<&'static [String]> {
    let catalogue = catalogue();
    if let Some(config) = catalogue.cli_exact.get(name) {
        return Some(config);
    }
    if catalogue.exact.contains(name) {
        return None;
    }
    catalogue
        .cli_prefixes
        .iter()
        .find(|(pattern, _)| name.starts_with(pattern.as_str()))
        .map(|(_, config)| config.as_slice())
}

/// Whether a package declares ambient globals (`@types/node`, `@types/jest`,
/// `bun-types`), so a project uses it without importing anything.
#[must_use]
pub fn is_ambient_types_package(name: &str) -> bool {
    catalogue().ambient_types.contains(name)
}

/// The package that a `@types/` package types, by the DefinitelyTyped naming
/// convention: `@types/node` types `node`, `@types/scope__pkg` types
/// `@scope/pkg`. `None` for a name outside the `@types/` scope.
#[must_use]
pub fn types_package_target(name: &str) -> Option<String> {
    let tail = name.strip_prefix("@types/")?;
    if tail.is_empty() {
        return None;
    }
    Some(match tail.split_once("__") {
        Some((scope, package)) if !scope.is_empty() && !package.is_empty() => {
            format!("@{scope}/{package}")
        }
        _ => tail.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_entries_carry_their_config_patterns() {
        assert_eq!(cli_tooling_config_patterns("tsx"), Some(&[][..]));
        assert_eq!(
            cli_tooling_config_patterns("jscpd").map(<[String]>::to_vec),
            Some(vec![".jscpd.json".to_string()])
        );
        assert_eq!(
            cli_tooling_config_patterns("oxlint-tsgolint"),
            Some(&[][..])
        );
        assert_eq!(cli_tooling_config_patterns("sass"), None);
        assert_eq!(cli_tooling_config_patterns("@types/node"), None);
        assert_eq!(cli_tooling_config_patterns("left-pad"), None);
    }

    #[test]
    fn cli_config_patterns_are_root_anchored() {
        let parsed: ToolingCatalogue = toml::from_str(CATALOGUE_TOML).unwrap();
        let patterns = parsed
            .exact
            .iter()
            .flat_map(|e| e.config.iter().map(move |c| (e.cli, c)))
            .chain(
                parsed
                    .prefix
                    .iter()
                    .flat_map(|p| p.config.iter().map(move |c| (p.cli, c))),
            );
        for (cli, pattern) in patterns {
            assert!(
                cli,
                "config pattern {pattern} needs `cli = true` on its entry"
            );
            assert!(
                !pattern.starts_with("**") && !pattern.starts_with('/'),
                "config pattern {pattern} must be relative to the package root"
            );
        }
    }

    #[test]
    fn ambient_types_cover_global_packages_only() {
        assert!(is_ambient_types_package("@types/node"));
        assert!(is_ambient_types_package("@types/jest"));
        assert!(is_ambient_types_package("bun-types"));
        assert!(!is_ambient_types_package("@types/react"));
        assert!(!is_ambient_types_package("node"));
    }

    #[test]
    fn types_package_target_follows_the_naming_convention() {
        assert_eq!(
            types_package_target("@types/node"),
            Some("node".to_string())
        );
        assert_eq!(
            types_package_target("@types/scope__pkg"),
            Some("@scope/pkg".to_string())
        );
        assert_eq!(types_package_target("@types/"), None);
        assert_eq!(types_package_target("node"), None);
        assert_eq!(types_package_target("bun-types"), None);
    }

    #[test]
    fn types_prefix_matches_scoped() {
        assert!(is_known_tooling_dependency("@types/node"));
        assert!(is_known_tooling_dependency("@types/react"));
        assert!(is_known_tooling_dependency("@types/express"));
    }

    #[test]
    fn exact_typescript_matches() {
        assert!(is_known_tooling_dependency("typescript"));
    }

    #[test]
    fn common_runtime_deps_not_tooling() {
        assert!(!is_known_tooling_dependency("react"));
        assert!(!is_known_tooling_dependency("react-dom"));
        assert!(!is_known_tooling_dependency("express"));
        assert!(!is_known_tooling_dependency("lodash"));
        assert!(!is_known_tooling_dependency("next"));
        assert!(!is_known_tooling_dependency("vue"));
        assert!(!is_known_tooling_dependency("axios"));
    }

    #[test]
    fn empty_string_not_tooling() {
        assert!(!is_known_tooling_dependency(""));
    }

    #[test]
    fn near_miss_not_tooling() {
        assert!(!is_known_tooling_dependency("type-fest"));
        assert!(!is_known_tooling_dependency("typestyle"));
        assert!(!is_known_tooling_dependency("prettier-bytes")); // not the exact "prettier"
    }

    #[test]
    fn catalogue_parses() {
        let cat = catalogue();
        assert!(!cat.prefixes.is_empty(), "catalogue must have prefixes");
        assert!(!cat.exact.is_empty(), "catalogue must have exact entries");
        assert!(cat.exact.contains("typescript"));
        assert!(cat.prefixes.iter().any(|p| p == "@types/"));
    }

    #[test]
    fn catalogue_has_no_empty_or_whitespace_prefixes() {
        for prefix in &catalogue().prefixes {
            assert!(
                !prefix.trim().is_empty(),
                "catalogue prefix must be non-empty / non-whitespace; got {prefix:?}"
            );
        }
    }

    #[test]
    fn catalogue_has_no_duplicate_entries() {
        let parsed: ToolingCatalogue = toml::from_str(CATALOGUE_TOML).unwrap();

        let mut seen_exact = FxHashSet::default();
        for entry in &parsed.exact {
            assert!(
                seen_exact.insert(entry.name.as_str()),
                "duplicate exact catalogue entry: {:?}",
                entry.name
            );
        }

        let mut seen_prefix = FxHashSet::default();
        for entry in &parsed.prefix {
            assert!(
                seen_prefix.insert(entry.pattern.as_str()),
                "duplicate prefix catalogue entry: {:?}",
                entry.pattern
            );
        }
    }

    #[test]
    fn catalogue_rejects_framework_plugin_exact_entries() {
        let parsed: ToolingCatalogue = toml::from_str(CATALOGUE_TOML).unwrap();
        for entry in &parsed.exact {
            let tail = entry
                .name
                .strip_prefix('@')
                .and_then(|rest| rest.split_once('/'))
                .map(|(_scope, tail)| tail);
            for bad in FRAMEWORK_PLUGIN_FAMILY_PREFIXES {
                assert!(
                    !entry.name.starts_with(bad) && !tail.is_some_and(|t| t.starts_with(bad)),
                    "exact catalogue entry {:?} is a framework plugin ({bad}); \
                     credit it in the relevant plugin's config parser instead of the catalogue",
                    entry.name,
                );
            }
            for bad in FRAMEWORK_PLUGIN_SCOPED_PREFIXES {
                assert!(
                    !entry.name.starts_with(bad),
                    "exact catalogue entry {:?} is a framework plugin ({bad}); \
                     credit it in the relevant plugin's config parser instead of the catalogue",
                    entry.name,
                );
            }
        }
    }
}
