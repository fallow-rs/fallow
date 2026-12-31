//! Merge inventory and analysis metadata without changing finding counts.
use super::*;

impl AnalysisResults {
    pub(super) fn merge_metadata_and_security(&mut self, parts: AnalysisResultsMetadataMergeParts) {
        crate::shared_state::merge_inventory(&mut self.shared_state, parts.shared_state);
        self.generated_files.merge(parts.generated_files);
        self.semantic_reachable_files
            .extend(parts.semantic_reachable_files);
        self.semantic_test_side_files
            .extend(parts.semantic_test_side_files);
        self.feature_flags.extend(parts.feature_flags);
        self.security_findings.extend(parts.security_findings);
        self.suppressed_security_findings
            .extend(parts.suppressed_security_findings);
        self.security_unresolved_edge_files += parts.security_unresolved_edge_files;
        self.security_unresolved_callee_sites += parts.security_unresolved_callee_sites;
        self.security_unresolved_callee_diagnostics
            .extend(parts.security_unresolved_callee_diagnostics);
        self.export_usages.extend(parts.export_usages);
        self.signature_backed_types
            .extend(parts.signature_backed_types);
        self.analysis_dependency_credits
            .extend(parts.analysis_dependency_credits);
        self.unresolved_import_facts
            .extend(parts.unresolved_import_facts);
        self.unread_sources.merge(parts.unread_sources);
        self.active_suppressions.extend(parts.active_suppressions);
        self.suppression_count += parts.suppression_count;
        self.cascade_hidden += parts.cascade_hidden;
        if let Some(hidden) = parts.misplaced_dependencies_hidden {
            *self.misplaced_dependencies_hidden.get_or_insert(0) += hidden;
        }
        self.cascade
            .suppressed_unused_files
            .extend(parts.cascade.suppressed_unused_files);
        self.cascade
            .suppressed_unused_exports
            .extend(parts.cascade.suppressed_unused_exports);
        self.cascade.hidden.extend(parts.cascade.hidden);
        self.has_flow_parse_degradation |= parts.has_flow_parse_degradation;
        self.unused_component_props_exempted += parts.unused_component_props_exempted;
        if self.entry_point_summary.is_none() {
            self.entry_point_summary = parts.entry_point_summary;
        }
        if self.render_fan_in.is_none() {
            self.render_fan_in = parts.render_fan_in;
        }
        self.react_component_intel
            .extend(parts.react_component_intel);
        self.constant_parameter_candidates
            .extend(parts.constant_parameter_candidates);
        self.suppressed_semantic_groups
            .extend(parts.suppressed_semantic_groups);
        for contract in parts.semantic_framework_contracts {
            if !self.semantic_framework_contracts.contains(&contract) {
                self.semantic_framework_contracts.push(contract);
            }
        }
    }
}
