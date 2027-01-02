# Extraction internals

Use this reference for parsing, AST facts, embedded languages, source mapping,
and parse-cache changes.

## Ownership

- `crates/extract/src/lib.rs`: parse entry points, parallel dispatch, and
  cache-aware file processing.
- `crates/extract/src/parse.rs`: Oxc parser and semantic setup.
- `crates/extract/src/visitor/`: JavaScript and TypeScript import, export,
  member, call, and framework facts.
- `crates/extract/src/cache/`: cache types, conversion, storage, and tests.
- `crates/extract/src/complexity.rs`: JavaScript and TypeScript complexity,
  including the synthetic `<module>` unit for module-scope branching.
- `crates/extract/src/template_complexity/`: synthetic `<template>` complexity
  for Angular, Vue, Svelte, and Astro, over a shared JS-expression engine.
- `crates/extract/src/sfc.rs`, `astro/mod.rs`, `glimmer.rs`, `mdx.rs`, and
  `graphql.rs`: component and embedded-language extraction.
- `crates/extract/src/sfc_blocks.rs`: the `<script>` and `<style>` block scan
  of Vue and Svelte files. Outside Svelte `{@html ...}` expressions, it gives
  the same blocks as the leftmost-first regexes in its module docs, in linear
  time. It skips a `<script>` or `<style>` opening inside a closed `{@html ...}`
  tag when that tag body parses as one expression without diagnostics. String
  literals such as JSON-LD scripts then do not hide component scripts or
  template expressions. A regex search costs quadratic time on a file with many
  unclosed attribute quotes. The tests in
  `crates/extract/src/tests/sfc_blocks.rs` compare the scan with those
  regexes on generated input.
- `crates/extract/src/astro/`: the blocks that Astro bundles.
  `blocks.rs` finds the blocks and the comments in one pass, so markup in a
  script string or in a comment is not a block. A block in a `<template>`,
  `<svg>` or `<noscript>` stays in the page and gives no import.
  - Astro bundles a `<script>` with no attribute, with only a `src`, or with
    `hoist` (before Astro 7). Astro 7 also bundles a script with only
    `type="module"`. An older version ships that script unchanged, so a script
    that imports from the site root (`/app.js`) gives no import.
  - Each script is a module of its own. `visitor/client_script.rs` gives the
    locals of its dynamic imports a name that no other block has. A static
    import of a script counts as a use of every member.
  - A `<style>` follows the rules of a Vue or Svelte style block. A style with
    `is:inline`, `set:html` or `set:text`, or in an expression, gives no import.
- `crates/extract/src/sfc_template/`: template-visible usage for supported
  component formats.
- `crates/extract/src/css.rs`, `css_imports.rs`, `css_metrics.rs`, `css_classes.rs`,
  `css_url.rs`, and `css_in_js/`: CSS, CSS-in-JS, token, and styling facts,
  and the packages that stylesheet `url()` values name.
- `crates/extract/src/source_map.rs`: source-map normalization and mapping.

Shared extraction result types live in `crates/types/src/extract.rs` and its
`extract_*.rs` child modules, which it re-exports.

## Invariants

- Keep extraction syntactic and tolerant of incomplete source.
- Preserve byte offsets and line numbers when lifting embedded code or styles.
- Return partial information and diagnostics when one input cannot be read or
  parsed. Do not abort unrelated files.
- The Oxc parser and the AST visitors recurse once per nesting level without a
  limit, and a stack overflow aborts the whole process. Run every parse of
  user source, and the walks over its AST, inside
  `fallow_extract::parse_bounded` (`crates/extract/src/nesting.rs`).
  The cargo-fallow source rule `parse-through-parse-bounded` in the root
  `Cargo.toml` lists each file with production parser calls, with the count,
  and fails on a new call or on a count below `max`. A file that wraps its own
  calls has `require = ["parse_bounded("]`.
  - `parse_bounded` first scans the bracket depth. A file past
    `MAX_NESTING_DEPTH` returns `None`. Extraction turns it into a failed
    parse (`parse_panicked`) with no facts, and the other callers skip it.
    Brackets in strings, comments and template text do not count, and a
    literal that does not end on its line is scanned again as code. A CSS,
    Sass or Less file is scanned with stylesheet rules: strings, escapes,
    `/* */` comments and unquoted `url()` only, because `//` in
    `url(//host/a.png)` is not a comment.
  - The same scan counts the `<` tokens that the TypeScript parser can try
    as nested type-argument lists: an open `<` with a later `<` behind a
    deeper `(` or `[`. Each such level makes the parser try the inner part
    again, so the parse time grows exponentially with the level. A grouping
    `(` before `{`, `[` or `(` adds one more level, because the parser also
    tries it as a parameter list, and a computed key or a default value in
    that pattern holds the inner part. A file past
    `MAX_TYPE_ARGUMENT_NESTING` returns `None` in the same way as a file
    past `MAX_NESTING_DEPTH`.
  - The parser also reads the bytes after a failed list again, and keeps the
    nodes of each failed attempt until the parse ends. A flat chain such as
    `a<a<a<...<a;` costs the square of its length. The scan adds each byte
    once for each `<` that is open there (`reread_budget`: 256 KiB plus 16
    per source byte). A `<` ends at `>`, at a closing bracket, and at a token
    that cannot follow a type in the list (`;`, `=`, `&&`, `||`, `??`, `?.`,
    a `?` or `:` outside a conditional type). `x << 1` opens no list.
  - Each script source is scanned twice: as code, and with JSX elements,
    whose text holds no strings, comments or brackets for the parser. A
    source is refused when either view passes a limit. A `/` after the `)`
    of an `if`, `while`, `for` or `with` header starts a regex, and a `#!`
    line at the start is a comment. A failed string or regex guess records
    the bytes that it read, so the scan stays linear on long lines.
  - A fragment that extraction parses on its own (a template expression, a
    component or Astro script block, Astro frontmatter, an MDX body) gets
    its own scan through `fragment_within_limits`. A refused fragment
    refuses the whole file. The prose of an HTML, MDX, Vue, Svelte or Astro
    file can hold many bare `<`, so the whole-file scan of such a host
    (`parse_bounded_for_file`) skips the reread budget, and each parsed
    fragment applies it.
  - The JSX view runs only when the code view saw a `<` where a JSX element
    can start. Up to that byte both views read the same.
  - It then runs the parse on a stack of
    `256 KiB + 1024 * source length + 4096 * bracket depth`
    (`crates/extract/src/stack.rs`). A need over 64 GiB (a source over 64 MB in
    a 64-bit release build) is refused like a too-deep file, so no file parses
    on too small a stack. Each nesting level uses at least one
    source byte. A shape without brackets (generics, JSX elements,
    `class extends`, ternaries, arrows, assignment, member and call chains)
    uses at most about 570 stack bytes per source byte in a release build. An
    unclosed `(` uses about 1900 per level, which the bracket term covers. So
    a parse cannot overflow. A debug build reserves 2048 per source byte,
    because its frames are larger.
  - The parse runs on the current thread when that thread has enough stack
    left. Analysis pool workers register their stack in the Rayon
    `start_handler` (`fallow_extract::register_thread_stack`). The CLI
    registers its main thread when it builds the global pool
    (`crates/cli/src/rayon_pool.rs`), from the soft `RLIMIT_STACK` on Unix
    and from `GetCurrentThreadStackLimits` on Windows. The LSP and MCP
    Tokio threads register in `on_thread_start`
    (`fallow_engine::thread_pool::register_thread_stack`). Any other thread counts as having
    no stack to spare, so its parse runs on a scoped thread
    of the needed size. When that thread cannot start, the parse runs on the
    current thread.
  - A parse of part of a file inside `parse_bounded` runs on the same stack
    and needs no second call. The CSS comment mask counts per thread, so
    `parse_source_to_module_with_flags` carries its count back from the
    sized thread.
  - A pool worker keeps a parse of a file up to about 15 KB on its own stack.
    A larger file parses on a scoped thread.
  - The worker waits for that thread and runs no pool jobs in the meantime. So
    code that reads the parse, such as a config plugin, must not start
    parallel work when `fallow_extract::holds_pool_worker` is true. When every
    worker waits, nothing is left to run the work, and the analysis stops.
    `config_workers.rs` checks this with one worker.
  - The fuzz build (`cfg(fuzzing)`) reserves 8 times the debug stack per byte
    and per bracket level, because AddressSanitizer pads every frame.
