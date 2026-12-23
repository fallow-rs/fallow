//! The Fallow variables of each GitLab job, across included files, parent jobs
//! and global defaults.

use super::{line_of, support::yaml::YamlNode};
use rustc_hash::{FxHashMap, FxHashSet};

/// A variable with the place that sets it.
pub(super) struct Setting {
    /// The job that sets the variable, or `None` for a global default.
    pub job: Option<String>,
    pub path: String,
    pub line: usize,
    /// The string value, or `None` for another type.
    pub value: Option<String>,
}

type Variables = FxHashMap<String, Setting>;

/// Add the variables of a node. The root file is scanned first and overrides
/// included variables, even with an empty value.
fn collect_variables(
    found: &mut Variables,
    source: &str,
    path: &str,
    name: Option<&str>,
    node: YamlNode<'_>,
) {
    let vars = node.get("variables").and_then(|vars| vars.as_mapping());
    for (key, value) in vars.into_iter().flat_map(|vars| vars.iter()) {
        let Some(key) = key.as_str().filter(|key| key.starts_with("FALLOW_")) else {
            continue;
        };
        found.entry(key.to_owned()).or_insert_with(|| Setting {
            job: name.map(str::to_owned),
            path: path.to_owned(),
            line: value
                .byte_range()
                .map_or(1, |span| line_of(source, span.start)),
            value: value
                .get("value")
                .unwrap_or(value)
                .as_str()
                .map(str::to_owned),
        });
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
}

#[derive(Default)]
pub(super) struct Jobs {
    globals: Variables,
    pub jobs: FxHashMap<String, Job>,
    /// The names in the order of the source.
    pub order: Vec<String>,
}

impl Jobs {
    pub(super) fn collect(&mut self, source: &str, path: &str, root: YamlNode<'_>) {
        collect_variables(&mut self.globals, source, path, None, root);
        let Some(mapping) = root.as_mapping() else {
            return;
        };
        for (key, node) in mapping.iter() {
            let Some(name) = key.as_str() else { continue };
            if node.get("variables").is_none()
                && node.get("extends").is_none()
                && node.get("inherit").is_none()
            {
                continue;
            }
            let job = self.jobs.entry(name.to_owned()).or_insert_with(|| {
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
                }
            });
            collect_variables(&mut job.vars, source, path, Some(name), node);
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
            let Some(job) = self.jobs.get(parent) else {
                continue;
            };
            chain.push(job);
            if let Some(parents) = &job.parents {
                pending.extend(parents.iter().map(String::as_str));
            }
        }
        Resolved {
            chain,
            globals: &self.globals,
        }
    }

    /// The names that another job extends.
    pub(super) fn parents(&self) -> FxHashSet<&str> {
        self.jobs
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
    globals: &'a Variables,
}

impl<'a> Resolved<'a> {
    /// Global defaults apply only after all parent jobs.
    pub(super) fn get(&self, name: &str) -> Option<&'a Setting> {
        self.chain
            .iter()
            .find_map(|job| job.vars.get(name))
            .or_else(|| {
                self.globals.get(name).filter(|_| {
                    self.chain
                        .iter()
                        .find_map(|job| job.inherit.as_ref())
                        .is_none_or(|inherit| inherit.allows(name))
                })
            })
    }
}
