//! Dead-code findings with typed actions and optional audit metadata.
//!
//! Each envelope flattens its entry. The audit pass sets `introduced`
//! relative to the merge base. The wire format uses a boolean for
//! [`crate::envelope::AuditIntroduced`] and omits the field when the value is absent.

use serde::{Deserialize, Serialize};

use crate::catalog_source::is_pnpm_catalog_source;
use crate::envelope::AuditIntroduced;
use crate::output::{
    AddToConfigAction, AddToConfigKind, AddToConfigValue, FindingAction, FixAction, FixActionType,
    IgnoreExportsRule, SuppressFileAction, SuppressFileKind, SuppressLineAction, SuppressLineKind,
    SuppressLineScope,
};
pub use crate::results::AbsentComponentPropFinding;
use crate::results::{
    BoundaryCallViolation, BoundaryCoverageViolation, BoundaryViolation, CircularDependency,
    DependencyOverrideSource, DeprecatedExportInUse, DevDependencyInProduction, DuplicateExport,
    DuplicateExportAlias, DuplicatePropShape, DynamicSegmentNameConflict, EmptyCatalogGroup,
    InvalidClientExport, MisconfiguredDependencyOverride, MisplacedDirective,
    MixedClientServerBarrel, PackageCycle, PrivateTypeLeak, PropDrillingChain, ReExportCycle,
    ReExportCycleKind, RouteCollision, TestOnlyDependency, ThinWrapper, TypeOnlyDependency,
    UnlistedBinary, UnlistedDependency, UnproducedCatchTag, UnprovidedInject, UnrenderedComponent,
    UnresolvedCatalogReference, UnresolvedImport, UnusedCatalogEntry, UnusedComponentEmit,
    UnusedComponentInput, UnusedComponentOutput, UnusedComponentProp, UnusedDependency,
    UnusedDependencyOverride, UnusedEffectLayer, UnusedExport, UnusedFile, UnusedLoadDataKey,
    UnusedMember, UnusedServerAction, UnusedSvelteEvent, UnusedTaggedError,
    WriteOutsideTransaction,
};
use crate::semantic::{
    SemanticCandidateDecision, SemanticCandidateDecisionKind, SemanticCompleteness,
};

/// The `ignoreExports` name that matches every export of a file. A module can
/// also export this literal name (`export { x as "*" }`), and no rule can then
/// match only that export.
pub const IGNORE_EXPORTS_WILDCARD: &str = "*";

/// Shared note for the `duplicate-export` fix action. This const is the
/// single source of truth: `crates/cli/src/report/shared.rs` aliases it for
/// the human report.
pub const NAMESPACE_BARREL_HINT: &str = "If every location is the sole `index.*` of its directory, this is likely an intentional namespace-barrel API. Prefer adding the duplicate export names of these files to `ignoreExports` over removing exports.";

/// JSON Schema fragment URL for the `add-to-config` `ignoreExports` action's
/// `value` payload. Pinned to the main branch so users browsing the action
/// value can navigate directly to the rule shape.
pub const IGNORE_EXPORTS_VALUE_SCHEMA: &str =
    "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreExports";

/// JSON Schema fragment URL for the `ignoreCatalogReferences` rule items
/// referenced by `add-to-config` actions on `unresolved-catalog-reference`.
const IGNORE_CATALOG_REFERENCES_VALUE_SCHEMA: &str = "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreCatalogReferences/items";

/// JSON Schema fragment URL for the `ignoreDependencyOverrides` rule items
/// referenced by `add-to-config` actions on both the unused- and
/// misconfigured-override findings.
const IGNORE_DEPENDENCY_OVERRIDES_VALUE_SCHEMA: &str = "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreDependencyOverrides/items";

pub(crate) fn manual_framework_fix(
    kind: FixActionType,
    description: &str,
    note: &str,
) -> FindingAction {
    FindingAction::Fix(FixAction {
        kind,
        auto_fixable: false,
        description: description.to_string(),
        note: Some(note.to_string()),
        available_in_catalogs: None,
        suggested_target: None,
    })
}

pub(crate) fn suppress_line(comment: &str) -> FindingAction {
    FindingAction::SuppressLine(SuppressLineAction {
        kind: SuppressLineKind::SuppressLine,
        auto_fixable: false,
        description: "Suppress with an inline comment above the line".to_string(),
        comment: comment.to_string(),
        scope: None,
    })
}

/// A per-finding caveat on a dead-code verdict that a file this run never
/// fully analyzed can distort.
///
/// Advisory provenance, in the same spirit as the fix path's
/// `low_confidence_off_graph` / `low_confidence_unresolved_imports` skip
/// reasons: a caveat never withholds, reorders, downgrades, or re-severities
/// the finding, and never changes an exit code. It records that the verdict
/// was computed over an import graph fallow already knows is incomplete, so a
/// reader who sees the finding also sees the caveat instead of having to
/// notice a diagnostic at the other end of the envelope.
///
/// Deliberately NOT named `confidence`: `health --targets` already emits a
/// `confidence` key holding an enum string, and a shared consumer helper that
/// met both would see the same key change type. Emitted on every finding type
/// that registers it: the reachability arrays (`unused_files[]`,
/// `unused_exports[]`, `unused_types[]`), the member arrays
/// (`unused_enum_members[]`, `unused_class_members[]`, `unused_store_members[]`),
/// and the three dependency arrays. Sorted and deduplicated, absent from the
/// wire when empty. The set is open in the same sense
/// `workspace_diagnostics[].kind` is: treat an unrecognised value as "some
/// caveat" rather than as an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ReachabilityCaveat {
    /// This finding's own file is one the run did not fully analyze, so the
    /// export and import lists extracted from it may stop short of the real
    /// ones. That reaches an `unused-file` verdict directly, because the
    /// "is any export of this file referenced from a reachable module" test
    /// reads exactly that truncated export list.
    ///
    /// Three workspace diagnostics put a file in this state: a partial parse
    /// (`source-parse-degraded`), no parse (`source-nesting-too-deep`), or no
    /// read (`source-read-failure`). The token names the consequence rather than
    /// either cause, so a future kind that leaves a discovered file partially
    /// extracted carries the same value.
    ///
    /// Dependency findings never carry this value: the file they name is a
    /// `package.json`, not a parsed source module.
    IncompleteFileAnalysis,
    /// A module whose import list feeds this verdict was not analyzed, so the
    /// import that would have credited this finding may never have been seen.
    ///
    /// The cause is any workspace diagnostic that leaves a source file's
    /// imports unseen: a partial parse (`source-parse-degraded`), no parse
    /// (`source-nesting-too-deep`), no read (`source-read-failure`), or a skip
    /// by discovery before the read (`skipped-large-file`,
    /// `skipped-minified-file`, `skipped-source-dotdir`). The token names the
    /// class rather than any one cause.
    ///
    /// Which modules feed the verdict differs by array, and the caveat is
    /// emitted only when a degraded module is actually one of them:
    ///
    /// - `unused_files[]`, `unused_exports[]`, and `unused_types[]` rest on
    ///   reachability, so only a degraded module that is itself observed
    ///   reachable can change the verdict. When every degraded module is
    ///   unreachable the caveat is absent, and soundly: the first missing edge
    ///   on any entry-point path leaves from a module whose every predecessor
    ///   edge was observed, so that module is observed reachable. A file the
    ///   run never read has no module and no graph node, so its reachability
    ///   is not observable at all and that narrowing cannot be applied: any
    ///   skipped or unreadable source caveats every reachability verdict in
    ///   the run.
    /// - the member arrays (`unused_enum_members[]`, `unused_class_members[]`,
    ///   `unused_store_members[]`) do not rest on reachability at all: member
    ///   usage is collected by walking every module the run resolved,
    ///   reachable or not, so this narrowing does not apply to them either.
    ///   Same unnarrowed condition as the dependency arrays below, plus the
    ///   per-finding value above when the member's own file is the one that
    ///   was incompletely analyzed.
    /// - the dependency arrays rest on whether ANY module in the project
    ///   imports the package specifier, reachable or not, so any degraded
    ///   parse anywhere can hide the import that would have credited the
    ///   package. Reachability does not narrow that one.
    ///
    /// The limit, stated because an approximation presented as exact is worse
    /// than nothing: this is a RUN-level condition, not proof that a degraded
    /// module imports this path or package. An import the parser never saw
    /// cannot be attributed to a target, so the link cannot be narrowed
    /// further without re-reading the source. Read `workspace_diagnostics[]`
    /// for which files degraded.
    IncompleteImportGraph,
    /// Installed package manifests needed to resolve `peerDependencies` for
    /// this package root were missing or unreadable (for example,
    /// `node_modules` is absent or incomplete). A dependency reported unused
    /// here may still be required as a peer of a used package, so automatic
    /// removal is withheld until dependencies are installed.
    IncompletePeerDependencies,
}

