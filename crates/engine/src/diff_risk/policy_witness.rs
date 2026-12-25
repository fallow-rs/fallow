//! Changes of `boundaries`, `bannedDependencies` and `rulePacks`.
//!
//! A static comparison of two policies cannot tell whether a change allows
//! more: zones overlap, the first matching zone wins, an override wins by its
//! order, and one ban can cover the package of another. So the audit
//! evaluates the base policy and the head policy on the same head files, and
//! compares the findings:
//!
//! - `relaxed`: a site of the head files has a finding under the base policy
//!   and no finding, or a finding of a lower severity, under the head
//!   policy. The record names the first such site as its witness.
//! - `edited`: the policy changed, and no site of the head files shows a
//!   loss. The check covers only the files that exist, not future files.
//! - `unknown`: an input of the evaluation is not available, for example a
//!   base rule pack that the base does not have, or an `extends` source that
//!   Fallow cannot read and that the change can alter.
//!
//! The base pass also takes the `boundary-violation` and `policy-violation`
//! severities of `rules` and `overrides` from the base. A change of these
//! severities triggers the evaluation when the base has a policy, and gives
//! a `rules` or `overrides` record only when a site shows a loss.
//!
//! A change of a listed rule pack file counts also when the config file does
//! not change. The audit compares the parsed JSON of each changed pack, so a
//! format change gives no record. A policy key that the base does not set
//! cannot lose a finding, so its change gives an `edited` record without an
//! evaluation.

use std::path::{Component, Path, PathBuf};

use crate::module_graph::relative_key_path;
use crate::project_config::{ConfigFileOptions, load_config_file};
use crate::resolved_run::{AnalysisSlot, PolicySource, ResolvedRun, resolve_policy_run};
use fallow_config::{FallowConfig, PlannedAnalysis, ResolvedConfig, Severity};
use fallow_output::{PolicyChange, PolicyChangeClassification, PolicyWitness};
use fallow_types::results::{AnalysisResults, PolicyViolationSeverity};
use fallow_types::suppress::BANNED_DEPENDENCIES_PACK;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

use super::config_chain::{ConfigChain, Lookup};
use super::config_change::rel_path;

/// The policy keys, in record order.
const POLICY_KEYS: [&str; 3] = ["boundaries", "bannedDependencies", "rulePacks"];

/// The keys that set the severity of a policy finding.
const SEVERITY_KEYS: [&str; 2] = ["rules", "overrides"];

/// The rules of the policy findings. Each alias that the loader accepts for
/// them counts too.
const POLICY_RULES: [&str; 4] = [
    "boundary-violation",
    "boundary-coverage",
    "boundary-call-violation",
    "policy-violation",
];

/// The file extensions of a rule pack.
const PACK_EXTENSIONS: [&str; 2] = ["json", "jsonc"];

/// The surface that runs a policy pass on the head files.
pub trait PolicyEvaluator {
    /// The policy sites of a dead-code pass on the head files. `None` keeps
    /// the head policy.
    ///
    /// # Errors
    ///
    /// Returns a reason when the pass cannot run, for example when the
    /// policy does not validate.
    fn policy_sites(&self, policy: Option<&PolicySource<'_>>) -> Result<Vec<PolicySite>, String>;

    /// The folder for the copy of the base config files. The folder must be
    /// on a path from which the loader finds the `node_modules` of the
    /// project, so an `npm:` source of the base config resolves. `None`
    /// uses the temporary folder of the system.
    fn scratch_parent(&self) -> Option<&Path> {
        None
    }
}

/// The evaluator of a surface that has the resolved run of the head.
pub struct RunPolicyEvaluator<'a> {
    head: &'a ResolvedRun,
    scratch: Option<&'a Path>,
}

impl<'a> RunPolicyEvaluator<'a> {
    /// The evaluator of `head`. `scratch` is the folder for the copy of the
    /// base config files (see [`PolicyEvaluator::scratch_parent`]).
    #[must_use]
    pub const fn new(head: &'a ResolvedRun, scratch: Option<&'a Path>) -> Self {
        Self { head, scratch }
    }
}

