//! Persisted semantic facts shared by extraction and analysis.
use super::*;

/// A typed extraction fact for cross-layer analysis.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SemanticFact {
    /// A class member referenced from an Angular template, host binding, or
    /// component metadata entry.
    AngularTemplateMemberAccess(AngularTemplateMemberAccessFact),
    /// An Angular component field whose value is an array of a class.
    AngularComponentFieldArrayType(AngularComponentFieldArrayTypeFact),
    /// An Angular component spreads `this` into an object literal, so component
    /// input/output usage is opaque.
    AngularThisSpread(AngularThisSpreadFact),
    /// A member access on a value returned by an imported static factory call.
    FactoryCallMemberAccess(FactoryCallMemberAccessFact),
    /// A member access on a value returned by an imported free-function factory
    /// (`const x = importedFactory(); x.member`). See issue #1441 (Part A).
    FactoryFnMemberAccess(FactoryFnMemberAccessFact),
    /// A member access reached through a property of a value whose declared
    /// type is an imported named type (`this.opts.c.optM()` where `opts` is
    /// typed by an imported interface). See issue #1785.
    TypedPropertyMemberAccess(TypedPropertyMemberAccessFact),
    /// A member access on a fluent chain rooted at an imported static factory.
    FluentChainMemberAccess(FluentChainMemberAccessFact),
    /// A member access on a fluent chain rooted at a `new` expression.
    FluentChainNewMemberAccess(FluentChainNewMemberAccessFact),
    /// A member access on a Playwright fixture object inside a test callback.
    PlaywrightFixtureUse(PlaywrightFixtureUseFact),
    /// A Playwright fixture definition declared by a typed `test.extend<T>()`.
    PlaywrightFixtureDefinition(PlaywrightFixtureDefinitionFact),
    /// A Playwright fixture wrapper alias declared by `mergeTests` or `.extend`.
    PlaywrightFixtureAlias(PlaywrightFixtureAliasFact),
    /// A nested Playwright fixture binding declared by a fixture type alias.
    PlaywrightFixtureType(PlaywrightFixtureTypeFact),
    /// An exported value whose runtime instance targets a local class or interface.
    InstanceExportBinding(InstanceExportBindingFact),
    /// A dynamic custom-element tag render that makes static Lit tag credit opaque.
    DynamicCustomElementRender(DynamicCustomElementRenderFact),
    /// A factory-returned value consumed in a way that can expose ANY property
    /// (`const { a, ...rest } = importedFactory()`, a computed destructure key).
    /// The returned class must be treated as wholly used: crediting only the
    /// visible keys would leave a live member reported as dead.
    ///
    /// Appended, never inserted: `bitcode` encodes an enum by ordinal, so moving an
    /// existing variant would make an old cache decode one fact as another.
    FactoryFnWholeObject(FactoryFnWholeObjectFact),
    /// A member access reached through a property of a value returned by an
    /// imported factory that returns an object literal (`const ui = createUi();
    /// ui.orders.member`). Appended after `FactoryFnWholeObject`, never inserted
    /// (bitcode encodes by ordinal). See issue #1858.
    FactoryReturnObjectPropertyAccess(FactoryReturnObjectPropertyAccessFact),
    /// A `this.<field>.<member>` access tied to its exact enclosing class.
    /// Appended because bitcode encodes enum variants by ordinal.
    ClassThisMemberAccess(ClassThisMemberAccessFact),
    /// A whole-object use of `this.<field>...` tied to its exact enclosing class.
    /// Appended because bitcode encodes enum variants by ordinal.
    ClassThisWholeObjectUse(ClassThisWholeObjectUseFact),
    /// An ordered Vitest module-mock operation with direct imported-`vi`
    /// provenance.
    ///
    /// Appended because bitcode encodes enum variants by ordinal. The ordinary
    /// dynamic-import fact for the same source remains authoritative for graph
    /// reachability and unresolved-import diagnostics.
    VitestModuleMockOperation(VitestModuleMockOperationFact),
    /// Direct declarations that form one legal TypeScript declaration merge.
    /// Appended because bitcode encodes enum variants by ordinal.
    DeclarationMerge(DeclarationMergeFact),
    /// A named type whose direct receiver surface is contributed by another
    /// named type (for example `Pick<Base, ...>` or a union constituent).
    /// Appended because bitcode encodes enum variants by ordinal.
    TypeAliasSurfaceTarget(TypeAliasSurfaceTargetFact),
    /// A string-valued TypeScript enum member available as a static property key.
    /// Appended because bitcode encodes enum variants by ordinal.
    StringEnumMemberValue(StringEnumMemberValueFact),
    /// A computed property access keyed by a static enum member.
    /// Appended because bitcode encodes enum variants by ordinal.
    ComputedEnumKeyUse(ComputedEnumKeyUseFact),
    /// A directly declared non-optional member required by a named interface
    /// or object type.
    /// Appended because bitcode encodes enum variants by ordinal.
    RequiredTypeMember(RequiredTypeMemberFact),
    /// The file's complete CommonJS assignment surface is exactly one
    /// top-level `module.exports = { ... }` object literal whose keys are all
    /// static and which has no transpilation marker or competing assignment.
    /// Appended because bitcode encodes enum variants by ordinal.
    CjsSingleStaticObjectMap,
    /// A default import binding was handed on as a whole object.
    /// Appended because bitcode encodes enum variants by ordinal.
    DefaultImportWholeObjectUse(DefaultImportWholeObjectUseFact),
    /// A property of an exported object contains a local class instance.
    /// Appended because bitcode encodes enum variants by ordinal.
    ExportedObjectInstanceProperty(ExportedObjectInstancePropertyFact),
    /// A proven class member read selected through a namespace import.
    /// Appended because bitcode encodes enum variants by ordinal.
    QualifiedClassMemberAccess(QualifiedClassMemberAccessFact),
    /// A Module Federation runtime call (`registerRemotes`, `loadRemote`,
    /// `init` or `createInstance`) imported from a Federation runtime package.
    /// Appended because bitcode encodes enum variants by ordinal.
    FederationRuntimeRemote(FederationRuntimeRemoteFact),
    /// A dynamic import or an import pattern whose load kind differs from the
    /// default of its list: `Dynamic` for `dynamic_imports` and
    /// `DynamicPattern` for `dynamic_import_patterns`.
    /// Appended because bitcode encodes enum variants by ordinal.
    ImportLoadKindOverride(ImportLoadKindOverrideFact),
    /// A source-owned class-producing property of an exported object factory.
    /// Appended because bitcode encodes enum variants by ordinal.
    FactoryReturnObjectPropertySource(Box<FactoryReturnObjectPropertySourceFact>),
    /// Property read whose bound factory receiver passed source-time lexical and value checks.
    ProvenFactoryReturnObjectPropertyAccess(FactoryReturnObjectPropertyAccessFact),
    /// Caller-owned callback origins for a source-proven returned property.
    CallbackFactoryPropertyAccess(Box<CallbackFactoryPropertyAccessFact>),
    /// A Playwright fixture definition from `<base>.extend<T>()` where `base`
    /// is imported. Analysis applies it only when `base` resolves to a
    /// Playwright test. Appended because bitcode encodes enum variants by ordinal.
    PlaywrightConditionalFixtureDefinition(Box<PlaywrightConditionalFixtureDefinitionFact>),
    /// A local name that the extractor proved holds a Playwright test.
    /// Appended because bitcode encodes enum variants by ordinal.
    PlaywrightTestBinding(PlaywrightTestBindingFact),
    /// A top-level statement or declaration emits runtime code beyond module
    /// imports and exports, which have their own extraction records.
    /// Appended because bitcode encodes enum variants by ordinal.
    TopLevelRuntimeStatement,
    /// A static member name probed with `"name" in value` or `Reflect.has(value, "name")`.
    /// Appended because bitcode encodes enum variants by ordinal.
    MemberNameProbe(MemberNameProbeFact),
    /// A use of a member of a TypeScript namespace that a plain member access
    /// does not record: a nested chain (`N.Inner.x`), a value that leaves the
    /// chain (`use(N)`), or a reference inside the namespace body.
    /// Appended because bitcode encodes enum variants by ordinal.
    NamespaceMemberUse(NamespaceMemberUseFact),
    /// Direct imported/global property access, collected only on request.
    SharedState(crate::shared_state::StateAccessFact),
    /// The per-file shared-state fact limit was reached.
    SharedStateTruncated,
    /// A value under a static key of an exported object literal.
    /// Appended because bitcode encodes enum variants by ordinal.
    HolderValue(Box<HolderValueFact>),
    /// A named interface that a module-local interface extends.
    /// Appended because bitcode encodes enum variants by ordinal.
    InterfaceExtends(InterfaceExtendsFact),
    /// A local name that the decorator metadata of a class member reads at
    /// runtime when `emitDecoratorMetadata` is on.
    /// Appended because bitcode encodes enum variants by ordinal.
    DecoratorMetadataReference(DecoratorMetadataReferenceFact),
    /// Start byte offset of an `import()` expression whose member is
    /// constructed directly with `new`, as in `new (await import('./x')).Cls()`
    /// or `new (await import('./x'))['Cls']()`.
    /// Appended because bitcode encodes enum variants by ordinal.
    NewDynamicImportMember(u32),
    /// A string URL passed directly to a `Worker` or `SharedWorker`
    /// constructor, as in `new Worker("worker.js")`.
    /// Appended because bitcode encodes enum variants by ordinal.
    WorkerScriptUrl(WorkerScriptUrlFact),
    /// Start byte offset of an `export declare` value export. TypeScript erases
    /// these declarations at emit time, so runtime coverage gaps skip them even
    /// though they occupy the value namespace.
    /// Appended because bitcode encodes enum variants by ordinal.
    AmbientValueExport(u32),
    /// An import binding whose only uses are `export { x }` specifiers that
    /// re-export it.
    /// Appended because bitcode encodes enum variants by ordinal.
    ForwardOnlyImportBinding(ForwardOnlyImportBindingFact),
    /// The reads directly on `Store.create()`, without an `await`. An `async`
    /// method then gives a promise, so its class gets no credit.
    /// Appended because bitcode encodes enum variants by ordinal.
    StaticFactoryRead(StaticFactoryReadFact),
    /// The reads directly on `await Store.create()`.
    /// Appended because bitcode encodes enum variants by ordinal.
    AwaitedStaticFactoryRead(StaticFactoryReadFact),
    /// An `async` static method that resolves to an instance of its class.
    /// Appended because bitcode encodes enum variants by ordinal.
    AsyncStaticFactory(AsyncStaticFactoryFact),
    /// The bytes of a Svelte instance script that has an `export`.
    /// Appended because bitcode encodes enum variants by ordinal.
    SvelteInstanceScript(SvelteInstanceScriptFact),
    /// An exported function that returns the result of an imported factory call.
    /// Appended because bitcode encodes enum variants by ordinal.
    ExportedFactoryPassThrough(ExportedFactoryPassThroughFact),
    /// Start byte offset of an exported type-only namespace declaration
    /// (`export declare namespace X`). Used by `creditMergedNamespaces` to
    /// distinguish merged namespaces from same-name `export type` or
    /// `export interface` declarations.
    /// Appended because bitcode encodes enum variants by ordinal.
    TypeOnlyNamespaceExport(u32),
    /// A database write in a transaction callback that uses the client which
    /// opened the transaction, not the client of the transaction.
    /// Appended because bitcode encodes enum variants by ordinal.
    OuterClientWrite(Box<OuterClientWriteFact>),
}

