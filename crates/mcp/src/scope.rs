//! The tools that one server process enables.
//!
//! By default, a server enables every tool. The person who configures the
//! server can narrow that set, so that a client sees fewer tools or no tool
//! that writes:
//!
//! - `--read-only` or `FALLOW_MCP_READ_ONLY` removes each tool that edits files
//!   or submits feedback.
//! - `--toolsets <csv>` or `FALLOW_MCP_TOOLSETS` keeps only the named toolsets
//!   and tools.
//!
//! A flag wins over its environment variable, and both limits apply together.
//! A value that the server does not understand stops the server at startup. A
//! typing error must not enable a tool that the person wanted to disable.

use std::collections::BTreeSet;

use fallow_types::mcp_manifest::MCP_TOOLS;

/// The environment variable of `--read-only`.
const READ_ONLY_ENV: &str = "FALLOW_MCP_READ_ONLY";
/// The environment variable of `--toolsets`.
const TOOLSETS_ENV: &str = "FALLOW_MCP_TOOLSETS";

const READ_ONLY_FLAG: &str = "--read-only";
const TOOLSETS_FLAG: &str = "--toolsets";

/// The token that routes the multicall `fallow` binary to the MCP server.
const MCP_SERVER_SUBCOMMAND: &str = "mcp-server";

/// The toolset that enables every tool.
const ALL_TOOLSET: &str = "all";

/// The named toolsets. A toolset wins over a tool with the same name, so
/// `trace` enables both `inspect` and `trace`.
const TOOLSETS: &[(&str, &[&str])] = &[
    ("analysis", &["analyze", "audit", "guard", "security"]),
    ("trace", &["inspect", "trace"]),
    ("fix", &["fix_preview", "fix_apply"]),
    ("introspection", &["explain", "project"]),
    ("mutation", &["mutation"]),
    ("similar", &["similar_code"]),
    ("similar_code", &["similar_code"]),
    ("coverage", &["coverage"]),
    ("composition", &["code_execute"]),
    ("feedback", &["feedback"]),
];

/// The part of [`disabled_message`] that is the same for every tool.
pub const DISABLED_BY_CONFIGURATION: &str = "is disabled by server configuration.";

/// The refusal of a call to a tool that the server configuration disables.
pub fn disabled_message(tool: &str) -> String {
    format!("tool '{tool}' {DISABLED_BY_CONFIGURATION}")
}

/// The set of enabled tools. It never changes after the server starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerScope {
    enabled: BTreeSet<&'static str>,
}

impl ServerScope {
    /// Every tool.
    pub fn all() -> Self {
        Self {
            enabled: MCP_TOOLS.iter().map(|tool| tool.name).collect(),
        }
    }

    /// Reconstruct a scope from serialized tool names sent to the Code Mode
    /// snippet process. Unknown names are ignored.
    pub fn from_enabled_names(names: &[String]) -> Self {
        let enabled = MCP_TOOLS
            .iter()
            .map(|tool| tool.name)
            .filter(|name| names.iter().any(|candidate| candidate == name))
            .collect();
        Self { enabled }
    }

    /// The scope from `args` and the environment of this process.
    pub fn from_process_env(args: Vec<String>) -> Result<Self, String> {
        // A value that is not valid UTF-8 becomes an unknown value, which is
        // an error. To ignore it would enable every tool.
        let env = |name| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
        Self::from_args_and_env(
            args,
            env(READ_ONLY_ENV).as_deref(),
            env(TOOLSETS_ENV).as_deref(),
        )
    }

    /// The scope from `args`, which do not hold the program name, and from the
    /// values of the two environment variables. An empty variable counts as
    /// unset.
    pub fn from_args_and_env(
        args: impl IntoIterator<Item = String>,
        read_only_env: Option<&str>,
        toolsets_env: Option<&str>,
    ) -> Result<Self, String> {
        let flags = Flags::parse(args)?;
        let toolsets_env = toolsets_env.filter(|value| !value.trim().is_empty());
        let mut scope = match (&flags.toolsets, toolsets_env) {
            (Some(csv), _) => Self::from_toolsets(csv, TOOLSETS_FLAG)?,
            (None, Some(csv)) => Self::from_toolsets(csv, TOOLSETS_ENV)?,
            (None, None) => Self::all(),
        };
        if flags.read_only || read_only_from_env(read_only_env)? {
            scope.enabled.retain(|name| {
                MCP_TOOLS
                    .iter()
                    .any(|tool| tool.name == *name && tool.read_only)
            });
        }
        if scope.enabled.is_empty() {
            return Err(format!(
                "the server configuration enables no tool. Add a read-only tool to \
                 {TOOLSETS_FLAG}, or remove {READ_ONLY_FLAG}."
            ));
        }
        Ok(scope)
    }

