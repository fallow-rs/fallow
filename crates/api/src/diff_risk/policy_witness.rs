//! Changes of `boundaries`, `bannedDependencies` and `rulePacks`.
//!
//! A static comparison of two policies cannot tell whether a change allows
//! more: zones overlap, the first matching zone wins, and one ban can cover
//! the package of another. So the audit evaluates the base policy and the
//! head policy on the same head files, and compares the findings:
//!
//! - `relaxed`: a site of the head files has a finding under the base policy
//!   and no finding, or a finding of a lower severity, under the head
//!   policy. The record names the first such site as its witness.
//! - `edited`: the policy changed, and no site of the head files shows a
//!   loss. The check covers only the files that exist, not future files.
//! - `unknown`: an input of the evaluation is not available, for example a
//!   base rule pack that the base does not have, or an `extends` source that
//!   Fallow cannot read.
//!
//! A change of a rule pack file counts also when the config file does not
//! change. The audit compares the parsed JSON of each listed pack, so a
//! format change of a pack gives no record. A base policy that no source
//! sets gives no record: no change can make it less strict.

use std::path::{Component, Path, PathBuf};

use fallow_config::{FallowConfig, PlannedAnalysis, ResolvedConfig, Severity};
use fallow_engine::module_graph::relative_key_path;
use fallow_engine::project_config::{ConfigFileOptions, load_config_file};
use fallow_engine::resolved_run::{AnalysisSlot, PolicySource, ResolvedRun, resolve_policy_run};
use fallow_output::{PolicyChange, PolicyChangeClassification, PolicyWitness};
use fallow_types::results::{AnalysisResults, PolicyViolationSeverity};
use fallow_types::suppress::BANNED_DEPENDENCIES_PACK;
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use super::config_chain::{ConfigChain, Lookup};
use super::config_change::rel_path;

/// The policy keys, in record order.
const KEYS: [&str; 3] = ["boundaries", "bannedDependencies", "rulePacks"];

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

/// The family of a policy finding. It selects the record that a witness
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
            Self::BoundaryImport | Self::BoundaryCall | Self::BoundaryCoverage => {
                "boundary-violation"
            }
            Self::BannedDependency | Self::RulePack => "policy-violation",
        }
    }

    /// The group of families whose findings can stand for each other: a
    /// banned import stays forbidden when a rule pack reports it in place of
    /// `bannedDependencies`.
    const fn group(self) -> u8 {
        match self {
            Self::BoundaryImport => 0,
            Self::BoundaryCall => 1,
            Self::BoundaryCoverage => 2,
            Self::BannedDependency | Self::RulePack => 3,
        }
    }

    /// The policy keys that can cause a loss in this family, most likely
    /// first. A rule pack rule with a `zones` scope depends on the zones.
    const fn keys(self) -> &'static [&'static str] {
        match self {
            Self::BoundaryImport | Self::BoundaryCall | Self::BoundaryCoverage => &["boundaries"],
            Self::BannedDependency => &["bannedDependencies", "rulePacks", "boundaries"],
            Self::RulePack => &["rulePacks", "bannedDependencies", "boundaries"],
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
    /// The import, the call or the dependency.
    pub detail: String,
    /// `true` for `error`, `false` for `warn`.
    pub error: bool,
}

impl PolicySite {
    fn key(&self) -> (u8, &str, u32, u32) {
        (self.family.group(), self.path.as_str(), self.line, self.col)
    }
}

/// The policy sites of the dead-code results of a pass with `config`.
#[must_use]
pub fn policy_sites(results: &AnalysisResults, config: &ResolvedConfig) -> Vec<PolicySite> {
    let root = config.root.as_path();
    let boundary_error =
        |file: &Path| config.resolve_rules_for_path(file).boundary_violation == Severity::Error;
    let mut sites = Vec::new();
    for finding in &results.boundary_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryImport,
            path: relative_key_path(&violation.from_path, root),
            line: violation.line,
            col: violation.col,
            detail: format!(
                "import of `{}` ({} -> {})",
                violation.import_specifier, violation.from_zone, violation.to_zone
            ),
            error: boundary_error(&violation.from_path),
        });
    }
    for finding in &results.boundary_call_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryCall,
            path: relative_key_path(&violation.path, root),
            line: violation.line,
            col: violation.col,
            detail: format!("call of `{}` in zone {}", violation.callee, violation.zone),
            error: boundary_error(&violation.path),
        });
    }
    for finding in &results.boundary_coverage_violations {
        let violation = &finding.violation;
        sites.push(PolicySite {
            family: SiteFamily::BoundaryCoverage,
            path: relative_key_path(&violation.path, root),
            line: violation.line,
            col: violation.col,
            detail: "file outside every zone".to_owned(),
            error: boundary_error(&violation.path),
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
            detail: format!(
                "`{}` ({}/{})",
                violation.matched, violation.pack, violation.rule_id
            ),
            error: violation.severity == PolicyViolationSeverity::Error,
        });
    }
    sites
}

