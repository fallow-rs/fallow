//! Module extraction types.

use std::path::PathBuf;
use std::sync::Arc;

use oxc_span::Span;

pub use crate::complexity_contribution::{
    ComplexityContribution, ComplexityContributionKind, ComplexityMetric,
};
use crate::discover::FileId;
use crate::{inline_threshold::InlineThresholdOverrides, suppress::Suppression};
#[path = "extract_playwright_facts.rs"]
mod playwright_facts;
use playwright_facts::{
    playwright_fixture_alias_facts, playwright_fixture_definition_facts,
    playwright_fixture_type_facts, playwright_fixture_use_facts,
};

#[path = "extract_sparse.rs"]
mod sparse;
pub use sparse::*;

crate::flag_set! {
    /// Flags for [`ModuleInfo`].
    pub struct ModuleFlags {
        /// Use the configured JSX runtime.
        JSX_CONFIG,
        /// Read the complete page store.
        PAGE_STORE,
        /// Read the complete route loader result.
        ROUTE_LOADER,
        /// Whether this module uses CommonJS exports.
        HAS_CJS_EXPORTS,
        /// Whether this module declares an Angular component `templateUrl`.
        HAS_ANGULAR_COMPONENT_TEMPLATE_URL,
        /// `true` when the parser abandoned the file instead of recovering. The
        /// extracted module is then a fragment of the real one at best.
        PARSE_PANICKED,
        /// `true` when the file nests too deep to parse, so it was not parsed.
        PARSE_NESTING_TOO_DEEP,
        /// `true` when the module contains an opaque `import()` or `require()`
        /// call whose specifier cannot be resolved statically, regardless of
        /// whether its return value is used or discarded.
        HAS_OPAQUE_MODULE_LOAD,
        /// `true` when the first lines of the file mark it as generated code.
        /// The path of the file is not part of this fact.
        HAS_GENERATED_HEADER,
        /// A leading DO NOT EDIT directive for text reports.
        HAS_DO_NOT_EDIT_DIRECTIVE,
    }
}

