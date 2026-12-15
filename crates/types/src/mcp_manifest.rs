//! Machine-readable manifest of the tools exposed by the fallow MCP server.
//!
//! Single source of truth shared by `fallow schema` (the agent-facing
//! capability manifest in `crates/cli`) and the telemetry tool-name
//! allowlist. The MCP server itself defines full wire descriptions in method
//! docs consumed by rmcp `#[tool]` attributes in `crates/mcp`; drift tests
//! there assert this manifest stays in sync with the live tool router while
//! keeping the two description roles distinct.
//!
//! The one-line `description` strings here are intentional, agent-facing
//! prose authored for the capability manifest. They deliberately do NOT
//! duplicate the longer rmcp tool descriptions in `crates/mcp` (those are
//! the MCP wire surface; these are the introspection surface). The
//! `cli_command` field carries the nearest CLI analogue so agents have one
//! manifest-backed fallback when MCP is unavailable.

/// License tier required to use a tool's full functionality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpToolLicense {
    /// Fully free; no license involved.
    Free,
    /// A free tier exists (single local capture); continuous or
    /// multi-capture use requires an active license.
    Freemium,
}

impl McpToolLicense {
    /// Kebab-case wire value for JSON output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Freemium => "freemium",
        }
    }
}

/// Static metadata for one MCP tool.
#[derive(Debug, Clone, Copy)]
pub struct McpToolInfo {
    /// Wire tool name (matches the rmcp `#[tool]` method name).
    pub name: &'static str,
    /// Coarse grouping for doc generators: `analysis`, `trace`, `fix`,
    /// `introspection`, `runtime-coverage`, or `composition`.
    pub kind: &'static str,
    /// One-line agent-facing description (fresh prose, not the rmcp
    /// description string).
    pub description: &'static str,
    /// Nearest CLI command for agents that need to fall back from MCP to a
    /// subprocess. `None` is reserved for composition-only tools with no CLI
    /// analogue.
    pub cli_command: Option<&'static str>,
    /// The CLI command for each kind, action or view.
    pub cli_commands: &'static [(&'static str, &'static str)],
    /// Distinctive parameters (a deliberate subset; the live MCP input
    /// schema is authoritative for the full parameter list).
    pub key_params: &'static [&'static str],
    /// License tier.
    pub license: McpToolLicense,
    /// Free/paid nuance; populated exactly when `license` is `Freemium`.
    pub license_note: Option<&'static str>,
    /// False for a file edit or a feedback submission.
    pub read_only: bool,
    /// Whether the tool edits source files of the project. `fix_apply` is
    /// `true`. A tool that writes only a report or baseline file on request
    /// is `false`, and so is every read-only tool.
    pub modifies_source: bool,
    /// camelCase host-API alias when the tool is reachable from Code Mode
    /// (`code_execute`), `None` when it is not. This field is the single
    /// source of truth for the Code Mode allowlist: `crates/mcp` builds its
    /// sandbox bindings from it and drift tests there bind it to the
    /// `CodeModeTool` enum in both directions.
    pub code_mode_alias: Option<&'static str>,
}

impl McpToolInfo {
    /// The `fallow schema` `mcp_tools` row for this tool, also served verbatim
    /// inside the `fallow://tools` MCP resource so both projections agree.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "name": self.name,
            "kind": self.kind,
            "description": self.description,
            "cli_command": self.cli_command,
            "cli_commands": self.cli_commands.iter().map(|(key,value)|(*key,*value)).collect::<std::collections::BTreeMap<_,_>>(),
            "key_params": self.key_params,
            "license": self.license.as_str(),
            "license_note": self.license_note,
            "read_only": self.read_only,
            "modifies_source": self.modifies_source,
            "code_mode_alias": self.code_mode_alias,
        })
    }
}

/// The read-only calls available to sandboxed snippets.
#[must_use]
pub fn code_mode_allowlist() -> Vec<(&'static str, &'static str)> {
    MCP_TOOLS
        .iter()
        .filter_map(|tool| tool.code_mode_alias.map(|alias| (alias, tool.name)))
        .collect()
}

/// Free/paid nuance attached to runtime-coverage capabilities. Shared with
/// the `fallow schema` rule rows so the wording cannot drift.
pub const RUNTIME_COVERAGE_LICENSE_NOTE: &str = "A single local runtime-coverage capture is free; continuous or multi-capture runtime monitoring requires an active license (fallow license activate).";

/// Free/paid nuance for the cloud runtime-coverage pull. Distinct from
/// [`RUNTIME_COVERAGE_LICENSE_NOTE`]: nothing local gates this one, the fallow
/// cloud account behind the API key does.
pub const CLOUD_RUNTIME_COVERAGE_LICENSE_NOTE: &str = "Reading runtime coverage from Fallow Cloud requires a FALLOW_API_KEY for a Team-tier organization. No local license is needed.";

