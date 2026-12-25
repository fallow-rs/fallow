//! Inspect callbacks shared by hosts that load the TypeScript companion.
use fallow_engine::programmatic::{self as api, InspectSemanticEvidence, ProgrammaticError};
use fallow_types::semantic::{SemanticSymbol, SemanticSymbolTrace};
use std::path::PathBuf;

/// Resolve semantic evidence with the same project and environment as the inspection.
pub struct InspectCompanion<'a>(pub &'a api::AnalysisOptions, pub Option<&'a str>);

impl api::InspectHost for InspectCompanion<'_> {
    fn cloud(
        &self,
        root: &std::path::Path,
        file: &str,
    ) -> Option<fallow_output::InspectCloudEvidence> {
        Some(api::extensions::collect_cloud_section(root, file, self.1))
    }

    fn trace(
        &self,
        config: &fallow_config::ResolvedConfig,
        symbol: SemanticSymbol,
    ) -> Result<SemanticSymbolTrace, ProgrammaticError> {
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        crate::run_type_aware_symbol_trace(&config.root, &projects, symbol).map_err(|err| {
            ProgrammaticError::new(format!("Type-aware trace failed: {err}"), 2)
                .with_code("FALLOW_TRACE_FAILED")
                .with_context("inspect.trace_export")
        })
    }
    fn impact(
        &self,
        config: &fallow_config::ResolvedConfig,
        symbol: SemanticSymbol,
    ) -> Result<fallow_types::semantic::SemanticSymbolImpact, ProgrammaticError> {
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        crate::run_type_aware_symbol_impact(&config.root, &projects, symbol).map_err(|error| {
            ProgrammaticError::new(error.to_string(), 2).with_context("inspect.symbol_impact")
        })
    }
    fn semantic(
        &self,
        session: &api::AnalysisSession,
        file: &str,
        export_name: &str,
    ) -> InspectSemanticEvidence {
        let config = session.config();
        if !config.type_aware.enabled {
            return InspectSemanticEvidence::default();
        }
        let projects = config
            .type_aware
            .projects
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        api::inspect_symbol(session, file, export_name, |symbol, entries| {
            let result = crate::inspect_type_aware_symbol(
                &config.root,
                &projects,
                symbol,
                entries,
                config.type_aware.unresolved_types,
            )
            .map_err(|e| e.to_string())?;
            Ok(api::InspectSymbol {
                trace: result.trace,
                api_surface: result.api_surface,
                impact: result.impact,
                meta: result.type_aware.meta,
                warnings: result.type_aware.warnings,
            })
        })
    }
}