/// Extracted module information from a single file.
///
/// The `Arc<[T]>` fields are immutable after extraction and are shared by
/// refcount with the resolver's per-file output, so the resolve/graph path
/// does not deep-copy per-file extraction payloads.
#[derive(Debug, Clone)]
pub struct ModuleInfo {
    /// Unique identifier for this file.
    pub file_id: FileId,
    /// All export declarations in this module.
    pub exports: Arc<[ExportInfo]>,
    /// All import declarations in this module.
    pub imports: Vec<ImportInfo>,
    /// All re-export declarations (e.g., `export { foo } from './bar'`).
    pub re_exports: Vec<ReExportInfo>,
    /// All dynamic `import()` calls with string literal sources.
    pub dynamic_imports: Vec<DynamicImportInfo>,
    /// Dynamic import patterns.
    pub dynamic_import_patterns: Vec<DynamicImportPattern>,
    /// All `require()` calls.
    pub require_calls: Vec<RequireCallInfo>,
    /// Static member access expressions (e.g., `Status.Active`).
    pub member_accesses: Arc<[MemberAccess]>,
    /// Typed semantic facts produced by extraction for cross-layer analysis.
    pub semantic_facts: Arc<[SemanticFact]>,
    /// Identifiers used in whole-object access patterns.
    pub whole_object_uses: Arc<[String]>,
    /// xxh3 hash of the file content for incremental caching.
    pub content_hash: u64,
    /// Number of parser diagnostics the parse of this file produced. Non-zero
    /// means imports, exports and references after the first error may be
    /// missing (`source-parse-degraded`, which never withholds a finding).
    /// Zero for non-JS extraction paths, which do not run the oxc parser.
    pub parse_error_count: u32,
    /// Inline suppression directives parsed from comments.
    pub suppressions: Vec<Suppression>,
    /// Local names of import bindings that are never referenced in this file.
    /// Populated via `oxc_semantic` scope analysis. Used at graph-build time
    /// to skip adding references for imports whose binding is never read,
    /// improving unused-export detection precision.
    pub unused_import_bindings: Vec<String>,
    /// Local import bindings that are referenced from TypeScript type positions.
    /// Used to distinguish value-namespace and type-namespace references when a
    /// module exports both `const X` and `type X`.
    pub type_referenced_import_bindings: Vec<String>,
    /// Local import bindings referenced from runtime/value positions.
    pub value_referenced_import_bindings: Vec<String>,
    /// Pre-computed byte offsets where each line starts.
    pub line_offsets: Arc<[u32]>,
    /// Per-function complexity metrics.
    pub complexity: Vec<FunctionComplexity>,
    /// Feature flag use sites.
    pub flag_uses: Vec<FlagUse>,
    /// Flag-key registries this module exports, and flag reads that name a
    /// member of an imported registry. `None` for the common module with
    /// neither.
    pub flag_registry_facts: Option<Box<FlagRegistryFacts>>,
    /// Heritage metadata for exported classes that declare `implements`.
    pub class_heritage: Vec<ClassHeritageInfo>,
    /// Exported free-function factories that provably return one class instance
    /// (`export function useApi() { return new RESTApi() }`). Origin-module proof
    /// that an exported function returns a class instance, so a cross-module
    /// `const x = useApi(); x.member` consumer can credit the returned class.
    /// See issue #1441 (Part A).
    pub exported_factory_returns: Arc<[FactoryReturnExport]>,
    /// Exported factories that return an OBJECT LITERAL whose property values are
    /// class instances (`export function createUi() { return { orders: factory.ordersPage } }`).
    /// Each entry maps a dotted property path (`orders`, `invoke.dashboard`) to the
    /// returned class's local name within the factory module, so a cross-module
    /// `const ui = createUi(); ui.orders.member` consumer can credit the class. Names
    /// are local to this module; resolution is deferred to analyze time. See issue #1858.
    pub exported_factory_return_object_shapes: Arc<[FactoryReturnObjectShapeExport]>,
    /// Named-type property types declared by this module's top-level interfaces
    /// and type-literal aliases (`interface Opts { c: OptDep }`). Names are
    /// local to this module; resolution is deferred to analyze time. Consumed
    /// by the `unused-class-member` typed-property-hop join and the Playwright
    /// fixture-type resolution. See issue #1785.
    pub type_member_types: Arc<[TypeMemberTypeEntry]>,
    /// Local type-capable declarations.
    pub local_type_declarations: Vec<LocalTypeDeclaration>,
    /// Type references in exported public signatures.
    pub public_signature_type_references: Vec<PublicSignatureTypeReference>,
    /// Aliases of namespace imports re-exported through an object literal.
    pub namespace_object_aliases: Vec<NamespaceObjectAlias>,
    /// Statically flattenable callee paths invoked in this module, one entry
    /// per path and form with the start of every site. Consumed by
    /// `boundaries.calls.forbidden`, `banned-call` and `banned-effect`.
    /// Captured unconditionally because extraction is config-blind; each path
    /// string is stored once, and each extra site costs 4 bytes.
    pub callee_uses: Vec<CalleeUse>,
    /// Per-call references to actual runtime ESM import bindings.
    pub imported_call_sites: Arc<[ImportedCallSite]>,
    /// Value references to runtime ESM import bindings that are not admitted
    /// call sites, plus admitted calls that initialize a top-level declarator.
    /// Sorted by `span_start`. Read by `fallow trace --dependency`.
    pub import_binding_references: Arc<[ImportBindingReference]>,
    /// Top-level call declarators, the default export call, and the type
    /// references that can forge a proof. Read by proof producer rules.
    /// `None` when the module has none of these facts.
    pub proof_facts: Option<Box<ProofFacts>>,
    /// How TypeScript treats this file's top-level declarations in the global
    /// scope. Captured only by JS/TS extraction; [`DeclarationScope::Module`]
    /// for every other module.
    pub declaration_scope: DeclarationScope,
    /// Raw `path` values of `/// <reference path="..." />` directives in this
    /// file, in source order. A declaration file named by one stays an entry
    /// point. Captured only by JS/TS extraction.
    pub triple_slash_reference_paths: Box<[String]>,
    /// Local names of import bindings that ARE referenced somewhere in this file
    /// (script value/type position OR template/markup). The complement of
    /// `unused_import_bindings` among `imports`. Derived by
    /// `prepare_analysis_facts` while both source vectors are still present, so
    /// it remains readable after the owned release path clears them. It is never
    /// cached and is recomputed on every cache load. Consumed by the
    /// `unrendered-component` detector to credit a
    /// Vue/Svelte SFC that some file actually imports-and-uses, distinguishing it
    /// from a component reachable only through a barrel re-export.
    pub referenced_import_bindings: Vec<String>,
    /// Cached framework-neutral component input contracts and inspected callers.
    pub component_contracts: Option<Box<ComponentContractFacts>>,
    /// Low-signal test cases. `None` when the file declares no test, and when
    /// the run does not read these facts.
    pub test_signals: Option<Box<TestSignalFacts>>,
    /// Create calls that depend on a read of the same table. `None` when the
    /// file has no such call, and when the run does not read these facts.
    pub checked_creates: Option<Box<[CheckedCreate]>>,
    /// Effect layer, tagged error and `catchTag` facts. Set only for a module
    /// that imports `effect` or an `@effect/*` package.
    pub effect_facts: Option<Box<EffectFacts>>,
    /// Parameter contracts of module-scope functions, direct calls of
    /// admitted callees and escapes of local functions. `None` when the
    /// module has none of these facts.
    pub function_contracts: Option<Box<FunctionContractFacts>>,
    /// Optional sink and taint analysis data.
    pub security_facts: Option<Box<SecurityFacts>>,
    /// Directives and client or server boundary data.
    pub boundary_facts: Option<Box<BoundaryFacts>>,
    /// Angular declarations and template references.
    pub angular_facts: Option<Box<AngularFacts>>,
    /// Component declarations, injection keys and Svelte events.
    pub sfc_facts: Option<Box<SfcComponentFacts>>,
    /// Custom elements and icon references.
    pub template_facts: Option<Box<TemplateFacts>>,
    /// Route loader keys and access patterns.
    pub loader_facts: Option<Box<RouteLoaderFacts>>,
    /// React components, hooks and render edges.
    pub react_facts: Option<Box<ReactFacts>>,
    /// Stylesheet URLs and auto-import candidates.
    pub resolver_facts: Option<Box<ResolverExtras>>,
    /// Suppression diagnostics and threshold overrides.
    pub suppression_extras: Option<Box<SuppressionExtras>>,
    /// Package references and command invocations.
    pub package_facts: Option<Box<PackageFacts>>,
    /// Script properties and derived loader access flags.
    pub module_flags: ModuleFlags,
}

impl ModuleInfo {
    /// Whether the module uses CommonJS exports.
    #[must_use]
    pub const fn has_cjs_exports(&self) -> bool {
        self.module_flags.contains(ModuleFlags::HAS_CJS_EXPORTS)
    }

    /// Whether an Angular component declares a template URL.
    #[must_use]
    pub const fn has_angular_component_template_url(&self) -> bool {
        self.module_flags
            .contains(ModuleFlags::HAS_ANGULAR_COMPONENT_TEMPLATE_URL)
    }

