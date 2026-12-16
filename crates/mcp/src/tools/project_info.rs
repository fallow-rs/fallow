use fallow_engine::programmatic::ProjectInfoFlags;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::{ProjectInfoParams, ProjectSection};

use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    ProjectInfoOptions, run_project_info as run_api_project_info,
    serialize_project_info_programmatic_json,
};
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::{
    api_runtime::{
        call_cancellation, json_success, programmatic_error_body, run_api_blocking, shared_params,
    },
    run_inputs::{ToolProduction, TypedTool, typed_call},
};
#[cfg(test)]
use super::{push_global, push_remote_extends};

/// Run `project_info` through the typed API.
pub async fn run_project_info(params: ProjectInfoParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = project_info_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    );
    let result = run_api_blocking("project_info", cancellation, move || {
        run_api_project_info(&options).and_then(serialize_project_info_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("project_info", &value),
    );
    Ok(result)
}

pub fn run_project_info_api_value(
    params: &ProjectInfoParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = project_info_options_from_params(params, cancellation, EnvSnapshot::capture());
    let value = run_api_project_info(&options)
        .and_then(serialize_project_info_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))?;

    Ok(Some(value))
}

/// Build CLI arguments for the `project_info` tool.
#[cfg(test)]
pub fn build_project_info_args(params: &ProjectInfoParams) -> Vec<String> {
    let mut args = vec![
        "project".to_string(),
        "info".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    push_global(
        &mut args,
        params.root.as_deref(),
        params.config.as_deref(),
        params.no_cache,
        params.threads,
    );
    push_remote_extends(&mut args, params.allow_remote_extends);
    let flags = section_flags(params);
    for (flag, arg) in [
        (ProjectInfoFlags::ENTRY_POINTS, "--entry-points"),
        (ProjectInfoFlags::FILES, "--files"),
        (ProjectInfoFlags::PLUGINS, "--plugins"),
        (ProjectInfoFlags::BOUNDARIES, "--boundaries"),
    ] {
        if flags.contains(flag) {
            args.push(arg.to_string());
        }
    }
    args
}

fn section_flags(params: &ProjectInfoParams) -> ProjectInfoFlags {
    let sections = &params.sections;
    fallow_types::flag_set!(ProjectInfoFlags {
        ENTRY_POINTS: params.entry_points == Some(true)
            || sections.contains(&ProjectSection::EntryPoints),
        FILES: sections.contains(&ProjectSection::Files),
        PLUGINS: params.plugins == Some(true) || sections.contains(&ProjectSection::Plugins),
        BOUNDARIES: params.boundaries == Some(true)
            || sections.contains(&ProjectSection::Boundaries),
    })
}

pub(super) fn project_info_options_from_params(
    params: &ProjectInfoParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> ProjectInfoOptions {
    ProjectInfoOptions {
        analysis: typed_call(
            TypedTool::ProjectInfo,
            shared_params!(params),
            ToolProduction::default(),
            env,
            cancellation,
        )
        .analysis,
        flags: section_flags(params),
    }
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    #[tokio::test]
    async fn run_project_info_api_path_returns_files_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"project-info-api","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir_all(project.path().join("src")).expect("create src");
        std::fs::write(
            project.path().join("src/index.ts"),
            "export const value = 1;\n",
        )
        .expect("write source");

        let result = run_project_info(ProjectInfoParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..ProjectInfoParams::default()
        })
        .await
        .expect("mcp result");

        assert!(!result.is_error.unwrap_or(false));
        let [content] = result.content.as_slice() else {
            panic!("expected one content item");
        };
        let ContentBlock::Text(text) = content else {
            panic!("expected text content");
        };
        let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        assert_eq!(json["file_count"], 1);
        assert_eq!(json["files"][0], "src/index.ts");
        assert_eq!(json["entry_point_count"], 1);
        assert_eq!(json["workspace_count"], 0);
        assert!(json.get("kind").is_none());
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `project_info` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "project_info",
            &serde_json::json!({}),
            |params: ProjectInfoParams| build_project_info_args(&params),
            |params: ProjectInfoParams| {
                project_info_options_from_params(&params, None, EnvSnapshot::capture()).analysis
            },
        );
    }
}
