//! Serialization types for the incremental parse cache.
//!
//! All types use bitcode `Encode`/`Decode` for fast binary serialization.

use std::sync::Arc;

use bitcode::{Decode, Encode};

use crate::MemberKind;

/// Cache version. Bump it when the serialized cache shape or the cached
/// extraction semantics change, and give the reason in the commit message and
/// the CHANGELOG. A stale version serves old extraction results from a warm
/// cache. The `assert_cached_type_size!` guards below catch shape changes.
///
/// 4064: track lexical shadowing for named tRPC and oRPC callbacks, including
/// local function declarations and separate parameter/switch-discriminant scopes.
/// 4065: exclude React JSX elements inspected via `.props` or `cloneElement` from `jsx_tag_only_import_bindings`.
/// 4066: mark filesystem read path references as `AssetReference`.
/// 4067: ignore `<script>` and `<style>` openings inside Svelte `{@html ...}` expressions.
/// 4068: record whether the header of a file marks it as generated code.
/// 4069: retain the class of each guarded or local member read.
/// 4070: store the low-signal test facts of a file.
/// 4071: leave out placeholder, skipped and non-runner tests, and assertions that Vitest awaits,
/// from the low-signal test facts.
/// 4072: `dropped-mapped-column` in the rule table moves the later rule indexes.
/// 4073: record writes through the outer database client in a transaction callback.
/// 4074: store the creates of a file that check for an existing row.
/// 4075: store the low-signal test facts by default. An older cache holds them only for a
/// project that turned the rule on.
/// 4076: upgrade Oxc to 0.164 (`ToJsString` numeric key formatting and AST changes).
/// 4077: record the metadata type of a setter with a decorated parameter.
/// 4078: store the DO NOT EDIT directive for text reports.
/// 4079: record references in Svelte block defaults.
/// 4080: record returned object keys and static reads of call results.
/// 4081: refine Vue component-contract template shadowing, built-in tags,
/// native `<component is>` selectors, and `defineProps` template credit.
/// 4082: an `import()` with a run-time query on a static path, such as
/// `` `./x.js?t=${Date.now()}` ``, records that path.
/// 4083: record installed package paths and Express view engines.
/// 4084: scope dotted JSX component escapes to their root bindings and escape
/// expression and TypeScript namespace components.
/// 4085: record Node executable paths and direct program argument forwarders.
/// 4086: a constructor parameter with only `readonly` or `override` is a parameter property.
/// 4087: separate static and instance `this.<member>` binding keys so static
/// contexts do not credit same-named instance member types.
/// 4088: link component contracts to the targets of `require` bindings.
/// 4089: record the route loader data reads of a route component's props and of
/// markup.
/// 4090: credit each read of an ambiguous local name to its last class too.
/// 4091: an `import()` of a `new URL(..., import.meta.url)` loads the path, as
/// for a string specifier.
/// 4092: accept imported `node:process` for `process.execPath` and skip
/// namespace-scoped program forwarders.
/// 4093: record object literals that spread the result of a call, and `typeof` types of functions.
/// 4094: credit reads and local bindings of destructuring Svelte declaration tags.
/// 4095: handle ternary defaults and nested destructuring defaults in template patterns.
/// 4096: credit the packages that a `const` resolver function or a helper around
/// `import.meta.resolve` resolves.
/// 4097: credit the reads in the default values of Svelte snippet parameters.
/// 4098: credit the types in the annotations of Svelte snippet parameters.
/// 4099: credit reads, types and local bindings of Svelte `{let ...}` and `{const ...}` tags.
/// 4100: credit the types of generic Svelte snippets, and of snippet parameters
/// with a trailing line comment.
/// 4101: record whether an import came from a JSDoc type comment.
/// 4103: a Node call of `require.resolve("tsx/cli")` is a command of that runner.
/// 4104: an `import()` of a join on the module directory loads the files of
/// that directory, and a named import of `dirname` gives the module directory.
/// 4105: record import aliases of functions, and the return keys that a getter
/// or an inherited method can read.
/// 4106: narrow Vue `defineModel` component-contract guards to overlapping model
/// and modifier prop names instead of skipping independent optional props.
/// 4107: record the keys that a function reads as static properties of a named parameter.
/// 4108: extract static keys of exported `Object.freeze` literal maps and
/// record opaque frozen-object member uses.
/// 4109: record the complete property reads of an object parameter, and the
/// position of each key of an object literal argument.
/// 4110: record the named slots of Vue components and the slots that each
/// caller fills, and mark pug and external Vue templates and components that
/// `resolveComponent` finds as unknown callers.
/// 4111: record the events of a `defineEmits` call that has no binding, names a
/// local type, or has a runtime object, and mark more unknown Vue emits.
/// 4112: record Vue sole-root attribute fallthrough and `inheritAttrs: false`,
/// and mark non-relative `require.context` calls as opaque module loads.
/// 4113: record the events that each Vue caller listens to, the component that
/// receives a tag as a slot child, and the events of `$on` calls.
/// 4114: resolve local string constants in Vue `$on` and `$once` calls.
/// 4115: a `<this.x />` tag, a dynamic Svelte or Astro tag and a Nuxt route
/// middleware option no longer make unrelated components ineligible.
/// 4116: record the imports that an Angular module only registers in metadata,
/// and the components that their own module uses as a run-time value.
/// 4117: record each event of a `defineEmits` union of string literals, and
/// record an event that more than one signature names only once.
/// 4118: record Vue listener, model modifier, and normalized v-bind object
/// prop supplies, remap click.right and click.middle listeners, and keep
/// literal dots in normalized event names.
/// 4119: record whether static text narrows the file name of an import of a
/// run-time path join.
/// 4120: decode HTML character references in Vue slot outlet and legacy slot
/// attribute names.
/// 4121: record the `is` of a native Vue element apart from the dynamic
/// component tags, because only Vue 2 renders a component there.
/// 4122: store the exact source position of each security fact in Vue, Svelte
/// and Astro markup expressions, and the markup anchor of each sink.
/// 4123: scope Vue v-for and v-slot bindings to their element subtrees,
/// extract bound identifiers instead of destructuring keys, decode HTML
/// character references in Vue contract attributes, and match Vue's complete
/// HTML, SVG, and MathML native tag tables.
pub const CACHE_VERSION: u32 = 4123;