    /// Whether the module contains an opaque dynamic `import()` or `require()`
    /// call, regardless of whether its return value is used or discarded.
    #[must_use]
    pub const fn has_opaque_module_load(&self) -> bool {
        self.module_flags
            .contains(ModuleFlags::HAS_OPAQUE_MODULE_LOAD)
    }

    /// Whether the first lines of this file mark it as generated code.
    #[must_use]
    pub const fn has_generated_header(&self) -> bool {
        self.module_flags
            .contains(ModuleFlags::HAS_GENERATED_HEADER)
    }

    /// Whether the parser stopped before it could finish the file.
    #[must_use]
    pub const fn parse_panicked(&self) -> bool {
        self.module_flags.contains(ModuleFlags::PARSE_PANICKED)
    }

    /// Whether the nesting limit prevented parsing.
    #[must_use]
    pub const fn parse_nesting_too_deep(&self) -> bool {
        self.module_flags
            .contains(ModuleFlags::PARSE_NESTING_TOO_DEEP)
    }

    /// A fully-zeroed `ModuleInfo` for the given file.
    ///
    /// Fixture builders and non-JS extraction paths start from this and set
    /// only the fields they care about via struct-update syntax:
    /// `ModuleInfo { exports: vec![..], ..ModuleInfo::empty(file_id) }`.
    #[must_use]
    pub fn empty(file_id: FileId) -> Self {
        Self {
            file_id,
            exports: Arc::default(),
            imports: Vec::new(),
            re_exports: Vec::new(),
            dynamic_imports: Vec::new(),
            dynamic_import_patterns: Vec::new(),
            require_calls: Vec::new(),
            member_accesses: Arc::default(),
            semantic_facts: Arc::default(),
            whole_object_uses: Arc::default(),
            content_hash: 0,
            parse_error_count: 0,
            suppressions: Vec::new(),
            unused_import_bindings: Vec::new(),
            type_referenced_import_bindings: Vec::new(),
            value_referenced_import_bindings: Vec::new(),
            line_offsets: Arc::default(),
            module_flags: ModuleFlags::default(),
            security_facts: None,
            boundary_facts: None,
            angular_facts: None,
            sfc_facts: None,
            template_facts: None,
            loader_facts: None,
            react_facts: None,
            resolver_facts: None,
            suppression_extras: None,
            package_facts: None,
            complexity: Vec::new(),
            flag_uses: Vec::new(),
            flag_registry_facts: None,
            class_heritage: Vec::new(),
            exported_factory_returns: Arc::default(),
            exported_factory_return_object_shapes: Arc::default(),
            type_member_types: Arc::default(),
            local_type_declarations: Vec::new(),
            public_signature_type_references: Vec::new(),
            namespace_object_aliases: Vec::new(),
            callee_uses: Vec::new(),
            imported_call_sites: Arc::default(),
            import_binding_references: Arc::default(),
            proof_facts: None,
            declaration_scope: DeclarationScope::Module,
            triple_slash_reference_paths: Box::default(),
            referenced_import_bindings: Vec::new(),
            component_contracts: None,
            test_signals: None,
            checked_creates: None,
            effect_facts: None,
            function_contracts: None,
        }
    }

    /// Derive compact detector facts from resolution payload before sharing.
    ///
    /// Shared analysis sessions keep the source payload for later graph runs,
    /// but detectors still require the same derived facts that the owned
    /// release path computes before clearing that payload.
    #[doc(hidden)]
    pub fn prepare_analysis_facts(&mut self) {
        // The analyze-layer `unrendered-component` detector needs the compact
        // complement of imports and unused bindings after resolution.
        self.referenced_import_bindings = self
            .imports
            .iter()
            .map(|import| import.local_name().to_owned())
            .filter(|name| !name.is_empty() && !self.unused_import_bindings.contains(name))
            .collect();
        self.referenced_import_bindings.sort_unstable();
        self.referenced_import_bindings.dedup();

        // The `unused-load-data-key` detector needs the project-wide signal
        // after `whole_object_uses` is released from owned artifacts.
        let page_store = self
            .whole_object_uses
            .iter()
            .any(|name| name == "page.data" || name == "$page.data");
        let route_loader = self
            .whole_object_uses
            .iter()
            .any(|name| name == "$fallow.routeLoaderData");
        self.module_flags.set_loader_uses(page_store, route_loader);
    }

    /// Release extraction payload that resolution has already copied into the graph.
    ///
    /// This keeps fields needed by analysis, health, security, LSP, coverage,
    /// and hash drift checks, while dropping vectors that otherwise duplicate
    /// data owned by `ResolvedModule` or already credited into the module graph.
    pub fn release_resolution_payload(&mut self) {
        self.prepare_analysis_facts();
        Self::release_vec(&mut self.dynamic_imports);
        Self::release_vec(&mut self.require_calls);
        self.update_package_facts(|facts| {
            facts.package_path_references = Box::default();
            facts.type_package_references = Box::default();
            facts.bin_path_references = Box::default();
            facts.style_preprocessor_packages = Box::default();
        });
        Self::release_arc_slice(&mut self.whole_object_uses);
        Self::release_arc_slice(&mut self.import_binding_references);
        self.proof_facts = None;
        Self::release_vec(&mut self.unused_import_bindings);
        Self::release_vec(&mut self.type_referenced_import_bindings);
        Self::release_vec(&mut self.value_referenced_import_bindings);
        Self::release_vec(&mut self.namespace_object_aliases);
        self.update_resolver_facts(|facts| Self::release_vec(&mut facts.auto_import_candidates));
    }

