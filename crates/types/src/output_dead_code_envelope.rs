//! Shared fields and constructors for dead-code findings.

/// Apply the mutation gate each time the analysis sets caveats.
macro_rules! impl_caveated_finding {
    ($($finding:ty),+ $(,)?) => {
        $(
            impl MutationEvidence for $finding {
                fn reachability_caveats(&self) -> &[ReachabilityCaveat] {
                    &self.reachability_caveats
                }
            }

            impl CaveatedFinding for $finding {
                fn set_reachability_caveats(&mut self, caveats: Vec<ReachabilityCaveat>) {
                    withhold_caveated_mutations(&mut self.actions, &caveats);
                    self.reachability_caveats = caveats;
                }
            }
        )+
    };
}

/// Implement [`super::GatedFinding`] for wrappers with an `effective_severity` field.
macro_rules! impl_gated_finding {
    ($($finding:ty),+ $(,)?) => {
        $(
            impl GatedFinding for $finding {
                fn effective_severity(&self) -> Option<EffectiveSeverity> {
                    self.effective_severity
                }

                fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
                    self.effective_severity = severity;
                }
            }
        )+
    };
}

// Schemars includes field documentation in the public JSON schema.
// Keep the distinct descriptions on the findings that use them.
macro_rules! field_doc {
    (finding_id, UnlistedBinaryFinding) => {
        "Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a\n\
         `~<k>` suffix when several findings of one type share an identity.\n\
         Line and column are not inputs, so the id survives line shifts,\n\
         reformats and reorders. Absent in output from older versions."
    };
    (finding_id, DuplicateExportAliasFinding) => {
        "Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a\n\
         `~<k>` suffix when several findings of one type share an identity.\n\
         Line and column are not inputs, so the id survives line shifts,\n\
         reformats and reorders. A rename of the file or the binding gives a\n\
         new id. Absent in output from older versions."
    };
    (finding_id, $_name:ident) => {
        "Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a\n\
         `~<k>` suffix when several findings of one type share an identity.\n\
         Line and column are not inputs, so the id survives line shifts,\n\
         reformats and reorders. A rename of the file or the symbol gives a\n\
         new id. Absent in output from older versions."
    };
    (actions, UnresolvedCatalogReferenceFinding) => {
        "Suggested next steps. Always emitted; position 0 is the discriminated\n\
         primary (see struct docs)."
    };
    (actions, UnusedFileFinding) => {
        "Suggested next steps: a `delete-file` primary and a `suppress-file`\n\
         secondary. Always emitted (possibly empty for forward-compat)."
    };
    (actions, BoundaryCoverageViolationFinding) => {
        "Suggested next steps."
    };
    (actions, BoundaryCallViolationFinding) => {
        field_doc!(actions, BoundaryCoverageViolationFinding)
    };
    (actions, UnusedCatalogEntryFinding) => {
        "Suggested next steps. Always emitted."
    };
    (actions, EmptyCatalogGroupFinding) => {
        field_doc!(actions, UnusedCatalogEntryFinding)
    };
    (actions, UnusedDependencyOverrideFinding) => {
        field_doc!(actions, UnusedCatalogEntryFinding)
    };
    (actions, MisconfiguredDependencyOverrideFinding) => {
        field_doc!(actions, UnusedCatalogEntryFinding)
    };
    (actions, $_name:ident) => {
        "Suggested next steps. Always emitted (possibly empty for\n\
         forward-compat)."
    };
    (introduced, UnusedFileFinding) => {
        "Set by the audit pass when this finding is introduced relative to\n\
         the merge-base. `None` when serialized directly from Rust."
    };
    (introduced, $_name:ident) => {
        "Set by the audit pass when this finding is introduced relative to\n\
         the merge-base."
    };
    (effective_severity, PropDrillingChainFinding) => {
        "Rule severity after resolving overrides for the source hop. An explicit\n\
         `error` enforces the chain; `warn` stays advisory under strict flags.\n\
         Saved reports use this value for CI levels. Absent in older output.\n\
         Not part of finding identity, baseline keys or fingerprints."
    };
    (effective_severity, ThinWrapperFinding) => {
        "Rule severity of this finding. Explicit errors enforce analysis gates;\n\
         warnings stay advisory, including under strict flags. Saved reports\n\
         retain this value for CI levels without the original config. Absent\n\
         in output from older versions. Not part of finding identity, baseline\n\
         keys or fingerprints."
    };
    (effective_severity, DuplicatePropShapeFinding) => {
        field_doc!(effective_severity, ThinWrapperFinding)
    };
    (effective_severity, $_name:ident) => {
        "Gate severity of this finding after `rules` and `overrides[].rules`\n\
         resolve for its path. CI formats read it for the annotation, SARIF\n\
         and CodeClimate level. Absent in output from older versions. Not\n\
         part of the finding identity, baseline keys or fingerprints."
    };
}

/// Define an envelope in the public module. Serde writes fields in declaration
/// order. Semantic evidence precedes the audit fields. Caveats follow them.
macro_rules! findings {
    ($(
        $(#[$docs:meta])*
        $name:ident {
            $(#[$entry_doc:meta])*
            pub $entry:ident: $inner:ty,
            $(semantic {
                $($(#[$attr:meta])* pub $evidence:ident: $evidence_ty:ty,)*
            })?
            $($(#[$extra_attr:meta])* pub $extra:ident: $extra_ty:ty,)*
        }
        $(#[$ctor_doc:meta])* $(=> $actions:expr)?;
    )+) => { $(
        $(#[$docs])*
        #[derive(Debug, Clone, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        pub struct $name {
            $(#[$entry_doc])*
            #[serde(flatten)]
            pub $entry: $inner,
            #[doc = field_doc!(finding_id, $name)]
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub finding_id: Option<String>,
            #[doc = field_doc!(actions, $name)]
            pub actions: Vec<FindingAction>,
            $($(
                $(#[$attr])*
                pub $evidence: $evidence_ty,
            )*)?
            #[doc = field_doc!(introduced, $name)]
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub introduced: Option<AuditIntroduced>,
            #[doc = field_doc!(effective_severity, $name)]
            #[serde(
                default,
                skip_serializing_if = "Option::is_none",
                deserialize_with = "deserialize_effective_severity"
            )]
            pub effective_severity: Option<EffectiveSeverity>,
            $(
                $(#[$extra_attr])*
                pub $extra: $extra_ty,
            )*
        }

        impl_gated_finding!($name);
        finding_constructor! {
            $name, $entry: $inner, [$($($evidence,)*)? $($extra,)*];
            $(#[$ctor_doc])* $(=> $actions)?
        }
    )+ };
}

// The class member has a separate implementation in output_dead_code_class_member.
macro_rules! finding_constructor {
    (UnusedClassMemberFinding, $entry:ident: $inner:ty, $fields:tt;) => {};
    ($name:ident, $entry:ident: $inner:ty, $fields:tt; => $actions:expr) => {
        finding_constructor! {
            $name, $entry: $inner, $fields;
            #[doc = concat!("Build the wrapper from a raw [`", stringify!($inner), "`].")]
            => $actions
        }
    };
    ($name:ident, $entry:ident: $inner:ty, [$($extra:ident,)*]; $(#[$docs:meta])+ => $actions:expr) => {
        impl $name {
            $(#[$docs])+
            #[must_use]
            pub fn with_actions($entry: $inner) -> Self {
                let actions = $actions;
                Self {
                    $entry,
                    finding_id: None,
                    actions,
                    introduced: None,
                    effective_severity: None,
                    $($extra: Default::default(),)*
                }
            }
        }
    };
}