- Run every lightningcss parse of stylesheet source through
  `fallow_extract::parse_style_bounded`. Past the cap, CSS Modules class
  extraction falls back to the plain class scan, and CSS analytics and color
  parsing return `None`.
  - The same scan also counts nested color functions (`rgb(`, `hsl(`,
    `light-dark(` and the other names in `COLOR_FUNCTIONS` in
    `crates/extract/src/nesting.rs`). lightningcss parses the content of a
    color function again as a plain function when the color is not valid, so
    its parse time doubles at each nested level. Past
    `MAX_COLOR_FUNCTION_DEPTH`, the same fallback applies. A function name
    with a CSS escape counts as a color function.
  - The scan closes a stylesheet block only at its matching byte, so a `}`
    or `]` inside an open `(` does not lower the depth. A string that a
    newline ends is a bad string in CSS, so the scan ends it there and does
    not read its text as code. A hex escape such as `\a` takes one
    whitespace after it, so a newline there does not end the string.
  - Before the parse, `style_parse_is_safe` (`crates/extract/src/style_tokens.rs`)
    walks the tokens with cssparser, the tokenizer of lightningcss, so
    escapes, `url(` tokens and bad strings read as they do in the parse. The
    same fallback applies when the walk finds one of these:
    - Color functions that nest deeper than `MAX_COLOR_FUNCTION_DEPTH`.
    - Math functions (`calc(`, `min(`, `max(`, `clamp(`, `round(`, `abs(`
      and the other names in `MATH_FUNCTIONS`) that nest deeper than
      `MAX_MATH_FUNCTION_DEPTH`. Each nested level about doubles the parse
      time when the innermost value is not of the expected type. An `atan2(`
      costs about ten times per level, so it counts as `ATAN2_LEVELS`
      levels.
    - A math function that makes lightningcss panic. lightningcss panics
      when a math function where it expects a percentage (`opacity`,
      `font-stretch`, a color channel, a keyframe selector) does not reduce
      to one percentage, for example `max(4%, 5)`, `calc(4% + 5)`,
      `abs(4%)` or `max(4, nan)`. `math_function_panics` parses each math
      function that lightningcss can parse alone (the outermost one, and one
      directly inside a color function) as a percentage calculation. A
      number-only result such as the one of `calc(1 / 2)` panics only where
      lightningcss takes a bare percentage and no number: the properties in
      `PERCENTAGE_ONLY_PROPERTIES`, the channels of a legacy `rgb(` or
      `rgba(` (after a percentage channel, lightningcss reads the others as
      bare percentages), and any position outside a declaration value, such
      as a keyframe selector. The walk reads `name: value;`
      declarations in each rule block to know the property.
- The visitor skips the Angular `@Component` analysis in a Vue or Svelte
  script block (`ModuleInfoExtractor::sfc_script`). A `@Component` decorator
  there comes from a Vue class-component library.
- A walk that the visitor runs at each link of a member or call chain stops
  after `MAX_RECORDED_CHAIN_LINKS` links
  (`crates/extract/src/visitor/visit_impl_chain_names.rs`). Past the cap, the
  walk gives no name, so the visitor records no member access, no binding key
  and no projection for that link. Binding keys and member accesses use the
  same builders, so both sides stop at the same link. Without this cap, the
  time and the output for one chain grow with the square of its length. A new
  per-link walk must use the same cap. The taint source paths
  (`visit_impl_source_paths.rs`), the JSX tag receivers, the interface
  heritage names, and the dotted tags of the Astro and MDX text scans
  (`push_member_tag_accesses`) use it too.
- Build a dotted path in a loop and join it once (`join_member_path`). A
  recursive `format!` copies the whole path at each link, so one path of N
  links costs O(N^2) bytes. Unwrap a run of wrappers (`await`, parentheses,
  TS assertions) before a scan, not at each layer.
- A function with more than `MAX_HASHED_FUNCTION_HEIGHT` (64) levels of nested
  functions below it gets no `source_hash`
  (`crates/extract/src/function_hash.rs`). Each function hashes its whole
  span, so without the cap a chain of nested arrows hashes a quadratic number
  of bytes. The complexity walk and the inventory apply the same rule, so the
  hashes that join them stay the same. The deepest real function measured has
  10 levels below it. The inventory computes columns with separate cursors for
  span starts and span ends, so nested functions on one line stay linear.
- A fluent chain gives one fact, at its outermost call, with each step name
  once in first-call order. The walk marks the inner calls, so they do not walk
  again. The consumer credits each step up to and including the first step
  that does not return `this`. A fact for each call would hold the steps before
  it, which is quadratic in the chain length. A cap would drop the credit for
  the steps past it.