impl PolicyEvaluator for RunPolicyEvaluator<'_> {
    fn policy_sites(&self, policy: Option<&PolicySource<'_>>) -> Result<Vec<PolicySite>, String> {
        let run = resolve_policy_run(self.head, policy).map_err(|err| err.message())?;
        let AnalysisSlot::Runs(runnable) = run.analysis(PlannedAnalysis::DeadCode) else {
            return Err("the pass does not run the dead-code analysis".to_owned());
        };
        let analysis = runnable
            .open_session()
            .analyze_dead_code()
            .map_err(|err| err.to_string())?;
        Ok(policy_sites(&analysis.results, runnable.config()))
    }

    fn scratch_parent(&self) -> Option<&Path> {
        self.scratch
    }
}

/// The family of a policy finding. It selects the records that a witness
/// belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SiteFamily {
    /// A forbidden import between zones.
    BoundaryImport,
    /// A forbidden call in a zone.
    BoundaryCall,
    /// A file that no zone covers.
    BoundaryCoverage,
    /// A banned dependency.
    BannedDependency,
    /// A rule of a rule pack.
    RulePack,
}

impl SiteFamily {
    const fn rule(self) -> &'static str {
        match self {
            Self::BoundaryImport => "boundary-violation",
            Self::BoundaryCall => "boundary-call-violation",
            Self::BoundaryCoverage => "boundary-coverage",
            Self::BannedDependency | Self::RulePack => "policy-violation",
        }
    }

    /// The keys whose change can remove a finding of this family. A rule
    /// pack rule with a `zones` scope depends on the zones.
    const fn keys(self) -> &'static [&'static str] {
        match self {
            Self::BoundaryImport | Self::BoundaryCall | Self::BoundaryCoverage => {
                &["boundaries", "rules", "overrides"]
            }
            Self::BannedDependency => &["bannedDependencies", "rules", "overrides"],
            Self::RulePack => &["rulePacks", "boundaries", "rules", "overrides"],
        }
    }
}

/// One policy finding of a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicySite {
    /// The family of the finding.
    pub family: SiteFamily,
    /// The file, relative to the analysis root with forward slashes.
    pub path: String,
    /// The 1-based line of the site.
    pub line: u32,
    /// The 0-based column of the site.
    pub col: u32,
    /// The import specifier, the callee, the binding or the package that the
    /// finding reports. Findings of other families with the same site and
    /// target stand for each other: the site stays forbidden.
    pub target: String,
    /// The finding in short form, for the record.
    pub detail: String,
    /// `true` for `error`, `false` for `warn`.
    pub error: bool,
}

impl PolicySite {
    fn key(&self) -> (&str, u32, u32, &str) {
        (
            self.path.as_str(),
            self.line,
            self.col,
            self.target.as_str(),
        )
    }
}

/// The policy sites of the dead-code results of a pass with `config`.
#[must_use]
fn policy_sites(results: &AnalysisResults, config: &ResolvedConfig) -> Vec<PolicySite> {
    let root = config.root.as_path();
    let mut sites = Vec::new();
    for finding in &results.boundary_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryImport,
            path: relative_key_path(&violation.from_path, root),
            line: violation.line,
            col: violation.col,
            target: violation.import_specifier.clone(),
            detail: format!(
                "import of `{}` ({} -> {})",
                violation.import_specifier, violation.from_zone, violation.to_zone
            ),
            error: config
                .resolve_rules_for_path(&violation.from_path)
                .boundary_violation
                == Severity::Error,
        });
    }
    for finding in &results.boundary_call_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryCall,
            path: relative_key_path(&violation.path, root),
            line: violation.line,
            col: violation.col,
            target: violation.callee.clone(),
            detail: format!("call of `{}` in zone {}", violation.callee, violation.zone),
            error: config
                .resolve_rules_for_path(&violation.path)
                .boundary_call_violation
                == Severity::Error,
        });
    }
    for finding in &results.boundary_coverage_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryCoverage,
            path: relative_key_path(&violation.path, root),
            line: violation.line,
            col: violation.col,
            target: String::new(),
            detail: "file outside every zone".to_owned(),
            error: config
                .resolve_rules_for_path(&violation.path)
                .boundary_coverage
                == Severity::Error,
        });
    }
    for finding in &results.policy_violations {
        let violation = &finding.violation;
        let family = if violation.pack == BANNED_DEPENDENCIES_PACK {
            SiteFamily::BannedDependency
        } else {
            SiteFamily::RulePack
        };
        sites.push(PolicySite {
            family,
            path: relative_key_path(&violation.path, root),
            line: violation.line,
            col: violation.col,
            target: violation.matched.clone(),
            detail: format!(
                "`{}` ({}/{})",
                violation.matched, violation.pack, violation.rule_id
            ),
            error: violation.severity == PolicyViolationSeverity::Error,
        });
    }
    sites
}

