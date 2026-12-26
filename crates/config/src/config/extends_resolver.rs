//! Recursive `extends` chain resolution for fallow configuration files.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rustc_hash::{FxHashMap, FxHashSet};

use super::extends_entry::{
    ExtendsTarget, LocalExtendsEntry, check_extends_count, extends_target, extends_target_key,
    extract_extends, keep_last_entries, outside_extends_error,
};
use super::{
    ConfigFormat, ConfigLoadOptions, HTTP_PREFIX, HTTPS_PREFIX, MAX_EXTENDS_DEPTH, NPM_PREFIX,
    RemoteExtendsFetcher, migration, normalize_url_for_dedup, parse_config_to_value_and_bytes_in,
    remote_config_display, resolve_npm_package, starts_with_url_prefix,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ConfigResourceId {
    Local(PathBuf),
    Remote(String),
}

/// A fetcher for walks that list the local config files only. It reads no
/// remote config and gives an empty one in its place.
#[derive(Debug)]
pub(super) struct NoRemoteFetcher;

impl RemoteExtendsFetcher for NoRemoteFetcher {
    fn fetch(&self, _url: &str, _timeout: Duration) -> Result<serde_json::Value, String> {
        Ok(serde_json::Value::Object(serde_json::Map::new()))
    }
}

pub(super) struct ExtendsResolver {
    pub(super) migrating: bool,
    options: ConfigLoadOptions,
    active: FxHashSet<ConfigResourceId>,
    pub(super) resolved: FxHashMap<ConfigResourceId, ResolvedConfig>,
    /// The canonical local files that the walk reads, in read order.
    pub(super) local_files: Vec<PathBuf>,
    /// Lexical local `extends` targets with their canonical targets and
    /// parse-time bytes, recorded before canonical deduplication or reuse.
    pub(super) local_extends_snapshots: Vec<crate::config::CodeExtendsSnapshot>,
    /// Exact raw bytes read when parsing each canonical local config file.
    parsed_local_bytes: FxHashMap<PathBuf, Vec<u8>>,
    /// The merge order of each source that is resolving now, innermost
    /// last. It is empty when the walk does not record the merge order. See
    /// [`MergeOrder`].
    order_frames: Vec<MergeOrder>,
    /// The merge order of the walk after the root resolves, when the walk
    /// records it.
    pub(super) merge_order: MergeOrder,
    record_merge_order: bool,
    /// The directory that the files of the walk count as inside, set from
    /// the directory that holds the first local file, before a link
    /// resolves. See [`crate::project_scope_base`].
    scope: Option<PathBuf>,
    /// Each local file of the walk with its own value, and whether it is
    /// inside `scope`.
    pub(super) local_values: Vec<crate::config::outside_root::LocalValue>,
    /// Canonical local files in post-order (parents before children).
    pub(super) local_topo: Vec<PathBuf>,
    /// Optional in-memory replacements keyed by canonical file path.
    overrides: FxHashMap<PathBuf, serde_json::Value>,
    /// When set, refuse any `extends` target outside this canonical root before reading it.
    confined_root: Option<PathBuf>,
    /// The project root of the load, when the caller knows it.
    pub(super) project_root: Option<PathBuf>,
    /// Per-analysis `production` provenance of the most recently resolved config.
    pub(super) production_sources: crate::config::ProductionSources,
    /// Non-JSON state returned by the code-config evaluator, if the root file was code.
    pub(super) code_state: Option<crate::config::CodeConfigState>,
}

/// Config sources in the order that the load merges their own keys: the
/// extends targets of a file come before the file itself, so a later source
/// overrides an earlier one. The merge can apply a source more than one
/// time (a diamond or a lattice of extends). Only the last time matters,
/// so each source keeps only its last position. The length is then at most
/// the number of distinct sources.
#[derive(Default, Clone)]
pub(super) struct MergeOrder(pub(super) Vec<ConfigResourceId>);

impl MergeOrder {
    /// Append `sources` in order. A source that is already in the order
    /// moves to its new, later position.
    fn append(&mut self, sources: &[ConfigResourceId]) {
        for source in sources {
            if let Some(position) = self.0.iter().position(|known| known == source) {
                self.0.remove(position);
            }
            self.0.push(source.clone());
        }
    }
}

/// A config source that the walk resolved once, kept for reuse.
pub(super) struct ResolvedConfig {
    /// The merged value of the source and its extends chain.
    pub(super) value: serde_json::Value,
    /// The merge order of the source: its extends chain, then the source
    /// itself. A reuse appends it again, because the merge applies the full
    /// cached value again. It is empty when the walk does not record the
    /// merge order.
    pub(super) merge_order: MergeOrder,
    /// Per-analysis `production` provenance of this resolved config.
    pub(super) production_sources: crate::config::ProductionSources,
}

impl ExtendsResolver {
    pub(super) fn new(options: ConfigLoadOptions) -> Self {
        Self {
            migrating: false,
            options,
            active: FxHashSet::default(),
            resolved: FxHashMap::default(),
            local_files: Vec::new(),
            local_extends_snapshots: Vec::new(),
            parsed_local_bytes: FxHashMap::default(),
            order_frames: Vec::new(),
            merge_order: MergeOrder::default(),
            record_merge_order: false,
            scope: None,
            local_values: Vec::new(),
            local_topo: Vec::new(),
            overrides: FxHashMap::default(),
            confined_root: None,
            project_root: None,
            production_sources: super::super::ProductionSources::default(),
            code_state: None,
        }
    }

    pub(super) fn with_overrides(
        mut self,
        overrides: FxHashMap<PathBuf, serde_json::Value>,
    ) -> Self {
        self.overrides = overrides;
        self
    }

    pub(super) fn with_confined_root(mut self, root: PathBuf) -> Self {
        self.confined_root = Some(root);
        self
    }

    /// The directory where the search for an `npm:` package of a remote config
    /// starts. A remote config has no directory of its own, so the project
    /// owns the package. The process directory can be another project.
    fn npm_base(&self) -> Result<PathBuf, miette::Report> {
        let config_dir = || Some(self.local_files.first()?.parent()?.to_path_buf());
        if let Some(base) = self.project_root.clone().or_else(config_dir) {
            return Ok(base);
        }
        std::env::current_dir()
            .map_err(|e| miette::miette!("Cannot find the directory for an npm: config: {e}"))
    }

    /// Record the merge order of the walk. A normal load does not need it.
    pub(super) fn recording_merge_order(mut self) -> Self {
        self.record_merge_order = true;
        self
    }

    /// Start the merge order of a source that resolves now.
    fn open_order_frame(&mut self) {
        if self.record_merge_order {
            self.order_frames.push(MergeOrder::default());
        }
    }

    /// Finish the merge order of the source that resolved now: append the
    /// source itself, then give the order to the source that extends it.
    fn close_order_frame(&mut self, identity: &ConfigResourceId, resolved: bool) -> MergeOrder {
        if !self.record_merge_order {
            return MergeOrder::default();
        }
        let mut order = self.order_frames.pop().unwrap_or_default();
        if resolved {
            order.append(std::slice::from_ref(identity));
            self.append_to_parent_order(&order);
        }
        order
    }

    fn append_to_parent_order(&mut self, order: &MergeOrder) {
        let parent = self
            .order_frames
            .last_mut()
            .unwrap_or(&mut self.merge_order);
        parent.append(&order.0);
    }

    fn record_local_extends_entry(&mut self, path: &Path) {
        let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if self
            .local_extends_snapshots
            .iter()
            .any(|entry| entry.path == abs)
        {
            return;
        }
        let canonical = dunce::canonicalize(&abs).ok();
        let bytes = canonical
            .as_ref()
            .and_then(|canon| self.parsed_local_bytes.get(canon).cloned());
        self.local_extends_snapshots
            .push(crate::config::CodeExtendsSnapshot {
                path: abs,
                canonical,
                bytes,
            });
    }

    fn record_parsed_local_bytes(&mut self, canonical: &Path, bytes: Vec<u8>) {
        for entry in &mut self.local_extends_snapshots {
            if entry.canonical.as_deref() == Some(canonical) {
                entry.bytes = Some(bytes.clone());
            }
        }
        self.parsed_local_bytes
            .insert(canonical.to_path_buf(), bytes);
    }

    pub(super) fn resolve_local(
        &mut self,
        path: &Path,
        depth: usize,
    ) -> Result<serde_json::Value, miette::Report> {
        if depth >= MAX_EXTENDS_DEPTH {
            return Err(miette::miette!(
                "Config extends chain too deep (>={MAX_EXTENDS_DEPTH} levels) at {}",
                path.display()
            ));
        }
        if depth > 0 {
            self.record_local_extends_entry(path);
        }
        let canonical = dunce::canonicalize(path).map_err(|e| {
            miette::miette!(
                "Config file not found or unresolvable: {}: {}",
                path.display(),
                e
            )
        })?;
        if depth > 0 {
            self.record_local_extends_entry(&canonical);
        }
        if let Some(confined) = &self.confined_root
            && depth > 0
            && !canonical.starts_with(confined)
        {
            return Err(miette::miette!(
                "Cannot migrate a config with an extends source outside the project"
            ));
        }
        let identity = ConfigResourceId::Local(canonical.clone());
        // The first file is the config of the project, and it can be a link
        // to a file elsewhere. The scope comes from the directory that holds
        // the config entry, not from the link target.
        let scope = self.scope.get_or_insert_with(|| {
            let entry = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            crate::project_scope_base(entry.parent().unwrap_or(&canonical))
        });
        let inside = canonical.starts_with(scope);
        if let Some(value) = self.reuse_resolved(&identity) {
            return Ok(value);
        }
        if !self.active.insert(identity.clone()) {
            return Err(miette::miette!(
                "Circular extends detected: {} is already active in the extends chain",
                path.display()
            ));
        }

        // The list holds the files that the walk reads, so a file that the
        // bounded read refuses for its type or size is not in it.
        if fallow_io::read_guard::is_bounded_regular_file(
            &canonical,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        ) {
            self.local_files.push(canonical.clone());
        }
        self.open_order_frame();
        let result = self.resolve_local_uncached(&canonical, depth, inside);
        self.active.remove(&identity);
        let order = self.close_order_frame(&identity, result.is_ok());
        if let Ok(value) = &result {
            self.remember_resolved(identity, value, order);
            self.local_topo.push(canonical);
        }
        result
    }

    /// The cached value of a source that the walk resolved before. The merge
    /// applies the full cached value again, so the merge order gets the
    /// sources of that value again, in their first order.
    fn reuse_resolved(&mut self, identity: &ConfigResourceId) -> Option<serde_json::Value> {
        let resolved = self.resolved.get(identity)?;
        let value = resolved.value.clone();
        self.production_sources = resolved.production_sources.clone();
        if self.record_merge_order {
            let order = resolved.merge_order.clone();
            self.append_to_parent_order(&order);
        }
        Some(value)
    }

    fn remember_resolved(
        &mut self,
        identity: ConfigResourceId,
        value: &serde_json::Value,
        merge_order: MergeOrder,
    ) {
        self.resolved.insert(
            identity,
            ResolvedConfig {
                value: value.clone(),
                merge_order,
                production_sources: self.production_sources.clone(),
            },
        );
    }

    fn resolve_local_uncached(
        &mut self,
        path: &Path,
        depth: usize,
        inside: bool,
    ) -> Result<serde_json::Value, miette::Report> {
        let mut value = if let Some(overridden) = self.overrides.get(path) {
            overridden.clone()
        } else if matches!(ConfigFormat::from_path(path), ConfigFormat::Code) {
            if depth > 0 {
                return Err(miette::Report::new(
                    crate::config::CodeConfigError::extends(path),
                ));
            }
            match &self.options.code_config {
                crate::config::CodeConfigAccess::Unset
                | crate::config::CodeConfigAccess::Denied => {
                    return Err(miette::Report::new(
                        crate::config::CodeConfigError::untrusted(path),
                    ));
                }
                crate::config::CodeConfigAccess::Evaluate(evaluator) => {
                    let fallback_dir = path.parent().unwrap_or_else(|| Path::new("."));
                    let eval_root = self.project_root.as_deref().unwrap_or(fallback_dir);
                    let evaluation = evaluator
                        .evaluate(&crate::config::CodeConfigRequest {
                            path,
                            root: eval_root,
                        })
                        .map_err(|err| miette::Report::new(*err))?;
                    self.code_state = Some(evaluation.state);
                    evaluation.config
                }
            }
        } else {
            let (parsed, bytes) = parse_config_to_value_and_bytes_in(path, inside)?;
            self.record_parsed_local_bytes(path, bytes);
            parsed
        };
        let extends = extract_extends(&mut value, &path.display().to_string())?;
        self.local_values
            .push(super::super::outside_root::LocalValue::new(
                path, inside, &value,
            ));
        super::super::banned_dependencies::canonicalize_local_value(&mut value, path, inside)?;
        super::super::rule_groups::prepare(&mut value, self.migrating)?;
        if self.migrating {
            migration::canonicalize_source_aliases(&mut value);
        }
        let own_sources = super::super::ProductionSources::from_local_value(&value, path);
        if extends.is_empty() {
            self.production_sources = own_sources;
            return Ok(value);
        }

        let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
        let sealed = value
            .get("sealed")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let sealed_dir_canonical = sealed_config_dir(config_dir, sealed)?;
        let outside_error = |error| {
            if inside {
                error
            } else {
                outside_extends_error(path)
            }
        };
        let extends = keep_last_entries(extends, Clone::clone);
        let confined_root = self.confined_root.as_deref();
        let targets = extends
            .iter()
            .map(|entry| {
                extends_target(LocalExtendsEntry {
                    path,
                    config_dir,
                    entry,
                    sealed,
                    sealed_dir_canonical: sealed_dir_canonical.as_deref(),
                    confined_root,
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(outside_error)?;
        for target in &targets {
            if let ExtendsTarget::Local(target_path) = target {
                self.record_local_extends_entry(target_path);
            }
        }
        let targets = keep_last_entries(targets, extends_target_key);
        check_extends_count(targets.len(), &path.display().to_string()).map_err(outside_error)?;
        let mut merged = serde_json::Value::Object(serde_json::Map::new());
        let mut sources = super::super::ProductionSources::default();
        for target in targets {
            let base = match target {
                ExtendsTarget::Remote(url) => self.resolve_remote(url, depth + 1)?,
                ExtendsTarget::Local(target) => self.resolve_local(&target, depth + 1)?,
            };
            sources.take_and_merge(&mut merged, base, &mut self.production_sources);
        }
        sources.merge_into(&mut merged, value, own_sources);
        self.production_sources = sources;
        Ok(merged)
    }
    fn resolve_remote(
        &mut self,
        url: &str,
        depth: usize,
    ) -> Result<serde_json::Value, miette::Report> {
        if depth >= MAX_EXTENDS_DEPTH {
            let url_display = remote_config_display(url);
            return Err(miette::miette!(
                "Config extends chain too deep (>={MAX_EXTENDS_DEPTH} levels) at {url_display}"
            ));
        }
        if !self.options.allow_remote_extends {
            let url_display = remote_config_display(url);
            return Err(miette::miette!(
                "Remote config extends '{url_display}' is disabled by default. \
                 CLI users can pass --allow-remote-extends. Library callers can use \
                 ConfigLoadOptions::new(true)"
            ));
        }

        let identity = ConfigResourceId::Remote(normalize_url_for_dedup(url));
        if let Some(value) = self.reuse_resolved(&identity) {
            return Ok(value);
        }
        if !self.active.insert(identity.clone()) {
            let url_display = remote_config_display(url);
            return Err(miette::miette!(
                "Circular extends detected: {url_display} is already active in the extends chain"
            ));
        }

        self.open_order_frame();
        let result = self.resolve_remote_uncached(url, depth);
        self.active.remove(&identity);
        let order = self.close_order_frame(&identity, result.is_ok());
        if let Ok(value) = &result {
            self.remember_resolved(identity, value, order);
        }
        result
    }

    fn resolve_remote_uncached(
        &mut self,
        url: &str,
        depth: usize,
    ) -> Result<serde_json::Value, miette::Report> {
        let url_display = remote_config_display(url);
        let fetcher = self.options.remote_fetcher.as_ref().ok_or_else(|| {
            miette::miette!(
                "Remote config extends '{url_display}' requires a fetcher. \
                 Set it with ConfigLoadOptions::with_remote_fetcher"
            )
        })?;
        let mut value = fetcher
            .fetch(url, self.options.extends_timeout)
            .map_err(|message| miette::miette!(message))?;
        let extends = extract_extends(&mut value, &url_display)?;
        super::super::banned_dependencies::canonicalize_remote_value(&mut value, &url_display)?;
        super::super::rule_groups::prepare(&mut value, self.migrating)?;
        let own_sources = super::super::ProductionSources::from_remote_value(&value, &url_display);
        if extends.is_empty() {
            self.production_sources = own_sources;
            return Ok(value);
        }

        let extends = keep_last_entries(extends, |entry| {
            if starts_with_url_prefix(entry, HTTPS_PREFIX) {
                normalize_url_for_dedup(entry)
            } else {
                entry.clone()
            }
        });
        check_extends_count(extends.len(), &format!("remote config {url_display}"))?;
        let mut merged = serde_json::Value::Object(serde_json::Map::new());
        let mut sources = super::super::ProductionSources::default();
        for entry in &extends {
            let base = if starts_with_url_prefix(entry, HTTPS_PREFIX) {
                self.resolve_remote(entry, depth + 1)?
            } else if starts_with_url_prefix(entry, HTTP_PREFIX) {
                let entry_display = remote_config_display(entry);
                return Err(miette::miette!(
                    "URL extends must use https://, got http:// URL '{}' (in remote config {}). \
                     Change the URL to use https:// instead",
                    entry_display,
                    url_display
                ));
            } else if let Some(npm_specifier) = entry.strip_prefix(NPM_PREFIX) {
                let path_placeholder = PathBuf::from(&url_display);
                let npm_path =
                    resolve_npm_package(&self.npm_base()?, npm_specifier, &path_placeholder)?;
                self.resolve_local(&npm_path, depth + 1)?
            } else {
                return Err(miette::miette!(
                    "Relative paths in 'extends' are not supported when the base config was \
                     fetched from a URL ('{url_display}'). Use another https:// URL or npm: reference \
                     instead. Got: '{entry}'"
                ));
            };
            sources.take_and_merge(&mut merged, base, &mut self.production_sources);
        }
        sources.merge_into(&mut merged, value, own_sources);
        self.production_sources = sources;
        Ok(merged)
    }
}

#[cfg(test)]
pub(super) fn resolve_url_extends(
    url: &str,
    _visited: &mut FxHashSet<String>,
    depth: usize,
) -> Result<serde_json::Value, miette::Report> {
    let options = ConfigLoadOptions::new(true);
    ExtendsResolver::new(options).resolve_remote(url, depth)
}

fn sealed_config_dir(config_dir: &Path, sealed: bool) -> Result<Option<PathBuf>, miette::Report> {
    if !sealed {
        return Ok(None);
    }
    dunce::canonicalize(config_dir).map(Some).map_err(|e| {
        miette::miette!(
            "Sealed config directory '{}' could not be canonicalized: {e}",
            config_dir.display()
        )
    })
}

/// Public entry point: resolve a config file with all its extends chain.
///
/// Delegates to [`resolve_extends_file`] with a fresh visited set.
#[cfg(test)]
pub(super) fn resolve_extends(
    path: &Path,
    _visited: &mut FxHashSet<String>,
    depth: usize,
) -> Result<serde_json::Value, miette::Report> {
    let options = ConfigLoadOptions::default();
    ExtendsResolver::new(options).resolve_local(path, depth)
}
