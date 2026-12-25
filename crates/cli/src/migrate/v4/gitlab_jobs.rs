//! The Fallow variables of each GitLab job, across included files, parent jobs
//! and global defaults.

use super::unused_inputs::current_name;
use super::{line_of, support::yaml::YamlNode};
use rustc_hash::{FxHashMap, FxHashSet};

/// A variable with the place that sets it.
pub(super) struct Setting {
    /// The job that sets the variable, or `None` for a global default.
    pub job: Option<String>,
    pub path: String,
    pub line: usize,
    /// The text of a scalar value.
    pub value: Option<String>,
}

/// The settings by their version 4 name.
type Variables = FxHashMap<String, Setting>;

/// A matrix entry can hold a list of values for a variable. GitLab starts one
/// job for each combination, so the values of two variables are independent.
type MatrixEntry = FxHashMap<String, Vec<Setting>>;

/// The place of a `variables` mapping.
#[derive(Clone, Copy)]
struct Site<'a> {
    source: &'a str,
    path: &'a str,
    job: Option<&'a str>,
}

impl Site<'_> {
    fn setting(self, value: YamlNode<'_>, scalar: YamlNode<'_>) -> Setting {
        Setting {
            job: self.job.map(str::to_owned),
            path: self.path.to_owned(),
            line: value
                .byte_range()
                .map_or(1, |span| line_of(self.source, span.start)),
            value: scalar.scalar_text().map(str::to_owned),
        }
    }

    /// Add the variables of a node. The root file is scanned first and
    /// overrides included variables, even with an empty value.
    fn collect(self, found: &mut Variables, node: YamlNode<'_>) {
        for (key, value) in fallow_entries(node.get("variables")) {
            found
                .entry(current_name(key).to_owned())
                .or_insert_with(|| self.setting(value, value.get("value").unwrap_or(value)));
        }
    }

    /// The variables of each rule that can start a job. GitLab uses the first
    /// rule that matches, so no rule after an unconditional one applies.
    fn rules(self, node: YamlNode<'_>) -> Option<Vec<Variables>> {
        let mut rules = node.get("rules")?.as_sequence().into_iter().flatten();
        let Some(mut rule) = rules.next() else {
            return Some(vec![Variables::default()]);
        };
        let mut sets: Vec<Variables> = Vec::new();
        loop {
            if rule.get("when").and_then(|when| when.as_str()) != Some("never") {
                let mut vars = Variables::default();
                self.collect(&mut vars, rule);
                if !vars.is_empty() || sets.iter().all(|set| !set.is_empty()) {
                    sets.push(vars);
                }
            }
            let conditional = rule.as_mapping().is_none_or(|rule| {
                ["if", "changes", "exists"]
                    .iter()
                    .any(|key| rule.contains_key(key))
            });
            match rules.next().filter(|_| conditional) {
                Some(next) => rule = next,
                None => return Some(sets),
            }
        }
    }

    fn matrix(self, node: YamlNode<'_>) -> Option<Vec<MatrixEntry>> {
        let parallel = node.get("parallel")?;
        let Some(entries) = parallel
            .get("matrix")
            .and_then(|matrix| matrix.as_sequence())
        else {
            return Some(vec![MatrixEntry::default()]);
        };
        let mut sets: Vec<MatrixEntry> = Vec::new();
        for entry in entries {
            let mut vars = MatrixEntry::default();
            for (key, value) in fallow_entries(Some(entry)) {
                let values = value.as_sequence().map_or_else(
                    || vec![self.setting(value, value)],
                    |items| items.map(|item| self.setting(item, item)).collect(),
                );
                vars.entry(current_name(key).to_owned()).or_insert(values);
            }
            if !vars.is_empty() || sets.iter().all(|set| !set.is_empty()) {
                sets.push(vars);
            }
        }
        Some(sets)
    }
}

/// Whether a script runs the script of the Fallow template, by its file name
/// or by a `!reference`.
fn calls_template(script: YamlNode<'_>) -> bool {
    if let Some(text) = script.as_str() {
        return text.contains("fallow-run.sh");
    }
    script.as_sequence().is_some_and(|items| {
        let items: Vec<_> = items.collect();
        items.first().and_then(|item| item.as_str()) == Some(".fallow")
            || items.into_iter().any(calls_template)
    })
}

