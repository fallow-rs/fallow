use crate::params::GuardParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;

pub async fn run_guard(params: GuardParams) -> Result<CallToolResult, McpError> {
    let limit = params.max_output_bytes;
    super::embedded::call("guard", params, limit, run_guard_report).await
}

pub(super) fn run_guard_report(
    params: &GuardParams,
    token: super::embedded::Token,
) -> super::embedded::Report {
    use super::embedded::*;
    use fallow_engine::programmatic as api;
    validate_guard(params).map_err(invalid)?;
    api::guard::report(&analysis_from_params(params, token), &params.files)
}

fn analysis_from_params(
    params: &GuardParams,
    token: super::embedded::Token,
) -> fallow_engine::programmatic::AnalysisOptions {
    super::embedded::analysis(
        super::api_runtime::SharedParams {
            root: params.root.as_deref(),
            allow_remote_extends: params.allow_remote_extends,
            ..Default::default()
        },
        None,
        None,
        token,
    )
}

fn validate_guard(params: &GuardParams) -> Result<(), String> {
    if params.files.is_empty() {
        return Err(validation_error_body(
            "files must contain at least one path",
        ));
    }
    for file in &params.files {
        if file.trim().is_empty() {
            return Err(validation_error_body(format!(
                "files entries must not be empty (got '{file}')"
            )));
        }
        if file.starts_with('-') {
            return Err(validation_error_body(format!(
                "files entries must not start with '-' (got '{file}')"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_extends_is_forwarded_only_when_explicitly_enabled() {
        for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let params = GuardParams {
                files: vec!["src/main.ts".to_string()],
                root: Some("/repo".to_string()),
                allow_remote_extends: value,
                max_output_bytes: None,
            };
            validate_guard(&params).expect("plain file entries are valid");
            let analysis = analysis_from_params(&params, None);

            assert_eq!(analysis.allow_remote_extends, expected);
            assert_eq!(
                analysis.root.as_deref(),
                Some(std::path::Path::new("/repo"))
            );
        }
    }

    #[test]
    fn every_file_entry_reaches_the_report_in_order() {
        let project = tempfile::tempdir().expect("temporary project");
        std::fs::write(project.path().join("package.json"), r#"{"name":"guard"}"#)
            .expect("package.json");
        let files = ["src/new.ts", "src/domain/user.ts"];
        let params = GuardParams {
            files: files.map(str::to_string).to_vec(),
            root: Some(project.path().display().to_string()),
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let report = run_guard_report(&params, None).expect("guard report");

        let reported: Vec<_> = report["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|file| file["path"].as_str().expect("path"))
            .collect();
        assert_eq!(reported, files);
    }

    #[test]
    fn flag_like_file_entries_are_rejected_not_parsed_as_flags() {
        let params = GuardParams {
            files: vec!["--allow-remote-extends".to_string()],
            root: None,
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let msg = validate_guard(&params).expect_err("flag-like entry must be rejected");
        assert!(msg.contains("must not start with '-'"));
        assert!(msg.contains("'--allow-remote-extends'"));
    }

    #[test]
    fn empty_files_list_is_rejected() {
        let params = GuardParams {
            files: Vec::new(),
            root: None,
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let msg = validate_guard(&params).expect_err("empty files list must be rejected");
        assert!(msg.contains("at least one path"), "{msg}");
        let err = run_guard_report(&params, None).expect_err("report must reject empty files list");
        assert!(err.message.contains("at least one path"), "{}", err.message);
    }

    #[test]
    fn empty_file_entries_are_rejected() {
        let params = GuardParams {
            files: vec!["  ".to_string()],
            root: None,
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let msg = validate_guard(&params).expect_err("empty entry must be rejected");
        assert!(msg.contains("must not be empty"));
        assert!(msg.contains("'  '"));
    }
}
