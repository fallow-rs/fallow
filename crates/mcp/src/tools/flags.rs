use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::params::FeatureFlagsParams;

use fallow_engine::programmatic::AnalysisOptions;
use fallow_engine::programmatic::run::EnvSnapshot;
use fallow_engine::programmatic::{
    FeatureFlagsOptions, FeatureFlagsRetirementOptions, run_feature_flags as run_api_feature_flags,
    serialize_feature_flags_programmatic_json,
};
use fallow_types::flag_retirement::FlagAgeMode;
use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

use super::api_runtime::{
    call_cancellation, non_empty_path, programmatic_error_body, run_api_blocking, shared_params,
    typed_tool_result, workspace_patterns_from_param,
};
use super::run_inputs::{ToolProduction, TypedTool, typed_call};

/// Run `feature_flags` through the typed API.
pub async fn run_feature_flags(params: FeatureFlagsParams) -> Result<CallToolResult, McpError> {
    let cancellation = call_cancellation();
    let options = match feature_flags_options_from_params(
        &params,
        Some(Arc::clone(&cancellation)),
        EnvSnapshot::capture(),
    ) {
        Ok(options) => options,
        Err(message) => return Ok(CallToolResult::error(vec![ContentBlock::text(message)])),
    };
    let result = run_api_blocking("feature_flags", cancellation, move || {
        run_api_feature_flags(&options).and_then(serialize_feature_flags_programmatic_json)
    })
    .await?;
    Ok(typed_tool_result("feature_flags", result))
}

pub fn run_feature_flags_api_value(
    params: &FeatureFlagsParams,
    cancellation: Option<Arc<AtomicBool>>,
) -> Result<Option<serde_json::Value>, String> {
    let options = feature_flags_options_from_params(params, cancellation, EnvSnapshot::capture())?;
    let value = run_api_feature_flags(&options)
        .and_then(serialize_feature_flags_programmatic_json)
        .map_err(|err| programmatic_error_body(&err))?;

    Ok(Some(value))
}

/// Map the retirement parameters. `flag_state` and `flag_age` need
/// `retirement`, like `--flag-state` and `--flag-age` need `--retirement`.
fn retirement_options_from_params(
    params: &FeatureFlagsParams,
) -> Result<Option<FeatureFlagsRetirementOptions>, String> {
    if params.retirement != Some(true) {
        if params.flag_state.is_some() || params.flag_age.is_some() {
            return Err("flag_state and flag_age need retirement: true".to_string());
        }
        return Ok(None);
    }
    let flag_age = match params.flag_age.as_deref() {
        None | Some("blame") => FlagAgeMode::Blame,
        Some("pickaxe") => FlagAgeMode::Pickaxe,
        Some("off") => FlagAgeMode::Off,
        Some(other) => {
            return Err(format!(
                "invalid flag_age '{other}': use blame, pickaxe or off"
            ));
        }
    };
    Ok(Some(FeatureFlagsRetirementOptions {
        flag_age,
        flag_state: non_empty_path(params.flag_state.as_deref()).map(|path| {
            match non_empty_path(params.root.as_deref()) {
                Some(root) if path.is_relative() => root.join(path),
                _ => path,
            }
        }),
        ..FeatureFlagsRetirementOptions::default()
    }))
}

pub(super) fn feature_flags_options_from_params(
    params: &FeatureFlagsParams,
    cancellation: Option<Arc<AtomicBool>>,
    env: EnvSnapshot,
) -> Result<FeatureFlagsOptions, String> {
    let mut call = typed_call(
        TypedTool::FeatureFlags,
        shared_params!(params),
        ToolProduction::global(params.production),
        env,
        cancellation,
    );
    params.findings.apply(&mut call.analysis.gates);
    Ok(FeatureFlagsOptions {
        analysis: AnalysisOptions {
            workspace: workspace_patterns_from_param(params.workspace.as_deref()),
            explain: true,
            ..call.analysis
        },
        top: params.top,
        retirement: retirement_options_from_params(params)?,
    })
}