/// The value of one key on one side.
pub(super) struct KeySide {
    /// `false` when a source that Fallow cannot read can set the key.
    known: bool,
    /// The value merged over the readable sources, for a severity key only
    /// the parts that set a policy severity. `None` when no readable source
    /// sets the key.
    pub(super) value: Option<Value>,
    /// The last readable source that sets the key.
    pub(super) file: Option<PathBuf>,
    /// The value as that source spells it, for the record.
    written: Option<Value>,
}

impl KeySide {
    pub(super) fn of(chain: &ConfigChain, key: &str) -> Self {
        let last = chain
            .local_sources()
            .rev()
            .find_map(|(path, map)| Some((path.to_path_buf(), map.get(key)?.clone())));
        let (file, written) = last.unzip();
        let value = merged_local(chain, key);
        let value = match key {
            "rules" => value.and_then(|rules| policy_rules(&rules)),
            "overrides" => value.and_then(|overrides| policy_overrides(&overrides)),
            _ => value,
        };
        Self {
            known: chain.opaque_entries().is_empty(),
            value,
            file,
            written,
        }
    }

    /// Whether the side can have a policy: a readable source sets the key,
    /// or a source that Fallow cannot read can set it.
    const fn can_be_set(&self) -> bool {
        !self.known || self.value.is_some()
    }
}

/// The value of `key` merged over the readable sources in merge order, as
/// the loader merges them: objects merge key by key, and another value
/// replaces the earlier value. The loader turns each list or text form of
/// `bannedDependencies` into an object before the merge.
fn merged_local(chain: &ConfigChain, key: &str) -> Option<Value> {
    let mut merged: Option<Value> = None;
    for (_, map) in chain.local_sources() {
        let Some(value) = map.get(key) else {
            continue;
        };
        let value = if key == "bannedDependencies" {
            let mut wrapper = Value::Object(Map::from_iter([(key.to_owned(), value.clone())]));
            // A value that the loader rejects stays as it is, and the base
            // load then reports the error.
            let _ = fallow_config::canonicalize_banned_dependencies_value(&mut wrapper);
            wrapper
                .get_mut(key)
                .map_or_else(|| value.clone(), Value::take)
        } else {
            value.clone()
        };
        merged = Some(match merged {
            Some(earlier) => merge(earlier, &value),
            None => value,
        });
    }
    merged
}

fn merge(earlier: Value, later: &Value) -> Value {
    match (earlier, later) {
        (Value::Object(mut base), Value::Object(over)) => {
            for (key, value) in over {
                let next = match base.remove(key) {
                    Some(old) => merge(old, value),
                    None => value.clone(),
                };
                base.insert(key.clone(), next);
            }
            Value::Object(base)
        }
        (_, later) => later.clone(),
    }
}

fn is_policy_rule(name: &str) -> bool {
    POLICY_RULES.contains(&name)
}