- `crates/extract/src/tests/linear_cost.rs` extracts each chain shape at 1000
  and 4000 links and checks that the work grows by at most 5 times. Linear
  work grows by 4 times and quadratic work by 16 times. The test reads two
  meters from `crates/extract/src/cost.rs`: the bytes that the test allocator
  gives to the thread, and the calls to `cost::walk_step`. A loop that walks a
  chain, or that scans a list that grows with a chain, must call
  `cost::walk_step` once for each step. A walk that does not allocate and does
  not call it is not visible to the test. Add a shape for each new chain
  context.
- Bind framework heuristics to imported symbols or other provenance. A local
  function with the same name must not activate library-specific behavior.
- Avoid filesystem and graph policy inside AST visitors.
- Change the cache version in `crates/extract/src/cache/types.rs` whenever a
  cached fact or its meaning changes. Do not document the current numeric value
  as a durable contract.
- Keep cache serialization deterministic and backwards failure safe.
- A concise arrow body (`() => expr`) is an `ArrowFunctionBody` expression
  since Oxc 0.151. Helpers that read function and arrow bodies take
  `BodyRef` (`crates/extract/src/function_body.rs`), so a concise body keeps
  the shape of the old single-statement body. The duplication token visitor
  keeps the old tokens for concise bodies, `import.meta`, `new.target` and
  qualified interface heritage names.
- String literal values, `static_property_name()` and
  `PropertyKey::static_name()` are `JSStr` (WTF-8) since Oxc 0.155. `JSStr`
  has no `Display`. Convert it with `fallow_extract::JsText::text()`
  (`crates/extract/src/js_text.rs`) at the point of use. A well-formed value
  stays borrowed, and a lone surrogate is written as `\uXXXX`.
- `visit_formal_parameter` also visits the parameters of type-only
  signatures: function types, overloads, `declare function`, and interface
  or abstract methods. Code in these signatures never runs. A parameter hook
  that credits a member read must run from `visit_function` when the function
  has a body, or from `visit_arrow_function_expression`.
- `SemanticBuilder` builds `AstNodes` only with `with_build_nodes(true)`.
  Set it on each pass that reads `semantic.nodes()`.
- `typeof import("./a")` without a qualifier gives the type of the whole
  module. The visitor records a side-effect import, and the semantic pass
  `import_type_uses` then replaces that record. A literal key
  (`["v3"]`) and the reads of a variable of that type give one named import
  each. Each other form gives a namespace import and a default import, so it
  credits each export. Two forms keep the side-effect import: a type in a
  `declare module` block or with a literal key in a `declare global` block,
  because tools generate these for each module, and the original module that a
  mock factory only spreads.
- JSDoc `typeof import("./a")` without a member qualifier in `jsdoc_imports.rs`
  credits literal bracket keys (`(typeof import("./a"))["v3"]`) as named
  imports, and credits every other form with a type-only namespace import and
  a default import.
- A `TSExternalModuleDeclaration` body (`declare module '<specifier>'`, a
  module augmentation or ambient module declaration) contributes no file-level export surface. Its
  body is still walked for `typeof import()` and type-space references, and a
  named re-export inside it becomes one type-space import per specifier so the
  target keeps its export credit. A star re-export inside it (`export *` or
  `export * as ns`) becomes one type-space namespace import with an empty
  local name and never a file-level star re-export; the graph credits the
  target's full ES star surface for that shape (see
  `docs/reference/detection-internals.md`). The `export * as ns` form adds one
  type-space default import because `ns.default` reaches the target's default
  export. `export type *` and `export type * as ns` record the same shape with
  the import's type-only-star flag set, so the graph credits the same star
  surface in the type namespace alone. Because ambient bodies are erased at
  runtime, a re-export from a bare specifier inside one counts as type-only
  package usage. Exported namespaces and `declare global` keep their existing
  behavior.
- A namespace declared without the `export` keyword (`namespace Foo {}`,
  `declare namespace Foo {}`, legacy `module Foo {}`, dotted
  `namespace A.B.C {}`, and namespaces nested in those or in `declare global`)
  is a local binding. Its inner `export` declarations are members of that
  binding, not file-level exports, and are attached to no owner because a
  local namespace cannot merge with an exported one. The body is still walked
  so imports referenced inside it keep their credit. `export namespace Foo`
  keeps recording one export with the inner declarations as members.
- An `export namespace Foo` (or `module Foo`, or dotted `A.B.C`) export is
  type-only when TypeScript emits no JavaScript for it.
  `namespace_is_instantiated` in `crates/extract/src/visitor/declarations.rs`
  applies the TypeScript rule: interfaces, type aliases, `declare`
  declarations, `import type` aliases, empty bodies and nested non-instantiated
  namespaces emit nothing. Any other statement, exported or not, makes it a
  value. A `const enum` and a non-type import alias count as values, which
  keeps the rule conservative. When such a namespace merges with a value
  export of the same name in the file, its entry stays a value, because a
  value import of the merged name must credit it. `is_type_only` is cached in
  the extraction cache and in the persisted graph. Because the graph cache key
  includes `CACHE_VERSION`, a change to this rule bumps only `CACHE_VERSION`.
- A template pipeline that records member accesses for an import binding must
  make narrowing safe structurally, not shape by shape. Namespace-import
  narrowing (and CSS module, enum, and class member crediting) trusts the
  stream: one recorded access from a non-entry consumer narrows the target to
  the accessed members, so any mention the pipeline did not classify would
  turn a used sibling into an `unused-export` finding. Astro and MDX apply a
  completeness guard (`record_unexplained_mentions` in
  `crates/extract/src/template_expression_scan.rs`): every structured pass
  reports the byte spans it classified (Astro: component tag roots outside the
  masked `<script>` / `<style>` / comment ranges, and `{ ... }` regions the
  parser accepted; MDX: prose lines outside fenced code and inline code
  spans), and every identifier-boundary mention of an import binding outside
  those spans (a `define:vars` or `set:html` directive on a masked tag, an
  HTML comment, an attribute string, text content, a rejected region, a code
  sample, a template literal mistaken for a code span) records a whole-object
  use, which keeps the graph on mark-all for entry-point and non-entry
  consumers alike. The script side the visitor parsed (Astro frontmatter, MDX
  `import` / `export` lines) is guarded too
  (`record_unexplained_script_mentions`), because the text scan cannot see
  what the parser resolved: for the bindings the graph narrows exports for
  (namespace imports and CSS module default imports) a mention outside the
  import declaration is explained only by a static dotted access whose
  `(root, member)` pair the visitor recorded or by a JSX tag root, so
  `NS['Moon']` and `NS?.Moon`, which the visitor resolves exactly, record a
  whole-object use there. On the CSS-module side the guard is also what
  covers `const N = styles`, `pick(styles)`, `[styles]`, and
  `{ all: styles }`. Class and enum bindings
  are not script-guarded (a type annotation or `new` expression names them
  bare in ordinary code), so their member crediting stays at visitor parity
  with `.tsx` on the script side while the markup guard covers them. Narrowing
  applies only when every mention of the binding in the whole file was
  structurally understood; otherwise every export is credited, which for the
  dead-code crediting consumers degrades to over-credit. Member accesses also
  feed the security secret-source index, so MDX prose records a dotted chain
  only when its root is an import local of the file: prose never creates
  member accesses on foreign roots such as `process.env`.