impl ReachabilityCaveat {
    /// The wire token.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::IncompleteFileAnalysis => "incomplete-file-analysis",
            Self::IncompleteImportGraph => "incomplete-import-graph",
            Self::IncompletePeerDependencies => "incomplete-peer-dependencies",
        }
    }

    /// A one-line explanation for human and agent-facing renderers.
    ///
    /// Neither sentence names a single cause. A degraded parse is only one of
    /// the ways a file goes unread: it may also have been unreadable, or
    /// skipped before it was ever opened (oversized, minified, in a dotdir).
    /// Naming the parse case alone sent a reader whose run was degraded by the
    /// size guard hunting for parse errors that do not exist, so both messages
    /// point at `workspace_diagnostics[]`, which names the actual files.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::IncompleteFileAnalysis => {
                "low: this file was not fully analyzed, so its extracted exports and imports may be incomplete; see workspace_diagnostics[]"
            }
            Self::IncompleteImportGraph => {
                "low: a module this run did not fully read may hold an import that would credit this; see workspace_diagnostics[]"
            }
            Self::IncompletePeerDependencies => {
                "low: installed package manifests for this package root could not be read, so peer dependencies of used packages could not be verified; install dependencies and see workspace_diagnostics[]"
            }
        }
    }

    /// A compact label for a one-line human renderer, where the full
    /// [`Self::message`] would not fit next to the finding.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::IncompleteFileAnalysis => "incomplete file analysis",
            Self::IncompleteImportGraph => "incomplete import graph",
            Self::IncompletePeerDependencies => "incomplete peer dependencies",
        }
    }
}

/// The note every mutating action carries once [`MutationEvidence`] withholds
/// it for an incomplete source analysis. One string, so the CLI action array,
/// the LSP diagnostic, and the MCP tool contract all say the same thing about
/// the same finding.
pub const INCOMPLETE_EVIDENCE_NOTE: &str = "Evidence is incomplete: a file this run did not fully analyze may hold the reference that \
     credits this finding, so this mutation is not applied automatically. Resolve the files named \
     in workspace_diagnostics[] and re-run, or confirm and remove it by hand.";

/// The note a dependency removal action carries once [`MutationEvidence`]
/// withholds it because installed package manifests for that package root were
/// missing or unreadable, leaving peer dependencies unverified.
pub const INCOMPLETE_PEER_EVIDENCE_NOTE: &str = "Peer-dependency evidence is incomplete: installed package manifests for this package root are \
     missing or unreadable, so a used package may still require this dependency as a peer. Install \
     dependencies and re-run to verify peer relationships, or confirm and remove it by hand.";

/// The one question every mutation surface asks before it offers, plans, or
/// performs a dead-code finding's removal.
///
/// A finding whose reachability verdict rests on a file the run never fully
/// read is still REPORTED, always: a caveat withholds no finding, changes no
/// severity, and moves no exit code. What it withholds is the automation. The
/// predicate lives here, next to the findings, rather than in any one consumer,
/// because it was re-derived per surface three times and a fourth door opened
/// every time: `fallow fix`, the LSP quick fix, and the `auto_fixable` flag an
/// agent plans against each answered it differently. Every one of those now
/// calls [`Self::may_auto_apply_mutation`], so a sixth finding type or a fourth
/// mutation surface cannot silently opt out.
///
/// Implemented only by the findings that can carry a caveat. A finding type
/// that exposes an auto-fixable mutation and does NOT implement this trait is
/// the bug this trait exists to make visible; `every_auto_fixable_dead_code_
/// mutation_is_gated` in this module's tests pins that.
pub trait MutationEvidence {
    /// The advisory caveats recorded on the reachability verdict behind this
    /// finding. Empty when the run analyzed every file it discovered.
    fn reachability_caveats(&self) -> &[ReachabilityCaveat];

    /// Whether this finding's mutation may be applied without a human first
    /// being told the evidence is incomplete. THE gate: never re-derive it,
    /// never widen it per surface.
    fn may_auto_apply_mutation(&self) -> bool {
        self.reachability_caveats().is_empty()
    }
}

/// Record a run's caveats on a finding, enforcing [`MutationEvidence`] on its
/// typed `actions` in the same step.
///
/// Separate from [`MutationEvidence`] so a read-only consumer (the fixer, the
/// LSP, a renderer) depends only on the question and never on the answer's
/// setter. `annotate` in the analysis layer is the single writer.
pub trait CaveatedFinding: MutationEvidence {
    /// Store `caveats` and downgrade every mutating action the gate now
    /// withholds. The field itself stays `pub` (a renderer test builds an
    /// already-caveated fixture directly, without running the annotation
    /// pass); every non-test writer goes through this setter instead of the
    /// field so the downgrade travels with the write.
    fn set_reachability_caveats(&mut self, caveats: Vec<ReachabilityCaveat>);
}

/// Downgrade every `Fix` action in `actions` when `caveats` is non-empty, so
/// the `auto_fixable` flag an agent plans against matches what `fallow fix`
/// will actually do. Only ever downgrades: a surface that has already decided
/// a mutation is unsafe for its own reasons keeps that decision.
fn withhold_caveated_mutations(actions: &mut [FindingAction], caveats: &[ReachabilityCaveat]) {
    if caveats.is_empty() {
        return;
    }
    let note = output_dead_code_actions::caveat_withhold_note(caveats);
    for action in actions {
        let FindingAction::Fix(fix) = action else {
            continue;
        };
        fix.auto_fixable = false;
        fix.note = Some(match fix.note.take() {
            Some(existing) => format!("{existing}. {note}"),
            None => note.clone(),
        });
    }
}

#[macro_use]
#[path = "output_dead_code_envelope.rs"]
mod envelope;
#[path = "output_dead_code_package_actions.rs"]
mod package_actions;
#[path = "output_dead_code_source_actions.rs"]
mod source_actions;

