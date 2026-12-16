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
    fn semantic(&self, file: &str, export_name: &str) -> InspectSemanticEvidence {
        use api::run::{ProgrammaticEntry, resolve_programmatic_run};
        use fallow_engine::resolved_run::{
            AnalysisSlot, SessionAdjustments, SessionAdjustmentsFlags,
        };
        let Ok(run) = resolve_programmatic_run(self.0, &ProgrammaticEntry::DeadCode) else {
            return api::semantic_error_sections("could not load type-aware inspect config", None);
        };
        let AnalysisSlot::Runs(slot) = run.analysis(fallow_config::PlannedAnalysis::DeadCode)
        else {
            return api::semantic_error_sections("could not load type-aware inspect config", None);
        };
        let Ok(values) = run.type_aware() else {
            return api::semantic_error_sections("invalid type-aware inspect options", None);
        };
        if !values.enabled.value() {
            return InspectSemanticEvidence::default();
        }
        let mut section = slot.config().type_aware.clone();
        section.enabled = true;
        section.require = *values.require.value();
        section.projects = values
            .projects
            .value()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        let session = slot.open_session_adjusted(SessionAdjustments {
            type_aware: Some(section),
            flags: SessionAdjustmentsFlags::APPLY_TYPE_AWARE_DEFAULTS,
            ..Default::default()
        });
        api::inspect_symbol(&session, file, export_name, |symbol, entries| {
            let result = crate::inspect_type_aware_symbol(
                &slot.config().root,
                values.projects.value(),
                symbol,
                entries,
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
