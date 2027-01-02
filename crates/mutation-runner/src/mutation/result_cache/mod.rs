//! The result cache of mutation runs.
//!
//! A run stores the result of each killed, confirmed survived, or confirmed
//! timeout mutant under a key.
//! A later run uses the stored result, and does not run the mutant, when the
//! key is equal. The key hashes these parts:
//!
//! - the key format and the Fallow version;
//! - the runner version and the runtime version;
//! - the mutant id and the content of the mutated source file;
//! - the covering test ids;
//! - the content of the covering test files, of their default snapshot
//!   files (also an absent one), of the files that they reach
//!   through static imports, and of the runner setup files, the runner
//!   config modules at the root, and their reach, and of the runner config
//!   file that the run selects;
//! - the lockfile, without the fields of a workspace package that a release
//!   changes (see [`lockfile`]);
//! - the runner config files at the root, and the configs that the root
//!   `tsconfig.json` extends. The root `package.json` gives only the fields
//!   that a test run can read (see [`manifest`]).
//!
//! With `mutation.cacheKey` set to `code`, the key hashes the code of the
//! mutated source file and of each reached source file, without plain
//! comments and layout (see [`fallow_engine::mutation::code_digest`]). Each
//! other file, also a test file, stays in the key with its content.
//!
//! Dynamic imports that the module graph does not resolve, and files that a
//! test or a config reads, are not in the key. Each entry records this limit in
//! `not_keyed`. `--no-cache` turns the cache off.
//!
//! The cache is one file, `<cache dir>/mutation/results.json`. It keeps one
//! entry for each mutant id and drops the least recently used entries above
//! [`MAX_ENTRIES`].

use crate::mutation::scheduler::MutantOutcomeFlags;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_config::MutationCacheKey;
use fallow_engine::mutation::{MutantPolicy, MutationPlan, RUNNER_CONFIG_MODULES};
use fallow_output::{MutantStatus, MutantTimeoutCause, MutationSourceKey};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::protocol::Ready;
use super::scheduler::{
    CachedResult, Killers, MutantVerdict, ResultLookup, ScheduleOutcome, ScheduledMutant,
    SettledVerdict,
};
use lockfile::lockfile_digest;
use manifest::{MANIFEST, manifest_hash};

mod lockfile;
mod manifest;

/// The file name of the cache below `<cache dir>/mutation`.
pub const RESULT_CACHE_FILE: &str = "results.json";

/// The size limit of the result cache file. A larger file, a file that is not
/// a regular file, and a file that resolves outside the cache base give an
/// empty cache.
const MAX_RESULT_CACHE_BYTES: u64 = 256 * 1024 * 1024;
/// The version of the key and of the file format. A change to the key
/// parts or to the file shape needs a new version.
/// Version 4002 drops Vitest verdicts affected by state from earlier mutants.
const FORMAT_VERSION: u32 = 4002;
/// The most entries that the file keeps.
pub const MAX_ENTRIES: usize = 20_000;
/// The inputs of a test that the key does not hash.
pub const NOT_KEYED: [&str; 2] = ["dynamic-imports", "file-reads"];

/// The runner config and Vite test-mode env files at the root that are not
/// modules. With [`RUNNER_CONFIG_MODULES`], a file that is absent also is a
/// key fact, so a new config or env file changes the key. The files that a
/// config module reaches through static imports are in
/// [`KeyFiles::support_files`].
const RUNNER_CONFIG_DATA: [&str; 8] = [
    "vitest.workspace.json",
    BUNFIG,
    MANIFEST,
    TSCONFIG,
    ".env",
    ".env.local",
    ".env.test",
    ".env.test.local",
];

/// The Bun test config. `bun test` reads it from its working folder, and
/// the Bun adapter runs a test file from the folder of the nearest one. The
/// key of a test file hashes this file in each folder between the root and
/// the test file.
const BUNFIG: &str = "bunfig.toml";

/// The root tsconfig. The key also hashes each config of its `extends`
/// chain.
const TSCONFIG: &str = "tsconfig.json";

/// The most files of a tsconfig `extends` chain that the key reads.
const MAX_TSCONFIG_EXTENDS: usize = 32;