    /// Release resolution-only and inactive-detector payload before dead-code
    /// detectors run on an unshared module slice.
    pub fn release_post_resolution_payload(&mut self, keep: PostResolutionKeep) {
        if self.referenced_import_bindings.is_empty() && !self.imports.is_empty() {
            self.prepare_analysis_facts();
        } else if !self.whole_object_uses.is_empty() {
            let page_store = self.has_page_data_store_whole_use()
                || self
                    .whole_object_uses
                    .iter()
                    .any(|name| name == "page.data" || name == "$page.data");
            let route_loader = self.has_route_loader_data_whole_use()
                || self
                    .whole_object_uses
                    .iter()
                    .any(|name| name == "$fallow.routeLoaderData");
            self.module_flags.set_loader_uses(page_store, route_loader);
        }
        if !keep.contains(PostResolutionKeep::DYNAMIC_IMPORTS) {
            Self::release_vec(&mut self.dynamic_imports);
        }
        if !keep.contains(PostResolutionKeep::REQUIRE_CALLS) {
            Self::release_vec(&mut self.require_calls);
        }
        if !keep.contains(PostResolutionKeep::PROOF_FACTS) {
            self.proof_facts = None;
        }
        if !keep.contains(PostResolutionKeep::COMPLEXITY) {
            Self::release_vec(&mut self.complexity);
        }
        if !keep.contains(PostResolutionKeep::SECURITY_FACTS) {
            self.security_facts = None;
        }
        Self::release_vec(&mut self.flag_uses);
        self.flag_registry_facts = None;
        self.update_package_facts(|facts| {
            // `type_package_references` stays: the class member pass reads the
            // module augmentations of the project.
            facts.package_path_references = Box::default();
            facts.bin_path_references = Box::default();
            facts.style_preprocessor_packages = Box::default();
        });
        Self::release_arc_slice(&mut self.whole_object_uses);
        if !keep.contains(PostResolutionKeep::IMPORT_BINDING_REFERENCES) {
            Self::release_arc_slice(&mut self.import_binding_references);
        }
        Self::release_vec(&mut self.unused_import_bindings);
        Self::release_vec(&mut self.type_referenced_import_bindings);
        Self::release_vec(&mut self.value_referenced_import_bindings);
        Self::release_vec(&mut self.namespace_object_aliases);
        self.update_resolver_facts(|facts| Self::release_vec(&mut facts.auto_import_candidates));
    }

    fn release_vec<T>(values: &mut Vec<T>) {
        *values = Vec::new();
    }

    /// Drop this module's refcount; the allocation itself is freed only once
    /// the sharing `ResolvedModule` releases its clone too.
    fn release_arc_slice<T>(values: &mut Arc<[T]>) {
        *values = Arc::default();
    }
}

crate::flag_set! {
    /// Optional `ModuleInfo` fields to retain after resolution when an active
    /// dead-code detector still reads them.
    pub struct PostResolutionKeep {
        /// Policy rules or virtual-module providers read `dynamic_imports`.
        DYNAMIC_IMPORTS,
        /// Policy rules, security rules, or virtual-module providers read `require_calls`.
        REQUIRE_CALLS,
        /// Policy rules read `proof_facts`.
        PROOF_FACTS,
        /// `thin-wrapper` rules read `complexity`.
        COMPLEXITY,
        /// Security rules read `security_facts`.
        SECURITY_FACTS,
        /// `constant-parameter`, `unused-return-key` and `unused-argument-key` rules
        /// read `import_binding_references`.
        IMPORT_BINDING_REFERENCES,
    }
}

#[path = "extract_sink_values.rs"]
mod sink_values;
pub use sink_values::{SecurityUrlShape, SinkCallOptions, SinkLiteralValue, SinkObjectProperty};
#[path = "extract_env.rs"]
mod env;
pub use env::*;
#[path = "extract_security.rs"]
mod security;
pub use security::*;

/// One alias entry tying an exported object's dotted property path to a namespace import.
#[derive(Debug, Clone)]
pub struct NamespaceObjectAlias {
    /// Canonical export name.
    pub via_export_name: String,
    /// Dotted suffix of the property path relative to the export.
    pub suffix: String,
    /// Local name of the namespace import.
    pub namespace_local: String,
}

/// Compute a table of line-start byte offsets from source text.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "source files are practically < 4GB"
)]
pub fn compute_line_offsets(source: &str) -> Vec<u32> {
    let mut offsets = vec![0u32];
    for (i, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            debug_assert!(
                u32::try_from(i + 1).is_ok(),
                "source file exceeds u32::MAX bytes: line offsets would overflow"
            );
            offsets.push((i + 1) as u32);
        }
    }
    offsets
}

/// Convert a byte offset to a 1-based line number and 0-based byte column.
///
/// `line_offsets` comes from [`compute_line_offsets`]: it starts at 0 and is
/// sorted. A list of another shape gives a clamped position and no panic.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "line count is bounded by source size"
)]
pub fn byte_offset_to_line_col(line_offsets: &[u32], byte_offset: u32) -> (u32, u32) {
    let line_idx = match line_offsets.binary_search(&byte_offset) {
        Ok(idx) => idx,
        Err(idx) => idx.saturating_sub(1),
    };
    let line = line_idx as u32 + 1;
    let line_start = line_offsets.get(line_idx).copied().unwrap_or(0);
    (line, byte_offset.saturating_sub(line_start))
}

/// True when `name` identifies a synthetic template-family complexity unit:
/// the per-file `<template>` unit every framework template scanner emits, or a
/// Svelte `<snippet:NAME>` unit. These units are exercised only through their
/// component, carry no directly measurable test coverage, and are therefore
/// excluded from the CRAP dimension. The `<component>` rollup is NOT part of
/// this family: it is an aggregate over class + template findings, not an
/// extracted unit.
#[must_use]
pub fn is_synthetic_template_unit(name: &str) -> bool {
    name == "<template>" || name.starts_with("<snippet:")
}