/// A write that runs outside the transaction whose callback contains it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OuterClientWriteFact {
    /// Byte offset of the start of the write call.
    pub span_start: u32,
    /// Byte offset of the start of the call that opens the transaction.
    pub transaction_start: u32,
    /// The static path of the write, such as `prisma.payment.create`.
    pub callee: String,
    /// The client that opened the transaction, such as `prisma`.
    pub outer_client: String,
    /// The name of the callback parameter, such as `tx`. `None` when the
    /// parameter is a destructuring pattern, or when another binding hides its
    /// name at the write.
    pub transaction_client: Option<String>,
}

/// The byte range of the instance script of a Svelte component.
///
/// An `export` in this script declares a prop or a member of the component
/// instance. Only the module script (`<script context="module">` or
/// `<script module>`) declares module exports.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SvelteInstanceScriptFact {
    /// Byte offset of the start of the script body.
    pub start: u32,
    /// Byte offset of the end of the script body.
    pub end: u32,
}

/// A string URL of a worker script.
///
/// A browser resolves the URL against the URL of the document, not of the
/// script that holds the call. The resolver therefore resolves the URL from
/// each HTML document that loads the module, and records no edge when it
/// knows no such document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkerScriptUrlFact {
    /// The URL. A bare file name has a `./` prefix, the same as a `src`
    /// value of an HTML document.
    pub source: String,
    /// Byte offset of the start of the URL literal.
    pub span_start: u32,
    /// Byte offset of the end of the URL literal.
    pub span_end: u32,
}