/// The text of a head file inside `root`. A file outside `root`, also
/// through a symlink, or a file over the read limit reads as missing.
fn read_inside(root: &Path, abs: &Path) -> Option<String> {
    fallow_io::read_guard::read_to_string_inside(
        root,
        abs,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()
}

/// The directory that the `rulePacks` entries of `chain` are relative to:
/// the directory of its config file when that contains `root`, else `root`.
pub(super) fn pack_base<'a>(chain: &'a ConfigChain, root: &'a Path) -> &'a Path {
    chain
        .root()
        .and_then(Path::parent)
        .filter(|dir| root.starts_with(dir))
        .unwrap_or(root)
}

/// The policy severities of a `rules` object.
fn policy_rules(rules: &Value) -> Option<Value> {
    let kept: Map<String, Value> = rules
        .as_object()?
        .iter()
        .filter(|(name, _)| is_policy_rule(name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    (!kept.is_empty()).then_some(Value::Object(kept))
}

/// The entries of an `overrides` list that set a policy severity, in their
/// order, with only those severities.
fn policy_overrides(overrides: &Value) -> Option<Value> {
    let kept: Vec<Value> = overrides
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let rules = policy_rules(entry.get("rules")?)?;
            let files = entry.get("files").cloned().unwrap_or(Value::Null);
            Some(Value::Object(Map::from_iter([
                ("files".to_owned(), files),
                ("rules".to_owned(), rules),
            ])))
        })
        .collect();
    (!kept.is_empty()).then_some(Value::Array(kept))
}

/// One key that changed.
struct KeyChange {
    key: &'static str,
    base: KeySide,
    head: KeySide,
    evidence: String,
    /// The base does not set the key, so the change cannot lose a finding.
    added: bool,
}

/// The base text of a changed rule pack file, by its absolute head path.
/// `None` is a file that the base does not have.
type BasePacks = FxHashMap<PathBuf, Option<String>>;

/// The keys that changed, with the base files that the evaluation needs.
pub struct PolicyPlan {
    changes: Vec<KeyChange>,
    /// The text of each base config file, by absolute head path.
    base_configs: Vec<(PathBuf, String)>,
    /// The base text of each changed pack file.
    base_packs: BasePacks,
    git_root: PathBuf,
    root: PathBuf,
    base_config: Option<PathBuf>,
    /// An `extends` source that Fallow cannot read differs between the
    /// sides, or the change can give it other content. The copy of the base
    /// config would then read the head content of that source, so the plan
    /// gives `unknown` records without an evaluation.
    opaque_changed: Option<String>,
}

/// The inputs of [`plan`].
pub(super) struct PlanInput<'a> {
    pub(super) base: &'a ConfigChain,
    pub(super) head: &'a ConfigChain,
    /// The canonical analysis root.
    pub(super) root: &'a Path,
    pub(super) git_root: &'a Path,
    /// The absolute paths of the changed files.
    pub(super) changed_files: &'a FxHashSet<PathBuf>,
    /// Whether the change can give an `npm:` source other content.
    pub(super) packages_changed: bool,
}

/// The plan of the policy evaluation, or `None` when no key changed.
/// `read_base` reads the base text of a file; `None` is a file that the base
/// does not have.
pub(super) fn plan(
    input: &PlanInput<'_>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
) -> Option<PolicyPlan> {
    let PlanInput {
        base,
        head,
        root,
        git_root,
        changed_files,
        packages_changed,
    } = *input;
    // The paths of a policy are relative to the config directory, so an equal
    // value in another directory is another policy.
    let same_dir = pack_base(base, root) == pack_base(head, root);
    let same_opaque = !packages_changed
        && base.opaque_entries() == head.opaque_entries()
        && (same_dir || base.opaque_entries().is_empty());
    let opaque_reason = opaque_reason(base, head, root);
    let mut changes = Vec::new();
    let mut base_packs = BasePacks::default();
    for key in POLICY_KEYS {
        let base_side = KeySide::of(base, key);
        let head_side = KeySide::of(head, key);
        let mut parts = path_value_changes(key, &base_side, &head_side, same_dir);
        if key == "rulePacks" {
            let packs = changed_packs(PackScan {
                lists: [
                    (&base_side, pack_base(base, root)),
                    (&head_side, pack_base(head, root)),
                ],
                git_root,
                changed_files,
                read_base: &mut *read_base,
            });
            for (abs, base_text) in packs {
                parts.push(format!("`{}` edited", rel_path(&abs, root)));
                base_packs.insert(abs, base_text);
            }
        }
        if !same_opaque && (!base_side.known || !head_side.known) {
            parts.push(opaque_reason.clone());
        }
        if parts.is_empty() || (!base_side.can_be_set() && !head_side.can_be_set()) {
            continue;
        }
        changes.push(KeyChange {
            key,
            evidence: format!("{key}: {}", parts.join(", ")),
            added: !base_side.can_be_set(),
            base: base_side,
            head: head_side,
        });
    }
    changes.extend(severity_changes(base, head, same_dir));
    if changes.is_empty() {
        return None;
    }
    let base_configs: Vec<(PathBuf, String)> = base
        .files()
        .filter_map(|file| Some((file.to_path_buf(), base.text(file)?.to_owned())))
        .collect();
    Some(PolicyPlan {
        changes,
        base_configs,
        base_packs,
        git_root: git_root.to_path_buf(),
        root: root.to_path_buf(),
        base_config: base.root().map(Path::to_path_buf),
        opaque_changed: (!same_opaque
            && (!base.opaque_entries().is_empty() || !head.opaque_entries().is_empty()))
        .then_some(opaque_reason),
    })
}

/// The changed parts of a value with paths. `same_dir` tells whether both
/// sides have the same config directory.
fn path_value_changes(key: &str, base: &KeySide, head: &KeySide, same_dir: bool) -> Vec<String> {
    let parts = value_changes(key, base.value.as_ref(), head.value.as_ref());
    if !same_dir && parts.is_empty() && base.value.is_some() && head.value.is_some() {
        return vec!["the config directory changed".to_owned()];
    }
    parts
}