/// Placeholder name of a function expression that has no name from its
/// declaration, its binding, a key, or its call context.
pub const ANONYMOUS_FUNCTION_NAME: &str = "<anonymous>";

/// Placeholder name of an arrow function that has no name from its binding, a
/// key, or its call context.
pub const ANONYMOUS_ARROW_NAME: &str = "<arrow>";

/// True when `name` is the placeholder of a function without a name. Two
/// functions that share a placeholder are not the same function.
#[must_use]
pub fn is_anonymous_function_name(name: &str) -> bool {
    name == ANONYMOUS_FUNCTION_NAME || name == ANONYMOUS_ARROW_NAME
}

/// Emitted name of the synthetic module-scope complexity unit.
pub const MODULE_UNIT_NAME: &str = "<module>";

/// True when `name` identifies the synthetic per-file module-scope unit.
///
/// Extraction pushes one root frame per program so decision points outside
/// every function (an environment guard, a top-level `??` / `||` default, an
/// `?.` access on a config object) are counted instead of silently dropped.
/// The unit is emitted only when it actually branches, and it is
/// aggregate-only: it feeds vital signs, file scores, and branching
/// conservation, and never becomes a user-facing finding. "Extract a helper"
/// is not advice that applies to module scope, so the unit reports the
/// quantity without asking anyone to act on it.
///
/// Deliberately NOT part of [`is_synthetic_template_unit`]. That predicate
/// carries template-family CRAP, suppression, and display semantics, and
/// [`FileBranching::from_units`] filters on it: folding `<module>` in would
/// exclude module-scope branching from the branching totals, which is the
/// blind spot this unit exists to close.
#[must_use]
pub fn is_synthetic_module_unit(name: &str) -> bool {
    name == MODULE_UNIT_NAME
}

#[path = "extract_function_metrics.rs"]
mod function_metrics;
pub use function_metrics::*;

#[path = "extract_css_analytics.rs"]
mod css_analytics;
pub use css_analytics::*;

#[path = "extract_flags.rs"]
mod flags;
pub use flags::*;

/// The runtime mechanism used to load a module.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
#[repr(u8)]
pub enum ModuleLoadMechanism {
    /// ECMAScript module loading through imports, re-exports, or import globs.
    EsModule = 0,
    /// CommonJS module loading through `require()` or `require.context`.
    CommonJsRequire = 1,
}

#[path = "extract_load_kind.rs"]
mod load_kind;
pub use load_kind::ImportLoadKind;

/// Visibility tag from JSDoc/TSDoc comments that suppresses unused-export detection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum VisibilityTag {
    /// No visibility tag present.
    #[default]
    None = 0,
    /// `@public` or `@api public` -- part of the public API surface.
    Public = 1,
    /// `@internal` -- exported for internal use (sister packages, build tools).
    Internal = 2,
    /// `@beta` -- public but unstable, may change without notice.
    Beta = 3,
    /// `@alpha` -- early preview, may change drastically without notice.
    Alpha = 4,
    /// `@expected-unused` -- intentionally unused, should warn when it becomes used.
    ExpectedUnused = 5,
}

impl VisibilityTag {
    /// Whether this tag permanently suppresses unused-export detection.
    /// `ExpectedUnused` is handled separately (conditionally suppresses,
    /// reports stale when the export becomes used).
    pub const fn suppresses_unused(self) -> bool {
        matches!(
            self,
            Self::Public | Self::Internal | Self::Beta | Self::Alpha
        )
    }

    /// For serde `skip_serializing_if`.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// How TypeScript treats a file's top-level declarations in the global scope.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
pub enum DeclarationScope {
    /// A module file with no top-level `declare global` or string-named
    /// `declare module` block, or a non-JS/TS file.
    #[default]
    Module,
    /// A module file with a top-level `declare global` or string-named
    /// `declare module` block, or a script file that is empty or contains
    /// runtime statements or directives.
    Global,
    /// A script file (no top-level import or export) with no directives or
    /// runtime statements and at least one ambient or global type declaration.
    AmbientScript,
}

impl DeclarationScope {
    /// `true` when TypeScript reads the file as adding to the global scope.
    ///
    /// A declaration file (`.d.ts`, `.d.mts`, `.d.cts`) with this property
    /// stays seeded as an entry point.
    #[must_use]
    pub const fn has_global_declarations(self) -> bool {
        !matches!(self, Self::Module)
    }

    /// `true` when the file is a pure ambient or global-type script with no
    /// top-level imports, exports, directives, or runtime statements.
    #[must_use]
    pub const fn is_ambient_script(self) -> bool {
        matches!(self, Self::AmbientScript)
    }
}

#[path = "extract_export.rs"]
mod export;
pub use export::ExportInfo;

#[path = "extract_class_heritage.rs"]
mod class_heritage;
pub use class_heritage::ClassHeritageInfo;

/// One resolved property of an object-literal factory return: a dotted property
/// path mapped to the class the value at that path is an instance of.
///
/// `return { invoke: { orders: factory.ordersPage } }` records
/// `{ property_path: "invoke.orders", class_local_name: "OrdersPage" }`. The class
/// name is the factory module's own LOCAL name, resolved at analyze time through the
/// factory module's imports to the real class export. See issue #1858.
#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
    PartialEq,
    Eq,
)]
pub struct FactoryReturnObjectProperty {
    /// Dotted property path from the returned object literal (`orders`, `invoke.orders`).
    pub property_path: String,
    /// The property value's class local name within the factory module.
    pub class_local_name: String,
}