#[cfg(test)]
mod tests {
    use rmcp::model::ContentBlock;

    use super::*;

    #[tokio::test]
    async fn run_feature_flags_api_path_returns_json_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"flags-api","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir_all(project.path().join("src")).expect("create src");
        std::fs::write(
            project.path().join("src/index.ts"),
            "if (process.env.FEATURE_ALPHA) {\n  console.log('on');\n}\n",
        )
        .expect("write source");

        let result = run_feature_flags(FeatureFlagsParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            ..FeatureFlagsParams::default()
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
        assert_eq!(json["kind"], "feature-flags");
        assert_eq!(
            json["feature_flags"][0]["flag_name"].as_str(),
            Some("FEATURE_ALPHA")
        );
    }

    #[tokio::test]
    async fn top_limit_uses_api_path_without_cli_binary() {
        let project = tempfile::tempdir().expect("project");
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"flags-api-top","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir_all(project.path().join("src")).expect("create src");
        std::fs::write(
            project.path().join("src/index.ts"),
            "if (process.env.FEATURE_ALPHA) {}\nif (process.env.FEATURE_BETA) {}\n",
        )
        .expect("write source");

        let result = run_feature_flags(FeatureFlagsParams {
            root: Some(project.path().display().to_string()),
            no_cache: Some(true),
            top: Some(1),
            ..FeatureFlagsParams::default()
        })
        .await;

        let result = result.expect("mcp result");
        assert!(!result.is_error.unwrap_or(false));
        let [content] = result.content.as_slice() else {
            panic!("expected one content item");
        };
        let ContentBlock::Text(text) = content else {
            panic!("expected text content");
        };
        let json: serde_json::Value = serde_json::from_str(&text.text).expect("json");
        assert_eq!(json["feature_flags"].as_array().expect("flags").len(), 1);
    }

    #[test]
    fn retirement_params_map_to_the_api_options() {
        let options = feature_flags_options_from_params(
            &FeatureFlagsParams {
                root: Some("/repo".to_string()),
                top: Some(5),
                retirement: Some(true),
                flag_state: Some("flag-state.json".to_string()),
                flag_age: Some("off".to_string()),
                ..FeatureFlagsParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect("options");
        assert_eq!(options.top, Some(5));
        let retirement = options.retirement.expect("retirement options");
        assert_eq!(retirement.flag_age, FlagAgeMode::Off);
        assert_eq!(
            retirement.flag_state,
            Some(std::path::PathBuf::from("/repo/flag-state.json"))
        );
        assert!(
            feature_flags_options_from_params(
                &FeatureFlagsParams::default(),
                None,
                EnvSnapshot::capture()
            )
            .expect("options")
            .retirement
            .is_none()
        );
    }

    #[test]
    fn retirement_params_are_checked() {
        let bad_age = feature_flags_options_from_params(
            &FeatureFlagsParams {
                retirement: Some(true),
                flag_age: Some("git".to_string()),
                ..FeatureFlagsParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect_err("invalid flag_age");
        assert!(bad_age.contains("invalid flag_age 'git'"), "{bad_age}");
        let orphan = feature_flags_options_from_params(
            &FeatureFlagsParams {
                flag_state: Some("state.json".to_string()),
                ..FeatureFlagsParams::default()
            },
            None,
            EnvSnapshot::capture(),
        )
        .expect_err("flag_state without retirement");
        assert!(orphan.contains("need retirement"), "{orphan}");
    }
}

#[cfg(test)]
mod shared_settings_tests {
    use super::super::shared_settings::Scope;
    use super::*;

    #[test]
    fn every_shared_param_reaches_the_options() {
        super::super::shared_settings::assert_shared_settings(
            "feature_flags",
            &serde_json::json!({}),
            Scope::ALL,
            |params: &FeatureFlagsParams| {
                feature_flags_options_from_params(params, None, EnvSnapshot::capture())
                    .expect("options")
                    .analysis
            },
        );
    }
}