/// Duplication token cache version. Bump it when duplicate tokenization,
/// normalization, or the on-disk token cache schema changes, and give the
/// reason in the commit message and the CHANGELOG.
/// 4019: store the hashes that keep the names of module-level references.
/// 4020: adding `unused-frozen-object-member` shifts cached rule indexes.
/// 4021: the `unused-argument-key` rule changes the indexes of stored suppressions.
/// 4022: the `absent-component-slot` rule changes the indexes of stored suppressions.
/// 4023: the `absent-component-listener` rule changes the indexes of stored suppressions.
pub const DUPLICATION_CACHE_VERSION: u32 = 4023;

/// Default maximum cache size (256 MB). Overridable per-project via
/// `cache.maxSizeMb` in the config file or `FALLOW_CACHE_MAX_SIZE` env var.
/// Also used as the hard ceiling on load-time deserialization as a defence
/// against pathological on-disk files.
pub const DEFAULT_CACHE_MAX_SIZE: usize = 256 * 1024 * 1024;

/// Trigger LRU eviction when the serialized cache exceeds 80% of the cap.
/// Basis points (1/100 of a percent) for integer arithmetic without floats.
pub(super) const EVICTION_TRIGGER_BPS: usize = 8000;

/// Evict entries that the latest run did not see down to 60% of the cap, so
/// subsequent saves leave headroom. Entries that the latest run saw are
/// evicted only down to the cap itself; see `CacheStore::evict_lru_to_target`.
pub(super) const EVICTION_TARGET_BPS: usize = 6000;

/// Promote the eviction log from `debug!` to `info!` when at least 25% of
/// entries are removed in a single save. Default-noise concerns mean
/// small-turnover saves should not be visible without `RUST_LOG=debug`.
pub(super) const EVICTION_SIGNIFICANT_BPS: usize = 2500;

/// Import kind discriminant for `CachedImport`:
/// 0 = Named, 1 = Default, 2 = Namespace, 3 = `SideEffect`.
pub(super) const IMPORT_KIND_NAMED: u8 = 0;
pub(super) const IMPORT_KIND_DEFAULT: u8 = 1;
pub(super) const IMPORT_KIND_NAMESPACE: u8 = 2;
pub(super) const IMPORT_KIND_SIDE_EFFECT: u8 = 3;

