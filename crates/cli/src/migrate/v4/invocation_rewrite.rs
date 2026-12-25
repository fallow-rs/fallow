//! Rewrite each collected project file and add its notes to the plan.

use super::super::files::{Edit, Plan};
use super::super::health_gates::HealthGateOptions;
use super::{
    CommandMode, Kind, Note, display_path, gate_commands, gitlab_audit, gitlab_document,
    package_json, support, unused_inputs, workflow, wrapper_args,
};

fn add_file_notes(plan: &mut Plan, display: &str, notices: Vec<Note>, notes: Vec<Note>) {
    plan.notes.extend(
        notices
            .into_iter()
            .map(|(line, notice)| format!("{display}:{line}: {notice}")),
    );
    plan.notes.extend(notes.into_iter().map(|(line, note)| {
        format!(
            "{display}:{line}: left unchanged. {}.",
            note.trim_end_matches('.')
        )
    }));
    if display == ".gitlab-ci.yml" {
        plan.notes.push(format!(
            "{display}: variables set in the GitLab project or group settings are not visible here. Use FALLOW_ONLY_RULES for FALLOW_ISSUE_TYPES, FALLOW_ONLY_ANALYSES for FALLOW_ONLY, FALLOW_SKIP_ANALYSES for FALLOW_SKIP and FALLOW_FINDINGS_GATE for FALLOW_FAIL_ON_ISSUES."
        ));
    }
}

pub(super) struct Invocation {
    pub(super) edit: Edit,
    pub(super) kind: Kind,
    pub(super) notes: Vec<Note>,
    pub(super) notices: Vec<Note>,
    pub(super) yaml: Option<support::yaml::YamlDocument>,
    pub(super) includes: Vec<std::path::PathBuf>,
}

impl Invocation {
    pub(super) fn rewrite(
        self,
        plan: &mut Plan,
        health_gates: HealthGateOptions,
        shared: &rustc_hash::FxHashMap<String, gitlab_audit::SharedArgs>,
        pipeline: &wrapper_args::Pipeline,
    ) -> Result<bool, String> {
        let Self {
            mut edit,
            kind,
            mut notes,
            notices,
            yaml,
            ..
        } = self;
        let display = edit.path.to_string_lossy().replace('\\', "/");
        let mut mode = CommandMode {
            health_gates,
            pipeline: pipeline.clone(),
            format_from_env: edit.before().contains("FALLOW_FORMAT"),
            gitlab_include: matches!(kind, Kind::GitLab) && display != ".gitlab-ci.yml",
            notices,
            final_workflow: None,
        };
        let after = match kind {
            Kind::PackageJson => package_json(edit.before(), &mut notes, &mut mode),
            Kind::Workflow => workflow(edit.before(), &mut notes, &mut mode),
            Kind::GitLab => yaml.map_or_else(
                || edit.before().to_owned(),
                |document| {
                    gitlab_document(
                        edit.before(),
                        document.root(),
                        shared.get(&display),
                        &mut notes,
                        &mut mode,
                    )
                },
            ),
        };
        add_file_notes(plan, &display, mode.notices, notes);
        let result = mode.final_workflow.as_ref().unwrap_or(&after);
        plan.commands
            .extend(gate_commands::of_edited_file(&display, result, kind));
        if after == edit.before() {
            return Ok(false);
        }
        edit.after = after;
        plan.add(edit)?;
        Ok(true)
    }
}

/// GitLab merges nested includes before their parent and later entries override
/// earlier ones. Walk in reverse precedence without changing the order of the plan.
fn collect_audit_jobs(root: &std::path::Path, files: &[Invocation]) -> gitlab_audit::AuditJobs {
    let mut jobs = gitlab_audit::AuditJobs::default();
    let mut documents: rustc_hash::FxHashMap<_, _> = files
        .iter()
        .filter_map(|file| Some((root.join(&file.edit.path), (file, file.yaml.as_ref()?))))
        .collect();
    let main = root.join(".gitlab-ci.yml");
    let mut pending = vec![&main];
    while let Some(path) = pending.pop() {
        let Some((file, document)) = documents.remove(path) else {
            continue;
        };
        jobs.collect(
            file.edit.before(),
            &display_path(root, path),
            document.root(),
        );
        pending.extend(&file.includes);
    }
    jobs
}

/// Rewrite the workflows and the GitLab files after all of them are read.
pub(super) fn rewrite_ci_files(
    plan: &mut Plan,
    root: &std::path::Path,
    ci_files: Vec<Invocation>,
    health_gates: HealthGateOptions,
    pipeline: &wrapper_args::Pipeline,
) -> Result<bool, String> {
    let mut changed = false;
    // A parent job can appear in a later include. Keep the original file order for the plan.
    let mut job_notes = Vec::new();
    let jobs = collect_audit_jobs(root, &ci_files);
    let mut unused = unused_inputs::gitlab_notes(jobs.jobs());
    let shared = jobs.resolve_jobs(&mut job_notes);
    for mut file in ci_files {
        if matches!(file.kind, Kind::GitLab) {
            let path = display_path(std::path::Path::new(""), &file.edit.path);
            file.notices = unused.remove(&path).unwrap_or_default();
        }
        changed |= file.rewrite(plan, health_gates, &shared, pipeline)?;
    }
    plan.notes.extend(job_notes);
    Ok(changed)
}
