//! The API call of each typed tool.
//!
//! [`typed_call`] is the one place that builds the shared analysis options of
//! a typed tool: the environment scope of the tool, the production parameter,
//! the MCP surface and the environment snapshot of the call. The resolver of
//! `fallow-engine` then decides the production mode of each analysis from the
//! tool parameters, the `FALLOW_PRODUCTION*` variables that the MCP surface
//! reads for the command, and the config. In test builds, `TypedTool::entry`
//! names the programmatic entry of each tool for the parity rows. Each
//! runner names its own entry, so the integration tests check the runners.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use fallow_engine::programmatic::AnalysisOptions;
#[cfg(test)]
use fallow_engine::programmatic::run::ProgrammaticEntry;
use fallow_engine::programmatic::run::{EnvSnapshot, HostInputs, Surface};

use super::api_runtime::{EnvScope, SharedParams, shared_analysis_options};

/// A tool that runs in process through `fallow-engine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TypedTool {
    Analyze,
    CheckArchitecture,
    FindDuplication,
    CheckHealth,
    Audit,
    DecisionSurface,
    ProjectInfo,
    Security,
    ImpactClosure,
    GraphQuery,
    ListBoundaries,
    FeatureFlags,
    TraceExport,
    TraceFile,
    TraceImportPath,
    TraceError,
    TraceDependency,
    TraceClone,
    MutationPlan,
    /// The `combined` host call of Code Mode.
    Combined,
}

impl TypedTool {
    /// Every typed tool.
    #[cfg(test)]
    const ALL: [Self; 20] = [
        Self::Analyze,
        Self::CheckArchitecture,
        Self::FindDuplication,
        Self::CheckHealth,
        Self::Audit,
        Self::DecisionSurface,
        Self::ProjectInfo,
        Self::Security,
        Self::ImpactClosure,
        Self::GraphQuery,
        Self::ListBoundaries,
        Self::FeatureFlags,
        Self::TraceExport,
        Self::TraceFile,
        Self::TraceImportPath,
        Self::TraceError,
        Self::TraceDependency,
        Self::TraceClone,
        Self::MutationPlan,
        Self::Combined,
    ];

    #[cfg(test)]
    const fn route(self) -> (&'static str, &'static str) {
        match self {
            Self::Analyze => ("analyze", "dead-code"),
            Self::CheckArchitecture => ("analyze", "architecture"),
            Self::FindDuplication => ("analyze", "duplication"),
            Self::CheckHealth => ("analyze", "health"),
            Self::Audit => ("audit", "report"),
            Self::DecisionSurface => ("audit", "decision-surface"),
            Self::ProjectInfo => ("project", "info"),
            Self::Security => ("security", ""),
            Self::ImpactClosure => ("inspect", "impact-closure"),
            Self::GraphQuery => ("inspect", "query"),
            Self::ListBoundaries => ("project", "boundaries"),
            Self::FeatureFlags => ("analyze", "flags"),
            Self::TraceExport => ("inspect", "export"),
            Self::TraceFile => ("inspect", "file"),
            Self::TraceImportPath => ("trace", "import-path"),
            Self::TraceError => ("trace", "error"),
            Self::TraceDependency => ("trace", "dependency"),
            Self::TraceClone => ("trace", "clone"),
            Self::MutationPlan => ("mutation", "plan"),
            Self::Combined => ("analyze", "combined"),
        }
    }

    #[cfg(test)]
    fn name(self) -> String {
        let (tool, operation) = self.route();
        format!("{tool} {operation}")
    }

    #[cfg(test)]
    fn from_input(input: &serde_json::Value) -> Option<Self> {
        let name = input["tool"].as_str()?;
        let group = crate::routes::group(name)?;
        let operation = group.validate(input["params"].as_object()?).ok()?;
        Self::ALL
            .into_iter()
            .find(|tool| tool.route() == (name, operation))
    }

