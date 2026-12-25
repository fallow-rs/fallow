//! Embedded JavaScript/TypeScript code-config worker host for Fallow.
//!
//! This crate isolates all child-process evaluation of `fallow.config.{ts,mts,js,mjs}`
//! away from `fallow-config`, `fallow-core`, `fallow-extract`, and `fallow-graph`.
//! It embeds the worker script, installs and verifies it by SHA-256, discovers a
//! supported Node, Bun, or Deno runtime via `fallow-process`, and communicates over
//! nonce-framed newline-delimited JSON.

mod protocol;
mod runtime;
mod worker_host;
mod worker_install;

pub use protocol::{
    HostQueryItem, MAX_HOST_QUERY_FRAMES, MAX_QUERIES_PER_FRAME, PROTOCOL_VERSION, RULES_TIMEOUT,
    RuleTarget, WorkerCustomFinding, WorkerEnvInput, WorkerFileInput, WorkerGlobInput,
    WorkerInputs, WorkerManifest, WorkerRuleMeta, WorkerRuleStat, WorkerRuntimeInfo, WorkspaceHint,
};
pub use worker_host::{
    EvalConfigRequest, EvalConfigResult, RunRulesRequest, RunRulesResult, WorkerError,
    WorkerErrorKind, WorkerErrorLocation, evaluate_config_once, run_custom_rules_once,
};
pub use worker_install::WorkerInstallDir;