/// The hash value of a file that does not exist or cannot be read.
const ABSENT: &str = "-";

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The content hash of the regular file at `path`. A special file counts as a
/// file that cannot be read.
fn file_hash(path: &Path) -> String {
    fallow_io::read_guard::read_regular_file(path)
        .map_or_else(|_| ABSENT.to_owned(), |bytes| hex(&Sha256::digest(bytes)))
}

/// Adds one length-prefixed text to `hasher`, so that two parts never run
/// together.
fn feed(hasher: &mut Sha256, text: &str) {
    hasher.update((text.len() as u64).to_le_bytes());
    hasher.update(text.as_bytes());
}

/// The folders between the root and the root-relative `test_file`, from the
/// folder of the file upward. The root is not one of them.
fn package_folders(test_file: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(test_file.rsplit_once('/').map(|(dir, _)| dir), |dir| {
        dir.rsplit_once('/').map(|(parent, _)| parent)
    })
}

/// The root-relative path of the default snapshot file of the root-relative
/// `test_file`: `__snapshots__/<file name>.snap` in the folder of the file.
/// Vitest, Jest and Bun write snapshots to this path. A path that a
/// `resolveSnapshotPath` or `snapshotResolver` option gives is a file read.
fn snapshot_path(test_file: &str) -> String {
    match test_file.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/__snapshots__/{name}.snap"),
        None => format!("__snapshots__/{test_file}.snap"),
    }
}

/// The runner config digest of the files at `root`, and of the configs that
/// the root `tsconfig.json` extends.
fn runner_config_digest(root: &Path, imports_root_manifest: bool) -> String {
    let mut hasher = Sha256::new();
    for name in RUNNER_CONFIG_MODULES.iter().chain(&RUNNER_CONFIG_DATA) {
        feed(&mut hasher, name);
        let path = root.join(name);
        let hash = if *name == MANIFEST && !imports_root_manifest {
            manifest_hash(&path)
        } else {
            file_hash(&path)
        };
        feed(&mut hasher, &hash);
    }
    feed_tsconfig_extends(&mut hasher, &root.join(TSCONFIG));
    hex(&hasher.finalize())
}

/// Adds each config of the `extends` chain of `tsconfig` to `hasher`: the
/// `extends` text and the content of the file that it resolves to. The
/// chain stops at [`MAX_TSCONFIG_EXTENDS`] files, so a cycle ends.
fn feed_tsconfig_extends(hasher: &mut Sha256, tsconfig: &Path) {
    let mut configs = vec![tsconfig.to_path_buf()];
    let mut next = 0;
    while next < configs.len() {
        let config = configs[next].clone();
        next += 1;
        let Some(dir) = config.parent() else {
            continue;
        };
        for spec in extends_of(&config) {
            let resolved = resolve_extends(dir, &spec);
            feed(hasher, &spec);
            feed(
                hasher,
                &resolved
                    .as_deref()
                    .map_or_else(|| ABSENT.to_owned(), file_hash),
            );
            if let Some(resolved) = resolved
                && configs.len() < MAX_TSCONFIG_EXTENDS
                && !configs.contains(&resolved)
            {
                configs.push(resolved);
            }
        }
    }
}

