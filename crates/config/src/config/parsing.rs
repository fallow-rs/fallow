use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rustc_hash::FxHashSet;
use serde::Deserialize;

use super::FallowConfig;

#[path = "parsing_extends.rs"]
pub(super) mod extends_entry;
#[cfg(test)]
use extends_entry::MAX_EXTENDS_ENTRIES;
#[cfg(test)]
use extends_entry::extract_extends;

pub use fallow_types::config_file_names::{
    CODE_CONFIG_FILE_NAMES, CONFIG_FILE_NAMES, STATIC_CONFIG_FILE_NAMES,
    UNRECOGNIZED_CONFIG_FILE_NAMES, config_file_name, is_code_config_file_name,
    is_code_config_path,
};

/// Supported config file names in priority order.
const CONFIG_NAMES: &[&str] = CONFIG_FILE_NAMES;

const MAX_EXTENDS_DEPTH: usize = 10;

/// Prefix for npm package specifiers in the `extends` field.
const NPM_PREFIX: &str = "npm:";

/// Prefix for HTTPS URL specifiers in the `extends` field.
const HTTPS_PREFIX: &str = "https://";

/// Prefix for HTTP URL specifiers (rejected with a clear error).
const HTTP_PREFIX: &str = "http://";

/// Default timeout for fetching remote configs via URL extends.
const DEFAULT_URL_TIMEOUT_SECS: u64 = 5;

/// A host that supplies the JSON value of a remote `extends` entry.
pub trait RemoteExtendsFetcher: Send + Sync + std::fmt::Debug {
    /// Fetch one HTTPS config within `timeout`. Reject redirects to other schemes.
    ///
    /// # Errors
    ///
    /// Return a diagnostic without URL credentials, queries, or fragments on failure.
    fn fetch(&self, url: &str, timeout: Duration) -> Result<serde_json::Value, String>;
}

/// Host-controlled trust policy and fetch limit for loading a fallow config.
///
/// The default refuses remote `extends` entries and gives each fetch the
/// default time limit.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ConfigLoadOptions {
    /// Permit `https://` entries in the config inheritance graph.
    pub allow_remote_extends: bool,
    /// The time limit of the fetch of one remote `extends` entry. The host
    /// reads it from `FALLOW_EXTENDS_TIMEOUT_SECS` with
    /// [`extends_timeout_from_env_value`].
    pub extends_timeout: Duration,
    /// The host transport. The resolver also requires [`Self::allow_remote_extends`].
    pub remote_fetcher: Option<Arc<dyn RemoteExtendsFetcher>>,
    /// Execution policy and evaluator for `fallow.config.{ts,mts,js,mjs}`.
    pub code_config: super::CodeConfigAccess,
    head_root: Option<PathBuf>,
}

impl ConfigLoadOptions {
    /// The options with the trust policy `allow_remote_extends` and the
    /// default time limit of a remote fetch.
    #[must_use]
    pub const fn new(allow_remote_extends: bool) -> Self {
        Self {
            allow_remote_extends,
            remote_fetcher: None,
            code_config: super::CodeConfigAccess::Unset,
            head_root: None,
            extends_timeout: Duration::from_secs(DEFAULT_URL_TIMEOUT_SECS),
        }
    }

    /// Set the execution policy and evaluator for code config files.
    #[must_use]
    pub fn with_code_config(mut self, access: super::CodeConfigAccess) -> Self {
        self.code_config = access;
        self
    }

    /// Reuse a head config for the matching package in a comparison checkout.
    #[must_use]
    pub fn with_head_root(mut self, root: &Path) -> Self {
        self.head_root = Some(root.to_owned());
        self
    }

    /// Set the transport without a change to the trust policy.
    #[must_use]
    pub fn with_remote_fetcher(mut self, fetcher: Arc<dyn RemoteExtendsFetcher>) -> Self {
        self.remote_fetcher = Some(fetcher);
        self
    }

    /// The options with `timeout` as the time limit of a remote fetch.
    #[must_use]
    pub const fn with_extends_timeout(mut self, timeout: Duration) -> Self {
        self.extends_timeout = timeout;
        self
    }
}

impl Default for ConfigLoadOptions {
    fn default() -> Self {
        Self::new(false)
    }
}

/// Detect config format from file extension.
pub(super) enum ConfigFormat {
    Toml,
    Json,
    Code,
}

impl ConfigFormat {
    pub(super) fn from_path(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some("json" | "jsonc") => Self::Json,
            Some("ts" | "mts" | "js" | "mjs") => Self::Code,
            _ => Self::Toml,
        }
    }
}

use super::merge::deep_merge_json;

pub(super) fn parse_config_to_value(path: &Path) -> Result<serde_json::Value, miette::Report> {
    parse_config_to_value_in(path, true)
}

/// [`parse_config_to_value`] for a file that is `inside` the project or
/// not. A parse error of a file outside the project names the position
/// only.
fn parse_config_to_value_in(
    path: &Path,
    inside: bool,
) -> Result<serde_json::Value, miette::Report> {
    parse_config_to_value_and_bytes_in(path, inside).map(|(value, _)| value)
}

