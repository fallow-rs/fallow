//! Engine orchestration for code-config `customRules` execution over the live
//! [`ModuleGraph`] and extracted [`ModuleInfo`] slice.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fallow_code_mode::{
    EvalConfigRequest, RuleTarget, RunRulesRequest, WorkerError, WorkerErrorKind, WorkerInstallDir,
    WorkerManifest, WorkerRuleMeta, WorkspaceHint, run_custom_rules_once,
};
use fallow_config::{
    CodeConfigErrorKind, ResolvedConfig, ResolvedConfigFlags, Severity, WorkspaceInfo,
};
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
    cancellation: Option<Arc<AtomicBool>>,
) -> EngineResult<Vec<RawCustomPolicyFinding>> {
    if config
        .runtime
        .contains(ResolvedConfigFlags::SKIP_CUSTOM_RULES)
        || config.rules.policy_violation == Severity::Off
    {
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
    eval_req.fallback_roots.clone_from(&code.fallback_roots);
    eval_req.workspaces = code
        .inputs
        .workspaces
        .iter()
        .map(|ws| WorkspaceHint {
            name: ws.name.clone(),
            root: ws.root.clone(),
        })
        .collect();

    let expected_manifest = WorkerManifest {
        rules: code
            .manifest
            .rules
            .iter()
            .map(|rule| WorkerRuleMeta {
                namespace: rule.namespace.clone(),
                id: rule.id.clone(),
                severity: rule.severity.map(|s| match s {
                    Severity::Error => "error".to_owned(),
                    Severity::Warn => "warn".to_owned(),
                    Severity::Off => "off".to_owned(),
                }),
                files: rule.files.clone(),
                exclude: rule.exclude.clone(),
            })
            .collect(),
    };

    let run_req = RunRulesRequest::new(eval_req, targets)
        .with_expected_manifest(expected_manifest)
        .with_cancellation(cancellation);
    let index = QueryIndex::new(config, graph, resolved, modules, workspaces);
    let result = run_custom_rules_once(&run_req, |query| index.answer_query(query))
        .map_err(map_rule_worker_error)?;

    let mut normalized = Vec::with_capacity(result.findings.len());
    for finding in result.findings {
        let rel_path =
            normalize_contained_finding_path(&config.root, &finding.path).ok_or_else(|| {
                EngineError::with_code(
                    CodeConfigErrorKind::RuleFailed.error_code(),
                    format!(
                        "custom rule '{}/{}' reported path '{}' outside the project root",
                        finding.namespace, finding.id, finding.path
                    ),
                )
            })?;
        normalized.push(RawCustomPolicyFinding {
            namespace: finding.namespace,
            rule_id: finding.id,
            path: PathBuf::from(rel_path),
            line: finding.line.max(1),
            col: finding.col,
            matched: finding.matched,
            message: finding.message,
        });
    }
    Ok(normalized)
}

/// Strictly normalize a finding path reported by a custom rule and verify that
/// it stays inside `root` with no leading `./`, duplicate separators, or `..`
/// traversal components.
fn normalize_contained_finding_path(root: &std::path::Path, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let slash = trimmed.replace('\\', "/");
    let raw_path = std::path::Path::new(&slash);
    let candidate = if raw_path.is_absolute() {
        if let Ok(rel) = raw_path.strip_prefix(root) {
            rel.to_path_buf()
        } else if let Ok(canon_root) = dunce::canonicalize(root)
            && let Ok(rel) = raw_path.strip_prefix(&canon_root)
        {
            rel.to_path_buf()
        } else {
            return None;
        }
    } else {
        raw_path.to_path_buf()
    };

    let mut stack: Vec<String> = Vec::new();
    for component in candidate.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(seg) => {
                let s = seg.to_str()?;
                if !s.is_empty() {
                    stack.push(s.to_owned());
                }
            }
            std::path::Component::ParentDir => {
                stack.pop()?;
            }
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    if stack.is_empty() {
        return None;
    }
    Some(stack.join("/"))
}

fn map_rule_worker_error(err: WorkerError) -> EngineError {
    if err.kind == WorkerErrorKind::Cancelled {
        return EngineError::cancelled("custom rules");
    }
    let kind = match err.kind {
        WorkerErrorKind::RuntimeNotFound => CodeConfigErrorKind::RuntimeNotFound,
        WorkerErrorKind::RuntimeTooOld => CodeConfigErrorKind::RuntimeTooOld,
        WorkerErrorKind::EvalFailed => CodeConfigErrorKind::EvalFailed,
        WorkerErrorKind::InvalidExport => CodeConfigErrorKind::InvalidExport,
        WorkerErrorKind::Timeout | WorkerErrorKind::Cancelled => CodeConfigErrorKind::Timeout,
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