findings! {
    /// Wire-shape envelope for an [`UnusedFile`] finding. The bare finding
    /// flattens in via `#[serde(flatten)]`, with a typed `actions` array
    /// populated at construction time and the audit-pass `introduced` flag
    /// attached as an optional sibling.
    UnusedFileFinding {
        /// The underlying dead-code entry.
        pub file: UnusedFile,
        /// Advisory caveats on the reachability verdict behind this finding.
        /// Sorted, deduplicated, and omitted from the wire when empty, so a run
        /// that analyzed every discovered file is byte-identical. Never gates the
        /// finding or the `delete-file` action, though `fallow fix` does withhold
        /// the removal of a caveated finding as low confidence.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// `low` when `confidence_reasons` has an entry. Absent means `high`. The
        /// value does not change the severity or the exit code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub confidence: Option<FindingConfidence>,
        /// The reasons for a low confidence, in a fixed order. Absent when there
        /// is none. The set is open: accept a value that you do not know.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub confidence_reasons: Vec<ConfidenceReason>,
    } => source_actions::unused_file();

    /// Wire-shape envelope for a [`PrivateTypeLeak`] finding. Mirrors
    /// [`UnusedFileFinding`]: flattens the bare finding and carries a typed
    /// `actions` array (`export-type` primary plus `suppress-line` secondary).
    PrivateTypeLeakFinding {
        /// The underlying dead-code entry.
        pub leak: PrivateTypeLeak,
    } => source_actions::private_type_leak();

    /// Wire-shape envelope for a [`DeprecatedExportInUse`] finding. Carries a
    /// manual `migrate-deprecated-export` primary action plus a `suppress-line`
    /// secondary. Never auto-fixable: fallow does not rewrite consumers.
    DeprecatedExportInUseFinding {
        /// The underlying dead-code entry.
        pub export: DeprecatedExportInUse,
    } => source_actions::deprecated_export_in_use(&export);

    /// Wire-shape envelope for an [`UnresolvedImport`] finding. Mirrors
    /// [`UnusedFileFinding`]: flattens the bare finding and carries a typed
    /// `actions` array (`resolve-import` primary plus config and inline
    /// suppression actions).
    UnresolvedImportFinding {
        /// The underlying dead-code entry.
        pub import: UnresolvedImport,
    } => source_actions::unresolved_import(&import);

    /// Wire-shape envelope for a [`CircularDependency`] finding. Mirrors
    /// [`UnusedFileFinding`]: flattens the bare finding and carries a typed
    /// `actions` array (`refactor-cycle` primary plus `suppress-line`
    /// secondary).
    CircularDependencyFinding {
        /// The underlying dead-code entry.
        pub cycle: CircularDependency,
    } => source_actions::circular_dependency();

    /// Wire-shape envelope for a [`PackageCycle`] finding. Mirrors
    /// [`CircularDependencyFinding`]: flattens the bare finding and carries a
    /// typed `actions` array (`refactor-cycle` primary plus `suppress-line`
    /// secondary).
    PackageCycleFinding {
        /// The underlying dead-code entry.
        pub cycle: PackageCycle,
    } => source_actions::package_cycle();
}

findings! {
    /// Wire-shape envelope for a [`BoundaryViolation`] finding. Mirrors
    /// [`UnusedFileFinding`]: flattens the bare finding and carries a typed
    /// `actions` array (`refactor-boundary` primary plus `suppress-line`
    /// secondary).
    BoundaryViolationFinding {
        /// The underlying dead-code entry.
        pub violation: BoundaryViolation,
    } => source_actions::boundary_violation(&violation);

    /// Wire-shape envelope for a [`BoundaryCoverageViolation`] finding. Carries
    /// actions for assigning the file to a zone or explicitly allowing it to stay
    /// unmatched.
    BoundaryCoverageViolationFinding {
        /// The underlying coverage entry.
        pub violation: BoundaryCoverageViolation,
    } => source_actions::boundary_coverage_violation(&violation);

    /// Wire-shape envelope for a [`BoundaryCallViolation`] finding. Carries
    /// actions for refactoring the forbidden call out of the zone or suppressing
    /// it with the shared `boundary-violation` token.
    BoundaryCallViolationFinding {
        /// The underlying forbidden-call entry.
        pub violation: BoundaryCallViolation,
    } => source_actions::boundary_call_violation(&violation);
}

findings! {
    /// Wire-shape envelope for an [`UnusedExport`] finding consumed under the
    /// `unused_exports` key. Same Rust struct as [`UnusedTypeFinding`], with a
    /// different fix description so consumers can tell value-export from
    /// type-export removal at the action level.
    UnusedExportFinding {
        /// The underlying dead-code entry.
        pub export: UnusedExport,
        semantic {
            /// Type-aware evidence for this exact candidate when requested.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub semantic: Option<SemanticCandidateDecision>,
        }
        /// Advisory caveats on the reachability verdict behind this finding.
        /// Sorted, deduplicated, and omitted from the wire when empty. Never gates
        /// the finding or the `remove-export` action, though `fallow fix` does
        /// withhold the removal of a caveated export as low confidence.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that import this export. A
        /// file is test-side when an entry point reaches it and a production
        /// exclude pattern or a `production.ignore` glob matches it (test, story,
        /// fixture and bench files), or when no runtime entry point reaches it (a
        /// file that only a support entry seeds). When present,
        /// the `remove-export` action is not auto-fixable, because the removal
        /// breaks these imports. Absent when no such file imports the export.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
        /// `low` when `confidence_reasons` has an entry. Absent means `high`. The
        /// value does not change the severity or the exit code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub confidence: Option<FindingConfidence>,
        /// The reasons for a low confidence, in a fixed order. Absent when there
        /// is none. The set is open: accept a value that you do not know.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub confidence_reasons: Vec<ConfidenceReason>,
    }
    /// Build the wrapper. When `export.is_re_export` is true, the fix
    /// action's `note` warns about possible public-API surface; otherwise
    /// `note` is absent on the fix action.
    => source_actions::unused_export(&export);
}

impl UnusedExportFinding {
    /// Attach type-aware evidence and disable the syntactic fix when semantic
    /// analysis could not establish complete negative evidence.
    pub fn set_semantic_decision(&mut self, decision: SemanticCandidateDecision) {
        output_dead_code_class_member::set_export_semantic_action(
            &mut self.actions,
            &decision,
            &self.reachability_caveats,
        );
        self.semantic = Some(decision);
    }
}

findings! {
    /// Wire-shape envelope for an [`UnusedExport`] finding consumed under the
    /// `unused_types` key. Wraps the same bare [`UnusedExport`] struct as
    /// [`UnusedExportFinding`] but emits a fix action targeted at type-only
    /// declarations, with the same `is_re_export`-aware note swap.
    UnusedTypeFinding {
        /// The underlying dead-code entry.
        pub export: UnusedExport,
        semantic {
            /// Type-aware evidence for this exact candidate when requested.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub semantic: Option<SemanticCandidateDecision>,
        }
        /// Advisory caveats on the reachability verdict behind this finding.
        /// A type export rests on exactly the reachability test an
        /// `unused_exports[]` entry does, and the LSP offers the same
        /// remove-the-`export`-keyword quick fix for both, so the two must render
        /// with the same confidence. Sorted, deduplicated, omitted when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that import this type. The
        /// same rule as [`UnusedExportFinding::test_importers`] applies, and the
        /// `remove-export` action is not auto-fixable when the field is present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
        /// `low` when `confidence_reasons` has an entry. Absent means `high`. The
        /// value does not change the severity or the exit code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub confidence: Option<FindingConfidence>,
        /// The reasons for a low confidence, in a fixed order. Absent when there
        /// is none. The set is open: accept a value that you do not know.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub confidence_reasons: Vec<ConfidenceReason>,
    }
    /// Build the wrapper. `is_re_export` swaps the fix note the same way as
    /// [`UnusedExportFinding::with_actions`].
    => source_actions::unused_type(&export);
}

