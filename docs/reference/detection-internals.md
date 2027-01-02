# Detection internals

Use this reference to locate a false positive, false negative, or new analyzer
in the current pipeline.

## Pipeline ownership

```text
config -> discovery -> extraction -> resolution -> graph -> detection -> output
```

- `crates/config/` resolves configuration, workspaces, rules, and external
  plugins.
- `crates/engine/src/discover.rs` owns the public discovery path; the shared
  walk lives in `crates/core/src/discover/walk.rs` behind the core backend
  adapter.
- `crates/extract/` parses source and produces syntax facts.
- `crates/graph/` resolves imports and builds reachability and re-export state.
- `crates/core/src/analyze/` detects dead-code and structural issue families.
- `crates/engine/` combines discovery, graph, core analysis, duplication,
  health, security, and cross-reference results.
- `crates/output/` converts typed results to public reports.
- `crates/type-aware/src/type_aware/` owns semantic requests, reconciliation,
  provenance, and sidecar transport.

Fix the earliest incorrect stage. Do not compensate for an extraction or graph
error by suppressing a downstream detector.

## Analyzer families

- Dead code and dependency findings:
  `crates/core/src/analyze/unused_deps.rs`,
  `crates/core/src/analyze/members/`, and related modules under
  `crates/core/src/analyze/`.
