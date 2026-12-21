//! Cargo-only root checks for MCP tool dispatch.
//!
//! Supported Rust operations route to `cargo-fallow` in their handlers.
//! JavaScript-only operations fail closed with `FALLOW_RUST_UNSUPPORTED_TOOL`
//! instead of running empty TypeScript analysis against a Cargo workspace.

use rmcp::model::{CallToolResult, ContentBlock};

use crate::tools::{rust_manifest, unsupported_tool_body};

const SUPPORTED_RUST_ANALYSES_HELP: &str = "On a Rust workspace, call analyze with kind = dead-code, architecture, health, or duplication, or mutation with kind = plan or inspect.";

const PROJECT_INFO_RUST_HELP: &str =
    "Call analyze with kind = dead-code for dependency and visibility findings.";

const MUTATION_TASKS_RUST_HELP: &str = "Call mutation with kind = inspect for one mutant.";

/// Return an unsupported-for-Rust error when `root` is a Cargo-only workspace
/// and `(name, kind)` is a JavaScript-only operation.
///
/// Mixed roots (`Cargo.toml` + `package.json` or JS/TS sources), supported Rust
/// operations, Fallow Cloud coverage queries, and config-only or
/// root-independent tools (`project` with `kind = boundaries`, `guard`,
/// `explain`, `feedback`) return `None`.
pub(super) fn unsupported_rust_dispatch(
    name: &str,
    kind: &str,
    root: Option<&str>,
) -> Option<CallToolResult> {
    rust_manifest(root)?;
    let (label, help) = match (name, kind) {
        ("analyze", "dead-code" | "architecture" | "duplication" | "health")
        | ("mutation", "plan" | "inspect")
        | ("project", "boundaries")
        | ("coverage", "cloud-context" | "cloud-review-packet" | "cloud-deployment-changes")
        | ("explain" | "feedback", _) => return None,
        ("project", "info") => (
            "project with kind = info".to_owned(),
            PROJECT_INFO_RUST_HELP,
        ),
        ("mutation", "tasks") => (
            "mutation with kind = tasks".to_owned(),
            MUTATION_TASKS_RUST_HELP,
        ),
        (tool, "") => (tool.to_owned(), SUPPORTED_RUST_ANALYSES_HELP),
        (tool, kind) => (
            format!("{tool} with kind = {kind}"),
            SUPPORTED_RUST_ANALYSES_HELP,
        ),
    };
    Some(CallToolResult::error(vec![ContentBlock::text(
        unsupported_tool_body(&label, help),
    )]))
}

/// Return an unsupported-for-Rust error for a standalone JavaScript-only tool
/// such as `fix_preview` or `fix_apply`.
pub(super) fn unsupported_rust_tool(tool: &str, root: Option<&str>) -> Option<CallToolResult> {
    rust_manifest(root)?;
    Some(CallToolResult::error(vec![ContentBlock::text(
        unsupported_tool_body(tool, SUPPORTED_RUST_ANALYSES_HELP),
    )]))
}