macro_rules! assert_cached_type_size {
    ($ty:ty, $size:expr) => {
        const _: () = assert!(
            std::mem::size_of::<$ty>() == $size,
            concat!(
                stringify!($ty),
                " size changed; bump CACHE_VERSION if the cached wire shape or extraction semantics changed, then update this assertion"
            )
        );
    };
}

assert_cached_type_size!(CachedModule, 312);
// A pointer or byte block hides the layout of its contents.
assert_cached_type_size!(super::conversion::Payload, 360);
assert_cached_type_size!(super::conversion::FlagPayload, 32);
assert_cached_type_size!(fallow_types::extract::SecurityFacts, 176);
assert_cached_type_size!(fallow_types::extract::BoundaryFacts, 120);
assert_cached_type_size!(fallow_types::extract::AngularFacts, 176);
assert_cached_type_size!(fallow_types::extract::SfcComponentFacts, 160);
assert_cached_type_size!(fallow_types::extract::TemplateFacts, 96);
assert_cached_type_size!(fallow_types::extract::RouteLoaderFacts, 32);
assert_cached_type_size!(fallow_types::extract::ReactFacts, 168);
assert_cached_type_size!(fallow_types::extract::ResolverExtras, 48);
assert_cached_type_size!(fallow_types::extract::PackageFacts, 120);
assert_cached_type_size!(fallow_types::extract::CommandInvocation, 56);
assert_cached_type_size!(CachedNamespaceObjectAlias, 72);
// The call facts blob of `CachedModule` encodes these types. A blob that an
// older shape wrote does not decode, and the entry then parses again on each
// run that reads call facts, so a shape change needs a `CACHE_VERSION` bump.
assert_cached_type_size!(fallow_types::extract::FunctionContractFacts, 208);
assert_cached_type_size!(fallow_types::extract::TypeQuery, 32);
assert_cached_type_size!(fallow_types::extract::FunctionContract, 72);
assert_cached_type_size!(fallow_types::extract::ReturnKey, 48);
assert_cached_type_size!(fallow_types::extract::ReturnKeyRead, 32);
assert_cached_type_size!(fallow_types::extract::ReturnKeyReads, 56);
assert_cached_type_size!(fallow_types::extract::ReturnKeyForward, 40);
assert_cached_type_size!(fallow_types::extract::ParamFact, 88);
assert_cached_type_size!(fallow_types::extract::OptionKeyFact, 48);
assert_cached_type_size!(fallow_types::extract::FunctionCalls, 216);
assert_cached_type_size!(fallow_types::extract::CallSite, 48);
assert_cached_type_size!(fallow_types::extract::ArgFact, 32);
assert_cached_type_size!(fallow_types::extract::BindingArg, 24);
assert_cached_type_size!(fallow_types::extract::KeyArg, 56);
assert_cached_type_size!(fallow_types::extract::KeyValue, 32);
assert_cached_type_size!(fallow_types::extract::LiteralValue, 24);
assert_cached_type_size!(fallow_types::extract::LocalFunctionEscape, 8);
assert_cached_type_size!(fallow_types::extract::TestSignalFacts, 40);
assert_cached_type_size!(fallow_types::extract::TestSignal, 104);
assert_cached_type_size!(fallow_types::extract::CheckedCreate, 112);
assert_cached_type_size!(fallow_types::extract::WrittenField, 32);
assert_cached_type_size!(CachedLocalTypeDeclaration, 32);
assert_cached_type_size!(CachedPublicSignatureTypeReference, 64);
assert_cached_type_size!(CachedSuppression, 88);
assert_cached_type_size!(CachedRangeMarkerProblem, 32);
assert_cached_type_size!(CachedInlineThreshold, 64);
assert_cached_type_size!(CachedInlineThresholdProblem, 32);
assert_cached_type_size!(CachedUnknownSuppressionKind, 56);
assert_cached_type_size!(CachedExport, 160);
assert_cached_type_size!(CachedImport, 104);
assert_cached_type_size!(CachedDynamicImport, 112);
assert_cached_type_size!(CachedRequireCall, 120);
assert_cached_type_size!(CachedReExport, 128);
assert_cached_type_size!(CachedMember, 88);
assert_cached_type_size!(CachedDynamicImportPattern, 112);
assert_cached_type_size!(crate::MemberAccess, 48);
assert_cached_type_size!(fallow_types::extract::SemanticFact, 80);
assert_cached_type_size!(fallow_types::extract::CalleeUse, 56);
assert_cached_type_size!(fallow_types::extract::ImportedCallSite, 80);
assert_cached_type_size!(fallow_types::extract::ImportBindingReference, 64);
assert_cached_type_size!(fallow_types::extract::MisplacedDirectiveSite, 8);
assert_cached_type_size!(fallow_types::extract::SinkSite, 224);
assert_cached_type_size!(fallow_types::extract::FunctionComplexity, 112);
assert_cached_type_size!(fallow_types::extract::ComplexityContribution, 16);
assert_cached_type_size!(fallow_types::extract::FlagUse, 80);
assert_cached_type_size!(fallow_types::extract::ClassHeritageInfo, 288);
assert_cached_type_size!(fallow_types::extract::FactoryReturnExport, 56);
assert_cached_type_size!(fallow_types::extract::TypeMemberTypeEntry, 72);
assert_cached_type_size!(fallow_types::extract::LoadReturnKey, 32);

