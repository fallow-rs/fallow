//! Keep the text of a config file outside the project out of tool errors.
//!
//! The `config` of a tool call can name any file that the user can read. The
//! error of a config that does not load quotes field names and values.
//! For a `config` outside the allowed roots and outside the project, the
//! error names the file and the position only. The config loader has the same
//! policy for a file of the `extends` chain, and the coverage reader has it
//! for a coverage map.

use std::path::Path;

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResponse, ContentBlock};
use serde_json::{Map, Value};

use crate::root_scope::RootScope;

/// The error codes that only quote an argument of the call. Other
/// `FALLOW_INVALID_` codes can quote a value of the config file, for example
/// `FALLOW_INVALID_COVERAGE_ROOT` for `health.coverageRoot`.
const ARGUMENT_CODES: [&str; 8] = [
    "FALLOW_INVALID_ROOT",
    "FALLOW_INVALID_CONFIG_PATH",
    "FALLOW_INVALID_THREADS",
    "FALLOW_INVALID_DIFF_FILE",
    "FALLOW_INVALID_FINDING_ID",
    "FALLOW_INVALID_TRACE_OPTIONS",
    "FALLOW_INVALID_GUARD_TARGET",
    "FALLOW_INVALID_INSPECT_TARGET",
];

/// Code-config errors that quote no user config text, so their help text
/// passes through outside-root redaction intact.
const SAFE_CODE_CONFIG_CODES: [&str; 4] = [
    "FALLOW_CODE_CONFIG_UNTRUSTED",
    "FALLOW_CODE_RUNTIME_NOT_FOUND",
    "FALLOW_CODE_RUNTIME_TOO_OLD",
    "FALLOW_CODE_CONFIG_TIMEOUT",
];

/// Code-config errors that can quote user config text and must be redacted
/// when the config lies outside allowed roots.
const REDACTED_CODE_CONFIG_CODES: [&str; 5] = [
    "FALLOW_CODE_CONFIG_EVAL_FAILED",
    "FALLOW_CODE_CONFIG_INVALID_EXPORT",
    "FALLOW_CODE_CONFIG_PROTOCOL",
    "FALLOW_CODE_CONFIG_EXTENDS",
    "FALLOW_CODE_RULE_FAILED",
];

/// The `config` argument of one tool call, with the arguments that decide
/// what an error can quote.
pub struct ConfigArgument {
    config: String,
    root: String,
    has_coverage: bool,
}

impl ConfigArgument {
    /// The arguments of a call that names a config file.
    pub fn of(arguments: &Map<String, Value>) -> Option<Self> {
        let text = |name| arguments.get(name).and_then(Value::as_str);
        let config = text("config").filter(|config| !config.is_empty())?;
        let root = text("root").filter(|root| !root.is_empty());
        Some(Self {
            config: config.to_owned(),
            root: root.unwrap_or(".").to_owned(),
            has_coverage: text("coverage").is_some(),
        })
    }

    /// The error body to send for `error`, the error body of the call. `cwd`
    /// is the working directory of the server.
    pub fn redact(&self, error: String, scope: &RootScope, cwd: &Path) -> String {
        let body = match serde_json::from_str(&error) {
            Ok(Value::Object(body)) => Some(body),
            _ => None,
        };
        if !self.can_quote_the_file(&error, body.as_ref()) || self.is_inside(scope, cwd) {
            return error;
        }
        let code = body.as_ref().and_then(|body| body.get("code"));
        let is_load_code = code.is_none_or(|code| {
            code == "FALLOW_CONFIG_LOAD_FAILED"
                || code
                    .as_str()
                    .is_some_and(|s| REDACTED_CODE_CONFIG_CODES.contains(&s))
        });
        let problem = if is_load_code {
            let position = position_in(&error)
                .map(|(line, column)| format!(" at line {line} column {column}"))
                .unwrap_or_default();
            format!(
                "failed to load config: `{}` does not load{position}",
                self.config
            )
        } else {
            format!(
                "a setting of the config file `{}` is not valid",
                self.config
            )
        };
        let message =
            format!("{problem}. The text of a config file outside the project is not shown");
        let Some(mut body) = body else {
            return crate::tools::validation_error_body(message);
        };
        body.retain(|key, value| {
            matches!(key.as_str(), "code" | "context") || !(value.is_string() || value.is_object())
        });
        body.insert("message".to_owned(), message.into());
        Value::Object(body).to_string()
    }