    /// The entry that the `fallow-engine` runner of the tool uses, with the
    /// production parameters of an audit or a combined call. The parity rows
    /// resolve the run of a call with this entry. Each runner names its own
    /// entry, so this table does not decide the production mode of a tool
    /// call. The `typed_route_env_production*` integration tests run each tool
    /// that reads the `FALLOW_PRODUCTION*` variables through its runner and
    /// compare it with the CLI.
    #[cfg(test)]
    pub(super) fn entry(self, production: ToolProduction) -> ProgrammaticEntry {
        match self {
            Self::Analyze | Self::CheckArchitecture | Self::ImpactClosure => {
                ProgrammaticEntry::DeadCode
            }
            Self::Security => ProgrammaticEntry::Security,
            Self::FindDuplication | Self::TraceClone => ProgrammaticEntry::Duplication,
            Self::CheckHealth => ProgrammaticEntry::Health,
            Self::DecisionSurface => ProgrammaticEntry::DecisionSurface,
            Self::ProjectInfo | Self::ListBoundaries => ProgrammaticEntry::List,
            Self::FeatureFlags => ProgrammaticEntry::FeatureFlags,
            Self::TraceExport | Self::TraceFile | Self::GraphQuery => ProgrammaticEntry::TraceChain,
            Self::TraceImportPath => ProgrammaticEntry::TracePath,
            Self::TraceError => ProgrammaticEntry::TraceError,
            Self::TraceDependency => ProgrammaticEntry::TraceDependency,
            Self::MutationPlan => ProgrammaticEntry::Mutation,
            // The typed route of `audit` runs only without `only` and
            // `skip`, so the config decides the selection.
            Self::Audit => {
                let audit = production.audit();
                ProgrammaticEntry::Audit {
                    dead_code: None,
                    duplication: None,
                    health: None,
                    production: audit.production,
                    production_dead_code: audit.dead_code,
                    production_health: audit.health,
                    production_duplication: audit.duplication,
                }
            }
            Self::Combined => ProgrammaticEntry::Combined {
                dead_code: true,
                duplication: true,
                health: true,
                production_dead_code: None,
                production_health: None,
                production_duplication: None,
            },
        }
    }

    /// Where the tool puts the inherited `FALLOW_CHANGED_SINCE` and
    /// `FALLOW_DIFF_FILE`.
    const fn env_scope(self) -> EnvScope {
        match self {
            Self::Analyze
            | Self::CheckArchitecture
            | Self::FindDuplication
            | Self::CheckHealth
            | Self::FeatureFlags
            | Self::Combined => EnvScope::Ambient,
            Self::Audit | Self::DecisionSurface | Self::Security => EnvScope::DiffOnly,
            // These envelopes carry no `request_outcomes`, so a ref that
            // stood down would widen the result with nothing to say so: keep
            // the hard error of an explicit ref.
            Self::ProjectInfo
            | Self::ListBoundaries
            | Self::TraceExport
            | Self::TraceFile
            | Self::TraceImportPath
            | Self::TraceError
            | Self::TraceDependency
            | Self::TraceClone => EnvScope::HardRef,
            // These tools take scope only from their own parameters.
            Self::MutationPlan | Self::ImpactClosure | Self::GraphQuery => EnvScope::Own,
        }
    }
}

/// The production parameters of one tool call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ToolProduction {
    /// The `production` parameter.
    pub production: Option<bool>,
    /// The `production_dead_code` parameter of `audit`.
    pub dead_code: Option<bool>,
    /// The `production_health` parameter of `audit`.
    pub health: Option<bool>,
    /// The `production_duplication` parameter of `audit`.
    pub duplication: Option<bool>,
}

impl ToolProduction {
    /// The parameters of a tool that has only the `production` parameter.
    pub(super) const fn global(production: Option<bool>) -> Self {
        Self {
            production,
            dead_code: None,
            health: None,
            duplication: None,
        }
    }

    /// The production fields of `AuditOptions`. Like the CLI flag, the
    /// parameter of one analysis can only turn production mode on, so `false`
    /// counts as not set.
    pub(super) fn audit(self) -> AuditProduction {
        let on = |value: Option<bool>| value.filter(|&on| on);
        AuditProduction {
            production: self.production.unwrap_or(false),
            dead_code: on(self.dead_code),
            health: on(self.health),
            duplication: on(self.duplication),
        }
    }
}

/// The production fields of `AuditOptions` for one `audit` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AuditProduction {
    pub production: bool,
    pub dead_code: Option<bool>,
    pub health: Option<bool>,
    pub duplication: Option<bool>,
}

/// The API call of one typed tool.
#[derive(Debug)]
pub(super) struct TypedCall {
    /// The runner of `fallow-engine` that the tool calls.
    #[cfg(test)]
    pub entry: ProgrammaticEntry,
    /// The analysis options of the call. A tool sets its own fields on top
    /// with struct update syntax.
    pub analysis: AnalysisOptions,
}

/// The API call of `tool`: the shared parameters, the `production`
/// parameter, the environment scope of the tool, the cancellation token, and
/// the MCP surface with `env`. A handler passes `EnvSnapshot::capture()` once
/// per call.
pub(super) fn typed_call(
    tool: TypedTool,
    shared: SharedParams<'_>,
    production: ToolProduction,
    env: EnvSnapshot,
    cancellation: Option<Arc<AtomicBool>>,
) -> TypedCall {
    let shared = shared_analysis_options(shared, tool.env_scope(), &env, cancellation);
    let analysis = AnalysisOptions {
        production: production.production.unwrap_or(false),
        production_override: production.production,
        host: Some(HostInputs {
            surface: Surface::Mcp,
            env,
        }),
        ..shared
    };
    TypedCall {
        #[cfg(test)]
        entry: tool.entry(production),
        analysis,
    }
}

#[cfg(test)]
#[path = "run_parity_tests.rs"]
mod parity_tests;