/// Reads `path` once and returns both the parsed JSON value and the exact raw
/// bytes that were parsed.
fn parse_config_to_value_and_bytes_in(
    path: &Path,
    inside: bool,
) -> Result<(serde_json::Value, Vec<u8>), miette::Report> {
    // An `extends` target can be outside the project by design, so the read
    // has no root check. It still refuses devices and very large files, and
    // the parse errors below name a position but never quote the file.
    let bytes = fallow_io::read_guard::read_bytes_bounded(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .map_err(|e| miette::miette!("Failed to read config file: {e}"))?;
    let content = String::from_utf8(bytes.clone()).map_err(|e| {
        miette::miette!(
            "Failed to read config file {}: invalid UTF-8: {e}",
            path.display()
        )
    })?;
    let content = content.trim_start_matches('\u{FEFF}');
    let value = parse_config_str_to_value_in(path, content, inside)?;
    Ok((value, bytes))
}

fn parse_config_str_to_value_in(
    path: &Path,
    content: &str,
    inside: bool,
) -> Result<serde_json::Value, miette::Report> {
    match ConfigFormat::from_path(path) {
        ConfigFormat::Toml => {
            let toml_value: toml::Value = crate::toml_input::from_str(content).map_err(|e| {
                let reason = if inside {
                    crate::parse_error::describe_toml(&e, content)
                } else {
                    crate::parse_error::position_only(crate::parse_error::toml_position(
                        &e, content,
                    ))
                };
                miette::miette!("Failed to parse config file {}: {reason}", path.display())
            })?;
            // Reject non-finite TOML floats before converting to JSON:
            // `serde_json::to_value` silently turns `nan`, `inf`, and `-inf` into `null`.
            reject_non_finite_toml_floats(&toml_value, &mut Vec::new()).map_err(|reason| {
                let detail = if inside {
                    reason
                } else {
                    "non-finite float is not allowed".to_owned()
                };
                miette::miette!("Failed to parse config file {}: {detail}", path.display())
            })?;
            serde_json::to_value(toml_value).map_err(|e| {
                miette::miette!(
                    "Failed to convert TOML to JSON for {}: {}",
                    path.display(),
                    crate::parse_error::describe_json(&e)
                )
            })
        }
        ConfigFormat::Json => {
            let value: serde_json::Value = crate::jsonc::parse_to_value(content).map_err(|e| {
                let reason = if inside {
                    crate::parse_error::describe_jsonc(&e)
                } else {
                    crate::parse_error::position_only(Some(crate::parse_error::jsonc_position(&e)))
                };
                miette::miette!("Failed to parse config file {}: {reason}", path.display())
            })?;
            if value.is_null()
                && jsonc_parser::parse_to_value(content, &crate::jsonc::parse_options())
                    .ok()
                    .flatten()
                    .is_none()
            {
                return Err(miette::miette!(
                    "Config file {} is empty; `{{}}` is the smallest valid config",
                    path.display()
                ));
            }
            Ok(value)
        }
        ConfigFormat::Code => Err(miette::Report::new(super::CodeConfigError::untrusted(path))),
    }
}

fn reject_non_finite_toml_floats(
    value: &toml::Value,
    path: &mut Vec<String>,
) -> Result<(), String> {
    match value {
        toml::Value::Float(f) if !f.is_finite() => {
            let location = if path.is_empty() {
                "root".to_owned()
            } else {
                path.join(".")
            };
            Err(format!(
                "non-finite float `{f}` at `{location}` is not allowed"
            ))
        }
        toml::Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                path.push(format!("[{index}]"));
                reject_non_finite_toml_floats(item, path)?;
                path.pop();
            }
            Ok(())
        }
        toml::Value::Table(table) => {
            for (key, item) in table {
                path.push(key.clone());
                reject_non_finite_toml_floats(item, path)?;
                path.pop();
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// True when `dir` holds a `.git`, `.hg` or `.svn` entry. A link counts by
/// its own presence, not by its target.
fn is_repo_root(dir: &Path) -> bool {
    [".git", ".hg", ".svn"]
        .iter()
        .any(|marker| entry_present(&dir.join(marker)))
}

/// True when `path` names an entry, also a dangling link. The check reads
/// the entry itself and does not follow a link.
fn entry_present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// The directory that a discovered config file in `dir` must resolve in:
/// the nearest repository root at or above `dir`, else `dir` itself. A
/// repository root above `dir` at the home directory or above it holds
/// dotfiles, not the project, so it does not count.
fn discovery_base(dir: &Path) -> &Path {
    dir.ancestors()
        .find(|ancestor| is_repo_root(ancestor))
        .filter(|top| {
            *top == dir
                || dunce::canonicalize(top)
                    .is_ok_and(|top| !crate::project_read::is_home_or_above(&top))
        })
        .unwrap_or(dir)
}

/// Refuse a discovered config file that is a link which does not resolve
/// inside its [`discovery_base`], when git tracks the link or no git
/// checkout holds it. A local link that git does not track, such as a link
/// to a dotfiles config, stays allowed. The message names only the link,
/// and it is the same for a dangling link and a link to a file that exists.
fn check_discovered_config(dir: &Path, candidate: &Path) -> Result<(), String> {
    let is_link = candidate
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink());
    let base = discovery_base(dir);
    if !is_link
        || fallow_io::read_guard::is_inside_root(base, candidate)
        || super::outside_root::git_tracks(candidate) == Some(false)
    {
        return Ok(());
    }
    Err(format!(
        "refusing to load {}: it is a symbolic link that does not resolve to a file inside {}",
        candidate.display(),
        base.display()
    ))
}

fn resolve_confined(
    base_dir: &Path,
    resolved: &Path,
    context: &str,
    source_config: &Path,
) -> Result<PathBuf, miette::Report> {
    let canonical_base = dunce::canonicalize(base_dir)
        .map_err(|e| miette::miette!("Failed to resolve base dir {}: {}", base_dir.display(), e))?;
    let canonical_file = dunce::canonicalize(resolved).map_err(|e| {
        miette::miette!(
            "Config file not found: {} ({}, referenced from {}): {}",
            resolved.display(),
            context,
            source_config.display(),
            e
        )
    })?;
    if !canonical_file.starts_with(&canonical_base) {
        return Err(miette::miette!(
            "Path traversal detected: {} escapes package directory {} ({}, referenced from {})",
            resolved.display(),
            base_dir.display(),
            context,
            source_config.display()
        ));
    }
    Ok(canonical_file)
}

fn validate_npm_package_name(name: &str, source_config: &Path) -> Result<(), miette::Report> {
    if name.starts_with('@') && !name.contains('/') {
        return Err(miette::miette!(
            "Invalid scoped npm package name '{}': must be '@scope/name' (referenced from {})",
            name,
            source_config.display()
        ));
    }
    if name.split('/').any(|c| c == ".." || c == ".") {
        return Err(miette::miette!(
            "Invalid npm package name '{}': path traversal components not allowed (referenced from {})",
            name,
            source_config.display()
        ));
    }
    Ok(())
}

fn parse_npm_specifier(specifier: &str) -> (&str, Option<&str>) {
    if specifier.starts_with('@') {
        let mut slashes = 0;
        for (i, ch) in specifier.char_indices() {
            if ch == '/' {
                slashes += 1;
                if slashes == 2 {
                    return (&specifier[..i], Some(&specifier[i + 1..]));
                }
            }
        }
        (specifier, None)
    } else if let Some(slash) = specifier.find('/') {
        (&specifier[..slash], Some(&specifier[slash + 1..]))
    } else {
        (specifier, None)
    }
}

fn resolve_package_exports(pkg: &serde_json::Value, package_dir: &Path) -> Option<PathBuf> {
    let exports = pkg.get("exports")?;
    match exports {
        serde_json::Value::String(s) => Some(package_dir.join(s.as_str())),
        serde_json::Value::Object(map) => {
            let dot_export = map.get(".")?;
            match dot_export {
                serde_json::Value::String(s) => Some(package_dir.join(s.as_str())),
                serde_json::Value::Object(conditions) => {
                    for key in ["default", "node", "import", "require"] {
                        if let Some(serde_json::Value::String(s)) = conditions.get(key) {
                            return Some(package_dir.join(s.as_str()));
                        }
                    }
                    None
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn find_config_in_npm_package(
    config_dir: &Path,
    package_dir: &Path,
    source_config: &Path,
) -> Result<PathBuf, miette::Report> {
    let pkg_json_path = package_dir.join("package.json");
    if pkg_json_path.exists() {
        let scope = crate::project_scope_base(config_dir);
        let content = crate::PackageJson::read_source_in_scope(&scope, &pkg_json_path)
            .map_err(|e| miette::miette!("Failed to read {}: {}", pkg_json_path.display(), e))?;
        let pkg: serde_json::Value = serde_json::from_str(&content)
            .map_err(|e| miette::miette!("Failed to parse {}: {}", pkg_json_path.display(), e))?;
        if let Some(config_path) = resolve_package_exports(&pkg, package_dir)
            && config_path.exists()
        {
            return resolve_confined(
                package_dir,
                &config_path,
                "package.json exports",
                source_config,
            );
        }
        if let Some(main) = pkg.get("main").and_then(|v| v.as_str()) {
            let main_path = package_dir.join(main);
            if main_path.exists() {
                return resolve_confined(
                    package_dir,
                    &main_path,
                    "package.json main",
                    source_config,
                );
            }
        }
    }

    for config_name in CONFIG_NAMES {
        let config_path = package_dir.join(config_name);
        if config_path.exists() {
            return resolve_confined(
                package_dir,
                &config_path,
                "config name fallback",
                source_config,
            );
        }
    }

    Err(miette::miette!(
        "No fallow config found in npm package at {}. \
         Expected package.json with main/exports pointing to a config file, \
         or one of: {}",
        package_dir.display(),
        CONFIG_NAMES.join(", ")
    ))
}

fn resolve_npm_package(
    config_dir: &Path,
    specifier: &str,
    source_config: &Path,
) -> Result<PathBuf, miette::Report> {
    resolve_npm_package_in(config_dir, specifier, source_config, None)
}

fn resolve_npm_package_in(
    config_dir: &Path,
    specifier: &str,
    source_config: &Path,
    confined_root: Option<&Path>,
) -> Result<PathBuf, miette::Report> {
    let specifier = specifier.trim();
    if specifier.is_empty() {
        return Err(miette::miette!(
            "Empty npm specifier in extends (in {})",
            source_config.display()
        ));
    }

    let (package_name, subpath) = parse_npm_specifier(specifier);
    validate_npm_package_name(package_name, source_config)?;

    let mut dir = Some(config_dir);
    while let Some(d) = dir {
        if let Some(confined) = confined_root {
            let canonical_dir = dunce::canonicalize(d).unwrap_or_else(|_| d.to_path_buf());
            if !canonical_dir.starts_with(confined) {
                return Err(miette::miette!(
                    "Cannot migrate a config with an extends source outside the project"
                ));
            }
        }
        let candidate = d.join("node_modules").join(package_name);
        if candidate.is_dir() {
            if let Some(confined) = confined_root {
                let canonical_candidate = dunce::canonicalize(&candidate).map_err(|e| {
                    miette::miette!(
                        "Config file not found or unresolvable: {}: {}",
                        candidate.display(),
                        e
                    )
                })?;
                if !canonical_candidate.starts_with(confined) {
                    return Err(miette::miette!(
                        "Cannot migrate a config with an extends source outside the project"
                    ));
                }
            }
            return if let Some(sub) = subpath {
                let file = candidate.join(sub);
                if file.exists() {
                    resolve_confined(
                        &candidate,
                        &file,
                        &format!("subpath '{sub}'"),
                        source_config,
                    )
                } else {
                    Err(miette::miette!(
                        "File not found in npm package: {} (looked for '{}' in {}, referenced from {})",
                        file.display(),
                        sub,
                        candidate.display(),
                        source_config.display()
                    ))
                }
            } else {
                find_config_in_npm_package(config_dir, &candidate, source_config)
            };
        }
        dir = d.parent();
    }

    Err(miette::miette!(
        "npm package '{}' not found. \
         Searched for node_modules/{} in ancestor directories of {} (referenced from {}). \
         If this package should be available, install it and ensure it is listed in your project's dependencies",
        package_name,
        package_name,
        config_dir.display(),
        source_config.display()
    ))
}

/// Normalize a URL for config resource identity.
fn normalize_url_for_dedup(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();

    let rest = rest.split_once('#').map_or(rest, |(value, _)| value);
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let authority = normalize_url_authority(authority, &scheme);

    let tail = if tail == "/" {
        ""
    } else if tail.starts_with("/?") {
        &tail[1..]
    } else {
        tail
    };

    if tail.is_empty() {
        format!("{scheme}://{authority}")
    } else {
        format!("{scheme}://{authority}{tail}")
    }
}

/// Normalize only the case-insensitive parts of a URL authority and its default port.
fn normalize_url_authority(authority: &str, scheme: &str) -> String {
    let (userinfo, host_port) = authority
        .rsplit_once('@')
        .map_or((None, authority), |(userinfo, host_port)| {
            (Some(userinfo), host_port)
        });

    let (host, port) = if host_port.starts_with('[') {
        host_port.find("]:").map_or((host_port, None), |separator| {
            let (host, port) = host_port.split_at(separator + 1);
            (host, port.strip_prefix(':'))
        })
    } else {
        host_port
            .rsplit_once(':')
            .map_or((host_port, None), |(host, port)| (host, Some(port)))
    };

    let port = port.map(|value| {
        value
            .parse::<u16>()
            .map_or_else(|_| value.to_string(), |number| number.to_string())
    });
    let port =
        port.filter(|port| !matches!((scheme, port.as_str()), ("http", "80") | ("https", "443")));
    let host = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .and_then(|value| value.parse::<Ipv6Addr>().ok())
        .map_or_else(
            || host.to_ascii_lowercase(),
            |address| format!("[{address}]"),
        );

    match (userinfo, port.as_deref()) {
        (Some(userinfo), Some(port)) => format!("{userinfo}@{host}:{port}"),
        (Some(userinfo), None) => format!("{userinfo}@{host}"),
        (None, Some(port)) => format!("{host}:{port}"),
        (None, None) => host,
    }
}

/// Format a remote config location for diagnostics without exposing URL secrets.
#[must_use]
pub fn remote_config_display(location: &str) -> String {
    let Some((scheme, rest)) = location.split_once("://") else {
        return location.to_string();
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    let path = &tail[..path_end];

    format!("{scheme}://{authority}{path}")
}

fn starts_with_url_prefix(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
}

/// Parse a raw `FALLOW_EXTENDS_TIMEOUT_SECS` value into the time limit of a
/// remote fetch. An absent, zero or non-numeric value gives the default limit
/// of 5 seconds.
#[must_use]
pub fn extends_timeout_from_env_value(raw: Option<&str>) -> Duration {
    raw.and_then(|v| v.parse::<u64>().ok().filter(|&n| n > 0))
        .map_or(
            Duration::from_secs(DEFAULT_URL_TIMEOUT_SECS),
            Duration::from_secs,
        )
}

#[path = "extends_resolver.rs"]
mod extends_resolver;
use extends_resolver::{ConfigResourceId, ExtendsResolver, NoRemoteFetcher};
#[cfg(test)]
use extends_resolver::{resolve_extends, resolve_url_extends};

/// Check the effective rule names after inheritance. An override array in
/// the child replaces the entire array in the parent.
fn collect_unknown_rule_keys(merged: &serde_json::Value) -> Vec<super::rules::UnknownRuleKey> {
    use super::rules::find_unknown_rule_keys;

    let mut findings = Vec::new();

    if let Some(rules) = merged.get("rules") {
        findings.extend(find_unknown_rule_keys(rules, "rules"));
    }

    if let Some(overrides) = merged.get("overrides").and_then(|v| v.as_array()) {
        for (i, entry) in overrides.iter().enumerate() {
            if let Some(rules) = entry.get("rules") {
                let context = format!("overrides[{i}].rules");
                findings.extend(find_unknown_rule_keys(rules, &context));
            }
        }
    }

    findings
}

/// `MAJOR.MINOR.PATCH` as a comparable triple. Deliberately not a full semver
/// parser: the config field names a stable release, which has exactly three
/// numbers.
fn version_triple(value: &str) -> Option<(u64, u64, u64)> {
    let mut parts = value.split('.');
    let triple = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(triple)
}

/// True when the running binary has the fields of the `declared` release. A
/// release candidate such as `4.0.0-rc.1` has the config fields of `4.0.0`, so
/// the comparison ignores the prerelease and build parts of `running`.
fn binary_meets_floor(running: &str, declared: (u64, u64, u64)) -> bool {
    let core = running
        .split_once(['-', '+'])
        .map_or(running, |(core, _)| core);
    version_triple(core).is_none_or(|current| current >= declared)
}

/// Refuse a config written for a newer binary before `deny_unknown_fields`
/// reports the first field this build happens not to know. Without this a team
/// that commits a field introduced in a newer version breaks every runner still
/// on the old one with an error that names the field, so the reader's first
/// guess is a typo rather than version skew.
fn assert_binary_meets_minimum_version(
    path: &Path,
    merged: &serde_json::Value,
    outside: &super::outside_root::OutsideKeys,
) -> Result<(), miette::Report> {
    let Some(declared) = merged.get("minimumVersion") else {
        return Ok(());
    };
    let declared = declared.as_str().and_then(version_triple).ok_or_else(|| {
        if outside.covers("minimumVersion") {
            return miette::miette!(
                "{} in {}",
                outside.field_message("minimumVersion"),
                path.display()
            );
        }
        miette::miette!(
            "minimumVersion must be MAJOR.MINOR.PATCH in {}, found {declared}",
            path.display()
        )
    })?;

    let running = env!("CARGO_PKG_VERSION");
    if binary_meets_floor(running, declared) {
        return Ok(());
    }

    let (major, minor, patch) = declared;
    Err(miette::miette!(
        "{} requires fallow {major}.{minor}.{patch} or newer, running {running}. \
         Upgrade fallow, or remove minimumVersion and the fields that need it.",
        path.display()
    ))
}

#[path = "parsing_rule_names.rs"]
mod rule_names;

#[path = "parsing_removed_keys.rs"]
mod removed_keys;

/// Return the lower-precedence config names from [`CONFIG_NAMES`] that ALSO
/// exist in `dir`, given that `chosen_index` is the index of the first-match
/// (winning) name.
///
/// Only indices after `chosen_index` are scanned: a higher-precedence name
/// cannot coexist undetected, because it would have been the first match.
fn shadowed_config_names(dir: &Path, chosen_index: usize) -> Vec<&'static str> {
    CONFIG_NAMES
        .iter()
        .skip(chosen_index + 1)
        .filter(|name| entry_present(&dir.join(name)))
        .copied()
        .collect()
}

/// A captured coexistence warning: `(chosen file name, shadowed file names)`.
/// Test-only; populated by `warn_on_coexisting_configs` under capture.
#[cfg(test)]
type CoexistWarning = (String, Vec<String>);

thread_local! {
    /// Per-thread capture of coexisting-config warnings, for the wiring
    /// regression test in this module. Mirrors [`UNKNOWN_RULE_CAPTURE`]: each
    /// test installs a fresh capture via
    /// [`capture_coexisting_config_warnings`], runs `find_and_load`, and reads
    /// back the `(chosen, shadowed)` pairs. Thread-local so parallel test
    /// execution does not race; bypassed entirely in production code.
    #[cfg(test)]
    static COEXIST_CAPTURE: std::cell::RefCell<Option<Vec<CoexistWarning>>> =
        const { std::cell::RefCell::new(None) };
}

/// Install a thread-local capture buffer and run `body`. Returns every
/// `(chosen, shadowed)` pair emitted by `warn_on_coexisting_configs` within
/// `body`'s call tree on the current thread, in order. Test-only.
#[cfg(test)]
fn capture_coexisting_config_warnings<F: FnOnce() -> R, R>(body: F) -> (R, Vec<CoexistWarning>) {
    COEXIST_CAPTURE.with(|cell| {
        *cell.borrow_mut() = Some(Vec::new());
    });
    let result = body();
    let findings = COEXIST_CAPTURE.with(|cell| cell.borrow_mut().take().unwrap_or_default());
    (result, findings)
}

/// Warn once per config file about each key under `workspaces` that fallow
/// does not know. An error would break configs that carry a stray key today.
fn warn_on_unknown_workspace_keys(
    config_path: &Path,
    workspaces: Option<&crate::WorkspaceConfig>,
    outside: &super::outside_root::OutsideKeys,
) {
    use std::sync::{Mutex, OnceLock};

    static WARNED: OnceLock<Mutex<FxHashSet<String>>> = OnceLock::new();
    let Some(workspaces) = workspaces else {
        return;
    };
    let warned = WARNED.get_or_init(|| Mutex::new(FxHashSet::default()));
    for key in workspaces.unknown_keys.keys() {
        if outside.covers(&format!("workspaces.{key}")) {
            let dedupe_key = format!("{}::outside", config_path.display());
            if warned.lock().is_ok_and(|mut set| set.insert(dedupe_key)) {
                tracing::warn!(
                    "unknown key under 'workspaces' in a config file outside the project ({}); \
                     fallow ignores it. The text of a file outside the project is not shown.",
                    outside.file_list(),
                );
            }
            continue;
        }
        let dedupe_key = format!("{}::{key}", config_path.display());
        if let Ok(mut set) = warned.lock()
            && !set.insert(dedupe_key)
        {
            continue;
        }
        tracing::warn!(
            "unknown key 'workspaces.{key}' in {}; fallow ignores it. The known keys are \
             'patterns', 'changedSince' and 'settings'.",
            config_path.display(),
        );
    }
}

/// Emit a `tracing::warn!` when `find_and_load` picked `chosen_path` while one
/// or more lower-precedence config files (`shadowed`) coexist in the same
/// directory. Silent precedence is the worst class of config bug: the user
/// sees correct-looking output produced from the wrong source (#458).
///
/// `chosen_path` is the absolute candidate path of the winning config;
/// `shadowed` are the bare names of the lower-precedence files that also exist.
///
/// Deduplicates within the process keyed on the canonical directory, because
/// `find_and_load` runs multiple times per analysis (combined mode loads config
/// for check + duplication + health); without the dedupe the same directory would
/// warn 3+ times per run. Two different directories with coexisting configs
/// warn independently.
fn warn_on_coexisting_configs(chosen_path: &Path, shadowed: &[&str]) {
    use std::sync::{Mutex, OnceLock};

    if shadowed.is_empty() {
        return;
    }

    let chosen_name = chosen_path.file_name().map_or_else(
        || chosen_path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let dir = chosen_path.parent().unwrap_or(chosen_path);

    #[cfg(test)]
    COEXIST_CAPTURE.with(|cell| {
        if let Some(buf) = cell.borrow_mut().as_mut() {
            buf.push((
                chosen_name.clone(),
                shadowed.iter().map(|s| (*s).to_owned()).collect(),
            ));
        }
    });

    static WARNED: OnceLock<Mutex<FxHashSet<String>>> = OnceLock::new();
    let warned = WARNED.get_or_init(|| Mutex::new(FxHashSet::default()));
    let dedupe_key = std::fs::canonicalize(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .display()
        .to_string();
    if let Ok(mut set) = warned.lock()
        && !set.insert(dedupe_key)
    {
        return;
    }

    tracing::warn!(
        "multiple fallow config files in {dir}: loaded '{chosen}', ignoring '{shadowed}'. \
         fallow uses the first match in precedence order \
         (.fallowrc.json > .fallowrc.jsonc > fallow.toml > .fallow.toml > fallow.config.ts > fallow.config.mts > fallow.config.js > fallow.config.mjs); \
         remove the unused file(s) to silence this warning.",
        dir = dir.display(),
        chosen = chosen_name,
        shadowed = shadowed.join(", "),
    );
}

const OLD_DUPLICATION_KEYS: [(&str, &str); 4] = [
    ("", "duplicates"),
    ("/audit", "dupes"),
    ("/production", "dupes"),
    ("/baselines", "dupes"),
];

/// Result of discovering and loading a config file with its full error report.
pub type DiscoverLoadResult =
    Result<Option<(FallowConfig, PathBuf)>, (Option<PathBuf>, miette::Report)>;

impl FallowConfig {
    /// Load config from a fallow config file (TOML or JSON/JSONC).
    ///
    /// The format is detected from the file extension:
    /// - `.toml` → TOML
    /// - `.json` → JSON (with JSONC comment stripping)
    ///
    /// Supports `extends` for config inheritance. Extended configs are loaded
    /// and deep-merged before this config's values are applied.
    ///
    /// User-supplied glob patterns (`entry`, `ignorePatterns`,
    /// `dynamicallyLoaded`, `duplication.ignore`, `similarCode.ignore`, `mutation.include`,
    /// `mutation.ignore`, `health.ignore`, `health.thresholdOverrides[].files`, `boundaries.zones[].patterns`, `overrides[].files`,
    /// `ignoreExports[].file`, `ignoreCatalogReferences[].consumer`) are
    /// validated against absolute paths, `..` traversal segments, and invalid
    /// glob syntax. Loading fails loud on any rejection so silent no-match
    /// configs surface to the user. See issue #463.
    ///
    /// # Errors
    ///
    /// Returns an error when the config file cannot be read, merged, or
    /// deserialized, or when any user-supplied glob pattern is rejected.
    pub fn load(path: &Path) -> Result<Self, miette::Report> {
        Self::load_with_options(path, ConfigLoadOptions::default())
    }

    /// Load config with a host-controlled inheritance trust policy.
    ///
    /// Remote `https://` entries require [`ConfigLoadOptions::allow_remote_extends`]
    /// and a [`RemoteExtendsFetcher`]. Local and `npm:` entries need neither.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::load`], plus a trust-policy error
    /// for a remote entry without permission or a fetcher.
    pub fn load_with_options(
        path: &Path,
        options: ConfigLoadOptions,
    ) -> Result<Self, miette::Report> {
        Self::load_for_root(path, path.parent().unwrap_or(path), options)
    }

    /// Load the merged file for an analysis rooted at `root`.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::load_with_options`].
    pub fn load_for_root(
        path: &Path,
        root: &Path,
        options: ConfigLoadOptions,
    ) -> Result<Self, miette::Report> {
        let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_owned());
        let source_root = options.head_root.as_deref().unwrap_or(&root);
        let policy_base = super::config_path_base(source_root, path);
        let base = super::path_base::checkout_base(&root, source_root, &policy_base);
        let source_root = source_root.to_path_buf();
        let mut resolver = ExtendsResolver::new(options);
        resolver.project_root = Some(source_root);
        let mut merged = resolver.resolve_local(path, 0)?;
        let production_sources = std::mem::take(&mut resolver.production_sources);
        let mut code_state = resolver.code_state.take();
        if let Some(state) = &mut code_state {
            let mut extends_files: Vec<super::CodeExtendsSnapshot> = resolver
                .local_extends_snapshots
                .into_iter()
                .filter(|entry| entry.path.as_path() != state.config_path.as_path())
                .collect();
            extends_files.sort_by(|a, b| a.path.cmp(&b.path));
            extends_files.dedup_by(|a, b| a.path == b.path);
            state.extends_files = extends_files;
        }
        if base == root {
            super::path_base::normalize_anchors(&mut merged);
            let mut config =
                Self::from_merged(path, &merged, &resolver.local_values, production_sources)?;
            config.code = code_state;
            config.validate_code_custom_rules()?;
            return Ok(config);
        }
        // Validate the authored document first. Projection must not hide a
        // malformed glob or an unknown key in a rule outside this package.
        let mut authored = merged.clone();
        super::path_base::normalize_anchors(&mut authored);
        let original =
            Self::from_merged(path, &authored, &resolver.local_values, production_sources)?;
        let paths = super::path_base::project(
            &mut merged,
            base,
            &root,
            &policy_base,
            &original.outside_keys,
        );
        let mut config = Self::deserialize(&merged)
            .map_err(|_| miette::miette!("Invalid config after resolving project paths"))?;
        config.outside_keys = original.outside_keys;
        config.type_aware.require_explicit = original.type_aware.require_explicit;
        config.production_sources = original.production_sources;
        config.code = code_state;
        config.set_paths(paths);
        config.check_merged_values()?;
        config.validate_code_custom_rules()?;
        Ok(config)
    }

    fn validate_code_custom_rules(&self) -> miette::Result<()> {
        let Some(code) = &self.code else {
            return Ok(());
        };
        if code.manifest.rules.is_empty() {
            return Ok(());
        }
        let inline_pack_names: Vec<&str> = self
            .rule_packs
            .iter()
            .filter_map(|entry| match entry {
                crate::rule_pack::RulePackRef::Inline(def) => Some(def.name.as_str()),
                crate::rule_pack::RulePackRef::Path(_) => None,
            })
            .collect();
        super::validate_code_custom_rules(
            &code.config_path,
            &code.manifest.rules,
            &inline_pack_names,
        )
        .map_err(|err| miette::Report::new(*err))
    }

    /// The local files that a load of the config file at `path` reads.
    ///
    /// The list holds `path` and each local or `npm:` `extends` target, as
    /// canonical paths in the order that the load reads them. It leaves out
    /// remote `https://` targets and does not fetch them. The walk stops at
    /// the first entry that does not resolve, so a broken chain gives the
    /// files up to that entry.
    ///
    /// A host that keeps a loaded config across runs compares these files to
    /// know when to load the config again.
    #[must_use]
    pub fn local_source_files(path: &Path) -> Vec<PathBuf> {
        if matches!(ConfigFormat::from_path(path), ConfigFormat::Code) {
            return dunce::canonicalize(path)
                .map(|p| vec![p])
                .unwrap_or_default();
        }
        let options = ConfigLoadOptions::new(true).with_remote_fetcher(Arc::new(NoRemoteFetcher));
        let mut resolver = ExtendsResolver::new(options);
        let _ = resolver.resolve_local(path, 0);
        resolver.local_files
    }

    /// The config sources of the file at `path` in merge order, or `None`
    /// when the extends chain does not resolve. A later entry overrides an
    /// earlier one. A remote `https://` source is `None` and is not fetched.
    pub(super) fn merge_order(path: &Path) -> Option<Vec<Option<PathBuf>>> {
        if matches!(ConfigFormat::from_path(path), ConfigFormat::Code) {
            return None;
        }
        let options = ConfigLoadOptions::new(true).with_remote_fetcher(Arc::new(NoRemoteFetcher));
        let mut resolver = ExtendsResolver::new(options).recording_merge_order();
        resolver.resolve_local(path, 0).ok()?;
        let sources = resolver
            .merge_order
            .0
            .into_iter()
            .map(|source| match source {
                ConfigResourceId::Local(path) => Some(path),
                ConfigResourceId::Remote(_) => None,
            });
        Some(sources.collect())
    }

    fn from_merged(
        path: &Path,
        merged: &serde_json::Value,
        local_values: &[super::outside_root::LocalValue],
        production_sources: super::ProductionSources,
    ) -> Result<Self, miette::Report> {
        let outside_keys = super::outside_root::OutsideKeys::from_values(local_values);
        assert_binary_meets_minimum_version(path, merged, &outside_keys)?;
        removed_keys::check(path, merged, local_values)?;
        rule_names::check(path, merged, local_values)?;

        let require_explicit = merged.pointer("/typeAware/require").is_some();
        let mut config: Self = super::tracked_deserializer::deserialize_with_path(merged).map_err(
            |(key_path, e)| {
                if super::outside_root::has_outside(local_values) {
                    return super::outside_root::merged_error(path, local_values);
                }
                let reason = crate::parse_error::describe_json(&e);
                let hint = unknown_field_hint(path, &reason);
                let detail = format_tracked_error(key_path.as_deref(), reason);
                miette::miette!("{detail} in {}{hint}", path.display())
            },
        )?;
        config.outside_keys = outside_keys;
        config.type_aware.require_explicit = require_explicit;
        config.production_sources = production_sources;
        warn_on_unknown_workspace_keys(path, config.workspaces.as_ref(), &config.outside_keys);
        config.check_merged_values()?;
        Ok(config)
    }

    /// The checks of the merged config that serde cannot express. A message
    /// for a value that can come from a config file outside the project
    /// names the key and that file only, see
    /// [`super::outside_root::OutsideKeys`].
    fn check_merged_values(&self) -> Result<(), miette::Report> {
        let config = self;
        let invalid = |errors: Vec<String>| {
            let joined = errors
                .into_iter()
                .map(|error| config.outside_keys.redact(error))
                .collect::<Vec<_>>()
                .join("\n  - ");
            miette::miette!("invalid config:\n  - {}", joined)
        };
        config
            .validate_user_globs()
            .map_err(|errors| invalid(errors.iter().map(ToString::to_string).collect()))?;
        if !config.security.request_receivers_are_valid() {
            return Err(invalid(vec![
                "security.requestReceivers entries must be non-empty strings".to_owned(),
            ]));
        }
        let mut health_errors = config.health.threshold_override_errors();
        health_errors.extend(config.health.change_coupling.errors());
        health_errors.extend(config.health.shallow_directories.errors());
        let tailwind_count = config.health.tailwind_ignore_patterns.len();
        if tailwind_count > super::config_regex::MAX_CONFIG_REGEX_LIST {
            health_errors.push(format!(
                "health.tailwindIgnorePatterns lists {tailwind_count} patterns; the limit is {}",
                super::config_regex::MAX_CONFIG_REGEX_LIST
            ));
        }
        for (index, pattern) in config.health.tailwind_ignore_patterns.iter().enumerate() {
            if let Err(error) = crate::compile_config_regex(pattern) {
                health_errors.push(format!(
                    "health.tailwindIgnorePatterns[{index}] {}",
                    crate::config_regex_error_reason(&error)
                ));
            }
        }
        health_errors.extend(config.circular_dependencies.allow_errors());
        health_errors.extend(config.low_signal_tests.category_errors());
        health_errors.extend(config.banned_dependencies.validate_entries());
        health_errors.extend(config.audit.approved_dependency_errors());
        if !health_errors.is_empty() {
            return Err(invalid(health_errors));
        }
        if let Some(pattern) = &config.unused_component_props.ignore_pattern
            && let Err(e) = crate::compile_config_regex(pattern)
        {
            return Err(invalid(vec![format!(
                "unusedComponentProps.ignorePattern {}",
                crate::config_regex_error_reason(&e)
            )]));
        }
        Ok(())
    }

    /// Validate all user-supplied glob patterns and directory paths in this config.
    ///
    /// Accumulates errors from every glob- or path-bearing field so the user
    /// sees ALL offending values in one run rather than fixing them one at a
    /// time.
    ///
    /// Covered filesystem glob fields: `entry`, `ignorePatterns`, `ignoreFindings`,
    /// `dynamicallyLoaded`, `duplication.ignore`, `similarCode.ignore`, `mutation.include`,
    /// `mutation.ignore`, `health.ignore`, `health.thresholdOverrides[].files`, `overrides[].files`, `ignoreExports[].file`,
    /// `ignoreCatalogReferences[].consumer`, `boundaries.zones[].patterns`,
    /// `boundaries.coverage.allowUnmatched`,
    /// plus every glob-bearing field on inline `framework[]` plugin
    /// definitions (entry points, always-used, config patterns, used-exports
    /// patterns, and `fileExists` detection patterns; the last reaches
    /// `glob::glob` on disk so a `..` segment there is a real path traversal).
    ///
    /// Covered specifier glob fields: `ignoreUnresolvedImports`. These match
    /// raw import strings, so parent-relative specifiers like `../generated/**`
    /// are valid and only glob syntax is checked.
    ///
    /// Covered directory-path fields: `boundaries.zones[].root` and
    /// `boundaries.zones[].autoDiscover`. These are literal paths (not
    /// globs), so only the absolute-path + traversal checks apply.
    ///
    /// # Errors
    ///
    /// Returns a non-empty `Vec` of
    /// [`glob_validation::GlobValidationError`](super::glob_validation::GlobValidationError)
    /// when any field contains a rejected value.
    pub fn validate_user_globs(
        &self,
    ) -> Result<(), Vec<super::glob_validation::GlobValidationError>> {
        let mut errors = Vec::new();

        self.validate_top_level_globs(&mut errors);
        self.validate_ignore_rule_globs(&mut errors);
        self.validate_boundary_globs(&mut errors);
        self.validate_workspace_baseline_keys(&mut errors);

        for plugin in &self.framework {
            if let Err(mut plugin_errors) = plugin.validate_user_globs() {
                errors.append(&mut plugin_errors);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Validate the top-level filesystem and specifier glob fields plus the
    /// per-override and threshold-override file globs.
    fn validate_top_level_globs(
        &self,
        errors: &mut Vec<super::glob_validation::GlobValidationError>,
    ) {
        use super::glob_validation::{
            validate_user_dependency_globs, validate_user_finding_ignore_globs,
            validate_user_glob_set, validate_user_globs, validate_user_ignore_pattern_globs,
            validate_user_ignore_workspace_globs, validate_user_specifier_globs,
        };

        validate_user_globs(&self.entry, "entry", errors);
        validate_user_globs(&self.support_entry, "supportEntry", errors);
        validate_user_globs(
            &self.type_aware.api_entry_points,
            "typeAware.apiEntryPoints",
            errors,
        );
        if let Some(workspaces) = &self.workspaces {
            super::workspace_settings::validate_settings_globs(&workspaces.settings, errors);
        }
        validate_user_ignore_pattern_globs(&self.ignore_patterns, "ignorePatterns", errors);
        validate_user_ignore_workspace_globs(&self.ignore_workspaces, "ignoreWorkspaces", errors);
        validate_user_finding_ignore_globs(&self.ignore_findings, "ignoreFindings", errors);
        validate_user_globs(&self.dynamically_loaded, "dynamicallyLoaded", errors);
        for consumer in &self.contract_consumers {
            validate_user_finding_ignore_globs(
                &consumer.clients,
                "contractConsumers[].clients",
                errors,
            );
            validate_user_globs(&consumer.handlers, "contractConsumers[].handlers", errors);
        }
        super::glob_validation::validate_user_plain_globs(
            self.production.ignore(),
            "production.ignore",
            errors,
        );
        validate_user_dependency_globs(&self.ignore_dependencies, "ignoreDependencies", errors);
        validate_user_dependency_globs(&self.ignore_binaries, "ignoreBinaries", errors);
        validate_user_specifier_globs(
            &self.ignore_unresolved_imports,
            "ignoreUnresolvedImports",
            errors,
        );
        validate_user_globs(&self.duplication.ignore, "duplication.ignore", errors);
        validate_user_globs(
            &self.duplication.tests.patterns,
            "duplication.tests.patterns",
            errors,
        );
        validate_user_globs(&self.similar_code.ignore, "similarCode.ignore", errors);
        validate_user_glob_set(&self.mutation.include, "mutation.include", errors);
        validate_user_glob_set(&self.mutation.ignore, "mutation.ignore", errors);
        validate_user_globs(&self.health.ignore, "health.ignore", errors);
        validate_user_globs(
            &self.health.shallow_directories.ignore,
            "health.shallowDirectories.ignore",
            errors,
        );
        for override_entry in &self.health.threshold_overrides {
            validate_user_globs(
                &override_entry.files,
                "health.thresholdOverrides[].files",
                errors,
            );
        }
        for override_entry in &self.overrides {
            validate_user_globs(&override_entry.files, "overrides[].files", errors);
        }
    }

    /// Validate the `ignoreExports`, `ignoreCatalogReferences`, and `lowSignalTests.keep` globs.
    fn validate_ignore_rule_globs(
        &self,
        errors: &mut Vec<super::glob_validation::GlobValidationError>,
    ) {
        self.validate_ignore_and_test_globs(errors);
    }

    /// Validate the `boundaries.zones[]` patterns/roots/autoDiscover and the
    /// coverage `allowUnmatched` globs.
    fn validate_boundary_globs(
        &self,
        errors: &mut Vec<super::glob_validation::GlobValidationError>,
    ) {
        use super::glob_validation::{
            validate_user_globs, validate_user_path, validate_user_paths,
        };

        for zone in &self.boundaries.zones {
            validate_user_globs(&zone.patterns, "boundaries.zones[].patterns", errors);
            validate_user_globs(&zone.public_files, "boundaries.zones[].publicFiles", errors);
            if let Some(root) = &zone.root
                && let Err(e) = validate_user_path(root, "boundaries.zones[].root")
            {
                errors.push(e);
            }
            validate_user_paths(
                &zone.auto_discover,
                "boundaries.zones[].autoDiscover",
                errors,
            );
        }
        validate_user_globs(
            &self.boundaries.coverage.allow_unmatched,
            "boundaries.coverage.allowUnmatched",
            errors,
        );
    }

    /// Validate the shape of the `workspaces.changedSince` keys. Whether a
    /// key names a discovered workspace is known only after discovery, so the
    /// engine checks that when a run reads the map.
    fn validate_workspace_baseline_keys(
        &self,
        errors: &mut Vec<super::glob_validation::GlobValidationError>,
    ) {
        let Some(workspaces) = &self.workspaces else {
            return;
        };
        for key in workspaces.changed_since.keys() {
            // An authored key must name a child. A projected key can name
            // this root itself, which the change scope reports as unavailable.
            if key == "." && self.paths.config_root.is_some() {
                continue;
            }
            if let Err(e) =
                super::glob_validation::validate_workspace_root_key(key, "workspaces.changedSince")
            {
                errors.push(e);
            }
        }
    }

    /// Find the config file path without loading it, surfacing refused config
    /// symlinks as errors instead of treating them as absent.
    ///
    /// Without a repository marker (`.git`, `.hg`, `.svn`), a discovered code
    /// config is accepted only in `start` itself, never from an ancestor
    /// directory.
    ///
    /// # Errors
    ///
    /// Returns an error if a discovered config entry is a refused symlink.
    pub fn try_find_config_path(start: &Path) -> Result<Option<PathBuf>, String> {
        Self::try_find_config_path_with_trust(start, super::CodeConfigTrust::Allow)
    }

    /// Find the config file path using the given [`super::CodeConfigTrust`]
    /// discovery rules.
    ///
    /// When `trust` is [`super::CodeConfigTrust::Unset`], discovered code
    /// configs are skipped so parent discovery can still find a static config
    /// in 4.x. Without a repository marker, code configs are accepted only in
    /// `start` itself.
    ///
    /// # Errors
    ///
    /// Returns an error if a discovered config entry is a refused symlink.
    pub fn try_find_config_path_with_trust(
        start: &Path,
        trust: super::CodeConfigTrust,
    ) -> Result<Option<PathBuf>, String> {
        let has_repo_marker = start.ancestors().any(is_repo_root);
        let mut dir = start;
        loop {
            for name in CONFIG_NAMES {
                if is_code_config_file_name(name)
                    && (trust == super::CodeConfigTrust::Unset
                        || (dir != start && !has_repo_marker))
                {
                    continue;
                }
                let candidate = dir.join(name);
                if entry_present(&candidate) {
                    check_discovered_config(dir, &candidate)?;
                    return Ok(Some(candidate));
                }
            }
            if is_repo_root(dir) {
                break;
            }
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent;
        }
        Ok(None)
    }

    /// Find the config file path without loading it.
    /// Searches the same locations as `find_and_load`.
    ///
    /// A config link that `find_and_load` refuses gives `None`, and the
    /// search stops there, as the load stops there with an error.
    #[must_use]
    pub fn find_config_path(start: &Path) -> Option<PathBuf> {
        Self::try_find_config_path(start).ok().flatten()
    }

    /// Find and load config, searching from `start` up to the project root.
    ///
    /// # Errors
    ///
    /// Returns an error if a config file is found but cannot be read or parsed.
    pub fn find_and_load(start: &Path) -> Result<Option<(Self, PathBuf)>, String> {
        Self::find_and_load_with_options(start, ConfigLoadOptions::default())
    }

    /// Find and load config with a host-controlled inheritance trust policy.
    ///
    /// # Errors
    ///
    /// Returns an error if a config file is found but cannot be read, parsed,
    /// or is not permitted by `options`.
    pub fn find_and_load_with_options(
        start: &Path,
        options: ConfigLoadOptions,
    ) -> Result<Option<(Self, PathBuf)>, String> {
        Self::find_and_load_report(start, options).map_err(|(candidate, err)| {
            let msg = err.to_string();
            match candidate {
                Some(path) if !msg.contains(&path.display().to_string()) => {
                    format!("Failed to parse {}: {msg}", path.display())
                }
                _ => msg,
            }
        })
    }

    /// Find and load config, preserving the full [`miette::Report`] (including
    /// typed [`super::CodeConfigError`] diagnostics) and the discovered path on failure.
    ///
    /// # Errors
    ///
    /// Returns `(Some(path), report)` when a discovered config file failed to
    /// load, or `(None, report)` when a discovered symlink was refused.
    pub fn find_and_load_report(start: &Path, options: ConfigLoadOptions) -> DiscoverLoadResult {
        let trust = options.code_config.trust();
        let has_repo_marker = start.ancestors().any(is_repo_root);
        let mut dir = start;
        loop {
            for (idx, name) in CONFIG_NAMES.iter().enumerate() {
                if is_code_config_file_name(name)
                    && (trust == super::CodeConfigTrust::Unset
                        || (dir != start && !has_repo_marker))
                {
                    continue;
                }
                let candidate = dir.join(name);
                if entry_present(&candidate) {
                    check_discovered_config(dir, &candidate)
                        .map_err(|msg| (Some(candidate.clone()), miette::miette!("{msg}")))?;
                    warn_on_coexisting_configs(&candidate, &shadowed_config_names(dir, idx));
                    return match Self::load_for_root(&candidate, start, options) {
                        Ok(config) => Ok(Some((config, candidate))),
                        Err(err) => Err((Some(candidate), err)),
                    };
                }
            }
            if is_repo_root(dir) {
                break;
            }
            dir = match dir.parent() {
                Some(parent) => parent,
                None => break,
            };
        }
        Ok(None)
    }

    /// Validate boundary zone references and zone-root-prefix conflicts AFTER
    /// preset and auto-discover expansion.
    ///
    /// Runs the same expand sequence as [`FallowConfig::resolve`] (preset
    /// expansion gated on tsconfig `rootDir`, then `expand_auto_discover`)
    /// before invoking
    /// [`BoundaryConfig::validate_zone_references`](super::boundaries::BoundaryConfig::validate_zone_references)
    /// and
    /// [`BoundaryConfig::validate_root_prefixes`](super::boundaries::BoundaryConfig::validate_root_prefixes),
    /// so Bulletproof-style presets whose authored rule references logical
    /// groups (`features`) still load cleanly.
    ///
    /// Call sites (the config validation of `fallow_engine::resolved_run`,
    /// `core::lib::config_for_project` for LSP and programmatic embedders)
    /// surface every collected error in a single rendered diagnostic, then
    /// exit with code 2. A failure that only emits `tracing::error!` and
    /// continues produces a flood of false-positive boundary violations at
    /// analysis time (#468).
    ///
    /// `root` is the project root used by `expand_auto_discover` to scan for
    /// child directories. Caller is responsible for passing the same root it
    /// later hands to `resolve()`.
    ///
    /// # Errors
    ///
    /// Returns a non-empty `Vec<ZoneValidationError>` aggregating every
    /// offending zone reference and redundant-root-prefix pattern; the empty
    /// case becomes `Ok(())`.
    pub fn validate_resolved_boundaries(
        &self,
        root: &Path,
    ) -> Result<(), Vec<super::boundaries::ZoneValidationError>> {
        self.validate_snapshot_boundaries(root, super::AnalysisSnapshot::Current)
    }

    /// [`Self::validate_resolved_boundaries`] for the given revision. The base
    /// revision of `audit --base` does not need the module folder of the
    /// `deep-modules` preset, because the change under audit can add it. A
    /// rule of the base revision can also name a zone that only the change
    /// adds, for example a new folder below an `autoDiscover` path. The head
    /// run validates those names.
    ///
    /// # Errors
    ///
    /// Returns each error as [`Self::validate_resolved_boundaries`] does.
    pub fn validate_snapshot_boundaries(
        &self,
        root: &Path,
        snapshot: super::AnalysisSnapshot,
    ) -> Result<(), Vec<super::boundaries::ZoneValidationError>> {
        use super::boundaries::ZoneValidationError;

        let mut errors = self.boundaries.validate_preset(root);
        if snapshot.is_base() {
            errors
                .retain(|error| !matches!(error, ZoneValidationError::PresetModuleRootMissing(_)));
        }
        let mut boundaries = self.boundaries.clone();
        super::boundaries::expand_boundary_preset(&mut boundaries, root);
        let _logical_groups = boundaries.expand_auto_discover(root);

        if !snapshot.is_base() {
            errors.extend(
                boundaries
                    .validate_zone_references()
                    .into_iter()
                    .map(ZoneValidationError::UnknownZoneReference),
            );
        }
        errors.extend(
            boundaries
                .validate_root_prefixes()
                .into_iter()
                .map(ZoneValidationError::RedundantRootPrefix),
        );
        errors.extend(
            boundaries
                .validate_call_rules()
                .into_iter()
                .map(ZoneValidationError::InvalidForbiddenCallee),
        );

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// A fix for an unknown-field error: the fix for a known cause, else the
/// valid key that is closest to the unknown key.
pub(super) fn unknown_field_hint(path: &Path, reason: &str) -> String {
    const UNKNOWN_FIELD: &str = "unknown field `";
    let Some((_, rest)) = reason.split_once(UNKNOWN_FIELD) else {
        return String::new();
    };
    // Unknown fields on overrides/ignoreExports entries are usually inline
    // annotations; point at JSONC comments as the fix.
    if matches!(ConfigFormat::from_path(path), ConfigFormat::Json)
        && (reason.contains("expected `files` or `rules`")
            || reason.contains("expected `file` or `exports`"))
    {
        return " (annotations belong in a // comment; .fallowrc.json accepts JSONC)".to_owned();
    }
    // `duplication` and `typeAware` have an `enabled` key, `boundaries` has not.
    if reason.contains("unknown field `enabled`") && reason.contains("`presetPublicFiles`") {
        return " (boundaries has no `enabled` key; remove the `boundaries` section to turn the checks off)".to_owned();
    }
    let Some((unknown, rest)) = rest.split_once('`') else {
        return String::new();
    };
    let Some((_, expected)) = rest.split_once(", expected ") else {
        return String::new();
    };
    // The valid keys are the odd parts of "one of `a`, `b`" or "`a` or `b`".
    let mut known = expected.split('`').skip(1).step_by(2);
    // `closest_match` ignores case, so it rejects a key that differs in
    // case only, such as `mintokens` for `minTokens`.
    known
        .clone()
        .find(|known| known.eq_ignore_ascii_case(unknown))
        .or_else(|| crate::levenshtein::closest_match(unknown, &mut known))
        .map(|known| format!(" (did you mean `{known}`?)"))
        .unwrap_or_default()
}

fn reason_starts_with_key(reason: &str, key: &str) -> bool {
    reason
        .strip_prefix(key)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|ch| ch == ':' || ch.is_whitespace())
}

fn format_tracked_error(key_path: Option<&str>, reason: String) -> String {
    match (key_path, reason.strip_prefix('.')) {
        (Some(outer), Some(nested)) => format!("{outer}.{nested}"),
        (None, Some(nested)) => nested.to_owned(),
        (Some(key), None) if !reason_starts_with_key(&reason, key) => format!("{key}: {reason}"),
        (_, None) => reason,
    }
}

#[path = "parsing_migration.rs"]
mod migration;

#[cfg(test)]
#[path = "parsing_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "parsing_read_tests.rs"]
mod read_tests;

#[cfg(test)]
#[path = "parsing_budget_tests.rs"]
mod budget_tests;