/// The changes of the policy severities, when the base has a policy.
fn severity_changes(base: &ConfigChain, head: &ConfigChain, same_dir: bool) -> Vec<KeyChange> {
    let base_has_policy = POLICY_KEYS
        .iter()
        .any(|key| KeySide::of(base, key).can_be_set());
    if !base_has_policy {
        return Vec::new();
    }
    SEVERITY_KEYS
        .into_iter()
        .filter_map(|key| {
            let base = KeySide::of(base, key);
            let head = KeySide::of(head, key);
            // `rules` has no path.
            let parts = path_value_changes(key, &base, &head, same_dir || key == "rules");
            (!parts.is_empty()).then(|| KeyChange {
                key,
                evidence: format!("{key}: {}", parts.join(", ")),
                added: false,
                base,
                head,
            })
        })
        .collect()
}

/// The reason of a change that a source without a readable text can cause,
/// with the sources of one side only, else with every source.
fn opaque_reason(base: &ConfigChain, head: &ConfigChain, root: &Path) -> String {
    let (base, head) = (base.opaque_entries(), head.opaque_entries());
    let all = || base.iter().chain(head);
    let one_side = |entry: &&String| base.contains(*entry) != head.contains(*entry);
    let mut names: Vec<&String> = all().filter(one_side).collect();
    if names.is_empty() {
        names = all().collect();
    }
    names.sort_unstable();
    names.dedup();
    let names: Vec<String> = names
        .into_iter()
        .map(|name| {
            let path = Path::new(name);
            if path.is_absolute() {
                format!("`{}`", rel_path(path, root))
            } else {
                format!("`{name}`")
            }
        })
        .collect();
    format!(
        "an `extends` source that Fallow cannot read changed: {}",
        names.join(", ")
    )
}

/// The inputs of [`changed_packs`].
struct PackScan<'a, 'r> {
    /// The `rulePacks` sides of the base and the head, each with the
    /// directory that its entries are relative to.
    lists: [(&'a KeySide, &'a Path); 2],
    git_root: &'a Path,
    changed_files: &'a FxHashSet<PathBuf>,
    read_base: &'r mut dyn FnMut(&Path) -> Option<String>,
}

/// The rule pack files whose content the change edits, with their base
/// text. A pack is a file that a readable source lists. When a source that
/// Fallow cannot read can list packs, each changed JSON file that holds a
/// rule pack is a pack too. Only a changed file can differ, so an unchanged
/// pack costs no read.
fn changed_packs(scan: PackScan<'_, '_>) -> Vec<(PathBuf, Option<String>)> {
    let mut listed: Vec<PathBuf> = scan
        .lists
        .iter()
        .filter_map(|(side, base)| Some((side.value.as_ref()?.as_array()?, base)))
        .flat_map(|(packs, base)| packs.iter().map(move |pack| (pack, base)))
        .filter_map(|(pack, base)| Some(normalize(&base.join(pack.as_str()?))))
        .collect();
    // Each base is the analysis root or a directory above it, so the
    // shorter path contains the other one.
    let [(_, base_dir), (_, head_dir)] = scan.lists;
    let packs_dir = if head_dir.starts_with(base_dir) {
        base_dir
    } else {
        head_dir
    };
    let lists_unknown = scan.lists.iter().any(|(side, _)| !side.known);
    if lists_unknown {
        let mut extra: Vec<PathBuf> = scan
            .changed_files
            .iter()
            .filter(|file| file.starts_with(packs_dir) && has_pack_extension(file))
            .cloned()
            .collect();
        extra.sort_unstable();
        listed.extend(extra);
    }
    listed.sort_unstable();
    listed.dedup();
    let read_base = scan.read_base;
    let mut packs = Vec::new();
    for abs in listed {
        // The real path follows each symlink on the way, also a symlinked
        // folder. Git stores a symlink as its link text, so the base text
        // comes from the real path. A pack that does not resolve to a file
        // of the repository always compares, so the check fails closed.
        let real = dunce::canonicalize(&abs)
            .ok()
            .filter(|real| real.starts_with(scan.git_root));
        let source = real.as_deref().unwrap_or(&abs);
        if real.is_some()
            && !scan.changed_files.contains(&abs)
            && !scan.changed_files.contains(source)
        {
            continue;
        }
        let head_text = read_inside(packs_dir, &abs);
        let base_text = read_base(source);
        let is_pack = |text: &Option<String>| {
            text.as_deref()
                .and_then(parse_json)
                .is_some_and(|value| looks_like_pack(&value))
        };
        if lists_unknown && !is_pack(&head_text) && !is_pack(&base_text) {
            continue;
        }
        if !same_pack(base_text.as_deref(), head_text.as_deref()) {
            packs.push((abs, base_text));
        }
    }
    packs
}