    /// The tools of a comma-separated list. `source` names the flag or the
    /// variable in an error.
    fn from_toolsets(csv: &str, source: &str) -> Result<Self, String> {
        let mut enabled = BTreeSet::new();
        for entry in csv
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let name = entry.to_ascii_lowercase();
            if name == ALL_TOOLSET {
                enabled.extend(Self::all().enabled);
            } else if let Some((_, tools)) = TOOLSETS.iter().find(|(toolset, _)| *toolset == name) {
                enabled.extend(tools.iter().copied());
            } else if let Some(tool) = MCP_TOOLS.iter().find(|tool| tool.name == name) {
                enabled.insert(tool.name);
            } else {
                return Err(format!(
                    "unknown toolset '{entry}' in {source}. {}",
                    known_names()
                ));
            }
        }
        if enabled.is_empty() {
            return Err(format!("{source} names no toolset. {}", known_names()));
        }
        Ok(Self { enabled })
    }

    /// Whether the server advertises and runs `tool`.
    pub fn allows(&self, tool: &str) -> bool {
        self.enabled.contains(tool)
    }

    /// The names of the enabled tools.
    pub fn enabled_tools(&self) -> &BTreeSet<&'static str> {
        &self.enabled
    }

    /// Whether the server configuration disables at least one tool.
    pub fn is_restricted(&self) -> bool {
        self.enabled.len() < MCP_TOOLS.len()
    }
}

fn known_names() -> String {
    let toolsets: Vec<&str> = TOOLSETS.iter().map(|(name, _)| *name).collect();
    let tools: Vec<&str> = MCP_TOOLS.iter().map(|tool| tool.name).collect();
    format!(
        "Toolsets: {ALL_TOOLSET}, {}. Tools: {}.",
        toolsets.join(", "),
        tools.join(", ")
    )
}

fn read_only_from_env(value: Option<&str>) -> Result<bool, String> {
    let value = value.unwrap_or_default().trim();
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" => Ok(true),
        "" | "0" | "false" => Ok(false),
        _ => Err(format!(
            "invalid value '{value}' for {READ_ONLY_ENV}. Use 1, true, 0 or false."
        )),
    }
}

/// The scope flags of the command line.
#[derive(Default)]
struct Flags {
    read_only: bool,
    toolsets: Option<String>,
}

impl Flags {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = args.into_iter().peekable();
        args.next_if(|arg| arg == MCP_SERVER_SUBCOMMAND);
        let mut flags = Self::default();
        while let Some(arg) = args.next() {
            let toolsets = match arg.split_once('=') {
                _ if arg == READ_ONLY_FLAG => {
                    flags.read_only = true;
                    continue;
                }
                _ if arg == TOOLSETS_FLAG => args
                    .next_if(|value| !value.starts_with('-'))
                    .ok_or_else(|| format!("{TOOLSETS_FLAG} needs a value. {}", known_names()))?,
                Some((TOOLSETS_FLAG, value)) => value.to_owned(),
                _ => {
                    return Err(format!(
                        "unknown argument '{arg}'. Use {READ_ONLY_FLAG}, {TOOLSETS_FLAG} <csv> \
                         or --version."
                    ));
                }
            };
            if flags.toolsets.replace(toolsets).is_some() {
                return Err(format!(
                    "{TOOLSETS_FLAG} is set more than once. Use one comma-separated list."
                ));
            }
        }
        Ok(flags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(
        args: &[&str],
        read_only_env: Option<&str>,
        toolsets_env: Option<&str>,
    ) -> Result<ServerScope, String> {
        ServerScope::from_args_and_env(
            args.iter().map(ToString::to_string),
            read_only_env,
            toolsets_env,
        )
    }

    fn tools(args: &[&str]) -> Vec<&'static str> {
        let scope = scope(args, None, None).expect("valid arguments");
        scope.enabled_tools().iter().copied().collect()
    }

    #[test]
    fn no_configuration_enables_every_tool() {
        for args in [&[][..], &["mcp-server"]] {
            let scope = scope(args, None, None).unwrap();
            assert_eq!(scope, ServerScope::all());
            assert!(!scope.is_restricted());
            assert!(MCP_TOOLS.iter().all(|tool| scope.allows(tool.name)));
            assert!(!scope.allows("no_such_tool"));
        }
    }

    #[test]
    fn the_toolsets_cover_exactly_the_manifest_tools() {
        let members: BTreeSet<&str> = TOOLSETS
            .iter()
            .flat_map(|(_, tools)| tools.iter().copied())
            .collect();
        assert_eq!(&members, ServerScope::all().enabled_tools());
    }

    #[test]
    fn read_only_removes_each_tool_that_writes() {
        for args in [&["--read-only"][..], &["mcp-server", "--read-only"]] {
            let scope = scope(args, None, None).unwrap();
            assert!(scope.is_restricted());
            for tool in MCP_TOOLS {
                assert_eq!(scope.allows(tool.name), tool.read_only, "{}", tool.name);
            }
            assert!(!scope.allows("fix_apply"));
            assert!(!scope.allows("feedback"));
        }
    }

