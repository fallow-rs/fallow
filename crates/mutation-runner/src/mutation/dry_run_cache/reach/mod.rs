//! The reach record of each test file, and the rule that leaves a test file
//! out of the dry run.
//!
//! A run with reach selection probes each script file that a dry-run test
//! file reaches (see `fallow_mutation::instrument_with_probes`). After the dry
//! run, the record of each test file holds:
//!
//! - the environment part of its key: the result cache key without the
//!   reached files and the support files, the runner and runtime versions and
//!   capabilities, and the shared part of the dry-run key;
//! - the digest of the runner config modules and the files that they load
//!   (see `MutationPlan::config_support_files`). The runner loads them in its
//!   main process, where no probe records, so the record holds their content;
//! - a snapshot of each reached file of the run: the key of its outline, or
//!   the hash of its content for a file without probes;
//! - the probe ids that its tests gave, and the probe ids of its dry-run
//!   share outside each test (a module load, a hook). The probe ids outside
//!   each test belong to each file of the share.
//!
//! A later run leaves test file T out of the dry run only when each of these
//! holds:
//!
//! 1. T has a record, the environment part is equal, and the runner config
//!    digest is equal. The setup files and the files that they reach count
//!    as files that T reaches.
//! 2. Each file that T reaches now is in the snapshot, and each probe id of
//!    the record names a file of the snapshot.
//! 3. For each such file F: F is equal to the snapshot; or F has probes and T
//!    did not load F; or F has probes and T runs the same code of F (see
//!    `same_run`: equal module code and import sources, each entered
//!    function unchanged under its key, no changed binding that module code
//!    or an entered function names, and no changed export that code of T in
//!    another module can read, see the `readers` module; and no new or
//!    removed export name when a file that T runs has two or more
//!    `export * from` statements). A file without probes must be equal.
//! 4. No mutant of the run is in module code of a file that T loaded, in a
//!    function that T entered, or in a file without probes that T reaches. A
//!    mutant in a pure variable declarator counts only when module code or a
//!    function that T entered names the variable, or code of T can read the
//!    export of that name: T runs the declarator when
//!    it loads the module, but no code of T reads the value.
//!
//! Each other case keeps T. With an equal environment, equal module code of
//! each loaded file, equal entered functions and equal values of each name
//! that this code reads, T runs the code of the recorded run until it enters
//! a function that changed. The record shows that T entered no such
//! function, so T runs no changed code and, by rule 4, no mutant. The rule
//! assumes that a test gives the same run for the same inputs. It has the
//! limits of the result cache: dynamic imports
//! that the module graph does not resolve, and files that a test reads.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fallow_engine::mutation::{MutationPlan, Outline, OutlineBody, probe_key};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::{Xxh3, xxh3_64};

use super::super::scheduler::{KeptBy, ReachSelection, ShareProbes};
use readers::{Loaded, Reader, Readers};

mod readers;

/// The most snapshots that the store keeps. An entry whose snapshot is gone
/// has no record.
const MAX_SNAPSHOTS: usize = 16;

/// Why a test file stays in the dry run. The names are the keys of the
/// `kept` counts of the report. The order of the variants is the order of
/// the report, the same as `KEPT_REASON_TEXTS` of the human report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeepReason {
    /// The store has no complete record of the test file.
    NoRecord,
    /// The test file, its config or the runner changed.
    Environment,
    /// A runner config module or a file that it reaches changed.
    RunnerConfigChanged,
    /// The test file reaches a file that the record does not hold.
    NewReachFile,
    /// The record names a file that the snapshot does not hold.
    UnknownLoadedFile,
    /// A file without probes that the test file reaches changed.
    ChangedFileWithoutProbes,
    /// The code outside the function bodies of a loaded file changed.
    ChangedSkeleton,
    /// A function that the test file entered changed.
    ChangedEnteredFunction,
    /// An import or a declaration changed that module code or a function
    /// that the test file entered names.
    ChangedBinding,
    /// A mutant is outside each function body of a loaded file.
    MutantInLoadedCode,
    /// The test file is the one kept loader of a mutant in a pure
    /// declarator that no other kept file is known to run.
    LoadsMutatedDeclarator,
    /// A mutant is in a function body that the test file entered.
    MutantInEnteredFunction,
    /// A mutant is in a file without probes that the test file reaches.
    MutantInFileWithoutProbes,
}

