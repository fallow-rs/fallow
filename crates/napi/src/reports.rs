use super::{
    CommonOptionsInput, Enforcement, EnvSnapshot, ProgrammaticTask, Value, api, decode,
    invalid_enum_value, map_common_options, selection_error,
};
use api::{ProjectInfoFlags, SecurityFlags, security::SecurityGateMode};
use serde::Deserialize;

/// Only options that all three report runners read belong here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportInput {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    code_config: Option<String>,
    no_cache: Option<bool>,
    threads: Option<u32>,
}

impl From<ReportInput> for CommonOptionsInput {
    fn from(input: ReportInput) -> Self {
        Self {
            root: input.root,
            config_path: input.config_path,
            allow_remote_extends: input.allow_remote_extends,
            code_config: input.code_config,
            no_cache: input.no_cache,
            threads: input.threads,
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecurityInput {
    #[serde(flatten)]
    common: ReportInput,
    #[serde(flatten)]
    enforcement: Enforcement,
    diff_file: Option<String>,
    changed_since: Option<String>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    only_rules: Option<Vec<String>>,
    skip_rules: Option<Vec<String>>,
    #[serde(default)]
    files: Vec<String>,
    candidates: Option<bool>,
    surface: Option<bool>,
    gate: Option<String>,
    summary: Option<bool>,
}

impl SecurityInput {
    fn options(self, env: EnvSnapshot) -> napi::Result<api::SecurityOptions<'static>> {
        let common = CommonOptionsInput {
            diff_file: self.diff_file,
            changed_since: self.changed_since,
            workspace: self.workspace,
            changed_workspaces: self.changed_workspaces,
            explain: self.explain,
            ..self.common.into()
        };
        let mut analysis = map_common_options(common, env)?;
        self.enforcement.apply(&mut analysis.gates)?;
        if self.files.iter().any(|file| file.trim().is_empty()) {
            return Err(selection_error("files entries must not be empty"));
        }
        if analysis.workspace.is_some() && analysis.changed_workspaces.is_some() {
            return Err(selection_error(
                "Do not combine workspace and changedWorkspaces.",
            ));
        }
        let gate = match self.gate.as_deref() {
            None => None,
            Some("new") => Some(SecurityGateMode::New),
            Some("newly-reachable") => {
                if analysis
                    .changed_since
                    .as_deref()
                    .is_none_or(|base| base.trim().is_empty())
                {
                    return Err(selection_error(
                        "gate=newly-reachable requires changedSince",
                    ));
                }
                Some(SecurityGateMode::NewlyReachable)
            }
            Some(name) => {
                return Err(invalid_enum_value(
                    "gate",
                    name,
                    &["new", "newly-reachable"],
                ));
            }
        };
        Ok(api::SecurityOptions {
            selection: fallow_types::mcp_manifest::rule_selection(
                self.only_rules.as_deref(),
                self.skip_rules.as_deref(),
                fallow_types::rules::RuleSurface::Security,
            )
            .map_err(|error| selection_error(&error))?,
            flags: fallow_types::flag_set!(SecurityFlags {
                FAIL_ON_FINDINGS: analysis.gates.fail_on_findings,
                REPORT_ONLY: analysis.gates.report_only
                    || (gate.is_none() && !analysis.gates.findings_gate),
                CANDIDATES: self.candidates.unwrap_or(false),
                SURFACE: self.surface.unwrap_or(false),
            }),
            analysis,
            gate,
            file: self.files.into_iter().map(Into::into).collect(),
            ..Default::default()
        })
    }
}

pub fn security_task(options: Option<Value>, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: SecurityInput = decode(options.unwrap_or_else(|| serde_json::json!({})))?;
    let summary = input.summary.unwrap_or(false);
    let options = input.options(env)?;
    Ok(ProgrammaticTask::new(move || {
        let result = api::run_security(&options)?;
        if summary {
            fallow_output::serialize_security_summary_json_output(&result.output, None)
                .map_err(|error| fallow_output::ProgrammaticError::new(error.to_string(), 2))
        } else {
            api::serialize_security_programmatic_json(result, None)
        }
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProjectSection {
    Files,
    EntryPoints,
    Plugins,
    Boundaries,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectInput {
    #[serde(flatten)]
    common: ReportInput,
    production: Option<bool>,
    #[serde(default)]
    sections: Vec<ProjectSection>,
}

pub fn project_task(options: Option<Value>, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: ProjectInput = decode(options.unwrap_or_else(|| serde_json::json!({})))?;
    let mut flags = ProjectInfoFlags::empty();
    for section in input.sections {
        flags.insert(match section {
            ProjectSection::Files => ProjectInfoFlags::FILES,
            ProjectSection::EntryPoints => ProjectInfoFlags::ENTRY_POINTS,
            ProjectSection::Plugins => ProjectInfoFlags::PLUGINS,
            ProjectSection::Boundaries => ProjectInfoFlags::BOUNDARIES,
        });
    }
    let common = CommonOptionsInput {
        production: input.production,
        ..input.common.into()
    };
    let options = api::ProjectInfoOptions {
        analysis: map_common_options(common, env)?,
        flags,
    };
    Ok(ProgrammaticTask::new(move || {
        api::run_project_info(&options).and_then(api::serialize_project_info_programmatic_json)
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImpactClosureInput {
    #[serde(flatten)]
    common: ReportInput,
    production: Option<bool>,
    file: String,
}

pub fn impact_closure_task(options: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: ImpactClosureInput = decode(options)?;
    if input.file.trim().is_empty() {
        return Err(selection_error("file must not be empty"));
    }
    let common = CommonOptionsInput {
        production: input.production,
        ..input.common.into()
    };
    let analysis = map_common_options(common, env)?;
    Ok(ProgrammaticTask::new(move || {
        api::inspect::run_focused_trace(
            &analysis,
            &input.file,
            api::inspect::FocusedTrace::Closure,
            &fallow_type_aware::InspectCompanion(&analysis, None),
        )
    }))
}