/// The `extends` entries of a tsconfig file: one text or an array of texts.
/// A file that does not read or parse has none.
fn extends_of(config: &Path) -> Vec<String> {
    let Ok(text) = fallow_io::read_guard::read_to_string_bounded(
        config,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) else {
        return Vec::new();
    };
    let Ok(value) = fallow_config::jsonc::parse_to_value::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    match value.get("extends") {
        Some(serde_json::Value::String(spec)) => vec![spec.clone()],
        Some(serde_json::Value::Array(specs)) => specs
            .iter()
            .filter_map(|spec| spec.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// The file of one `extends` entry, as TypeScript resolves it. A relative or
/// absolute path is the path, else the path with `.json`. A package path is
/// looked up in each `node_modules` directory from `dir` upward, as the path,
/// the path with `.json`, or `tsconfig.json` in the path. The `exports` map
/// of a package is not read.
fn resolve_extends(dir: &Path, spec: &str) -> Option<PathBuf> {
    let with_json = |path: PathBuf| -> Option<PathBuf> {
        if path.is_file() {
            return Some(path);
        }
        let mut name = path.into_os_string();
        name.push(".json");
        let path = PathBuf::from(name);
        path.is_file().then_some(path)
    };
    if spec.starts_with("./") || spec.starts_with("../") || Path::new(spec).is_absolute() {
        return with_json(dir.join(spec));
    }
    dir.ancestors().find_map(|ancestor| {
        let package = ancestor.join("node_modules").join(spec);
        with_json(package.clone()).or_else(|| {
            let nested = package.join(TSCONFIG);
            nested.is_file().then_some(nested)
        })
    })
}

/// One stored result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    key: String,
    status: MutantStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    killed_by: Option<String>,
    /// All observed failing tests, sorted. Timeouts do not count.
    #[serde(default)]
    killing_tests: Vec<String>,
    /// True only for exact requested membership with terminal pass or fail results.
    #[serde(default)]
    kill_matrix_complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retried: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout_cause: Option<MutantTimeoutCause>,
    /// The inputs of a test that the key does not hash.
    not_keyed: Vec<String>,
    /// The generation of the last run that stored or used the entry.
    generation: u64,
}

/// The cache file.
#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    id_epoch: u32,
    format_version: u32,
    generation: u64,
    entries: BTreeMap<String, Entry>,
}

/// True for a status and timeout cause that the cache stores. Confirmed
/// timeouts stay deterministic for unchanged inputs and always carry their
/// cause; flaky, pending, and runtime error results ask for a new run.
const fn is_cacheable(status: MutantStatus, timeout_cause: Option<MutantTimeoutCause>) -> bool {
    match status {
        MutantStatus::Killed | MutantStatus::Survived | MutantStatus::NotKilledByTarget => true,
        MutantStatus::Timeout => timeout_cause.is_some(),
        _ => false,
    }
}

/// The files that the key reads, from the mutation plan.
#[derive(Debug, Clone, Default)]
pub struct KeyFiles {
    /// The files that the test files reach, sorted.
    pub reach_files: Vec<String>,
    /// The reach of each test file, as indices into `reach_files`.
    pub test_file_reach: BTreeMap<String, Vec<u32>>,
    /// The runner setup files and their reach.
    pub support_files: Vec<String>,
    /// The selected Vitest projects, sorted. Two selections can give the
    /// same test ids, for example one project each, while each project has
    /// its own setup, so the key holds the selection.
    pub runner_projects: Vec<String>,
    /// The selected runner config path (`--runner-config` or
    /// `mutation.runnerConfig`), when set. Two custom configs that import
    /// each other share the same support file closure, so the key holds the
    /// selected entry path separately.
    pub runner_config: Option<String>,
    /// True when a keyed module imports the root `package.json`. The key
    /// then hashes the full manifest.
    pub imports_root_manifest: bool,
    /// The reached files that keep their content hash in a `code` key (see
    /// [`MutationPlan::content_files`]).
    pub content_files: BTreeSet<String>,
    /// How the key hashes a source file (`mutation.cacheKey`).
    pub cache_key: MutationCacheKey,
}

impl KeyFiles {
    /// The key files of `plan`.
    #[must_use]
    pub fn from_plan(plan: &MutationPlan) -> Self {
        Self {
            reach_files: plan.reach_files.clone(),
            test_file_reach: plan.test_file_reach.clone(),
            support_files: plan.support_files.clone(),
            runner_projects: Vec::new(),
            runner_config: None,
            imports_root_manifest: plan.imports_root_manifest,
            content_files: plan.content_files.iter().cloned().collect(),
            cache_key: MutationCacheKey::default(),
        }
    }
}

/// The result cache of one run.
#[derive(Debug)]
pub struct ResultCache {
    root: PathBuf,
    file: PathBuf,
    /// The key parts that each mutant of the run shares.
    shared: String,
    /// The part of `shared` without the content of the support files. The
    /// reach record checks the support files that a test worker loads one by
    /// one.
    env_shared: String,
    files: KeyFiles,
    /// The content hash of each file that a key read.
    hashes: Mutex<FxHashMap<String, String>>,
    /// The code hash of each source file that a `code` key read.
    code_hashes: Mutex<FxHashMap<String, String>>,
    /// The digest of each test file and its reach.
    test_digests: Mutex<FxHashMap<String, String>>,
    state: Mutex<CacheFile>,
    max_entries: usize,
}

/// The cache facts of a finished run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheCounts {
    /// The mutants whose result came from the cache.
    pub hits: usize,
    /// The results that the run added or replaced.
    pub stored: usize,
}