/// Cached data for a single module.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedModule {
    /// xxh3 hash of the file content.
    pub content_hash: u64,
    /// File modification time in nanoseconds for fast cache validation.
    /// When mtime+ctime+size match the on-disk file, we skip reading file
    /// content entirely.
    pub mtime_ns: u64,
    /// File inode change time in nanoseconds, or `0` on platforms that do not
    /// report one. Stored beside `mtime_ns` because mtime is writer-controlled:
    /// a same-length rewrite with a restored mtime is invisible to
    /// `(mtime, size)` alone, and the metadata-only fast path would then hand
    /// back analysis of the previous content.
    pub ctime_ns: u64,
    /// File size in bytes for fast cache validation.
    pub file_size: u64,
    /// Seconds-since-epoch of the last saved run whose discovery included this
    /// file. `CacheStore::retain_paths` sets it for every discovered file, so
    /// a cache hit refreshes it as well as a parse does. `CacheStore::save`
    /// evicts the smallest values first: entries that only another scope
    /// sees (test files that `--production` skips, a sibling workspace) go
    /// before the files that every run reads. An earlier design stamped only
    /// writes, so a stable file that every run read was the oldest entry and
    /// was evicted first, and the next run parsed it again.
    pub last_seen_secs: u64,
    /// The loader checks these offsets before it accepts the store.
    pub line_offsets: Arc<[u32]>,
    /// Static member access sites that the graph shares with the module.
    pub member_accesses: Arc<[crate::MemberAccess]>,
    /// Semantic facts when the module has any.
    pub semantic_facts: Option<Arc<[fallow_types::extract::SemanticFact]>>,
    /// Identifiers that the module uses as whole objects.
    pub whole_object_uses: Arc<[String]>,
    /// Factories that return one class instance.
    pub exported_factory_returns: Option<Arc<[fallow_types::extract::FactoryReturnExport]>>,
    /// Factories that return objects with known properties.
    pub exported_factory_return_object_shapes:
        Option<Arc<[fallow_types::extract::FactoryReturnObjectShapeExport]>>,
    /// Property types of named types.
    pub type_member_types: Option<Arc<[fallow_types::extract::TypeMemberTypeEntry]>>,
    /// Calls to imported functions.
    pub imported_call_sites: Arc<[fallow_types::extract::ImportedCallSite]>,
    /// References to import bindings.
    pub import_binding_references: Arc<[fallow_types::extract::ImportBindingReference]>,
    /// Base facts that the store encodes and decodes once per file.
    pub(super) payload: Arc<super::conversion::Payload>,
    /// A failed read requires a fresh entry even if the source hash still matches.
    #[bitcode(skip)]
    pub(super) rejected: std::sync::OnceLock<()>,
    /// Optional blocks distinguish a skipped pass (`None`) from an empty result.
    pub(super) complexity: Option<Box<[u8]>>,
    /// Feature flag uses and registry facts.
    pub(super) flags: Option<Box<[u8]>>,
    /// Component contracts.
    pub(super) component_contracts: Option<Box<[u8]>>,
    /// Low-signal test facts.
    pub(super) test_signals: Option<Box<[u8]>>,
    /// Creates that depend on a read of the same table.
    pub(super) checked_creates: Option<Box<[u8]>>,
    /// Security sinks and related facts.
    pub(super) security: Option<Box<[u8]>>,
    /// Function contracts and calls.
    pub(super) call_facts: Option<Box<[u8]>>,
}

