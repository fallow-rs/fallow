//! Resolve job variables before rewriting any arguments shared through GitLab includes or parents.

use super::{line_of, support::yaml::YamlNode};
use rustc_hash::{FxHashMap, FxHashSet};

pub(super) fn has_audit_flags(args: &str) -> bool {
    args.split_whitespace().any(|word| {
        matches!(
            word,
            "--fail-on-warnings" | "--no-fail-on-warnings" | "--fail-on-issues" | "--ci"
        )
    })
}

struct Setting {
    job: Option<String>,
    path: String,
    line: usize,
    enabled: bool,
}

impl Setting {
    fn origin(&self) -> String {
        self.job.as_ref().map_or_else(
            || "global variables".to_owned(),
            |name| format!("parent job `{name}`"),
        )
    }
}

#[derive(Default)]
struct Variables {
    command: Option<Setting>,
    args: Option<Setting>,
}

impl Variables {
    fn collect(&mut self, source: &str, path: &str, name: Option<&str>, node: YamlNode<'_>) {
        let Some(vars) = node.get("variables") else {
            return;
        };
        let setting = |key, test: fn(&str) -> bool| {
            let value = vars.get(key)?;
            let scalar = value.get("value").unwrap_or(value);
            Some(Setting {
                job: name.map(str::to_owned),
                path: path.to_owned(),
                line: value
                    .byte_range()
                    .map_or(1, |span| line_of(source, span.start)),
                enabled: scalar.as_str().is_some_and(test),
            })
        };
        // The root file is scanned first and overrides included variables, even with an empty value.
        self.command = self
            .command
            .take()
            .or_else(|| setting("FALLOW_COMMAND", |v| v == "audit"));
        self.args = self
            .args
            .take()
            .or_else(|| setting("FALLOW_ARGS", has_audit_flags));
    }
}

struct Job {
    location: String,
    parents: Option<Vec<String>>,
    inherit: Option<[bool; 2]>,
    vars: Variables,
}

fn inherit(selection: YamlNode<'_>) -> [bool; 2] {
    ["FALLOW_COMMAND", "FALLOW_ARGS"].map(|name| {
        selection.as_bool() != Some(false)
            && selection
                .as_sequence()
                .is_none_or(|mut keys| keys.any(|key| key.as_str() == Some(name)))
    })
}

pub(super) enum ArgumentUse {
    Shared(&'static str),
    Local(String),
}

pub(super) type SharedArgs = FxHashMap<usize, ArgumentUse>;

#[derive(Default)]
pub(super) struct AuditJobs {
    globals: Variables,
    jobs: FxHashMap<String, Job>,
    order: Vec<String>,
    shared: FxHashMap<String, SharedArgs>,
}

impl AuditJobs {
    pub(super) fn collect(&mut self, source: &str, path: &str, root: YamlNode<'_>) {
        self.globals.collect(source, path, None, root);
        if (path != ".gitlab-ci.yml" || root.get("include").is_some())
            && let Some(args) = root.get("variables").and_then(|v| v.get("FALLOW_ARGS"))
            && let Some(span) = args.byte_range()
        {
            self.shared.entry(path.to_owned()).or_default().insert(
                line_of(source, span.start) - 1,
                ArgumentUse::Shared("This pipeline uses `include`. Check the audit jobs in the root file and its included files. "),
            );
        }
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
            job.vars.collect(source, path, Some(name), node);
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
                    .map(inherit);
            }
        }
    }

    /// The last parent wins. Apply global defaults only after all parent jobs.
    fn resolve(&self, name: &str) -> Option<(Option<&Setting>, &Setting)> {
        let mut pending = vec![name];
        let mut seen = FxHashSet::default();
        let (mut command, mut args, mut selection) = (None, None, None);
        while let Some(parent) = pending.pop() {
            if !seen.insert(parent) {
                continue;
            }
            let Some(job) = self.jobs.get(parent) else {
                continue;
            };
            command = command.or(job.vars.command.as_ref());
            args = args.or(job.vars.args.as_ref());
            selection = selection.or(job.inherit);
            if command.is_some() && args.is_some() {
                break;
            }
            if let Some(parents) = &job.parents {
                pending.extend(parents.iter().map(String::as_str));
            }
        }
        let [use_command, use_args] = selection.unwrap_or([true; 2]);
        Some((
            command.or_else(|| self.globals.command.as_ref().filter(|_| use_command)),
            args.or_else(|| self.globals.args.as_ref().filter(|_| use_args))?,
        ))
    }

    pub(super) fn resolve_jobs(mut self, notes: &mut Vec<String>) -> FxHashMap<String, SharedArgs> {
        let mut shared = std::mem::take(&mut self.shared);
        let parents: FxHashSet<_> = self
            .jobs
            .values()
            .filter_map(|job| job.parents.as_ref())
            .flatten()
            .collect();
        for name in &self.order {
            let Some((command, args)) = self.resolve(name) else {
                continue;
            };
            // GitLab merges a job's variables across files. Only a command in the
            // same mapping can tell the line rewriter how to change the arguments.
            let same_job = command.is_some_and(|cmd| cmd.job == args.job);
            if same_job && command.is_some_and(|cmd| cmd.path == args.path) {
                continue;
            }
            // Even a job that inherits only the arguments needs the shared line intact.
            let local = args.job.as_ref() == Some(name);
            let uses = shared.entry(args.path.clone()).or_default();
            if local && same_job {
                uses.entry(args.line - 1).or_insert(ArgumentUse::Shared(
                    "This job sets `FALLOW_COMMAND` in another file. ",
                ));
            } else if !local {
                uses.entry(args.line - 1).or_insert(ArgumentUse::Shared(
                    "Another job inherits these arguments. ",
                ));
            }
            // Shared arguments can include --summary even without an audit gate.
            let Some(command) = command.filter(|cmd| args.enabled && cmd.enabled) else {
                continue;
            };
            if name.starts_with('.') && parents.contains(name) {
                continue;
            }
            if local {
                let origin = if same_job {
                    format!("`{}`", command.path)
                } else {
                    command.origin()
                };
                uses.insert(args.line - 1, ArgumentUse::Local(format!(
                    "Check job `{name}` with `FALLOW_COMMAND: audit` from {origin}. Change the local `FALLOW_ARGS`. {GUIDANCE}"
                )));
            } else {
                let location = &self.jobs[name].location;
                notes.push(format!(
                    "{location}: left unchanged. Check job `{name}` for inherited `FALLOW_ARGS` from {}. Override `FALLOW_ARGS` in this job only. {GUIDANCE}",
                    args.origin()
                ));
            }
        }
        shared
    }
}

const GUIDANCE: &str = "On audit, `--ci` alone fails on counted warnings only from v4. For the v3 verdict, remove `--ci` and `--fail-on-issues`. \
    Use `FALLOW_ARGS: \"\"` if no other arguments remain. The template sets the format and quiet mode. \
    To fail on counted warnings on both 3.59 and v4, use `--fail-on-findings` instead. \
    Replace `--fail-on-warnings` with `--fail-on-findings` and `--no-fail-on-warnings` with `--no-fail-on-findings`.";