impl ResultCache {
    /// Opens the cache of `mutation_cache` for a project at `root` and the
    /// `runner` of the run. A missing file, a file of another format, or a
    /// file that does not parse gives an empty cache.
    #[must_use]
    pub fn open(mutation_cache: &Path, root: &Path, runner: &str, files: KeyFiles) -> Self {
        let cache = Self::keys_only(mutation_cache, root, runner, files);
        let state = fallow_io::path_guard::CacheTarget::new(root, mutation_cache)
            .read_file(RESULT_CACHE_FILE, MAX_RESULT_CACHE_BYTES)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<CacheFile>(&bytes).ok())
            .filter(|state| {
                state.format_version == FORMAT_VERSION
                    && state.id_epoch == fallow_engine::mutation::IdEpoch::CURRENT.0
            })
            .map_or_default(|mut state| {
                state
                    .entries
                    .retain(|_, entry| is_cacheable(entry.status, entry.timeout_cause));
                state
            });
        Self {
            state: Mutex::new(state),
            ..cache
        }
    }

    /// A cache that only computes keys: it reads no entry of the cache
    /// file. The outcome journal of a `--no-cache` run uses it, so the
    /// journal key is the same key as the result cache key.
    #[must_use]
    pub fn keys_only(mutation_cache: &Path, root: &Path, runner: &str, files: KeyFiles) -> Self {
        let file = mutation_cache.join(RESULT_CACHE_FILE);
        let mut hasher = Sha256::new();
        feed(&mut hasher, &FORMAT_VERSION.to_string());
        hasher.update(fallow_engine::mutation::IdEpoch::CURRENT.0.to_le_bytes());
        feed(&mut hasher, env!("CARGO_PKG_VERSION"));
        feed(&mut hasher, runner);
        feed(&mut hasher, &lockfile_digest(root));
        feed(
            &mut hasher,
            &runner_config_digest(root, files.imports_root_manifest),
        );
        let env_shared = {
            let mut env = hasher.clone();
            if let Some(config) = &files.runner_config {
                feed(&mut env, config);
            }
            if !files.runner_projects.is_empty() {
                env.update((files.runner_projects.len() as u64).to_le_bytes());
                for project in &files.runner_projects {
                    feed(&mut env, project);
                }
            }
            hex(&env.finalize())
        };
        if let Some(config) = &files.runner_config {
            feed(&mut hasher, config);
        }
        hasher.update((files.support_files.len() as u64).to_le_bytes());
        for support in &files.support_files {
            feed(&mut hasher, support);
            feed(&mut hasher, &file_hash(&root.join(support)));
        }
        // No selection feeds nothing, so a run without one keeps its keys.
        if !files.runner_projects.is_empty() {
            hasher.update((files.runner_projects.len() as u64).to_le_bytes());
            for project in &files.runner_projects {
                feed(&mut hasher, project);
            }
        }
        // The default mode feeds nothing, so its keys have no mode part. The
        // reach records hash no code digest, so `env_shared` has no mode part.
        if files.cache_key == MutationCacheKey::Code {
            feed(&mut hasher, "source-key:code");
        }
        Self {
            root: root.to_path_buf(),
            file,
            shared: hex(&hasher.finalize()),
            env_shared,
            files,
            hashes: Mutex::new(FxHashMap::default()),
            code_hashes: Mutex::new(FxHashMap::default()),
            test_digests: Mutex::new(FxHashMap::default()),
            state: Mutex::new(CacheFile::default()),
            max_entries: MAX_ENTRIES,
        }
    }

    /// The digest of `test_file` and of each file that it reaches, computed
    /// one time for each run.
    fn test_digest(&self, test_file: &str) -> String {
        if let Ok(digests) = self.test_digests.lock()
            && let Some(digest) = digests.get(test_file)
        {
            return digest.clone();
        }
        let mut hasher = Sha256::new();
        self.feed_own_files(&mut hasher, test_file);
        let reach = self.files.test_file_reach.get(test_file);
        hasher.update((reach.map_or(0, Vec::len) as u64).to_le_bytes());
        for path in reach
            .into_iter()
            .flatten()
            .filter_map(|&index| self.files.reach_files.get(index as usize))
        {
            feed(&mut hasher, path);
            feed(&mut hasher, &self.source_hash_of(path));
        }
        let digest = hex(&hasher.finalize());
        if let Ok(mut digests) = self.test_digests.lock() {
            digests.insert(test_file.to_owned(), digest.clone());
        }
        digest
    }

    /// The key parts of `test_file` that a mutant key shares: the parts of
    /// the run and the digest of the file and of each file that it reaches.
    /// The dry-run cache keys on it too.
    #[must_use]
    pub fn test_file_part(&self, test_file: &str) -> String {
        let mut hasher = Sha256::new();
        feed(&mut hasher, &self.shared);
        feed(&mut hasher, &self.test_digest(test_file));
        hex(&hasher.finalize())
    }

    /// The key part of `test_file` without the content of the files that it
    /// or the support files reach: the shared part of the key without the
    /// support files, the path and content of the test file and of its
    /// default snapshot file, and the Bun configs of its folders. The reach
    /// record of a test file (see `dry_run_cache`) checks the reached files
    /// one by one.
    pub fn test_env_part(&self, test_file: &str) -> String {
        let mut hasher = Sha256::new();
        feed(&mut hasher, &self.env_shared);
        self.feed_own_files(&mut hasher, test_file);
        hex(&hasher.finalize())
    }

    /// Adds the path and the content of `test_file`, of its default snapshot
    /// file, and of the Bun configs of its folders to `hasher`. An absent
    /// snapshot file is a key part too, because a new snapshot file can
    /// change the result of the test.
    fn feed_own_files(&self, hasher: &mut Sha256, test_file: &str) {
        feed(hasher, test_file);
        feed(hasher, &self.hash_of(test_file));
        let snapshot = snapshot_path(test_file);
        feed(hasher, &snapshot);
        feed(hasher, &self.hash_of(&snapshot));
        for dir in package_folders(test_file) {
            let bunfig = format!("{dir}/{BUNFIG}");
            feed(hasher, &bunfig);
            feed(hasher, &self.hash_of(&bunfig));
        }
    }

    /// The key parts that each mutant of the run shares: the parts of the
    /// run and the support files with their content.
    #[must_use]
    pub fn run_part(&self) -> &str {
        &self.shared
    }

    /// The digest of the path and the content of each of `files`.
    pub fn files_digest(&self, files: &[String]) -> String {
        let mut hasher = Sha256::new();
        hasher.update((files.len() as u64).to_le_bytes());
        for path in files {
            feed(&mut hasher, path);
            feed(&mut hasher, &self.hash_of(path));
        }
        hex(&hasher.finalize())
    }

    /// The files that `test_file` reaches through static imports, sorted.
    pub fn reach_of(&self, test_file: &str) -> impl Iterator<Item = &str> {
        self.files
            .test_file_reach
            .get(test_file)
            .into_iter()
            .flatten()
            .filter_map(|&index| self.files.reach_files.get(index as usize))
            .map(String::as_str)
    }

    /// The content hash of the root-relative `path`, read one time for each
    /// run.
    fn hash_of(&self, path: &str) -> String {
        if let Ok(hashes) = self.hashes.lock()
            && let Some(hash) = hashes.get(path)
        {
            return hash.clone();
        }
        let hash = file_hash(&self.root.join(path));
        if let Ok(mut hashes) = self.hashes.lock() {
            hashes.insert(path.to_owned(), hash.clone());
        }
        hash
    }

    /// The report value of the source hash. `None` for the content hash.
    pub fn source_key(&self) -> Option<MutationSourceKey> {
        match self.files.cache_key {
            MutationCacheKey::Bytes => None,
            MutationCacheKey::Code => Some(MutationSourceKey::Code),
        }
    }

    /// True when the key hashes the code of the root-relative `path` without
    /// comments and layout.
    fn uses_code_hash(&self, path: &str) -> bool {
        self.files.cache_key == MutationCacheKey::Code
            && !self.files.test_file_reach.contains_key(path)
            && !self.files.content_files.contains(path)
    }

    /// The hash of the root-relative source file `path`: the code hash with a
    /// `code` key, else the content hash. A file of
    /// [`KeyFiles::content_files`] always has its content hash.
    fn source_hash_of(&self, path: &str) -> String {
        if !self.uses_code_hash(path) {
            return self.hash_of(path);
        }
        if let Ok(hashes) = self.code_hashes.lock()
            && let Some(hash) = hashes.get(path)
        {
            return hash.clone();
        }
        let hash = std::fs::read_to_string(self.root.join(path))
            .map_or_else(|_| self.hash_of(path), |text| self.text_hash(path, &text));
        if let Ok(mut hashes) = self.code_hashes.lock() {
            hashes.insert(path.to_owned(), hash.clone());
        }
        hash
    }

    /// The hash of the source text `text` of `path`: with a `code` key the
    /// digest of its code, else the digest of its content. A file of
    /// [`KeyFiles::content_files`], and a text that is not JavaScript or
    /// TypeScript or that does not parse, always has the digest of its content.
    pub fn text_hash(&self, path: &str, text: &str) -> String {
        let code = self
            .uses_code_hash(path)
            .then(|| fallow_engine::mutation::code_digest(text, path))
            .flatten();
        code.map_or_else(
            || hex(&Sha256::digest(text.as_bytes())),
            |digest| format!("code:{}", hex(&digest)),
        )
    }

    /// Adds the stored results of `outcome` and returns the counts. Only a
    /// killed mutant, a confirmed survivor, or a confirmed timeout is stored.
    pub fn record(&self, outcome: &ScheduleOutcome) -> CacheCounts {
        let mut counts = CacheCounts {
            hits: outcome
                .results
                .values()
                .filter(|result| result.flags.contains(MutantOutcomeFlags::CACHED))
                .count()
                + outcome
                    .overlay_results
                    .values()
                    .filter(|result| result.cached)
                    .count(),
            stored: 0,
        };
        let Ok(mut state) = self.state.lock() else {
            return counts;
        };
        let generation = state.generation + 1;
        for (id, key) in &outcome.cache_keys {
            let Some(result) = outcome.results.get(id) else {
                continue;
            };
            let MutantVerdict::Settled(verdict) = &result.verdict else {
                continue;
            };
            let killers = verdict.killers();
            if result.flags.contains(MutantOutcomeFlags::CACHED)
                || !is_cacheable(verdict.status(), result.timeout_cause)
                || outcome.unretried.contains(id)
                || ((key.starts_with("matrix:")
                    || key.starts_with("targets:")
                    || key.starts_with("targets-first:"))
                    && !killers.is_matrix_complete)
            {
                continue;
            }
            state.entries.insert(
                id.clone(),
                Entry {
                    key: key.clone(),
                    status: verdict.status(),
                    killing_tests: killers.killing_tests.clone(),
                    kill_matrix_complete: killers.is_matrix_complete,
                    killed_by: killers.killed_by.clone(),
                    duration_ms: result.duration_ms,
                    retried: result.flags.contains(MutantOutcomeFlags::RETRIED),
                    timeout_cause: result
                        .timeout_cause
                        .filter(|_| verdict.status() == MutantStatus::Timeout),
                    not_keyed: NOT_KEYED.iter().map(|&item| item.to_owned()).collect(),
                    generation,
                },
            );
            counts.stored += 1;
        }
        for result in outcome.overlay_results.values() {
            let (Some(key), MutantVerdict::Settled(verdict)) = (&result.cache_key, &result.verdict)
            else {
                continue;
            };
            let cacheable = verdict.status() == MutantStatus::Killed
                || (verdict.status() == MutantStatus::Survived && result.retried);
            if result.cached || !cacheable {
                continue;
            }
            state.entries.insert(
                super::scheduler::overlay_entry_id(&result.patch_sha256),
                Entry {
                    key: key.clone(),
                    status: verdict.status(),
                    killing_tests: Vec::new(),
                    kill_matrix_complete: false,
                    killed_by: verdict.killers().killed_by.clone(),
                    duration_ms: None,
                    retried: result.retried,
                    timeout_cause: None,
                    not_keyed: NOT_KEYED.iter().map(|&item| item.to_owned()).collect(),
                    generation,
                },
            );
            counts.stored += 1;
        }
        counts
    }

    /// Writes the cache file. The write goes to a temporary file first, so a
    /// reader never sees half a file.
    ///
    /// # Errors
    ///
    /// Returns the IO error as text.
    pub fn save(&self) -> Result<(), String> {
        let Ok(mut state) = self.state.lock() else {
            return Err("the result cache lock is poisoned".to_owned());
        };
        state.format_version = FORMAT_VERSION;
        state.id_epoch = fallow_engine::mutation::IdEpoch::CURRENT.0;
        state.generation += 1;
        if state.entries.len() > self.max_entries {
            let mut by_age: Vec<(u64, String)> = state
                .entries
                .iter()
                .map(|(id, entry)| (entry.generation, id.clone()))
                .collect();
            by_age.sort();
            let surplus = state.entries.len() - self.max_entries;
            for (_, id) in by_age.into_iter().take(surplus) {
                state.entries.remove(&id);
            }
        }
        let bytes = serde_json::to_vec(&*state)
            .map_err(|error| format!("cannot serialize the result cache: {error}"))?;
        if let Some(parent) = self.file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot write {}: {error}", parent.display()))?;
        }
        let temporary = self
            .file
            .with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&temporary, bytes)
            .and_then(|()| std::fs::rename(&temporary, &self.file))
            .map_err(|error| {
                let _ = std::fs::remove_file(&temporary);
                format!("cannot write {}: {error}", self.file.display())
            })
    }
}