impl CachedModule {
    pub(super) const fn extracted(&self) -> crate::ParseNeeds {
        fallow_types::flag_set!(crate::ParseNeeds {
            COMPLEXITY: self.complexity.is_some(),
            CALL_FACTS: self.call_facts.is_some(),
            FLAGS: self.flags.is_some(),
            COMPONENT_CONTRACTS: self.component_contracts.is_some(),
            TEST_SIGNALS: self.test_signals.is_some(),
            CHECKED_CREATES: self.checked_creates.is_some(),
            SECURITY: self.security.is_some(),
        })
    }

    /// Source metadata fingerprint stored with this cache entry.
    #[must_use]
    pub fn source_fingerprint(&self) -> fallow_types::source_fingerprint::SourceFingerprint {
        fallow_types::source_fingerprint::SourceFingerprint::with_ctime(
            self.mtime_ns,
            self.ctime_ns,
            self.file_size,
        )
    }
}

/// Cached namespace-object alias.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedNamespaceObjectAlias<S = String> {
    /// Canonical export name on this module.
    pub via_export_name: S,
    /// Dotted suffix of the property path relative to the export.
    pub suffix: S,
    /// Local name of the namespace import on this module.
    pub namespace_local: S,
}

/// Cached local type declaration.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedLocalTypeDeclaration<S = String> {
    /// Local declaration name.
    pub name: S,
    /// Byte offset of the declaration span start.
    pub span_start: u32,
    /// Byte offset of the declaration span end.
    pub span_end: u32,
}

/// Cached public signature type reference.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedPublicSignatureTypeReference<S = String> {
    /// Exported symbol whose signature contains the reference.
    pub export_name: S,
    /// Referenced type name.
    pub type_name: S,
    /// Byte offset of the reference span start.
    pub span_start: u32,
    /// Byte offset of the reference span end.
    pub span_end: u32,
    /// True when the reference comes from a `satisfies` clause.
    pub from_satisfies: bool,
}

/// Cached suppression directive.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedSuppression<S = String> {
    /// 1-based line this suppression applies to. 0 = file-wide.
    pub(crate) line: u32,
    /// 1-based line where the comment itself appears.
    pub(crate) comment_line: u32,
    /// 0 = suppress all, otherwise one-based `Rule` cache index.
    pub(crate) kind: u8,
    /// Rule-pack name for scoped policy suppressions. Empty for all other
    /// suppression targets.
    pub(crate) policy_pack: S,
    /// Rule id for scoped policy suppressions. Empty for all other suppression
    /// targets.
    pub(crate) policy_rule_id: S,
    /// Human-authored reason after `--`, when present.
    pub(crate) reason: Option<S>,
    /// 1-based `fallow-ignore-end` line of a range. 0 = not a range.
    pub(crate) range_end_line: u32,
}

/// Cached range marker with a problem.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedRangeMarkerProblem<S = String> {
    /// 1-based line of the marker comment.
    pub line: u32,
    /// `RangeMarkerProblemKind` discriminant, see `range_problem_code`.
    pub kind: u8,
    /// The unsupported kind token, when present.
    pub token: Option<S>,
}

/// Cached `fallow-override-threshold-next-line` comment.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedInlineThreshold<S = String> {
    /// 1-based line that the comment applies to.
    pub line: u32,
    /// 1-based line of the comment.
    pub comment_line: u32,
    /// Cyclomatic ceiling.
    pub max_cyclomatic: Option<u16>,
    /// Cognitive ceiling.
    pub max_cognitive: Option<u16>,
    /// CRAP ceiling.
    pub max_crap: Option<f64>,
    /// Unit-size ceiling.
    pub max_unit_size: Option<u32>,
    /// The reason after ` -- `.
    pub reason: S,
}

/// Cached `fallow-override-threshold-next-line` comment with a problem.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedInlineThresholdProblem<S = String> {
    /// 1-based line of the comment.
    pub line: u32,
    /// `InlineThresholdProblemKind` code.
    pub kind: u8,
    /// The token with the problem, when present.
    pub token: Option<S>,
}

/// Cached unknown suppression kind token (see #449).
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedUnknownSuppressionKind<S = String> {
    /// 1-based line where the comment itself appears.
    pub comment_line: u32,
    /// True when the marker was `fallow-ignore-file`.
    pub is_file_level: bool,
    /// The verbatim token that did not parse.
    pub token: S,
    /// Human-authored reason after `--`, when present.
    pub reason: Option<S>,
}