/// The Fallow variables of a mapping. A version 3 name comes after all version 4
/// names, because the version 4 name wins.
fn fallow_entries(vars: Option<YamlNode<'_>>) -> Vec<(&str, YamlNode<'_>)> {
    let mut entries: Vec<_> = vars
        .and_then(|vars| vars.as_mapping())
        .into_iter()
        .flat_map(|vars| vars.iter())
        .filter_map(|(key, value)| Some((key.as_str()?, value)))
        .filter(|(key, _)| key.starts_with("FALLOW_"))
        .collect();
    entries.sort_by_key(|(key, _)| current_name(key) != *key);
    entries
}

/// The global defaults that a job reads.
enum Inherit {
    All(bool),
    Names(Vec<String>),
}

impl Inherit {
    fn new(selection: YamlNode<'_>) -> Self {
        selection.as_sequence().map_or_else(
            || Self::All(selection.as_bool() != Some(false)),
            |names| {
                Self::Names(
                    names
                        .filter_map(|name| name.as_str().map(str::to_owned))
                        .collect(),
                )
            },
        )
    }

    fn allows(&self, name: &str) -> bool {
        match self {
            Self::All(all) => *all,
            Self::Names(names) => names.iter().any(|item| item == name),
        }
    }
}

pub(super) struct Job {
    pub location: String,
    pub parents: Option<Vec<String>>,
    inherit: Option<Inherit>,
    vars: Variables,
    /// `variables: null` removes the variables of the parents.
    drops_variables: bool,
    rules: Option<Vec<Variables>>,
    matrix: Option<Vec<MatrixEntry>>,
    /// Whether the script of this job runs the template.
    calls_template: Option<bool>,
    /// The job sets or inherits variables.
    pub has_variables: bool,
}

#[derive(Default)]
pub(super) struct Jobs {
    globals: Variables,
    workflow: Option<Vec<Variables>>,
    pub by_name: FxHashMap<String, Job>,
    /// The names in the order of the source.
    pub order: Vec<String>,
    /// The variables of a rule that sets none.
    empty: Variables,
    empty_entry: MatrixEntry,
}

impl Jobs {
    pub(super) fn collect(&mut self, source: &str, path: &str, root: YamlNode<'_>) {
        let global = Site {
            source,
            path,
            job: None,
        };
        global.collect(&mut self.globals, root);
        if self.workflow.is_none() {
            self.workflow = root.get("workflow").and_then(|node| global.rules(node));
        }
        let Some(mapping) = root.as_mapping() else {
            return;
        };
        for (key, node) in mapping.iter() {
            let Some(name) = key.as_str() else { continue };
            if node.as_mapping().is_none() {
                continue;
            }
            let job = self.by_name.entry(name.to_owned()).or_insert_with(|| {
                self.order.push(name.to_owned());
                Job {
                    location: String::new(),
                    parents: None,
                    inherit: None,
                    vars: Variables::default(),
                    drops_variables: false,
                    rules: None,
                    matrix: None,
                    calls_template: None,
                    has_variables: false,
                }
            });
            if !job.has_variables
                && ["variables", "extends", "inherit"]
                    .iter()
                    .any(|key| node.get(key).is_some())
            {
                job.has_variables = true;
                let site = node
                    .get("variables")
                    .and_then(|v| v.get("FALLOW_COMMAND"))
                    .unwrap_or(key);
                let line = site
                    .byte_range()
                    .map_or(1, |span| line_of(source, span.start));
                job.location = format!("{path}:{line}");
            }
            let site = Site {
                job: Some(name),
                ..global
            };
            if !job.drops_variables {
                site.collect(&mut job.vars, node);
                job.drops_variables = node.get("variables").is_some_and(YamlNode::is_null);
            }
            if job.calls_template.is_none() {
                job.calls_template = node.get("script").map(calls_template);
            }
            if job.rules.is_none() {
                job.rules = site.rules(node);
            }
            if job.matrix.is_none() {
                job.matrix = site.matrix(node);
            }
            if job.parents.is_none()
                && let Some(parents) = node.get("extends")
            {
                job.parents = Some(parents.as_sequence().map_or_else(
                    || parents.as_str().into_iter().map(str::to_owned).collect(),
                    |items| {
                        items
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    },
                ));
            }
            if job.inherit.is_none() {
                job.inherit = node
                    .get("inherit")
                    .and_then(|v| v.get("variables"))
                    .map(Inherit::new);
            }
        }
    }

