//! Resolve job variables before rewriting any arguments shared through GitLab includes or parents.

use super::gitlab_jobs::{Jobs, Setting};
use super::{line_of, support::yaml::YamlNode};
use rustc_hash::FxHashMap;

pub(super) fn has_audit_flags(args: &str) -> bool {
    args.split_whitespace().any(|word| {
        matches!(
            word,
            "--fail-on-warnings" | "--no-fail-on-warnings" | "--fail-on-issues" | "--ci"
        )
    })
}

fn origin(setting: &Setting) -> String {
    setting.job.as_ref().map_or_else(
        || "global variables".to_owned(),
        |name| format!("parent job `{name}`"),
    )
}

fn has(setting: &Setting, test: fn(&str) -> bool) -> bool {
    setting.value.as_deref().is_some_and(test)
}

pub(super) enum ArgumentUse {
    Shared(&'static str),
    Local(String),
}

pub(super) type SharedArgs = FxHashMap<usize, ArgumentUse>;

#[derive(Default)]
pub(super) struct AuditJobs {
    jobs: Jobs,
    shared: FxHashMap<String, SharedArgs>,
}

impl AuditJobs {
    pub(super) fn collect(&mut self, source: &str, path: &str, root: YamlNode<'_>) {
        self.jobs.collect(source, path, root);
        if (path != ".gitlab-ci.yml" || root.get("include").is_some())
            && let Some(args) = root.get("variables").and_then(|v| v.get("FALLOW_ARGS"))
            && let Some(span) = args.byte_range()
        {
            self.shared.entry(path.to_owned()).or_default().insert(
                line_of(source, span.start) - 1,
                ArgumentUse::Shared("This pipeline uses `include`. Check the audit jobs in the root file and its included files. "),
            );
        }
    }

    pub(super) fn jobs(&self) -> &Jobs {
        &self.jobs
    }

    pub(super) fn resolve_jobs(mut self, notes: &mut Vec<String>) -> FxHashMap<String, SharedArgs> {
        let mut shared = std::mem::take(&mut self.shared);
        let parents = self.jobs.parents();
        for name in &self.jobs.order {
            if !self.jobs.by_name[name].has_variables {
                continue;
            }
            let job = self.jobs.resolve(name);
            let Some(args) = job.get("FALLOW_ARGS") else {
                continue;
            };
            let command = job.get("FALLOW_COMMAND");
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
            let Some(command) =
                command.filter(|cmd| has(args, has_audit_flags) && has(cmd, |v| v == "audit"))
            else {
                continue;
            };
            if name.starts_with('.') && parents.contains(name.as_str()) {
                continue;
            }
            if local {
                let origin = if same_job {
                    format!("`{}`", command.path)
                } else {
                    origin(command)
                };
                uses.insert(args.line - 1, ArgumentUse::Local(format!(
                    "Check job `{name}` with `FALLOW_COMMAND: audit` from {origin}. Change the local `FALLOW_ARGS`. {GUIDANCE}"
                )));
            } else {
                let location = &self.jobs.by_name[name].location;
                notes.push(format!(
                    "{location}: left unchanged. Check job `{name}` for inherited `FALLOW_ARGS` from {}. Override `FALLOW_ARGS` in this job only. {GUIDANCE}",
                    origin(args)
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