fn has_pack_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| PACK_EXTENSIONS.contains(&extension))
}

/// Whether a JSON value has the shape of a rule pack: a name and a list of
/// rules.
fn looks_like_pack(value: &Value) -> bool {
    value.get("name").is_some_and(Value::is_string)
        && value.get("rules").is_some_and(Value::is_array)
}

fn parse_json(text: &str) -> Option<Value> {
    fallow_config::jsonc::parse_to_value::<Value>(text.trim_start_matches('\u{feff}')).ok()
}

/// Whether two texts of a rule pack hold the same JSON.
fn same_pack(base: Option<&str>, head: Option<&str>) -> bool {
    match (base, head) {
        (Some(base), Some(head)) => match (parse_json(base), parse_json(head)) {
            (Some(base), Some(head)) => base == head,
            _ => base == head,
        },
        (None, None) => true,
        _ => false,
    }
}

/// The changed parts of one value: the changed member names of an object,
/// else the key itself.
fn value_changes(key: &str, base: Option<&Value>, head: Option<&Value>) -> Vec<String> {
    if base == head {
        return Vec::new();
    }
    match (base, head) {
        (Some(Value::Object(base)), Some(Value::Object(head))) => {
            let mut names: Vec<&String> = base.keys().chain(head.keys()).collect();
            names.sort_unstable();
            names.dedup();
            names
                .into_iter()
                .filter(|name| base.get(*name) != head.get(*name))
                .map(|name| match (base.get(name), head.get(name)) {
                    (Some(_), None) => format!("- {name}"),
                    (None, Some(_)) => format!("+ {name}"),
                    _ => format!("{key}.{name} edited"),
                })
                .collect()
        }
        (None, Some(_)) => vec![format!("{key} added")],
        (_, None) => vec![format!("{key} removed")],
        _ => vec![format!("{key} edited")],
    }
}

/// Remove `.` and `..` components without a file system access.
pub(super) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The records of a plan: each changed key evaluated with `evaluator`.
/// Without an evaluator, each record is `unknown`.
pub(crate) fn evaluate(
    plan: &PolicyPlan,
    evaluator: Option<&dyn PolicyEvaluator>,
) -> Vec<PolicyChange> {
    let needs_evaluation = plan.changes.iter().any(|change| !change.added);
    let outcome = if !needs_evaluation {
        Ok((Vec::new(), Vec::new()))
    } else if let Some(reason) = &plan.opaque_changed {
        Err(reason.clone())
    } else {
        evaluator
            .ok_or_else(|| "the surface does not evaluate the policy".to_owned())
            .and_then(|evaluator| sites_of_both(plan, evaluator))
    };
    match outcome {
        Ok((base_sites, head_sites)) => records(plan, &base_sites, &head_sites),
        Err(reason) => plan
            .changes
            .iter()
            .map(|change| {
                if change.added {
                    return record(
                        plan,
                        change,
                        PolicyChangeClassification::Edited,
                        change.evidence.clone(),
                        None,
                    );
                }
                record(
                    plan,
                    change,
                    PolicyChangeClassification::Unknown,
                    format!("{}: {reason}", change.key),
                    None,
                )
            })
            .collect(),
    }
}