    /// A job after all its parents. The last parent wins.
    pub(super) fn resolve<'a>(&'a self, name: &'a str) -> Resolved<'a> {
        let mut pending = vec![name];
        let mut seen = FxHashSet::default();
        let mut chain = Vec::new();
        while let Some(parent) = pending.pop() {
            if !seen.insert(parent) {
                continue;
            }
            let Some(job) = self.by_name.get(parent) else {
                continue;
            };
            chain.push(job);
            if let Some(parents) = &job.parents {
                pending.extend(parents.iter().map(String::as_str));
            }
        }
        Resolved { chain, jobs: self }
    }

    /// The names that another job extends.
    pub(super) fn parents(&self) -> FxHashSet<&str> {
        self.by_name
            .values()
            .filter_map(|job| job.parents.as_ref())
            .flatten()
            .map(String::as_str)
            .collect()
    }
}

/// A job, then its parents from the highest to the lowest precedence.
pub(super) struct Resolved<'a> {
    chain: Vec<&'a Job>,
    jobs: &'a Jobs,
}

impl<'a> Resolved<'a> {
    fn in_jobs(&self, name: &str) -> Option<&'a Setting> {
        let last = self.chain.iter().position(|job| job.drops_variables);
        self.chain[..last.map_or(self.chain.len(), |last| last + 1)]
            .iter()
            .find_map(|job| job.vars.get(name))
    }

    /// Global defaults apply only after all parent jobs.
    fn in_globals(&self, name: &str, workflow: &'a Variables) -> Option<&'a Setting> {
        self.chain
            .iter()
            .find_map(|job| job.inherit.as_ref())
            .is_none_or(|inherit| inherit.allows(name))
            .then(|| workflow.get(name).or_else(|| self.jobs.globals.get(name)))?
    }

    pub(super) fn get(&self, name: &str) -> Option<&'a Setting> {
        self.in_jobs(name)
            .or_else(|| self.in_globals(name, &self.jobs.empty))
    }

    /// Whether the job runs the script of the Fallow template. A parent from
    /// a file that is not available can extend the template. Such a job counts
    /// when it selects a command itself.
    pub(super) fn runs_template(&self) -> bool {
        if let Some(calls) = self.chain.iter().find_map(|job| job.calls_template) {
            return calls;
        }
        let mut parents = self
            .chain
            .iter()
            .filter_map(|job| job.parents.as_ref())
            .flatten();
        parents.clone().any(|name| name == ".fallow")
            || (parents.any(|name| !self.jobs.by_name.contains_key(name))
                && self.in_jobs("FALLOW_COMMAND").is_some())
    }

    /// Each combination of a workflow rule, a job rule and a matrix entry.
    pub(super) fn runs<'r>(&'r self) -> impl Iterator<Item = Run<'r, 'a>> {
        let none = std::slice::from_ref(&self.jobs.empty);
        let entry = std::slice::from_ref(&self.jobs.empty_entry);
        let rules = self.chain.iter().find_map(|job| job.rules.as_deref());
        let matrix = self.chain.iter().find_map(|job| job.matrix.as_deref());
        let workflow = self.jobs.workflow.as_deref().unwrap_or(none);
        workflow.iter().flat_map(move |workflow| {
            rules.unwrap_or(none).iter().flat_map(move |rule| {
                matrix.unwrap_or(entry).iter().map(move |matrix| Run {
                    job: self,
                    has_rules: rules.is_some(),
                    workflow,
                    rule,
                    matrix,
                })
            })
        })
    }
}

/// The variables of a job when it starts.
pub(super) struct Run<'r, 'a> {
    job: &'r Resolved<'a>,
    has_rules: bool,
    workflow: &'a Variables,
    rule: &'a Variables,
    matrix: &'a MatrixEntry,
}

impl<'a> Run<'_, 'a> {
    /// The possible values of a variable. Only a matrix gives more than one.
    pub(super) fn values(&self, name: &str) -> &'a [Setting] {
        if let Some(setting) = self.rule.get(name) {
            return std::slice::from_ref(setting);
        }
        if let Some(settings) = self.matrix.get(name) {
            return settings;
        }
        self.job
            .in_jobs(name)
            .or_else(|| self.job.in_globals(name, self.workflow))
            .map_or(&[], std::slice::from_ref)
    }

    /// Whether the value depends on the workflow rule. A job rule can exclude
    /// the branches of that rule, and the migration does not read conditions.
    pub(super) fn is_uncertain(&self, name: &str) -> bool {
        self.has_rules
            && !self.rule.contains_key(name)
            && !self.matrix.contains_key(name)
            && self.job.in_jobs(name).is_none()
            && self
                .job
                .jobs
                .workflow
                .iter()
                .flatten()
                .any(|vars| vars.contains_key(name))
    }
}