impl UnusedTypeFinding {
    /// Attach type-aware evidence and disable the syntactic fix when semantic
    /// analysis could not establish complete negative evidence.
    pub fn set_semantic_decision(&mut self, decision: SemanticCandidateDecision) {
        output_dead_code_class_member::set_export_semantic_action(
            &mut self.actions,
            &decision,
            &self.reachability_caveats,
        );
        self.semantic = Some(decision);
    }
}

findings! {
    /// Wire-shape envelope for an [`InvalidClientExport`] finding. There is no safe
    /// auto-fix: the export itself may be a legitimate client-component value
    /// export that happens to collide with a Next.js server-only name, so removing
    /// it could break the component. Actions are a manual `move-to-server-module`
    /// fix (the real remediation) plus a line-level suppress.
    InvalidClientExportFinding {
        /// The underlying dead-code entry.
        pub export: InvalidClientExport,
    }
    /// Build the wrapper from a raw [`InvalidClientExport`]. Emits a manual
    /// fix action (move the server-only export to a non-client module) plus a
    /// line-level suppress: there is no safe auto-fix because removing the
    /// export could break a legitimate client component.
    => source_actions::invalid_client_export();

    /// Wire-shape envelope for a [`MixedClientServerBarrel`] finding. There is no
    /// safe auto-fix: splitting a barrel into separate client and server modules is
    /// a human decision (the barrel may intentionally aggregate both surfaces).
    /// Actions are a manual `split-mixed-barrel` fix (the real remediation) plus a
    /// line-level suppress.
    MixedClientServerBarrelFinding {
        /// The underlying dead-code entry.
        pub barrel: MixedClientServerBarrel,
    }
    /// Build the wrapper from a raw [`MixedClientServerBarrel`]. Emits a manual
    /// fix action (split the barrel into separate client and server halves)
    /// plus a line-level suppress: there is no safe auto-fix because splitting
    /// the barrel is a human decision.
    => source_actions::mixed_client_server_barrel();

    /// Wire-shape envelope for a [`MisplacedDirective`] finding. There is no safe
    /// auto-fix: moving a directive to the leading prologue is a small but
    /// judgement-bearing edit (the author may have intended the file to be a
    /// server module after all). Actions are a manual `hoist-directive` fix (the
    /// real remediation) plus a line-level suppress.
    MisplacedDirectiveFinding {
        /// The underlying dead-code entry.
        pub directive_site: MisplacedDirective,
    }
    /// Build the wrapper from a raw [`MisplacedDirective`]. Emits a manual fix
    /// action (hoist the directive to the leading prologue) plus a line-level
    /// suppress: there is no safe auto-fix because moving a directive can
    /// change module semantics and is a human decision.
    => source_actions::misplaced_directive();
}

findings! {
    /// Wire-shape envelope for an [`UnprovidedInject`] finding. There is no safe
    /// auto-fix: the fix is binary but judgement-bearing (add a `provide` for the
    /// key, or delete the dead inject). Actions are manual remediation guidance
    /// plus a line-level suppress.
    UnprovidedInjectFinding {
        /// The underlying finding.
        pub inject: UnprovidedInject,
    } => source_actions::unprovided_inject();

    /// Wire-shape envelope for a [`WriteOutsideTransaction`] finding. There is
    /// no safe auto-fix: a write that must survive a rollback uses the outer
    /// client on purpose. The actions are a manual fix and a line suppression.
    WriteOutsideTransactionFinding {
        /// The underlying finding.
        pub write: WriteOutsideTransaction,
    } => source_actions::write_outside_transaction(&write);

    /// Wire-shape envelope for an [`UnusedServerAction`] finding. There is no safe
    /// auto-fix: the fix is binary but judgement-bearing (wire the action up to a
    /// consumer, or delete it). Actions are manual remediation guidance plus a
    /// line-level suppress.
    UnusedServerActionFinding {
        /// The underlying finding.
        pub action: UnusedServerAction,
    } => source_actions::unused_server_action();

    /// Wire-shape envelope for an [`UnusedLoadDataKey`] finding. There is no safe
    /// auto-fix: a `load()` fetch can have side effects, so deleting the key is a
    /// human call. Actions are manual remediation guidance plus a line-level
    /// suppress.
    UnusedLoadDataKeyFinding {
        /// The underlying finding.
        pub key: UnusedLoadDataKey,
    } => source_actions::unused_load_data_key();

    /// Wire-shape envelope for an [`UnrenderedComponent`] finding. There is no safe
    /// auto-fix: the fix is binary but judgement-bearing (render the component
    /// somewhere, or delete the dead component). Actions are manual remediation
    /// guidance plus a line-level suppress.
    UnrenderedComponentFinding {
        /// The underlying finding.
        pub component: UnrenderedComponent,
    } => source_actions::unrendered_component();

    /// Wire-shape envelope for an [`UnusedComponentProp`] finding. There is no safe
    /// auto-fix: removing a declared prop is judgement-bearing (the prop may be part
    /// of a deliberately-stable public component API). Actions are manual
    /// remediation guidance plus a line-level suppress at the prop declaration.
    UnusedComponentPropFinding {
        /// The underlying finding.
        pub prop: UnusedComponentProp,
    } => source_actions::unused_component_prop();

    /// Wire-shape envelope for an [`UnusedComponentEmit`] finding. There is no safe
    /// auto-fix: removing a declared emit is judgement-bearing (the event may be
    /// part of a deliberately-stable public component API). Actions are manual
    /// remediation guidance plus a line-level suppress at the emit declaration.
    UnusedComponentEmitFinding {
        /// The underlying finding.
        pub emit: UnusedComponentEmit,
    } => source_actions::unused_component_emit();

    /// Wire-shape envelope for an [`UnusedSvelteEvent`] finding. There is no safe
    /// auto-fix: removing a dispatched event is judgement-bearing (the event may be
    /// part of a deliberately-stable public component API, or a listener may be
    /// added later). Actions are manual remediation guidance plus a line-level
    /// suppress at the `dispatch` call.
    UnusedSvelteEventFinding {
        /// The underlying finding.
        pub event: UnusedSvelteEvent,
    } => source_actions::unused_svelte_event();

    /// Wire-shape envelope for a [`DuplicateExportAlias`] finding. There is no
    /// safe auto-fix: a consumer outside the project can import any of the
    /// names. Actions are manual remediation guidance plus a line-level
    /// suppress.
    DuplicateExportAliasFinding {
        /// The underlying finding.
        pub alias: DuplicateExportAlias,
    } => source_actions::duplicate_export_alias();

    /// Wire-shape envelope for an [`UnusedEffectLayer`] finding. There is no safe auto-fix: a test or a script outside the project graph can still use the layer. Actions are manual
    /// remediation guidance plus a line-level suppress.
    UnusedEffectLayerFinding {
        /// The underlying finding.
        pub layer: UnusedEffectLayer,
    } => source_actions::unused_effect_layer();

    /// Wire-shape envelope for an [`UnusedTaggedError`] finding. There is no safe auto-fix: the error can be part of a public API contract. Actions are manual
    /// remediation guidance plus a line-level suppress.
    UnusedTaggedErrorFinding {
        /// The underlying finding.
        pub error: UnusedTaggedError,
    } => source_actions::unused_tagged_error();

    /// Wire-shape envelope for an [`UnproducedCatchTag`] finding. There is no safe auto-fix: the handler can guard against a future producer. Actions are manual
    /// remediation guidance plus a line-level suppress.
    UnproducedCatchTagFinding {
        /// The underlying finding.
        pub catch_tag: UnproducedCatchTag,
    } => source_actions::unproduced_catch_tag();
}