/// Translate the two optional lists into one rule selection. An empty
/// inclusion selects no rules. An omitted list uses the project defaults.
pub fn rule_selection(
    only: Option<&[String]>,
    skip: Option<&[String]>,
    surface: crate::rules::RuleSurface,
) -> Result<crate::finding_filter_set::Selection<crate::rules::RuleSet>, String> {
    use crate::finding_filter_set::Selection;
    use crate::rules::{RuleSurface, resolve_rule_names};
    let (names, include) = match (only, skip) {
        (None, None) => return Ok(Selection::Default),
        (Some(_), Some(_)) => return Err("Use either `only_rules` or `skip_rules`.".into()),
        (Some(names), None) => (names, true),
        (None, Some(names)) => (names, false),
    };
    let rules = resolve_rule_names(names.iter().map(String::as_str), surface).map_err(|error| {
        let (other, kind) = match surface {
            RuleSurface::Architecture => (RuleSurface::DeadCode, "dead-code"),
            RuleSurface::DeadCode => (RuleSurface::Architecture, "architecture"),
        };
        let Some(name) = names
            .iter()
            .map(|name| name.trim())
            .find(|name| !surface.names().any(|(candidate, _)| candidate == *name))
        else {
            return error;
        };
        if other.names().any(|(candidate, _)| candidate == name) {
            return format!("Use kind = {kind} for rule '{name}'.");
        }
        if matches!(
            name,
            "dead-code" | "architecture" | "duplication" | "health"
        ) {
            return format!(
                "'{name}' is an analysis. Use only_analyses or skip_analyses with kind = combined."
            );
        }
        error
    })?;
    Ok(if include {
        Selection::Only(rules)
    } else {
        Selection::AllExcept(rules)
    })
}

/// Resolve the three analysis passes. Architecture uses the dead-code graph.
/// An omitted value leaves the choice to the project configuration.
pub fn analysis_selection(
    only: Option<&[String]>,
    skip: Option<&[String]>,
    audit: bool,
) -> Result<[Option<bool>; 3], String> {
    if only.is_some() && skip.is_some() {
        return Err("Use only_analyses or skip_analyses.".into());
    }
    let Some(names) = only.or(skip) else {
        return Ok([None; 3]);
    };
    if names.is_empty() {
        return Err("Give at least one analysis name.".into());
    }
    for name in names {
        let choices = ["dead-code", "architecture", "duplication", "health"];
        if !choices.contains(&name.as_str()) {
            if crate::rules::RULES.iter().any(|rule| rule.code == name)
                || crate::rules::RULE_GROUPS
                    .iter()
                    .any(|(group, _)| group == name)
            {
                return Err(format!("Use only_rules or skip_rules for rule '{name}'."));
            }
            let nearest = choices
                .into_iter()
                .min_by_key(|candidate| crate::levenshtein::levenshtein(name, candidate))
                .unwrap_or_default();
            return Err(format!(
                "Unknown analysis '{name}'. Did you mean '{nearest}'?"
            ));
        }
    }
    let has = |key: &str| names.iter().any(|name| name == key);
    let chosen = |name: &str| {
        if only.is_some() {
            Some(has(name))
        } else {
            has(name).then_some(false)
        }
    };
    let dead = if only.is_some() {
        Some(has("dead-code") || has("architecture"))
    } else {
        (has("dead-code") && (audit || has("architecture"))).then_some(false)
    };
    let result = [dead, chosen("duplication"), chosen("health")];
    if result == [Some(false); 3] {
        return Err("Keep at least one analysis.".into());
    }
    Ok(result)
}