/// The value of one policy key on one side.
struct KeySide {
    /// `false` when a source that Fallow cannot read can set the key.
    known: bool,
    /// The value merged over the readable sources. `None` when no readable
    /// source sets the key.
    value: Option<Value>,
    /// The last readable source that sets the key.
    file: Option<PathBuf>,
}

impl KeySide {
    fn of(chain: &ConfigChain, key: &str) -> Self {
        let file = chain
            .local_sources()
            .rev()
            .find(|(_, map)| map.contains_key(key))
            .map(|(path, _)| path.to_path_buf());
        Self {
            known: chain.opaque_entries().is_empty(),
            value: merged_local(chain, key),
            file,
        }
    }
}

/// The value of `key` merged over the readable sources in merge order:
/// objects merge key by key, and another value replaces the earlier value.
fn merged_local(chain: &ConfigChain, key: &str) -> Option<Value> {
    let mut merged: Option<Value> = None;
    for (_, map) in chain.local_sources() {
        if let Some(value) = map.get(key) {
            merged = Some(match merged {
                Some(earlier) => merge(earlier, value),
                None => value.clone(),
            });
        }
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

/// One policy key that changed.
struct KeyChange {
    key: &'static str,
    base: KeySide,
    head: KeySide,
    evidence: String,
}

/// The policy keys that changed, with the base files that the evaluation
/// needs.
pub struct PolicyPlan {
    changes: Vec<KeyChange>,
    /// The text of each base config file and rule pack file, by absolute
    /// head path.
    base_files: Vec<(PathBuf, String)>,
    git_root: PathBuf,
    root: PathBuf,
    base_config: Option<PathBuf>,
    /// An `extends` source that Fallow cannot read differs between the
    /// sides, or a package change can give it other content. The copy of the
    /// base config would then read the head content of that source, so the
    /// plan gives `unknown` records without an evaluation.
    opaque_changed: bool,
}

/// The inputs of [`plan`].
pub(super) struct PlanInput<'a> {
    pub(super) base: &'a ConfigChain,
    pub(super) head: &'a ConfigChain,
    /// The canonical analysis root.
    pub(super) root: &'a Path,
    pub(super) git_root: &'a Path,
    /// Whether the change can install other content for an `npm:` source.
    pub(super) packages_changed: bool,
}

/// The plan of the policy evaluation, or `None` when no policy key changed.
/// `read_base` and `read_head` read a file of one side; `None` is a file
/// that the side does not have.
pub(super) fn plan(
    input: &PlanInput<'_>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    read_head: &mut dyn FnMut(&Path) -> Option<String>,
) -> Option<PolicyPlan> {
    let PlanInput {
        base,
        head,
        root,
        git_root,
        packages_changed,
    } = *input;
    let same_opaque = !packages_changed && base.opaque_entries() == head.opaque_entries();
    let mut changes = Vec::new();
    let mut base_packs: Vec<(PathBuf, Option<String>)> = Vec::new();
    for key in KEYS {
        let base_side = KeySide::of(base, key);
        let head_side = KeySide::of(head, key);
        // A base policy that no source sets is the least strict policy.
        if base_side.known && base_side.value.is_none() {
            continue;
        }
        let mut parts = value_changes(key, base_side.value.as_ref(), head_side.value.as_ref());
        if key == "rulePacks" {
            let packs = |side: &KeySide| -> Vec<String> {
                side.value
                    .as_ref()
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let (base_list, head_list) = (packs(&base_side), packs(&head_side));
            for pack in &base_list {
                let abs = normalize(&root.join(pack));
                let base_text = read_base(&abs);
                if head_list.contains(pack)
                    && !same_pack(base_text.as_deref(), read_head(&abs).as_deref())
                {
                    parts.push(format!("`{pack}` edited"));
                }
                base_packs.push((abs, base_text));
            }
        }
        let opaque = !same_opaque && (!base_side.known || !head_side.known);
        if opaque {
            parts.push("an `extends` source that Fallow cannot read changed".to_owned());
        }
        if parts.is_empty() {
            continue;
        }
        changes.push(KeyChange {
            key,
            evidence: format!("{key}: {}", parts.join(", ")),
            base: base_side,
            head: head_side,
        });
    }
    if changes.is_empty() {
        return None;
    }
    let mut base_files: Vec<(PathBuf, String)> = base
        .files()
        .filter_map(|file| Some((file.to_path_buf(), base.text(file)?.to_owned())))
        .collect();
    base_files.extend(
        base_packs
            .into_iter()
            .filter_map(|(abs, text)| Some((abs, text?))),
    );
    Some(PolicyPlan {
        changes,
        base_files,
        git_root: git_root.to_path_buf(),
        root: root.to_path_buf(),
        base_config: base.root().map(Path::to_path_buf),
        opaque_changed: !same_opaque
            && (!base.opaque_entries().is_empty() || !head.opaque_entries().is_empty()),
    })
}

/// The changed parts of one policy value: the changed member names of an
/// object, else the key itself.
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
        (_, None) => vec![format!("{key} removed")],
        _ => vec![format!("{key} edited")],
    }
}