impl KeepReason {
    /// The report name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NoRecord => "no-record",
            Self::Environment => "environment",
            Self::RunnerConfigChanged => "runner-config-changed",
            Self::NewReachFile => "new-reach-file",
            Self::UnknownLoadedFile => "unknown-loaded-file",
            Self::ChangedFileWithoutProbes => "changed-file-without-probes",
            Self::ChangedSkeleton => "changed-skeleton",
            Self::ChangedEnteredFunction => "changed-entered-function",
            Self::ChangedBinding => "changed-binding",
            Self::MutantInLoadedCode => "mutant-in-loaded-code",
            Self::MutantInEnteredFunction => "mutant-in-entered-function",
            Self::MutantInFileWithoutProbes => "mutant-in-file-without-probes",
            Self::LoadsMutatedDeclarator => "loads-mutated-declarator",
        }
    }
}

/// The first cause that keeps a test file: the reason and, when the reason
/// has one, the changed item. The rule stops at the first failed check, so a
/// test file that more than one change keeps gives only the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct KeepCause {
    reason: KeepReason,
    /// Boxed, so a `Result` of the rule stays small on the path that drops
    /// the file.
    item: Option<Box<KeptBy>>,
}

impl From<KeepReason> for KeepCause {
    fn from(reason: KeepReason) -> Self {
        Self { reason, item: None }
    }
}

impl KeepCause {
    /// A cause whose changed item is the file at `path`.
    fn at(reason: KeepReason, path: &str) -> Self {
        Self {
            reason,
            item: Some(Box::new(KeptBy {
                reason: reason.name(),
                file: path.to_owned(),
                ..KeptBy::default()
            })),
        }
    }

    /// Sets the changed name of the item.
    fn named(mut self, name: &str) -> Self {
        if let Some(item) = &mut self.item {
            item.name = Some(name.to_owned());
        }
        self
    }

    /// Sets the code that reads the changed name.
    fn via(mut self, reader: Reader<'_>) -> Self {
        if let Some(item) = &mut self.item {
            match reader {
                Reader::File(path) => item.via = Some(path.to_owned()),
                Reader::Then => item.rule = Some("then-export"),
            }
        }
        self
    }
}

/// The reached files of one run: path to fact key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Snapshot {
    files: BTreeMap<String, String>,
    generation: u64,
}

/// The record of one test file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReachEntry {
    env: String,
    config: String,
    snapshot: String,
    statics: String,
    entered: Vec<String>,
    generation: u64,
}

/// The reach records of the store file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ReachStore {
    #[serde(default)]
    snapshots: BTreeMap<String, Snapshot>,
    /// The outline of each fact key of a file with probes.
    #[serde(default)]
    outlines: BTreeMap<String, Outline>,
    /// The probe ids outside each test of one share, by hash.
    #[serde(default)]
    statics: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    tests: BTreeMap<String, ReachEntry>,
}

/// The fact of one file in the current run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fact {
    /// `o<hex>` for a file with probes, `c<hex>` for a file without, `-` for
    /// a file that does not exist.
    key: String,
    outline: Option<Outline>,
}

/// The fact key of a file with probes: the hash of its whole outline, so a
/// change of any part (a binding, a key, a reference) changes the key.
fn outline_key(outline: &Outline) -> String {
    let text = serde_json::to_vec(outline).unwrap_or_default();
    format!("o{:016x}", xxh3_64(&text))
}

fn hash_ids<'a>(ids: impl Iterator<Item = &'a String>) -> String {
    let mut hasher = Xxh3::new();
    for id in ids {
        hasher.update(&(id.len() as u64).to_le_bytes());
        hasher.update(id.as_bytes());
    }
    format!("{:016x}", hasher.digest())
}

