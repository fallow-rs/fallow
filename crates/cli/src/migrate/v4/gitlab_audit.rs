//! A GitLab job can select audit in a different file from its default arguments.

use super::{line_of, support::yaml::YamlNode};

pub(super) fn has_audit_flags(args: &str) -> bool {
    args.split_whitespace().any(|word| {
        matches!(
            word,
            "--fail-on-warnings" | "--no-fail-on-warnings" | "--fail-on-issues" | "--ci"
        )
    })
}

fn inherits_args(job: YamlNode<'_>) -> bool {
    let Some(selection) = job
        .get("inherit")
        .and_then(|inherit| inherit.get("variables"))
    else {
        return true;
    };
    selection.as_bool() != Some(false)
        && selection
            .as_sequence()
            .is_none_or(|mut keys| keys.any(|key| key.as_str() == Some("FALLOW_ARGS")))
}

#[derive(Default)]
pub(super) struct AuditJobs {
    root_flags: Option<bool>,
    included_flags: bool,
    jobs: Vec<String>,
}

impl AuditJobs {
    /// Return the global argument line when other jobs can share it.
    pub(super) fn collect(
        &mut self,
        source: &str,
        path: &str,
        root: YamlNode<'_>,
    ) -> Option<usize> {
        let global = root
            .get("variables")
            .and_then(|vars| vars.get("FALLOW_ARGS"));
        if let Some(args) = global {
            let flags = args.as_str().is_some_and(has_audit_flags);
            if path == ".gitlab-ci.yml" {
                self.root_flags = Some(flags);
            } else {
                self.included_flags |= flags;
            }
        }
        let mut shared = path != ".gitlab-ci.yml" || root.get("include").is_some();
        for (key, job) in root.as_mapping()?.iter() {
            let Some(name) = key.as_str() else { continue };
            let Some(vars) = job.get("variables") else {
                continue;
            };
            let Some(command) = vars.get("FALLOW_COMMAND") else {
                continue;
            };
            if vars.get("FALLOW_ARGS").is_some() || !inherits_args(job) {
                continue;
            }
            shared = true;
            if command.as_str() == Some("audit") {
                let line = command
                    .byte_range()
                    .map_or(1, |span| line_of(source, span.start));
                self.jobs
                    .push(format!("{path}:{line}: left unchanged. Check job `{name}`"));
            }
        }
        let args = global.filter(|_| shared)?;
        Some(line_of(source, args.byte_range()?.start) - 1)
    }

    pub(super) fn warn(self, notes: &mut Vec<String>) {
        if self.root_flags.unwrap_or(self.included_flags) {
            notes.extend(self.jobs.into_iter().map(|job| format!(
                "{job} for inherited `FALLOW_ARGS`. Override `FALLOW_ARGS` in this job only. \
                 On audit, `--ci` alone fails on counted warnings only from v4. For the v3 verdict, remove `--ci` and `--fail-on-issues`. \
                 Use `FALLOW_ARGS: \"\"` if no other arguments remain. The template sets the format and quiet mode. \
                 To fail on counted warnings on both 3.59 and v4, use `--fail-on-findings` instead. \
                 Replace `--fail-on-warnings` with `--fail-on-findings` and `--no-fail-on-warnings` with `--no-fail-on-findings`."
            )));
        }
    }
}