/// All tools exposed by the fallow MCP server, in registration order.
pub const MCP_TOOLS: &[McpToolInfo] = &[
    McpToolInfo {
        name: "analyze",
        kind: "analysis",
        description: "Find unused exports, duplicate code, import cycles, complexity hotspots or feature flags.",
        cli_command: Some("fallow --format json --quiet"),
        cli_commands: &[
            ("combined", "fallow --format json --quiet"),
            ("dead-code", "fallow dead-code --format json --quiet"),
            ("architecture", "fallow architecture --format json --quiet"),
            ("duplication", "fallow duplication --format json --quiet"),
            ("health", "fallow health --format json --quiet"),
            ("flags", "fallow flags --format json --quiet"),
        ],
        key_params: &[
            "kind",
            "only_rules",
            "skip_rules",
            "only_analyses",
            "skip_analyses",
            "changed_since",
            "report_only",
        ],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("analyze"),
    },
    McpToolInfo {
        name: "audit",
        kind: "analysis",
        description: "Review a diff and check gates against a Git base.",
        cli_command: Some("fallow audit --format json --quiet"),
        cli_commands: &[
            ("report", "fallow audit --format json --quiet"),
            ("brief", "fallow audit --brief --format json --quiet"),
            (
                "decision-surface",
                "fallow decision-surface --format json --quiet",
            ),
        ],
        key_params: &[
            "view",
            "base",
            "only_analyses",
            "skip_analyses",
            "report_only",
        ],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("audit"),
    },
    McpToolInfo {
        name: "inspect",
        kind: "trace",
        description: "Inspect a file or exported symbol and its consumers.",
        cli_command: Some("fallow inspect --format json --quiet"),
        cli_commands: &[
            ("target", "fallow inspect --format json --quiet"),
            (
                "file",
                "fallow dead-code --trace-file <file> --format json --quiet",
            ),
            (
                "export",
                "fallow dead-code --trace <file:export> --format json --quiet",
            ),
            (
                "impact-closure",
                "fallow dead-code --impact-closure <path> --format json --quiet",
            ),
        ],
        key_params: &["kind", "target", "file"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("inspect"),
    },
    McpToolInfo {
        name: "trace",
        kind: "trace",
        description: "Trace a symbol, an import path, dependency use, a clone, a stack trace or the impact of a symbol change.",
        cli_command: Some(
            "fallow dead-code --type-aware --trace <file:export> --format json --quiet",
        ),
        cli_commands: &[
            (
                "symbol",
                "fallow dead-code --type-aware --trace <file:export> --format json --quiet",
            ),
            (
                "import-path",
                "fallow trace --path <from> <to> --format json --quiet",
            ),
            (
                "dependency",
                "fallow dead-code --trace-dependency <package> --format json --quiet",
            ),
            (
                "clone",
                "fallow duplication --trace <file:line> --format json --quiet",
            ),
            ("error", "fallow trace error - --format json --quiet"),
            (
                "symbol-impact",
                "fallow dead-code --type-aware --symbol-impact <file:export-or-class.member> --format json --quiet",
            ),
        ],
        key_params: &["kind", "file"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("trace"),
    },
    McpToolInfo {
        name: "guard",
        kind: "analysis",
        description: "Check architecture rules before you edit files.",
        cli_command: Some("fallow guard --format json --quiet"),
        cli_commands: &[],
        key_params: &["files"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("guard"),
    },
    McpToolInfo {
        name: "fix_preview",
        kind: "fix",
        description: "Preview safe fixes for unused code without changing files.",
        cli_command: Some("fallow fix --dry-run --format json --quiet"),
        cli_commands: &[],
        key_params: &["root"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: None,
    },
    McpToolInfo {
        name: "fix_apply",
        kind: "fix",
        description: "Apply approved fixes to source files.",
        cli_command: Some("fallow fix --plan <file> --format json --quiet"),
        cli_commands: &[],
        key_params: &["plan", "root"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: false,
        modifies_source: true,
        code_mode_alias: None,
    },
    McpToolInfo {
        name: "explain",
        kind: "introspection",
        description: "Look up a rule or read a tool guide.",
        cli_command: Some("fallow explain --format json --quiet"),
        cli_commands: &[],
        key_params: &["rule", "tool"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("explain"),
    },
    McpToolInfo {
        name: "security",
        kind: "analysis",
        description: "Find security findings for review.",
        cli_command: Some("fallow security --format json --quiet"),
        cli_commands: &[],
        key_params: &["candidates", "report_only"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("security"),
    },
    McpToolInfo {
        name: "mutation",
        kind: "analysis",
        description: "Plan mutation tests, inspect one mutant or list test tasks.",
        cli_command: Some("fallow mutation --plan --format json --quiet"),
        cli_commands: &[
            ("plan", "fallow mutation --plan --format json --quiet"),
            (
                "inspect",
                "fallow mutation inspect <mutant-id> [--report <report.json>] --format json --quiet",
            ),
            (
                "tasks",
                "fallow mutation tasks [--report <report.json>] --format json --quiet",
            ),
        ],
        key_params: &["action"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: None,
    },
    McpToolInfo {
        name: "similar_code",
        kind: "analysis",
        description: "Find semantically similar code or inspect one candidate.",
        cli_command: Some("fallow similar-code --format json --quiet"),
        cli_commands: &[
            ("find", "fallow similar-code --format json --quiet"),
            (
                "inspect",
                "fallow similar-code inspect <candidate-id> --candidates <report.json> --format json --quiet",
            ),
        ],
        key_params: &["action", "paths"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: None,
    },
    McpToolInfo {
        name: "coverage",
        kind: "runtime-coverage",
        description: "Check runtime coverage, hot paths, blast radius, importance and cleanup candidates.",
        cli_command: Some("fallow health --runtime-coverage <path> --format json --quiet"),
        cli_commands: &[
            (
                "summary",
                "fallow health --runtime-coverage <path> --format json --quiet",
            ),
            (
                "hot-paths",
                "fallow health --runtime-coverage <path> --format json --quiet",
            ),
            (
                "blast-radius",
                "fallow health --runtime-coverage <path> --format json --quiet",
            ),
            (
                "importance",
                "fallow health --runtime-coverage <path> --format json --quiet",
            ),
            (
                "cleanup-candidates",
                "fallow health --runtime-coverage <path> --format json --quiet",
            ),
            (
                "cloud-context",
                "fallow coverage analyze --cloud --repo <owner/repo> --format json --quiet",
            ),
            (
                "cloud-review-packet",
                "fallow coverage review-packet --repo <owner/repo> --file <path> --format json --quiet",
            ),
            (
                "cloud-deployment-changes",
                "fallow coverage deployment-changes --repo <owner/repo> --sha <sha> --format json --quiet",
            ),
        ],
        key_params: &["view"],
        license: McpToolLicense::Freemium,
        license_note: Some(RUNTIME_COVERAGE_LICENSE_NOTE),
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("coverage"),
    },
    McpToolInfo {
        name: "project",
        kind: "introspection",
        description: "List project entry points, plugins, architecture boundaries or suppressions.",
        cli_command: Some("fallow list --files --entry-points --plugins --format json --quiet"),
        cli_commands: &[
            (
                "info",
                "fallow list --files --entry-points --plugins --format json --quiet",
            ),
            (
                "boundaries",
                "fallow list --boundaries --format json --quiet",
            ),
            ("suppressions", "fallow suppressions --format json --quiet"),
        ],
        key_params: &["view"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: Some("project"),
    },
    McpToolInfo {
        name: "code_execute",
        kind: "composition",
        description: "Combine read-only analyses with sandboxed JavaScript.",
        cli_command: None,
        cli_commands: &[],
        key_params: &["code", "timeout_ms"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: true,
        modifies_source: false,
        code_mode_alias: None,
    },
    McpToolInfo {
        name: "feedback",
        kind: "introspection",
        description: "Prepare feedback or submit a GitHub issue.",
        cli_command: Some("fallow feedback --format json --quiet"),
        cli_commands: &[],
        key_params: &["message", "submit", "confirm"],
        license: McpToolLicense::Free,
        license_note: None,
        read_only: false,
        modifies_source: false,
        code_mode_alias: None,
    },
];

/// Static metadata for one MCP resource (or resource template).
///
/// Resources are the read-only, cacheable reference channel of the MCP
/// server: compile-time reference material (tool manifest, rule
/// registry, task matrix, JSON Schemas, explain documents) that an agent can
/// list and read with no subprocess and no analysis run, cacheable by URI
/// (clients such as Claude Code still read them through their own resource
/// tool). The catalogue is constant, so the server declares neither
/// `subscribe` nor `listChanged`.
#[derive(Debug, Clone, Copy)]
pub struct McpResourceInfo {
    /// Wire URI (`fallow://...`), or an RFC 6570 URI template when
    /// `template` is true.
    pub uri: &'static str,
    /// Programmatic resource name.
    pub name: &'static str,
    /// Human-readable title hosts show in resource pickers.
    pub title: &'static str,
    /// One-line agent-facing description.
    pub description: &'static str,
    /// MIME type of the read payload.
    pub mime_type: &'static str,
    /// Whether `uri` is a template listed under `resources/templates/list`
    /// instead of a concrete resource under `resources/list`.
    pub template: bool,
}

impl McpResourceInfo {
    /// The `fallow schema` `mcp_resources` row for this resource.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "uri": self.uri,
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "mime_type": self.mime_type,
            "template": self.template,
        })
    }
}

/// Shared caveat on `key_params` for the `mcp_tools` schema block and the
/// `fallow://tools` resource, so the two never drift.
pub const MCP_TOOLS_KEY_PARAMS_NOTE: &str = "key_params is a curated subset; the live MCP input schemas (tools/list) are authoritative for the full parameter list. cli_command is the nearest CLI fallback, not a full MCP input-schema projection";

/// Environment variable of the MCP server: `0`, `false`, `off` or `no` stops
/// the server from serving the released skills through the skills extension.
pub const MCP_SKILLS_ENV: &str = "FALLOW_MCP_SKILLS";

/// The value of [`MCP_SKILLS_ENV`] that `fallow agent install` writes into
/// the MCP entry when it also installs the skills on disk, so a client does
/// not show each skill twice.
pub const MCP_SKILLS_OFF: &str = "off";

/// URI scheme every fallow resource lives under. The authority (`tools`,
/// `explain`, ...) carries the resource family, matching what shipping MCP
/// servers do; `fallow:///tools` (empty authority) is NOT the same URI.
pub const MCP_RESOURCE_SCHEME: &str = "fallow://";

/// RFC 6570 template of the per-rule explain resource.
pub const MCP_EXPLAIN_RESOURCE_TEMPLATE: &str = "fallow://explain/{rule}";

/// RFC 6570 template of the per-tool long-form guide. Distinct from the
/// `fallow://tools` catalogue: that resource stays one terse line per tool,
/// this template carries the per-flag detail kept out of `tools/list`.
pub const MCP_TOOL_GUIDE_RESOURCE_TEMPLATE: &str = "fallow://tools/{name}";

/// All resources exposed by the fallow MCP server, in catalogue order.
/// Concrete resources first, templates last; `resources/list` and
/// `resources/templates/list` preserve this order.
pub const MCP_RESOURCES: &[McpResourceInfo] = &[
    McpResourceInfo {
        uri: "fallow://tools",
        name: "tools",
        title: "Tool manifest",
        description: "MCP tool manifest: name, kind, one-line description, nearest CLI fallback, key parameters, license, and read-only flag for every tool",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://rules",
        name: "rules",
        title: "Rule registry",
        description: "Every rule with its command, category, config key, zero-config default severity, opt-in flag, fixable flag, docs URL, and explain resource URI",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://explain",
        name: "explain",
        title: "Explain index",
        description: "Index of all explainable rules with one-line summaries and fallow://explain/{rule} URIs",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://task-matrix",
        name: "task-matrix",
        title: "Agent task matrix",
        description: "Agent task-to-command matrix: which read-only fallow command to run before deleting, refactoring, committing, or scoping work",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://schema/config",
        name: "schema-config",
        title: "Config JSON Schema",
        description: "JSON Schema for the fallow config file (same document as fallow schema config)",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://schema/plugin",
        name: "schema-plugin",
        title: "Plugin JSON Schema",
        description: "JSON Schema for external plugins (same document as fallow schema plugin)",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://schema/rule-pack",
        name: "schema-rule-pack",
        title: "Rule pack JSON Schema",
        description: "JSON Schema for declarative rule packs (same document as fallow schema rule-pack)",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: "fallow://schema/similar-code-snapshot",
        name: "schema-similar-code-snapshot",
        title: "Similar-code snapshot JSON Schema",
        description: "JSON Schema for the inspect_similar_code snapshot object returned by find_similar_code and passed back unchanged",
        mime_type: "application/json",
        template: false,
    },
    McpResourceInfo {
        uri: MCP_TOOL_GUIDE_RESOURCE_TEMPLATE,
        name: "tool-guide",
        title: "Long-form guide for one tool",
        description: "Detailed flag reference for an MCP tool (payload shapes, units, and suppression placement) omitted from tools/list; name is the tool name. Not every tool has a guide",
        mime_type: "application/json",
        template: true,
    },
    McpResourceInfo {
        uri: MCP_EXPLAIN_RESOURCE_TEMPLATE,
        name: "explain-rule",
        title: "Explain one rule",
        description: "Explanation for a rule (same payload as fallow explain <rule> --format json): name, summary, rationale, example, fix guidance, and docs URL. Accepts the bare ID (unused-export), namespaced ID (fallow/unused-export), or CLI filter name; see fallow://explain for the index",
        mime_type: "application/json",
        template: true,
    },
];

/// One row of the cross-surface capability parity table: how a single fallow
/// capability is (or is deliberately not) exposed on the three agent execution
/// surfaces.
///
/// The three surfaces:
/// - `api_runner`: the engine or companion `run_*` entry point.
/// - `napi_export`: the `#[napi(js_name = ...)]` function in `crates/napi` (the
///   `@fallow/node` addon surface).
/// - `mcp_tool`: a tool `name` in [`MCP_TOOLS`] (the MCP server surface).
///
/// `omission_note` is REQUIRED exactly when at least one surface is `None`; it
/// states the intent behind the asymmetry (folded into another tool, CLI-only,
/// no fix surface on the addon, and so on). Rows where all three surfaces are
/// `Some` are the only capabilities exposed first-class on every surface, and
/// carry no note.
///
/// This table is drift-tested from all three sides: [`MCP_TOOLS`] here (every
/// tool appears in exactly one row), the `#[napi]` exports in `crates/napi`,
/// and the public `run_*` functions in `fallow_engine::programmatic`,
/// `fallow_type_aware` and `fallow_similar`. Each note explains why a
/// capability is available on some surfaces only.
#[derive(Debug, Clone, Copy)]
pub struct CapabilityParityRow {
    /// Human-readable capability name. Table key for readers; not a wire value.
    pub capability: &'static str,
    /// The public Rust runner for this capability, if available.
    pub api_runner: Option<&'static str>,
    /// `#[napi(js_name = ...)]` export, when the addon exposes the capability.
    pub napi_export: Option<&'static str>,
    /// [`MCP_TOOLS`] `name`, when the MCP server exposes a dedicated tool.
    pub mcp_tool: Option<&'static str>,
    /// Intent behind a surface omission. `Some` exactly when a surface above is
    /// `None`.
    pub omission_note: Option<&'static str>,
}

/// Cross-surface capability parity: which of the three agent execution surfaces
/// (api runner / napi export / MCP tool) exposes each fallow capability, and why
/// a surface is deliberately absent.
///
/// Several operations can share a tool or a Node function.
pub const CAPABILITY_PARITY: &[CapabilityParityRow] = &[
    // -- Aligned primitives: first-class on all three surfaces (no note). --
    CapabilityParityRow {
        capability: "dead-code analysis",
        api_runner: Some("run_dead_code"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "code duplication",
        api_runner: Some("run_duplication"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "semantic similar-code discovery",
        api_runner: Some("run_similar_code"),
        napi_export: Some("similarCode"),
        mcp_tool: Some("similar_code"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "feature-flag detection",
        api_runner: Some("run_feature_flags"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "architecture (cycles, boundaries, policy)",
        api_runner: Some("run_architecture"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    // -- api + napi, folded into a broader MCP tool (no dedicated MCP tool). --
    CapabilityParityRow {
        capability: "circular dependencies",
        api_runner: Some("run_circular_dependencies"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some("Rust helper. Use the architecture or health report in analyze."),
    },
    CapabilityParityRow {
        capability: "boundary violations",
        api_runner: Some("run_boundary_violations"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some("Rust helper. Use the architecture or health report in analyze."),
    },
    CapabilityParityRow {
        capability: "complexity",
        api_runner: Some("run_complexity_with_runner"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some("Rust helper. Use the architecture or health report in analyze."),
    },
    CapabilityParityRow {
        capability: "health (runner-injected entry point)",
        api_runner: Some("run_health_with_runner"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some("Rust helper. Use the architecture or health report in analyze."),
    },
    // -- MCP tool + api runner, no napi export (addon ships only the nine
    //    whole-project primitives). --
    CapabilityParityRow {
        capability: "health / hotspots",
        api_runner: Some("run_health"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "dead-code baseline",
        api_runner: Some("run_dead_code_with_baseline"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some(
            "Dead-code analysis that hides the findings of a saved dead-code baseline, read by the same engine function as `fallow dead-code --baseline`. No napi export. The MCP `analyze` tool takes a baseline through its CLI fallback, so it has no dedicated tool.",
        ),
    },
    CapabilityParityRow {
        capability: "changed-scope dead code",
        api_runner: Some("run_dead_code"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "changed-code review gate",
        api_runner: Some("run_audit"),
        napi_export: Some("audit"),
        mcp_tool: Some("audit"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "decision surface",
        api_runner: Some("run_decision_surface"),
        napi_export: None,
        mcp_tool: Some("audit"),
        omission_note: Some(
            "Changed-code decision surface. No napi export; the changed-code pipeline is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "project info",
        api_runner: Some("run_project_info"),
        napi_export: None,
        mcp_tool: Some("project"),
        omission_note: Some(
            "Project discovery (files, entry points, plugins). No napi export; introspection is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "boundary listing",
        api_runner: Some("run_list_boundaries"),
        napi_export: None,
        mcp_tool: Some("project"),
        omission_note: Some(
            "Architecture boundary listing. No napi export; introspection is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "export usage trace",
        api_runner: Some("run_trace_export"),
        napi_export: None,
        mcp_tool: Some("inspect"),
        omission_note: Some(
            "Export usage trace. No napi export; the trace family is CLI, MCP, and api only (and emits an un-enveloped programmatic shape, see the plan-028 schema-conformance note).",
        ),
    },
    CapabilityParityRow {
        capability: "exact TypeScript symbol trace",
        api_runner: Some("run_type_aware_symbol_trace"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Dedicated type-aware symbol trace is available through the Rust API and MCP. No napi export exists.",
        ),
    },
    CapabilityParityRow {
        capability: "exact TypeScript symbol impact",
        api_runner: Some("run_type_aware_symbol_impact"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Dedicated type-aware symbol impact is available through the Rust API and MCP. No napi export exists.",
        ),
    },
    CapabilityParityRow {
        capability: "file edge trace",
        api_runner: Some("run_trace_file"),
        napi_export: None,
        mcp_tool: Some("inspect"),
        omission_note: Some(
            "File edge trace (imports, exports, importers). No napi export; the trace family is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "shortest import path",
        api_runner: Some("run_trace_import_path"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Shortest import path between two modules. No napi export; the trace family is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "stack-trace frame resolution",
        api_runner: Some("run_trace_error"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Runtime stack-trace frame resolution. No napi export; the trace family is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "dependency usage trace",
        api_runner: Some("run_trace_dependency"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Dependency usage trace. No napi export; the trace family is CLI, MCP, and api only.",
        ),
    },
    CapabilityParityRow {
        capability: "clone trace",
        api_runner: Some("run_trace_clone"),
        napi_export: None,
        mcp_tool: Some("trace"),
        omission_note: Some(
            "Duplicate-clone deep dive. No napi export; the trace family is CLI, MCP, and api only.",
        ),
    },
    // -- api-only: no napi export and no dedicated MCP tool. --
    CapabilityParityRow {
        capability: "combined report",
        api_runner: Some("run_combined"),
        napi_export: Some("analyze"),
        mcp_tool: Some("analyze"),
        omission_note: None,
    },
    CapabilityParityRow {
        capability: "mutation testing",
        api_runner: Some("run_mutation"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some(
            "Mutation testing runs the project's own tests, so it is available through the CLI (`fallow mutation`) and the Rust api only. A test run is a host permission decision: no napi export, and no MCP run tool in version 1. The read-only plan, inspect and tasks views are the mutation_plan, mutation_inspect and mutation_tasks MCP tools.",
        ),
    },
    CapabilityParityRow {
        capability: "mutation testing with progress events",
        api_runner: Some("run_mutation_with_progress"),
        napi_export: None,
        mcp_tool: None,
        omission_note: Some(
            "Rust api variant of run_mutation that sends MutationProgress phase events to a caller sink, for the progress lines of `fallow mutation`. It runs the project's own tests, so it has the same omissions as run_mutation: no napi export and no MCP run tool.",
        ),
    },
    CapabilityParityRow {
        capability: "mutation plan",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("mutation"),
        omission_note: Some(
            "Static mutation plan that runs no tests. MCP calls fallow_mutation_runner::plan_mutation in process; plan_mutation is not a run_* runner, and the napi addon has no mutation surface in version 1.",
        ),
    },
    CapabilityParityRow {
        capability: "mutation inspection",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("mutation"),
        omission_note: Some(
            "One mutant of a saved mutation report, with a stale status when the source changed. MCP shells out to `fallow mutation inspect`; no run_* API runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "mutation tasks",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("mutation"),
        omission_note: Some(
            "The open tasks of a saved mutation report as one batch. MCP shells out to `fallow mutation tasks`; no run_* API runner and no napi export.",
        ),
    },
    // -- MCP-only tools that shell out to the CLI: no api runner, no napi
    //    export. --
    CapabilityParityRow {
        capability: "Code Mode composition",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("code_execute"),
        omission_note: Some(
            "Code Mode composition meta-tool: runs a sandboxed JS snippet that composes other tools. MCP-only orchestration surface; no api runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "security candidates",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("security"),
        omission_note: Some(
            "MCP runs `fallow security` as a child process. The engine and the Node addon have no security candidate runner.",
        ),
    },
    CapabilityParityRow {
        capability: "semantic similar-code inspection",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("similar_code"),
        omission_note: Some(
            "Use similar_code with action inspect to check an exact snapshot through the CLI.",
        ),
    },
    CapabilityParityRow {
        capability: "target inspection",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("inspect"),
        omission_note: Some(
            "Single-target evidence bundle. MCP shells out to `fallow inspect`; served by a bespoke serializer rather than a run_* runner, and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "architecture guard",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("guard"),
        omission_note: Some("The CLI checks proposed paths against the architecture rules."),
    },
    CapabilityParityRow {
        capability: "runtime-coverage merge",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime-coverage merge into health. MCP shells out to `fallow health --runtime-coverage`; no dedicated run_* runner (run_health covers base health) and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "cloud runtime context",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime coverage read from Fallow Cloud. MCP shells out to `fallow coverage analyze --cloud`; no dedicated run_* runner and no napi export, and the pull is the CLI's only networked coverage path.",
        ),
    },
    CapabilityParityRow {
        capability: "cloud review packet",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Production facts of changed code read from fallow cloud. MCP shells out to `fallow coverage review-packet`; no dedicated run_* runner and no napi export, because the read is a network call with no local analysis.",
        ),
    },
    CapabilityParityRow {
        capability: "cloud deployment changes",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "The fallow cloud deployment change report. MCP shells out to `fallow coverage deployment-changes`; no dedicated run_* runner and no napi export, because the read is a network call with no local analysis.",
        ),
    },
    CapabilityParityRow {
        capability: "runtime-coverage hot paths",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime-coverage hot-path view. MCP shells out to `fallow health --runtime-coverage`; no dedicated run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "runtime-coverage blast radius",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime-coverage blast-radius view. MCP shells out to `fallow health --runtime-coverage`; no dedicated run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "runtime-coverage importance",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime-coverage importance view. MCP shells out to `fallow health --runtime-coverage`; no dedicated run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "runtime-coverage cleanup candidates",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("coverage"),
        omission_note: Some(
            "Runtime-coverage cleanup-candidate view. MCP shells out to `fallow health --runtime-coverage`; no dedicated run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "design-token blast radius",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("analyze"),
        omission_note: Some(
            "Design-token blast radius. MCP shells out to `fallow health --css`; no dedicated run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "rule explanation",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("explain"),
        omission_note: Some(
            "Static rule explanation. Served by serialize_explain_programmatic_json (a serializer, not a run_* runner) and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "feedback issue",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("feedback"),
        omission_note: Some(
            "Feedback report for the Fallow maintainers. MCP shells out to `fallow feedback`, which calls the GitHub CLI; no run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "auto-fix preview",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("fix_preview"),
        omission_note: Some(
            "Auto-fix dry run. MCP shells out to `fallow fix --dry-run`; no run_* runner and no napi export (the addon has no fix surface).",
        ),
    },
    CapabilityParityRow {
        capability: "auto-fix apply",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("fix_apply"),
        omission_note: Some(
            "MCP applies the preview with `fallow fix --plan <FILE>`. The API and Node addon have no fix runner.",
        ),
    },
    CapabilityParityRow {
        capability: "suppression inventory",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("project"),
        omission_note: Some(
            "Active fallow-ignore inventory. MCP shells out to `fallow suppressions`; no run_* runner and no napi export.",
        ),
    },
    CapabilityParityRow {
        capability: "reverse-dependency closure",
        api_runner: None,
        napi_export: None,
        mcp_tool: Some("inspect"),
        omission_note: Some(
            "Reverse-dependency closure for a path. MCP shells out to `fallow dead-code --impact-closure`; no dedicated run_* runner and no napi export.",
        ),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_unique() {
        let mut names: Vec<&str> = MCP_TOOLS.iter().map(|t| t.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "duplicate tool name in MCP_TOOLS");
    }

    #[test]
    fn resource_uris_and_names_are_unique_and_under_the_fallow_scheme() {
        let mut uris: Vec<&str> = MCP_RESOURCES.iter().map(|r| r.uri).collect();
        let mut names: Vec<&str> = MCP_RESOURCES.iter().map(|r| r.name).collect();
        let total = uris.len();
        uris.sort_unstable();
        uris.dedup();
        names.sort_unstable();
        names.dedup();
        assert_eq!(uris.len(), total, "duplicate resource uri in MCP_RESOURCES");
        assert_eq!(
            names.len(),
            total,
            "duplicate resource name in MCP_RESOURCES"
        );
        for resource in MCP_RESOURCES {
            assert!(
                resource.uri.starts_with(MCP_RESOURCE_SCHEME),
                "resource {} must live under {MCP_RESOURCE_SCHEME}",
                resource.uri
            );
            assert!(
                !resource.uri.starts_with("fallow:///"),
                "resource {} must carry its family as the URI authority, not an empty authority",
                resource.uri
            );
            assert_eq!(
                resource.uri.contains('{'),
                resource.template,
                "resource {} template flag must match the presence of a URI template variable",
                resource.uri
            );
            assert!(
                !resource.description.is_empty() && !resource.description.contains('\n'),
                "resource {} needs a one-line description",
                resource.uri
            );
            assert_eq!(resource.mime_type, "application/json");
        }
    }

    #[test]
    fn resource_catalogue_lists_concrete_resources_before_templates() {
        let first_template = MCP_RESOURCES
            .iter()
            .position(|r| r.template)
            .expect("at least one template");
        assert!(
            MCP_RESOURCES[first_template..].iter().all(|r| r.template),
            "templates must trail the concrete resources so list order stays deterministic"
        );
        let templates: Vec<&str> = MCP_RESOURCES[first_template..]
            .iter()
            .map(|r| r.uri)
            .collect();
        assert_eq!(
            templates,
            [
                MCP_TOOL_GUIDE_RESOURCE_TEMPLATE,
                MCP_EXPLAIN_RESOURCE_TEMPLATE
            ]
        );
    }

    #[test]
    fn freemium_set_is_exactly_the_runtime_coverage_family() {
        let freemium: Vec<&str> = MCP_TOOLS
            .iter()
            .filter(|t| t.license == McpToolLicense::Freemium)
            .map(|t| t.name)
            .collect();
        assert_eq!(
            freemium,
            ["coverage"],
            "freemium marking must cover exactly the runtime-coverage family"
        );
    }

    #[test]
    fn license_note_present_exactly_when_freemium() {
        for tool in MCP_TOOLS {
            assert_eq!(
                tool.license_note.is_some(),
                tool.license == McpToolLicense::Freemium,
                "tool {} must carry a license_note iff freemium",
                tool.name
            );
        }
    }

    #[test]
    fn kinds_are_from_the_documented_set() {
        let allowed = [
            "analysis",
            "trace",
            "impact",
            "fix",
            "introspection",
            "runtime-coverage",
            "composition",
        ];
        for tool in MCP_TOOLS {
            assert!(
                allowed.contains(&tool.kind),
                "tool {} has undocumented kind {}",
                tool.name,
                tool.kind
            );
        }
    }

    #[test]
    fn only_fix_apply_and_the_file_writing_tools_are_not_read_only() {
        let writers = ["fix_apply", "feedback"];
        for tool in MCP_TOOLS {
            assert_eq!(
                tool.read_only,
                !writers.contains(&tool.name),
                "read_only flag wrong for {}",
                tool.name
            );
        }
    }

    #[test]
    fn code_mode_aliases_are_unique_and_camel_case() {
        use std::collections::BTreeSet;

        let allowlist = code_mode_allowlist();
        let aliases: BTreeSet<&str> = allowlist.iter().map(|(alias, _)| *alias).collect();
        let tools: BTreeSet<&str> = allowlist.iter().map(|(_, tool)| *tool).collect();
        assert_eq!(
            aliases.len(),
            allowlist.len(),
            "two Code Mode tools claim the same host-API alias"
        );
        assert_eq!(
            tools.len(),
            allowlist.len(),
            "a wire tool name appears twice in the Code Mode allowlist"
        );

        for (alias, tool) in &allowlist {
            assert!(
                !alias.is_empty(),
                "tool {tool} has an empty Code Mode alias"
            );
            assert!(
                !alias.contains('_') && alias.starts_with(|c: char| c.is_ascii_lowercase()),
                "Code Mode alias {alias} must be camelCase, matching the sandbox host API"
            );
        }
    }

    #[test]
    fn code_mode_runs_only_read_only_tools() {
        for tool in MCP_TOOLS
            .iter()
            .filter(|tool| tool.code_mode_alias.is_some())
        {
            assert!(tool.read_only);
            assert_ne!(tool.name, "code_execute");
        }
    }

    #[test]
    fn descriptions_are_single_line_and_non_empty() {
        for tool in MCP_TOOLS {
            assert!(
                !tool.description.is_empty(),
                "{} has empty description",
                tool.name
            );
            assert!(
                !tool.description.contains('\n'),
                "{} description must be one line",
                tool.name
            );
        }
    }

    #[test]
    fn every_tool_has_a_cli_analogue_or_explicit_none() {
        for tool in MCP_TOOLS {
            let cli_command = tool.cli_command.unwrap_or("");
            if tool.name == "code_execute" {
                assert!(
                    tool.cli_command.is_none(),
                    "code_execute is a composition meta-tool and must not pretend to have a CLI analogue"
                );
                continue;
            }

            assert!(
                cli_command.starts_with("fallow "),
                "{} must document the nearest CLI analogue for agent fallback",
                tool.name
            );
            assert!(
                !cli_command.contains('\n'),
                "{} cli_command must be one line",
                tool.name
            );
        }
    }

    #[test]
    fn capability_parity_covers_every_mcp_tool() {
        use std::collections::BTreeSet;

        let unique: BTreeSet<&str> = CAPABILITY_PARITY
            .iter()
            .filter_map(|row| row.mcp_tool)
            .collect();
        // The parity table's MCP column equals the live MCP_TOOLS set exactly:
        // missing => a tool is absent from the table; extra => a phantom name.
        let live: BTreeSet<&str> = MCP_TOOLS.iter().map(|tool| tool.name).collect();
        assert_eq!(
            unique, live,
            "capability-parity mcp_tool column must equal the MCP_TOOLS name set exactly"
        );
    }

    #[test]
    fn capability_parity_notes_track_surface_absence() {
        for row in CAPABILITY_PARITY {
            let any_absent =
                row.api_runner.is_none() || row.napi_export.is_none() || row.mcp_tool.is_none();
            assert_eq!(
                row.omission_note.is_some(),
                any_absent,
                "row {:?}: omission_note must be present exactly when a surface is absent",
                row.capability
            );
        }
    }

    #[test]
    fn capability_parity_names_every_binding() {
        let exports: std::collections::BTreeSet<_> = CAPABILITY_PARITY
            .iter()
            .filter_map(|row| row.napi_export)
            .collect();
        assert_eq!(
            exports,
            std::collections::BTreeSet::from(["analyze", "audit", "similarCode"])
        );
    }
}