/// Cached export data for a single export declaration.
#[derive(Debug, Clone, Encode, Decode)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The cache format stores each field separately"
)]
pub struct CachedExport<S = String> {
    /// Export name (or "default" for default exports).
    pub(crate) name: S,
    /// Whether this is a default export.
    pub(crate) is_default: bool,
    /// Whether this is a type-only export.
    pub(crate) is_type_only: bool,
    /// Whether this export is registered through a runtime side effect at
    /// module load time (Lit `@customElement` decorator or
    /// `customElements.define` call). Persisted so warm-cache runs continue
    /// to skip unused-export reporting for these classes.
    pub(crate) is_side_effect_used: bool,
    /// Visibility tag discriminant (0=None, 1=Public, 2=Internal, 3=Beta, 4=Alpha).
    pub(crate) visibility: u8,
    /// Human-authored reason on `@expected-unused -- <reason>`, when present.
    pub(crate) expected_unused_reason: Option<S>,
    /// Whether the leading JSDoc carries a `@deprecated` tag.
    pub(crate) deprecated: bool,
    /// Plain-text `@deprecated` message, `None` for a bare tag.
    pub(crate) deprecated_reason: Option<S>,
    /// The local binding name, if different.
    pub(crate) local_name: Option<S>,
    /// Byte offset of the export span start.
    pub(crate) span_start: u32,
    /// Byte offset of the export span end.
    pub(crate) span_end: u32,
    /// Members of this export (for enums and classes).
    pub(crate) members: Vec<CachedMember<S>>,
    /// The local name of the parent class from `extends` clause, if any.
    pub(crate) super_class: Option<S>,
}

/// Cached import data for a single import declaration.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedImport<S = String> {
    /// The import specifier.
    pub(crate) source: S,
    /// For Named imports, the imported symbol name. Empty for other kinds.
    pub(crate) imported_name: S,
    /// Absent when a named import binds its own name.
    pub(crate) local_name: Option<S>,
    /// Whether this is a type-only import.
    pub(crate) is_type_only: bool,
    /// Whether this whole-module import forwards type meanings only
    /// (`export type *` inside a `declare module '...'` body).
    pub(crate) is_type_only_star: bool,
    /// Whether this import came from a JSDoc type comment.
    pub(crate) is_jsdoc: bool,
    /// The stylesheet syntax of this import.
    pub(crate) style: fallow_types::extract::StyleImport,
    /// Import kind: 0=Named, 1=Default, 2=Namespace, 3=SideEffect.
    pub(crate) kind: u8,
    /// Byte offset of the import span start.
    pub(crate) span_start: u32,
    /// Byte offset of the import span end.
    pub(crate) span_end: u32,
    /// Byte offset of the source string literal span start.
    pub(crate) source_span_start: u32,
    /// Byte offset of the source string literal span end.
    pub(crate) source_span_end: u32,
    /// Byte offset of the enclosing statement span start.
    pub(crate) statement_span_start: u32,
    /// Byte offset of the enclosing statement span end.
    pub(crate) statement_span_end: u32,
}

/// Cached dynamic import data.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedDynamicImport<S = String> {
    /// The import specifier.
    pub(crate) source: S,
    /// Byte offset of the span start.
    pub(crate) span_start: u32,
    /// Byte offset of the span end.
    pub(crate) span_end: u32,
    /// Names destructured from the import result.
    pub(crate) destructured_names: Vec<S>,
    /// `(exported_name, local_name)` pairs for destructured bindings.
    pub(crate) destructured_locals: Vec<(S, S)>,
    /// Local variable name for namespace imports.
    pub(crate) local_name: Option<S>,
    /// True when this dynamic import was synthesised by fallow (see
    /// `DynamicImportInfo::is_speculative`).
    pub(crate) is_speculative: bool,
    /// See `DynamicImportInfo::value_escapes`.
    pub(crate) value_escapes: bool,
}

/// Cached `require()` call data.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedRequireCall<S = String> {
    /// The require specifier.
    pub(crate) source: S,
    /// Byte offset of the span start.
    pub(crate) span_start: u32,
    /// Byte offset of the span end.
    pub(crate) span_end: u32,
    /// Byte offset of the specifier string-literal span start.
    pub(crate) source_span_start: u32,
    /// Byte offset of the specifier string-literal span end.
    pub(crate) source_span_end: u32,
    /// Names destructured from the require result.
    pub(crate) destructured_names: Vec<S>,
    /// The `(property key, local name)` pairs of the destructured properties.
    pub(crate) destructured_locals: Vec<(S, S)>,
    /// Local variable name for namespace requires.
    pub(crate) local_name: Option<S>,
    /// `true` for the type-erased `import type X = require('...')` spelling.
    pub(crate) is_type_only: bool,
}