/// An exported factory function that returns an object literal whose property
/// values are class instances, joined to its public export name.
///
/// A cross-module `const ui = createUi(); ui.orders.member` consumer emits a
/// `FactoryReturnObjectPropertyAccess` fact; the analyze layer resolves `export_name`
/// through the consumer's imports to this module, matches `property_path`, and credits
/// `member` on the resolved class (gated on it being a class with members). See issue #1858.
#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
    PartialEq,
    Eq,
)]
pub struct FactoryReturnObjectShapeExport {
    /// Public export name (honors `export { createUi as createOrdersUi }`).
    pub export_name: String,
    /// Resolved `(property_path -> class_local_name)` entries for the returned literal.
    pub properties: Box<[FactoryReturnObjectProperty]>,
}

/// A module-scope declaration that can be used as a TypeScript type.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct LocalTypeDeclaration {
    /// Local declaration name.
    pub name: String,
    /// Declaration identifier span.
    #[serde(serialize_with = "serialize_span")]
    pub span: Span,
}

/// A reference from an exported symbol's public signature to a type name.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct PublicSignatureTypeReference {
    /// Exported symbol whose signature contains the reference.
    pub export_name: String,
    /// Referenced type name. Qualified names are reduced to their root identifier.
    pub type_name: String,
    /// Reference span.
    #[serde(serialize_with = "serialize_span")]
    pub span: Span,
    /// True when the reference comes from a `satisfies` clause. The clause
    /// checks the value but does not change the exported type, so the type is
    /// in use but is not a private type leak.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_satisfies: bool,
}

/// A member of an enum, class, or namespace.
#[derive(Debug, Clone, serde::Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The JSON format defines separate fields for these values"
)]
pub struct MemberInfo {
    /// Member name.
    pub name: String,
    /// The kind of member (enum, class method/property, or namespace member).
    pub kind: MemberKind,
    /// Source span of the member declaration.
    #[serde(serialize_with = "serialize_span")]
    pub span: Span,
    /// Whether this member has decorators (e.g., `@Column()`, `@Inject()`).
    /// Decorated members are used by frameworks at runtime and should not be
    /// flagged as unused class members, unless every decorator on the member
    /// is opted out via `FallowConfig.ignore_decorators`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_decorator: bool,
    /// Full dotted path of each decorator on this member, in source order.
    /// `@step("x")` stores `"step"`; `@ns.foo` stores `"ns.foo"`. Empty for
    /// undecorated members, Angular signal-initializer properties (which set
    /// `has_decorator` without a literal decorator AST node), and decorators
    /// whose expression is not an identifier ladder (the entry is the empty
    /// string in that case, treated as never-matching by the predicate).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decorator_names: Vec<String>,
    /// True for a static method that returns a new instance of its class
    /// (`return new this()`, `return new C()`, or a declared return type `C`).
    /// Member accesses on the call result credit the class (#346, #387).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_instance_returning_static: bool,
    /// True for an instance method whose call result is an instance of the
    /// same class: the declared return type names the class, or the body ends
    /// with `return this`. The analysis walks fluent chains
    /// (`Class.factory().setX().setY()`) only through these methods (#387).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_self_returning: bool,
    /// Root identifier of the class `extends` expression, set only when the
    /// member has the `override` modifier: `Container` in
    /// `extends Container<Env>`, `Schema` in `extends Schema.TaggedError<E>()(...)`.
    /// The analysis credits the member when this root names code outside the
    /// project, because that code calls the overridden member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_base: Option<String>,
    /// True for a class member with the TypeScript `protected` modifier. Only
    /// the `unused-protected-class-member` rule checks these members. Every
    /// other consumer that checks class members skips them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_protected: bool,
    /// True for a `static` class member, which code with the class value reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_static: bool,
    /// True for `dispose` when the class declares `[Symbol.dispose]` or `[Symbol.asyncDispose]`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pairs_with_symbol_dispose: bool,
    /// True for declaration-only class members (`declare class` members, `abstract`
    /// methods/properties, and bodyless method signatures with no implementation).
    /// These declare type or subclass contracts rather than concrete implementations.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_declaration_only: bool,
}

/// The kind of member.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    /// A TypeScript enum member.
    EnumMember,
    /// A class method.
    ClassMethod,
    /// A class property.
    ClassProperty,
    /// A member exported from a TypeScript namespace.
    NamespaceMember,
    /// A member declared by a store object (Pinia `state` / `getters` /
    /// `actions` key, or a setup-store returned key). Cross-graph dead-member
    /// detection: a store member never accessed by any consumer project-wide.
    StoreMember,
    /// A static key of an exported `Object.freeze({ ... })` literal map.
    FrozenObjectMember,
}

/// A static member access expression (e.g., `Status.Active`, `MyClass.create()`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, bitcode::Encode, bitcode::Decode)]
pub struct MemberAccess {
    /// The identifier being accessed (the import name).
    pub object: String,
    /// The member being accessed.
    pub member: String,
}

/// Direct export declarations that TypeScript treats as one merged symbol.
///
/// Spans identify the exact declaration slots without conflating unrelated
/// type/value declarations that happen to share a name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeclarationMergeFact {
    /// Identifier spans for the declarations in this merge group.
    pub export_spans: Vec<(u32, u32)>,
}

/// A default import binding consumed outside a statically known member access.
///
/// Resolution decides whether the target is an object-shaped module such as a
/// CSS Module or a proven static CommonJS object map. Keeping this fact
/// target-agnostic lets aliases and extensionless specifiers use the resolved
/// target path without broadening ordinary default-import behavior.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DefaultImportWholeObjectUseFact {
    /// Local binding name in the importing module.
    pub local_name: String,
}