impl ResultLookup for ResultCache {
    fn key(
        &self,
        ready: &Ready,
        mutant: &ScheduledMutant,
        tests: &[String],
        test_files: &[String],
    ) -> String {
        let mut files: Vec<&str> = test_files.iter().map(String::as_str).collect();
        files.sort_unstable();
        files.dedup();
        let mut tests: Vec<&str> = tests.iter().map(String::as_str).collect();
        tests.sort_unstable();
        let mut hasher = Sha256::new();
        feed(&mut hasher, &self.shared);
        feed(&mut hasher, &ready.runner_version);
        feed(&mut hasher, &ready.runtime_version);
        feed(&mut hasher, &mutant.id);
        feed(&mut hasher, &mutant.file);
        // An authored edit finds its place by text, so a comment or a layout
        // edit can move it to other code.
        let source = if mutant.policy == MutantPolicy::Authored {
            self.hash_of(&mutant.file)
        } else {
            self.source_hash_of(&mutant.file)
        };
        feed(&mut hasher, &source);
        hasher.update((tests.len() as u64).to_le_bytes());
        for test in tests {
            feed(&mut hasher, test);
        }
        hasher.update((files.len() as u64).to_le_bytes());
        for file in files {
            feed(&mut hasher, &self.test_digest(file));
        }
        hex(&hasher.finalize())
    }