/// A local name that TypeScript emits in `design:type`,
/// `design:paramtypes` or `design:returntype` metadata.
///
/// TypeScript emits metadata for a decorated class (its constructor
/// parameters), a decorated method or a method with a decorated parameter
/// (its parameters and its return type), a decorated accessor (its type),
/// and a decorated property (its type). A type reference emits the root of
/// its name. A union or intersection of one name emits that name. A
/// generic type emits only its outer name, so `Promise<Dto>` does not emit
/// `Dto`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DecoratorMetadataReferenceFact {
    /// The local binding that the metadata reads.
    pub local: String,
    /// TypeScript emits the name only without `strictNullChecks`: the
    /// annotation is a union of the name with `null` or `undefined`.
    pub without_strict_null_checks: bool,
}

/// The members that a module reads directly on the result of one static method,
/// as in `Store.create().value` and `const { value } = Store.create()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StaticFactoryReadFact {
    /// The class: `Store`, or `ns.Store` for a namespace import.
    pub callee_object: String,
    /// Static method that the module calls.
    pub callee_method: String,
    /// Members that the module reads, sorted and unique.
    pub members: Vec<String>,
}

/// An `async` static method that resolves to an instance of its class, as in
/// `static async load() { return new Store(); }`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AsyncStaticFactoryFact {
    /// Local name of the class, or `default` for a default export without a name.
    pub class_local_name: String,
    /// Name of the static method.
    pub method: String,
}

/// An import binding that the module only forwards: every reference to it is
/// a local `export { x }` or `export { x as y }` specifier, and the module
/// records a re-export of the same import.
///
/// The import itself must not credit the source export. The re-export does
/// that when something uses the re-exported name. Without this fact
/// `import { x } from './a'; export { x };` keeps `a.x` used while nothing
/// uses the re-export, unlike `export { x } from './a'`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ForwardOnlyImportBindingFact {
    /// Local binding name in the importing module.
    pub local_name: String,
}

/// An exported function that forwards the return value of an imported factory
/// or context read (`export const useStore = () => makeStore()`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, bitcode::Encode, bitcode::Decode)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportedFactoryPassThroughFact {
    /// Exported name of the wrapper function.
    pub export_name: String,
    /// Callee name inside the wrapper module (`fn`, `ns.fn`, or `Ctx.get`).
    pub target_callee: String,
    /// Whether the wrapper itself is `async` and returns a promise.
    pub is_async: bool,
    /// Whether the wrapper awaits the inner call before returning.
    pub awaits_target: bool,
}