/// Whether two texts of a rule pack hold the same JSON.
fn same_pack(base: Option<&str>, head: Option<&str>) -> bool {
    let parse = |text: &str| {
        fallow_config::jsonc::parse_to_value::<Value>(text.trim_start_matches('\u{feff}')).ok()
    };
    match (base, head) {
        (Some(base), Some(head)) => match (parse(base), parse(head)) {
            (Some(base), Some(head)) => base == head,
            _ => base == head,
        },
        (None, None) => true,
        _ => false,
    }
}

/// Remove `.` and `..` components without a file system access.
fn normalize(path: &Path) -> PathBuf {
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
pub fn evaluate(plan: &PolicyPlan, evaluator: Option<&dyn PolicyEvaluator>) -> Vec<PolicyChange> {
    let outcome = if plan.opaque_changed {
        Err("an `extends` source that Fallow cannot read changed".to_owned())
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
    for (abs, text) in &plan.base_files {
        let target = scratch.path().join(mirror(abs)?);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(&target, text).map_err(|err| err.to_string())?;
    }
    let root = scratch.path().join(mirror(&plan.root)?);
    std::fs::create_dir_all(&root).map_err(|err| err.to_string())?;
    let config_path = scratch.path().join(mirror(base_config)?);
    // A message names the files of the copy by their paths in the
    // repository, so the record holds no temporary path.
    let copies = [
        scratch.path().to_path_buf(),
        dunce::canonicalize(scratch.path()).unwrap_or_else(|_| scratch.path().to_path_buf()),
    ];
    let in_repo = |message: &str| {
        let repo = plan.git_root.display().to_string();
        copies.iter().fold(message.to_owned(), |text, copy| {
            text.replace(&copy.display().to_string(), &repo)
        })
    };
    let loaded = load_config_file(&root, Some(&config_path), ConfigFileOptions::default())
        .map_err(|err| format!("the base config does not load: {}", in_repo(err.message())))?;
    let base: FallowConfig = loaded.config;
    let base_sites = evaluator
        .policy_sites(Some(&PolicySource {
            config: &base,
            rule_pack_root: &root,
        }))
        .map_err(|err| format!("the base policy does not evaluate: {}", in_repo(&err)))?;
    let head_sites = evaluator
        .policy_sites(None)
        .map_err(|err| format!("the head policy does not evaluate: {err}"))?;
    Ok((base_sites, head_sites))
}

/// The record of each changed key, with the witnesses that the comparison of
/// the sites assigns to it.
fn records(
    plan: &PolicyPlan,
    base_sites: &[PolicySite],
    head_sites: &[PolicySite],
) -> Vec<PolicyChange> {
    let mut head_error: FxHashMap<(u8, &str, u32, u32), bool> = FxHashMap::default();
    for site in head_sites {
        let entry = head_error.entry(site.key()).or_insert(false);
        *entry |= site.error;
    }
    let mut lost: Vec<(&PolicySite, Option<bool>)> = base_sites
        .iter()
        .filter_map(|site| match head_error.get(&site.key()) {
            None => Some((site, None)),
            Some(&head) if site.error && !head => Some((site, Some(head))),
            Some(_) => None,
        })
        .collect();
    lost.sort_by(|(a, _), (b, _)| {
        (a.path.as_str(), a.line, a.col, a.family).cmp(&(b.path.as_str(), b.line, b.col, b.family))
    });
    lost.dedup_by(|(a, _), (b, _)| a.key() == b.key());
    let changed: Vec<&str> = plan.changes.iter().map(|change| change.key).collect();
    let mut witnesses: FxHashMap<&str, Vec<(&PolicySite, Option<bool>)>> = FxHashMap::default();
    for (site, head) in lost {
        let owner = site
            .family
            .keys()
            .iter()
            .find(|key| changed.contains(key))
            .copied()
            .unwrap_or(changed[0]);
        witnesses.entry(owner).or_default().push((site, head));
    }
    plan.changes
        .iter()
        .map(|change| match witnesses.get(change.key) {
            Some(sites) => {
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
            None => record(
                plan,
                change,
                PolicyChangeClassification::Edited,
                change.evidence.clone(),
                None,
            ),
        })
        .collect()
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
            .then(|| side.value.clone())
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

/// The `unknown` record of each policy key that the head sets, when the base
/// chain does not resolve.
pub(super) fn unresolved_base(head: &ConfigChain, root: &Path) -> Vec<PolicyChange> {
    KEYS.iter()
        .filter(|key| {
            !matches!(
                head.lookup(|map: &Map<String, Value>| map.get(**key)),
                Lookup::Unset
            )
        })
        .map(|key| {
            let head_side = KeySide::of(head, key);
            PolicyChange {
                key: (*key).to_owned(),
                base_path: None,
                head_path: head_side.file.as_deref().map(|file| rel_path(file, root)),
                before: Value::Null,
                after: head_side.value.unwrap_or(Value::Null),
                base_known: false,
                head_known: head_side.known,
                classification: PolicyChangeClassification::Unknown,
                evidence: format!("{key}: the base config does not resolve"),
                witness: None,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "policy_witness_tests.rs"]
mod tests;
