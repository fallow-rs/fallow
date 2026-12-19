use crate::params::{SemanticImpactParams, SemanticImpactSelector, SemanticSymbolParams};

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::require_non_empty;

pub async fn run_symbol_trace(params: SemanticSymbolParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("semantic", params, limit, run_symbol_trace_report).await
}

pub(super) fn run_symbol_trace_report(
    params: &SemanticSymbolParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    require_non_empty("file", &params.file).map_err(invalid)?;
    require_non_empty("export_name", &params.export_name).map_err(invalid)?;
    let opts = symbol_analysis(params, token);

    api::inspect::run_focused_trace(
        &opts,
        &params.file,
        api::inspect::FocusedTrace::Export(&params.export_name),
        &fallow_type_aware::InspectCompanion(&opts, None),
    )
}

pub async fn run_symbol_impact(params: SemanticImpactParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("semantic", params, limit, run_symbol_impact_report).await
}

pub(super) fn run_symbol_impact_report(
    params: &SemanticImpactParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    let name = impact_target(params).map_err(invalid)?;
    let opts = impact_analysis(params, token);
    api::inspect::run_focused_trace(
        &opts,
        &params.file,
        api::inspect::FocusedTrace::SymbolImpact(&name),
        &fallow_type_aware::InspectCompanion(&opts, None),
    )
}

fn symbol_analysis(
    params: &SemanticSymbolParams,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    semantic_analysis(
        super::api_runtime::shared_params!(params),
        params.type_aware_projects.as_deref(),
        params.type_aware_require,
        token,
    )
}

fn impact_analysis(
    params: &SemanticImpactParams,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    semantic_analysis(
        super::api_runtime::shared_params!(params),
        params.type_aware_projects.as_deref(),
        params.type_aware_require,
        token,
    )
}

/// Both symbol tools need type information, so the run is always type-aware.
fn semantic_analysis(
    shared: super::api_runtime::SharedParams<'_>,
    projects: Option<&[String]>,
    require: Option<crate::params::TypeAwareRequireParam>,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    let mut options = super::embedded::analysis(shared, None, None, token);
    options.type_aware_require_explicit = require.is_some();
    options.type_aware = super::api_runtime::typed_type_aware(Some(true), projects, require);
    options.explain = true;
    options
}

fn impact_target(params: &SemanticImpactParams) -> Result<String, String> {
    require_non_empty("file", &params.file)?;
    let target = match &params.target {
        SemanticImpactSelector::Export(selector) => {
            require_non_empty("export_name", &selector.export_name)?;
            selector.export_name.clone()
        }
        SemanticImpactSelector::ClassMethod(selector) => {
            require_non_empty("class_name", &selector.class_name)?;
            require_non_empty("member_name", &selector.member_name)?;
            if selector.class_name.contains('.') || selector.member_name.contains('.') {
                return Err(
                    "class_name and member_name must not contain the '.' selector delimiter"
                        .to_string(),
                );
            }
            format!("{}.{}", selector.class_name, selector.member_name)
        }
    };
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::{impact_analysis, impact_target, run_symbol_trace, symbol_analysis};
    use crate::params::{
        SemanticClassMethodSelector, SemanticExportSelector, SemanticImpactParams,
        SemanticImpactSelector, SemanticSymbolParams,
    };

    #[test]
    fn semantic_symbol_tools_enable_type_aware_mode() {
        let params = serde_json::json!({
            "file": "src/api.ts",
            "export_name": "load",
            "root": "/project",
            "type_aware_projects": ["tsconfig.json"],
            "type_aware_require": "complete",
        });
        let symbol: SemanticSymbolParams = serde_json::from_value(params.clone()).unwrap();
        let impact: SemanticImpactParams = serde_json::from_value(params).unwrap();

        for options in [
            symbol_analysis(&symbol, None),
            impact_analysis(&impact, None),
        ] {
            assert_eq!(
                options.root.as_deref(),
                Some(std::path::Path::new("/project"))
            );
            assert_eq!(options.type_aware.enabled, Some(true));
            assert_eq!(
                options.type_aware.projects,
                [std::path::PathBuf::from("tsconfig.json")]
            );
            assert_eq!(
                options.type_aware.require,
                fallow_config::TypeAwareRequire::Complete
            );
            assert!(options.type_aware_require_explicit);
            assert!(options.explain);
        }
    }

    #[tokio::test]
    async fn semantic_symbol_validation_errors_are_structured_json() {
        let result = run_symbol_trace(SemanticSymbolParams {
            file: " ".to_string(),
            export_name: String::new(),
            root: None,
            config: None,
            allow_remote_extends: None,
            type_aware_projects: None,
            type_aware_require: None,
            no_cache: None,
            threads: None,
            max_output_bytes: None,
        })
        .await
        .expect("validation stays a tool result");

        assert_eq!(result.is_error, Some(true));
        let text = match &result.content[0] {
            rmcp::model::ContentBlock::Text(text) => &text.text,
            _ => panic!("expected text content"),
        };
        let body: serde_json::Value =
            serde_json::from_str(text).expect("structured validation error");
        assert_eq!(body["error"], true);
        assert_eq!(body["exit_code"], 2);
        assert_eq!(body["message"], "file must not be empty");
    }

    #[test]
    fn class_method_impact_uses_the_exact_selector() {
        let params = SemanticImpactParams {
            file: "src/repository.ts".to_string(),
            target: SemanticImpactSelector::ClassMethod(SemanticClassMethodSelector {
                class_name: "UserRepository".to_string(),
                member_name: "save".to_string(),
            }),
            root: Some("/project".to_string()),
            config: None,
            allow_remote_extends: None,
            type_aware_projects: Some(vec!["tsconfig.json".to_string()]),
            type_aware_require: None,
            no_cache: None,
            threads: None,
            max_output_bytes: None,
        };
        assert_eq!(
            impact_target(&params).expect("valid class method selector"),
            "UserRepository.save"
        );
    }

    #[test]
    fn export_impact_uses_the_export_name() {
        let params = SemanticImpactParams {
            file: "src/api.ts".to_string(),
            target: SemanticImpactSelector::Export(SemanticExportSelector {
                export_name: "load".to_string(),
            }),
            root: None,
            config: None,
            allow_remote_extends: None,
            type_aware_projects: None,
            type_aware_require: None,
            no_cache: None,
            threads: None,
            max_output_bytes: None,
        };
        assert_eq!(
            impact_target(&params).expect("valid export selector"),
            "load"
        );
    }

    #[test]
    fn class_method_impact_rejects_ambiguous_selector_delimiters() {
        let params = SemanticImpactParams {
            file: "src/repository.ts".to_string(),
            target: SemanticImpactSelector::ClassMethod(SemanticClassMethodSelector {
                class_name: "Nested.Repository".to_string(),
                member_name: "save".to_string(),
            }),
            root: None,
            config: None,
            allow_remote_extends: None,
            type_aware_projects: None,
            type_aware_require: None,
            no_cache: None,
            threads: None,
            max_output_bytes: None,
        };

        assert!(impact_target(&params).is_err());
    }
}
