//! Engine orchestration for code-config `customRules` execution over the live
//! [`ModuleGraph`] and extracted [`ModuleInfo`] slice.

use std::path::PathBuf;

use fallow_code_mode::{
    EvalConfigRequest, RuleTarget, RunRulesRequest, WorkerError, WorkerErrorKind, WorkerInstallDir,
    WorkspaceHint, run_custom_rules_once,
};
use fallow_config::{CodeConfigErrorKind, ResolvedConfig, Severity, WorkspaceInfo};
use fallow_graph::graph::ModuleGraph;
use fallow_graph::resolve::ResolvedModule;
use fallow_types::extract::ModuleInfo;

use crate::core_backend::RawCustomPolicyFinding;
use crate::graph_queries::QueryIndex;
use crate::{EngineError, EngineResult};

/// Returns raw findings ready to flow through core's severity, override, and
/// suppression pipeline.
///
/// Returns an empty list with zero worker spawns when the config has no custom
/// rules or `rules."policy-violation"` is `off`.
///
/// # Errors
///
/// Returns an [`EngineError`] carrying the stable `FALLOW_CODE_*` error code
/// (such as `FALLOW_CODE_RULE_FAILED`) when a custom rule throws or times out.
pub fn run_custom_rules(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    resolved: &[ResolvedModule],
    modules: &[ModuleInfo],
    workspaces: &[WorkspaceInfo],
) -> EngineResult<Vec<RawCustomPolicyFinding>> {
    if config.rules.policy_violation == Severity::Off {
        return Ok(Vec::new());
    }
    let Some(code) = &config.code else {
        return Ok(Vec::new());
    };
    if code.manifest.rules.is_empty() {
        return Ok(Vec::new());
    }

    let targets: Vec<RuleTarget> = code
        .manifest
        .rules
        .iter()
        .filter(|rule| rule.severity != Some(Severity::Off))
        .map(|rule| RuleTarget {
            namespace: rule.namespace.clone(),
            id: rule.id.clone(),
        })
        .collect();
    if targets.is_empty() {
        return Ok(Vec::new());
    }

    let install_dir = if config.no_cache() {
        WorkerInstallDir::Ephemeral
    } else {
        WorkerInstallDir::Cache(config.cache_dir.clone())
    };
    let mut eval_req = EvalConfigRequest::new(
        code.config_path.clone(),
        config.root.clone(),
        env!("CARGO_PKG_VERSION").to_owned(),
        install_dir,
    );
    eval_req.workspaces = workspaces
        .iter()
        .map(|ws| WorkspaceHint {
            name: ws.name.clone(),
            root: ws
                .root
                .strip_prefix(&config.root)
                .unwrap_or(&ws.root)
                .to_string_lossy()
                .replace('\\', "/"),
        })
        .collect();

    let run_req = RunRulesRequest::new(eval_req, targets);
    let index = QueryIndex::new(config, graph, resolved, modules, workspaces);
    let result = run_custom_rules_once(&run_req, |query| index.answer_query(query))
        .map_err(map_rule_worker_error)?;

    Ok(result
        .findings
        .into_iter()
        .map(|finding| RawCustomPolicyFinding {
            namespace: finding.namespace,
            rule_id: finding.id,
            path: PathBuf::from(finding.path),
            line: finding.line,
            col: finding.col,
            matched: finding.matched,
            message: finding.message,
        })
        .collect())
}

fn map_rule_worker_error(err: WorkerError) -> EngineError {
    let kind = match err.kind {
        WorkerErrorKind::RuntimeNotFound => CodeConfigErrorKind::RuntimeNotFound,
        WorkerErrorKind::RuntimeTooOld => CodeConfigErrorKind::RuntimeTooOld,
        WorkerErrorKind::EvalFailed => CodeConfigErrorKind::EvalFailed,
        WorkerErrorKind::InvalidExport => CodeConfigErrorKind::InvalidExport,
        WorkerErrorKind::Timeout => CodeConfigErrorKind::Timeout,
        WorkerErrorKind::Protocol => CodeConfigErrorKind::Protocol,
        WorkerErrorKind::RuleFailed => CodeConfigErrorKind::RuleFailed,
    };
    let mut message = err.message;
    if let Some(loc) = err.location {
        message = format!(
            "{message} ({}:{}:{})",
            loc.path.display(),
            loc.line,
            loc.col
        );
    }
    EngineError::with_code(kind.error_code(), message)
}
