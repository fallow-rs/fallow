//! Deterministic, checkout-path-independent fingerprint of a resolved
//! configuration for comparing configs across revisions.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::ResolvedRun;

impl ResolvedRun {
    /// Compute a SHA-256 hex digest of the complete resolved configuration.
    ///
    /// The digest includes:
    /// - the serialized `FallowConfig` (with `extends` resolved and checkout
    ///   directory prefixes normalized);
    /// - non-serialized rule state that affects runtime severity
    ///   (`unused_class_members_configured`, `private_type_leaks_configured`,
    ///   and `explicitly_disabled`);
    /// - whether a config file was loaded vs defaults;
    /// - loaded rule packs and external plugins from the resolved mode entry.
    pub(super) fn config_fingerprint(&self) -> String {
        let prefixes = checkout_prefixes(self.root.value(), self.config_file.value().as_deref());

        let mut config_value = serde_json::to_value(&self.file).unwrap_or(serde_json::Value::Null);
        normalize_paths(&mut config_value, &prefixes);

        let mut disabled_codes: Vec<&'static str> = self
            .file
            .rules
            .explicitly_disabled
            .iter()
            .map(|rule| rule.descriptor().code)
            .collect();
        disabled_codes.sort_unstable();

        let (rule_packs, external_plugins) =
            self.off
                .as_ref()
                .or(self.on.as_ref())
                .map_or((None, None), |entry| {
                    let mut packs = serde_json::to_value(&entry.config.rule_packs)
                        .unwrap_or(serde_json::Value::Null);
                    normalize_paths(&mut packs, &prefixes);
                    let mut plugins = serde_json::to_value(&entry.config.external_plugins)
                        .unwrap_or(serde_json::Value::Null);
                    normalize_paths(&mut plugins, &prefixes);
                    (Some(packs), Some(plugins))
                });

        let payload = serde_json::json!({
            "config_loaded": self.config_file.value().is_some(),
            "config": config_value,
            "unused_class_members_configured": self.file.rules.unused_class_members_configured,
            "private_type_leaks_configured": self.file.rules.private_type_leaks_configured,
            "explicitly_disabled": disabled_codes,
            "rule_packs": rule_packs,
            "external_plugins": external_plugins,
        });

        let bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let digest = Sha256::digest(&bytes);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }
}

/// Build `(prefix, replacement)` pairs that strip the checkout root and
/// project root from any absolute path strings in the serialized config.
fn checkout_prefixes(root: &Path, config_file: Option<&Path>) -> Vec<(String, &'static str)> {
    let mut pairs = Vec::new();
    let repo_root = find_vcs_root(root).or_else(|| {
        config_file
            .and_then(Path::parent)
            .and_then(|parent| common_ancestor(root, parent))
    });

    // Order longest prefix first so `<root>/` wins over `<repo>/` when root is
    // a subdirectory of the repository.
    add_path_variants(&mut pairs, root, "<root>/");
    if let Ok(canon) = dunce::canonicalize(root)
        && canon != root
    {
        add_path_variants(&mut pairs, &canon, "<root>/");
    }

    if let Some(repo) = repo_root {
        add_path_variants(&mut pairs, &repo, "<repo>/");
        if let Ok(canon) = dunce::canonicalize(&repo)
            && canon != repo
        {
            add_path_variants(&mut pairs, &canon, "<repo>/");
        }
    }

    pairs.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs
}

fn add_path_variants(
    out: &mut Vec<(String, &'static str)>,
    path: &Path,
    replacement: &'static str,
) {
    let display = path.display().to_string();
    let trimmed = display.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return;
    }
    out.push((format!("{trimmed}/"), replacement));
    out.push((format!("{trimmed}\\"), replacement));
    let forward = trimmed.replace('\\', "/");
    out.push((format!("{forward}/"), replacement));
}

fn find_vcs_root(start: &Path) -> Option<PathBuf> {
    start.ancestors().find_map(|dir| {
        if dir.join(".git").exists() || dir.join(".hg").exists() || dir.join(".svn").exists() {
            Some(dir.to_path_buf())
        } else {
            None
        }
    })
}

fn common_ancestor(a: &Path, b: &Path) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for (ca, cb) in a.components().zip(b.components()) {
        if ca == cb {
            result.push(ca);
        } else {
            break;
        }
    }
    (!result.as_os_str().is_empty()).then_some(result)
}

fn normalize_paths(value: &mut serde_json::Value, prefixes: &[(String, &'static str)]) {
    match value {
        serde_json::Value::String(text) => {
            for (prefix, replacement) in prefixes {
                if let Some(rest) = text.strip_prefix(prefix.as_str()) {
                    *text = format!("{replacement}{}", rest.replace('\\', "/"));
                    break;
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                normalize_paths(item, prefixes);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                normalize_paths(item, prefixes);
            }
        }
        _ => {}
    }
}