findings! {
    /// Wire-shape envelope for a [`PropDrillingChain`] finding. There is no safe
    /// auto-fix: collapsing a drilling chain (colocate the consumer, lift to a
    /// context, or compose the component) is a design decision. The only action is a
    /// line-level suppress at the source hop's prop declaration. The rule defaults
    /// to `off` (opt-in health signal), so this finding is dormant by default.
    PropDrillingChainFinding {
        /// The underlying located chain.
        pub chain: PropDrillingChain,
    }
    /// Build the wrapper from a raw [`PropDrillingChain`]. Emits only a
    /// line-level suppress action anchored at the source hop: there is no safe
    /// auto-fix because collapsing the chain is a design decision (colocate,
    /// lift to context, or compose).
    => source_actions::prop_drilling_chain();

    /// Wire-shape envelope for a [`ThinWrapper`] finding. There is no safe
    /// auto-fix: inlining a thin wrapper at its call sites (or deleting it) is a
    /// design decision. The only action is a line-level suppress at the wrapper's
    /// definition. The rule defaults to `off` (opt-in health signal), so this
    /// finding is dormant by default.
    ThinWrapperFinding {
        /// The underlying located thin wrapper.
        pub wrapper: ThinWrapper,
    }
    /// Build the wrapper from a raw [`ThinWrapper`]. Emits only a line-level
    /// suppress action anchored at the wrapper definition: there is no safe
    /// auto-fix because inlining or deleting the wrapper is a design decision.
    => source_actions::thin_wrapper();

    /// Wire-shape envelope for a [`DuplicatePropShape`] finding. There is no safe
    /// auto-fix: extracting a shared `Props` type or a base component for a group of
    /// same-shaped components is a design decision. The actions are manual guidance
    /// (extract the shared shape) plus a line-level suppress at the component
    /// definition and a file-level suppress escape hatch (mirroring the
    /// route-collision multi-file model). The rule defaults to `off` (opt-in health
    /// signal), so this finding is dormant by default.
    DuplicatePropShapeFinding {
        /// The underlying duplicate-prop-shape entry.
        pub shape: DuplicatePropShape,
    }
    /// Build the wrapper from a raw [`DuplicatePropShape`]. Manual guidance is
    /// the primary action (extract a shared shape); a line-level suppress at the
    /// component definition and a file-level suppress escape hatch follow,
    /// mirroring the multi-file route-collision suppress model. There is no safe
    /// auto-fix because extracting a shared type or base component is a design
    /// decision.
    => source_actions::duplicate_prop_shape();
}

findings! {
    /// Wire-shape envelope for an [`UnusedComponentInput`] finding. There is no safe
    /// auto-fix: removing a declared input is judgement-bearing (the input may be
    /// part of a deliberately-stable public component API). The only action is a
    /// line-level suppress at the input declaration.
    UnusedComponentInputFinding {
        /// The underlying finding.
        pub input: UnusedComponentInput,
    }
    /// Build the wrapper from a raw [`UnusedComponentInput`]. Emits only a
    /// line-level suppress action: there is no safe auto-fix because removing an
    /// input is a human decision (it may be part of a stable component API).
    => vec![suppress_line("// fallow-ignore-next-line unused-component-input")];

    /// Wire-shape envelope for an [`UnusedComponentOutput`] finding. There is no safe
    /// auto-fix: removing a declared output is judgement-bearing (the event may be
    /// part of a deliberately-stable public component API). The only action is a
    /// line-level suppress at the output declaration.
    UnusedComponentOutputFinding {
        /// The underlying finding.
        pub output: UnusedComponentOutput,
    }
    /// Build the wrapper from a raw [`UnusedComponentOutput`]. Emits only a
    /// line-level suppress action: there is no safe auto-fix because removing an
    /// output is a human decision (it may be part of a stable component API).
    => vec![suppress_line("// fallow-ignore-next-line unused-component-output")];

    /// Wire-shape envelope for a [`RouteCollision`] finding. A route collision is a
    /// guaranteed `next build` failure, so the primary action is manual guidance
    /// (move or merge one of the colliding files), NOT a suppress: suppressing a
    /// build error never makes the build pass. A file-level suppress is offered as
    /// an escape hatch only.
    RouteCollisionFinding {
        /// The underlying route-collision entry.
        pub collision: RouteCollision,
    }
    /// Build the wrapper from a raw [`RouteCollision`]. The primary action is
    /// manual guidance because suppressing a guaranteed build error is never
    /// the right fix; a file-level suppress is the escape hatch only.
    => source_actions::route_collision();

    /// Wire-shape envelope for a [`DynamicSegmentNameConflict`] finding. The
    /// conflict is a Next.js dev / runtime error (`next build` does NOT catch it),
    /// so the primary action is manual guidance (rename the dynamic segments to a
    /// single consistent slug name), with a file-level suppress as escape hatch.
    DynamicSegmentNameConflictFinding {
        /// The underlying dynamic-segment-name-conflict entry.
        pub conflict: DynamicSegmentNameConflict,
    }
    /// Build the wrapper from a raw [`DynamicSegmentNameConflict`]. Manual
    /// guidance primary action; file-level suppress escape hatch only.
    => source_actions::dynamic_segment_name_conflict();
}

