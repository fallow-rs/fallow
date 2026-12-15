use crate::params::GuardParams;

use rmcp::ErrorData as McpError;
use rmcp::model::CallToolResult;

use super::validation_error_body;
#[cfg(test)]
use super::{push_remote_extends, push_str_flag};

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
    let opts = analysis(
        super::api_runtime::SharedParams {
            root: params.root.as_deref(),
            allow_remote_extends: params.allow_remote_extends,
            ..Default::default()
        },
        None,
        None,
        token,
    );
    api::guard::report(&opts, &params.files)
}

fn validate_guard(params: &GuardParams) -> Result<(), String> {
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
/// Build CLI arguments for the `guard` tool.
pub fn build_guard_args(params: &GuardParams) -> Result<Vec<String>, String> {
    validate_guard(params)?;
    let mut args = vec![
        "guard".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--quiet".to_string(),
    ];

    push_str_flag(&mut args, "--root", params.root.as_deref());
    push_remote_extends(&mut args, params.allow_remote_extends);
    args.extend(params.files.iter().cloned());
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_extends_is_forwarded_only_when_explicitly_enabled() {
        for (value, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let params = GuardParams {
                files: vec!["src/main.ts".to_string()],
                root: None,
                allow_remote_extends: value,
                max_output_bytes: None,
            };

            assert_eq!(
                build_guard_args(&params)
                    .expect("plain file entries are valid")
                    .contains(&"--allow-remote-extends".to_string()),
                expected
            );
        }
    }

    #[test]
    fn flag_like_file_entries_are_rejected_not_parsed_as_flags() {
        let params = GuardParams {
            files: vec!["--allow-remote-extends".to_string()],
            root: None,
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let msg = build_guard_args(&params).expect_err("flag-like entry must be rejected");
        assert!(msg.contains("must not start with '-'"));
        assert!(msg.contains("'--allow-remote-extends'"));
    }

    #[test]
    fn empty_file_entries_are_rejected() {
        let params = GuardParams {
            files: vec!["  ".to_string()],
            root: None,
            allow_remote_extends: None,
            max_output_bytes: None,
        };

        let msg = build_guard_args(&params).expect_err("empty entry must be rejected");
        assert!(msg.contains("must not be empty"));
        assert!(msg.contains("'  '"));
    }
}