#[path = "extract_semantic.rs"]
mod semantic;
pub use semantic::{
    AsyncStaticFactoryFact, DecoratorMetadataReferenceFact, ExportedFactoryPassThroughFact,
    ForwardOnlyImportBindingFact, OuterClientWriteFact, SemanticFact, StaticFactoryReadFact,
    SvelteInstanceScriptFact, WorkerScriptUrlFact,
};

pub use crate::extract_namespace_member_uses::{HolderValueFact, NamespaceMemberUseFact};

/// A static member name that a runtime probe checks on an untyped value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemberNameProbeFact {
    /// The probed member name.
    pub name: String,
}

/// Deferred class provenance owned by the module declaring an object factory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum FactoryPropertySource {
    /// A property path through a named type in the factory's module.
    TypedProperty {
        /// Named receiver type in the producer module.
        type_name: String,
        /// Remaining path through the receiver type.
        property_path: String,
    },
    /// A synchronous function call in the factory's module.
    FunctionReturn {
        /// Function binding in the producer module.
        callee_name: String,
    },
    /// A proven instance-returning static class method.
    StaticFactoryReturn {
        /// Class binding in the producer module.
        callee_object: String,
        /// Statically named instance-returning method.
        callee_method: String,
    },
    /// A class proven in the object factory's own module.
    LocalClass {
        /// Local class binding resolved relative to the factory module.
        class_local_name: String,
    },
    /// Return of the callback at this ordinal in the proven helper declaration.
    CallbackParameterReturn {
        /// Zero-based formal parameter ordinal.
        parameter_index: u32,
    },
}

/// Callback-origin member use, joined with the callee module's property source.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CallbackFactoryPropertyAccessFact {
    /// Callee import binding in the caller module.
    pub callee_name: String,
    /// Static export selected from a namespace import, if present.
    pub callee_member: Option<String>,
    /// Requested path in the wrapper's returned value.
    pub property_path: String,
    /// Requested member on the callback result.
    pub member: String,
    /// A property write permits only the canonical Vue getter contract.
    pub vue_only: bool,
    /// Ordinary assigned value, ignored by a canonical Vue setter contract.
    pub assigned_class: Option<String>,
    /// Callback ordinal and class origin interpreted in the caller module.
    pub arguments: Vec<CallbackFactoryArgument>,
}

/// Proven callback result owned by a factory consumer's module.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CallbackFactoryArgument {
    /// Zero-based actual argument ordinal.
    pub parameter_index: u32,
    /// Class binding resolved in the consumer module.
    pub class_local_name: String,
    /// This argument is an options object with a proven `get` callback.
    pub getter: bool,
    /// No mutable capture makes a lazy invocation select another class.
    pub lazy_safe: bool,
}

/// An exported object factory's deferred property receiver.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FactoryReturnObjectPropertySourceFact {
    /// Public factory export name.
    pub factory_export_name: String,
    /// Path within the returned object, separate from any source property path.
    pub property_path: String,
    /// Names interpreted relative to this fact's owning module.
    pub source: FactoryPropertySource,
}

/// The load kind of the dynamic imports or patterns that start at `span_start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportLoadKindOverrideFact {
    /// Byte offset of the call or `new` expression that records the edge.
    pub span_start: u32,
    /// The load kind of every edge that the expression records.
    pub kind: ImportLoadKind,
}

/// The Module Federation runtime function that a call names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum FederationRuntimeCall {
    /// `registerRemotes([{ name, entry }])`.
    RegisterRemotes,
    /// `loadRemote('remote/module')`.
    LoadRemote,
    /// `init({ remotes: [{ name, entry }] })`.
    /// Appended because bitcode encodes enum variants by ordinal.
    Init,
    /// `createInstance({ remotes: [{ name, entry }] })`.
    CreateInstance,
}

impl FederationRuntimeCall {
    /// The function name as the source writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RegisterRemotes => "registerRemotes",
            Self::LoadRemote => "loadRemote",
            Self::Init => "init",
            Self::CreateInstance => "createInstance",
        }
    }
}

/// One remote that a Module Federation runtime call names.
///
/// `remote` is the remote alias when the argument is a static literal, and
/// `None` when the call receives a value that static analysis cannot read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FederationRuntimeRemoteFact {
    /// The runtime function the call names.
    pub call: FederationRuntimeCall,
    /// The remote alias the call names, or `None` for a non-literal argument.
    pub remote: Option<String>,
}

#[path = "extract_semantic_view.rs"]
mod semantic_view;
pub use semantic_view::*;

#[path = "extract_member_facts.rs"]
mod member_facts;
pub use member_facts::*;

#[path = "extract_components.rs"]
mod components;
pub use components::*;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde serialize_with requires &T"
)]
fn serialize_span<S: serde::Serializer>(span: &Span, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(Some(2))?;
    map.serialize_entry("start", &span.start)?;
    map.serialize_entry("end", &span.end)?;
    map.end()
}

/// Export identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ExportName {
    /// A named export (e.g., `export const foo`).
    Named(String),
    /// The default export.
    Default,
}

impl ExportName {
    /// Compare against a string without allocating (avoids `to_string()`).
    #[must_use]
    pub fn matches_str(&self, s: &str) -> bool {
        match self {
            Self::Named(n) => n == s,
            Self::Default => s == "default",
        }
    }
}

impl std::fmt::Display for ExportName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Named(n) => write!(f, "{n}"),
            Self::Default => write!(f, "default"),
        }
    }
}

#[path = "extract_import.rs"]
mod import;
pub use import::{ImportInfo, StyleImport};