/// Cached re-export data.
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedReExport<S = String> {
    /// The module being re-exported from.
    pub(crate) source: S,
    /// Name imported from the source.
    pub(crate) imported_name: S,
    /// Name exported from this module.
    pub(crate) exported_name: S,
    /// Whether this is a type-only re-export.
    pub(crate) is_type_only: bool,
    /// Byte offset of the re-export span start (for line-number reporting).
    pub(crate) span_start: u32,
    /// Byte offset of the re-export span end.
    pub(crate) span_end: u32,
    /// Byte offset of the enclosing statement span start.
    pub(crate) statement_span_start: u32,
    /// Byte offset of the enclosing statement span end.
    pub(crate) statement_span_end: u32,
    /// Byte offset of the source string-literal span start.
    pub(crate) source_span_start: u32,
    /// Byte offset of the source string-literal span end.
    pub(crate) source_span_end: u32,
    /// Visibility tag (same encoding as `CachedExport::visibility`).
    pub(crate) visibility: u8,
    /// Reason text of an `@expected-unused` tag on the re-export.
    pub(crate) expected_unused_reason: Option<S>,
}

/// Cached enum or class member data.
#[derive(Debug, Clone, Encode, Decode)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The cache format stores each field separately"
)]
pub struct CachedMember<S = String> {
    /// Member name.
    pub(crate) name: S,
    /// Member kind (enum, method, or property).
    pub(crate) kind: MemberKind,
    /// Byte offset of the span start.
    pub(crate) span_start: u32,
    /// Byte offset of the span end.
    pub(crate) span_end: u32,
    /// Whether this member has decorators.
    pub(crate) has_decorator: bool,
    /// Full dotted path of each decorator (e.g. `step`, `ns.foo`).
    /// Empty for undecorated members and decorators with non-identifier
    /// expressions.
    pub(crate) decorator_names: Vec<S>,
    /// True when this is a static method that returns a fresh instance of
    /// the class: body returns `new this()` / `new <SameClassName>()`, or the
    /// declared return type matches the class name. Treated as a factory.
    /// See issues #346, #387.
    pub(crate) is_instance_returning_static: bool,
    /// True when this instance method's call result is an instance of the
    /// same class (declared return type matches the class name, or body's
    /// last statement is `return this`). Drives fluent-chain credit. See
    /// issue #387.
    pub(crate) is_self_returning: bool,
    /// Root identifier of the class `extends` expression for an `override`
    /// member, else `None`.
    pub(crate) override_base: Option<S>,
    /// True for a class member with the `protected` modifier.
    pub(crate) is_protected: bool,
    /// True for a class member with the `static` modifier.
    pub(crate) is_static: bool,
    /// True for a `dispose` method of a class that also declares
    /// `[Symbol.dispose]` or `[Symbol.asyncDispose]`.
    pub(crate) pairs_with_symbol_dispose: bool,
    /// True for declaration-only class members (`declare class`, `abstract`, or bodyless).
    pub(crate) is_declaration_only: bool,
}

/// Cached dynamic import pattern data (template literals, `import.meta.glob`).
#[derive(Debug, Clone, Encode, Decode)]
pub struct CachedDynamicImportPattern<S = String> {
    /// Static prefix of the import path.
    pub(crate) prefix: S,
    /// Static suffix, if any.
    pub(crate) suffix: Option<S>,
    /// Globs of the files that the pattern does not load.
    pub(crate) excludes: Vec<S>,
    /// Byte offset of the span start.
    pub(crate) span_start: u32,
    /// Byte offset of the span end.
    pub(crate) span_end: u32,
    /// Runtime mechanism used to load modules matching this pattern.
    pub(crate) mechanism: crate::ModuleLoadMechanism,
    /// Import kind discriminant of what each match gives the importer
    /// (see `IMPORT_KIND_*`).
    pub(crate) import_kind: u8,
    /// Export name for a named import kind, empty otherwise.
    pub(crate) imported_name: S,
    /// Whether no static text narrows the file name of a run-time path join.
    pub(crate) any_name: bool,
}