/// The facts of the current run that the rule reads.
#[derive(Debug)]
pub struct ReachFacts {
    root: PathBuf,
    /// The outline of each file that the plan probed.
    probed: FxHashMap<String, Outline>,
    /// The files that each dry-run test file reaches.
    reach: FxHashMap<String, Vec<String>>,
    /// The reached files of each dry-run test file, in one sorted list.
    reach_files: Vec<String>,
    /// The spans of the mutants of each file.
    mutants: FxHashMap<String, Vec<(u32, u32)>>,
    /// The id of the first mutant of the plan at each file and span.
    mutant_ids: FxHashMap<(String, (u32, u32)), String>,
    /// The runner config modules and the files that they reach.
    config_files: Vec<String>,
    /// The setup files (outside `config_files`) and the files that they reach.
    setup_files: rustc_hash::FxHashSet<String>,
    facts: Mutex<FxHashMap<String, Fact>>,
    /// The outline on disk of each file without probes that a rule read.
    disk: Mutex<FxHashMap<String, Option<Arc<Outline>>>>,
}

impl ReachFacts {
    /// The facts of `plan`, a plan with probes, under `root`.
    #[must_use]
    pub fn new(root: &Path, plan: &MutationPlan) -> Self {
        let probed = plan
            .probes
            .as_ref()
            .map(|probes| {
                probes
                    .files
                    .iter()
                    .map(|(path, file)| (path.clone(), file.outline.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // Each test worker loads the setup files and their reach.
        let config: rustc_hash::FxHashSet<&str> = plan
            .config_support_files
            .iter()
            .map(String::as_str)
            .collect();
        let setup: Vec<String> = plan
            .setup_support_files
            .iter()
            .filter(|path| !config.contains(path.as_str()))
            .cloned()
            .collect();
        let reach = plan
            .test_files
            .iter()
            .map(|test| {
                let mut files: Vec<String> = plan
                    .test_file_reach
                    .get(test)
                    .into_iter()
                    .flatten()
                    .filter_map(|&index| plan.reach_files.get(index as usize).cloned())
                    .chain(setup.iter().cloned())
                    .collect();
                files.sort_unstable();
                files.dedup();
                (test.clone(), files)
            })
            .collect();
        let mut reach_files: Vec<String> = plan.reach_files.iter().chain(&setup).cloned().collect();
        reach_files.sort_unstable();
        reach_files.dedup();
        let mut mutants: FxHashMap<String, Vec<(u32, u32)>> = FxHashMap::default();
        let mut mutant_ids = FxHashMap::default();
        for mutant in &plan.mutants {
            mutants
                .entry(mutant.file.clone())
                .or_default()
                .push(mutant.mutant.span);
            // Two mutants can share a span (two replacements of one
            // literal). The first of the plan names the span.
            mutant_ids
                .entry((mutant.file.clone(), mutant.mutant.span))
                .or_insert_with(|| mutant.mutant.id.0.clone());
        }
        Self {
            root: root.to_path_buf(),
            probed,
            reach,
            reach_files,
            mutants,
            mutant_ids,
            config_files: plan.config_support_files.clone(),
            setup_files: setup.into_iter().collect(),
            facts: Mutex::new(FxHashMap::default()),
            disk: Mutex::new(FxHashMap::default()),
        }
    }

    /// The runner config modules and the files that they reach.
    pub(super) fn config_files(&self) -> &[String] {
        &self.config_files
    }

    /// Facts for a test: the outline of each probed file, the reach of each
    /// test file, and the mutant spans of each file. The id of a mutant is
    /// `<file>@<start>`.
    #[cfg(test)]
    fn from_parts(
        root: &Path,
        probed: FxHashMap<String, Outline>,
        reach: FxHashMap<String, Vec<String>>,
        mutants: FxHashMap<String, Vec<(u32, u32)>>,
    ) -> Self {
        let mut reach_files: Vec<String> = reach.values().flatten().cloned().collect();
        reach_files.sort_unstable();
        reach_files.dedup();
        let mutant_ids = mutants
            .iter()
            .flat_map(|(file, spans)| {
                spans
                    .iter()
                    .map(move |&span| ((file.clone(), span), format!("{file}@{}", span.0)))
            })
            .collect();
        Self {
            root: root.to_path_buf(),
            probed,
            reach,
            reach_files,
            mutants,
            mutant_ids,
            config_files: Vec::new(),
            setup_files: rustc_hash::FxHashSet::default(),
            facts: Mutex::new(FxHashMap::default()),
            disk: Mutex::new(FxHashMap::default()),
        }
    }

    /// Marks `paths` as setup files (and their reach) in test facts.
    #[cfg(test)]
    fn with_setup_files(mut self, paths: &[&str]) -> Self {
        self.setup_files = paths.iter().map(|path| (*path).to_owned()).collect();
        self
    }

    fn fact(&self, path: &str) -> Fact {
        if let Some(fact) = self
            .facts
            .lock()
            .ok()
            .and_then(|facts| facts.get(path).cloned())
        {
            return fact;
        }
        let fact = self.read_fact(path);
        if let Ok(mut facts) = self.facts.lock() {
            facts.insert(path.to_owned(), fact.clone());
        }
        fact
    }

    fn read_fact(&self, path: &str) -> Fact {
        if let Some(outline) = self.probed.get(path) {
            return Fact {
                key: outline_key(outline),
                outline: Some(outline.clone()),
            };
        }
        let Ok(bytes) = fallow_io::read_guard::read_regular_file(self.root.join(path)) else {
            return Fact {
                key: "-".to_owned(),
                outline: None,
            };
        };
        Fact {
            key: format!("c{:016x}", xxh3_64(&bytes)),
            outline: None,
        }
    }

    /// The outline of `path` for a file that the run did not probe but that
    /// a record names. Only a script file has one.
    fn outline_on_disk(&self, path: &str) -> Option<Outline> {
        let source = fallow_io::read_guard::read_regular_text(self.root.join(path)).ok()?;
        fallow_engine::mutation::outline_source(&source, path)
    }

    /// [`Self::outline_on_disk`] with a cache, for the files without probes
    /// that the export rule reads once for each test file.
    fn disk_outline(&self, path: &str) -> Option<Arc<Outline>> {
        if let Some(outline) = self
            .disk
            .lock()
            .ok()
            .and_then(|disk| disk.get(path).cloned())
        {
            return outline;
        }
        let outline = self
            .probed
            .get(path)
            .cloned()
            .or_else(|| self.outline_on_disk(path))
            .map(Arc::new);
        if let Ok(mut disk) = self.disk.lock() {
            disk.insert(path.to_owned(), outline.clone());
        }
        outline
    }
}

/// Checks that a test file that loaded a file with the `recorded` outline,
/// and that entered the `entered` functions of it, runs the same code of the
/// file in its `current` outline:
///
/// - the module code and the import sources are equal;
/// - each entered function has the same text under the same key;
/// - each binding that changed (an import or a pure declaration) is named by
///   no module code and by no entered function, and a new binding does not
///   take a name that the recorded text already used (a global);
/// - each export that changed (an exported binding or a re-export, also a
///   new or a removed one) is read by no code that the test file runs in
///   another module (see [`readers`]);
/// - no export name is new or removed when a file that the test file runs
///   has two or more `export * from` statements (see
///   [`Readers::star_merger`]).
fn same_run(
    path: &str,
    recorded: &Outline,
    current: &Outline,
    entered: &[&OutlineBody],
    readers: &Readers<'_, '_>,
) -> Result<(), KeepCause> {
    if recorded.skeleton != current.skeleton {
        return Err(KeepCause::at(KeepReason::ChangedSkeleton, path));
    }
    if recorded.exports != current.exports
        && let Some(merger) = readers.star_merger()
    {
        let mut cause = KeepCause::at(KeepReason::ChangedBinding, path);
        if let Some(item) = &mut cause.item {
            item.via = Some(merger.to_owned());
            item.rule = Some("export-star-clash");
        }
        return Err(cause);
    }
    for body in entered {
        let same = current
            .function(&body.key)
            .is_some_and(|ordinal| current.bodies[ordinal].hash == body.hash);
        if !same {
            return Err(KeepCause::at(KeepReason::ChangedEnteredFunction, path).named(&body.key));
        }
    }
    if let Some(cause) = changed_binding_cause(path, recorded, current, entered, readers) {
        return Err(cause);
    }
    let reexports: BTreeSet<&String> = recorded
        .reexports
        .keys()
        .chain(current.reexports.keys())
        .collect();
    for name in reexports {
        if recorded.reexports.get(name) == current.reexports.get(name) {
            continue;
        }
        if let Some(reader) = readers.reader(name) {
            return Err(KeepCause::at(KeepReason::ChangedBinding, path)
                .named(name)
                .via(reader));
        }
    }
    Ok(())
}

/// The keep cause for the first changed binding of `path` that code of the
/// test file can observe, or `None` when no changed binding is observable.
fn changed_binding_cause(
    path: &str,
    recorded: &Outline,
    current: &Outline,
    entered: &[&OutlineBody],
    readers: &Readers<'_, '_>,
) -> Option<KeepCause> {
    let names: BTreeSet<&String> = recorded
        .bindings
        .keys()
        .chain(current.bindings.keys())
        .collect();
    let opaque_local =
        recorded.skeleton_loads || current.skeleton_loads || entered.iter().any(|body| body.loads);
    let named = |list: &[String], name: &String| list.binary_search(name).is_ok();
    for name in names {
        if recorded.bindings.get(name) == current.bindings.get(name) {
            continue;
        }
        let used = opaque_local
            || named(&recorded.skeleton_refs, name)
            || named(&current.skeleton_refs, name)
            || entered.iter().any(|body| named(&body.refs, name))
            || (!recorded.bindings.contains_key(name) && named(&recorded.refs, name));
        let cause = || KeepCause::at(KeepReason::ChangedBinding, path).named(name);
        if used {
            return Some(cause().via(Reader::File(path)));
        }
        if (recorded.exports_name(name) || current.exports_name(name))
            && let Some(reader) = readers.reader(name)
        {
            return Some(cause().via(reader));
        }
    }
    None
}

/// True when a test file that loaded a file with `outline` and entered the
/// `entered` functions of it can observe a mutant at `span` outside each
/// function body. A mutant in a pure variable declarator runs when the module
/// loads, and only code that reads the name sees its value: module code that
/// names it, an entered function that names it, or, for an export, code in
/// another module that can read it. Each other mutant outside a function
/// body runs as module code.
fn observes_declarator(
    outline: &Outline,
    entered: &[&OutlineBody],
    span: (u32, u32),
    readers: &Readers<'_, '_>,
) -> bool {
    let Some(name) = outline.declarator_of(span) else {
        return true;
    };
    let named = |list: &[String]| {
        list.binary_search_by(|item| item.as_str().cmp(name))
            .is_ok()
    };
    outline.skeleton_loads
        || entered.iter().any(|body| body.loads)
        || named(&outline.skeleton_refs)
        || entered.iter().any(|body| named(&body.refs))
        || (outline.exports_name(name) && readers.reader(name).is_some())
}

/// The kind of one reached file of a test file.
enum Visit<'s> {
    /// A file with probes that the test file loaded.
    Loaded(Box<Loaded<'s>>),
    /// An unchanged file without probes.
    WithoutProbes,
    /// A file with probes that the test file did not load.
    NotLoaded,
}

/// Checks that the test file runs the same code of the loaded `file` at
/// `path`, and that it runs no mutant of it. Adds to `unobserved` each
/// mutant in a pure declarator whose value the test file never reads.
fn check_loaded(
    facts: &ReachFacts,
    path: &str,
    file: &Loaded<'_>,
    readers: &Readers<'_, '_>,
    unobserved: &mut Vec<(String, (u32, u32))>,
) -> Result<(), KeepCause> {
    let (outline, entered) = (&file.current, &file.entered);
    if file.changed {
        same_run(path, file.recorded, outline, entered, readers)?;
    }
    let mutants = facts
        .mutants
        .get(path)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let entered_keys: BTreeSet<&str> = entered.iter().map(|body| body.key.as_str()).collect();
    for &span in mutants {
        match outline.body_of(span) {
            None if observes_declarator(outline, entered, span, readers) => {
                let cause = KeepCause::at(KeepReason::MutantInLoadedCode, path);
                return Err(match outline.declarator_of(span) {
                    Some(name) => cause.named(name),
                    None => cause,
                });
            }
            None => unobserved.push((path.to_owned(), span)),
            Some(ordinal) if entered_keys.contains(outline.bodies[ordinal].key.as_str()) => {
                return Err(KeepCause::at(KeepReason::MutantInEnteredFunction, path)
                    .named(&outline.bodies[ordinal].key));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The probe ids of one file in a record: the module probe and the entered
/// ordinals.
#[derive(Debug, Default)]
struct FileProbes {
    loaded: bool,
    entered: BTreeSet<usize>,
}

fn group_probes<'a>(
    ids: impl Iterator<Item = &'a String>,
) -> Option<FxHashMap<&'a str, FileProbes>> {
    let mut groups: FxHashMap<&str, FileProbes> = FxHashMap::default();
    for id in ids {
        let (key, part) = id.strip_prefix('r')?.split_once('.')?;
        let group = groups.entry(key).or_default();
        group.loaded = true;
        if part != "m" {
            group.entered.insert(part.parse().ok()?);
        }
    }
    Some(groups)
}

/// Checks a file whose execution is not tracked by worker probes: an edit or
/// mutant keeps the test file, and an unchanged file stays an unprobed reader.
fn check_unprobed<'s>(
    old: &str,
    current_key: &str,
    path: &str,
    mutants: &[(u32, u32)],
) -> Result<Visit<'s>, KeepCause> {
    if old != current_key {
        return Err(KeepCause::at(KeepReason::ChangedFileWithoutProbes, path));
    }
    if !mutants.is_empty() {
        return Err(KeepCause::at(KeepReason::MutantInFileWithoutProbes, path));
    }
    Ok(Visit::WithoutProbes)
}

impl ReachStore {
    /// Decides for `test_file` with the environment part `env` and the
    /// runner config digest `config`.
    #[cfg(test)]
    pub(super) fn decide(
        &self,
        facts: &ReachFacts,
        test_file: &str,
        (env, config): (&str, &str),
    ) -> Result<(), KeepReason> {
        self.decide_cause(facts, test_file, (env, config))
            .map_err(|cause| cause.reason)
    }

    /// [`Self::decide`] with the changed item of the cause.
    #[cfg(test)]
    fn decide_cause(
        &self,
        facts: &ReachFacts,
        test_file: &str,
        (env, config): (&str, &str),
    ) -> Result<(), KeepCause> {
        self.decide_with(facts, test_file, (env, config), &mut Vec::new())
    }

    /// Decides for `test_file` with the environment part `env` and the
    /// runner config digest `config`, and adds to `unobserved` each mutant in
    /// a pure declarator of a file that the test file loads but whose value
    /// it never reads.
    fn decide_with(
        &self,
        facts: &ReachFacts,
        test_file: &str,
        (env, config): (&str, &str),
        unobserved: &mut Vec<(String, (u32, u32))>,
    ) -> Result<(), KeepCause> {
        let entry = self.tests.get(test_file).ok_or(KeepReason::NoRecord)?;
        let snapshot = self
            .snapshots
            .get(&entry.snapshot)
            .ok_or(KeepReason::NoRecord)?;
        let statics = self
            .statics
            .get(&entry.statics)
            .ok_or(KeepReason::NoRecord)?;
        if entry.env != env {
            return Err(KeepReason::Environment.into());
        }
        if entry.config != config {
            return Err(KeepReason::RunnerConfigChanged.into());
        }
        let groups = group_probes(entry.entered.iter().chain(statics))
            .ok_or(KeepReason::UnknownLoadedFile)?;
        let by_key: FxHashMap<String, &str> = snapshot
            .files
            .keys()
            .map(|path| (probe_key(path), path.as_str()))
            .collect();
        let mut files: BTreeSet<&str> = BTreeSet::new();
        for key in groups.keys() {
            files.insert(by_key.get(*key).ok_or(KeepReason::UnknownLoadedFile)?);
        }
        let reach = facts
            .reach
            .get(test_file)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for path in reach {
            if !snapshot.files.contains_key(path) {
                return Err(KeepCause::at(KeepReason::NewReachFile, path));
            }
            files.insert(path);
        }
        let mut loaded: Vec<(&str, Loaded<'_>)> = Vec::new();
        let mut unprobed = vec![test_file];
        for path in files {
            let probes = groups.get(probe_key(path).as_str());
            match self.check_file(facts, snapshot, path, probes)? {
                Visit::Loaded(file) => loaded.push((path, *file)),
                Visit::WithoutProbes if readers::may_run_code(path) => unprobed.push(path),
                Visit::WithoutProbes | Visit::NotLoaded => {}
            }
        }
        let (paths, loaded): (Vec<&str>, Vec<Loaded<'_>>) = loaded.into_iter().unzip();
        let outline = |path: &str| facts.disk_outline(path);
        let readers = Readers {
            loaded: &loaded,
            paths: &paths,
            unprobed,
            outline: &outline,
        };
        for (&path, file) in paths.iter().zip(&loaded) {
            check_loaded(facts, path, file, &readers, unobserved)?;
        }
        Ok(())
    }

    /// Checks the parts of `path` that need no other file, and gives the
    /// facts of a loaded file with probes for [`check_loaded`].
    fn check_file<'s>(
        &'s self,
        facts: &ReachFacts,
        snapshot: &Snapshot,
        path: &str,
        probes: Option<&FileProbes>,
    ) -> Result<Visit<'s>, KeepCause> {
        let Some(old) = snapshot.files.get(path) else {
            return Err(KeepCause::at(KeepReason::NewReachFile, path));
        };
        let current = facts.fact(path);
        let mutants = facts
            .mutants
            .get(path)
            .map(Vec::as_slice)
            .unwrap_or_default();
        if !old.starts_with('o') {
            return check_unprobed(old, &current.key, path, mutants);
        }
        let Some(probes) = probes.filter(|probes| probes.loaded) else {
            // A setup file (or a file in its reach) whose module probe did not
            // fire can still have run without worker probes, for example before
            // the companion setup installed the runtime or in the main process.
            if facts.setup_files.contains(path) {
                return check_unprobed(old, &current.key, path, mutants);
            }
            // The test file did not load the file. A change of the file
            // reaches it only through code that it runs and that changed.
            return Ok(Visit::NotLoaded);
        };
        let recorded = self.outlines.get(old).ok_or(KeepReason::NoRecord)?;
        let entered: Vec<&OutlineBody> = probes
            .entered
            .iter()
            .map(|&ordinal| recorded.bodies.get(ordinal))
            .collect::<Option<_>>()
            .ok_or(KeepReason::UnknownLoadedFile)?;
        let outline = match current.outline {
            Some(outline) => outline,
            None if current.key == *old => recorded.clone(),
            None => facts
                .outline_on_disk(path)
                .ok_or_else(|| KeepCause::at(KeepReason::ChangedFileWithoutProbes, path))?,
        };
        Ok(Visit::Loaded(Box::new(Loaded {
            recorded,
            current: outline,
            entered,
            changed: current.key != *old,
        })))
    }

    /// Selects the files of `dry_files` that the dry run can leave out.
    pub(super) fn select(
        &self,
        facts: &ReachFacts,
        dry_files: &[String],
        (env, config): (impl Fn(&str) -> String, &str),
    ) -> ReachSelection {
        let mut selection = ReachSelection::default();
        let mut kept_by: BTreeMap<(KeepReason, KeptBy), usize> = BTreeMap::new();
        // Each mutant in a pure declarator that a dropped file loads, with
        // the first such file.
        let mut loaders: BTreeMap<(String, (u32, u32)), String> = BTreeMap::new();
        for test_file in dry_files {
            let mut unobserved = Vec::new();
            match self.decide_with(facts, test_file, (&env(test_file), config), &mut unobserved) {
                Ok(()) => {
                    selection.dropped.push(test_file.clone());
                    for mutant in unobserved {
                        loaders.entry(mutant).or_insert_with(|| test_file.clone());
                    }
                }
                Err(cause) => {
                    *selection
                        .kept
                        .entry(cause.reason.name().to_owned())
                        .or_default() += 1;
                    if let Some(item) = cause.item {
                        *kept_by.entry((cause.reason, *item)).or_default() += 1;
                    }
                }
            }
        }
        // A dropped file still runs such a mutant when it loads the module,
        // so the full run counts it as covered. One loader stays for each,
        // so the mutant keeps a covering test and its verdict. The cause of a
        // loader is the first such mutant.
        let mut keep: BTreeMap<String, (String, (u32, u32))> = BTreeMap::new();
        for (mutant, loader) in loaders {
            keep.entry(loader).or_insert(mutant);
        }
        if !keep.is_empty() {
            selection.dropped.retain(|file| !keep.contains_key(file));
            let reason = KeepReason::LoadsMutatedDeclarator;
            *selection.kept.entry(reason.name().to_owned()).or_default() += keep.len();
            for (path, span) in keep.into_values() {
                let mutant_id = facts.mutant_ids.get(&(path.clone(), span)).cloned();
                let item = KeptBy {
                    reason: reason.name(),
                    file: path,
                    mutant_id,
                    ..KeptBy::default()
                };
                *kept_by.entry((reason, item)).or_default() += 1;
            }
        }
        selection.kept_by = kept_by
            .into_iter()
            .map(|((_, item), count)| (item, count))
            .collect();
        selection
            .kept_by
            .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        selection.dropped.sort_unstable();
        selection
    }

    /// Records the probes of `shares`. A test file of a failed share part, or
    /// of a run whose workers keep modules between test files, loses its
    /// record. `complete` is false for such a run.
    pub(super) fn record(
        &mut self,
        facts: &ReachFacts,
        shares: &[ShareProbes],
        complete: bool,
        (env, config): (impl Fn(&str) -> String, &str),
        generation: u64,
    ) -> usize {
        let files: BTreeMap<String, String> = facts
            .reach_files
            .iter()
            .map(|path| {
                let fact = facts.fact(path);
                if let Some(outline) = &fact.outline {
                    self.outlines.insert(fact.key.clone(), outline.clone());
                }
                (path.clone(), fact.key)
            })
            .collect();
        let snapshot = hash_ids(files.iter().flat_map(<[&String; 2]>::from));
        let mut recorded = 0;
        for share in shares {
            let statics = hash_ids(share.statics.iter());
            for test_file in &share.files {
                if !complete || share.failed.contains(test_file) {
                    self.tests.remove(test_file);
                    continue;
                }
                let entered = share
                    .entered
                    .get(test_file)
                    .map(|ids| ids.iter().cloned().collect())
                    .unwrap_or_default();
                self.tests.insert(
                    test_file.clone(),
                    ReachEntry {
                        env: env(test_file),
                        config: config.to_owned(),
                        snapshot: snapshot.clone(),
                        statics: statics.clone(),
                        entered,
                        generation,
                    },
                );
                recorded += 1;
            }
            self.statics
                .entry(statics)
                .or_insert_with(|| share.statics.iter().cloned().collect());
        }
        if recorded > 0 {
            self.snapshots
                .insert(snapshot, Snapshot { files, generation });
        }
        recorded
    }

    /// Drops the records of the oldest entries above `max_entries`, the
    /// oldest snapshots above [`MAX_SNAPSHOTS`], and each part that no
    /// entry names.
    pub(super) fn prune(&mut self, max_entries: usize) {
        if self.tests.len() > max_entries {
            let mut by_age: Vec<(u64, String)> = self
                .tests
                .iter()
                .map(|(file, entry)| (entry.generation, file.clone()))
                .collect();
            by_age.sort();
            let surplus = self.tests.len() - max_entries;
            for (_, file) in by_age.into_iter().take(surplus) {
                self.tests.remove(&file);
            }
        }
        if self.snapshots.len() > MAX_SNAPSHOTS {
            let mut by_age: Vec<(u64, String)> = self
                .snapshots
                .iter()
                .map(|(id, snapshot)| (snapshot.generation, id.clone()))
                .collect();
            by_age.sort();
            let surplus = self.snapshots.len() - MAX_SNAPSHOTS;
            for (_, id) in by_age.into_iter().take(surplus) {
                self.snapshots.remove(&id);
            }
        }
        let snapshots = &self.snapshots;
        self.tests
            .retain(|_, entry| snapshots.contains_key(&entry.snapshot));
        let named_statics: BTreeSet<&String> =
            self.tests.values().map(|entry| &entry.statics).collect();
        self.statics.retain(|id, _| named_statics.contains(id));
        let named_outlines: BTreeSet<&String> = self
            .snapshots
            .values()
            .flat_map(|snapshot| snapshot.files.values())
            .collect();
        self.outlines.retain(|key, _| named_outlines.contains(key));
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests;