/// The sites of the base policy and of the head policy on the head files.
fn sites_of_both(
    plan: &PolicyPlan,
    evaluator: &dyn PolicyEvaluator,
) -> Result<(Vec<PolicySite>, Vec<PolicySite>), String> {
    let base_config = plan
        .base_config
        .as_deref()
        .ok_or_else(|| "the base has no config file".to_owned())?;
    let mirror = |abs: &Path| -> Result<PathBuf, String> {
        abs.strip_prefix(&plan.git_root)
            .map(Path::to_path_buf)
            .map_err(|_| format!("`{}` is outside the repository", abs.display()))
    };
    let scratch = match evaluator.scratch_parent() {
        Some(parent) => {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
            tempfile::Builder::new()
                .prefix("policy-base-")
                .tempdir_in(parent)
        }
        None => tempfile::Builder::new()
            .prefix("fallow-policy-base-")
            .tempdir(),
    }
    .map_err(|err| format!("cannot create a folder for the base config: {err}"))?;
    let write = |abs: &Path, text: &str| -> Result<(), String> {
        let target = scratch.path().join(mirror(abs)?);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(&target, text).map_err(|err| err.to_string())
    };
    for (abs, text) in &plan.base_configs {
        write(abs, text)?;
    }
    let copy = dunce::canonicalize(scratch.path()).unwrap_or_else(|_| scratch.path().to_path_buf());
    let root = copy.join(mirror(&plan.root)?);
    std::fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    let config_path = copy.join(mirror(base_config)?);
    // A message names the files of the copy by their paths in the
    // repository, so the record holds no temporary path.
    let copies = [copy.as_path(), scratch.path()];
    let in_repo = |message: &str| {
        let repo = plan.git_root.display().to_string();
        copies.iter().fold(message.to_owned(), |text, copy| {
            text.replace(&copy.display().to_string(), &repo)
        })
    };
    let loaded = load_config_file(&root, Some(&config_path), ConfigFileOptions::default())
        .map_err(|err| format!("the base config does not load: {}", in_repo(err.message())))?;
    let mut base: FallowConfig = loaded.config;
    let in_repo_path = |path: &Path| {
        path.strip_prefix(&copy)
            .map_or_else(|_| path.to_path_buf(), |rel| plan.git_root.join(rel))
    };
    // The loader gives an absolute path in the copy to each pack of a config
    // above the analysis root. The globs of the packs apply to the head
    // files, so their base is the config directory in the repository.
    let pack_dir = base.paths.config_root.clone().unwrap_or(root);
    let pack_dir_in_repo = in_repo_path(&pack_dir);
    if let Some(config_root) = &mut base.paths.config_root {
        config_root.clone_from(&pack_dir_in_repo);
    }
    // The packs of the base list: a changed pack gets its base text, and an
    // unchanged pack has the same text in the head tree. A pack that the
    // base does not have stays out, so the base pass reports it as missing.
    for pack in &mut base.rule_packs {
        let fallow_config::RulePackRef::Path(pack_path) = pack else {
            continue;
        };
        let abs = in_repo_path(&normalize(&pack_dir.join(&*pack_path)));
        let text = match plan.base_packs.get(&abs) {
            Some(text) => text.clone(),
            None => read_inside(&pack_dir_in_repo, &abs),
        };
        if let Some(text) = text {
            write(&abs, &text)?;
        }
        if let Ok(rel) = abs.strip_prefix(&plan.git_root) {
            *pack_path = copy.join(rel).to_string_lossy().replace('\\', "/");
        }
    }
    let base_sites = evaluator
        .policy_sites(Some(&PolicySource {
            config: &base,
            rule_pack_root: &pack_dir,
        }))
        .map_err(|err| format!("the base policy does not evaluate: {}", in_repo(&err)))?;
    let head_sites = evaluator
        .policy_sites(None)
        .map_err(|err| format!("the head policy does not evaluate: {err}"))?;
    Ok((base_sites, head_sites))
}

/// A site that loses its finding, with the head severity: `None` when the
/// head policy allows the site, `Some(false)` for a `warn`.
type Loss<'a> = (&'a PolicySite, Option<bool>);