findings! {
    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_enum_members` key.
    UnusedEnumMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        /// Advisory caveats on the verdict behind this finding. A member's usage
        /// is collected by walking the member accesses of every module the run
        /// parsed, so a member whose only reference lives in a file the run never
        /// read reads as unused exactly like an export does. Sorted,
        /// deduplicated, and omitted from the wire when empty. Never gates the
        /// finding; it does withhold the `remove-enum-member` mutation.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that read this member. The
        /// same rule as [`UnusedExportFinding::test_importers`] applies, and the
        /// `remove-enum-member` action is not auto-fixable when the field is
        /// present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
    } => source_actions::unused_enum_member();

    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_class_members` key. Same Rust struct as
    /// [`UnusedEnumMemberFinding`]; the fix action and suppress comment carry
    /// the class-member kebab-case identifier instead.
    UnusedClassMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        semantic {
            /// Type-aware evidence for this exact candidate when requested.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub semantic: Option<SemanticCandidateDecision>,
            /// Internal marker for a framework member that the syntactic analysis
            /// suppresses, but the semantic pass may promote after proving complete
            /// closed-world absence. Never serialized as part of the public finding.
            #[serde(skip)]
            #[cfg_attr(feature = "schema", schemars(skip))]
            pub semantic_only_candidate: bool,
        }
        /// Advisory caveats on the verdict behind this finding. A class member's
        /// usage is collected by the same reachability-free member-access walk an
        /// enum member's is, so it takes the enum-member rule unchanged: any module
        /// this run analyzed incompletely can hold the access that credits it.
        /// Sorted, deduplicated, and omitted from the wire when empty. Never gates
        /// the finding; it does withhold the `remove-class-member` mutation that
        /// the type-aware pass would otherwise open.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
    };

    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_store_members` key (a Pinia `state` / `getters` / `actions` key, or
    /// a setup-store returned key, declared but never accessed by any consumer
    /// project-wide). Same Rust struct as [`UnusedClassMemberFinding`]. Emits only
    /// a line-level suppress action: there is no safe auto-fix because a store
    /// member can be accessed reflectively (a Pinia plugin, `store.$onAction`, or
    /// dynamic dispatch) in ways syntactic analysis cannot see, so removal is a
    /// behavioral change the user must own.
    UnusedStoreMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        /// Advisory caveats on the verdict behind this finding. A store member's
        /// usage is collected by the same reachability-free member-access walk a
        /// class member's is, so it takes the member rule unchanged: any module
        /// this run analyzed incompletely can hold the access that credits it.
        /// Sorted, deduplicated, and omitted from the wire when empty. There is no
        /// mutation here to withhold, because a store member offers none on any
        /// surface; this is disclosure only, so a reader deciding by hand is told
        /// what the run did not see.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
    }
    /// Build the wrapper from a raw [`UnusedMember`]. Emits only a line-level
    /// suppress action (no auto-fix: store members can be accessed
    /// reflectively, so removal is never provably safe).
    => vec![suppress_line("// fallow-ignore-next-line unused-store-member")];

    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_namespace_members` key (an exported member of an exported
    /// TypeScript namespace that no code reads). `member_name` is the dotted path
    /// from the exported namespace, for example `Inner.x`. Emits only a
    /// line-level suppress action: a member can be a multi-line function, class
    /// or nested namespace, so there is no safe one-line auto-fix.
    UnusedNamespaceMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        /// Advisory caveats on the verdict behind this finding. A namespace
        /// member takes the member rule unchanged: any module this run analyzed
        /// incompletely can hold the access that credits it. Sorted,
        /// deduplicated, and omitted from the wire when empty. This is disclosure
        /// only, because a namespace member offers no mutation.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
    }
    /// Build the wrapper from a raw [`UnusedMember`]. Emits only a line-level
    /// suppress action.
    => vec![suppress_line("// fallow-ignore-next-line unused-namespace-member")];

    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_protected_class_members` key (a `protected` class method or
    /// property that neither its class nor a subclass reads). Emits only a
    /// line-level suppress action: a subclass outside the project can read the
    /// member, so removal is a decision for the user.
    UnusedProtectedClassMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        /// Advisory caveats on the verdict behind this finding. A protected
        /// member takes the member rule unchanged: any module this run analyzed
        /// incompletely can hold the access that credits it. Sorted,
        /// deduplicated, and omitted from the wire when empty. This is disclosure
        /// only, because a protected member offers no mutation.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
    }
    /// Build the wrapper from a raw [`UnusedMember`]. Emits only a line-level
    /// suppress action.
    => vec![suppress_line("// fallow-ignore-next-line unused-protected-class-member")];

    /// Wire-shape envelope for an [`UnusedMember`] finding consumed under the
    /// `unused_frozen_object_members` key (an unread static key of an internal
    /// `Object.freeze({ ... })` literal map). Emits a manual review action and
    /// a line-level suppress action: initializer expressions can have side
    /// effects, so removal is never auto-applied.
    UnusedFrozenObjectMemberFinding {
        /// The underlying dead-code entry.
        pub member: UnusedMember,
        /// Advisory caveats on the verdict behind this finding. Sorted,
        /// deduplicated, and omitted from the wire when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
    }
    /// Build the wrapper from a raw [`UnusedMember`]. Emits a manual review
    /// action and a line-level suppress action.
    => vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::ReviewUnusedFrozenObjectMember,
            description: format!(
                "Verify the initializer of `{}.{}` has no side effects, then remove the key",
                member.parent_name, member.member_name
            ),
            auto_fixable: false,
            note: Some(
                "No automatic fix is available. Check that removing the key does not drop a side effect or a dynamic consumer."
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        suppress_line("// fallow-ignore-next-line unused-frozen-object-member"),
    ];
}

findings! {
    /// Wire-shape envelope for an [`UnusedDependency`] finding consumed under
    /// the `unused_dependencies` key (production deps). Flattens the bare
    /// finding; the typed `actions` array carries either a `remove-dependency`
    /// or `move-dependency` primary depending on
    /// `inner.used_in_workspaces`.
    UnusedDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: UnusedDependency,
        /// Advisory caveats on the verdict behind this finding. A dependency is
        /// reported unused when NO module in the project imports its specifier,
        /// so a module that parsed with errors can hide the import that would
        /// have credited the package. Sorted, deduplicated, and omitted from the
        /// wire when empty. Never gates the finding, though `fallow fix`
        /// withholds the `remove-dependency` write while a caveat stands.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that import this package.
        /// The same rule as [`UnusedExportFinding::test_importers`] applies, and
        /// the `remove-dependency` action is not auto-fixable when the field is
        /// present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
    }
    /// Build the wrapper. Switches the primary fix from `remove-dependency`
    /// to `move-dependency` when the dep is imported by another workspace.
    => build_unused_dependency_actions(&dep, "dependencies");

    /// Wire-shape envelope for an [`UnusedDependency`] finding consumed under
    /// the `unused_dev_dependencies` key. Same bare struct as
    /// [`UnusedDependencyFinding`]; the fix description points at
    /// `devDependencies` and the suppress comment uses
    /// `unused-dev-dependency`.
    UnusedDevDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: UnusedDependency,
        /// Advisory caveats on the verdict behind this finding. A dependency is
        /// reported unused when NO module in the project imports its specifier,
        /// so a module that parsed with errors can hide the import that would
        /// have credited the package. Sorted, deduplicated, and omitted from the
        /// wire when empty. Never gates the finding, though `fallow fix`
        /// withholds the `remove-dependency` write while a caveat stands.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that import this package.
        /// The same rule as [`UnusedExportFinding::test_importers`] applies, and
        /// the `remove-dependency` action is not auto-fixable when the field is
        /// present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
    } => build_unused_dependency_actions(&dep, "devDependencies");

    /// Wire-shape envelope for an [`UnusedDependency`] finding consumed under
    /// the `unused_optional_dependencies` key. Same bare struct as
    /// [`UnusedDependencyFinding`]; the fix description points at
    /// `optionalDependencies`. Reuses the `unused-dependency` suppression.
    UnusedOptionalDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: UnusedDependency,
        /// Advisory caveats on the verdict behind this finding. A dependency is
        /// reported unused when NO module in the project imports its specifier,
        /// so a module that parsed with errors can hide the import that would
        /// have credited the package. Sorted, deduplicated, and omitted from the
        /// wire when empty. Never gates the finding, though `fallow fix`
        /// withholds the `remove-dependency` write while a caveat stands.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub reachability_caveats: Vec<ReachabilityCaveat>,
        /// Production mode only: the test-side files that import this package.
        /// The same rule as [`UnusedExportFinding::test_importers`] applies, and
        /// the `remove-dependency` action is not auto-fixable when the field is
        /// present.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub test_importers: Option<TestImporters>,
    } => build_unused_dependency_actions(&dep, "optionalDependencies");
}

findings! {
    /// Wire-shape envelope for an [`UnlistedDependency`] finding. Carries an
    /// `install-dependency` primary (non-auto-fixable) plus the standard
    /// `ignoreDependencies` config suppress.
    UnlistedDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: UnlistedDependency,
    } => package_actions::unlisted_dependency(&dep);

    /// Wire-shape envelope for an [`UnlistedBinary`] finding. Carries an
    /// `install-dependency` primary (non-auto-fixable) plus an `ignoreBinaries`
    /// config suppress.
    UnlistedBinaryFinding {
        /// The underlying dead-code entry.
        pub binary: UnlistedBinary,
    } => package_actions::unlisted_binary(&binary);

    /// Wire-shape envelope for a [`TypeOnlyDependency`] finding. Carries a
    /// `move-to-dev` primary plus the standard `ignoreDependencies` config
    /// suppress.
    TypeOnlyDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: TypeOnlyDependency,
    } => package_actions::type_only_dependency(&dep);

    /// Wire-shape envelope for a [`TestOnlyDependency`] finding. Carries a
    /// `move-to-dev` primary (different prose than [`TypeOnlyDependencyFinding`])
    /// plus the standard `ignoreDependencies` config suppress.
    TestOnlyDependencyFinding {
        /// The underlying dead-code entry.
        pub dep: TestOnlyDependency,
    } => package_actions::test_only_dependency(&dep);

    /// Wire-shape envelope for a [`DevDependencyInProduction`] finding. Carries a
    /// `move-to-prod` primary (the promote-side mirror of
    /// [`TestOnlyDependencyFinding`]'s `move-to-dev`) plus the standard
    /// `ignoreDependencies` config suppress.
    DevDependencyInProductionFinding {
        /// The underlying dead-code entry.
        pub dep: DevDependencyInProduction,
    } => package_actions::dev_dependency_in_production(&dep);
}

findings! {
    /// Wire-shape envelope for a [`DuplicateExport`] finding. Carries up to
    /// three actions in position-locked order: an `add-to-config` `ignoreExports`
    /// snippet for the duplicate name (only when `locations[]` carries at least
    /// one path and the name is not the `*` wildcard) followed by
    /// the `remove-duplicate` fix and the multi-location suppress.
    ///
    /// The `add-to-config` action sits at position 0 because the documented
    /// primary slot points at the safe, non-destructive path: the shadcn /
    /// Radix / bits-ui namespace-barrel case where every `index.*` reexports
    /// the directory's neighbours. The `remove-duplicate` fix stays as the
    /// secondary so consumers that pattern-match on `actions[0].type` for
    /// "primary fix" never propose deletion of an intentional barrel surface.
    DuplicateExportFinding {
        /// The underlying finding.
        pub export: DuplicateExport,
    }
    /// Build the wrapper with the `add-to-config` action's `auto_fixable`
    /// defaulting to `false`. The CLI's `build_json_with_config_fixable`
    /// path layers the actual `config_fixable` signal via
    /// [`Self::set_config_fixable`] right before serialization (the
    /// fix-applier readiness check lives in `fallow-cli::fix` and is not
    /// reachable from the analyzer layer where wrappers are first built).
    /// Embedders that build `AnalysisResults` directly and never route
    /// through the CLI's JSON path keep the conservative default.
    => source_actions::duplicate_export(&export);
}

impl DuplicateExportFinding {
    /// Update the position-0 `add-to-config` action's `auto_fixable` flag.
    /// Idempotent and a no-op when position 0 is not an `add-to-config`
    /// action (happens when the finding has no locations or the export name is
    /// `*`). Called by the
    /// CLI's JSON serializer with the result of
    /// `crate::fix::is_config_fixable` before emitting bytes.
    pub fn set_config_fixable(&mut self, fixable: bool) {
        if let Some(FindingAction::AddToConfig(action)) = self.actions.first_mut() {
            action.auto_fixable = fixable;
        }
    }
}

findings! {
    /// Wire-shape envelope for an [`UnusedCatalogEntry`] finding. Per-instance
    /// `auto_fixable` flips to `false` when `hardcoded_consumers` is non-empty or
    /// the source is not `pnpm-workspace.yaml`.
    UnusedCatalogEntryFinding {
        /// The underlying finding.
        pub entry: UnusedCatalogEntry,
    }
    /// Build the wrapper. Per-instance `auto_fixable` is `true` only when
    /// `hardcoded_consumers` is empty and the source is `pnpm-workspace.yaml`;
    /// otherwise `fallow fix` skips the entry to avoid breaking installs or
    /// applying YAML edits to Bun `package.json` catalogs.
    => package_actions::unused_catalog_entry(&entry);

    /// Wire-shape envelope for an [`EmptyCatalogGroup`] finding. Carries a
    /// `remove-empty-catalog-group` primary. YAML-sourced findings also include a
    /// YAML-comment suppress action.
    EmptyCatalogGroupFinding {
        /// The underlying finding.
        pub group: EmptyCatalogGroup,
    } => package_actions::empty_catalog_group(&group);

    /// Wire-shape envelope for an [`UnresolvedCatalogReference`] finding. The
    /// primary action at position 0 discriminates on `available_in_catalogs`:
    /// `add-catalog-entry` when the array is empty (no other catalog declares
    /// the package), or `update-catalog-reference` when at least one
    /// alternative exists. When exactly one alternative exists, the action
    /// also carries `suggested_target` so deterministic agents can land the
    /// edit without picking from a list.
    UnresolvedCatalogReferenceFinding {
        /// The underlying finding.
        pub reference: UnresolvedCatalogReference,
    }
    /// Build the wrapper. The discriminator at position 0 is the
    /// `add-catalog-entry` vs `update-catalog-reference` pick documented on
    /// the struct.
    => package_actions::unresolved_catalog_reference(&reference);

    /// Wire-shape envelope for an [`UnusedDependencyOverride`] finding. Carries
    /// a `remove-dependency-override` primary plus an `add-to-config`
    /// `ignoreDependencyOverrides` suppress scoped to the target package and
    /// declaration source.
    UnusedDependencyOverrideFinding {
        /// The underlying finding.
        pub entry: UnusedDependencyOverride,
    } => package_actions::unused_dependency_override(&entry);

    /// Wire-shape envelope for a [`MisconfiguredDependencyOverride`] finding.
    /// Carries a `fix-dependency-override` primary plus the conditional
    /// `add-to-config` `ignoreDependencyOverrides` suppress (skipped when both
    /// `target_package` and `raw_key` are empty, since the rule matcher keys on
    /// a non-empty package name).
    MisconfiguredDependencyOverrideFinding {
        /// The underlying finding.
        pub entry: MisconfiguredDependencyOverride,
    }
    /// Build the wrapper. The suppress action is omitted when neither
    /// `target_package` (set on `EmptyValue` cases) nor `raw_key` provides a
    /// non-empty package name; an `ignoreDependencyOverrides` entry with
    /// `package: ""` would be silently ignored by the config parser.
    => package_actions::misconfigured_dependency_override(&entry);
}

#[path = "output_policy.rs"]
mod output_policy;
pub use output_policy::PolicyViolationFinding;

/// Build an `ignoreDependencies` config action for a package manifest finding.
fn build_ignore_dependencies_suppress_action(package_name: &str) -> FindingAction {
    FindingAction::AddToConfig(AddToConfigAction {
        kind: AddToConfigKind::AddToConfig,
        auto_fixable: false,
        description: format!("Add \"{package_name}\" to ignoreDependencies in fallow config"),
        config_key: "ignoreDependencies".to_string(),
        value: AddToConfigValue::Scalar(package_name.to_string()),
        value_schema: Some(
            "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreDependencies/items"
                .to_string(),
        ),
    })
}

// ── The mutation gate, registered once ──────────────────────────
//
// Every finding whose reachability verdict a lost import edge can distort.
// The analysis layer stamps caveats through `set_reachability_caveats`, which
// enforces the gate on the finding's actions in the same call; every mutation
// surface reads the answer back through `may_auto_apply_mutation`.
impl_caveated_finding!(
    UnusedFileFinding,
    UnusedExportFinding,
    UnusedTypeFinding,
    UnusedEnumMemberFinding,
    UnusedClassMemberFinding,
    UnusedNamespaceMemberFinding,
    UnusedProtectedClassMemberFinding,
    UnusedFrozenObjectMemberFinding,
    UnusedStoreMemberFinding,
    UnusedDependencyFinding,
    UnusedDevDependencyFinding,
    UnusedOptionalDependencyFinding,
);

/// Gate severity of one finding after rule resolution.
///
/// It is the severity that `rules` and the matching `overrides[].rules` give
/// the finding for its path. `--fail-on-findings` raises `warn` to `error`. A
/// finding whose rule is `off` is not reported, so there is no `off` value.
/// The type is separate from the health `severity` band, which ranks a
/// finding and does not gate it.
///
/// The `fallow dead-code` findings gate fails when a finding is `error`.
/// Regression and stale baseline gates use their own inputs. The
/// `fallow audit` `new-only` gate fails only for new findings. All output
/// formats use the same exit policy. Read `exit_code` for the final result.
///
/// Complexity findings carry the same type. The `high-cyclomatic-complexity`,
/// `high-cognitive-complexity` and `high-crap-score` rules set it, and the
/// `fallow health` findings gate and the audit verdict read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum EffectiveSeverity {
    /// The finding fails the run.
    Error,
    /// The finding is reported and does not fail the run.
    Warn,
}

/// Read an optional [`EffectiveSeverity`] and treat an unknown value as absent.
///
/// A saved report from a newer version can carry a value this version does not
/// know. The renderers then use the rule-based level, as for a report without
/// the field, and the envelope still loads.
///
/// # Errors
///
/// Returns an error only when the input is not valid JSON-like data.
pub fn deserialize_effective_severity<'de, D>(
    deserializer: D,
) -> Result<Option<EffectiveSeverity>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Tolerant {
        Known(EffectiveSeverity),
        Unknown(serde::de::IgnoredAny),
    }
    Ok(match Option::<Tolerant>::deserialize(deserializer)? {
        Some(Tolerant::Known(severity)) => Some(severity),
        Some(Tolerant::Unknown(_)) | None => None,
    })
}

/// A finding wrapper that carries an [`EffectiveSeverity`].
///
/// The analysis layer writes the value one time after rule resolution. CI
/// renderers read it and fall back to the rule-level severity when it is
/// absent, for example in a saved report from an older version.
pub trait GatedFinding {
    /// The gate severity, or `None` when no value was written.
    fn effective_severity(&self) -> Option<EffectiveSeverity>;

    /// Write the gate severity.
    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>);
}

impl_gated_finding!(
    ReExportCycleFinding,
    AbsentComponentPropFinding,
    crate::results::StaleSuppression,
);

#[path = "output_dead_code_re_export_cycle.rs"]
mod output_dead_code_re_export_cycle;
pub use output_dead_code_re_export_cycle::ReExportCycleFinding;

#[path = "output_dead_code_caveat_labels.rs"]
mod output_dead_code_caveat_labels;
pub use output_dead_code_caveat_labels::{
    CAVEAT_SUFFIX_MARKER, caveat_label_for_token, caveat_labels, caveat_labels_for_tokens,
    caveat_suffix, caveat_suffix_for_tokens, description_carries_caveat,
};

#[path = "output_dead_code_confidence.rs"]
mod output_dead_code_confidence;
pub use output_dead_code_confidence::{ConfidenceReason, FindingConfidence};

#[path = "output_dead_code_test_importers.rs"]
mod output_dead_code_test_importers;
pub use output_dead_code_test_importers::{
    TEST_IMPORTERS_CAP, TEST_IMPORTERS_DEPENDENCY_NOTE, TEST_IMPORTERS_MEMBER_NOTE,
    TEST_IMPORTERS_NOTE, TestImporters,
};

/// Text of the `note` on the `remove-export` action of an unused export in a
/// form that `fallow fix` has no edit for.
pub const NO_SAFE_EXPORT_EDIT_NOTE: &str = "`fallow fix` has no edit for this export: it is an `export default` of an expression, an `export * as` namespace, or it is in a file type that fix does not edit. Remove it by hand, or suppress the finding.";

#[path = "output_dead_code_namespace_escape.rs"]
mod output_dead_code_namespace_escape;
pub use output_dead_code_namespace_escape::NamespaceEscapeFinding;
#[path = "output_dead_code_class_member.rs"]
mod output_dead_code_class_member;
#[path = "output_dead_code_test_only_export.rs"]
mod output_dead_code_test_only_export;
pub use output_dead_code_test_only_export::{LowSignalTestFinding, TestOnlyExportFinding};
#[path = "output_dead_code_missing_unique_constraint.rs"]
mod output_dead_code_missing_unique_constraint;
pub use output_dead_code_missing_unique_constraint::MissingUniqueConstraintFinding;
#[path = "output_dead_code_test_only_file.rs"]
mod output_dead_code_test_only_file;
pub use output_dead_code_test_only_file::TestOnlyFileFinding;
#[path = "output_dead_code_unconsumed_workspace_export.rs"]
mod output_dead_code_unconsumed_workspace_export;
pub use output_dead_code_unconsumed_workspace_export::UnconsumedWorkspaceExportFinding;
#[path = "output_dead_code_package_imports.rs"]
mod output_dead_code_package_imports;
pub use output_dead_code_package_imports::{
    MissingPackageTargetFinding, UnusedPackageImportFinding,
};

#[path = "output_dead_code_actions.rs"]
mod output_dead_code_actions;
use output_dead_code_actions::{
    build_duplicate_exports_ignore_rules, build_unused_dependency_actions,
};

#[cfg(test)]
#[path = "output_dead_code_caveat_tokens.rs"]
mod caveat_tokens;

/// A caveated finding must expose no automatic fix. An uncaveated finding keeps its actions.
/// The annotation pass requires an implementation of `CaveatedFinding`.
/// The tests also cover finding types that can expose automatic fixes.
#[cfg(test)]
#[path = "output_dead_code_mutation_gate.rs"]
mod mutation_gate;

// These tests pin the primary action at actions[0] for consumers that read it.
#[cfg(test)]
#[path = "output_dead_code_position_0_invariants.rs"]
mod position_0_invariants;