    fn overlay_key(
        &self,
        ready: &Ready,
        file: &str,
        patch_sha256: &str,
        tests: &[String],
        test_files: &[String],
    ) -> String {
        let mut files: Vec<&str> = test_files.iter().map(String::as_str).collect();
        files.sort_unstable();
        files.dedup();
        let mut tests: Vec<&str> = tests.iter().map(String::as_str).collect();
        tests.sort_unstable();
        let mut hasher = Sha256::new();
        feed(&mut hasher, &self.shared);
        feed(&mut hasher, &ready.runner_version);
        feed(&mut hasher, &ready.runtime_version);
        feed(&mut hasher, "overlay");
        feed(&mut hasher, file);
        // The patch is a text edit, so it needs the content of the file.
        feed(&mut hasher, &self.hash_of(file));
        feed(&mut hasher, patch_sha256);
        hasher.update((tests.len() as u64).to_le_bytes());
        for test in tests {
            feed(&mut hasher, test);
        }
        hasher.update((files.len() as u64).to_le_bytes());
        for file in files {
            feed(&mut hasher, &self.test_digest(file));
        }
        hex(&hasher.finalize())
    }

    fn get(&self, mutant_id: &str, key: &str) -> Option<CachedResult> {
        let mut state = self.state.lock().ok()?;
        let generation = state.generation + 1;
        let hit = state
            .entries
            .get_mut(mutant_id)
            .filter(|entry| entry.key == key)
            .map(|entry| {
                entry.generation = generation;
                CachedResult {
                    verdict: SettledVerdict::from_store(
                        entry.status,
                        Killers {
                            killed_by: entry.killed_by.clone(),
                            killing_tests: entry.killing_tests.clone(),
                            is_matrix_complete: entry.kill_matrix_complete,
                        },
                    ),
                    duration_ms: entry.duration_ms,
                    retried: entry.retried,
                    timeout_cause: entry
                        .timeout_cause
                        .filter(|_| entry.status == MutantStatus::Timeout),
                }
            });
        drop(state);
        hit
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests;