- A computed member access credits the members that its key can name
  (`visit_impl_computed_keys.rs`, issue #4799). A key names members when it
  is a string literal, a conditional of string literals, or an identifier
  whose parameter or variable is typed as a union of string literals. The
  receiver is an identifier or a static member chain such as `this.view`. A
  key of another type can name any member, so the receiver is a whole-object
  use. The visitor does not resolve scopes, so a typed key narrows only when
  no other binding of its name can be the one that the key reads: a
  parameter must be the only declaration of its name in its function, and a
  variable must be the only declaration of its name in the file. A pass over
  the program counts every binding identifier before the main walk. A
  `catch` parameter, a hoisted `var`, a later `const`, an import or a
  function name with the same name then keeps the whole-object use. A `const`
  with a string literal value and no type annotation is no key binding.
- A reference to an `import * as NS` local that the visitor cannot resolve to
  one member is a whole-object use, so the graph credits every export of the
  target instead of narrowing to the dotted accesses
  (`record_bare_namespace_reference` in
  `crates/extract/src/visitor/visit_impl_namespace_references.rs`).
  The resolved positions are the
  exclusions: the object of a static access or of a computed access whose key
  names members (see the computed member access rule), the root of a
  JSX member tag, the left side of a dotted type name, a destructure
  initializer, a re-export specifier local (which the graph credits through
  its own rule), and a placement in an object literal bound to a local, whose
  `api.NS.member` path the object-binding resolver follows. A test spy call
  with a static member name (`vi.spyOn(NS, 'm')`, `jest.spyOn`, a
  test-framework or global `spyOn`, the `mock.method` of `node:test`) is also
  an exclusion and records `NS.m` (`visit_impl_spy_calls.rs`). The spy API
  names are pre-registered from the program's statement list, so a top-level
  binding of the same name removes the global meaning. A bare reference
  to that local hands the namespace on in turn. The locals are pre-registered
  from the program's statement list, because an import declaration is legal
  after the code that reads it. Namespace objects bound by `require` or a
  dynamic import keep the older allow-list.
- The visitor keeps a bare reference to a namespace import local as a
  candidate with its span (`record_namespace_whole_object_use` in
  `crates/extract/src/visitor/semantic_calls.rs`). The semantic pass keeps
  only the candidates that resolve to a root-scope binding, which is the
  import binding. The other candidates resolve to a local with the name of
  the import, for example a `catch` parameter, a binding in a static block,
  or the name of a named function or class expression. A use of that local
  is not a use of the import (issue #5064). A nested namespace binding with
  the same name in scope at the reference, such as `const NS =
  require('./x')` in a function, keeps the credit. An extractor that no
  semantic pass resolves, such as a template-expression pass, records every
  candidate.
- The MDX line scan hands the statement lines of the whole file to the parser
  as one program, and a rejected program is an empty program, so one
  misclassified line would drop every import of the file. A line opens a
  statement only when it carries a shape a real statement has: a source
  clause, a brace specifier list, a star specifier, a string-literal
  side-effect import, or, after `export`, a brace list, a star, or a
  declaration keyword. Prose that merely opens with the word "import" or
  "export" stays prose. The shape list is a fast path, not the definition of
  the language: a line that opens with the keyword and matches nothing in it
  is handed to the parser on its own, and a line that parses is a statement
  whatever its shape, which keeps heads the list does not enumerate
  (`import /* c */ './x'`, a spaced dynamic `import ('./x')`) out of prose. A
  sentence cannot slip through that probe, because a sentence does not parse.
  Classification is backed by a parse fallback in the other direction: the
  scan keeps statement blocks (an opening line plus the continuation lines a
  multi-line specifier list collected), and when the parser rejects the body,
  every block it also rejects on its own is demoted to prose and the rest is
  re-parsed, so a rejected line costs only itself. Demoted lines feed the
  prose scan like any other body line, so the completeness guard above still
  sees their mentions. A source clause is a `from` bounded by whitespace on
  the left and followed by its specifier quote on the right, immediately or
  after whitespace, so every whitespace form JavaScript accepts (`from\t'./x'`,
  a no-break space, a multi-space run) names a source, while a `from` inside a
  word or inside a string does not, and a multi-line block is never ended one
  line early by prose in an object literal.
- The parse fallback covers the dead-code path only. The duplication tokenizer
  reads MDX through `extract_mdx_statements`, which returns the classified
  statement body without a retry, so a line the classifier accepts and the
  parser then rejects still costs that MDX file its whole token stream there.
  Duplication findings inside such a file are missing rather than wrong, and
  the classifier is what keeps the common prose sentence out of that path.
- Complexity extraction opens a root frame per program, so decision points
  outside every function are counted instead of dropped by the
  `stack.last_mut()` guard every counter writer uses. The frame is emitted as a
  synthetic `<module>` unit only when it actually branched, anchored at its
  first contributing construct and sized from its first to its last
  contribution, with `source_hash: None`. A file with no module-scope decision
  point produces no unit, so its numbers are unchanged. The unit is
  aggregate-only downstream: vital signs, file-score totals, and branching
  conservation count it, while findings, large functions, CRAP, the component
  rollup, the runtime-coverage static payload, and the editor code lens all
  exclude it.
- Split facts: the complexity walk also drives `SplitRecorder`
  (`crates/extract/src/split_facts.rs`). It attaches a `FunctionSplitFacts` to
  each function that has a unique name of its own in the file: the cognitive
  total with single-use helpers and inline callbacks read inline, the call
  site count, the writes to an argument or an outer binding, a status code
  return, and the same-file callees. The recorder stores spans during the walk
  and resolves the names one time per file, with no allocation per function.
  Names are matched as text without scope analysis. A second reference to a
  helper name stops the inline read. A call `name()` counts only for a
  function declaration or binding, and a call `this.name()` or `object.name()`
  only for a class member or an object property. A helper on a call cycle is
  not read inline, so the inline reads form a forest and the resolution is
  linear in the functions, calls and references of the file. Only `fallow audit` reads the facts. The measured
  cost on public TypeScript projects is inside the noise of the extraction
  time, and about 10 to 15 bytes of parse cache per function with facts.

A callback returning a dynamic import reads only `default` when its callee has a
proven component-loader contract: React `lazy`, Vue `defineAsyncComponent`, or
Next.js `next/dynamic`. Runtime import bindings are registered before the walk,
and lexical shadowing removes that meaning. Exported namespaces abstain while
namespace-local import provenance is unavailable. Only the first loader argument
uses this contract. Unknown wrappers, including configurable module resolvers such as
`@loadable/component`, retain whole-module credit through the escaping-value or
local-loader fallback. Ordinary awaited loader calls still credit their accessed
members; discarded imports and unread promise bindings credit no export. Changes
to these cached import facts invalidate both extraction and graph caches.

`FunctionContractFacts` (`crates/extract/src/function_contracts.rs`) is the
call evidence of plain functions. The semantic pass records:

- one contract for each function that a module-scope binding holds, with its
  parameter facts and an `incomplete` reason when a use can be invisible;
- one call record for each direct call whose callee is an admitted import
  binding (`admitted_import_symbol`) or one of these local functions;
- one escape for each other read of a local function, including a JSX
  element name and a tagged template callee;
- one `TypeQuery` for each `typeof` type and each import alias of a function.
  `is_alias` marks an alias, whose calls the facts do not hold.

Calls through bindings that are not admitted, and calls to globals, are not
stored. Calls of a package import are stored, because extraction cannot tell a
package from a workspace package or a path alias before resolution. The sites
are grouped per callee, so the target and the member path are stored once. A
call whose arguments are all `Unknown` stores no argument facts, only
`arg_count`, and a string literal longer than `MAX_LITERAL_STRING_BYTES` is
`Unknown`. The facts follow `import_binding_references`
through the span remap and `merge_into`, so a call target index stays valid
after the script blocks of a host file merge. A Vue, Svelte, Astro, Glimmer or
MDX file sets `template_callers`, and so does an HTML page with an inline
script body that is not data (JSON, an import map or a template), because the script facts do not see the
calls of its template, of an inline script, or of another script block. The
graph cache does not store these facts, so a change to them changes only
`CACHE_VERSION`.

`constant-parameter`, `unused-return-key` and `unused-argument-key` use the same call facts.
The rules default to `off`. A file override can enable each rule.
The extractor records each static key of a single returned object literal.
It tracks reads through `this` separately from caller reads.
For each callee, one unsupported use invalidates the caller reads for the entire group.
A spread of the result into an object literal is a supported use when the reads of the new object are visible.

### Frozen object members

`crates/extract/src/frozen_objects.rs` attaches `MemberKind::FrozenObjectMember` entries during the semantic pass for exported module-level `const` bindings initialized from an unshadowed `Object.freeze({ ... })` literal (allowing parentheses and `as const`). It skips declaration files, single-file component script blocks, default exports, bindings with multiple export names, typed or JSDoc `@type` declarations, non-const type assertions or `satisfies`, spreads, computed or duplicate or non-identifier keys, protocol keys (`__proto__`, `then`, `toJSON`, `toString`, `valueOf`), accessors, methods, and values that reference `this` or `super`.

`crates/extract/src/namespace_member_uses.rs` includes `FrozenObjectMember` exports in same-file escape tracking and records `(opaque)` markers for direct member calls, tagged templates, member writes/deletes/updates, and non-const type assertions or typed aliases, plus `(type-query)` markers for unqualified `typeof import("./...")`.
A `const` copy adds its reads to the group at extraction.
A copy that a module-scope function returns becomes a `ReturnKeyForward`, because other modules can call that function.
`SpreadLiteral::reaches` decides for both forms if a read of the copy can read the original key.
The loader analysis keeps its own rules for result uses.

`ParamFact.object_reads` holds the reads of an object parameter for `unused-argument-key`.
For a parameter with a type that only this parameter uses, it lists the declared keys that the function never reads.
For a parameter without a type, it lists the keys that the function reads.
It is `None` when a use of the parameter or its type can need a key that the extractor cannot see.
`KeyArg.span_start` is `None` when a type assertion or `satisfies` covers the object argument.

Other consumers can request call facts without these rules.
When `ResolvedConfig::reads_call_facts` is `false`:

- the parse drops the facts from each module, and a cache hit does not decode
  them;
- `CacheStore::record_module` stores no facts. `CachedModule.call_facts` is
  `None`, and the entry records in this way that the facts are absent.

`CachedModule.call_facts` holds the facts as a separate bitcode blob. A run
that reads no facts copies the blob of an entry that a reader wrote, and does
not decode it. A run that reads the facts treats an entry with `None`, or
with a blob that does not decode, as a miss (`cached_hit_to_module`), and
`record_module` then adds the facts. A rewrite of an entry keeps the
complexity and the call facts that an earlier run stored and the current run
did not extract. The warm parse store of a long-lived process records which
parses have the facts, as it does for complexity.

A contract also holds these facts:

- `is_async` is `true` for an `async` function declaration, function
  expression or arrow function.
- `ParamFact.written` is `true` when the module writes the parameter binding:
  in the body, in a default value, or in a nested function or arrow. For an
  object or array pattern, a write of any binding of the pattern counts. A
  `var` or function declaration in the body that redeclares the parameter
  also counts, because it can replace the value without a write reference.
  A written parameter can hold a value that no caller passes.

An argument fact is `Literal`, `Param`, `Binding`, `Object` or `Unknown`. `Param(i)` exists only
for a self-call: a call of a local function inside the body or a default
value of that same function, at any depth, for example in an arrow callback.
The argument must be the identifier of the formal identifier parameter at
index `i` of that function, and the parameter must have `written == false`.
A rest parameter never gets `Param`, because `f(r)` passes `[r]`.
TypeScript wrappers such as `as`, `<T>x`, `satisfies` and `!` do not change
the fact. A call of a different function that passes a parameter stores
`Unknown`. `args` never holds a spread argument, because the list stops
before the first spread. `-0` and `0` are different `Number` facts, because
`Object.is` and `1 / x` tell them apart.

Two more argument facts carry a value with a known identity:

- `Binding` names an immutable binding. For a local root, the extractor
  checks that the identifier resolves to a module-scope `const` with a
  literal initializer (`Mode.Grid` for an enum, with a declared member). For
  an admitted import root, it stores the import index and the static path:
  one segment at most for a named or default import, one or two for a
  namespace import. The analysis checks the origin. `literal_consts` lists
  the exported literal constants of a module for that check.
- `Object` is an object literal with no spread, no computed key, no numeric
  key and no `__proto__` key, with at most `MAX_OBJECT_KEYS` keys. Each other
  object literal is `Unknown`, because a dropped key would look absent. A key
  value is `Literal`, `Binding`, `PassThrough` or `Unknown`; a method, a
  getter and a setter are `Unknown`. A getter that names `this` or `super`
  makes the whole object `Unknown`, because a read of its key can set another
  key. `PassThrough` exists only for a
  self-call, when the value is the unchanged binding of the same key of the
  object-pattern parameter at the same position.

`ParamFact.keys` holds the static keys of an object-pattern parameter whose
value is a plain binding. A computed or numeric key, a nested pattern and a
key of `Object.prototype` (`PROTOTYPE_KEYS`) are not recorded. A pattern with
a default other than `{}` records no key, because that default can set a key
that no caller passes. Each key has its own `written` and `condition_reads`.

For a named parameter that the module never writes, `ParamFact.keys` holds
the keys that the module reads as static properties: `options.tint`,
`options?.tint` or `options["tint"]`. `function_contracts_member_keys.rs`
records them only when each use of the parameter is such a read. Each of
these uses gives no key for the parameter:

- the object as a value: an argument, a return, an alias, a spread, a
  destructuring, `in`, `for...in` or a truth test;
- a computed key, or a key in `PROTOTYPE_KEYS`;
- a write or a `delete` of a property;
- a call of a property, because the called function gets the object as `this`;
- a default other than `{}`.

The key span is the property name in the first read. `binding` equals `key`,
and `has_default` and `written` are `false`.

The SFC merge moves each `BindingRoot::Import` index past the imports of the
earlier blocks, and the span remap moves the key spans.

A read of `arguments` opens the contract also when a decorator, a parameter
decorator of a method, an `extends` clause or a computed key of a class inside
the function reads it, because
these parts run in the scope of the function. Methods and field initializers
bind their own `arguments`.

Read an argument with `CallSite::arg_at`, not by an index into `args`. It
gives one of three outcomes for a parameter position:

- `ArgAt::Fact` for a known fact, never `Unknown`;
- `ArgAt::Unknown` from the first spread on, past the kept facts, or for a
  stored `Unknown`;
- `ArgAt::Omitted` at or past `arg_count`.

A consumer of these facts reads them together with other facts:

- For a named or default import of a function, a non-empty `member_path`,
  for example `call`, `apply` or `bind`, is not a plain call of the function.
  The consumer treats the function as open for that site. For a namespace
  import, the first segment of `member_path` is the export name.
- A use of an import binding that is not a direct call is an
  `ImportBindingReference`, not a `FunctionCall`.
- `export { f }` and `export default f` are exports, not escapes, so the
  consumer reads `exports` for them.
- Calls through `require`, `import()` and CommonJS bindings are not admitted
  and are not stored, so the consumer abstains for those modules.
- `direct_eval` is `true` when the module calls `eval` directly at any depth.
  A direct `eval` can call each binding in scope, so the consumer treats each
  contract of the module, and each import that the module calls, as open.
- A file with no imports, no exports and no CommonJS exports can be a classic
  script. Its top-level functions are globals, which another script or an
  inline handler can call. The collector records facts for such a file, so
  the consumer abstains for its contracts.
- A Vue `<script src="./x.ts">` adds a side-effect import of `x.ts` to the
  host file. `x.ts` parses as a plain module without `template_callers`. The
  template reaches its bindings only through component options, which are
  escapes, but the consumer treats a module that a template host imports for
  side effects as a template host too.
- A write to `exports.X` or `module.exports` is a CommonJS export only when
  `exports` or `module` names the CommonJS object. The semantic pass
  (`crates/extract/src/parse_cjs_roots.rs`) lists each reference that
  resolves to a local binding of that name, for example `const exports = {}`
  or `catch (module)`. The extractor then walks the file again and skips
  those references. Only a file with CommonJS facts and such a binding pays
  for the second walk. These bindings still name the CommonJS object: a
  parameter (a UMD factory), a module-scope `var` (the binding of the
  CommonJS wrapper), and an ambient declaration.


### Unread members of a React props type

`crates/extract/src/visitor/react_declared_props.rs` fills
`ReactFacts.react_unread_declared_props`. The walk captures each component
with a typed props parameter. The type is an inline object type, or a bare
name that resolves to a same-file object type without a parent and without
type parameters. The parameter annotation gives the type, or else the second
type argument of `forwardRef`.

After the walk, the pass groups the components by props type and collects the
members that no component of the group reads. It walks the program a second
time only when such a member exists. The second walk matches names as text and
checks these conditions for the group:

- The file binds each component name and the type name one time.
- Each use of the type name gives a component of the group its props. An
  exported type fails this condition.
- Each use of a component is a JSX element name, an export, or an assignment
  to `displayName`. `memo` and `forwardRef` calls can wrap the component in a
  default export and in a module-scope binding. The pass then checks each use
  of that binding in the same way. A higher-order component, a slot or
  `typeof` can fix the shape of the props, so it fails.
- No `memo` call around a component has a comparator, at any depth.
- No component reads `arguments`.

A group that fails a condition reports nothing. A rest parameter, a rest
element, a computed key and any use of the whole props object also stop the
report, because they can read any prop. The pass never records `key`, `ref`,
or a member that only selects an arm of a union (`never`, `undefined`, `null`,
`void`, or an optional boolean literal). A `_props` parameter without a reference exists for
a shared signature, so its component is not named in a finding. A finding names
the first other component of the group in source order. Each record also lists
all components of the group, because one entry-exposed component makes the
analyzer skip the record.

### Optional scans: feature flags, component contracts, test signals, checked creates and security facts

Five more scans run only for a reader. `ParseNeeds` names each optional fact
(complexity, call facts, feature flags, component contracts, test signals,
checked creates, security facts), and the engine
builds it from the config in `session_parse::parse_needs`:

| Fact | Module fields | Reader | Config predicate |
|---|---|---|---|
| Feature flags | `flag_uses`, `flag_registry_facts` | `fallow flags`, the flags API and MCP tool, `viz --format html` | `reads_feature_flags`, set by `feature_flags_requested` |
| Component contracts | `component_contracts` | `absent-component-prop`, `absent-component-slot` and `absent-component-listener` (off by default) | `reads_component_contracts`, one of the rules globally or in an override |
| Test signals | `test_signals` | `low-signal-test` | `reads_test_signals`, the rule globally or in an override, outside production mode |
| Checked creates | `checked_creates` | `missing-unique-constraint` | `reads_checked_creates`, the rule globally or in an override |
| Security facts | `security_sinks`, `security_sinks_skipped`, `security_unresolved_callee_sites`, `inert_function_exports`, `tainted_bindings`, `sanitized_sink_args`, `security_control_sites` | `fallow security`, `viz --format html`, the side-effect check of `fallow mutation` | `reads_security_facts`, a security rule globally or in an override, or `security_facts_requested` |

A surface that reports feature flags sets `feature_flags_requested` before
the session parses. The engine flag entry points assert this in debug
builds. When a fact is off, the parse skips its scan: the flag walk of the
program and of the JSX retry, the semantic contract collection of each
script host, and the template contract scans of Vue, Svelte and Glimmer.
`parse_source_without_bom` clears `component_contracts`, because the HTML
host collects its template contracts outside the gate.

The test signal scan (`test_signals/`) classifies each test of the primary
program. It runs only when the semantic scoping has an unresolved reference or
a symbol with a test root name, such as `it` or `describe`. It stores every
category, because the analyzer applies the category options of the rule. A
`smoke` signal names the category that covers it in `covered_by`, and the
analyzer hides the signal when that category is on.

When the security facts are off, the primary walk, the JSX retry, the Vue and
Svelte script blocks, the Astro frontmatter and MDX set
`ModuleInfoExtractor::skip_security`. The walk then captures no sink sites,
taint bindings, sanitizer arguments or control sites, and it skips the inert
callee pass. Template expressions and HTML inline scripts still capture sinks,
so `parse_source_without_bom` clears every security field. The mutation plan
reads the sink sites, so its session sets `security_facts_requested` and the
plan asserts this in debug builds.

A sink site records a non-literal argument only when the argument can carry
caller input. `push_security_sink_arg` treats these arguments as fixed:

- a static value from `static_sink_value`. An identifier resolves through an
  enclosing `if (name === <static>)` guard, then the innermost function or
  block `const`, then a module-scope `const`;
- a value from `fixed_value_trust`, built only from literals, constants,
  literal-only conditionals and the trusted path bases of
  `visit_impl_trusted_paths.rs`.

`ConstantBindings` in `visit_impl_constant_bindings.rs` keeps one frame for
each frame of `nested_declaration_stack`, so an inner declaration of the
same name hides an outer constant. A catch parameter of the same name also
hides it. An equality guard applies only in the consequent and only at the
same function depth. The visitor has no symbol identity, so a write to a name
anywhere in the file, or a `var` declaration of it, disables both rules for
that name. A closure or a hoisted `var` can change a binding outside the code
that reads it.

`CachedModule.flags_extracted`, `CachedModule.component_contracts_extracted`
and `CachedModule.security_extracted` record whether the writer ran each scan. `cached_hit_to_module` refuses an
entry that lacks a fact of the run, and `record_module` keeps the facts that
an earlier run stored and the current run did not extract. The warm parse
store compares the full `ParseNeeds` with `ParseNeeds::covers`.

## Embedded-source and import regression boundaries

Asset references in HTML, JSX and HTML tagged templates must come from literal
markup with the required element or tag context. Remote URLs, unrelated
components and unproven interpolated paths must not invent local graph edges.
Keep comment and source-offset handling aligned across `html.rs`, the visitor
and SFC extraction. CSS masking replaces excluded regions with equal-length
whitespace; selector spans must still index the original source. Cascade-layer
and import preludes are not class selectors, while real scope selectors remain
visible.

Vue setup bindings and Svelte instance-script bindings have different template
visibility from ordinary Vue scripts and Svelte module scripts. External script
and style references remain graph edges. SFC style imports carry their style
context into resolution so a stylesheet cannot resolve to a same-named
component through the JavaScript extension order. Preserve template-local
bindings, whole-object credit and framework metadata when changing scanners.

A markup snippet (a Vue or Svelte template expression, an Astro template
region) and an inline HTML script give their host the same facts as the same
code in a script block. The rules are:

- The script pass of a component builds a `ScriptBindingContext` with the
  bindings that markup can call or read: the Svelte `createEventDispatcher()`
  bindings, the Vue `defineEmits()` return binding with `$emit`, and the
  script constants with a literal value, which a security sink argument
  reads as a literal. All snippets of a component share this context by
  reference, so no snippet copies it. A template local of the same name
  shadows a binding of the context. The context has no import
  declarations, so a sink callee that only an import names (for example
  `exec` from `child_process`) is not a sink in markup.
- A snippet that does not parse and names a dispatch or emit binding makes
  the component abstain, as a call with no literal event name does.
- The template scan reads only HTML tags. A Vue component whose root
  `<template>` has another `lang` (`lang="pug"`) abstains from emit findings.
  `sfc_template/non_html_text.rs` then reads the words of the template. It
  credits a binding that the text names, also in kebab case, and only the
  member for `binding.member`. A template with `include`, `extends` or `src`
  loads other text, so each binding counts as used.
- Each snippet extractor merges into the component module through
  `ModuleInfoExtractor::merge_into`, the merge of the script blocks. Each
  span of a snippet moves to the start of its markup tag or region.
- `ModuleInfoExtractor::clear_script_only_facts` is the one list of the facts
  that do not go to the host. A new fact goes to the host by default.
- `crates/extract/src/tests/markup_parity.rs` extracts a set of expression
  shapes once in a script function and once in markup, for each host, and
  asserts equal facts. Its field list names each `ModuleInfo` field, so a new
  field must be sorted into a compared or an ignored group.
- The Svelte `on:<name>` listener scan stays a tag scan, because the event
  name is an attribute name, not an expression.

Import facts also come from JSDoc type references, import-then-export syntax,
namespace destructuring and proven Node child-process entry calls. These paths
must retain import provenance, type/value meaning and lexical binding identity.
Do not replace their source tests with tests of a parallel scanner. Angular
metadata and injection-token/interface bridging must stay provenance-gated;
unknown framework behavior must not invent member-use evidence.

A per-file `@jsxImportSource <source>` pragma is an import fact too. With the
automatic JSX runtime, the compiler imports `jsx`, `jsxs` and `Fragment` from
`<source>/jsx-runtime`, so the visitor records these three named imports with
no local binding. The visitor records them only when the file has a JSX
element or fragment, as the compiler does. Only comments before the first
statement hold the pragma, as in TypeScript, so a `@jsxImportSource` line in a
later doc comment adds no edge. Inside those comments, the Oxc rules apply: the
last value wins, and `@jsxRuntime classic` cancels the pragma.
The dev runtime (`<source>/jsx-dev-runtime`) is not recorded, because a build
can omit it and a missing relative dev runtime would be a false unresolved
import. The tsconfig `jsxImportSource` option only credits the package as a
referenced dependency.

A `/// <reference types="pkg" />` directive is an import fact too. TypeScript
loads the type declarations of `pkg` for the file, so the visitor records a
type-only side-effect import of `pkg`. The dependency checks then apply the
`import type` rules: the import uses the package, and in production mode a
production dependency that only such imports use is a type-only dependency.
TypeScript reads a triple-slash directive only in the comments before the
first statement or directive prologue, so a directive after code records
nothing. A `types` value that starts with `.` or `/` names a file and records
nothing. `types="node"` records nothing: it resolves to `@types/node`, which
the dependency checks always credit, and an import of `node` would only add a
false unlisted dependency. A `path` directive is a separate fact
(`triple_slash_reference_paths`) that keeps a declaration file reachable.

A Vitest config can set the source for a group of files with
`oxc.jsx.importSource` (or the older `esbuild.jsxImportSource`). Vitest runs
the transform in dev mode, so such a file imports `jsxDEV` and `Fragment`
from `<source>/jsx-dev-runtime`. Extraction stays config-blind: the visitor
sets `jsx_runtime_from_config` on a file with JSX and with no
`@jsxImportSource` or `@jsxRuntime classic` pragma. The Vitest plugin reads
the source, the `test.include` globs and the `test.exclude` globs of each test
project into a `JsxImportSourceRule`.

The plugin follows the Vitest 5 project model:

- Without `test.projects`, the config is the only test project. With
  `test.projects`, the root config gives no rule, because it is then not a
  test project.
- An inline project merges the declaring config unless `extends` is `false`.
  Vitest 4 merged it only with `extends: true`. The plugin reads the Vitest
  major from `node_modules/vitest/package.json`, else from the declared
  `vitest` range, in the directories from the config up to the root. On a
  major below 5, a project without `extends` merges nothing. When no major is
  known, or a range has no upper major (`>=4`, `latest`), the plugin follows
  Vitest 5.
- `extends: '<path>'` merges the named config file instead. The plugin reads
  that file one level deep and credits it as used. A path to the declaring
  config is the same as `extends: true`.
- A merge concatenates `include` and `exclude`, with the base values first,
  as Vite `mergeConfig` does. Other values of the project replace the base
  values.
- A project without `include` uses the Vitest default include. A project
  without `exclude` uses the Vitest default exclude
  (`**/node_modules/**`, `**/.git/**`). A config `exclude` replaces the
  default.
- A negated `include` entry is an exclude. Vitest ignores a negated `exclude`
  entry, so the plugin ignores it too. An exclude pattern that names a
  directory also excludes the files in it.
- The globs are relative to `test.dir`, else to `test.root` or the Vite
  `root`, else to the config directory. The plugin stores them relative to the
  config directory. A project directory outside the config directory gives no
  rule.
- A `test.projects` string that names a config file with a name such as
  `vitest.e2e.config.ts` is read for its rules, which match relative to the
  directory of that file. The config patterns already find a file with a
  standard name. A glob entry is expanded on disk, without `node_modules`.
  A glob that starts with `**` is not followed, because it walks the whole
  tree on each run.
  A glob with a brace group is not followed, because the glob matcher has no
  brace support.
- Vitest does not load a `vite.config.*` when a `vitest.config.*` is in the
  same directory. Such a vite config gives no rule, unless the vitest config
  imports it, for example to pass it to `mergeConfig`.

The classic runtime, `jsx: 'preserve'` and `oxc: false` give no rule. A
package source gives no rule and only credits the package. A synthetic edge
from test files alone would make a runtime dependency of the app look
test-only.

A project that sets no import source uses the `react` runtime, because Vite
uses `react` by default. The plugin records this as a credit rule in
`jsx_package_credits`, not as an edge rule. The analysis credits `react` as used
only when a flagged module matches the rule, so a project without JSX test
files still reports an unused `react`. The credit goes to one
manifest only, as for an import: the nearest manifest of the module
(its workspace, the ancestor workspaces, then the root) that declares the
package. A JSX test file in one workspace thus does not hide an unused
`react` in a different workspace. When a
tsconfig sets `jsxImportSource` or a `jsx` mode without an automatic runtime
import, Vite uses the tsconfig settings for TypeScript files. The analysis
then skips the credit rule for TypeScript files below the directory of that
tsconfig. The check uses the directory only, not the `include` of the
tsconfig.

The same analysis pass (`analyze/jsx_runtime_credits.rs`) also credits `react`
for a flagged module in two more cases, without a bundler config:

- The module is below a tsconfig with `jsx` set to `react-jsx` or
  `react-jsxdev` and no `jsxImportSource`. The TypeScript plugin records
  each tsconfig directory with a JSX setting in `tsconfig_jsx_dirs`, with
  `automatic_react` set for this case. For a TypeScript file,
  the nearest tsconfig with a JSX setting decides, so a deeper tsconfig with
  `jsxImportSource` or a `preserve` mode removes the credit.
- The module is in a package where a framework with the automatic runtime is
  active (`AUTOMATIC_JSX_FRAMEWORK_PLUGINS`, today Next.js).

A tsconfig `jsxImportSource` credits its package in the TypeScript plugin,
also without a JSX file. The Vitest credit rules stay in the plugin, because
only the plugin knows the files that each Vite or Vitest config transforms
and the JSX settings of that config.

The resolver adds the edge to each flagged module that an include glob
matches and no exclude glob matches, relative to the config directory. A
relative source resolves from the module first and then from the config
directory, as in Vite. A source that resolves from neither place adds no
edge, so a config value never causes an unresolved import. The edge rules,
with their include and exclude globs, are part of the graph cache key. The
credit rules add no edge, so they are not part of it.

## Verification

Add the smallest parser or visitor test for the syntax boundary. Add an
integration fixture when the extracted fact changes reachability or a reported
issue. Include malformed input for parser recovery changes.

```bash
cargo test -p fallow-extract
cargo test -p fallow-core
npm run verify:fast
```