- Boundaries and architectural policy:
  `crates/core/src/analyze/boundary.rs`,
  `crates/core/src/analyze/boundary_calls/`, and
  `crates/core/src/analyze/policy/`.
  Import rules, `boundaries.calls.forbidden`, and
  `boundaries.coverage.requireAllFiles` check every analyzed file.
  Reachability does not gate them: a file that only a task runner executes is
  still real code. Such a file can get an `unused-files` finding and a
  boundary finding in the same run (issue #2937).
  An import-rule finding names the line of the imported or re-exported
  specifier. The graph gives a re-export edge an empty `import_span`, so
  `ModuleGraph::outgoing_edge_summaries` looks up the re-export record.
  Without the lookup, the finding names line 1 and a
  `fallow-ignore-next-line` comment above the re-export does not suppress it
  (issue #5818).
  Opt-in `proof-producer` and `gdp-proof-producer` rule-pack policies also
  check every analyzed file. They join scope-resolved imported call sites
  with resolved imports and re-exports to restrict proof factory creation
  (`crates/core/src/analyze/policy/gdp.rs`). A `package` factory matches the
  origin `External(specifier, export path)`. For `proof-producer`, it also
  matches the declaring module of each workspace or self package module that
  an import of the exact specifier reaches, because fallow traces such
  imports into the package source. `gdp-proof-producer` keeps one shortcut
  instead: an import of `@gdp-ts/core` that resolves into the project is the
  package origin, which keeps its findings in the `@gdp-ts/core` repository
  itself. A `module` factory is resolved once through the exports of the
  named file, so the configured module can itself be a barrel. A call inside
  the declaring module is not an imported call site; the scan reads it from
  the call facts of that module, so a `module` factory turns on call facts
  (`ResolvedConfig::reads_call_facts`). Each applicable rule reports
  independently. Kind-specific rules match only literal strings. The
  duplicate-kind pass runs after the per-file scan, because it compares
  sites across files. It reads suppressions only for sites that it reports,
  and a suppressed site still counts for the other sites of its kind. An
  allowed call never reads a suppression, so a comment above it stays stale.
  Arbitrary wrappers stay outside the check, and ambiguous origins pass
  unless the rule sets `strictProvenance`.
  A rule with `noExportedProvers` first collects its provers: each
  top-level `const` declarator whose whole initializer is a factory call of
  the rule, and the factory call of `export default <call>`. The extractor
  records these call positions in `ModuleInfo::proof_facts`. It skips a
  call whose callee starts with another call, such as
  `defineProof("A").prove(x)`, because both calls start at one byte. The call can
  be an imported call site or a call of a `module` factory that the same
  module declares. A `let` or `var` binding is not a prover, because code
  can assign it again. The rule reports
  each value export of a prover. A forward pass then starts at each such
  export and follows the re-export edges that point at the exporting
  module (`crates/core/src/analyze/policy/prover_leaks.rs`). It keeps an
  edge only when the origin of the new export path in the re-exporting
  module is the prover, so a shadowing local export, two conflicting star
  exports and `default` through `export *` stop the walk, as at runtime.
  `export * as ns` adds a path segment, up to four segments, and the pass
  stops after 100,000 kept edges, because namespace cycles in an untrusted
  project can multiply the paths. The rule
  reports each kept edge outside `allowedFiles`.
  A rule with `noProofForging` reports each site outside `allowedFiles`
  that forges a proof type (`crates/core/src/analyze/policy/proof_forging.rs`).
  The proof types are the exports of the modules in `allowedFiles`, also
  named re-exports, and the `proofTypes` entries. A `gdp-proof-producer`
  rule adds `@gdp-ts/core` `Proof` and `Named`. The exports of an allowed
  module include the names that its star re-exports (`export *` and
  `export type *`) of project modules reach, and the members of its
  namespace re-exports (`export * as N`). A named export that forwards a
  namespace, such as `export { N } from './middle'` or an exported
  `import * as N`, also adds the members of the namespace. The scan
  resolves each name from the allowed module with the export rules of
  TypeScript (`ProofOrigins::namespace_export`): an own export shadows a
  star, a star never forwards `default`, and two stars that forward
  different bindings of a name forward none. A namespace behind a star
  counts only when the allowed module forwards its name. A namespace
  re-export of a package makes each export of that package a proof type.
  A star re-export of a package protects one name only when the
  resolution of that name in the allowed module reaches the package: a
  name that the module declares or exports itself shadows the star, a star
  never forwards `default`, and two stars that can forward the name make
  it ambiguous. A `package` entry also matches the workspace or self
  package module that an import of the exact package name resolves to. An
  origin whose path starts with a proof type, such as a type in an
  exported proof namespace, is a proof type too. The forging forms are the
  target type of `x as T` and `<T>x`, the type of `let x!: T`, the type of
  an ambient variable, and the return type of a function declaration
  without a body: `declare function`, a function in a declaration file,
  and an overload signature. A variable is ambient with `declare`, and
  without an initializer in a declaration file, a `declare namespace`
  body or a module augmentation body. A `const` without an initializer is
  ambient too. The extractor
  records a type reference only in a position that makes a value of the
  type (`crates/extract/src/visitor/proof_sites.rs`): the type itself,
  union and intersection members, parenthesized types, array and tuple
  elements, a `readonly` array, the return type of a function type, and
  the type arguments of the global `Promise`, `Array` and similar
  wrappers. A local or imported type with a wrapper name is another type,
  so the semantic pass drops the references inside it. In a Vue or Svelte
  component, a wrapper name that any script block declares or imports
  shadows the global wrapper in each block (`BlockWrappers`). The merged
  facts of a component do not keep the block of a type name. So a type
  name that two script blocks bind, where one block declares it as a
  local type, is not recorded (`BlockTypeBindings`). `keyof`,
  indexed access, `typeof`, conditional and mapped types, object type
  literals, parameter types and the arguments of other generic types are
  not such positions. The semantic pass drops a reference whose root
  resolves to an inner binding, so a type parameter or an inner
  declaration that shadows a proof type does not count. It keeps a root
  that no binding of the script declares, because another script block of
  the same Vue or Svelte component can import the name. TypeScript merges
  the bodies of namespaces with one qualified name, and the semantic pass
  sees each body alone. So the extractor drops a root inside a namespace
  body when a body of that namespace, or of an outer namespace, declares
  a type with the root name. The extractor also
  records each module-scope type alias with such references, each
  `import("...")` type, and each `declare module "<specifier>"` with a
  body in a module file, with the qualified names of the interfaces, type
  aliases and namespaces that the body declares. In a script file the
  syntax declares an ambient module, so the extractor does not record it.
  The analysis resolves each reference with a second `ProofOrigins`
  that also follows type-only imports, exports and re-exports
  (`EdgeKinds::ValuesAndTypes`), and follows type aliases up to 16 deep.
  The walk is breadth first, so it reaches each alias at its smallest
  depth and the order of union members does not change the result. Each
  distinct alias that a site names starts one walk per run, and the walk
  visits each alias that it reaches once. Two aliases that name one
  shared alias each start a walk, so both walks visit the shared alias.
  An import type
  resolves through the import that the extractor records for it, with one
  index of the imports of each module. The resolve stage resolves each augmentation specifier with the
  import resolver (`ResolvedModule::resolved_augmentations`), so a
  tsconfig path alias works. The resolve stage gives one type-only named
  import for each name that the augmentation declares, with a qualified
  name such as `Plugins.Options` for a namespace member. When the target is
  a project file, the graph adds a type-only edge for each top-level name.
  The edge credits only a type-space declaration (an interface, a type
  alias or a type-only namespace), never a value of the same name. The
  member pass credits each qualified name as a namespace member use. Cycle
  detection skips the edge. An npm package target gets no edge: extraction
  credits the package. A class that an augmentation merges into gets no
  credit. A module
  augmentation forges a proof only when it declares a name that the named
  module exports as a proof type, or a member of one. For a package, the
  name must be a listed proof type of the package or a name that an
  allowed module forwards. An augmentation of another interface in the
  same module does not count.

  Known limits of the forging check:

  - `satisfies`, a non-null `!`, `any`, object spread and `typeof` of a
    value stay outside the check: the type of a value needs type
    information.
  - Fallow does not read the export names of a package. So two package
    stars in one allowed module protect no name through the stars.
  - A package that only a tsconfig `paths` entry maps to project source,
    with no package link, is not a package module. Another compilation can
    map the same name to other code.
  - A module augmentation counts only for interface, type alias and
    namespace declarations. A `declare module` in a script file is never a
    finding, also under `moduleDetection: force`.
  - The check follows type aliases up to 16 deep.
  - A star of a package or of an unresolved module can forward any name.
    So a namespace that another star of the same module forwards is not
    followed.
  - In a namespace body, a type name that a body of the same namespace or
    of an outer namespace declares is not checked. A value wrapper name
    (`Promise`, `Array`, ...) that any body of a namespace with the same
    name declares, also in `declare global`, counts as shadowed, so a
    proof type inside that wrapper is not checked.
  - In a Vue or Svelte component, a type name that two script blocks
    bind, where one block declares it as a local type, is not checked.
  - The client `<script>` blocks of an Astro component are not checked.
    The frontmatter is checked.
  - `matched` labels `declare let` and `declare var` as `(declare const)`.

  Both checks read
  `ModuleInfo::proof_facts` after resolution, so
  `release_resolution_payloads` keeps the facts while such a rule is on.
  Each proof producer rule also checks the `tsconfig.json` options that
  keep phantom proof types apart: `strictNullChecks` and
  `strictFunctionTypes`, each defaulting to `strict`
  (`crates/core/src/analyze/policy/tsconfig_soundness.rs`). An unset
  `strict` is on for TypeScript 6 and later. The installed `typescript`
  package or the nearest `package.json` range gives the version. A package
  that resolves outside the project read scope counts as missing, except a
  linked package of a pnpm or Bun global store. With no
  version, the check counts `strict` as on. The check reads the nearest
  `tsconfig.json` of each TypeScript file in the rule scope, up to the
  project root, and stops at a Deno config. A solution-style config
  (`files: []`) stands for the leaf configs of its `references` tree
  inside the root, and the check reports a leaf only when its `files` or
  `include` patterns hold a file in the rule scope
  (`crates/core/src/analyze/policy/tsconfig_leaves.rs`). A config whose
  `extends` chain does not resolve is skipped, because the missing parent
  can set `strict`.
  Import rules follow re-export chains. A named or default import or
  re-export through a barrel is judged against the zone of the module that
  declares the symbol, and `to_path` is that origin module. The optional
  `via_path` field names the barrel. The pass reports one finding per
  importer and origin module. A direct import of the origin wins over a
  barrel import. When a hop in the chain breaks the rules of the zone that
  owns the re-exporting file, only that hop gets a finding. Namespace, star
  re-export, and side-effect edges stay judged by the direct target (issues
  #2939, #5830). A zone can list the globs of its public
  entry files in `publicFiles`. A file of another zone may then import only
  those files of the zone, also a zone without a rule. A zone rule is
  checked first, so a forbidden deep import gets one zone-rule finding, which
  omits `reason`. An allowed deep import gets `reason: "internal_file"` and
  `public_files`. The chain walk stops at the first public entry
  file and judges the import by that file. On an `autoDiscover` zone, each
  glob is relative to each discovered folder, and the fallback zone of the
  parent patterns gets no public files (issue #4760).
- Framework and component intelligence:
  `crates/core/src/analyze/react_intel.rs`, route and render analyzers, and
  `crates/core/src/plugins/`.
- Unread component props: `crates/core/src/analyze/unused_component_prop.rs`.
  The React arm reads two facts. `react_props` rows with the source `Binding`
  are destructured props without a reference. `react_unread_declared_props`
  holds the members of a same-file props type that no component of the type
  reads. The extractor applies the abstain rules of the second fact, because
  they need the syntax tree
  ([extraction internals](extract-internals.md#unread-members-of-a-react-props-type)).
  The analyzer skips `react_props` rows with the source `TypeMember`, so each
  prop has one finding. It also skips a component that a package or framework
  entry point exposes, carries a retained visibility tag, has a cross-file value
  use outside JSX tags, or is an unused export with no local render. For the
  second fact, one such component in `type_components` is sufficient, in each
  source order. `unusedComponentProps.ignorePattern` matches the local name: the
  destructure alias, the prop name, or the props parameter. Prop drilling,
  duplicate prop shapes and the component context read `react_props` only.
- Duplication: `crates/engine/src/duplication.rs` and
  `crates/engine/src/duplication_detector/`.
- Health, hotspots, ownership, targets, coverage gaps, and styling:
  `crates/engine/src/health/`.
- Security candidates: `crates/core/src/analyze/security/` with matcher data
  owned by `crates/security/`.
- Feature flags: extraction facts in `crates/extract/src/flags/mod.rs`, project
  analysis in `crates/engine/src/flags.rs`, and extraction helpers exposed by
  `crates/engine/src/feature_flags.rs`. A read such as `useFlag(FLAGS.X)`
  resolves in the extractor when `FLAGS` is a module-level `as const` object
  or a string enum. When `FLAGS` is imported, the extractor keeps the read in
  `ModuleInfo::flag_registry_facts`, and `crates/engine/src/flag_registry.rs`
  resolves the key from the exporting module. The extractor has no
  semantic scopes, so it records each parameter and nested binding with a
  registry name as a shadow for its function or block. The engine does not
  resolve an import from a declared dependency that is not a workspace
  package. The user patterns of the
  `flags` config section apply during the parse, so one parse gives every
  flag. `cache_config_hash` folds those patterns into the parse cache key,
  and every parse that writes the cache must pass
  `ResolvedConfig::flags.patterns()`.
- Flag retirement (`fallow flags --retirement`): the extractor stores guard
  facts (`FlagSiteFacts`: identical branches, a guard with no code in any branch, a
  Vercel `flag()` definition) on each `FlagUse`, and literal `const` flags
  and definition bindings in `flag_registry_facts`. These facts stay out of
  the per-site `feature_flags[]` array.
  `flags::analyze_feature_flags_for_retirement` returns the same flags as
  the plain scan plus `flag_retirement::RetirementFacts`, and it keeps the
  dead-code results of the pass the scan already runs.
  `flag_retirement::aggregate_flags` groups sites by kind, SDK, name and
  workspace. It takes every site of the project and a scope predicate,
  because the read reasons count reads outside the scope.
  `crates/engine/src/flag_age.rs` reads age from `git blame` (default) or
  `git log -S`, counts days against `AnalysisClock`, and caches results in
  `flag-age.json` for the current HEAD. `crates/engine/src/flag_vendor.rs`
  reads the `--flag-state` export (schema version 1, capped at 16 MiB,
  unknown fields rejected) and adds the four vendor reasons. Only SDK rows
  match the export, and only the rows of the SDK that the export `source`
  names when the project has that SDK. `vendor-only` rows need a
  whole-project run. `crates/engine/src/flag_report.rs` is the one entry
  point that the CLI and the API call, so both surfaces build the same
  block. The regression gate lives in `crates/cli/src/regression/flags.rs`
  and works only with `--retirement`. Every retirement action is
  `auto_fixable: false`.

## Accuracy invariants

- Fallow's default analysis is syntactic and has no TypeScript compiler
  dependency. Type-aware refinement is explicit opt-in through the
  version-matched sidecar and may only refine Fallow-owned project questions.
- Type-aware public API traversal follows checker symbols that resolve to
  project-local declarations. Parameter names and generic type parameters are
  not reusable private types.
- Complete semantic confirmation may remove unmatched syntactic private-leak
  guesses. Partial or unavailable evidence retains the original finding.
- Overlapping TypeScript projects deduplicate API entries and coupling edges by
  stable semantic identity.
- Prefer conservative advisory output over noisy speculation.
- Preserve entry points, re-export chains, workspace edges, type-only usage,
  framework conventions, and suppression behavior through the full pipeline.
- Class instances stored in object literals retain their property-path identity
  through lexical aliases, static computed access, and nested or defaulted
  static destructuring.
  Dynamic keys credit every proven target below the receiver, which can hide a
  finding but cannot invent one. Namespace-qualified constructors require a
  real namespace import and emit a typed access fact. Exported containers emit
  a separate typed property fact that the member pass joins through named and
  re-exported imports; ordinary dotted member accesses are not treated as
  namespace constructors.
- A typed property fact whose type name the module neither declares nor
  imports resolves to a global declaration file: a `.d.ts`, `.d.mts` or
  `.d.cts` file without exports and without an import declaration. When more
  than one such file declares the type, only the nearest files count: the
  files that share the longest directory prefix with the module. Thus each
  Worker package of a monorepo uses its own `Env`. The type map of an
  interface includes the properties of each local interface that it extends,
  also through a qualified name such as `Cloudflare.Env`. Declarations of one
  interface name merge their properties. A property typed by a
  type import (`import("./room").Room`) keeps the import as its type, and the
  member pass resolves it through the type import edge of the declaring file.
  This is how a Cloudflare Worker `Env` from `wrangler types` reaches the
  Durable Object class of a binding. The extractor reads the `env` import of
  `cloudflare:workers` as a receiver of the type `Env`, and `this.env` in a
  subclass of `DurableObject<E>`, `WorkerEntrypoint<E>` or
  `WorkflowEntrypoint<E>` of `cloudflare:workers` as a receiver of the type
  `E` (issue #4548). Known limit: only code in a function body reads these
  receivers. A stub at the top level of a module
  (`const stub = env.ROOM.getByName("x")`) gives no credit.
- A class that `implements` an interface keeps each required (not optional)
  member of the interface. The extractor records each plain-identifier parent
  of an `interface X extends Y` as an `InterfaceExtends` fact. The member pass
  follows these edges, in the same module and through imports, so a class also
  keeps the required members that the interface inherits (issue #5299).
  `members/package_contracts.rs` also resolves type aliases, intersections,
  `Required`, `Partial`, `Readonly`, `Pick`, `Omit`, `Record`, namespace
  interfaces (`Space.Inner`), and implemented classes.
- A class member that a type of an installed package or a project contract
  requires is used (issue #7231). `members/package_contracts.rs` follows
  `implements` and `extends` from the class to each project type, project base
  class, and package import, also through a project interface, a project base
  class, a type alias, and a re-export. A subclass keeps each member that an
  `abstract` project base class requires (including `protected` members), and
  an implementer keeps each non-optional member of a project type alias,
  utility type, namespace interface, or class. Optional members and concrete
  base members stay reported when unused. `members/package_declarations.rs`
  then reads the declaration file, which `resolve_type_declaration` finds.
  This runs only for a member that is about to be reported, so a project
  without such a member reads no declaration file.
  - The class keeps the members that the type names, optional members included.
    It keeps no `static` member. Each other member is still reported.
  - The walk follows type aliases, intersections, `Partial`, `Required` and
    `Readonly`. `Pick` and `Omit` with literal keys limit the members, in the
    package and in the project. A type parameter stands for an unknown type,
    except in a project alias such as `type Local<T> = T` in the same file.
  - A `declare module` block of the project adds members to the package type. In
    a file without an import or an export, the block replaces the package.
  - `resolve_type_declaration` uses the lookup of TypeScript: `exports`
    conditions, `typesVersions`, the `types` and `main` fields and the `@types`
    packages. It tries the `import` condition before `require`, and the other
    way around in a `.cts` file. It accepts the `node` condition. It does not
    read `moduleResolution`, `customConditions` or `typeRoots`.
  - The pass reads a declaration file only inside the project root or in a
    `node_modules` directory.
  - When a package interface is not readable, the class keeps each instance
    member that is not `protected`. Examples are a package that is not
    installed, a mapped type and an index signature. A key that `Omit` removes
    is still reported.
  - An interface that a scoped `usedClassMembers` rule names, in the config or
    in a plugin, does not count as not readable. A rule that also names a base
    class applies only to a class with that base. The interfaces of
    `@angular/*` and `@ionic/*` do not count either, because their hook names
    are built in.
  - A global type in an `implements` clause gives no credit. When a package type
    extends a global type such as `Error`, `global_type_members` gives the
    members. A global type that is not in that list makes the type not readable.
  - A base class that is not readable gives no credit here. The rule for
    `override` members of an external base still applies.
- A static key of the annotation object in `makeObservable(this, {...})` or
  `makeAutoObservable(this, {...})` is a read of `this.<key>`, because MobX
  reads each named member when the constructor runs (issue #5297). The callee
  must be a named import of `mobx`. The call must be in an instance method of
  a class, not in a `static` method or a nested `function` with its own
  `this`. A key with the value `false` excludes the member from MobX, so it
  gives no credit.
- A factory credits the class that it returns in these forms (issue #5298):
  the last top-level statement is `return new X()`; every return gives
  `new X()` and the body ends in `return` or `throw`; every return of a
  static method that is not `async` and not a generator gives `new Self()`
  through instance methods that return `this`. A class without own
  members qualifies when it has a parent class, so the credit reaches the
  inherited members. A destructured property of an object factory result
  (`const { ctx } = newService()`) resolves as the property path `ctx` of the
  result. The member accesses of a module are not scoped, so this credit
  applies only when each binding of the local name in the module is a
  destructure of the same property of the same callee (for example
  `const { ctx } = setup()` in each test of a file), and the pattern gives
  the property no default value. A parameter, an import or another
  declaration of the name stops the credit. A pass-through wrapper resolves as
  the call that it returns (issue #5366): a module-scope function that is
  not `async` and not a generator, with one `return` or a concise body, whose
  result is a bare call `callee(...)`. So `const { ctx } = setup()` with
  `const setup = () => newService(db)` reads the result of `newService`.
  The wrapper gives no credit when a parameter or a local declaration of the
  wrapper binds the callee name, when the call is optional, or when the
  wrapper has more than one `return`. A wrapper chain resolves to the first
  name that is a factory or that is not a wrapper. Known limit: a receiver
  that a second local helper builds again
  (`const setup = () => { const { ctx } = newService(); return { ctx }; }`)
  needs type inference and gives no credit.
- A typed Svelte context counts as a factory of its value type (issue #7232).
  `new Context<T>(name)` of `runed` gives `T` for `Ctx.get()`,
  `Ctx.getOr(fallback)` and `Ctx.set(value)`. `createContext<T>()` of `svelte`
  gives `T` for both functions of the pair. The context must be a
  module-scope declaration with an explicit type argument. The dotted name
  `Ctx.get` is the callee name in the facts, and it resolves through
  re-exports of `Ctx`. A function that only returns such a read is a factory
  too, when it is in the module that declares the context. A subclass of
  `Context`, `import * as runed` and `$derived(Ctx.get())` are not followed.
  A static method that returns `Ctx.set(new Self(...))` gives an instance of
  its class when `Ctx` is an import or a runed context of the module. The `set`
  of another local object can return a different value.
- A read directly on the call of a static factory credits the class (issue
  #7325): `Store.create().value`, `(await Store.load()).value` and
  `const { value } = Store.create()`. The root is an import, a class of the
  module, or `ns.Store` with a namespace import `ns`. The extractor records one
  fact for each callee, with all the members that the module reads. It cannot
  know if an imported method is `async`, so a read without `await` has its own
  fact, and the member pass drops it when the class has a matching
  `AsyncStaticFactory` fact. A pattern with a rest element or a key without a
  static name gives no credit.
- Markup of a component reads a factory result in two forms: a top-level local
  of the script (`const c = make()` or `const c = Store.create()`, then
  `{c.open}`) and a call in the markup (`{make().open}`). This applies to Svelte,
  Vue with `<script setup>` and Astro. The callee must be a named or default
  import. A template local, a parameter or a catch parameter with the name of
  the import hides it, in a script too. A nested `const` or `let` does not hide
  it when it reads the same export again, or when it has no initializer. A
  type-only import has no value to
  hide. A name that the Svelte instance script declares hides the same name of
  the module script.
- A name with different bindings in a module resolves in lexical scope, so the
  result of `const store = createStore()` in one function does not credit the
  reads on `store` in another function. A read of a property resolves through
  the type of the result: `ctx.admin.hit()` credits the class of `Ctx.admin`
  when the local function declares `Ctx` as its return type or returns
  `new Ctx()` (issue #7489). An object literal that the function returns comes
  before the declared type. When the literal has a spread or a computed key, or
  when the function returns it through a local, the declared type also gives
  credit. Fallow matches the function by name and does not follow a new
  assignment, so a parameter with the name of the function also gives credit. A
  destructured read (`const { hit } = ctx.admin`) and an opaque use
  (`Object.keys(ctx.admin)`) resolve in the same scope. One exception prevents
  a false positive (issue #7289): a helper can pass the instance on under the
  same name (`const store = await createStore(); return { store }`). A read
  credits that factory result when both of these conditions are true:
  - The helper uses its local as a value, for example in a `return`, an
    argument or an object. A local that has only member reads stays in its
    scope.
  - The declaration of the local that is read does not show the value. Such a
    declaration is an untyped parameter, a destructured value, a `let` without
    a value, `const store = ctx.store`, or a call of a local function that is
    not a factory. A `new` expression, a literal, or the type of the local
    itself shows the value.

  The credit goes by name, so an unrelated local with an unknown value and the
  same name also gives credit. Known limits: a value from a `catch` parameter, a
  `var` that is read after its block, and an imported helper without a return
  type that wraps the factory give no credit. The code is in
  `crates/extract/src/visitor/visit_impl_passed_on_locals.rs`.
- An `instanceof` test can add a class to a member read. Fallow keeps
  the declared type of the receiver. It also checks each successive guard,
  both branches of a conditional, and the right operand of `&&` or `||`.
  A `while` body uses the positive outcome. After the loop or an early
  exit, Fallow checks the outcome that permits the next statement in the block.
  The receiver can be a path such as `this.error`. The class can be a
  namespace member such as `errors.Missing`.

  For `e instanceof A || e instanceof B`, a read can use either class.
  Fallow credits both. The visitor checks up to 128 nodes per test and
  keeps up to 64 active guards. It does not infer a guard from a predicate
  function, an assertion call, a switch case, or a template.
  See `crates/extract/src/visitor/visit_impl_instanceof_guards.rs`.
- Local declarations in different functions can use the same name for
  different classes. The visitor records the class at each read of a
  typed destructured parameter, a `useMemo` result, a Svelte context, or a
  Pinia store. A named parameter type can follow the function that uses it.
  Templates and path lookups keep the first class in the module map.
  A read can have no class of its own, for example a callback parameter
  without a type. Local declarations can bind that name to more than one
  class. Each read of the name then also credits the last class that Fallow
  recorded for the name. This credit can hide an unused member of that class,
  but it does not report a used member.
- A member name probe (`"name" in value` or `Reflect.has(value, "name")` with
  a static name) is a `MemberNameProbe` fact. The member pass credits class
  members with that name only in the probe module and in its direct import
  neighbors (the modules that it imports and the modules that import it). A
  type-only import is not a neighbor link. A probe in an unreachable module
  gives no credit. Probes often check common
  names such as `message` or `type`, so a project-wide credit by name would
  hide unused members in unrelated classes. A plain `value.name` read on an
  untyped value gives no credit. `Object.hasOwn` and `hasOwnProperty` are not
  probes, because they do not see a getter or a method on a class prototype.
- A member of an exported TypeScript namespace is a `NamespaceMember` on the
  export. A member of a nested exported namespace has the dotted path from
  the root (`Inner.x`). A nested namespace without `export` is local to the
  body, so its members are not recorded. The visitor records `N.a` as a
  member access. The semantic pass (`crates/extract/src/namespace_member_uses.rs`)
  adds a `NamespaceMemberUse` fact for each use that a member access does not
  record: a chain of two or more links (`N.Inner.x`, the type `N.Inner.T`), a
  value that leaves its chain (an argument, an object value, a spread), and a
  reference inside the namespace body. The pass follows a `const` alias that
  is not exported (`const M = N.Inner; M.x`) and records its reads as reads
  of the root, so the alias itself is no escape. Scope resolution of the semantic model
  keeps a shadowed name from giving credit. A type that needs every member of
  an enum, such as `` `${E}` `` or `const x: E = 1`, gives a fact with the last
  path segment `(values)` (`crates/extract/src/enum_type_uses.rs`). It credits
  enum members only. An inline import type
  (`import("./x").N.a`) has no local binding, so the pass keys its qualifier
  by the source (`import(./x)`), and the member pass reads that key as a
  namespace import of the target module. A `typeof` import type is a whole
  use of the qualifier. The member pass stores a whole
  use as the marker `*` or `Inner.*` in the accessed-member set, so the
  re-export propagation carries it like any other member name. The marker
  applies to namespace members only. The pass records the same uses for
  every import binding and for each exported enum and class, because it does
  not know at extraction time which binding is a namespace, an enum or a
  class. When a whole enum or class value leaves its chain
  (`takesEnum(Shape)`, `{ ref: Size }`, `run(Adapter)`), the member pass
  stores the marker `(escape)`. The marker counts each member of the enum as
  used, as for `Object.values(Shape)`, and each static member of the class.
  An instance member of an escaping class keeps its finding, because only an
  instance reads it. A chain `Class.prototype.member` counts the instance
  member `member` as used. When a class is a property value of a `const`
  object literal in the same module (`const holders = { ws: Socket }`),
  `holders.ws.prototype.member` and `holders[name].prototype.member` count
  `member` as used too. A computed key that is not a string literal can
  select each class of the holder. The holder can also be exported
  (`export const holders = { ... }`, `export default { ... }`, or a `const`
  that `export default holders` names). For each value under a static key,
  extraction stores a `HolderValue` fact with the export name, the key, and
  the root binding of the value. Another module can then import the holder
  and read `holders[name].prototype.member`: extraction records the read as
  `[].prototype.member` on the import (a static or string-literal key keeps
  its key). After the direct accesses of all modules are collected, the
  member pass follows one hop: from the holder export, also behind
  re-exports, to the class under each key that the read selects. A value
  can also be an export of a namespace import (`{ csv: formats.Csv }`). The
  pass does not follow objects built at runtime, spreads, or values passed
  through function calls. A key that contains `.` is not followed. A
  string-literal key `'[]'` has the path of the any-key read, so a read
  through it selects each class of the holder. The superclass call of
  `class Sub extends mixin(Base)` is not an escape. A class field alias (`levels = Level`) is an
  escape for a namespace but not for an enum: the fact carries
  `class_field`, and the visitor follows the reads of the field through
  `this.levels` and the component template. The visitor does not follow a
  field that holds a namespace member (`levels = ns.Level`), so that field is
  an escape for an enum too. The pass records the same uses for the bindings
  of `import()` and `require()` calls. It follows a `const` destructuring
  pattern and an `import M = ns.Level` alias. A component template can read
  each top-level binding of its script, so an alias there is an escape. An
  import edge without a local name (`(await import('./x')).Level.High`, or a
  glob over many modules) is an escape of the export or of the whole module.
  A glob credits enums and static class members, but no namespace member,
  because code cannot read a type from a module object.
  A declaration file and a member of a
  namespace that is reported itself are never reported. The member scan of an
  entry point reads only store members, so its enum, class and namespace
  members are not reported either, unless `includeEntryExports` covers the
  file (issue #4990). The members of an enum that a public package entry
  re-exports (`export *`, `export { E } from`, `export * as ns`, also through
  more barrels) are not reported either (issue #5261). The public package
  entries are the entries of a root package that is not private, the entries
  of the workspaces that `publicPackages` selects, and the source-index
  fallback of such a package. Class members use the same set, plus every
  transitive project base class of a published class, because consumers of the
  published subclass inherit its base members. For enum
  members, the set does not include an entry that is consumer-checked or that
  `includeEntryExports` covers. A workspace entry outside `publicPackages` is
  internal, so fallow reports the unused members of the enums that it
  re-exports.
- A workspace package outside `publicPackages` that is not
  `"private": true`, that has an `exports`, `main` or `module` field, and
  that has findings on its entry surface gets one `public-package-candidate`
  workspace diagnostic (issue #5335). The entry surface is the same set that
  `publicPackages` uses: the entry files of the package and each declaration
  that an entry exports or re-exports. The dead-code pass records the entry
  after its detectors run. It counts each finding on the surface whose rule
  is not `off` for its file and that `ignoreFindings` does not cover. A
  baseline applies later, so it does not change the count. A workspace scope
  keeps only the entries of packages inside the scope, and a change, diff or
  file scope drops every entry (`apply_scope` in the engine). The entry
  changes no finding. A package whose entry publishes no
  declaration with a finding, for example an `export {}` entry, gets no
  entry.
- A workspace package stays in the repository (`stays_in_repository` in
  `crates/core/src/analyze/public_packages.rs`) when `"private": true` is set,
  or when its manifest declares no consumer surface (`exports`, `main`,
  `module`, `types`, `typings`, `source`, `svelte`, `style`, `sass`,
  `browser`, `bin`, `publishConfig`, or a non-empty `files` array) and its
  directory has no default Node entry file (`index.js`, `index.json`, or
  `index.node`). Production files of such a package may use dependencies
  declared in ancestor manifests (both for `unlisted-dependency` and for
  ancestor dependency credit). Bundled-sibling credit in
  `unused_deps_bundled.rs` still requires `"private": true`, an unnamed
  manifest, or a TypeScript runtime entry (`is_source_only`). That entry is the
  `.` subpath of `exports`, every subpath except JSON and style files when there
  is no `.`, or `main` and `module` without `exports`. Each runtime condition
  must name a TypeScript file. A `publishConfig` with `main`, `module`,
  `exports` or `directory` removes this credit.
- A Pinia state key read through the `$state` object of a known store is a
  read of that store member: `store.$state.key`, `store.$state['key']` and
  `const { key } = store.$state`. Any other use of a store `$state` value (a
  call argument, a spread, an alias, a type assertion, a dynamic key, a rest
  or dynamic-key destructure) marks the whole store as used. A whole write
  `store.$state = { ... }` reads no key (issue #5168).
- In a getter or an action of an option store, `this.$state.key`,
  `this.$state['key']` and `const { key } = this.$state` read `key`. Any other
  use of `this.$state` reads every key of `state`, but no getter or action. A
  whole write `this.$state = { ... }` reads no key. An alias of `this`, such as
  `const { $state } = this`, is not tracked (issue #5203).
- A property of an object type typed `ReturnType<typeof useFooStore>` binds
  to the store factory, also when it is nested or destructured:
  `(deps: { store: ReturnType<typeof useFooStore> }) => deps.store.key` reads
  `key`. The type name of such a property is `ReturnType`, so the lookup by
  type name alone cannot find the store (issue #5207).
- A plugin fixture pattern (`fixture_patterns`, for example `**/fixtures/**`
  of Vitest, Jest and Playwright) seeds each matching file as a support entry
  point, so the file is never an unused file. Discovery records the files that
  only a fixture pattern seeds in `FixtureSeeds::fixture_only`, and
  drops a file when a directory between it and its outermost fixture
  directory holds a `package.json`. The graph build (`graph_build::imported_fixture_entries`)
  marks such a file consumer-checked, like an entry point that
  `includeEntryExports` covers, when a module outside the fixture directories
  imports a binding from it with a static ES import or re-exports it. A
  fixture file that a checked fixture imports by name is checked too. A
  side-effect import does not count. A file that a dynamic import, an import
  pattern or `require()` loads stays unmarked, and so do the files that only
  it imports (`graph::untracked_load_targets`). The default export of a checked fixture file stays used, because a
  tool can also load the file by path (issue #5082).
- A `tsc -p <dir>` project that type-checks its own files in place seeds
  them with `PathRule::fixture_like` rules. Discovery records a file that
  only such rules seed in `FixtureSeeds::fixture_like_only`. A file that a
  fixture pattern also seeds stays in `FixtureSeeds::fixture_only`, so its
  default export stays used. The graph build checks it with
  the fixture rule above: a module that is not such a file imports a binding
  from it, or a checked file does. A type test that only another type test
  imports keeps public exports. The default export of a checked fixture-like
  file needs an importer, because no tool loads the file by path
  (issue #5673).
- The Lit arm of `unrendered-component` credits a custom element when a
  reachable module constructs its class with `new` (issue #5748). The detector
  resolves `new` calls from `ModuleInfo::callee_uses` and
  `SemanticFact::NewDynamicImportMember` through static imports, dynamic
  imports, CommonJS `require`, and barrel re-exports to the declaring class.
  Destructured dynamic imports (declarations, `.then()` callbacks, and object
  assignments) and `require` calls keep their aliased local names through
  `destructured_locals`, so `{ default: MyEl }` and `{ MyEl: LocalEl }` resolve
  to the same class. Type-only imports,
  `instanceof` checks, static member reads, unrelated classes with the same
  name, and `new` calls in unreachable modules give no credit.
- Keep issue identity and ordering deterministic. Baselines, audits, editor
  diagnostics, and review comments depend on stable keys.
- A name supplied by two different `export *` sources is not exported by the
  barrel at all (ECMA-262 ResolveExport returns `ambiguous`). The contributing
  declarations are therefore unknown rather than dead. Unused exports, member
  findings, unrendered components, and unprovided injects abstain instead of
  attributing the barrel mistake to a source file. `export type *` collides the
  same way: it drops the value namespace, so two value declarations behind it
  collide in type space alone and type-space abstention applies there too.
  `ModuleGraph::ambiguous_star_exports` exposes collisions for reporting, while
  `ModuleGraph::ambiguity_participants` identifies their canonical declarations
  for detector gates.
- `default` is one importable name that either side may spell two ways, and
  reference attachment matches on the name, not on the spelling (issue #2374).
  An export declares it as `export default x` or as `export { x as default }`;
  an import names it as `import x from './impl'`, as
  `import { default as x } from './impl'`, or as the ambient
  `declare module '<specifier>' { export { default } from './impl' }` form,
  which records one named type-space import per specifier. A CommonJS
  `exports.default = x` declares the same binding and is recorded under the
  same written name. A default import of a CommonJS module binds its module
  object, also when the module sets `exports.default`. A module without a
  `default` of its own gets an implicit default binding in the graph. The
  default import credits the members that it reads
  (`narrow_cjs_default_references`), or every export when the binding
  escapes. Every pairing credits the target's default export, and a
  `export { default } from` chain carries that credit hop by hop. A plain
  `export *` still never forwards `default`, so the shape that reaches a
  default through a star is the namespace object, not the star surface.
- A named re-export whose source forwards the name only through `export *`
  credits every re-export on the way, not only the declaration (issue #6691).
  `effective_declaration_route` walks the star hops from that source. The
  walk stops at each module that names the binding in a re-export of its own
  (`export { x } from`, `export { y as x } from`, `export * as x from`, or a
  re-export of an external package). Such a module is a forwarder. Its
  export slot receives the references, and the scheduler visits its
  re-export entries again, so the hops behind it get their credit from the
  normal named propagation. Only when star hops alone reach the declaration
  do the references go straight to the declaration slot. Without the stop,
  the forwarder is reported as an unused export, and `fallow fix` removes a
  line that an import resolves through.
- An import binding that a module only re-exports
  (`import { x } from './a'; export { x };`) does not credit `a.x` through
  the import (issue #6694). The extractor records the specifier as a
  re-export and emits `SemanticFact::ForwardOnlyImportBinding` when every
  reference to the binding is a local `export { x }` specifier.
  `attach_symbol_reference` then skips the import, and the re-export edge
  carries the credit when something uses the re-exported name. The named
  propagation then also passes the import of the forwarder to `a.x`, as a
  reference from the forwarding file, so `--trace` and `--impact-closure`
  list a used forwarder as a `pass-through` consumer. The unused-export
  result equals the result of `export { x } from './a'`. A binding that the module
  also reads, or exports with `export default x`, gets no fact and keeps the
  direct credit. `unused_import_bindings` does not list such a binding: the
  import still loads the module at run time, and import elision reads that
  list.
- The namespace object walk of Phase 2c (`credit_namespace_object`) follows
  a named re-export that resolves to a namespace object of another module
  (issue #6692). With `export * as inner from './m1'`, `export { deep } from
  './m4'` in `m1` and `export * as deep from './m2'` in `m4`, a whole-object
  use of `inner` credits every export of `m2`, because `inner.deep` is the
  namespace object of `m2`.
- The module that holds an `export * as ns` line is a consumer of that
  namespace when it imports the name from another barrel that forwards it
  back (issue #6714). Phase 2c skips only an import of the seed barrel from
  itself.
- `export {} from './x'` records a side-effect import of `./x`, as
  `import {} from './x'` does (issue #6695). The statement binds no name, but
  it loads the module.
- A file that only re-exports has no exemption from `unused-file` (issue
  #6693). When no reachable module imports it, it is reported, also when its
  re-export sources are reachable, and for every re-export syntax.
- That name collapse is scoped to modules whose `default` really is a default
  export. A CSS Module exports one `ExportName::Named` per class and never an
  `ExportName::Default`, so a class spelled `.default` stays an ordinary name:
  a plain `import styles from './x.module.css'` binds the whole class map and
  names no single class, and `narrow_css_module_references` remains the only
  thing that credits classes, from the member accesses the consumer writes.
  `NamedDefaultSpelling::for_target` decides that from the target path with
  `is_css_module_stylesheet`, which tracks the extractor's own CSS Module set
  (`.module.css`, `.module.scss`, `.module.sass`, `.module.less`). The
  narrowing gate uses that same resolved-target set, so extensionless and
  path-aliased imports receive identical member and whole-object handling.
- A barrel can forward the class map: `export { default as ui } from
  './ui.module.css'` (issue #5162). The effective export index seeds an
  implicit `default` binding for each CSS Module, as it does for an SFC file,
  so the re-exported name resolves and its importers credit the barrel export.
  The namespace re-export pass treats the edge like `export * as ui`: it
  credits the classes that consumers of `ui` read, through every outer barrel,
  and credits every class on a whole-object use. Duplicate-export grouping
  keeps one location per binding that several barrels forward from one
  module outside the group, so such a chain is one origin.
- `import X = require('./x')` is the TypeScript spelling of a CommonJS require
  binding, so the extractor records the same non-destructured require call a
  `const X = require('./x')` declaration records (issue #2365): one CommonJS
  namespace import with the local binding, which makes `X.member` narrow the
  target's exports and a whole-object use of `X` seed the exposed namespace
  closure below. The binding is classified for type and value usage the same
  way an `import * as X` binding is, so `X.SomeType` in a type annotation
  narrows the target's type exports rather than leaving them uncredited, and it
  is registered as a namespace-import local, so a bare reference that hands the
  module object on records a whole-object use exactly as it does for
  `import * as X` (issue #2377). A binding nothing references is reported as an
  unused import binding, the same verdict an unreferenced `import * as X` gets:
  TypeScript elides the declaration, so it must not credit the target's
  exports, while the edge itself keeps the target reachable.
  `import type X = require('./x')` is the one spelling TypeScript erases
  completely, so the require call carries `is_type_only` and dependency
  classification treats it exactly as it treats `import type * as X from
  './x'` rather than claiming the package is imported at runtime.
  `export import X = require('./x')` at file level earns a whole-object use of
  the binding: the module object reaches consumers the graph cannot enumerate,
  so every export of the target is credited the way `export { X }` credits a
  namespace import, which is what keeps an entry point that only re-exports the
  binding from reporting the target's whole surface (issue #2373). It is also
  exempt from the unused-import-binding verdict above, since it has no local
  reference by construction. The credit is unconditional, matching the twin,
  which has no condition either: `narrow_namespace_references` matches
  `whole_object_uses` against the local name of an import edge of the same
  file, and a file-level `import X = require(...)` owns that name outright,
  because a second root binding of it is a duplicate-identifier error. A
  same-named require in a nested scope (`const X = require('./other')` inside a
  function) can still collect the mark, which over-credits `./other`; that
  direction loses a finding and never invents one, whereas withholding the
  credit reported every export of the real target as unused. The credit inside
  a namespace body is defensive leniency only: TypeScript
  rejects `namespace N { export import X = require('./x') }` with TS1147.
  What the exported form does not record is an export row for the binding
  itself, so unlike `export { X }` it never surfaces as an unused export; the
  target credit is identical either way, and the missing row is a deliberate
  miss rather than an invented one.
  `import X = Some.Namespace` is an entity-name reference that aliases a
  binding declared in the same file, not a module, so it records nothing.
- An ambient-module star re-export (`export *` or `export * as ns` inside a
  `declare module '...'` body, recorded as a type-only namespace import
  without a local binding) credits the full ES star surface of its target:
  every named export in both the type and the value namespace, never the
  target's `default`, and, through the exposed namespace closure below, the
  same surface of every module the target reaches through its own `export *`
  chain plus every export (`default` included) of each `export * as sub`
  source along that chain, recursively. `export * as ns` adds a type-only
  default import for `ns.default`. Every other type-only import credits type
  space only: a bound `import type { x }`, the ambient named re-export
  (#2349), explicitly type-only ambient re-exports, and `import()` type
  references in TypeScript and JSDoc, so the value half of a same-name type
  and value pair reached only that way still reports.
- The `export type *` and `export type * as ns` spellings of that star
  (issue #2375) carry the same shape with the import's type-only-star flag
  set. They forward the same names with every value meaning erased, so they
  credit the star surface in the type namespace alone: the type half of a
  same-name pair is credited while its value half keeps reporting, and a
  value-only export is credited through the type-space fallback lane, the
  same credit the ambient `export type { x }` form gives. The value-meaning
  erasure reaches the target's own export surface only: they seed the exposed
  namespace closure like the plain star, which carries no lane, so every name
  the target re-exports through its own `export *` or `export * as sub` chain
  keeps both meanings. A same-name type and value pair one hop behind the
  target therefore has its value half credited and stops reporting, where the
  same pair on the target itself keeps reporting. Splitting that closure per
  namespace is tracked as a follow-up.
- The exposed namespace closure
  (`ModuleGraph::collect_exposed_namespace_targets`, issues #2357, #2372,
  #2373) is seed-agnostic. Its seeds are every target whose whole namespace
  object a consumer observes in Phase 2 (an ambient-module star, a
  dynamic-import pattern match through `import()`, `import.meta.glob`,
  Kysely's `new FileMigrationProvider({ migrationFolder })` with a folder
  below the module directory (the files directly inside it, issue #5294),
  `mixinsDir` and `mixinsFiles` of `postcss-mixins` (issue #7241), or
  `require.context` (an `import.meta.glob` with an `import` option observes
  only that export, and one with a `raw` or `url` query, or the legacy
  `as: 'raw'` or `as: 'url'`, observes no export, issue #4532), a bare
  side-effect `require('./barrel')` with no binding, an `import()` without
  a binding whose value escapes (a return value, a call argument, or an
  array element; only a discarded `import()` statement stays a side-effect
  edge), a member read on an un-awaited `import()` binding,
  and a namespace import the graph cannot narrow: a whole-object use, a
  binding handed on without member access, or a binding exported under its own
  name from any module, entry point included) plus every `export * as ns`
  source whose name reaches a consumer the graph cannot enumerate.
- A name reaches such a consumer three ways, and the closure applies the same
  test to all three: it arrives on an entry point's own export surface (the
  public API, `default` included), on a module already in the closure (which
  exposes what its own exposure allows), or at a name some importer uses as a
  whole object (`import { sub } from './barrel'` plus `Object.values(sub)`).
  The search runs outward from each namespace edge along named and plain-star
  re-exports, so its cost scales with the number of `export * as` edges rather
  than with the number of names an entry point re-exports. Every hop must
  uniquely forward the binding, the same rule the Phase 2c walk applies, so a
  barrel that declares its own `ns`, or that receives `ns` from two stars at
  once, exports a different binding under that name and the chain stops
  there. That rule is not restated: `ModuleGraph::forwards_binding` picks the
  namespace and then calls Phase 2c's own `uniquely_forwards_binding`, so the
  closure and the phase it pre-computes for cannot drift apart on what a hop
  forwards. Sitting on an entry point's plain-`export *` closure is not on its
  own proof that a name survives to the entry, so no hop is skipped for it.
  The forwarding check reads the value namespace whenever the source exports
  the name there and the type namespace otherwise, so
  `export type { ns } from './barrel'` on an entry point does not put the
  value namespace object on the surface. Plain-star hops and the closure's own
  chain walk stay namespace-agnostic, like the pre-existing entry-star
  closure.
- The closure follows `export *` and `export * as` chains from each member,
  and carries how much of each member is exposed. A member whose whole
  namespace object is observed exposes every export; a member reached through
  a plain `export *` exposes every export except `default`, which no plain
  `export *` forwards. Star propagation treats a member like an entry barrel
  for its `export *` sources (named exports in both namespaces, never
  `default`) and namespace re-export propagation credits every export of its
  `export * as` sources (`default` included) whenever the member exposes the
  name that `export * as` uses. `export * as default` therefore only carries a
  namespace object onward from an entry point itself or from a member whose
  whole namespace object is observed.
- The namespace-edge seeds and the chain walk run to a fixpoint against each
  other: a target that joins the closure can itself expose the name a further
  `export * as ns` edge forwards to it, and that edge only qualifies once the
  target is a member. Each round widens the closure or stops, so the walk
  terminates, and the closure Phase 2c reads already contains every target
  Phase 2c would credit in full instead of stopping one namespace level short
  of it. The reachability prune the search uses only grows, so a round extends
  it from the members the previous round added instead of rebuilding it, and
  each re-export edge is walked at most once across all rounds. The rest of a
  round is a rescan of the namespace edges still pending, which a chain shaped
  to resolve exactly one edge per round can drive up; real barrel trees settle
  whole subtrees per round and stay in the single digits.
- A member-narrowed namespace import (`ns.one()`) never seeds the closure, a
  binding placed in an exported object literal (`export const API = { ns }`)
  seeds it only when it is also used as a whole object or exported under its
  own name (the namespace-object alias phase follows `API.ns.<member>`
  precisely while the direct-export mark-all stays as before), and a namespace
  re-export on a barrel off the entry surface with no consumer exposes nothing.
  The seed's own credit keeps its shape: a runtime whole-module edge credits
  the namespace object, `default` included; the ambient star form credits the
  star surface without `default`.
- Reachability gates the seeds issues #2372 and #2373 add, and nothing else.
  A target no entry point reaches, observed only by a consumer in this graph,
  is not seeded: that consumer is unreachable too, the report already calls
  the target an unused file, and crediting its chain would only stack
  unused-export rows underneath the unused-file rows. The same holds for an
  `export * as ns` source no entry point reaches. The test applies to the
  seed, not to the observer, so a whole-object use inside an unreachable file
  still suppresses the reachable target's whole chain, the same way the
  pre-existing mark-all already suppresses the target's direct exports from
  such a file; deleting the unused file the report names brings the chain back
  as unused exports on the next run.
- The ambient seeds are not gated, and neither is the chain walk. A
  `declare module 'pkg'` body states the shape of an external module id: its
  observers are importers of that id, outside this graph, so where the shim
  and its target sit inside the graph says nothing about who looks. The chain
  behind an unreachable shim routinely re-enters a module an entry point
  imports directly, and gating it reported exports on files the report calls
  reachable. A re-export edge makes its source reachable whenever the barrel
  is, so only an ambient chain can ever walk out of an unreachable member in
  the first place; a hop that lands on an unreachable module credits it
  through a re-export reference the unused-export detector already discounts
  when nothing reachable reads it. The mark-all sites that feed the closure
  keep crediting the target's own direct exports as before, reachable or not.
- Two seed properties are deliberate and visible in reports. The seed is
  namespace-agnostic, so `export type { ns }` seeds it exactly like
  `export { ns }` and the chain is credited in the value namespace as well:
  `typeof ns.member` keeps a value declaration reachable through a type-only
  re-export. And the seed does not ask whether the re-export itself has a
  consumer, so a namespace binding exported under its own name credits the
  chain behind it even when the report calls that very export unused, the same
  self-inconsistency the unreachable-observer case has.
- The exposed namespace closure is computed once per graph build, in
  `ModuleGraph::build`, and threaded into both phases that read it (Phase 2c
  namespace re-export propagation and the Phase 4 entry-star seed). It depends
  only on `ModuleNode::re_exports`, the entry-point flags, the consumers'
  whole-object uses, and entry-point reachability, none of which any phase
  after Phase 2 mutates. Reachability reads the edge list alone, so the build
  computes it once, before the closure, and hands the same bitset to
  `mark_reachable`.
- Styling and CSS-in-JS extraction must preserve source line mapping.
- Duplication token or normalization changes require the duplication cache
  version to move with the changed semantics.
- A duplication run that shares no parse with the dead-code analysis reports the
  files that it could not read or parse. The token cache stores the parse errors
  of each file, also when the dead-code parse filled the cache, so a warm run
  reports them again. The duplication run does not write these entries to the run
  registry, because the parse stage owns them there.
- Exact duplication uses the configured `exact`, `structural`, or `loose` token
  normalization (plus any `duplication.normalization` overrides). The opt-in `duplication.near` pass is orthogonal: it compares
  function-like spans with semantic shingles while retaining exact results from
  the configured mode. Candidate generation is deterministically bounded and
  reports skipped comparisons instead of hiding incomplete work.
- Template literal tokens carry their static text, cooked as for string
  literals, and string normalization (`ignoreStringValues`) controls that text
  as it controls string literals.
- Regular expression literal tokens carry canonical `/pattern/flags` text with
  flags in alphabetical order. They stay distinct in every detection mode, so an
  exact match breaks across a differing regex pattern or flag set (matching
  subranges outside the regex and opt-in `--near` function matches can still be
  reported).
- Identifier tokens carry an `IdentifierRole` (`Local`, `Free`, or `Member`)
  assigned by the dual-namespace `LocalScopeStack` in `token_roles.rs`.
  TypeScript primitive type keywords (`string`, `number`, `boolean`, `any`,
  `void`, `undefined`, `never`, `unknown`) tokenize as `KeywordType` variants.
  Unblinded modes hash identifier names and primitive type keywords with tag
  `1`, and `All` blinding hashes primitive type keywords to the blind
  identifier hash, so existing v3 modes keep exact hash and `dup:` fingerprint
  parity.
- Some syntax has no token of its own: `?.`, `!`, `#private` names, class
  member modifiers, JSX text, closing JSX tags, the braces of a pattern and type
  operators. The visitor records it as a
  `Detail` of a neighbor token, and normalization adds it to the hash of that
  token. The token count, the token spans and `minTokens` do not change.
  `ignoreIdentifiers` and `ignoreStringValues` blind a detail as they blind a
  token.
- Clone fingerprints do not read the details, because saved `ignoredClones`
  keys and baselines hold these fingerprints. When groups with one fingerprint
  differ in a detail, each gets the suffix `-d<8hex>`, a hash of its details.
- Detection stores the handle in `CloneGroup::handle` before `ignoredClones` and
  `minOccurrences` remove groups. A later filter thus cannot change a suffix.
  Groups below the configured minimums get their handles last, so a group that
  the report does not show cannot change the handle of one that it shows.
- A detail must describe only the code next to it. A pattern gets a mark at its
  start and at its end, not a count of its members, because a count would split
  copies that end before the first different member.
- The last brace of a function has no token and no detail.
- The audit compares groups with `clone_identity`, which always reads the
  details. No file of the user holds this value.
- The one-to-one check of names (`consistentIdentifiers`) reads tokens only. It
  does not check private names and labels.
- `normalization.consistentIdentifiers` keeps the token hashes blind to
  names. Both exact detectors pass their raw groups through
  `detect/consistency.rs` before subset removal. That step groups full-length
  instances by canonical alpha-renaming signature, using bare names for
  `AllRoles` and `Local`-only names for `LocalsOnly`. For each pair of classes
  it then finds every maximal window in linear time and merges pairs that share
  a window. Each window of `minTokens` or more tokens stays a clone. The `near`
  pass does not use the check.
- Near groups carry a required similarity inside the engine and convert to the
  shared output type only at the detector boundary. `CloneGroup::kind()` is the
  canonical way to distinguish exact and near groups after that conversion.
- Extracted-fragment language selection is centralized in the duplication
  tokenizer. Fingerprints preserve extension-specific tokenization, while
  function fragments use the closest JavaScript parser mode for their source.
- Clone-group spread is the exact maximum of same-file interval distance and
  lexical parent-directory tree distance. Its implementation must remain
  equivalent to the pairwise definition without doing pairwise path work.
- Clone fingerprints are based on normalized token sequences, not raw source
  text. Formatting, comments, and line endings therefore preserve identity.
  Reviewed clone keys append the surviving instance count so token changes and
  added or removed copies trigger review again.
- Extraction changes that alter `ModuleInfo` semantics require the parse cache
  version to move with the changed semantics.
- Security findings are verification candidates until an agent or human
  confirms the evidence.
- Some catalogue rows match a callee by name only (`request`, `*.merge`). A
  call of a project function with a shallow-safe body is not a sink. A body
  is shallow-safe when it calls only the shallow builtins of the global
  `Object` in `SHALLOW_OBJECT_BUILTINS` (`Object.assign` only into a fresh
  object), the pure builtins of `Math`, `Number`, and `Array.isArray`, or the
  pure global numeric functions (`Number`, `BigInt`, `isFinite`, `isNaN`,
  `parseInt`, `parseFloat`), and writes a member only one level deep on a
  fresh local. Each shallow-safe proof records the builtin globals it used.
  A module that binds, writes, deletes, or escapes any of those globals
  (directly or through a global-object alias such as `globalThis.Math`)
  keeps the sink. A fresh
  local is a binding that the function declares in its own scope with an
  object literal, `Object.assign({}, ...)` or `Object.create(null)`, and
  never reassigns. The function has no other binding of that name, also not
  in an inner block or a nested function. Any
  other call (also a recursive call), a deeper write, a write to a parameter
  or an outer binding, `new`, a tagged template, `import()` and `delete`
  keep the sink. Extraction applies this check to local functions, inline
  methods, and local class methods (`visit_impl_security_local_callees.rs`),
  and records the export
  names of the shallow-safe module-scope functions in
  `ModuleInfo::inert_function_exports`. A formal parameter without a default
  initializer whose type is a pure non-string scalar function (such as
  `(n: number) => number`, or a non-generic local alias of one) or a local
  class with inert methods also clears its matching calls when no call
  argument uses a type assertion, no class in the module extends that class,
  and the receiver, class, and prototype are not written or escaped.
  Initialized variables require a shallow-safe or `new Class()` initializer
  value; variable type annotations do not override unknown initializers.
  The tainted-sink analysis follows a
  static named or default `import` of a bare callee one hop to its target
  module and reads that list. The call must be in
  `ModuleInfo::imported_call_sites`, which holds a call only when semantic
  analysis resolves its root to the import binding, so a parameter or a
  local of the same name keeps the sink. It does not follow a re-export, a
  namespace import or a `require()`, and an external package has no module
  to read.
- An `ssrf` candidate in code that only the browser runs is dropped
  (issue #5397), because a request from the browser is not a server-side
  request. `security/browser_only.rs` decides this at two levels. A whole
  file is browser code when it imports the `client-only` package, is a
  React Router `.client` module, or has a `"use client"` directive and no
  server export (`getServerSideProps`, `getStaticProps`, `getStaticPaths`,
  `loader`, `action`, `middleware`, `headers`). A module that is not an
  entry point, and that only browser files import, is browser code too.
  Other files are parsed again only when they have an `ssrf` candidate and
  are JSX files or import React or Preact. A call site is browser code
  inside an effect callback (`useEffect`, `useLayoutEffect`,
  `useInsertionEffect`, imported from React or Preact), inside the value of
  a JSX `on*` attribute, or inside a local function that the module does not
  export and that only such places reference. A `useCallback` callback
  counts as the function of its binding. Two limits are accepted for
  precision: a `"use client"` component also renders on the server, and an
  `on*` prop of a component can run during render.
- The `client-server-leak` cone starts from `"use client"` files and from the
  client roots of the React Router plugin (`security/framework_roots.rs`).
  React Router removes the `loader`, `action`, `middleware` and `headers`
  exports from a route file wherever it is imported, and then runs dead-code
  elimination. So at each route module, the root included, the scan skips
  the imports and the re-exports that only those exports use, and the env
  reads in the dead code. Extraction does not keep statement-level
  references, so `security/route_module_split.rs` parses the route modules
  again, and only those. The split gives the ranges of the dead top-level
  statements. Extraction records each non-public env read with its offset
  (`ModuleInfo::env_reads`) in three forms: `process.env.X` (also
  `import.meta.env.X`), `process.env['X']` with a static key, and
  `const { X } = process.env`. A read inside a dead range does not count.
- A client file runs only the code of a module that its imports reach
  (issue #5396). `security/export_reads.rs` parses each module with a
  non-public env read again and gives each read a reach. A read in code that
  runs on load counts for every import. A read in a function counts only
  when the cone imports an export that reaches the function. A function
  declaration, and a variable declaration whose initializers are all
  functions, run only when live code calls them. Liveness spreads through the
  value references between top-level statements, and an
  `export { local as name }` specifier links the export name to the local
  binding. The cone collects the names of its edges into the module with
  `ModuleGraph::value_import_names_with_exclusions`. A namespace import, a
  re-export edge and a file that does not parse count every read. The
  Vite built-ins `import.meta.env.DEV`, `PROD`, `SSR` and `BASE_URL` are
  public, like `MODE`.
- A module loads a server-only module through a static import, a re-export
  or an `import()`. `analyze::server_only::server_only_loads` lists the three
  forms. The analysis releases `ModuleInfo::dynamic_imports` after
  resolution, so the security scan reads the `import()` loads from
  `ResolvedModule::resolved_dynamic_imports`. The `mixed-client-server-barrel`
  check uses the same list without these edges, so it counts only the static
  imports and the re-exports of an origin module. Each load carries the
  `import_span` start of its graph edge. A re-export edge starts at 0. A route
  split and the `next/dynamic` `ssr: false` set skip a load by this offset.
- A trace hop names the line where a module loads the next hop.
  `ModuleGraph::outgoing_edge_summaries_with_exclusions` and
  `ModuleGraph::outgoing_edge_summaries` give that offset. A
  re-export edge starts at 0, so the summary takes the re-exported
  specifier from the re-export record instead. `--gate new` matches a hop
  line to the changed lines, so line 1 would hide a re-export that a change
  appends.
- An import edge finding (a boundary violation, a cycle edge, a trace hop)
  on a binding inside a multi-line statement names the start of the
  statement, not the binding line. `ImportInfo::statement_span` and
  `ReExportInfo::statement_span` give the statements. The resolver keeps the
  multi-line ones in `ResolvedModule::multiline_statement_spans`, and the
  graph keeps them in `ModuleNode::statement_spans`. A suppression comment
  above a multi-line `import { ... } from` or `export { ... } from` then
  covers the finding (issue #5831). A one-line statement keeps the binding
  position.
- The text of a `server-only-import` finding follows the origin of its sink.
  A React Router `.server` sink gets React Router advice: move the call into
  `loader`, `action`, `middleware` or `headers`. Every other sink gets the
  Next.js advice about `next/dynamic` with `ssr: false` and Server Action
  modules. `fallow_types::security_next_step::REACT_ROUTER_SERVER_SINK` is
  the phrase that the evidence contains for a `.server` sink. The `Next:` step
  of the human output and of the LSP hover reads that phrase, so the two
  texts agree.
- A `client-server-leak` finding points at the first secret read of the
  module that the cone can run, or at its first server-only import. The
  `secret-source` trace hop lists each of these reads in `secret_reads`, and `fallow security --gate new` keeps
  the finding when one of these lines is added.
- A file-level `server-leaks` suppression in a module that
  is not the client root hides the leak that the module brings into a cone:
  the cone walk skips the secrets that the module reads and its edges to
  server-only modules. A secret that the cone reaches only through such an
  edge is hidden too. The check runs only for a secret source and for an
  edge to a server-only module, so a suppression is marked as used only when
  it hides a leak. A cone that reaches the same sink through another,
  unsuppressed module still reports it.
- `fallow_security::client_server_leak_cause_hop` picks the shared hop of a
  transitive leak (the secret source, or the hop before a server-only sink).
  The `stable_group_id` and the second `suppress-file` action both use it.
- A non-terminal hop of a `client-server-leak` trace points at the import of
  the next hop. `fallow security --gate new` keeps the finding when the line
  of an `intermediate` hop is on an added line, because an added import there
  joins the client cone to the sink. The gate has no base graph, so an edit
  of an import line that already existed also keeps the finding. The finding
  stays on the client boundary, so its
  `finding_id` does not change. The `intermediate` hop of a taint trace stays
  a pass-through hop for the gate.
- A route module is a file that the route config names, the root route, a
  file directly in a route directory, a `route.*` file, or a deeper file
  that exports a route module export and is not in a folder with a
  `route.*` file. A helper next to a `route.*` file is not a root. Test files
  are not roots. The `.client` and `.server` markers apply only in the
  packages where the plugin is active
  (`AggregatedPluginResult::active_plugin_scopes`).
- The load kind of an edge (`ImportLoadKind`) is the one model for when and
  whether the edge runs its target. `PathReference` (`require.resolve`, a path
  to a script file that code joins on the module directory, and a static path
  in a `createResolver(import.meta.url)` call of the Nuxt kit, issue #7213)
  and `AssetReference` (a webpack asset loader request) keep the target in
  use, but `loads_target()` is false. Cycles, the entry load closure, the
  startup weight, the boundary detector and the security cone read that
  predicate, through `ModuleGraph::outgoing_edge_summaries` where they walk
  edges. Only `runs_target_code()` separates the two: reachability continues
  through a path reference, because the consumer of the path can run the file,
  and stops at an asset reference. A `createResolver` path also credits every
  export, except as an argument of a file system function. A new consumer that
  walks edges must pick one of these predicates instead of reading the
  variants.
- Cycle detection does not count an import that TypeScript removes from its
  output (issues #5262, #5309, #5362 and #7877, `RuntimeSymbols::loads` in
  `crates/graph/src/graph/import_elision.rs`). `ModuleGraph::runtime_imports`
  and the `graph.cycles` query (`fallow_core::analyze::runtime_cycles`) use
  the same rule. Only a static ES import or re-export in a `.ts`, `.tsx`,
  `.mts` or `.cts` file can go away. Each edge symbol records how the importer
  uses the binding (`BindingUse`): as a value, only in type positions, or not
  at all. A value use, or a binding that no extraction list names, keeps the
  import. Otherwise the import goes away when its name resolves only in the
  type namespace of the target, or when the file uses it only as a type or not
  at all. A namespace import has no name to resolve, so only its use in the
  file decides. Two exceptions keep such an import: a `.tsx` importer, where
  the binding can be the JSX factory of the classic runtime, and a binding
  that decorator metadata reads (see "Decorator metadata" below). A re-export
  (`export { X } from`) goes away when each name that the file re-exports from
  the target resolves only in the type namespace. `export *` stays. The import
  rule follows tsc, esbuild and swc. The re-export rule follows tsc, because a
  compiler that reads one file cannot know that a name is a type. A Babel
  setup with `onlyRemoveTypeImports` keeps more imports, and its config is not
  read.
- The tsconfig of the importer gives the `ImportElision`: `Keep` under
  `verbatimModuleSyntax`, `preserveValueImports`, or
  `importsNotUsedAsValues` with `preserve` or `error`, else `RemoveUnread`.
  Each variant carries the `DecoratorMetadata` options: `On` under
  `emitDecoratorMetadata`, with the value of `strictNullChecks` (default:
  `strict`), else `Off`. The reader is
  `crates/core/src/graph_build/import_elision_configs.rs`. The nearest
  `tsconfig.json`, its `tsconfig.*.json` siblings and the in-root configs
  that its `references` name decide, and the config that keeps more
  imports wins. A Deno config, a config that does not parse and a file
  outside the root keep imports and give `Off`.
  A side-effect import always stays.
- Decorator metadata (issue #5362). Extraction records each local name that
  TypeScript emits in `design:type`, `design:paramtypes` or
  `design:returntype` (`SemanticFact::DecoratorMetadataReference`,
  `visitor/decorator_metadata.rs`). Only a class declaration emits metadata:
  the constructor parameters of a decorated class or of a class with a
  decorated constructor parameter, the parameters and the return type of a
  decorated method or of a method with a decorated parameter, the type of a
  decorated accessor, a decorated setter parameter, and the type of a decorated property. A type reference
  emits the root of its name, and a generic type emits only its outer name,
  so `Promise<Dto>` does not emit `Dto`. A union, an intersection or a
  conditional type emits a name only when each member emits the same plain
  identifier. `never` does not count, and `null` and `undefined` do not
  count only without `strictNullChecks`. A binding that the file uses only in
  type positions and that the metadata emits gets
  `BindingUse::DecoratorMetadata`. An `import type` never does.
  `ImportElision::reads_decorator_metadata` decides for both cycles and test
  reach whether the compiler options of the importer keep it. A name that
  resolves only in the type namespace of the target (an interface) emits
  `Object`, so its import still goes away.
- `new URL("./x.ts", import.meta.url)` names a module that a path loader can
  run, so the edge credits the `default` export of the target and no other
  export. The edge credits only the file in three cases: a direct argument of
  a `Worker` or `SharedWorker` constructor, a path without an extension, and
  a source that `module.register()` loads (the register edge credits the hook
  exports). Do not widen the edge to the whole namespace: a config alias
  target (`alias: { pkg: new URL("./mock.ts", import.meta.url).pathname }`)
  must keep its unused named exports reportable.
- An `import()` of such a URL loads the path, so it follows the rules of
  `import("./x.ts")`: destructured names, member reads, `.then` callbacks and
  the whole module for a value that escapes. The URL can be the source itself,
  its `.href`, its `.pathname`, `.toString()` or `String(...)`, also in a branch
  of a conditional. An inline URL then has no `default` edge of its own. A
  `const` that holds the URL or its text keeps the `default` edge, because other
  code can read the binding, and that edge alone reports a missing file. A path
  without an extension stays silent when it is missing. After
  `url.pathname = value` or `url.href = value`, the `import()` can load any
  module.
- A string URL of a `Worker` or `SharedWorker` constructor
  (`new Worker("worker.js")`) resolves against the URL of the document, not
  of the script. The same is true for the URL of
  `navigator.serviceWorker.register(url)` and of the `Workbox` and `Serwist`
  classes that register a service worker. Extraction records each URL as a
  `WorkerScriptUrl` fact. It reads a string, a `const` string, a path after
  `import.meta.env.BASE_URL` or `process.env.PUBLIC_URL`, and the branches of
  a conditional. The left side of `&&` is no URL.
  A URL without a file extension and a URL with a scheme give no fact. A
  binding in scope with the name of the global (`Worker`, `navigator`) also
  gives no fact.
- `crates/graph/src/resolve/worker_script_urls.rs` resolves a
  `WorkerScriptUrl` for each app that runs the module. An app runs the module
  when it holds the module or a file that reaches the module through runtime
  imports and re-exports (a `<script src>` and a `modulepreload` link count).
  A dynamic `import()` and a worker edge do not count, because a worker runs
  with its own base URL. A library package that only other packages run is not
  an app, so its own `public/` directory is no base.
  - When HTML documents of the app run the module, each document resolves the
    URL: next to the document, or at the URL path of the document in a
    `public/` directory between the document and the package.
  - Otherwise, a framework renders the document, and the URL is a path in
    `public/` of the app.
  - When no app has the file, the pass tries `public/` of the project root and
    the static directories that a framework declares. A relative URL of a
    known document skips this step.

  Each target gets an edge, which credits the file and no export. A URL that
  resolves to no project file is not an `unresolved-import`. Do not resolve
  the URL from the script file.
- `createRequire(<this file>)` gives a `require` function of this file. The
  base is `import.meta.url`, `import.meta.filename`, `__filename` or
  `fileURLToPath(import.meta.url)` (`is_this_file_create_require_call`). The
  callee can be `<x>.createRequire` or another import name, such as
  `createRequire as cr`.
  Load and `.resolve` calls count on the inline call and on a binding of the
  call with any name. A `.resolve` call on the inline form ignores a shadow of
  the name `require`.
- A nested `require` binding of that call is the module `require`, so the scope
  does not record a shadow. A nested `require` with another base, a parameter
  or another declaration shadows the module `require` for `.resolve` calls. A
  nested binding with another name stays a declaration of its scope, and
  `scoped_require_aliases` marks it for that scope only.
- A call with another base resolves from another directory. It credits nothing,
  except that a module-level `const require = createRequire(otherBase)` keeps
  the plain `require` path.
- A pino transport is a package that the options name as a string
  (`transport: { target: "pino-pretty" }`). The options are often built away
  from the logger call
  (`crates/extract/src/visitor/visit_impl_log_transports.rs`). A `target` in
  a `transport` property or in a `transport()` call credits its package in a
  file that imports pino, a wrapper or a framework with pino options. Any
  other static `target` can be the options object of a constant or a helper.
  It counts in a file that imports pino or a wrapper, and in a framework file
  whose `transport` is not an object literal. The data of a log call
  (`logger.info({ target })`) never counts. A type-only import counts. The
  credit is a `package_path_references` entry, so it does not make an
  undeclared target an `unlisted-dependency`. Only a string literal directly
  in the options of a `pino()` call is a dynamic import and does.
- A reachable stylesheet credits the package that compiles it: `less` for
  `.less`, and `stylus` for `.styl` and `.stylus`
  (`credit_style_preprocessors` in `crates/core/src/package_credits.rs`). The
  `lang` of a `<style>` block in a Vue, Svelte or Astro file counts too. Each
  run applies the credit after the graph is built or loaded, because it needs
  reachability. It is a build-time use, so it gives no
  `dev-dependency-in-production` finding. The tooling catalogue always credits
  `sass`.
- A JSDoc type comment (`/** @type {import("pkg").Config} */`, `@typedef`,
  `@param`, `@returns`, `@template`, `@import`) sets `ImportInfo::is_jsdoc`.
  The graph still records the package in `package_usage`, so declared packages
  stay credited as used. `find_unlisted_dependencies` skips JSDoc edges when it
  collects import sites. A JSDoc comment does not load the package at run time.
  This exemption also applies when `checkJs` or `@ts-check` is on. Real
  TypeScript `import type` statements and runtime imports keep
  `is_jsdoc() == false` and still report `unlisted-dependency`.

## Value references and test reach

`ModuleGraph::is_test_reference_covered` accepts only a reference that runs
the export (`ModuleGraph::reference_runs_export`): a reference with
`namespace == ExportNamespace::Value`. A type reference never runs the
export, so it never gives test coverage. The exception is a type reference
that decorator metadata reads (`SymbolReference::decorator_metadata`) when
the compiler options of the referencing file keep it. The persisted graph
does not track `tsconfig.json`, so core reads those options after each build
and each cache load (`ModuleGraph::read_decorator_metadata_options`). The graph attaches a type reference
for `import type`, for a `type` specifier, and for a plain `import` whose
binding the file uses only in type positions (`desired_import_namespaces` in
`narrowing.rs`).
Coverage gaps, the static CRAP estimate, and the static test signal of
runtime coverage read this predicate through `StaticTestCoverage`.

File-level test reach (`is_test_reachable`) does not follow an edge whose
every symbol is type-only (`Edge::runs_target_code_in_tests`). The build
erases `import type` before the test runs, so a test with only an
`import type` of a module does not reach that module or its imports. The
legacy pass, the profiled pass, and `test_entry_points_reaching` all use this
predicate. Dead-code reachability keeps `Edge::runs_target_code`, so it still
follows type-only edges.

A plain `import` that the test uses only in type positions still gives file
reach, because the edge symbol is not type-only. Only the export-level check
above sees that case.

Coverage gaps skip a module that declares only types
(`declares_only_types` in `health/coverage_gaps.rs`): a declaration file, or
a module with at least one export, only type-only exports and re-exports, and
no runtime statement or declaration, function, CommonJS export, side-effect
import, dynamic import, or `require()` call. Extraction records additional
top-level runtime expressions, `await`, and emitted declarations outside the
import/export records as a cached semantic fact; erased types, ambient
declarations, and type-only namespaces do not produce that fact. Such a
type-only module is not a runtime file and is never an untested file. A module
with no exports can run side effects, so it stays.

## Mock-aware test reachability

Test-reachability masking (issues #2031, #2068, #2082) removes a mocked module
from a test root's coverage credit only when the mock provably replaces the
original module without ever loading it. Every idiom is proven through
span-provenance (`crates/extract` `compute_semantic_usage` mock-API reference
spans) plus the abstain-by-default closed-factory proof; anything unproven
keeps coverage credit. Per-idiom semantics decisions:

- `vi.mock` / `jest.mock` with a statically closed factory masks. Proven
  receivers are the literal `vi` / `jest` globals, aliased named imports from
  `vitest` / `@jest/globals`, and `ns.vi` through a `vitest` namespace import.
- Automock (`vi.mock` / `jest.mock` without a factory) never masks, by
  decision. Vitest derives the auto-mocked shape by importing the original
  module, so its top-level code executes at collection time; file-level
  masking cannot express "module evaluated, exports stubbed". When a
  `__mocks__` sibling exists the original may not load, but the manual mock
  itself may load the original (`importActual`), and proving it does not would
  need a cross-file factory proof. The target and the speculative `__mocks__`
  sibling still receive dynamic-import credit edges.
- `vi.doMock` / `jest.doMock` never masks, by decision. The call is not
  hoisted, affects only module requests evaluated after it runs, and usually
  sits inside a test callback whose execution and ordering relative to the
  file's dynamic imports is runtime scheduling. It contributes credit edges
  only (target plus speculative `__mocks__` sibling), gated behind the same
  provenance proof for aliased and namespace receivers, so a manual mock
  referenced only through `doMock` does not surface as an unused file.
- `vi.unmock` / `jest.unmock` clears an earlier mask (fail-open).
  `doUnmock` is ignored entirely: it only affects later dynamic imports, so it
  must not clear a sound hoisted mask.
- Unresolved bare `vi` (Vitest `globals: true`) stays unproven for masking;
  without reading the Vitest config the safe direction is abstention. Its
  credit edges are still pushed eagerly.

Credit edges have their own abstentions, separate from masking. The mock
target must be a static string (string literal, expressionless template
literal, or `import('...')` with a string-literal source); a templated
``vi.doMock(`./adapters/${name}`)`` credits nothing. The speculative `__mocks__`
sibling is synthesized only for path-shaped specifiers containing a `/`
(`./services/api` credits `./services/__mocks__/api`); a sibling that stays in
package space after alias substitution is dropped so it cannot fabricate a
phantom `@scope/__mocks__` package (issue #2213). A bare package specifier
(`vi.mock('axios')`, `jest.mock('@scope/pkg')`) also synthesizes a
root-level `__mocks__/<specifier>` candidate; the resolver probes ancestor
`__mocks__` directories of the test file up to the analysis root and credits
the manual mock file when it exists, so root-level node-module mocks do not
surface as unused files (issue #2225). A root mock with no matching
factory-less mock call keeps surfacing under Vitest, which applies manual
mocks only through `vi.mock`; under Jest the plugin's `__mocks__` entry
patterns keep every manual mock used, matching Jest's automatic node-module
mocking. "Anything unproven keeps coverage credit" describes masking
abstention only; it does not imply a credit edge exists.

### Mocked seams

`fallow health --coverage-gaps` lists mocked seams in
`coverage_gaps.mocked_seams` (issue #6073). A mocked seam is a direct import
`A -> B` where no test runs `A` with the real `B`. The graph query
(`ModuleGraph::mocked_seams` in `crates/graph/src/graph/mocked_seams.rs`)
reads the profile bits of the test reachability index and adds no traversal.
An import counts when all of these are true:

- `A` is not a test root, and at least one test profile reaches `A`;
- each profile that reaches `A` masks `B`, so
  `reachable[A] & !masked[B]` is zero in every word;
- a profile reaches `B`, so `B` has tests of its own; a module without tests
  is an untested file, not a seam;
- each symbol on the edge loads through ES modules and runs code in a test,
  because a mask never applies to a `require()` hop or to a type-only edge.

A mask exists only for a closed-factory mock, so automocks, `doMock` and
partial factories never give a seam. A capped profile build gives no seam.
A profile groups each root with the same mask, also roots that do not reach
`A`. The query then runs the per-root traversal of
`test_entry_points_reaching` for the roots of the seams only, so
`mocking_tests` names the test files that reach `A`.

A mock in a Vitest setup file is a root of its own. A test file does not
inherit the mask of a setup file, so a seam that only a setup-file mock
creates is not reported. This errs toward fewer entries.

The engine (`health/mocked_seams.rs`) then removes a seam when the mock is a
normal test practice. It reads the source text of `B` and of each project
file that `B` loads, up to 256 files. A larger closure gives no seam. The
seam is removed when `B` is a UI component file (`.tsx`, `.jsx`, `.vue`,
`.svelte`, `.astro`, `.mdx`), or when a file of the closure does one of these:

- imports a Node.js I/O module, a database client, a network client, a
  process or message-queue client, a cloud SDK, a log or telemetry package,
  Electron, or a random-identifier package;
- calls a global effect function (`fetch`, `WebSocket`, `EventSource`,
  `sendBeacon`, `Date.now`, `Math.random`, `randomUUID` or `Bun.spawn`, with
  optional spaces or type arguments before the call), or names
  `XMLHttpRequest`, browser storage, `new Date()`, `process.env` or
  `import.meta.env`.

A seam is also removed when a mocking test file calls `doUnmock`,
`resetModules` or `isolateModules`. The index ignores these calls, but after
one of them a later `import()` can load the importer with the real module.

A text match in a comment also removes a seam, so the filter errs toward
fewer entries. The entries are advisory: they do not change the exit code,
the gate, the health score, SARIF or CodeClimate output. The scope is the
coverage-gap file scope keyed on `A`, so `--changed-since` lists the seams of
changed importers. The seams run only when the run reports coverage gaps.
The `mocked_only` note of an untested export covers a different case: an
export that only mocking tests reference. A seam covers an importer that
tests do run, but only against a mock.

## Script indirection crediting

`crates/core/src/scripts/` credits dependencies, config files, and entry files
from package.json scripts and from CI workflow commands. A package-manager
invocation of a declared script (`npm run lint -- --format gha`,
`yarn lint --fix`) is resolved to that script's body with the call-site
arguments appended, so binaries and flag values behind the indirection are
credited. The indirection is only followed when the call site adds arguments,
because a plain `npm run build` reaches a body that is already analyzed on its
own. npm 7 and later forward the positional arguments after the script name
without `--`, and parse the `-`-prefixed arguments before `--` as npm config.
So `npm run lint --fix src/a.ts` forwards only `src/a.ts`. The npm config flags
that take a value also consume the next argument. The list in
`crates/core/src/scripts/mod.rs` follows the npm config definitions: every
definition whose type does not accept a boolean, such as `-w`, `--prefix`,
`--tag`, `--otp`, and `--node-options`. Dockerfile flag values
(`--input=src/a.ts`) go through the same resolution, so `ignoreCommandEntries`
applies to the command of the script body.

The program of a command decides which of its file arguments are entry
points (issue #3967). `crates/core/src/scripts/argument_entries.rs` holds
the rules:

- A script runtime (`node`, `tsx`, `bun`, `deno run`, `nodemon`, a shell)
  runs one script: its first positional argument that looks like a script
  file. The arguments after the script are data for the script. A relative
  path value of a runtime flag that loads a module (`-r`, `--import`,
  `--loader`, `bun --preload`), also in the `--flag=value` form, stays an
  entry point. When the script is the binary of a known file runner
  (`node node_modules/jest/bin/jest.js`), the rules of that runner apply.
- A known file runner (a test runner, a bundler, a compiler, and runtime
  subcommands such as `bun build` and `deno serve`) runs or loads every
  file argument, so each one stays an entry point.
- A program that fallow does not know can run a known program
  (`time node x.js`, `infisical run -- node x.js`). The rules of the first
  known program in its arguments then apply. That program must be a bare
  name or a binary under `node_modules/`, must not be the value of the flag
  before it, and must come before any literal file argument. So
  `my-cli app/a.js --engine node` keeps `app/a.js`. An executable script
  file (`bun --smol app/tool.js`) runs itself, and its arguments are data.
  Without a known program, the
  literal file arguments and option values stay entry points, but a glob
  never expands from them. `watchee -f './src/**/*'` gives no entry point,
  and `jscodeshift -t codemods/transform.js` keeps its transform.
- A call of a script with an unknown body keeps every file argument,
  because the body can run any program.
- `sh -c "<command>"` reads the quoted command with the same rules.

An entry file argument without a glob resolves on disk through
`probe_runnable_file` in `crates/core/src/discover/source_probe.rs`, as Node
and the TypeScript runners resolve it (issue #5325). The probe tries the exact
file first. A path with a runnable extension (`.js`, `.ts` and their module
variants) then gets each runnable extension in its place. Any other path gets
each runnable extension added: `node tools/build` runs `tools/build.js`,
and `node tools/build.prod` runs `tools/build.prod.js`. The probe never
replaces another extension, so `bash tools/deploy.sh` does not name
`tools/deploy.ts`. It never adds a style or markup extension, so
`node tools/theme` does not name `tools/theme.css`. The `package.json`
scripts, the Nx `run-commands` targets, the Vite+ tasks and the CI commands
share this probe.

The program that takes an argument decides whether a directory names its
index file (issue #5370):

- A script runtime (`node`, `tsx`, `bun`, `deno run`) runs one module. `argument_entries::runs_modules` marks its arguments, and
  `ScriptCommand::runs_modules`, `ScriptAnalysis::module_entry_files` and
  `CiAnalysis::module_entry_files` carry that fact to the resolvers. After
  the probe, such an argument resolves a directory to its index file:
  `node tools/build` runs `tools/build/index.js`.
- Any other program (a test runner, a bundler, a linter) takes paths and
  filters. A directory argument such as `vitest run src/lib/` names no entry
  point. A shell runs a script file, but it cannot run a directory.

The infrastructure files (`Dockerfile`, `Procfile`, `fly.toml`) apply the
same rule through `resolve_script_entry_path`. A missing command argument
with a non-script extension (`bash index.sh`) never falls back to the source
index of the package.

The `package.json` scripts resolve in `ScriptPackage::resolve` in
`crates/core/src/discover/script_package.rs`. That resolver first maps build
output to source (`node dist/server.js` to `src/server.ts`), then probes
with `EntryProbe::ScriptModule` or `EntryProbe::ScriptPath`. A config file
argument keeps the package entry probe.

Package entries (`main`, `bin`, `exports`) resolve through
`probe_source_file`: the exact file, or the path with its extension replaced
by any source extension, then the directory index.

Source discovery admits files by extension. A `bin` target without an
extension, such as `bin/cli`, is the exception. `BinScripts` in
`crates/core/src/discover/bin_scripts.rs` reads the `bin` field of the root
package and of each workspace package. It keeps each extensionless target
whose first line is a shebang that runs `node` or `nodejs`. For `env`, the
interpreter is the first word that is not an option or a variable. The walk
then admits these exact paths, and the parser reads them as JavaScript with
content-based module detection. A shell script target stays out of the
graph (issue #6475).

The probe reads only a regular file inside the project. It does not open a
FIFO, and it does not follow a symlink, because Node.js resolves the imports
of a linked script from the directory of the target. `fallow watch` reruns
when a declared extensionless target changes, also when the file is created
or deleted.

Before that probe, `output_entry_to_source_path_where` in
`crates/graph/src/resolve/output_entry.rs` maps build output to source. Entry
discovery, the plugin entry mapping and the public API entry set use it. The
first rule reads the nearest `package.json` with a `source` field between the
package root and the entry. When that manifest names the entry in `main` or
`module`, the entry maps to its `source` file (issue #5626). A sub-path package such as `preact/compat` keeps such a
manifest without being a workspace member. The other rules map `dist/x.js` to
`src/x.<ext>` and a missing `lib/` file to `src/`.

Formatters and linters (`file_target_tools.rs`) and the built-in test
runners (`node --test`, `bun test`, `deno test`, `borp`) keep their own
rules.

A package-manager command can run in other workspace packages. The parser
records where the command runs as a `RunLocation` in
`crates/core/src/scripts/mod.rs`:

- A package selection (`yarn workspace web`, `npm -w web`, `pnpm --filter
  web`, `pnpm -r`) keeps the selectors. `crates/core/src/scripts/workspace_selection.rs`
  matches them against the workspace packages that `ScriptCatalog::with_workspaces`
  attaches: a pnpm name, name glob, `./dir` glob, `{dir}` glob, or `!`
  exclusion, an npm name or directory (resolved against the calling
  package, as npm does), and an exact yarn name. The file and
  config arguments resolve against the directory of each selected package,
  relative to the calling package. A call of a script
  (`npm run -w web gen -- scripts/a.ts`) expands the body of that script in
  each selected package, with the catalog of that package. The pnpm
  dependency and changed-package filters (`web...`, `[origin/main]`) and a
  name that matches no package select nothing.
- A selection of every package is the `All` selector: `pnpm -r`,
  `yarn workspaces foreach -A`, and the yarn classic `yarn workspaces run`.
  Another including selector narrows it (`pnpm -r --filter web`,
  `foreach -A --include web`), and an excluding selector removes packages.
  `npm --workspaces` is the npm directory selector `.` from the calling
  package, because npm sets the package that contains the working directory
  as the default workspace. A package where the file does not exist adds no
  entry: the entry-point passes only keep files that exist.
- The workspace map also holds the root package (`WorkspacePackages::add_root`,
  directory `""`). The `All` selector leaves it out. The `IncludeRoot`
  selector adds it when no other including selector exists:
  `yarn workspaces foreach -A` (yarn berry lists the root as a workspace),
  and `pnpm --include-workspace-root` with `-r` or with a filter that only
  excludes packages (`--filter '!web'`). An including filter keeps the root
  out (`--filter web --include-workspace-root` runs only in `web`). The
  `Root` selector selects the root: `pnpm -w`, and npm
  `--include-workspace-root` (`-iwr`), which adds the root to every npm
  workspace selection (`-w web`, `--workspaces`). A pnpm filter, a yarn
  name, and a directory can match the root. An npm workspace name or
  directory does not match it. The yarn `foreach` globs match
  the workspace name or its directory relative to the project root, where
  `.` is the root. The other `yarn workspaces foreach` selections (`--since`,
  `--recursive`, `--from`, `--worktree`, `--no-private`) need facts that the
  map does not hold, so they make no entry points. The binary still counts as
  used.
- A directory flag (`pnpm -C <dir>`, `npm --prefix <dir>`, `yarn --cwd <dir>`)
  joins the file arguments of a binary to that directory. A script call in a
  directory that holds a workspace package selects that package
  (`ScriptCatalog::script_call_location`), so the call forwards its arguments
  to the script of that package.
- A `cd` in a `package.json` script moves the commands after it only in a plain
  list: commands that `&&` joins, and nothing else
  (`crates/core/src/scripts/working_dir.rs`). There, a command runs only when
  each `cd` before it succeeded. The target must be a literal directory that
  exists in the project, with no symbolic link on the way.
- Any other form in the script (`;`, a pipe, a group, a subshell, `||`, `&`, a
  substitution, `eval`, `cd "$DIR"`) makes each command
  resolve in the directory in which the script starts. Fallow does not simulate
  the shell, because a wrong directory reports a used file as unused.
- A quoted command (`concurrently "cd app && node a.js"`, `sh -c "cd app && b"`)
  runs in a shell of its own. Its `cd` moves only the commands in the same
  quotes, and it does not change how the other commands of the script resolve.
- The shell builtin `exec` is a prefix, so `exec tsx worker.ts` runs `tsx`.
- A `cd` in a GitHub or GitLab CI command does not move the commands after it, and Fallow reads
  no shell helper that a script with a `cd` names.
- A script can run a copy that another script of the package made. When the file
  is missing or ignored, a `cp`, `cpy`, `cpx` or `copyfiles` command with a
  literal source gives the entry point. A folder, a glob and a copy command
  after a `cd` give none.
- `ScriptCatalog::read_plain_list` gives each command of a plain list with the
  catalog for its directory. That catalog keeps two directories apart.
  `base_dir` is the directory of the commands, and paths are relative to it.
  `scripts_dir` leads to the nearest package at or above it, because a package
  manager runs a script in the directory of its package. A reader of file
  arguments must use this function, and `ScriptCatalog::within` for a script
  that is not a plain list. Then `cd app && node x.js` and `node app/x.js` give
  the same result.

`yarn node <file>` is the yarn command that runs Node.js, so the file is a
runner argument, also after a directory flag or a package selection. The
monorepo task runners `turbo`, `nx`, and `lerna` forward their arguments to the
task scripts of other packages, so none of their arguments is an entry point.
Package scripts get the workspace packages in `lib.rs`, and so do CI files and
Dockerfile, Procfile, and `fly.toml` commands. The entry-point passes in
`discover/entry_points.rs` get the same map through `ScriptWorkspaces`, so the
root package and each workspace package resolve a selection in the same way,
and a `start` script that selects a package makes a runtime entry point. A
file reference outside the calling package (`../web/scripts/a.ts`) resolves
from the project root. `workspace_runtime_script_seeds` follows each runtime
script through `referenced_workspace_scripts`, which uses the same run
parser, so every selection form (`pnpm -r run serve`,
`pnpm -C packages/web run serve`, `yarn --cwd`, `npm --prefix`) marks the
called script of each selected package as runtime. The public
`discover_entry_points(config, files, workspaces)` builds the same map and
seeds, so the type-aware entry points (`list_inventory::collect_entry_points`)
match the package entry points of the analysis.

CI commands run in the `working-directory` of their step, or of the innermost
`defaults.run` (`crates/core/src/scripts/ci.rs`). `parse_working_directory` keeps the directory
as segments relative to the root. A segment with a run-time value
(`${{ matrix.name }}`) or a directory outside the project (`${{ runner.temp }}`)
is an `Expression` segment. A file argument that ends on an `Expression`
segment makes no entry point, but `../x.ts` can pop one. A workspace anchor
(`$GITHUB_WORKSPACE/`) is rewritten to a relative path back to the root, so it
always resolves. A workspace package directory resolves script calls with the
scripts of that package. Composite actions under `.github/actions/` and the
root `action.yml` are CI files too.

The command keys of a workflow or a composite action are `run`, and those of
`.gitlab-ci.yml` are `script`, `before_script` and `after_script` at the top
level or directly in a job. The same name in `variables` is data. Each value
can be a plain, quoted or block scalar, and can start on the line after the
key. Each line of a literal block (`|`) is a command. Consecutive lines of a
folded block (`>`) are one command. In GitLab CI, a list item can be a block
scalar too (`- |`). A flow sequence (`script: ["npm test"]`) is not read. A
word with an unbalanced brace, such as a part of a
JSON text, is never a file path (`could_be_file_path`).

`ci_command_files.rs` reads the other project files with commands. Each command
goes through the same analysis as a CI step (`analyze_located_commands`), so it
credits its package and its script file:

- `ci_command_formats.rs` holds one `CommandListFormat` for each YAML format:
  CircleCI, Bitbucket Pipelines, Azure Pipelines, Buildkite, Drone, Travis CI,
  Woodpecker and Taskfile. The format names the command keys, the directory key,
  the spellings of the project root, and the keys whose value is data, a mapping
  of names or a mapping of variables. The reader walks the parsed document
  and does not check its full structure. The `vars` of a Taskfile task hide the
  variables of the file. A template argument counts only when it is a list and
  the template file inserts the parameter in its steps, or when Fallow cannot
  read that file. A
  parameter default counts when the parameter has a step type. To add a format,
  add an entry.
- `ci_makefile.rs` reads the recipe lines of the root `Makefile` and
  `justfile`. It resolves variables that hold plain text, `$<` and `$^`, within
  a fixed budget (`ci_variables.rs`). It expands a `:=` value and the
  prerequisites of a rule at their line, as make does. A `$(shell ...)` call
  counts when make expands the text that holds it, so `$(or ...)`, `$(and ...)`
  and `$(if ...)` skip an argument that make does not reach. A `define` block
  counts only where a recipe expands it. A variable of a target hides the
  variable of the file in the recipe of that target, also for a target pattern. A
  longer pattern hides a shorter one. A later rule replaces the recipe of a
  target, except for a `::` rule and in a conditional.
  The reader reads both
  branches of a conditional, and no included file.
- A recipe line and a Taskfile command run in a shell of their own, so
  Fallow follows a `cd` in a plain list there. A Taskfile or Lefthook command
  with more than one line, and a justfile recipe with a shell shebang, is one
  shell script (`accumulate_script_text`), so a `cd` moves the lines after it.
  One shell runs the full command list of a CI step in these formats, so the
  list is one script too. One shell also runs all phases of a Travis CI job, where
  `after_success` and `after_failure` start in the same directory. The rule for a `cd` in a GitHub or GitLab job above
  does not apply.
- A command that starts in a directory (`dir`, `root`, `working-directory`) can
  leave it with `cd ..`. The paths of the commands after it then climb from the
  start directory, and `resolve_in_working_dir` resolves them in the project. A
  `cd` out of the project gives no file, and the packages still count.
  A script call in a directory without a `package.json` uses the scripts of the
  nearest package above it.
- The `checkout` step of a CircleCI job decides which directory of the machine
  is the project root (`ci_job_directories.rs`): its `path`, or else the
  `working_directory` of the job. So `~/repo` is the root. In public
  configs, `~/project/app` without a `path` is the root in one project and a
  subdirectory in another, so a step of such a job counts in both. A step path
  is relative to the directory of its job. An unknown job directory, such as one
  with a parameter, counts as the project root.
- A disabled step counts too (`enabled: false`, `skip: true`). It still names its
  script, and the step needs that file when someone enables it again.
- Each reader has a limit for the nesting, the number of commands and the amount
  of text, because an alias or a variable can repeat a long text many times.

`hooks.rs` reads the Git hooks and the staged-file configs of the root and of
each workspace package. Git runs a husky or Vite+ hook script at the
repository root, so the reader handles it as the shell helper `sh <hook>` and
follows its `cd` commands. The commands of a config file run in the directory
of that file, or in the `root` of a Lefthook command. A string of a JavaScript
config makes an entry point only when it is a value of the exported config or a
result of its functions (`hook_config_commands.rs`). Each other string credits
packages only. In `.husky/`, only a file with the name of a Git hook is a hook.
The hooks of each package have their own limits for the shell helpers, so the
helpers of other commands cannot hide them and parallel runs agree. The walk
stops at an unknown directory, at the depth limit and at a file of more than
1 MiB. Each line of a hook script or of a Lefthook script therefore also credits
its packages without the walk, with limits of its own. Production mode skips the
hooks.
The untracked `.git/hooks` directory is not read, so a local run and a CI run
agree.

The infrastructure files credit their packages in
`script_entries::analyze_ci_scripts` and their script files in
`discover/infrastructure.rs`. The script files that a shell helper of such a
command runs, and the config files that a command names, also come from
`analyze_ci_scripts`. The `[env]` and `[build.args]`
sections of a `fly.toml` are data. A shell in an exec form with arguments can take
a file from them in many ways, so the file references of the words, read as a plain
command, count too. The here-document of a Dockerfile `RUN <<EOF`
is a script, and the one of a `COPY` or an `ADD` is data.

A Dockerfile command names files by their path in the container.
`discover/dockerfile_paths.rs` follows `FROM`, `WORKDIR`, `COPY` and `ADD`, and
replaces each container path of a command with the project path behind it. With
`WORKDIR /data` and `COPY . .`, `cd /data/apps/worker` becomes
`cd ./apps/worker`. The rules are:

- The build context is the project root. Only a `COPY` of a directory maps a
  path, and `COPY --from` reads the map of an earlier stage.
- A path with a variable or a glob, a relative path without a known `WORKDIR`, and
  a directory of another image have no project path. The command then stays as
  it is.
- When more than one `COPY` can write a path, the path that exists in the
  project wins, then the deepest and the last `COPY`.
- A command whose `WORKDIR` is a subdirectory of the project counts in that
  directory and in the project root. The image can hold files that the `COPY`
  instructions do not show.

Three CI forms name a script outside a plain `run:` value
(`crates/core/src/scripts/ci_references.rs` and `ci.rs`):

- A command that is only `${{ matrix.<path> }}` becomes the values of that
  key path in the `matrix:` block of the same job, directly or under
  `include:`: a plain scalar, each line of a block scalar, or each item of a
  block sequence. A key under `exclude:` gives nothing. The values keep the
  `working-directory` of the step.
- The `script:` input of an `actions/github-script` step names a file through
  `${process.env.GITHUB_WORKSPACE}/`, `${{ github.workspace }}/`, or
  `require('./...')`, which resolves from the workspace. A relative `import()`
  resolves from the action bundle, so it makes no entry point. A line that
  starts a JavaScript comment is not read. In a composite
  action, `${{ github.action_path }}/` resolves from the action directory.
- A step `env` entry whose whole value is a workspace anchor
  (`NAME: ${{ github.action_path }}`) replaces `$NAME` and `${NAME}` in the
  commands of that step. Job and workflow `env` entries are not read.

The bin map also holds the `bin` fields of the declared workspace packages
(`add_workspace_binaries`), so a workspace binary credits its package without
`node_modules`. An entry from `node_modules` keeps priority.

A declared script name wins over a binary with the same name, as it does in
the package manager. When the body is unknown (several packages declare the
name with different bodies), `yarn eslint src/a.ts` keeps `src/a.ts` as a file
reference, like `npm run eslint -- src/a.ts`, instead of dropping it as an
`eslint` target.

The script catalog separates names from bodies. Names are always the full set of
declared scripts, because a package manager resolves `pnpm <name>` to the script
and never to a same-named binary. Bodies are only the scripts the current run
analyzes, so a production run cannot enter a body that script filtering skipped.
A name declared with different bodies in several workspace packages keeps its
name but permanently loses its body.

Script-referenced files are support roots by default: they stay reachable for
dead-code analysis without contributing production reachability to dependency,
health, or security analysis. The npm `start`, `prestart`, and `poststart`
lifecycle is the narrow runtime exception, including declared scripts reached
through package-manager indirection. Projects deployed through a custom script
name should declare the deployed file in `entry` when no manifest, framework,
or infrastructure entry already identifies it as runtime code.

The top-level `supportEntry` globs use the same mechanism without a plugin.
Root entry discovery (`push_support_entry_matches`) adds a matching file to
the support entries in a normal run, and to
`EntryPointDiscovery::production_excluded` in production mode. The same final
dedup keeps a file that another entry source seeds.

`workspaces.settings` scopes `ignoreDependencies` and `includeEntryExports` to
workspace roots. `ResolvedWorkspaceSettings::bind` maps the keys to the
discovered workspaces at the start of each dead-code pass. A file belongs to
its deepest bound workspace. An unused dependency uses the workspace of its
`package.json`, and an unlisted dependency checks each import site. The global
list runs first, so a workspace list gets credit only for a finding that the
global list did not hide.

`ignorePluginEntries` acts earlier, in plugin entry discovery
(`crates/core/src/discover/plugin_entries.rs`). A plugin at the project root
gives unprefixed patterns that also match files in each workspace, so
`ResolvedWorkspaceSettings::plugin_entry_filter` gives each matched file the
items of its deepest workspace. A workspace without items stays in the
ownership index, so a nested workspace never gets the items of its parent.
`collect_static_plugin_rules` records the declared pattern of each static
entry rule in `PathRule::default_name`, and of each static fixture pattern in
the third element of `fixture_patterns`. The workspace prefix does not change
that name. An item names a rule by that full name or by its folder part
(`**/__tests__/**` for `**/__tests__/**/*.{js,ts}`). A named rule does not
seed the file. The other rules that match the file still do, so a test file
in `__tests__/` stays an entry point. A rule from a plugin config file, an
`alwaysUsed` rule and a setup file have no name, so they are never removed,
also when their pattern text equals a static pattern. The filter uses the
workspaces of the pass directly, because entry
discovery runs before the dead-code pass binds the keys.

`includeEntryExports` also changes the graph. A plain `export *` of an entry
point credits every named export of its source, because the consumers of an
entry point are not in the graph. `consumer_checked_entries`
(`crates/core/src/graph_build/mod.rs`) gives the graph build the entry points
that the option covers. `collect_open_star_barrels` leaves those out, so their
`export *` lines credit only the names that an importer uses, like the
`export *` of any other module, and the unused names are reported at their
declarations (issue #4986). The function binds `workspaces.settings` itself,
because the graph build runs before the dead-code pass. `entry_points_hash`
keys the graph cache on the set. The entry file has no export symbol for a
name behind its star, so `EntryStarCredit`
(`crates/core/src/analyze/unused_exports_entry_star.rs`) applies the
`ignoreExports`, plugin `usedExports` and config-file credit rules of the
entry file to the files that its plain `export *` chains reach.

The same set limits Phase 2c (`namespace_re_exports.rs`) and the exposed
namespace closure. `ModuleNode::exposes_entry_surface` is false for an entry
point that the option covers, so its `export * as Name` lines credit only the
members that consumers read (issue #5053). An entry point that a dynamic
import, an import pattern or a `require()` loads stays unmarked
(`ModuleGraph::index_exports`), because Phase 2c reads only static ES import
bindings. Phase 2c reads the member accesses
and the `NamespaceMemberUse` facts of each consumer binding. A nested chain
(`Name.Inner.x`) moves to the source of the namespace object that each
segment resolves to. A chain that `import * as Root` starts
(`Root.Name.x`) counts when its first segment is the re-exported name. An
escaped value or a computed key credits every export at that point and
every export behind its `export *` and `export * as` lines.
`EntryStarCredit` gives an `ignoreExports` rule that covers `Name` every
export of the files behind `Name`.

In production mode, a file that only user entry rules with an explicit
`"entryPointRole": "support"` match (inline `framework[]` entries and plugin
files) takes no part in dead-code analysis (issue #4068). A plugin that sets
no role keeps its entries: `ExternalPluginDef::has_explicit_support_role`
reads the configured value, not the `support` default. Plugin entry matching records such a file in
`CategorizedEntryPoints::production_excluded` instead of the entry points. A
user plugin that has the name of a built-in plugin or of an internal script
entry source keeps its entries, because entry rules carry only the name. The
final entry dedup drops each path that another entry source seeds, so a config
`entry`, runtime glob, built-in plugin entry or production script match keeps
the file a root. `production_scope` then removes the files that a module
outside the set imports, makes the rest inert in the resolved project before
the graph build, skips them in the credits that read the parsed module (package
and bin paths, Iconify names, JSX runtime packages, Module Federation runtime
calls), and hides their source-owned findings and stale suppressions. The
graph-cache resolver payload is written before the modules turn inert, and the
persisted graph is keyed on the entry-point set, so a warm cache from the other
mode gives the cold result. The files stay discovered and parsed, so `duplication`
does not change. The production `health` vital signs that come from dead code,
such as `dead_export_pct`, follow the new result.

### CLI flag-value crediting

Some CLIs load an npm package because a flag value names it: `eslint --format
gha` loads `eslint-formatter-gha`, `mocha --reporter mochawesome` loads
`mochawesome`, `node -r dotenv/config` loads `dotenv`. Fallow credits these
packages from a closed convention table of `(binary, flag)` pairs;
`crates/core/data/cli_flag_credits.toml` is the authoritative list of covered
binaries, flags, resolution rules, and tool built-ins. This is why a package
used only through such a flag (mochawesome, dotenv, a SARIF formatter in CI) is
not reported as an unused dependency.

Two invariants matter to users:

- A credit can only remove an unused-dependency finding for a dependency the
  project already declares.
- The table is never consulted by unlisted-dependency detection, so a
  synthesized name can never invent a finding.

Values that name files rather than packages abstain: relative and absolute
paths, and any unscoped value whose final path segment ends in a script
extension (`mocha --require test/setup.js` credits nothing, because tools
resolve an existing relative file before treating the value as a module).
Built-in values listed per tool (`mocha --reporter spec`, `jest --reporters
default`) also credit nothing.

Expansion is bounded twice. `MAX_SCRIPT_INDIRECTION_DEPTH` caps the depth of a
single chain, and `MAX_SCRIPT_EXPANSIONS` caps the total number of bodies
expanded for one command, because the cycle guard only rejects names on the
current path and mutually calling scripts otherwise fan out per path. Both
bounds are deliberate ceilings: a project that exceeds them loses crediting for
the deepest calls rather than degrading analysis time.

## Discovery and resolver fallback boundaries

The discovery backend uses `ALLOWED_HIDDEN_DIRS` in
`crates/core/src/discover/mod.rs` together with explicit script/plugin scopes;
a blanket hidden-directory exclusion would lose tool configuration and assets.
The default `**/build/**` exclusion matches a `build` path segment at any
depth, so per-package output in a monorepo is skipped the same way `**/dist/**`
and `**/coverage/**` are, and the same way `is_skip_listed_dir` in
`crates/config/src/workspace/diagnostics.rs` already treats the name. Keep
discovery ignore behavior separate from workspace-package candidate filtering.

A `!` entry in `ignorePatterns` is an exception, not a glob of the union
(issues #2940 and #2452). `IgnorePatternSet` in
`crates/config/src/config/ignore_patterns.rs` applies the order: built-in
defaults, then the project's own patterns, then the `!` exceptions. A path that
an exception matches is not ignored, so a hand-written source directory named
`build` or `coverage` comes back with `!src/policy/coverage/**`. These rules
apply:

- Paths under `node_modules` or `.git` are never lifted. A `!` entry that names
  one of these segments fails config load with exit 2.
- An exception can open a hidden directory. The walk opens a hidden directory
  when the literal start of an exception names it or a directory inside it, or
  when the exception names it after a leading glob (`!**/.config/**`). In a
  hidden directory that only an exception opened, the walk keeps only the
  files that an exception matches.
- The exceptions are not part of the index layout below.
  `user_ignore_pattern_count` counts only the positive project patterns.

Because the exclusion is silent by construction, the walk counts it. Every
candidate source file a built-in pattern drops is attributed to that pattern,
and one `excluded-by-default-ignore` workspace diagnostic per pattern reaches
`workspace_diagnostics[]` carrying the pattern text, an exact `file_count`, a
`directory_count`, and a `path` anchored at the matched directory that lost the
most files. One entry per pattern is what keeps the array bounded on a project
of any size; per-file or per-directory entries would scale with the tree. `path`
names the largest group and not a majority, which is why `directory_count`
travels with it: ten packages each losing one file to `**/dist/**` make every
one of them "the largest". `directory_count` counts matched scopes, not the
directories the files sat in, so one excluded subtree counts once however deep
it nests.

The anchor is the DEEPEST segment the pattern matched, not the first. The glob
is tested against the path relative to the run root, so on
`build/tools/build/a.ts` an anchor at the outer `build` would name a root under
which `**/build/**` matches again and the `--root` remedy would recover
nothing.

Preserve these properties of the count:

- Attribution reads the index layout of the compiled union. User
  `ignorePatterns` occupy `0..user_ignore_pattern_count` and
  `DEFAULT_IGNORE_PATTERNS` follows in order, so a file whose lowest match
  falls in the user range was an explicit project choice and is attributed to
  nothing. Reordering either half changes an output contract.
- Gitignored trees count zero. The walker sets `git_ignore`, `git_global`, and
  `git_exclude`, so a repository that already hides its own `dist/` prunes it
  before the visitor runs. The honest population is "candidate source files git
  did not already hide and a built-in pattern then dropped".
- Only excluded files pay for attribution. The kept-file path still runs a
  single `GlobSet::is_match`; `matches_into` runs on a per-thread reusable
  buffer and only for paths that match already.
- `**/node_modules/**` is never reported. Installed dependencies are not the
  first-party source this diagnostic is about, a project that does not gitignore
  them would report a five-figure count with no useful remedy, and skipping the
  attribution on a `node_modules` component keeps the dependency tree off the
  attribution path entirely. `**/.git/**` cannot fire, since hidden directories
  are not traversed and no exception can open `.git`.

The diagnostic does not warn on stderr and is not a
`source_never_analyzed` kind: these exclusions are designed behavior on
generated output, so caveating findings would fire on most projects and make
`fallow fix` withhold `delete-file` and `remove-export` project-wide. A human
run mentions the counts only under `--explain-skipped` on `check`, `dead-code`,
`audit` and the default run, the same flag that widens the duplication note on
`duplication` and `audit`. The one exception is a run that discovered no source files
at all while a built-in pattern excluded some: that run says so on stderr
without the flag, on the same commands, because it has nothing else to report
and a green result would be misleading. That line states two measured facts
("No source files were analyzed. The built-in ignore pattern `<p>` excluded N
files") and joins them with a period rather than a colon: `--production`
excludes, a skipped hidden directory, and the size and minification skips can
each empty the file list on their own and none of them is in this tally, so
naming the pattern as the cause would be false on exactly those runs.

The remedy depends on the pattern's shape, and the two are not
interchangeable. A `!<dir>/**` exception in `ignorePatterns` lifts either shape
in the same run, and every message names it first. A directory-shaped built-in (`**/dist/**`) is matched
against the path relative to the run root, so re-rooting inside the matched
directory removes the matched segment and the files become visible: that is the
`fallow --root <dir>` advice. A file-shaped built-in (`**/*.min.js`,
`**/*.min.mjs`, `**/*.min.cjs`, `**/*.bundle.js`) matches on the file name and
keeps matching at every root, so re-rooting re-excludes the same file; those
entries say so and point at renaming instead.

### Checked ignore files

Each directory walk that reads ignore files starts from
`checked_walk_builder` in `crates/config/src/ignore_files.rs`
(`source_walk_builder` is its source-discovery form). The `ignore` crate reads
each ignore file to its end, so a FIFO or a link to a device stops the walk.
The builder checks each file before the crate opens it: the `.gitignore` and
`.ignore` files of the root and of its parent directories, the
`.git/info/exclude` file, and the global excludes file of Git. For a linked
worktree, it checks the `.git` file, the `commondir` file of the repository
directory and the `info/exclude` file that `commondir` names, in the order the
crate reads them. A file passes when it is a regular file of at most 1 MiB, or
a link to such a file inside the project. The project is the nearest directory
at or above the root that has a `.git` entry. A file above the project, the
repository files that a `.git` file names, and the global excludes file get
only the type and size check, because a link there to a file of the user (for
example a dotfiles repository) is normal.

- A skipped file in the root or in a parent directory turns off that kind of
  ignore file for the whole walk.
- A filter checks the ignore files of each directory below the root before the
  walk enters it. A skipped file there removes that directory from the walk,
  because the crate reads all ignore files of a directory that it enters.
- Each skipped file gets one warning per process.

The builder installs that filter with `filter_entry`, so a caller passes its
own filter to the builder and does not call `filter_entry` again. Readers that
build a matcher from named files (`fallow watch`, the gitignored-target check)
and the input digest of `dead-code --finding-id` call `readable_ignore_file`
before each read. It uses the same project scope as the walk. A path below a
file, such as `.git/info/exclude` when `.git` is the file of a linked
worktree, counts as absent. The first lines of the `.git` and `commondir`
files are read as `BufRead::lines` reads them: a `\r` is removed only before
a `\n`.

### Run-time query on a static import path

A template, or a `+` concatenation that starts with a string literal, can build
only its query or fragment at run time, such as
`` import(`./x.js?t=${Date.now()}`) `` or `import('./x.js?v=' + version)`. It
gives the specifier `./x.js` and no pattern.
The text before `?` or `#` must be a relative path with a file extension,
because without one the `?` can be part of a directory or file name. A `/` in
a later static text also shows a directory name, as in `./v1.0#x/`, so such a
source stays a pattern. A source with an asset query (`raw`, `url`, `inline`,
`worker`, `sharedworker` or `init`) stays a pattern too. A missing file is an
`unresolved-import`, as for a constant query.

The string URL of a worker or a service worker follows the same rule, as in
`new Worker('./worker.js?v=' + version)`. A build entry point does not: esbuild
takes its text as it is.

### Dynamic import pattern base

`resolve_dynamic_patterns` matches a dynamic import pattern relative to the
directory of the importing file. Each leading `../` step of the pattern moves
the match base up one directory, as Vite and webpack do. The exclude globs move
to the same base. An exclude that starts above that base removes no file. A
base outside the project root matches no file. With canonical file paths, the
root check uses the canonical root.

An `import.meta.glob` entry can also start with `/` or with a path alias, as in
Vite. `project_glob_starts` in `crates/graph/src/resolve/glob_starts.rs` gives the base
directories. A `/` entry starts at the application roots of the importer
(`application_roots`), then at the analysis root. An alias entry starts at the
targets of the nearest tsconfig `paths` entry, then at the plugin path aliases.
The first base with a match gives the files. An exclude can start above the
base of such an entry. The base then moves up to the common directory, so the
exclude still removes its files. An alias that the project does not declare
matches no file.

### Workspace sources

`collect_workspaces_and_diagnostics` in `crates/config/src/workspace/mod.rs`
merges these sources and keeps the first entry for each canonical directory:

1. `package.json` `workspaces`, `pnpm-workspace.yaml` `packages`, and the Deno
   `workspace` field.
2. `tsconfig.json` `references`.
3. `link:` and `file:` specs in the `dependencies`, `devDependencies` and
   `optionalDependencies` of the root manifest and of each workspace that
   source 1 or 2 found. A target path is relative to the declaring manifest.
4. The shallow scan of two directory levels. This source runs only when no
   workspace pattern exists.
5. Nested independent projects. This source runs only when a root manifest
   declares a workspace pattern. A directory up to two levels deep that holds
   `package.json` and also `pnpm-workspace.yaml` or a lockfile
   (`is_nested_project`, with the lockfile names of
   `PackageManager::from_lockfile`), and that no root manifest pattern
   declares, is registered as a workspace with a `nested-project-root`
   diagnostic (`collect_nested_project_workspaces`). Framework plugins then
   activate from its dependencies, for example a Docusaurus site in `docs/`
   with its own `yarn.lock`. A workspace member that the root forgot to
   declare usually has no lockfile of its own, so it still gets
   `undeclared-workspace`. The unlisted-binaries check skips the uses of such
   a project while it has no `node_modules` of its own, because the root
   install does not link its binaries.
   `ignorePatterns` excludes it. The undeclared-workspace scan does not look
   inside such a directory. The `packages` entries of its
   `pnpm-workspace.yaml` declare more workspaces, read relative to the nested
   project (`nested_member_patterns`). An entry `.`, an absolute entry, and an
   entry with a `..` segment give no member. Only pnpm declares members of
   a nested project: the nested `workspaces` of npm and yarn are not read.

Four more rules keep the workspace diagnostics and the catalog checks
consistent:

- The undeclared-workspace scan skips a `package.json` with no `name` and no
  dependency field (`manifest_declares_package`). Such a file, for example
  `{"type":"module"}`, only sets the module type of the scripts next to it.
- A positive pattern whose literal directory prefix does not exist gets
  `workspace-pattern-dir-missing`, anchored at the declaring file
  (`missing_dir_patterns`). `has_missing_workspace_pattern_dirs` reads the
  same function, and the dead-code pass then does not report
  `unused-catalog-entries`, because the packages in the missing directory can
  consume the entries. Unresolved references and empty catalog groups are
  still reported. A `packages` entry of a nested `pnpm-workspace.yaml` gets
  the same diagnostic, anchored at the nested file, and
  `nested_member_dirs_missing` then skips the unused-entry check of
  that catalog only.
- `is_independent_pnpm_project` removes a nested pnpm project from the root
  catalog consumers, also when the fallow config `workspaces.patterns` adds
  it. pnpm resolves its `catalog:` references against its own catalog.
  `gather_pnpm_catalog_states` gives a workspace that a root manifest
  pattern declares to the root project (`ManifestPatternMatcher`), because
  pnpm runs from the root for that member. It gives any other workspace to
  the nearest independent pnpm project that contains it, and builds one
  catalog state for each project. The catalog findings of a nested project name its own
  `pnpm-workspace.yaml` and member manifests, and `fallow fix` edits that
  file.
- `InstallReferences` (`crates/config/src/install_references.rs`)
  reads the package names that the install settings in one directory refer to:
  `package.json`, `pnpm-workspace.yaml` and the files that its `include` names.
  When `packageManager` names a package manager, only the settings that it
  reads count (`declared_package_manager.rs`). An override value `$name`
  credits `name` in the manifest beside the setting as a used dependency. The
  overrides of a workspace package count only when it is a project of its own.
  A pnpm `patchedDependencies` entry gives no credit, because the code still
  does not use the package. `fallow fix` keeps a dependency when a patch has no
  installed package without it. `crates/engine/src/fix_plan/patches.rs` reads
  `pnpm-lock.yaml` to decide, so it also finds a patched transitive package,
  an alias and a catalog version. The patch hash in the lockfile tells which
  versions a range key applies to. Without a lockfile that has the package, the
  name and an exact version in `package.json` decide.
- `PnpmWorkspaceDoc` (`crates/config/src/workspace/pnpm_workspace.rs`)
  parses `pnpm-workspace.yaml` once and gives the `packages` patterns, the
  catalogs, the overrides and the patched packages. Each catalog or override
  entry has a `KeyLocation`. A catalog entry or an empty group gives an `unused-catalog-entries` or
  `empty-catalog-groups` finding only when its key is `Block`, because the
  fix deletes the reported lines. A flow-style entry still resolves a
  `catalog:` reference. When the YAML parser rejects the file, a line scan
  still reads the `packages` block list.

Source 3 is for older yarn monorepos. These repositories
have no `workspaces` field. The root lists each package as
`"@scope/foo": "link:path/to/foo"`, often three to five levels deep, where the
shallow scan does not go. Without the workspace, a bare `@scope/foo` import
resolves as an external package, and the package files become unused files.
A target is a workspace only when it is a directory inside the project root
that holds a package manifest. Fallow skips a target outside the root, a
missing target, and a tarball, with no diagnostic: a dependency spec is not a
workspace declaration. Fallow also skips a target that source discovery does
not walk. The first check (`is_skipped_link_target`) skips a path with a
hidden, `node_modules`, `build`, `dist` or `coverage` segment (the
`is_skip_listed_dir` list), or a path that `ignorePatterns` matches. The second
check (`dirs_reached_by_source_walk` in `crates/config/src/source_walk.rs`) walks from the root to the
targets with `source_walk_builder`, the ignore-file settings of source
discovery, and skips each target that the walk does not reach. Thus a target
under a gitignored directory is skipped, also when a nested `.gitignore`,
`.git/info/exclude` or the global gitignore holds the rule. Outside a git
repository, `.gitignore` does not apply, the same as in source discovery. A
workspace under a skipped path has no discovered source files, so each import
of the package becomes an unresolved import. A yalc copy (`file:.yalc/pkg`) is
the common case. A gitignore rule that ignores only files (for example `*.ts`)
does not prune the directory, so that target stays a workspace. The shallow
scan does not read `.gitignore`. A target with a malformed
`package.json` gets the `malformed-package-json` diagnostic, the same as a
declared workspace. Source 3 runs in every repository, also when source 1
exists, and discovery does not follow link specs of the linked packages.
A target of a member manifest is a workspace with its own manifest. An import
in that package of a dependency that only the parent member lists is thus an
unlisted dependency, and the parent entry is an unused dependency. pnpm
installs only the dependencies of the local manifest, so this report matches
the pnpm install.

In this layout the root `link:` entry is the declaration of the package. The
unused-dependency pass does not report a root `link:` or `file:` entry when
the spec is the only declaration of the workspace
(`link_only_workspace_dependencies` in `crates/config/src/workspace/mod.rs`).
Removing that entry removes the package from the analysis, and its files then
become unused files. When source 1 or source 2 also declares the target, the
entry is an ordinary dependency and the pass reports it when no code uses it.

A declared workspace member under a gitignored directory stays a workspace, so
imports and catalog references still reach its manifest. CI often clones an
upstream repository into such a directory before the install. Source discovery
does not read the files of that member, so the run cannot prove that its
dependencies are unused. The unused-dependency pass skips each member that the
source walk does not reach (`source_walked_workspaces`). This agrees with the
audit base snapshot, which does not hold the gitignored member.

## Production patterns that drop an imported file

In production mode the walk drops each file that matches
`PRODUCTION_EXCLUDE_PATTERNS`. A directory pattern such as `**/test/**` also
matches production source in a directory with that name (issue #4498). The
patterns do not change, and `ignorePatterns` exceptions cannot lift them.

The dead-code pass reports the case where a production file imports a dropped
file. `analyze/production_excluded_imports.rs` reads the resolved imports,
dynamic imports and re-exports of each analyzed file. A dropped file has no
`FileId`, so an import of it resolves to `ResolveResult::ExternalFile`. The
pass matches each such target with a source extension against the production
patterns and attributes it to the first matching pattern in built-in order. It
reads no dropped file and runs no second analysis.

The graph build keeps the absolute path of each `ExternalFile` target for
each module (`ModuleGraph::external_files_of`). The mutation plan reads them:
a JSON file that a test imports has no `FileId`, and the result cache key of
the test must still hash it. A URL target is not a path on disk, so the graph
does not keep it.

An import of a workspace package resolves to `NpmPackage` or to a fallback
`InternalModule`, so its result keeps no file path. For an import whose
specifier names a workspace package, the pass reads the entry fields of that
package manifest: `main`, `module`, `source` and `exports["."]` for the bare
name, and `exports["./<subpath>"]` for a subpath. Each entry file that exists
goes through the same match. A subpath that the `exports` map does not name is
not checked, because the pass does not repeat the resolver.

Preserve these properties:

- One `production-excluded-file-imported` entry per pattern, with an exact
  `file_count` and a sample of at most five files in path order. `path` is the
  first file.
- The pass counts a file once by its root-relative path, also when two
  imports reach it through two spellings of the root (`/tmp` and
  `/private/tmp` on macOS).
- A file that `ignorePatterns` matches is not counted. The project chose that
  exclusion.
- A support-only file (the `excluded` set of the pass) does not count as an
  importer, because it takes no part in a production run.
- The kind is analysis-stage, so each dead-code pass clears and re-records it.
  It warns on stderr and sets `degrades_analysis`. It is not a
  `source_never_analyzed` kind, so no finding gets a caveat and `fallow fix`
  keeps its actions.

## Build output entries with no source

A bundler can build a `package.json` entry such as `./dist/widget-bundle.cjs`
from a source file with another name, for example through a plugin that
makes a virtual module (issue #6247). Entry discovery maps an output entry to
a source file of the same stem only. Fallow does not run the build, so the
source file and its imports can show as unused files.

`analyze/build_output_entries.rs` runs after the detectors of the dead-code
pass. It resolves each script entry in an `OUTPUT_DIRS` directory again, with
the resolver and the canonical package directory that entry discovery uses.
It records one `build-output-entry-unmapped` diagnostic for each entry that
resolves to no graph file, or only to the source index fallback of the
package.

Preserve these properties:

- The pass records nothing when the config has an `entry` pattern, or on a
  `Base` audit snapshot.
- Only a package that owns a reported unused file is checked. A file belongs
  to the deepest package directory that holds it. A file that
  `ignoreFindings` hides does not count.
- `types`, `typings`, `.d.ts` targets, globs and non-script targets (a
  stylesheet) are not checked.
- The source index fallback (`src/index.ts` for any output entry) is a guess,
  so `is_source_index_fallback` counts it as unmapped. These count as mapped:
  a name mapping, a tsconfig output mapping, the `source` field of the
  manifest, and an equal module path below the output directory and below
  `src/` (`dist/index.cjs.js` and `src/index.ts`, but not
  `dist/widget/index.js`).
- `path` is the manifest that the loader read: `package.json`, else
  `deno.json` or `deno.jsonc`.
- A run reports at most five entries. The pass stops at the fifth.
- The kind is analysis-stage. It warns on stderr and sets
  `degrades_analysis`. It is not a `source_never_analyzed` kind, so no
  finding gets a caveat.

## Missing unique constraints

`missing-unique-constraint` reports a Prisma or Drizzle create that depends on
a read of the same table, when no unique constraint covers the compared
fields. The work has two parts:

1. `crates/extract/src/checked_creates.rs` collects a `CheckedCreate` in the
   cached parse. A text search for the create calls and the read calls comes
   first, so another file gets no walk. The reader follows a guard on the read
   (`if`, an early return, `?:`, `&&`, `||`) to the create. It gives no fact
   for a filter with an operator, for a read with `orderBy`, for an insert with
   `onConflict*`, for a function that takes a lock, or for a create in a deeper
   loop than its read.
2. `crates/core/src/analyze/missing_unique_constraint.rs` compares the facts
   with the schema. It looks for `.prisma` files and Drizzle tables only when a
   file outside the tests and seeds has a fact. It reads the SQL migrations
   only when the schema leaves a candidate.

Two packages can declare a table with the same name. The detector uses the
declarations that share the most parent folders with the file of the create.
`SqlUniques` in `crates/extract/src/orm_schema/sql_uniques.rs` replays the
migrations of each folder, so it follows a renamed or dropped table, column or
index. It leaves out revert scripts such as `0001_name.down.sql`.

A constraint covers a create when each of its fields has the same value in
both creates: the read compares the field, a repeat of the request writes the
same value, or the database writes a fixed default. A field that the read
compares with `null` does not count, because `NULL` values are distinct. The
exception is `NULLS NOT DISTINCT`. A partial constraint covers its fields.

The detector reads the schema from disk. The in-memory base run of
`fallow audit` therefore stops for a change of a file with Drizzle tables, and
the base worktree gives the base findings.

## Test-side files and test-only exports

`fallow_core::test_side::TestSideMatcher` is the one definition of a
test-side file. A file is test-side when an entry point reaches it and a
production exclude pattern or a `production.ignore` glob matches its path, or
when no runtime entry point reaches it (a test helper, a support-only file).
For normal reachability rules (`test-only-export` and `low-signal-tests`), an
unreachable file is never test-side.

The production test-importer safety scan uses
`TestSideMatcher::for_production_safety` and
`TestSideMatcher::is_production_test_importer`. It keeps every reachable
test-side file and also seeds unseeded standalone test roots (`*.test.*`,
`*.spec.*`, `__tests__/**`, and runtime default test file names), plus Node's
default `test/` directory when no test runner seeded any test entry points. The
scan walks non-runtime-reachable helpers from those test roots and checks both
`export.references` and retained named/default imports and named re-exports so
unread bindings and re-exports in tests remain protected. Detached non-test
helpers stay excluded. Two features use the matcher: the test importers of a
production finding, and the `test-only-export` rule.

The scan also looks up unused enum members and dependencies. For an enum member,
`enum_member_readers` in `crates/core/src/analyze/members/enum_readers.rs`
applies the credit rules of the unused-member check to one test-side file at a
time, so a read of the whole enum counts for each member. An enum that a class
field holds counts as a whole read here, because a removal needs proof for each
read of the field. For a dependency,
`crates/engine/src/test_side_dependencies.rs` reads the package imports of the
test-side files and credits the nearest `package.json` that installs the package.
Neither lookup compares the findings of a run with and without production mode,
because an unreachable file credits its imports in a normal run.

The `test-only-export` rule uses `TestSideMatcher::with_support_reach`. It
narrows the second rule to the files that no support entry reaches either.
Production mode analyzes a file that a support entry reaches, for example a
source file that a bundler config or a package script names, so the rule
treats it as production code. The test importers of a production finding keep
the wider rule: their export is unused in production mode, so a file that
production mode analyzes cannot import it, and a file that only a user
`supportEntry` seeds must stay test-side there.

The `test-only-export` rule runs in a default-scope run only. The graph of
that run has the test edges, so it needs no second scan.
`analyze/unused_exports_test_only.rs` checks reachable production modules.
A test-side file must reference a value export as a value. With
`testOnlyExports.includeTypes`, a type reference also qualifies a type-only
export. A type import alone never qualifies a runtime value. Declaration entry
files need no runtime importer, so with this option only a test pattern or
`production.ignore` makes them test-side. The pass runs the
unused-export rules again with `ReferenceView::Without(test_side)`, so the
references from test-side files do not count. An export that this run
reports is test-only. The pass reads `ignoreExportsUsedInFile.testOnlyExports`
independently of `unusedExports`. A boolean applies to both passes. Entry
exports, declarations re-exported by kept entry points or `@public` barrels,
`publicPackages` surfaces, `keepExportTags`, `ignoreExports` and plugin
`usedExports` rules keep the export in both passes. Because graph re-export
propagation omits synthetic entry references when a test consumer already
imports through the entry, `ReferenceView::Without` restores credit for
declarations on the kept entry surface, and `publicPackages` post-filtering
drops `test-only-export` findings on the selected package surfaces.

Preserve these properties:

- The second run uses an empty suppression context. A check of the
  `unused-export` markers there would mark them as consumed and change the
  `stale-suppression` output. The detector checks only the
  `test-only-export` markers.
- An `@expected-unused` export that only test-side files use is still
  unused, so its tag is not stale in a default-scope run.
- A production-scope run never reports the kind, so one export is never a
  `test-only-export` and an `unused-export` finding in one run.
- The unused-type results can contain Effect schemas. Only entries with
  `is_type_only` qualify as type declarations. Both reported and suppressed
  candidates use the declaration namespace for type-aware queries.

## The lifetime of workspace diagnostics

The stages record their entries in `ResolvedConfig::diagnostics`, a
`RunDiagnostics` registry. Each config resolution makes a new registry, and
clones of the config share it. The two production modes of one run and the
duplication scope of a session also share the registry of the run. Do not keep
workspace diagnostics in a static or a map keyed by the project root. The MCP
server and the Node.js binding run many analyses of one root in one process,
also at the same time, and each report must hold only its own entries.

A session that an editor or watch mode keeps has one registry for all its
passes. The clear and replace steps of each stage keep that registry current.
Each stage replaces only the kinds that it records. A source walk must not
clear `source-read-failure` or `source-parse-degraded`: the parse records them,
and a pass that finds no changed file does not parse again.

## The plugin stage as a diagnostic stage

Framework plugins are the fifth stage that writes `workspace_diagnostics[]`,
beside workspace discovery, source discovery, the analyze stage and the health
pipeline, and it has its own predicate
(`WorkspaceDiagnosticKind::is_plugin_stage`) for the same reason the other two
late stages do. Plugins run in the dead-code prelude, after the config-load
stash, so `stash_workspace_diagnostics` has to preserve their entries across
combined mode's per-analysis config re-loads; and they run INSIDE the pass that
clears the analyze stage on entry, so classifying a plugin kind as
analysis-stage would wipe it mid-run.

Its refresh rule is a single replace rather than a clear plus an append.
`record_plugin_config_diagnostics` retains every non-plugin entry, extends with
the deduplicated new set, and emits the stderr lines, under one lock, and it runs
even with nothing to record, so a config the user fixed drops out on the next
run. There is exactly one writer, at the end of the plugin run, because that is
where the root and workspace plugin results have converged; a writer inside a
workspace run would publish a partial set, and a second writer would be replaced
by the first.

Plugin config parsing is not cached: every analysis re-reads each config from
disk and feeds only the plugin config hash, so these entries are identical on a
warm and a cold cache and need no cache-version bump or mirror field. `fallow
list` runs plugins on its own inventory path and records nothing, so
`fallow project workspaces` carries no plugin-stage entry.

The stderr dedupe keys on the rendered message, not on the kind id plus the
path. One config file can hold two unreadable keys, which is two entries under
one kind on one path, and an id-and-path key printed only the first.

The ignore filter in `crates/core/src/discover/walk.rs` runs before the walker
splits a path into the source set and the config-candidate channel, so an
excluded path reaches neither. A framework config under an ignored segment,
such as `app/build/webpack.config.js`, is therefore invisible to Phase 3a in
`crates/core/src/plugins/registry/helpers.rs`, which deliberately leaves
source-extension root patterns to the discovered source set, and the path
aliases that config declares are lost. Widening a default ignore pattern
widens that loss, so weigh the config-candidate channel alongside the source
set when changing the defaults.

Resolver fallbacks in `crates/graph/src/resolve/` preserve tracked source
identity when package exports point to ignored output, pnpm virtual-store paths
or workspace self-references. Keep dependency-usage metadata when an npm
specifier resolves back to workspace source. When a bare import or re-export
resolves through TypeScript `paths` to the source of another workspace, count
the declared package name of the target workspace as used by the importing
workspace or root project. The alias scope and directory name can both differ
from the package name. An alias that stays within one workspace gives no
dependency credit. A failed alias that points into another workspace gives no
credit, but a failed alias outside every workspace keeps the credit of the
package that the specifier names. Package `imports` aliases are
owned by the nearest package manifest; do not turn unmatched hash specifiers
into global aliases. Per-file tsconfig failure may degrade to ordinary relative
or package resolution, with diagnostics, without inventing missing path aliases.
Plugin path aliases apply the longest prefix first, so a Nuxt
`#layers/<name>/` alias wins over the static `#layers/` fallback. A plugin
marks an alias to a directory that its config names as checked
(`PluginResult::push_checked_path_alias`). An unresolved import under a checked
prefix reports, also when a virtual module prefix such as the Nuxt `#` covers
it.
`fallow_config::MergedTsconfig` (`crates/config/src/workspace/tsconfig_merged.rs`)
is the one reader of tsconfig compiler options and file sets. It follows a
local, package, package-subpath (`exports`) and array `extends`, with the merge
rules of TypeScript: a later array entry overrides an earlier one, a key that a
config sets replaces the inherited value, and a relative path resolves against
the config that sets it. `paths` resolves against `baseUrl`, else against the
config that sets `paths`. A leading `${configDir}` in a path option or an
`include` or `exclude` pattern names the folder of the config that the caller
reads. A missing, unparsable or cyclic parent adds an issue and the rest of
the chain still applies. The resolver passes its JSON cache as the loader of
the reader, so a shared base config is parsed once per run. The TypeScript plugin (`jsx`,
`jsxImportSource`, `types`, `paths`), the alias replacement check, the orphan
declaration check (`files`, `include`, `exclude`, `typeRoots`), the
`rootDir` reader of boundary presets, the tsconfig output map and the resolver
fallbacks read through it. The resolver chain of a file holds the configs
that contain the file, as TypeScript decides ownership: `files` and `include`
add up, and `exclude` removes only `include` matches. The nearest tsconfig
comes first when it contains the file. A solution-style nearest config
(`files: []`) does not, so the referenced configs that contain the file count,
and the `paths` that the solution config inherits do not hide theirs. When no
config contains the file, the nearest config is the fallback. Each config of
the chain reads its own `extends` chain. The `oxc_resolver` discovery walks up past a project tsconfig that does not
contain the file, also above the analysed root. When the root has a tsconfig
on the walk from the file and no tsconfig of that walk contains the file
(directly or through a direct reference), `resolve_file_in_root` in
`file_attempt.rs` resolves without tsconfig discovery. The Sass partial
retries use the same function. The fallbacks above then decide the `paths`,
and the `imports` of the nearest `package.json` apply (issue #6116). A root
without its own tsconfig keeps the tsconfig above it. A `jsconfig.json` counts
as the config of its directory when no `tsconfig.json` is there and it sets
`paths`, `baseUrl` or `rootDirs`. The `oxc_resolver` discovery finds only
`tsconfig.json`, so `config_owner` in `tsconfig_scope.rs` names the owner of
the file, and `resolve_file_in_root` gives an owning `jsconfig.json` to the
resolver. A `paths` target resolves against
`baseUrl` (TypeScript 5), then against the config that sets `paths`
(TypeScript 7, which has no `baseUrl`), in each reader that checks that the
target exists. Every target of a pattern is tried against `baseUrl` before
any target against the config folder, as TypeScript 5 orders them. Plugin path aliases use only the first folder. The orphan check keeps every file when a parent does not
parse, and the output map maps nothing when the chain is not complete.
`scripts/check-tsconfig-reads.mjs` fails on a `"compilerOptions"` key read
outside the reader and test code. A read that needs the syntax tree of one
file, for a finding span, carries a `tsconfig-reads: allow` comment.
A bare specifier that a `paths` pattern of the nearest tsconfig matches is an
alias, also when its scope is lowercase or a real package has the same name.
When it resolves into `node_modules`, the package of the resolved file gets the
dependency credit (`package_credit.rs`). A target that is a declaration file
keeps the credit on the specifier, because that mapping is for types only.
Without an install, an alias target in a package directory that does not exist
credits that package.
An import that loads a stylesheet in `node_modules` resolves to the file and
not to a package name. `external_style_usage.rs` reads that file and its nested
imports, and it credits each declared package. An undeclared package is an
`unlisted-dependency` only at an import that names it. A nested import of a
package stylesheet gives no finding.
Web-root-relative asset resolution must preserve the importer/workspace context
before considering the analysis root. `RootImporter` in
`crates/graph/src/resolve/root_relative.rs` gives each importer its root
directories. An HTML page also accepts an existing file that is not in the file
index, such as `/src/main.tsrx`. A script or a page takes the file of a root
directory, and an HTML page also of `public`, before an alias. A plugin alias such
as `/@`, and for a script also a tsconfig `paths` pattern such as `/@/*`,
applies only when none gives a file, because an alias can come from a test
config or from another package. A
stylesheet or a component file resolves
`/src/theme.css` as Vite does: a plain CSS import reads the `public` directory first, a bundler alias
goes next, and the application root goes last. An import of a `.css` file in
Sass or Less is a plain CSS import too. `application_roots` in
`crates/graph/src/resolve/application_root.rs` infers the root, because
resolution does not know the working directory or the `root` option of the
bundler. It is the nearest directory with a bundler configuration file, or with
a `package.json` that has scripts or dependencies. A `package.json` that only
names a directory counts when the directory has an `index.html`. Nuxt reads
from its source directory only, for each importer of the project. The Nuxt
plugin owns that directory (`default_nuxt_src_dir` and the `srcDir` option), and
the resolver takes it from the `~/` alias. Nuxt 3 uses the project directory by
default, and Nuxt 4 uses `app/`. An Nx application counts when it has a
`project.json` and an `index.html`. The Laravel plugin of Vite turns the
`public` lookup off. A directory with an `index.html` below the root is the last
candidate, because the `root` option can name it. When the project declares workspaces, the search
stays inside the workspace package. There is no fallback to the repository
root, because the build has none. CSS, Sass and Less imports leave out
different extensions (`BundledSyntax`). A workspace package subpath that names
a non-source file on disk, such as `<pkg>/package.json`, credits the package
without `node_modules` (`workspace_package_asset`). An `exports` map that does
not list the subpath still blocks the import. A relative package root import
(`require('..')`, `require('.')`) uses the package source entry when `main`
names build output that is not on disk, the same as `require('../')`. A
dependency alias `"vite": "workspace:@scope/core@*"` in the nearest manifest of
the importer sends the workspace fallback for `vite/<subpath>` to the package
`@scope/core`, also when another workspace member has the name `vite`
(`crates/graph/src/resolve/workspace_alias.rs`). The result keeps `vite` as the
package name, because the importer declares the alias.

A root-absolute `<link rel="stylesheet">` URL of an HTML document that
resolves to no file is a runtime URL: the build keeps it and the server serves
it. The HTML extractor and the `` html`...` `` template visitor record these
URLs in `ModuleInfo::runtime_stylesheet_urls`, and the resolver drops their
unresolved edges (`drop_runtime_stylesheet_urls`).

A host file that merges script blocks or markup expressions collects the
template links of all of them. The hosts are a Vue or Svelte SFC, an HTML page
with inline scripts, and an Astro file with inline scripts or `{ ... }`
expressions. The host computes the list after the last merge, against all
imports of the file (`runtime_stylesheet_urls_of_links` in
`crates/extract/src/html.rs`).

A URL that another import of the same file names stays an import that must
resolve. A URL that a script `src`, a `modulepreload` link or an inline module
import also names is not in the list, because the build bundles those and
fails on a missing file. A relative stylesheet `href` stays an import that
must resolve.

Style resolution is distinct from JavaScript resolution. Preserve scoped npm
specifier identity, SCSS partial and directory-index lookup, configured include
paths and installed-package fallback. `ImportInfo::style` is part of that
routing contract. It separates a Sass `<style>` block of an SFC from a plain CSS
block and from an `@plugin`. `style_lookup` in
`crates/graph/src/resolve/style_context.rs` gives each import one lookup:
script, CSS or Sass. The importer decides when the import has no syntax of its
own. Each resolver step reads that lookup, also behind a tsconfig alias, a
bundler alias or a dependency alias. Only a Sass import uses the Sass file
names, and an `@plugin` loads a script. A stylesheet import never resolves to a
script or a component file (`StyleLookup::accepts`), also when a package names
one. The `sass` and `style` fields of a package without an `exports` map go
before `main`. The
extractor writes the bare Sass specifier `styles/theme` as `./styles/theme`.
The alias lookups remove the prefix again, and they accept only an existing
stylesheet, because the source can also name a missing relative file.
Sass leaves an `@import` with `url()` or a condition in the output, and the CSS
step of the build loads the file. `StyleImport::CssFromSass` marks such an
import. `resolve_specifier` uses the CSS lookup first and the Sass lookup next.
`stylesheet_candidates` gives the file names of a target in lookup order. A CSS
import tries `.css` first and reads the `style` condition. A Sass import tries
`.scss` first and reads the `sass` and `style` conditions. It also uses a
workspace package as a load path, so the `exports` map does not hide a
stylesheet from it.

The load paths of a Vite config go after each other lookup, also after a package.
`try_config_load_paths` in `style_load_paths.rs` reads the nearest config above
the stylesheet first. An `@import` that Sass passes on to the CSS step does not
read the load paths. The `scss` and `sass` blocks apply to both Sass syntaxes,
because the options of the entry file stay active in the files that it loads.
`apply_config_load_paths` adds the other files with the same name in a load path,
because Fallow does not always know the order of the directories. It also handles
a config with paths that Fallow cannot read. A bare name then also uses each
stylesheet whose path ends with that name, by full path segments. Without a
match, the name gives no `unresolved-import`. An explicit `../` path still gives
the finding.

React Native platform variants must remain
reachable alongside standard source extensions. When a platform extension
makes a specifier resolve to the importing file, for example `./Button` in
`Button.ios.tsx`, the resolver tries the specifier again without platform
extensions, the same as TypeScript without `moduleSuffixes`. A base file wins.
Without a base file, the first result stays. The family edges that
`crates/graph/src/resolve/react_native.rs` adds never point to the importing
file.

## Constant parameters

`crates/core/src/analyze/constant_parameter.rs` reads the function contract
facts of extraction (see the extraction reference). It joins the calls of each
module-scope function across the project. An import call resolves to its
origin export through re-export chains with `ModuleGraph::resolve_export`
and `export_binding_origin`, so two imports of one function, through a barrel
or directly, merge into one call list. The rule reports a parameter only when
the world is closed. Each condition that can hide a caller makes it abstain
for the function with one `Abstain` reason; `RUST_LOG=debug` logs the count of
each reason:

- `parse-incomplete`: a module of the project has a parse error or a panic.
- `open-contract`: the contract has an `incomplete` reason.
- `public-api`: the value surface of a package entry point, or an export with
  a visibility tag that `keepExportTags` keeps, such as `@public`. The rule
  reads the extraction results, which hold each tag as written, so it applies
  the key itself. The graph build clears the other tags before it runs
  (`crates/core/src/graph_build/visibility_scope.rs`), so the unused-export
  check, the re-export credit and the trace see only the kept tags.
- `entry-export`: the value surface of an entry point (this covers
  `dynamicallyLoaded`), an export that a plugin `used_exports` rule matches,
  or a side-effect registration.
- `dynamic-import`: a dynamic import or a dynamic import pattern reaches the
  module. This covers a source that resolves to a file, and a pattern with a
  relative static prefix, which blocks only the files that it matches.
- `opaque-module-load`: a module of the analysis has an `import()` or a
  `require` call whose source does not give a file or a pattern, such as
  `import(name)`, `` import(`${name}`) `` or `require(name)`. A conditional
  or logical source counts when one branch has no static specifier, as in
  `import(flag ? './a' : name)`. `module.require(name)`,
  `globalThis.require(name)` and a module-level `const r = require` also
  count. A local binding named `require`, such as a parameter, does not
  count. A template or concatenation source whose last static part ends in
  a data extension, such as `` import(`@/locales/${lang}.json`) ``, does not
  count. A query such as `?raw` after the extension is allowed. A source that starts with `#` still counts, because a package
  `imports` map can change the extension.
  Extraction records `FunctionContractFacts::opaque_loads`. The semantic
  pass in `crates/extract/src/opaque_loads.rs` reads the uses of each loaded
  value:
  - `names` holds each export name that the code reads on the value: a
    member (`mod.pad`, `mod?.pad?.()`, `mod['pad']`), a destructured key, an
    `in` test (`'pad' in mod`), a parameter of an inline `.then` callback,
    `(await import(x)).default`, `require(x).pad` and a JSX member tag
    (`<mod.Pad />`). The rule blocks the function that each module exports
    with that name, also through a re-export. An alias re-export
    (`export { pad as leftPad }`) blocks the origin function. A name that
    resolves to a namespace re-export (`export * as ns`) blocks the surface
    of its source. `default` names the default export.
  - `escapes` is `true` when the value goes to code that the pass does not
    follow: an alias, a later assignment, a return from a function that is
    not a loader (see `loaders` below), a call argument
    (`Promise.all([import(x)])` too), an object or array element, an export,
    a spread, an iteration, a computed key that is not a literal, a direct
    call, a rest element, a `.then` callback that is not an inline
    function, or a `.then` callback that reads `arguments`. A top-level
    binding of the value in a Vue `<script setup>` block, a Svelte script,
    an Astro frontmatter or a Glimmer file is also an escape, because the
    template can read it. A read of the global `require` as a value, such
    as `require.call(null, x)` or `[x].map(require)`, is also an escape. An
    ambient `declare` of `require` does not hide the global loader.
    `.catch()` and `.finally()` on the load keep the loaded value. On an
    escape, the rule blocks each exported function of the project and, in
    type-aware mode, each exported class with methods. A debug log
    line names each module with such an escape.
  - A fallback of a binding of the value, `mod.default ?? mod`,
    `mod.default || mod` or `flag ? mod.default : mod`, is also the loaded
    value when each branch is the binding or one named member of it. The
    pass reads the result with the same rules, so
    `const api = mod.default ?? mod; api.migrate()` reads `default` and
    `migrate`. A branch with any other value, such as `mod ?? {}`, is an
    escape. An `await` of the binding or of such a fallback reads `then`
    and keeps the loaded value.
  - A discarded value (`await import(x);`, `require(x);`) blocks nothing.
    When the loaded file is part of the analysis, its callers are visible.
  - `loaders` holds each module-scope function that returns the loaded
    value, with a `return` or as an arrow expression body, for example
    `export const load = (path) => import(path)`. Such a return is not an
    escape. The flag `promise` is `true` when a call gives a promise of the
    value: the function is `async`, or it returns the promise of an
    `import()`. Extraction reads the uses of the result of each call of a
    local or imported function twice, as the value and as a promise, into
    `FunctionCalls::results`. The rule reads the side that matches the
    loader, so `const mod = await load(name); mod.migrate()` blocks only
    exports named `migrate`. A loader that returns the result of another
    loader is also a loader. A return from a nested function or a method is
    still an escape. A loader with a caller that the facts do not hold
    (any abstain reason other than `test-file`, for example `entry-export`
    or `value-reference`) blocks each export.
  A function that no export exposes stays a candidate. A file outside the
  analysis, such as a test file or a support-only file under `--production`,
  does not count.
  When `dynamicallyLoaded` matches at least one non-excluded analyzed code
  module (JS, TS, Glimmer, Vue, Svelte, Astro, or MDX, excluding
  `.d.ts`/`.d.mts`/`.d.cts`), unknown-source loads are scoped to those matched
  modules across the project.
  The rule records `opaque-module-load` on the value surface of each matched
  module (including namespace re-exports and ambiguous `export *` contributors)
  instead of blocking every export in the project. If `dynamicallyLoaded` is
  empty, matches only non-code files such as JSON or CSS, or has all matches
  excluded under `--production`, the rule falls back to project-wide
  `opaque-module-load`.
- `commonjs`: the module has CommonJS exports, or a `require` reads it.
- `namespace-escape`: a namespace import of the module is read as a value, or
  a named import resolves to a namespace re-export.
- `value-reference`: a local escape, an import binding reference that is not
  a call (also in a module without function facts, for example `[1].map(f)`
  or `<F />`), a call with a member path on a named or default import (`call`,
  `apply`, `bind`), or an import whose uses the facts do not hold. The last
  case covers a used binding with no recorded call or reference, and an
  `ImportedCallSite` with no matching call fact.
- `unresolved-target`: a call or reference whose target does not resolve to
  one export blocks each exported function with that export name.
- `template-callers`: a template host, or a file that is not a JavaScript or
  TypeScript module, blocks its own contracts and each function that it
  imports. A side-effect import from such a file blocks each contract of the
  target, which covers a Vue `<script src>`. An HTML page with an inline
  script blocks each exported function of the project, because extraction
  does not record the imports or the `import()` calls of that script.
- `direct-eval`: the same, for a module with a direct `eval`.
- `classic-script`: a module with no imports, no exports and no re-exports.
- `auto-import`: a synthetic auto-import edge reaches the module.
- `asset-import`: an import, a dynamic import or a re-export with a query,
  such as `./op.ts?raw` or `./op.ts?url`, or with a webpack inline loader,
  such as `raw-loader!./op.ts`, reads the module as text or as a file. The
  rule blocks each contract of the module, because a copy of the code can
  run with callers that the project does not hold. A type-only import does
  not block.
- `test-file`: a test file declares the function. The path below the project
  root matches the test subset of `PRODUCTION_EXCLUDE_PATTERNS`
  (`is_test_or_spec_file`, which leaves out the tooling-config and dotfile
  patterns). A test file stays a caller of the functions of other files.
- `too-few-calls`: fewer than `MIN_CALL_SITES` (2) calls.

The analysis also reads `import_binding_references`, which
`release_resolution_payload` drops before analysis. While the rule is on,
`analyze::release_resolution_payloads` keeps that one field.

For one parameter, a written, rest or array-pattern parameter gives no
finding. A self-call that passes the parameter on at the same position is
neutral and does not count; `ArgFact::Param` at another position is unknown.
Each other call must give one value (`identical-argument`), or
`ArgAt::Omitted` for an optional or defaulted parameter (`never-passed`).
When neither verdict applies and an identifier parameter has a default, if
every counted call passes a non-`undefined` literal or an object literal, the
rule reports `unused-default` with `evidence: None`. An omitted argument and
a literal `undefined` are different, and both prevent `unused-default`. A
`never-passed` subject with a neutral self-call gives no finding, because the
recursion carries a value that the function made.

`constant_parameter_values.rs` decides when two values are the same. A
literal equals the same literal. An `ArgFact::Binding` resolves to a
`(declaring module, local name, enum member)` key: a local binding as the
extractor recorded it, an import through `resolve_export` and
`export_binding_origin`. The origin must be in `literal_consts` of its module
(a `const` with a literal initializer), or an export with an `EnumMember`
member of that name. Two bindings with one value, or a binding and its
literal, are different values. An object literal, an array literal and a
folded expression are unknown.

An object-pattern parameter gives one subject for each recorded key
(`ParamFact.keys`) that the module does not write. The extractor records keys
only for a pattern with no default or the default `{}`. For each call, an
omitted argument or `undefined` sets no key when the parameter has that
default, and is unknown when it has none. An `ArgFact::Object` gives the
value of the key, or no key; each other argument is unknown. A
`KeyValue::PassThrough` of the same key at the same position is a neutral
self-call. The finding carries `option_key`, and `parameter_name`, `line` and
`col` name the local binding of the key.

A named parameter also gives one subject for each recorded key, but only the
verdict `never-passed` gives a finding. An omitted argument sets no key,
because the parameter is then `undefined` or `{}`. The keys give no finding
when the parameter itself is `never-passed` or `identical-argument`, because
the finding for the parameter covers them. `parameter_name` is the key, and
`line` and `col` name the key in its first read.

A `constant-parameter` suppression on the line of the parameter, of the
option key or of the function hides the finding. Calls from each module count, also from test
files and unreachable files; `--production` drops test files at discovery.

### Unused argument keys

`unused-argument-key` uses the caller checks of `constant-parameter` before the minimum call count applies.
It reports a key that at least one call outside a test file passes, and that the function never reads.
One call is sufficient, because the reads of the function decide the finding.

The function must read at least one other key of the parameter. Each use of the parameter must be one of these:

- a static read (`input.id`, `input?.id`, `input["id"]`);
- a destructuring declaration or an object pattern with static keys and no rest;
- a nullish or truthiness check of the parameter.

Any other use can read each key, so the parameter gives no finding. Examples are a spread, a computed key, a call argument, a `return`, a write and a method call on the parameter.

Each call must pass an object literal with static keys and no spread, or omit the argument, or pass `undefined` or `null`.
A type can require a key that no code reads. Thus the function must own the type of the parameter:

- the parameter has no type, or an inline type literal;
- the type is an `interface` or a type literal alias in the same file. The module does not export it, and the parameter is its only reference.

`T | undefined`, `T | null` and `Readonly<T>` of such a type are also accepted.
The detector skips a function with type parameters, a function with a typed binding, and a function that a `typeof` type names.
It also skips a parameter whose argument has a type assertion or a `satisfies` constraint, except `as const`.

The finding is on the property in the parameter type, or on the parameter when it has no type.
`argument_fields` lists the properties at the calls. A suppression on the line of the property, the parameter or the function hides the finding.
`--changed-since` uses the file of the finding. When a change adds an unread key only at a call, and the function is in an unchanged file, the scope hides the finding. `fallow audit` compares both sides of the change, so it reports the finding as introduced.

### Absent component slots

`absent-component-slot` and `absent-component-prop` use one caller review in
`crates/core/src/analyze/component_callers.rs`. The review resolves each
rendered tag to a component, and collects the components with a use that can
hide a caller.
Both rules apply the same narrower block for a dynamic Vue `<component :is>` tag:

- The tag makes the components that its file imports, and the file's own
  component (which can render itself by its `name` option), ineligible.
- Any other component that the tag can render is a script value, a lazy import,
  a glob import, or a `require.context` match, and the review excludes those.
  An opaque dynamic `import()`, `require()`, or non-relative `require.context`
  in reachable code makes every Vue component ineligible.
- Vue 2 and `@vue/compat` also render a component for an `is` attribute on a
  native element, such as `<tr is="Row">`. Vue 3 does so only for a static
  `is="vue:Row"`. The extraction records the other forms in
  `ComponentContractFacts::vue_2_native_is`. The review ignores them only when
  the package of the file has Vue 3 or Nuxt 3 or later, and not `@vue/compat`.
  An unknown version gets the Vue 2 block.
- Vue can also find a component by name. `app.component(name, Component)` is a
  script value too. Nuxt registers names from `components/global/`,
  `*.global.vue` and `global: true` (not in the options of an
  `addRouteMiddleware` call), and `*.ce.vue` components can receive
  attributes and slots from external HTML, so the review excludes these
  components. Aliased or re-exported `#components` entries exclude the matching
  component by name, and namespace, star, or dynamic `#components` loads exclude
  every Vue component. A dependency that compiles Markdown to Vue (such as
  `vitepress`, `@nuxt/content`, or `docus`) makes all Vue components ineligible.
- When a non-entry Vue component (or an entry component that is also called or
  imported) renders a sole-root component without `inheritAttrs: false`, Vue
  forwards fallthrough attributes to that root component, so its props are
  treated as unknown.
- Unreadable Vue markup (`<template lang="pug">`, `<template src>`,
  `vue.compile`, or a malformed tag) still makes every Vue component ineligible.
- Static `<component is>` and `<component :is>` selectors decode HTML character
  references in attribute values and recognize Vue's full HTML, SVG, and MathML
  native tag sets without treating them as dynamic component selectors.
- Vue `v-for` and `v-slot` shadowing tracks only bound identifiers (not
  destructuring property keys) and scopes each binding to the element subtree.

Almost every Vue application has a dynamic tag. A block on every component
would leave both rules without findings.

A dynamic Svelte or Astro tag (`<svelte:component>`, `<svelte:element>` or an
`is` attribute) makes only the Lit elements and the Svelte components that its
file imports ineligible. Other code that supplies a component object names the
component, and the review excludes a component that code uses as a value. A
Svelte template tag such as `{@const Row = Card}` counts as such a use. The
same reason applies to a JSX tag on an instance, such as `<this.props.icon />`.

The extraction gives each slot to the nearest component tag above it. An
element without a closing tag makes the slots of the open components unknown.
A native element, or a tag in `v-pre`, is not a caller. An unresolved tag makes
each component with that file name, directory name or `name` option ineligible,
because a component can render itself by its `name` option.
A read of one slot (`$slots.footer`) keeps a component eligible. A use of the
whole slots object does not.

### Absent component listeners

`absent-component-listener` uses the same caller review. It reports an event
that a Vue component declares and emits, when no reachable caller listens to
it. An event without an emission stays with `unused-component-emit`.

- Vue template bindings supply synthetic props to `absent-component-prop` too:
  `@event` and `v-on:event` supply the camelCase `onEvent` key (with `Once`,
  `Capture`, and `Passive` suffixes in modifier order), known `v-on` objects
  supply `onKey` props, `v-model` supplies `onUpdate:*` plus `modelModifiers`
  or `<arg>Modifiers` when modifiers are present, and known `v-bind` objects
  normalize kebab-case keys to camelCase.
- Event names compare without letter case and hyphens, while literal dots stay
  intact. Template directives split dot modifiers before normalization and
  remap `@click.right` to `contextmenu` and `@click.middle` to `mouseup`.
- `v-model`, `v-model:arg`, `:prop.sync`, and an `onEvent` prop (with a
  non-lowercase character after `on`) are listeners. A handler prop ending in
  `Once` credits both the literal `*Once` event and the base event. Code that
  calls `$on` or `$once` can hold any instance, so its static event name is a
  listener for every component. A local `const` initialized with a string
  literal counts like the literal itself, including in an array of names. An
  unknown name stops the rule.
- `v-on="object"`, `@="object"`, a dynamic argument and an object spread with
  unknown keys make the listeners of the caller unknown.
- A component can clone its slot content and add listeners, as `cloneVNode`
  does. The listeners of a direct slot child are thus unknown, unless the
  parent is a project component that renders its slots in place
  (`ComponentSlotFacts::renders_in_place`). This block applies only to
  listeners. For props it would remove a large part of the correct findings.
- A computed `emit(name)` excludes the component that contains it.

### Unused return keys

`unused-return-key` uses the caller checks of `constant-parameter` before the minimum call count applies.
A single caller can prove that it reads one key and ignores another.
The detector combines the reads from all modules.
It skips an async function if any caller reads its result without `await`.
An explicit return type, type assertion or `satisfies` constraint can require a key. Fallow skips those objects but accepts `as const`.
A read through `this` protects a key but cannot replace a caller read.
If a caller invokes a method whose body Fallow cannot inspect, the method can read any key. Fallow skips that object.
The value of a getter is such a method, because a getter can return a function that reads the object through `this`. A read of the getter without a call is a supported use.
An inherited method, such as `valueOf`, also gets the whole object. Fallow skips the object if a caller or a method invokes a name that the literal does not define, or if a method uses `super`.
An import alias (`import g = tax.getTax`) hides the calls through it. `unused-return-key` and `constant-parameter` skip each function that an alias names.
A suppression on the function or the key hides the finding.

A caller can copy the result into a new object: `{ net: 100, ...getTax(100) }`.
The detector follows a copy that the code reads directly, that a `const` holds, or that a module-scope function returns.
The function that returns the copy must pass the same caller checks.

### Unused frozen object members

`unused-frozen-object-member` runs on the shared member scan (`crates/core/src/analyze/members/`) when enabled globally or through a file override. It defaults to `off`.

- The detector skips declaration files and exports on a public package entry surface (`public_enums` / `public_class_exports`).
- At least one declared key must have a known static read.
- Any whole-object escape (`*`, `(escape)`), opaque use (`(opaque)` from member calls, tagged templates, writes, deletes, typed aliases/assertions, or `typeof import("./...")`), or access to a root member name not declared by the literal skips the whole object.
- Initializer expressions can have side effects, so the rule emits a manual review action and a line suppression action, never an automatic fix.

- A read of the copy counts as a read of the result, unless a later property in the literal has the same key.
- Another spread in the literal does not replace a key, because its keys are unknown.
- A read through `this` in a method of the new literal counts as a caller read.
- A spread runs each getter of the result, so Fallow does not report a getter of a copied result.
- Fallow skips the result if a caller invokes a method of the copy that it cannot attribute to one inspected function, such as an inherited method.
- Fallow skips the result if functions forward copies in a cycle, or if a function returns a copy of a local copy.

A type can require a key that no code reads.
The detector skips a function with a copied result if the result or the copy has a type annotation, an assertion other than `as const`, or a `satisfies` constraint.
The same holds for a type on the called function, on `this` in a method, or on a function that the object uses as a method.
The detector also skips a function with a copied result if a `typeof` type names the function or a function that returns the copy, such as `ReturnType<typeof getTax>`. The same applies to a function whose name a module augmentation (`declare module`) uses or declares. An augmentation name matches each function in the project that has the name, or that a module exports or re-exports with the name. An augmentation can also declare the receiver of an exported function, so the detector skips the result if a caller invokes such a function as a method of the copy.
A type-only import, export or re-export also counts as such a type, because it can only serve types.
These type checks do not apply to a function whose result no caller copies.

## Findings that other files can hide

A rule that needs all callers, readers or providers must skip a finding when
one of them can be unknown. Keep that skip as narrow as the evidence allows:
the file, the modules that it imports, or the names that it reads. A skip of
each finding in the project makes one line of code silence the rule without a
message.

`crates/core/tests/integration_test/sibling_isolation.rs` checks this. It adds
one sibling file to a project with findings in every framework, and compares
the findings of the other files.

- `ISOLATED` lists the constructs that hide nothing in other files.
- `PROJECT_WIDE` lists the constructs that hide unrelated findings, with the
  exact rules and frameworks.
- `NAMED_COMPONENT` lists the constructs that hide only a component that the
  sibling names.

Add a case when a rule starts to skip findings because of code in another
file. A new `PROJECT_WIDE` case needs a reason that no narrower evidence is
available.

## Framework and analysis regression boundaries

Framework activation needs explicit project evidence. Plugin entries and
`used_exports` rules are separate: a generated-binding entry can require export
credit even under entry-export checking. SvelteKit remote functions and layout
reset routes, Electron renderer inputs, browser-extension manifest entries,
Kibana `kibana.jsonc` plugin entries and WXT entrypoint helpers have
deliberately different scopes. Their source tests
must retain unrelated-file controls. Vite preprocessor data and Cypress config
paths must pass through shared path/config parsing instead of local copies.
See the [plugin reference](plugin-internals.md) for ownership and validation.

Keep decorated/lifecycle member credit distinct from enum-member usage, and
preserve typed instance/inheritance propagation without inventing unresolved
types. Visibility markers and same-file export references have different
semantics: local value use does not necessarily make an export surface public.
An `expected-unused` marker becomes stale when reachable consumers adopt the
export. Disabled-rule suppressions must not become stale merely because their
detector did not run.

Dependency credit must distinguish source, scripts, configuration, required
installed peers, optional peers and runtime-provided built-ins. The
peer-dependency closure starts from the imported packages and also from the
packages that a script runs, that a plugin config names, or that a plugin
credits as tooling with evidence of use. Plugin tooling without evidence and
catalogue tooling do not start a closure. The peers of an installed package are
its `peerDependencies` and the `peerDependenciesMeta` entries with
`optional: true`. The dependency trace reads the same
seeds through `TraceProvenance::peer_seeds`, so `peer_of` names the same
hosts. A duplicate-export group drops a star re-export overlay: a module that
imports `X` under another local name from a group member, declares
`export * from` that same module, and declares its own `X`. The overlay
re-exports the full surface of the member and replaces one binding, as a
re-export chain member does. The star edge must have a declaration span, so a
star edge that the graph layer synthesizes does not count. An overlay is
dropped only when its overlay links reach a member that is not an overlay.
Two modules that overlay each other both stay. A module that imports `X` under
an alias and declares its own `X` without the star re-export is a wrapper.
Importers see two `X` exports with different behavior, so the group keeps the
wrapper.
A group also drops each export of a Svelte instance script. Such an `export`
declares a prop or a member of the component instance, not a module export. The
extractor records the byte range of that script as the semantic fact
`SvelteInstanceScript`. The module script keeps its exports in the group.
A group also drops each export that a file forwards to a framework. When a
plugin `used_exports` rule reads `GET` from a route file, and that file forwards
`GET` from another module, the framework sets the name in both. The entries that
resolve to the forwarded binding leave the group, also the ones of a barrel
between the two files. A route file that renames an export on the way
(`export { list as GET }`) gives no such credit to `list`.
`duplicate-export-alias` is a different rule: it reads the export surface of one
file, not the names of several files. It groups the `ResolvedModule` exports by
binding: a local export by its local name and type-only flag, a named re-export
by its source specifier, imported name and type-only flag. A group with two or
more distinct export names is a finding. The rule skips `export *`, exports
with an empty span, files with CommonJS exports (`export =` turns an imported
binding into a `default` re-export, and the module object is not one binding),
component files, and unreachable files. It also skips a binding when plugin
`used_exports` rules match each of its names. Entry files are reported, because
the finding is about the export surface, not about usage.
Dependency ignores suppress findings without fabricating resolution edges. Raw-specifier
unresolved-import ignores are not filesystem globs. A relative import whose
target is missing and ignored by a repository ignore file is build output, not
an unresolved import; this check reads no global git excludes file and applies
only inside a git repository. The resolver records the missing paths that a
project package `exports` entry names for an unresolved bare specifier
(`ResolvedModule::missing_export_targets`, kept in the graph cache), and the
same check applies when each of those paths is ignored. No edge points at a
missing path. Static test coverage is
reference reachability, not runtime line coverage; complexity suppression
controls findings while aggregate metrics continue to describe the source.
Security and feature-flag analysis retain their own opt-in contracts and cannot
be silently folded into dead-code totals.

## Verification must observe production behavior

Test adapters may construct inputs or expose observations from the real
implementation. They must not keep retired normalization, parsing or graph
algorithms alive solely for their old tests. A differential reference algorithm
is useful when tests compare its result with production across meaningful
inputs. A test-only copy that is never compared with production is not such an
oracle. Performance assertions must observe actual operations, rather than
infer an operation count from a result enum or other derived label.

## Clone range suppressions

`// fallow-ignore-start code-duplication` and `// fallow-ignore-end
code-duplication` suppress clones in a range of lines (issue #4706).

- `fallow_types::suppress::Suppression` has a `scope`: `File`, `Line`, or
  `Range { end_line }`. `applies_to_line`, `is_suppressed` and
  `is_file_suppressed` never match a range entry, so no line-based detector
  applies a range by mistake.
- One pairing function, `ParsedSuppressions::pair_ranges` in
  `crates/extract/src/suppress.rs`, serves the AST path and the line scanner.
  A start with no end, an end with no start, a nested start, a marker with no
  kind, and a kind other than `code-duplication` become a
  `RangeMarkerProblem` with no effect. In a mixed kind list the
  `code-duplication` part applies. A range marker must be on its own line.
  A marker that shares its line with code has no effect and becomes a
  `not_own_line` problem, so the user sees it on the marker line, not only
  as an unmatched end.
- Clone detection uses the line scanner that it already runs. It drops a
  range marker whose offset is inside a string or template literal token,
  then pairs the rest (`range_mask::pair_ranges_outside_strings`).
- `detect_and_postprocess` gives each hashed token inside a range a unique
  hash value before the near-clone, shingle, suffix array and rolling paths,
  and after the token cache save. No repeat can hold a unique value, so a
  clone inside a range is gone and a clone that reaches into it is cut at the
  border. A cut part then meets the normal `minTokens` and `minLines`
  thresholds or is not reported. Near clones come from their own token
  stream, so the detector drops each near instance that overlaps a range.
- `fallow duplication` (and so `fallow audit`) reports the problems as
  `invalid-suppression-marker` findings. `fallow project suppressions` lists a range with
  `level: "range"` and `end_line`, and a marker with a problem with its
  `problem`. `require-suppression-reason` reads the reason of the start
  marker.
- The token cache stores the range scope and the problems, so a change of
  the marker semantics needs a `DUPLICATION_CACHE_VERSION` bump. `ModuleInfo`
  carries the problems for the inventory, which `CACHE_VERSION` covers.

## Clone group location

`duplication_detector::location` sets `CloneGroup::location` after the line
suppressions and before the `ignoredClones` filter (issue #5249). A file is a
test file when `fallow_core::discover::test_file_patterns()` or a
`duplication.tests.patterns` glob matches its root-relative path. The detector
does not read the plugin test patterns: plugin detection costs about as much
as the duplication pass, and `fallow duplication` does not run it.

- After the `ignoredClones` filter, `apply_test_minimums` drops each `test`
  group below `duplication.tests.minTokens` or `duplication.tests.minLines`, and
  the stats are computed again. A `mixed` group keeps the global minimums.
- `stats.clone_groups_below_test_minimum` counts the dropped groups, and
  human output prints a note.
- A test minimum at or below the global minimum has no effect: the detector
  does not find groups below `minTokens` and `minLines`.
- `duplication.tests.ignore` defaults to `true`, excluding all files matched by
  `test_file_patterns()` or `duplication.tests.patterns` before tokenization.
  Set `duplication.tests.ignore` to `false` to analyze test files and tag `test`
  and `mixed` clone groups. `DUPLICATION_DEFAULT_IGNORES` covers generated build
  output only.
- A file outside the root is never a test file, so a `test` directory above
  the root does not tag a group.
- The token cache does not store the location, so a change of
  `duplication.tests` needs no `DUPLICATION_CACHE_VERSION` bump.

## Duplication tokens

`FileTokens::tokens` is a `TokenStream`
(`crates/engine/src/duplication_detector/token_stream.rs`). Each token takes
16 bytes: a `PackedKind` with the index of its text, and the span. The texts
of all identifiers and literals of the file are in one buffer. A reader gets a
`TokenRef` with a `TokenKindRef` that borrows its text. The token visitor
writes into the stream, so it allocates no string for each token.

The token cache stores only the data that exact detection reads: the hash, the
span and the `ExactKind` of each token, the function, invocation, and literal
argument spans, the line count, the suppression markers, and a digest of the
source. A
change of these parts or of a token hash needs a `DUPLICATION_CACHE_VERSION`
bump. The cache does not store the source or the token texts, so a warm run
reads a source again in these cases:

- The file holds a reported clone. The detector reads the source for the lines
  and the fragment, and drops the instance when the digest does not match.
- The file has a range marker. The range mask needs the line of each token.
- The mode compares identifier names (`structural`, or a normalization with
  `consistentIdentifiers`). Only the files that the shingle filter keeps, and
  the files with markers, are tokenized again. A file whose digest does not
  match leaves the corpus, because the shingle filter used the old hashes.
- The entry is malformed. The cache is a file in the checkout, so the run
  accepts a span only when it is a range of the source.

The key of an entry is the bytes of the path, not its lossy text. Two paths
that are not UTF-8 can have one lossy text.

Near detection reads the names and the function spans of every file, so a run
with `duplication.near` does not use the token cache.

In `structural` mode a run compares the corpus two times (issue #7390,
`exact_copies.rs`). The structural tokens replace local names and leave out the
annotations in function bodies, so they miss some exact copies: a helper can be
local in one file and imported in the other, and a block can fall below
`minTokens` without its annotations. The second comparison uses the tokens of
`mode: exact`:

- `TokenizedCorpus::exact` holds its tokens. The token cache stores them in
  `exact-copies-00.bin` through `exact-copies-31.bin`, and `SharedParseTokens` makes them from the same parse.
- The report gets each exact group that no structural group covers. An added
  group replaces each structural group that it covers.
- An added group gets its handle after the structural groups. With the same
  content hash and the same details as one of them, its `-rN` ordinal starts
  after theirs. With other details it gets a `-d<8hex>` suffix. The handles of
  the structural groups do not change.
- An `ignoredClones` key of a structural group also hides the exact copies
  inside that group.
- The corpus totals come from the exact tokens, because these include the
  tokens of the annotations.
- A suppression marker is stale only when no comparison uses it.

In `structural` mode a run also makes a third comparison (issue #8146,
`kept_names.rs`). A name that one file declares at module level and the other
file imports is a renameable token in the first file and a fixed token in the
second. So each use of the name splits a renamed copy. The third comparison uses
the structural tokens and keeps the name of each module-level reference
(`IdentifierRole::ModuleLevel`):

- The structural comparison still replaces these names. So two copies that each
  call their own helper keep their group.
- `TokenizedFile::kept_names` holds only the hashes that differ from the
  structural ones. The token cache stores them in the same entry.
- The corpus holds only the files with a name that is module-level in one file
  and not in another, and the files with a suppression marker. A run without
  such a name skips the comparison.
- The report merges its groups by the rules of the exact copies. They get their
  handles last. Of two equal groups, the exact one stays.
- The name in the declaration itself stays renameable, and so does a function or
  class name inside its own body.

In a bare run where health shares the parse of the dead-code analysis, the
duplication analysis uses that parse (issue #5793):

- `SharedParseTokens` implements `fallow_extract::ProgramObserver`. The
  extraction parse gives it each JavaScript or TypeScript program that it
  parses from source. A cache hit, a file that nests too deep, a markup file
  and a file that a `duplication.ignore` pattern skips give no tokens.
- The store tokenizes the program of the first parse with the same visitor,
  JSX retry and normalization as the duplication tokenizer. The extraction
  parse allows a top-level `return` for a module kind that the extension does
  not fix, and the duplication parse does not. The program is the same,
  because the parser reports this case as a recoverable error.
- `AnalysisSession::analyze_dead_code_sharing_parse` runs the duplication
  analysis after the parse. A run with its own Rayon pool schedules the work
  in that pool. Other runs use a helper thread. The duplication analysis can
  overlap the graph build and the detectors. The duplication tokens stay in
  memory during the graph build. A session with a kept or a warm parse gives no
  tokens, and the duplication analysis tokenizes each file itself.
- The duplication analysis takes the tokens of a file in this order: a token
  cache hit, the store, its own parse. The token cache records the time before
  the shared parse as the read time, so a file that changes during the run is
  read again in the next run.
- The parsed modules and the duplication data are in memory at the same time.
  The compact token stream pays for that overlap.

## Stale clone suppressions

`fallow duplication` reports a `code-duplication` marker that hides no clone in
`stale_suppressions` (issue #5406). The dead-code run never checks these
markers: `CodeDuplication` is in `NON_CORE_KINDS`.

- `duplication_detector::stale_markers` holds the markers of each file with a
  usage flag. A marker is used when a clone instance would be reported at its
  place without the markers. A next-line marker needs an instance on its
  target line. A range needs an instance that overlaps the range. A file
  marker needs an instance in the file.
- The main detection records usage before the range drop, the line filter,
  `ignoredClones` and `minOccurrences`. A change of these settings does not
  make a marker stale.
- A file marker and a range hide their clone from the main detection. When
  the corpus has one of them, `detect_and_postprocess` copies the unmasked
  token data before the mask, and keeps the files that a file marker hides.
  A check pass then runs the exact detector, and the near detector when
  `near` is on, over that copy. The pass is focused on the files with a
  marker that is not proven yet. A large corpus copies only the files that
  share a shingle with those files. A corpus without a marker pays nothing.
- A file too small to hold a clone gives its markers as stale without a pass.
- The session writes the severity of the `stale-suppression` rule onto each
  entry, and removes the list when the rule is `off`. When the rule is `off`
  and no override applies, `with_stale_marker_check` sets
  `DuplicationConfig::check_stale_markers` to `false`, and the detector skips
  the check. This field is not a config key. The CLI raises `warn` to `error`
  under `--fail-on-findings`. An entry at `error` fails the
  `error-severity-findings` gate of `fallow duplication` and the bare run.

## Adding or changing an analyzer

Follow [analyzer authoring](../analyzer-authoring.md). Update the shared issue
metadata, output actions, schemas, editor surfaces, MCP metadata, suppression
handling, and fixtures as one contract.

For correctness work, prove the exact syntax with a focused fixture, then run a
representative public project before the broad repository verification.