/// The record of each changed key, with the witnesses that the comparison of
/// the sites assigns to it. A witness goes to each changed key that can
/// remove its finding.
fn records(
    plan: &PolicyPlan,
    base_sites: &[PolicySite],
    head_sites: &[PolicySite],
) -> Vec<PolicyChange> {
    let mut head_error: FxHashMap<(&str, u32, u32, &str), bool> = FxHashMap::default();
    for site in head_sites {
        let entry = head_error.entry(site.key()).or_insert(false);
        *entry |= site.error;
    }
    let mut lost: Vec<Loss<'_>> = base_sites
        .iter()
        .filter_map(|site| match head_error.get(&site.key()) {
            None => Some((site, None)),
            Some(&head) if site.error && !head => Some((site, Some(head))),
            Some(_) => None,
        })
        .collect();
    fallow_types::sort_rows(&mut lost, |(a, _), (b, _)| {
        (a.key(), a.family, !a.error).cmp(&(b.key(), b.family, !b.error))
    });
    lost.dedup_by(|(a, _), (b, _)| a.key() == b.key());
    let changed: Vec<&str> = plan
        .changes
        .iter()
        .filter(|change| !change.added)
        .map(|change| change.key)
        .collect();
    let mut witnesses: FxHashMap<&str, Vec<Loss<'_>>> = FxHashMap::default();
    for (site, head) in lost {
        let owners: Vec<&str> = site
            .family
            .keys()
            .iter()
            .copied()
            .filter(|key| changed.contains(key))
            .collect();
        let owners = if owners.is_empty() {
            changed.first().copied().into_iter().collect()
        } else {
            owners
        };
        for owner in owners {
            witnesses.entry(owner).or_default().push((site, head));
        }
    }
    plan.changes
        .iter()
        .filter_map(|change| match witnesses.get(change.key) {
            Some(sites) => Some(relaxed(plan, change, sites)),
            // A severity key gives a record only for a loss: the rule
            // severity scan reports its other changes.
            None if SEVERITY_KEYS.contains(&change.key) => None,
            None => Some(record(
                plan,
                change,
                PolicyChangeClassification::Edited,
                change.evidence.clone(),
                None,
            )),
        })
        .collect()
}

fn relaxed(plan: &PolicyPlan, change: &KeyChange, sites: &[Loss<'_>]) -> PolicyChange {
    let (site, head) = sites[0];
    let severity = |error: bool| if error { "error" } else { "warn" }.to_owned();
    let witness = PolicyWitness {
        rule: site.family.rule().to_owned(),
        path: site.path.clone(),
        line: site.line,
        col: site.col,
        detail: site.detail.clone(),
        base_severity: severity(site.error),
        head_severity: head.map(severity),
        sites: u32::try_from(sites.len()).unwrap_or(u32::MAX),
    };
    let loss = match head {
        None => "allows",
        Some(_) => "lowers the severity of",
    };
    let evidence = format!(
        "{}; the head policy {loss} {} at {}:{}",
        change.evidence, site.detail, site.path, site.line
    );
    record(
        plan,
        change,
        PolicyChangeClassification::Relaxed,
        evidence,
        Some(witness),
    )
}

fn record(
    plan: &PolicyPlan,
    change: &KeyChange,
    classification: PolicyChangeClassification,
    evidence: String,
    witness: Option<PolicyWitness>,
) -> PolicyChange {
    let value = |side: &KeySide| {
        side.known
            .then(|| side.written.clone())
            .flatten()
            .unwrap_or(Value::Null)
    };
    PolicyChange {
        key: change.key.to_owned(),
        base_path: change
            .base
            .file
            .as_deref()
            .map(|file| rel_path(file, &plan.root)),
        head_path: change
            .head
            .file
            .as_deref()
            .map(|file| rel_path(file, &plan.root)),
        before: value(&change.base),
        after: value(&change.head),
        base_known: change.base.known,
        head_known: change.head.known,
        classification,
        evidence,
        witness,
    }
}

/// The `unknown` records when the config of one side does not resolve. `file`
/// is the config file of that side. The other side is `known`, and a policy
/// key that it sets gets a record. `rulePacks` always gets one, because the
/// side that does not resolve can set it.
pub(super) fn unresolved(
    known: Option<&ConfigChain>,
    side: &str,
    file: &Path,
    root: &Path,
) -> Vec<PolicyChange> {
    let file = rel_path(file, root);
    POLICY_KEYS
        .iter()
        .filter(|key| {
            **key == "rulePacks"
                || known.is_some_and(|head| {
                    !matches!(
                        head.lookup(|map: &Map<String, Value>| map.get(**key)),
                        Lookup::Unset
                    )
                })
        })
        .map(|key| {
            let head_side = known.map(|head| KeySide::of(head, key));
            PolicyChange {
                key: (*key).to_owned(),
                base_path: (side == "base").then(|| file.clone()),
                head_path: match &head_side {
                    Some(head) => head.file.as_deref().map(|file| rel_path(file, root)),
                    None => Some(file.clone()),
                },
                before: Value::Null,
                head_known: head_side.as_ref().is_some_and(|head| head.known),
                after: head_side
                    .and_then(|head| head.written)
                    .unwrap_or(Value::Null),
                base_known: false,
                classification: PolicyChangeClassification::Unknown,
                evidence: format!("{key}: the {side} config `{file}` does not resolve"),
                witness: None,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "policy_witness_tests.rs"]
mod tests;
