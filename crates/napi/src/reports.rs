use super::{
    AsyncTask, CommonOptionsInput, Enforcement, EnvSnapshot, ProgrammaticTask, Value, api, decode,
    invalid_enum_value, map_common_options, selection_error,
};
use api::{ProjectInfoFlags, SecurityFlags, security::SecurityGateMode};
use napi_derive::napi;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecurityInput {
    #[serde(flatten)]
    common: CommonOptionsInput,
    #[serde(flatten)]
    enforcement: Enforcement,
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
        let mut analysis = map_common_options(self.common, env)?;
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

#[napi(js_name = "security")]
pub fn security(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let input: SecurityInput = decode(options.unwrap_or_else(|| serde_json::json!({})))?;
    let summary = input.summary.unwrap_or(false);
    let options = input.options(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        let result = api::run_security(&options)?;
        if summary {
            fallow_output::serialize_security_summary_json_output(&result.output, None)
                .map_err(|error| fallow_output::ProgrammaticError::new(error.to_string(), 2))
        } else {
            api::serialize_security_programmatic_json(result, None)
        }
    })))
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
    common: CommonOptionsInput,
    #[serde(default)]
    sections: Vec<ProjectSection>,
}

#[napi(js_name = "project")]
pub fn project(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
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
    let options = api::ProjectInfoOptions {
        analysis: map_common_options(input.common, EnvSnapshot::capture())?,
        flags,
    };
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_project_info(&options).and_then(api::serialize_project_info_programmatic_json)
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImpactClosureInput {
    #[serde(flatten)]
    common: CommonOptionsInput,
    file: String,
}

#[napi(js_name = "impactClosure")]
pub fn impact_closure(options: Value) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let input: ImpactClosureInput = decode(options)?;
    if input.file.trim().is_empty() {
        return Err(selection_error("file must not be empty"));
    }
    let analysis = map_common_options(input.common, EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::inspect::run_focused_trace(
            &analysis,
            &input.file,
            api::inspect::FocusedTrace::Closure,
            &fallow_type_aware::InspectCompanion(&analysis, None),
        )
    })))
}
