use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::ListBoundariesParams;

use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    ListBoundariesOptions, run_list_boundaries as run_api_list_boundaries,
    serialize_list_boundaries_programmatic_json,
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
use super::{push_global, push_production, push_remote_extends};

/// Run `list_boundaries` through the typed API.
pub async fn run_list_boundaries(params: ListBoundariesParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = list_boundaries_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    );
    let result = run_api_blocking("list_boundaries", cancellation, move || {
        run_api_list_boundaries(&options).and_then(serialize_list_boundaries_programmatic_json)
    })
    .await?
    .map_or_else(
        |err| CallToolResult::error(vec![ContentBlock::text(programmatic_error_body(&err))]),
        |value| json_success("list_boundaries", &value),
    );
    Ok(result)
}

pub fn run_list_boundaries_api_value(
    params: &ListBoundariesParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = list_boundaries_options_from_params(params, cancellation, EnvSnapshot::capture());
    let value = run_api_list_boundaries(&options)
        .and_then(serialize_list_boundaries_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))?;

    Ok(Some(value))
}

#[cfg(test)]
pub fn build_list_boundaries_args(params: &ListBoundariesParams) -> Vec<String> {
    let mut args = vec![
        "project".to_string(),
        "boundaries".to_string(),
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
    push_production(&mut args, params.production);

    args
}

pub(super) fn list_boundaries_options_from_params(
    params: &ListBoundariesParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> ListBoundariesOptions {
    ListBoundariesOptions {
        analysis: typed_call(
            TypedTool::ListBoundaries,
            shared_params!(params),
            ToolProduction::global(params.production),
            env,
            cancellation,
        )
        .analysis,
    }
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    #[tokio::test]
    async fn run_list_boundaries_api_path_returns_json_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"boundaries-api","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::write(
            project.path().join(".fallowrc.json"),
            r#"{
                "boundaries": {
                    "zones": [
                        { "name": "app", "patterns": ["src/app/**"] },
                        { "name": "shared", "patterns": ["src/shared/**"] }
                    ],
                    "rules": [
                        { "from": "app", "allow": ["shared"] }
                    ]
                }
            }"#,
        )
        .expect("write config");
        std::fs::create_dir_all(project.path().join("src/app")).expect("create app");
        std::fs::create_dir_all(project.path().join("src/shared")).expect("create shared");
        std::fs::write(
            project.path().join("src/app/index.ts"),
            "export const app = 1;\n",
        )
        .expect("write app");
        std::fs::write(
            project.path().join("src/shared/index.ts"),
            "export const shared = 1;\n",
        )
        .expect("write shared");

        let result = run_list_boundaries(ListBoundariesParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..ListBoundariesParams::default()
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
        assert_eq!(json["kind"], "list-boundaries");
        assert_eq!(json["boundaries"]["zone_count"], 2);
        assert_eq!(json["boundaries"]["rule_count"], 1);
    }
}

#[cfg(test)]
mod route_parity_tests {
    use super::*;

    /// Both routes of `list_boundaries` express the same shared settings.
    #[test]
    fn typed_and_cli_routes_agree_on_shared_settings() {
        super::super::route_parity::assert_routes_agree(
            "list_boundaries",
            &serde_json::json!({}),
            |params: ListBoundariesParams| build_list_boundaries_args(&params),
            |params: ListBoundariesParams| {
                list_boundaries_options_from_params(&params, None, EnvSnapshot::capture()).analysis
            },
        );
    }
}
