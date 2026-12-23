//! The Fallow variables of each GitLab job, across included files, parent jobs
//! and global defaults.

use super::{line_of, support::yaml::YamlNode};
use rustc_hash::{FxHashMap, FxHashSet};

/// A variable with the place that sets it.
#[derive(Clone)]
pub(super) struct Setting {
    /// The job that sets the variable, or `None` for a global default.
    pub job: Option<String>,
    pub path: String,
    pub line: usize,
    /// The text of a scalar value.
    pub value: Option<String>,
}

type Variables = FxHashMap<String, Setting>;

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
                .entry(key.to_owned())
                .or_insert_with(|| self.setting(value, value.get("value").unwrap_or(value)));
        }
    }

    /// The variables that each rule sets. A rule with `when: never` starts no
    /// job.
    fn rules(self, node: YamlNode<'_>) -> Option<Vec<Variables>> {
        let mut sets = Vec::new();
        for rule in node.get("rules")?.as_sequence()? {
            if rule.get("when").and_then(|when| when.as_str()) == Some("never") {
                continue;
            }
            let mut vars = Variables::default();
            self.collect(&mut vars, rule);
            add_set(&mut sets, vars);
        }
        Some(sets)
    }

    /// The variables of each matrix job. An entry can hold a list of values
    /// for a variable, and GitLab starts one job for each combination.
    fn matrix(self, node: YamlNode<'_>) -> Option<Vec<Variables>> {
        let mut sets = Vec::new();
        for entry in node.get("parallel")?.get("matrix")?.as_sequence()? {
            let mut combinations = vec![Variables::default()];
            for (key, value) in fallow_entries(Some(entry)) {
                let values: Vec<_> = value
                    .as_sequence()
                    .map_or_else(|| vec![value], Iterator::collect);
                combinations = combinations
                    .iter()
                    .flat_map(|vars| {
                        values.iter().map(|value| {
                            let mut vars = vars.clone();
                            vars.insert(key.to_owned(), self.setting(*value, *value));
                            vars
                        })
                    })
                    .collect();
            }
            for vars in combinations {
                add_set(&mut sets, vars);
            }
        }
        Some(sets)
    }
}

fn fallow_entries(vars: Option<YamlNode<'_>>) -> impl Iterator<Item = (&str, YamlNode<'_>)> {
    vars.and_then(|vars| vars.as_mapping())
        .into_iter()
        .flat_map(|vars| vars.iter())
        .filter_map(|(key, value)| Some((key.as_str()?, value)))
        .filter(|(key, _)| key.starts_with("FALLOW_"))
}

/// Sets without a Fallow variable are equal, so one of them is enough.
fn add_set(sets: &mut Vec<Variables>, vars: Variables) {
    if !vars.is_empty() || sets.iter().all(|set| !set.is_empty()) {
        sets.push(vars);
    }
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
    rules: Option<Vec<Variables>>,
    matrix: Option<Vec<Variables>>,
}

#[derive(Default)]
pub(super) struct Jobs {
    globals: Variables,
    workflow: Option<Vec<Variables>>,
    /// Each top-level key, also of a job without variables.
    names: FxHashSet<String>,
    pub by_name: FxHashMap<String, Job>,
    /// The names in the order of the source.
    pub order: Vec<String>,
    /// The variables of a rule that sets none.
    empty: Variables,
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
            self.names.insert(name.to_owned());
            if node.get("variables").is_none()
                && node.get("extends").is_none()
                && node.get("inherit").is_none()
            {
                continue;
            }
            let job = self.by_name.entry(name.to_owned()).or_insert_with(|| {
                self.order.push(name.to_owned());
                let site = node
                    .get("variables")
                    .and_then(|v| v.get("FALLOW_COMMAND"))
                    .unwrap_or(key);
                let line = site
                    .byte_range()
                    .map_or(1, |span| line_of(source, span.start));
                Job {
                    location: format!("{path}:{line}"),
                    parents: None,
                    inherit: None,
                    vars: Variables::default(),
                    rules: None,
                    matrix: None,
                }
            });
            let site = Site {
                job: Some(name),
                ..global
            };
            site.collect(&mut job.vars, node);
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
        self.chain.iter().find_map(|job| job.vars.get(name))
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
        let mut parents = self
            .chain
            .iter()
            .filter_map(|job| job.parents.as_ref())
            .flatten();
        parents.clone().any(|name| name == ".fallow")
            || (parents.any(|name| !self.jobs.names.contains(name))
                && self.in_jobs("FALLOW_COMMAND").is_some())
    }

    /// Each combination of a workflow rule, a job rule and a matrix entry.
    pub(super) fn runs<'r>(&'r self) -> impl Iterator<Item = Run<'r, 'a>> {
        let none = std::slice::from_ref(&self.jobs.empty);
        let rules = self.chain.iter().find_map(|job| job.rules.as_deref());
        let matrix = self.chain.iter().find_map(|job| job.matrix.as_deref());
        let workflow = self.jobs.workflow.as_deref().unwrap_or(none);
        workflow.iter().flat_map(move |workflow| {
            rules.unwrap_or(none).iter().flat_map(move |rule| {
                matrix.unwrap_or(none).iter().map(move |matrix| Run {
                    job: self,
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
    workflow: &'a Variables,
    rule: &'a Variables,
    matrix: &'a Variables,
}

impl<'a> Run<'_, 'a> {
    pub(super) fn get(&self, name: &str) -> Option<&'a Setting> {
        self.rule
            .get(name)
            .or_else(|| self.matrix.get(name))
            .or_else(|| self.job.in_jobs(name))
            .or_else(|| self.job.in_globals(name, self.workflow))
    }
}
