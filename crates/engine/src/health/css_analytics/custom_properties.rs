//! CSS custom property locations and project-wide references.

use super::{CssTokenSets, ThemeTokenDefinition};
use fallow_types::sort_rows;

impl CssTokenSets {
    pub(super) fn record_custom_properties(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        for (name, line) in &analytics.custom_property_locations {
            self.defined_custom_props
                .entry(name.clone())
                .or_default()
                .push(fallow_output::CssPropertyLocation {
                    path: rel.to_owned(),
                    line: *line,
                });
        }
        for token in &analytics.custom_property_definitions {
            self.custom_property_definers
                .entry(token.name.clone())
                .or_insert_with(|| ThemeTokenDefinition {
                    path: rel.to_owned(),
                    line: token.line,
                    value: token.value.clone(),
                });
        }
        self.referenced_custom_props
            .extend(analytics.referenced_custom_properties.iter().cloned());
        self.record_container_style_reads(analytics, rel);
        self.fallback_custom_props
            .extend(analytics.fallback_custom_properties.iter().cloned());
        for name in &analytics.registered_custom_properties {
            self.registered_custom_props.insert(name.clone());
            self.property_registrars
                .entry(name.clone())
                .or_insert_with(|| rel.to_owned());
        }
    }

    pub(super) fn unreferenced_custom_properties(
        &self,
    ) -> Vec<fallow_output::UnreferencedCustomProperty> {
        use fallow_output::{
            CssCandidateAction, CssCandidateActionType, UnreferencedCustomProperty,
        };
        let mut rows: Vec<_> = self.defined_custom_props.iter()
            .filter(|(name, _)| !self.referenced_custom_props.contains(*name) && !self.fallback_custom_props.contains(*name))
            .map(|(name, sites)| {
                let mut declarations = sites.clone();
                declarations.sort_unstable();
                declarations.dedup();
                UnreferencedCustomProperty {
                    name: name.clone(),
                    declarations,
                    actions: vec![CssCandidateAction {
                        kind: CssCandidateActionType::VerifyUnused,
                        auto_fixable: false,
                        description: "Check dynamic JavaScript reads and external consumers before removing this property.".to_owned(),
                        command: None,
                    }],
                }
            }).collect();
        sort_rows(&mut rows, |a, b| a.name.cmp(&b.name));
        rows
    }
}