/// How a symbol is imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ImportedName<S = String> {
    /// A named import (e.g., `import { foo }`).
    Named(S),
    /// A default import (e.g., `import React`).
    Default,
    /// A namespace import (e.g., `import * as utils`).
    Namespace,
    /// A side-effect import (e.g., `import './styles.css'`).
    SideEffect,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ExportInfo>() == 48);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ImportInfo>() == 72);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ExportName>() == 24);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ImportedName>() == 24);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<MemberAccess>() == 48);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SemanticFact>() == 80);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SinkSite>() == 224);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ModuleInfo>() == 752);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ImportBindingReference>() == 64);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<TypeMemberTypeEntry>() == 72);

#[path = "extract_re_export.rs"]
mod re_export;
pub use re_export::ReExportInfo;

#[path = "extract_dynamic_pattern.rs"]
mod dynamic_pattern;
pub use dynamic_pattern::DynamicImportPattern;

#[path = "extract_dynamic_import.rs"]
mod dynamic_import;
pub use dynamic_import::{DynamicImportInfo, scope_script_local, source_local_name};

/// A `require()` call.
#[derive(Debug, Clone)]
pub struct RequireCallInfo {
    /// The require specifier.
    pub source: String,
    /// Source span of the `require()` call.
    pub span: Span,
    /// Span of the string-literal argument with quotes (`'./x'`), which anchors an
    /// `unresolved-import` diagnostic. `Span::default()` for a non-literal argument.
    pub source_span: Span,
    /// Names destructured from the `require()` result.
    pub destructured_names: Vec<String>,
    /// The `(key, local)` pair of each destructured identifier property:
    /// `const { exec: run } = require(...)` gives `("exec", "run")`.
    pub destructured_locals: Vec<(String, String)>,
    /// The local variable name for `const x = require(...)`.
    pub local_name: Option<String>,
    /// `true` for `import type X = require('...')`, the one require spelling
    /// TypeScript erases entirely: the emitted JavaScript contains no
    /// `require` call, so the target is a type-space reference and never a
    /// runtime dependency. Always `false` for `const x = require(...)`, which
    /// has no type-only spelling. Read by dependency classification so a
    /// type-only devDependency is not reported as production usage.
    pub is_type_only: bool,
}

/// Result of parsing all files, including incremental cache statistics.
pub struct ParseResult {
    /// Extracted module information for all successfully parsed files.
    pub modules: Vec<ModuleInfo>,
    /// Files discovered with stable IDs but unreadable by the parser.
    pub read_failures: Vec<SourceReadFailure>,
    /// Files whose extracted modules may be incomplete because of parse diagnostics.
    /// Analysis keeps findings visible and attaches caveats to affected findings.
    pub parse_degradations: Vec<SourceParseDegradation>,
    /// Number of files whose parse results were loaded from cache (unchanged).
    pub cache_hits: usize,
    /// Number of files that required a full parse (new or changed).
    pub cache_misses: usize,
    /// Summed wall-clock time of the actual AST parses across all rayon workers.
    pub parse_cpu_ms: f64,
    /// Files whose bytes were read from disk: every parse, plus every cache
    /// hit that had to compare the content hash.
    pub files_read: u64,
    /// Bytes of source read from disk across all files.
    pub source_bytes_read: u64,
    /// Source bytes that the CSS comment mask read across all parsed files.
    pub css_masked_bytes: u64,
    /// Files that the cache served from their metadata alone, without a read
    /// of the source, sorted by id. The stored fingerprint of each equals the
    /// metadata that the parse read, so a cache writer can keep it.
    pub metadata_hits: Vec<FileId>,
}

/// A discovered source that could not be read as UTF-8 text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReadFailure {
    /// Stable discovery identity retained even though no module was produced.
    pub file_id: FileId,
    /// Absolute discovered source path.
    pub path: PathBuf,
    /// Underlying filesystem or UTF-8 decoding error.
    pub error: String,
}

/// A discovered source that was read but did not parse cleanly.
///
/// The module it produced is still analyzed: dropping it would turn one broken
/// file into project-wide silence. The point of carrying the degradation is
/// that the imports the file failed to parse credited nothing, so its targets
/// can be reported as unused with full confidence unless a consumer is told the
/// parse was partial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceParseDegradation {
    /// Stable discovery identity of the degraded source.
    pub file_id: FileId,
    /// Absolute discovered source path.
    pub path: PathBuf,
    /// Number of parser diagnostics reported for the file.
    pub error_count: u32,
    /// `true` when the parser abandoned the file instead of recovering.
    pub panicked: bool,
    /// The nesting cap when the file nests too deep to parse.
    pub nesting_limit: Option<u32>,
}

#[path = "extract_effect.rs"]
mod effect;
pub use effect::*;
#[path = "extract_proof.rs"]
mod proof;
pub use proof::{
    CallDeclarator, ProofFacts, ProofTypeAlias, ProofTypeForm, ProofTypeSite, ProofTypeTarget,
};
#[path = "extract_calls.rs"]
mod calls;
pub use calls::*;
#[path = "extract_function_contracts.rs"]
mod function_contracts;
pub use function_contracts::*;
#[path = "extract_factory.rs"]
mod factory;
pub use factory::*;
#[path = "extract_component_contracts.rs"]
mod component_contracts;
pub use component_contracts::*;
#[path = "extract_checked_creates.rs"]
mod checked_creates;
pub use checked_creates::*;
#[path = "extract_test_signals.rs"]
mod test_signals;
pub use test_signals::*;
#[path = "extract_type_members.rs"]
mod type_members;
pub use type_members::*;

#[path = "extract_template_members.rs"]
mod extract_template_members;
use extract_template_members::angular_template_member_names_from_parts;

#[cfg(test)]
#[path = "extract_tests.rs"]
mod tests;