    #[test]
    fn the_read_only_variable_accepts_the_documented_values() {
        for (value, read_only) in [
            ("1", true),
            ("true", true),
            (" TRUE ", true),
            ("0", false),
            ("False", false),
            ("", false),
        ] {
            let scope = scope(&[], Some(value), None).unwrap();
            assert_eq!(scope.is_restricted(), read_only, "{value:?}");
        }
        let error = scope(&[], Some("yes"), None).unwrap_err();
        assert!(error.contains("FALLOW_MCP_READ_ONLY"), "{error}");
        assert!(error.contains("'yes'"), "{error}");
    }

    #[test]
    fn a_toolset_expands_to_its_tools() {
        for (name, expected) in [
            ("analysis", &["analyze", "audit", "guard", "security"][..]),
            ("trace", &["inspect", "trace"]),
            ("fix", &["fix_apply", "fix_preview"]),
            ("introspection", &["explain", "project"]),
            ("mutation", &["mutation"]),
            ("similar", &["similar_code"]),
            ("similar_code", &["similar_code"]),
            ("coverage", &["coverage"]),
            ("composition", &["code_execute"]),
            ("feedback", &["feedback"]),
        ] {
            assert_eq!(tools(&["--toolsets", name]), expected, "{name}");
            assert_eq!(tools(&[&format!("--toolsets={name}")]), expected, "{name}");
        }
        assert_eq!(
            scope(&["--toolsets=all"], None, None).unwrap(),
            ServerScope::all()
        );
    }

    #[test]
    fn a_list_accepts_tool_names_spaces_and_any_case() {
        assert_eq!(
            tools(&["--toolsets", " Analyze, AUDIT ,inspect,, introspection"]),
            ["analyze", "audit", "explain", "inspect", "project"]
        );
        for tool in MCP_TOOLS {
            assert!(tools(&["--toolsets", tool.name]).contains(&tool.name));
        }
    }

    #[test]
    fn the_flags_work_after_the_multicall_token() {
        assert_eq!(
            tools(&["mcp-server", "--toolsets", "fix", "--read-only"]),
            ["fix_preview"]
        );
        let error = scope(&["--read-only", "mcp-server"], None, None).unwrap_err();
        assert!(error.contains("'mcp-server'"), "{error}");
    }

    #[test]
    fn a_flag_wins_over_its_variable() {
        let from_env = scope(&[], None, Some("coverage")).unwrap();
        assert_eq!(from_env.enabled_tools(), &BTreeSet::from(["coverage"]));
        for env in ["coverage", "nonexistent"] {
            let from_flag = scope(&["--toolsets=mutation"], None, Some(env)).unwrap();
            assert_eq!(from_flag.enabled_tools(), &BTreeSet::from(["mutation"]));
        }
        let read_only = scope(&["--read-only"], Some("0"), None).unwrap();
        assert!(!read_only.allows("fix_apply"));
    }

    #[test]
    fn the_two_limits_apply_together_from_either_source() {
        let expected = BTreeSet::from(["fix_preview"]);
        for (args, read_only, toolsets) in [
            (&["--read-only", "--toolsets=fix"][..], None, None),
            (&["--read-only"], None, Some("fix")),
            (&["--toolsets=fix"], Some("1"), None),
            (&[], Some("true"), Some("fix")),
        ] {
            let scope = scope(args, read_only, toolsets).unwrap();
            assert_eq!(scope.enabled_tools(), &expected, "{args:?}");
        }
    }

    #[test]
    fn an_empty_toolsets_variable_counts_as_unset() {
        for value in ["", "  "] {
            assert_eq!(scope(&[], None, Some(value)).unwrap(), ServerScope::all());
        }
    }

    #[test]
    fn invalid_arguments_are_refused_with_their_name() {
        for (args, expected) in [
            (&["--unknown-flag"][..], "'--unknown-flag'"),
            (&["extra"], "'extra'"),
            (&["--read-only=false"], "'--read-only=false'"),
            (&["--toolsets"], "--toolsets needs a value"),
            (&["--toolsets", "--read-only"], "--toolsets needs a value"),
            (&["--toolsets="], "--toolsets names no toolset"),
            (&["--toolsets", " , "], "--toolsets names no toolset"),
            (&["--toolsets=analysis,Nope"], "unknown toolset 'Nope'"),
            (&["--toolsets=fix", "--toolsets=trace"], "more than once"),
        ] {
            let error = scope(args, None, None).unwrap_err();
            assert!(error.contains(expected), "{args:?}: {error}");
        }
        let error = scope(&[], None, Some("nonexistent")).unwrap_err();
        assert!(
            error.contains("unknown toolset 'nonexistent' in FALLOW_MCP_TOOLSETS"),
            "{error}"
        );
        assert!(error.contains("introspection"), "{error}");
        assert!(error.contains("code_execute"), "{error}");
    }

    #[test]
    fn a_scope_without_tools_is_refused() {
        for toolsets in ["feedback", "fix_apply", "feedback,fix_apply"] {
            let error = scope(&["--read-only", "--toolsets", toolsets], None, None).unwrap_err();
            assert!(error.contains("enables no tool"), "{toolsets}: {error}");
        }
    }
}