    /// Whether `error` can hold text of the config file. Such an error speaks
    /// of a config, names the file, or is about a setting of the file.
    fn can_quote_the_file(&self, error: &str, body: Option<&Map<String, Value>>) -> bool {
        let field = |name| body.and_then(|body| body.get(name)).and_then(Value::as_str);
        if field("code").is_some_and(|code| {
            code.starts_with("FALLOW_MCP_")
                || ARGUMENT_CODES.contains(&code)
                || SAFE_CODE_CONFIG_CODES.contains(&code)
        }) {
            return false;
        }
        let is_setting = match field("context") {
            Some("health.coverageRoot") => true,
            Some("health.coverage") => !self.has_coverage,
            _ => false,
        };
        let name = Path::new(&self.config).file_name();
        is_setting
            || error.to_ascii_lowercase().contains("config")
            || name.is_some_and(|name| error.contains(&*name.to_string_lossy()))
    }

    /// Whether the config is a file of an allowed root or of the project. The
    /// project of a monorepo package is the full checkout.
    fn is_inside(&self, scope: &RootScope, cwd: &Path) -> bool {
        scope.contains(&self.config, cwd)
            || RootScope::Within(vec![fallow_config::project_scope_base(
                &cwd.join(&self.root),
            )])
            .contains(&self.config, cwd)
    }
}

/// Run the `work` of one tool call and [`ConfigArgument::redact`] its error.
pub async fn with_redacted_config<F>(
    config: Option<ConfigArgument>,
    scope: &RootScope,
    work: F,
) -> Result<CallToolResponse, McpError>
where
    F: Future<Output = Result<CallToolResponse, McpError>>,
{
    let mut response = Box::pin(work).await;
    if let Some(config) = config
        && let Ok(CallToolResponse::Complete(result)) = &mut response
        && result.is_error == Some(true)
    {
        let cwd = std::env::current_dir().unwrap_or_default();
        for block in &mut result.content {
            if let Some(text) = block.as_text() {
                let shown = config.redact(text.text.clone(), scope, &cwd);
                if shown != text.text {
                    result.structured_content = None;
                    *block = ContentBlock::text(shown);
                }
            }
        }
    }
    response
}

/// The first `line <n> column <n>` of `text`.
fn position_in(text: &str) -> Option<(u64, u64)> {
    let number = |text: &str| {
        let end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        text[..end].parse::<u64>().ok()
    };
    text.match_indices("line ").find_map(|(start, word)| {
        let rest = &text[start + word.len()..];
        let line = number(rest)?;
        let (_, column) = rest.split_once(" column ")?;
        Some((line, number(column)?))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    struct Fixture {
        dir: tempfile::TempDir,
        scope: RootScope,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            std::fs::create_dir(dir.path().join("project")).expect("project");
            for file in ["secret.json", "project/own.json"] {
                std::fs::write(dir.path().join(file), "{}").expect("config");
            }
            let scope = RootScope::for_listed(None, &dir.path().join("project"));
            Self { dir, scope }
        }

        fn redact(&self, config: &str, error: &Value) -> String {
            let root = self.dir.path().join("project");
            let arguments = json!({ "config": config, "root": root });
            ConfigArgument::of(arguments.as_object().expect("arguments"))
                .expect("a config")
                .redact(error.to_string(), &self.scope, &root)
        }
    }

    fn load_error() -> Value {
        json!({
            "error": true,
            "message": "failed to load config: unknown field `password` at line 2 column 13",
            "help": "remove `password`",
            "code": "FALLOW_CONFIG_LOAD_FAILED",
            "context": "analysis.configPath",
            "exit_code": 2
        })
    }

    #[test]
    fn a_config_outside_the_project_shows_the_position_only() {
        let shown = Fixture::new().redact("../secret.json", &load_error());
        assert!(!shown.contains("password"), "{shown}");
        let body: Value = serde_json::from_str(&shown).expect("a JSON body");
        assert_eq!(body["code"], "FALLOW_CONFIG_LOAD_FAILED");
        assert_eq!(body["exit_code"], 2);
        let message = body["message"].as_str().expect("a message");
        assert!(message.contains("secret.json"), "{message}");
        assert!(message.contains("line 2 column 13"), "{message}");
    }

    #[test]
    fn a_config_inside_the_project_keeps_its_error() {
        let shown = Fixture::new().redact("own.json", &load_error());
        assert_eq!(shown, load_error().to_string());
    }

    #[test]
    fn an_error_from_before_the_read_is_kept() {
        for error in [
            json!({ "error": true, "code": "FALLOW_INVALID_CONFIG_PATH", "message": "config file does not exist" }),
            json!({ "error": true, "code": "FALLOW_MCP_INVALID_ARGUMENT", "message": "use config" }),
            json!({ "error": true, "message": "min_occurrences must be at least 2" }),
        ] {
            let shown = Fixture::new().redact("../secret.json", &error);
            assert_eq!(shown, error.to_string());
        }
    }

    #[test]
    fn a_value_of_a_config_setting_is_not_shown() {
        for (code, context) in [
            ("FALLOW_INVALID_COVERAGE_ROOT", "health.coverageRoot"),
            ("FALLOW_INVALID_COVERAGE_PATH", "health.coverage"),
        ] {
            let error = json!({
                "error": true, "message": "got 'HUNTER2'", "code": code, "context": context
            });
            let shown = Fixture::new().redact("../secret.json", &error);
            assert!(!shown.contains("HUNTER2"), "{shown}");
            assert!(shown.contains(context), "{shown}");
        }
    }

    #[test]
    fn a_text_error_that_names_the_file_is_replaced() {
        let arguments = json!({ "config": "/outside/secret.json" });
        let shown = ConfigArgument::of(arguments.as_object().expect("arguments"))
            .expect("a config")
            .redact(
                "cannot parse secret.json: HUNTER2".to_owned(),
                &RootScope::Within(Vec::new()),
                &std::env::temp_dir(),
            );
        assert!(!shown.contains("HUNTER2"), "{shown}");
    }

    #[test]
    fn the_opt_out_of_the_root_check_keeps_the_error() {
        let arguments = json!({ "config": "/outside/secret.json" });
        let shown = ConfigArgument::of(arguments.as_object().expect("arguments"))
            .expect("a config")
            .redact(load_error().to_string(), &RootScope::Any, Path::new("/"));
        assert_eq!(shown, load_error().to_string());
    }

    #[test]
    fn code_config_redaction_keeps_safe_help_and_redacts_eval_failures() {
        let untrusted = json!({
            "error": true,
            "code": "FALLOW_CODE_CONFIG_UNTRUSTED",
            "message": "refusing to execute code config",
            "help": "Pass --code-config allow or set FALLOW_CODE_CONFIG=allow.",
            "exit_code": 2
        });
        let shown = Fixture::new().redact("../fallow.config.ts", &untrusted);
        assert_eq!(shown, untrusted.to_string());

        let eval_failed = json!({
            "error": true,
            "code": "FALLOW_CODE_CONFIG_EVAL_FAILED",
            "message": "SECRET_TOKEN_VALUE exploded at line 3 column 5",
            "help": "Fix the thrown error.",
            "exit_code": 2
        });
        let redacted = Fixture::new().redact("../fallow.config.ts", &eval_failed);
        assert!(!redacted.contains("SECRET_TOKEN_VALUE"), "{redacted}");
        let body: Value = serde_json::from_str(&redacted).expect("json");
        assert_eq!(body["code"], "FALLOW_CODE_CONFIG_EVAL_FAILED");
        assert!(body.get("help").is_none(), "{redacted}");
    }
}
