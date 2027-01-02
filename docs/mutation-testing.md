# Mutation testing

`fallow mutation` is an opt-in workflow that measures how well the tests of a
project detect changes in the code. It makes small changes (mutants) in the
source, runs the project tests against each mutant, and reports which mutants
no test detects. Fallow stays an evidence engine: it reports facts and
read-only next steps. It never writes a test and never proposes a code change.

## Runner and extension

The default CLI build enables the `mutation` feature of `fallow-type-aware`
and `fallow-engine`. The engine selects and instruments the source.
The TypeScript client calls the runner and supplies the companion for
`--typecheck`. The `fallow-mutation` library is the independent AST mutator.

Build the standalone executable with
`cargo build --release -p fallow-mutation-runner --bin fallow-mutation`.
A CLI built with `--no-default-features` looks beside its own executable for
a `*.fallow-extension.json` manifest. The manifest must name
`fallow-mutation`, reserve the command `mutation`, and bind the relative
executable path and SHA-256 digest. Sign `ExtensionManifest::canonical_payload()`
with the Fallow Ed25519 release key. Encode the signature as 128 lowercase
hex digits.
The host checks the installation directory, files, signature and digest
before it starts the extension. A missing or invalid installation exits 2.
The host passes the executable search path to the extension for Git and
the project test runtime.

The private pipes use Wire v1. The host sends `Hello`, waits for `Ready`,
then sends one `Request` with an id and an explicit operation. The options
include an absolute project root. The extension returns a `Response` with the
same id and either a document and exit code or a programmatic error. For a
large response it sends the result as a checked binary stream first. The
host sends `Cancel` to stop the session, including during a test.

The extension supports plans, runs, claims, laws, verification of changed
tests and preparation of `test-run`. Saved report commands, rechecks,
comparisons and survivor type checks require the in-process feature.
Audit, health and CI report rendering can read mutation evidence in either
build.

## Command surface

| Invocation | Runs project code | Output kind |
|---|---|---|
| `fallow mutation --plan` | no | `mutation-plan` |
| `fallow mutation --plan --skipped` | no | `mutation-plan` with `skipped` |
| `fallow mutation` | yes | `mutation` |
| `fallow mutation test-run [scope flags] -- <command>` | yes, the test command of the project | the output of the command |
| `fallow mutation inspect <mutant_id> [--report <file>]` | no | `mutation-inspect` |
| `fallow mutation inspect <mutant_id> --replay [--args <json>] [--export <name>]` | yes | `mutation-inspect` with `replay` |
| `fallow mutation tasks [--report <file>]` | no | `mutation-tasks` |
| `fallow mutation export [--report <file>] [--export-format html]` | no | `mutation-testing-report-schema` document, or one HTML page |
| `fallow mutation claims --claims <file>` | yes | `mutation-claims` |
| `fallow mutation laws --laws <file>` | yes | `mutation-laws` |
| `fallow mutation --recheck [--report <file>] [--mutant <id>]` | yes | `mutation` |
| `fallow mutation --compare <file>` | yes | `mutation` |
| `fallow health --mutation-report <file>` | no | `health` |
| `fallow report --from <results> --mutation-report <file>` | no | the format of the render |

- The default scope is the changed code against the detected base ref, the same
  way as `fallow audit`. `--changed-since <ref>` (alias `--base`) sets the
  base, and `--diff-file` gives the diff.
  Generated mutation diffs use Git's rename and copy detection (`-M -C`):
  unchanged copied lines are excluded, while edits in a detected copy remain
  in scope. Detection considers modified sources and keeps Git's configured
  rename limit. Copies from unchanged sources, sources outside a selected
  package root, and untracked files can still appear as new additions.
  Supplied `--diff-file` hunks stay literal. A plain addition patch selects
  all its added lines; generate a patch with `git diff -M -C` to retain copy
  ancestry, or add `--find-copies-harder` when unchanged sources must also be
  considered. Exhaustive source searches can cost more on large repositories.
  For changed scope, an explicit patch whose paths cannot be placed exits 2
  with `FALLOW_MUTATION_DIFF_NOT_APPLIED`, before a test runner starts. This
  applies to `--diff-file`, `--diff-stdin`, `--diff-file -`, and the API's
  `analysis.diff_file`. Empty supplied patches select no mutants. Inherited
  `FALLOW_DIFF_FILE` behavior is unchanged; this refusal applies to explicit
  inputs only.
- `--all` mutates each source file. Positional paths mutate only those files or
  directories. The three scopes are exclusive.
- `--workspace` and `--changed-workspaces` exit with code 2 in version 1,
  because the plan cannot narrow to a workspace yet. Pass the workspace
  directory as a path.
- The run flags are `--max-mutants`, `--mutants-per-line`, `--function-scope`,
  `--time-budget` (`90s`, `10m`, `1h`), `--mutant-time-cap` (default `3m`),
  `--setup-timeout` (default `2m`), `--runner-config`, `--runner-project`, `--kill-matrix`,
  `--kill-matrix-for`, `--concurrency`, `--runtime`, `--allow-dirty`, `--allow-side-effects`,
  `--min-score`, `--operators`, `--verdicts`, `--mutants`, `--typecheck`, `--record-args`, `--resume` and
  `--recheck` (with `--report` and `--mutant`) and `--compare`.
  The global `--no-cache` flag also turns off the result cache (see "Result
  cache"). `--resume` continues an interrupted or partial run (see "Outcome
  journal and resume").
- A run accepts `--format human`, `--format json` and `--format sarif` (see
  [SARIF](#sarif)). `--plan` and the subcommands accept only `human` and
  `json`. `test-run` ignores `--format`, because it prints only the output of
  the test command. `tasks` also accepts `--format markdown`. `export` writes the
  format of `--export-format` with both values (see [Export](#export)). The command has no LSP surface.
  `fallow report --mutation-report` renders a saved report into the CI
  formats, CodeClimate and SARIF included, next to an analysis result. `report --from` refuses
  a `mutation` report as its primary input. The GitHub Action and the GitLab
  template run the command and render its result (see [CI](#ci)).
- Each run saves its full JSON report to
  `<cache dir>/mutation/last-report.json` (by default `.fallow/mutation/`).
  The cache directory has a `.gitignore` with `*`, so the saved report does
  not make the worktree dirty.
- `-o <path>` (`--output-file`) writes the report only after the run, also
  for a run that exits `2` because of baseline failures. The
  worktree check leaves that path out, so a report from an earlier run does
  not make the worktree dirty. A shell redirect such as `> mutation.json`
  creates the file before Fallow starts, so the dirty-worktree check refuses
  the run. Use `-o` or the saved report instead.

## Source files

- JavaScript and TypeScript files (`.js`, `.jsx`, `.mjs`, `.cjs`, `.ts`,
  `.tsx`, `.mts`, `.cts`) are one program each.
- In a Vue or Svelte component and in an Astro component, only the script
  blocks get mutants: the Vue `<script>` and `<script setup>` blocks, the
  Svelte instance and module scripts, and the Astro frontmatter. A block with
  a `src` attribute has no inline code. The extract crate finds the blocks
  (`fallow_extract::sfc::extract_sfc_scripts`,
  `fallow_extract::astro::extract_astro_frontmatter`), so the plan uses the
  same blocks as the analysis.
- The instrumented copy of a component is the whole file with each script
  block replaced. The template and the styles stay the same, so the framework
  plugin of the project compiles the copy. The companion serves a component
  copy in the Vite `load` hook, so a framework plugin with its own `pre`
  `transform` hook also compiles the copy. A request with a query (a style or
  a template block) is not served: the framework plugin makes it from the
  component that it compiled. A `?raw` or `?url` request of a script
  file is not served either: Vite gives the text or the address of the file on
  disk. A project plugin that returns code for such a request gets no copy, so
  a mutant is not active in that code.
- Spans, lines, columns and diff ranges use the coordinates of the whole
  file. An edit that moves a script block without changing its code or
  its order among the blocks keeps the mutant IDs.
- The prelude goes into each block with module scope (the Vue `<script>`, the
  Svelte module script). When a component has no such block, each block gets
  its own prelude.
- Each call of a prelude function in a switch has a `typeof` guard, as in
  `typeof __fallow_m_a === "function" && __fallow_m_a("ID")`. A test can
  serialize a source function with `toString` and run it in another realm:
  a `node:vm` context, or a browser page through Playwright `page.evaluate`
  or `addInitScript`. The prelude functions do not exist in that realm.
  Without the guard, the function throws
  `ReferenceError: __fallow_m_a is not defined`, and the test is a baseline
  failure. With the guard, the function runs the original code there. The
  mutants of that function then get no hit and no kill from that realm.
- The framework compiler moves some code out of the block scope, where the
  prelude is not visible or where a switch is not valid. These positions give
  no mutant:
  - a call of `defineProps`, `defineEmits`, `defineExpose`, `defineModel`,
    `defineOptions`, `defineSlots` or `withDefaults` in a Vue
    `<script setup>` block, its arguments, and the destructure defaults of a
    declaration such as `const { size = 1 } = defineProps()`. A
    `removed-call` switch around `defineExpose()` hides the macro from the
    compiler, and the component then throws `defineExpose is not defined`;
  - an expression that holds a Svelte rune call (`$state`, `$derived`,
    `$effect`, `$props`, `$bindable`, `$inspect`, `$host`). The rune
    arguments still get mutants;
  - an exported declaration in the Astro frontmatter.
- Svelte module files (`.svelte.js`, `.svelte.ts`) can use runes. They are one
  program each with the Svelte rune rule.
- The script blocks of a component parse as one program for the side-effect
  and framework-config rules. A sink in a component template does not run when
  the module loads, so it does not prune the top-level mutants.
- `mutation.include` and `mutation.ignore` filter source files for mutation
  planning without changing discovery for `dead-code`, `health`, or `duplication`. Both
  keys accept project-root-relative globs validated with the shared path-glob
  rules (a single `*` stays within one path segment; `**` crosses directories).
  - Top-level `ignorePatterns` and built-in ignores run first during discovery.
    `mutation.include` never restores a file that `ignorePatterns` excludes.
  - `mutation.ignore` excludes matching source files from `--all`,
    changed-code, and explicit positional path runs, and overrides
    `mutation.include`.
  - `mutation.include` restricts `--all` and changed-code runs when non-empty.
    Omit it or pass `[]` to keep all non-ignored source files.
  - Explicit positional CLI paths override `mutation.include`. When
    `mutation.ignore` excludes every source file under an explicit CLI path,
    `unmatched_path_reasons` reports `mutation-ignored` (human output prints
    `mutation.ignore excludes it`). Test files, declaration files, and missing
    paths keep their own unmatched reasons (`no-source-file`, `not-found`),
    and files excluded by `ignorePatterns` keep `ignored`.

## Operators

The operators are in two sets. A run that names no operator uses the default
set: the operators of the first table. The opt-in operators of the second
table run only when `--operators`, the `mutation.operators` config key or the
MCP `operators` parameter names them. A list that names an operator replaces
the default set, so `--operators regex-literal,regex-assertion` runs only
those two. To add an opt-in operator to the defaults, name each default
operator and the opt-in operator.

Default set:

| Operator | Change |
|---|---|
| `arithmetic-operator` | `+` and `-` swap, `*` and `/` swap, `%` becomes `*`; in a compound assignment, `+=` and `-=`, `*=` and `/=`, `<<=` and `>>=`, `&=` and `\|=` swap, and `%=` becomes `*=` |
| `relational-operator` | the non-redundant relational subset, and the constant result |
| `logical-operator` | `&&` and `\|\|` swap, `??` becomes `&&`; `&&=` and `\|\|=` swap, `??=` becomes `&&=` |
| `negate-condition` | a branch or loop test becomes `true` and `false`; a boolean operand of `&&` becomes `true`, of `\|\|` becomes `false` |
| `unary-operator` | `!x`, `-x` and `~x` become `x`; `-x` and `+x` swap |
| `update-operator` | `++` and `--` swap |
| `removed-call` | a call statement becomes a no-op |
| `return-value` | `return expr` and the concise body of `x => expr` become `undefined` |
| `boolean-literal` | `true` and `false` swap |
| `string-literal` | a string or template literal becomes empty; an empty one becomes `"fallow"` or `` `fallow` `` |
| `optional-chaining` | `a?.b` becomes `a.b` |
| `regex-literal` | one pattern token changes |
| `removed-chain-link` | `r.m(args)` becomes `r` in a fluent chain of a module-level `const` |

Opt-in set:

| Operator | Change |
|---|---|
| `block-statement` | the statements of a non-empty block or function body are removed |
| `array-literal` | `[x]` becomes `[]`, and `[]` becomes `["fallow"]` |
| `object-literal` | a non-empty object literal becomes `{}` |
| `method-expression` | a method call becomes its pair, or the call is removed |
| `switch-case` | the statements of a `case` or `default` clause are removed |
| `call-expression` | a call in an expression position becomes `void 0` |
| `throw-statement` | `throw new X(...)` becomes `{}` |
| `regex-constructor` | the `regex-literal` and `regex-assertion` changes of a `new RegExp("...")` pattern |
| `regex-assertion` | a lookaround is negated, or `\b` and `\B` swap |
| `nullish-fallback` | `a ?? b` becomes `a` |
| `reverted-change` | the body of a changed function becomes its body at the base ref; see [Reverted changes](#reverted-changes) |

Most opt-in operators follow the StrykerJS mutator set. `nullish-fallback` and
`reverted-change` are not in that set. The opt-in operators make many more
mutants, and many of them are equivalent or killed by any test that runs the
code. The rules of each opt-in operator:

- `block-statement`: the directive prologue of a function body stays, so the
  body keeps its strictness. In a constructor, a body or block with a
  `super(...)` call keeps its statements, because each instance creation
  would throw. A class `static` block gives no mutant.
- `block-statement` and `switch-case`: the range gives no mutant when it
  holds a declaration at its own top level (`let`, `const`, `class`,
  `function`, `var` or a TypeScript declaration), or a `var` or function
  declaration at any depth outside a nested function. The instrumentation
  moves the statements into a nested block, so a top-level declaration
  would change its scope, and a hoisted `var` would stay declared while the
  reported mutant removes it.
- `array-literal` and `object-literal`: a destructuring pattern and an
  assignment target give no mutant.
- `method-expression`: `startsWith` and `endsWith`, `every` and `some`,
  `toLowerCase` and `toUpperCase`, `toLocaleLowerCase` and
  `toLocaleUpperCase`, `trimEnd` and `trimStart`, `min` and `max` swap. The
  date setters `setDate` and `setTime`, `setFullYear` and `setMonth`,
  `setHours` and `setMinutes`, `setSeconds` and `setMilliseconds`, and their
  UTC forms swap; `setUTCDate` becomes `setTime`. `charAt`, `filter`,
  `reverse`, `slice`, `sort`, `substr`, `substring` and `trim` are removed
  with their call: `s.trim()` becomes `s`. The callee must be a static
  member without parentheses. A call in an optional chain and a call on
  `super` give no mutant.
- `switch-case`: the clause falls through to the next clause.
- `call-expression`: a call statement, a returned call and a concise arrow
  call body give no mutant, because `removed-call` or `return-value` gives
  the same result. This is also true in a run that does not select those
  two operators: select them to cover such calls. A call in an optional chain, a `super(...)` call, a
  `require(...)` call and a logging call give no mutant. The replacement is
  always `(void 0)`, so it keeps its grouping before an operator: `f() + 1`
  becomes `(void 0) + 1`.
- `throw-statement`: only a `throw` of a `new` expression is removed.
- `regex-constructor`: the pattern must be a string literal, and the flags a
  string literal or absent. The callee is `RegExp`, with or without `new`.
- `nullish-fallback`: the `??` token and the right operand are removed, so
  `a ?? b` becomes `a`. The mutant survives when no test gives a `null` or
  `undefined` left operand. `logical-operator` changes `??` to `&&`, which
  does not remove the fallback. `a ??= b` gives no `nullish-fallback`
  mutant. With `--typecheck`, a survivor can get the hint
  `type-non-nullish`. See [Type check of survivors](#type-check-of-survivors).
- `regex-assertion`: `\b` in a character class is a backspace, so it gives
  no mutant.

The block, switch case and throw mutants change statements, not
expressions. The instrumentation wraps them in an `if` statement:
`{if (active) {mutated} else {original}}`. The wrapper adds no line, so line
numbers in the instrumented file do not change.

The rules of the operators in detail:

- `relational-operator`: `<`, `<=`, `>` and `>=` get two operator swaps and
  one constant (`a < b` to `<=`, `!=` and `false`). An equality gets its
  negation and both constants: `a === b` becomes `a !== b`, `false` and
  `true`. When `==` or `===` is the whole test of a `while`, `do` or `for`
  loop, it gets no `true` constant, because `true` gives an endless loop.
  `!=` and `!==` keep their `true` constant in a loop test.
- `negate-condition`: the test of an `if` statement, a `? :` expression and a
  loop becomes `true` and `false`. A loop test that is a comparison or a
  logical expression becomes `false` only, because `true` gives an endless
  loop. The Vitest, `node:test`, and `bun test` adapters stop such a loop
  before the watchdog (see Timeouts). A plain loop test such as `while (x)`
  keeps both mutants.
- `negate-condition`: `for (init;; update)` gets the test `false`, so the body
  never runs. The mutant inserts `false`, so its `original` text is empty.
- `negate-condition`: an operand of `&&` that is a comparison or a `!x`
  becomes `true`, and such an operand of `||` becomes `false`. The other
  constant gives the same result as a constant for the whole expression, so
  it is not made. For `dir === "." && !path.includes("/")`, the mutants are
  `true && !path.includes("/")` and `dir === "." && true`.
- `negate-condition`: a constant that a test or an operand always has gives
  no mutant. The rules of the zero comparisons on an array length decide
  this: for `items.length >= 0`, the `true` mutant is equivalent.
- `arithmetic-operator`: an expression with a string or template operand
  gives no mutant, for each operator. A compound assignment other than `+=`
  and `-=` with a string or template value gives no mutant either.
- `unary-operator`: `-x` becomes `+x` only when `x` is not a number literal,
  because `+1` gives the same value as the removal mutant `1`.
- `return-value`: an arrow function with an expression body, such as
  `x => x + 1`, gets the body `undefined`. A body that is already `undefined`,
  a `void` expression or a boolean literal gives no mutant. A call body,
  such as `() => save()`, gets this mutant too.
- `string-literal`: a template literal follows the rules of a string. A
  tagged template gives no mutant, because the tag reads the raw parts, but
  its expressions still do. A template in a type position gives no mutant.

Two rules can give the same text at the same span. An example is the
relational constant `true` of `a === b` and the `true` operand mutant of
`a === b && c`. The site keeps one mutant: the first one that the selected
operators allow. With the default operators, the existing rule keeps the
mutant, so the id of an existing mutant does not change.

The `regex-literal` operator gives one mutant for each of these tokens of a
regular expression literal:

- a `^` at the start of an alternative is removed: at the start of the
  pattern, or right after `(`, `(?:` or `|`. A `^` in a lookbehind stays;
- a `$` at the end of an alternative is removed: at the end of the pattern,
  or right before `)` or `|`;
- a `+`, `*` or `?` quantifier is removed, together with its lazy `?`
  (`/\/+$/` to `/\/$/`). The `?` of a group opening such as `(?:` is not a
  quantifier. When the removal would join two tokens into another token,
  an empty group `(?:)` takes the place of the quantifier: `/(a)\1?2/`
  becomes `/(a)\1(?:)2/`, not `/(a)\12/`. The same rule covers an
  incomplete `\x`, `\u`, `\c` or `\k` escape and a literal `{` before
  digits;
- a `{n,m}` or `{n,}` quantifier becomes `{n}`. A `{n}` quantifier and a
  brace that is not a quantifier give no mutant;
- a character class is negated (`[a-z]` to `[^a-z]`, and the reverse). A
  pattern with the `v` flag gives no negation;
- a class escape gets the opposite case (`\d` to `\D`, and the same for `\w`
  and `\s`).

The flags stay the same, and an empty pattern becomes `(?:)`. A mutated
literal that does not parse is dropped, because an invalid literal is a
syntax error for the whole file, also while the mutant is not active. The corpus for
this operator is the JavaScript and TypeScript source files of six public
projects (date-fns, zod, vue core, SvelteKit, reka-ui, runed), without tests.
Each of its 7971 regex mutants compiled with `new RegExp`. Most literals give
one mutant. Locale data with many patterns gives many: date-fns has 6723 regex
mutants, 6555 of them in its locale files.

The `removed-chain-link` operator removes one link of a fluent call chain.
For `export const quantitySchema = z.number().int().positive();` it gives
two mutants: one without `.int()` and one without `.positive()`. A schema of
this type has no literal or operator, so the other operators give no mutant
for it. A link is a call `r.m(args)` that meets all of these conditions:

- the call is in the initializer of a `const` declarator, at any depth
  through arguments, object literals and array literals;
- no function encloses the declaration. A `const` in a function body or an
  arrow function gives no mutant;
- the callee is a static member `.m` without parentheses or a type wrapper;
- the receiver `r` is a call, also behind parentheses or a type wrapper. The
  root call of a chain, such as `z.number()`, is not a link;
- no link of the receiver chain is optional (`?.`), and the call itself is
  not optional. A wrapper around such a receiver ends the short circuit;
- the receiver is not a logging call or a `require` call.

The removed region starts at the dot of the link, so whitespace and comments
before the link stay. A `let` or `var` declaration, an assignment and a call
statement give no mutant. A call statement gets the `removed-call` mutant.

A plan on five public projects measured the volume. The operator adds 72
mutants to the 28150 of zod, 10 to the 26204 of vue core, 4 to the 36215 of
date-fns, 1 to the 13820 of vscode-languageserver-node, and none to the 672
of pathe. The side-effect rules prune 71 of these 87 mutants. Most of the
other mutants remove an array method such as `.filter()`, `.map()` or
`.join()`, or a schema method such as `.transform()`. A link that only adds
metadata, such as `.describe()` in zod, gives an equivalent mutant. Mark it
with an `equivalent` verdict.

A `case` label of a `switch` gives no `string-literal` or `boolean-literal`
mutant when the mutant is equivalent. The rule needs all of these conditions:

- the switch has a `default` clause;
- each label is a string, number, boolean or `null` literal;
- the clause body and the `default` body have the same source text;
- both bodies end in `return`, `throw`, or a `break` or `continue` without
  a label;
- no other label has the original value or the mutated value.

The original label and the mutated label then select the same body for each
input. Mutants in the clause body do not change.

The test of a counted `for` loop gives no `!=` mutant for `relational-operator`,
because that mutant is equivalent. The rule needs all of these conditions:

- the init declares one `let` counter with a non-negative integer literal start;
- the test is `i < N` or `i > N`, where `N` is a non-negative integer literal
  that the start does not pass;
- the update is `i++`, `++i` or `i += 1` for `<`, and `i--`, `--i` or
  `i -= 1` for `>`;
- the body has no write to a variable with the counter name, also in a nested
  function, and no `eval` call.

The counter then takes each integer from the start to the bound, so `i < N` and
`i != N` select the same iterations. The `<=` or `>=` mutant and the constant
mutant of the test do not change. A `var` counter, a bound that is not a
literal, and the reversed form `N > i` keep the `!=` mutant.

A zero comparison on the length of a known array gives no equivalent
`relational-operator` mutant. An array length is a non-negative integer `n`,
so these mutants are equivalent:

| Comparison | Equivalent mutant |
| --- | --- |
| `n > 0` or `0 < n` | the `!=` swap |
| `n <= 0` or `0 >= n` | the `==` swap |
| `n < 0` or `0 > n` | the constant `false` |
| `n >= 0` or `0 <= n` | the constant `true` |

The receiver of `.length` must be an array literal or a name that resolves
to a known array binding. Scope resolution finds the binding of each
reference. A binding is a known array when it is one of these:

- a `const` with an array literal, `Array.from(...)` or `Array.of(...)` value;
- a variable or parameter with the type `T[]`, `readonly T[]`, `Array<T>`,
  `ReadonlyArray<T>` or a tuple type;
- a rest parameter (`...items`) with no assignment to it.

A reference to a global, or to a different binding with the same name, keeps
each mutant. A binding with a redeclaration is not a known array. A `with`
statement, a direct `eval` call, or a local binding of `Array` or
`ReadonlyArray` stops each proof in the file. An object with a `length`
property, an optional chain (`items?.length`) and a computed access
(`items["length"]`) keep each mutant. A type annotation is a type-level
proof: a cast such as `as any` can pass another value.

A conditional lookup in an array before `.filter(Boolean)` gives no `true`
mutant for `negate-condition`. An example is
`["base", align ? alignment[align] : ""].filter(Boolean)`. For a truthy
`align`, the `true` mutant takes the same branch. For a falsy `align`, the
mutant reads `alignment[align]`, which is `undefined`, and `filter(Boolean)`
drops it as it drops `""`. The rule needs all of these conditions:

- the conditional is a direct element of an array literal, and the array
  literal is the receiver of a `.filter(Boolean)` call that is not optional,
  with the global `Boolean`;
- the test is a name with a local binding, and the consequent is `obj[test]`
  or `obj?.[test]` with the same binding as its key;
- the alternate is `""`, an empty template, `null`, the global `undefined`,
  `false`, `0` or `0n`;
- `obj` is a `const` that is not exported, has no redeclaration, and has an
  object literal value, optionally with `as` or `satisfies`;
- the declaration of `obj` ends before the conditional starts, so the
  mutant cannot read `obj` before its declaration runs;
- the object literal has only plain properties with name, string or number
  keys, and no spread, getter, setter, method, computed key or `__proto__`
  key;
- no key is `undefined`, `null`, `false`, `0`, `NaN` or the empty string,
  because a falsy key converts to one of these keys;
- each use of `obj` is a member read, not an assignment target, a `delete`
  operand or a callee.

The `false` mutant does not change. A template literal, a `.join` without
`.filter(Boolean)`, a `.filter((v) => v)` callback, a different key, a truthy
alternate and a local `Boolean` binding keep the `true` mutant. A `with`
statement or a direct `eval` call stops each proof in the file. A change to
`Object.prototype` or `Array.prototype.filter` at run time can break the
proof. A call from the value of `obj` to a hoisted function that holds the
conditional can read `obj` before its declaration runs. The rule accepts these
risks.

A `console.*` or `debug(...)` call gives no mutant, also for each expression
in its arguments. Structured logger calls (`*.debug`, `*.trace`, `logger.*`,
`log.*`, including receiver properties such as `this.logger.info` and
`req.log.warn`) keep their mutants so tests that assert log messages can still
detect them, but their string literals and pure call removals rank behind
behavioral and regular literal mutants. An `if` statement whose only effect is
a `console.*` or `debug(...)` call gives no mutant either: a changed test can
only change which message is logged. The rule needs all of these conditions:

- the test is pure: names, `this`, literals, templates, member reads, and
  unary, binary, logical and `? :` operators. A call, an optional call, `new`,
  an assignment, an update, `delete`, `await`, `yield`, a tagged template, a
  comma expression or a function keeps each mutant;
- the consequent is a logging call statement, or a non-empty block of them;
- the alternate is absent, a logging call statement, a non-empty block of
  them, or an `else if` that meets the same conditions;
- each argument of each logging call is pure, with no spread;
- the callee is the global `console` or `debug`. A computed key, as in
  `console[name]`, must be pure. A file that declares or imports a binding
  named `console` or `debug` keeps each condition that calls that name.

A branch with another statement, a `return` or a `throw`, an empty branch
and a nested `if` keep each mutant. The rule reads only `if` statements, so a
logging call in a `? :` expression or after `&&` keeps the mutants of its
test. A test can still have an effect through a getter, a `valueOf` method,
a Proxy trap that `in` reaches, or a `Symbol.hasInstance` method that
`instanceof` calls. The rule accepts this risk.

### Equivalent mutants that Fallow leaves out

An equivalent mutant gives the same result as the original for each input, so
no test can kill it. A duplicate mutant gives the same program as another
mutant, so a test that kills one also kills the other. Six syntactic rules
find such mutants. A plan and a run leave them out, so they are not in
`mutants`, in a count or in the score.

| Reason | Skipped edit | Not skipped |
|---|---|---|
| `identity-operand` | `*` and `/` swap when the right operand is `1`, `-1`, `1n` or `-1n`, also in `*=` and `/=`; `<<=` and `>>=` swap when the right operand is `0` or `0n` | a literal on the left (`1 / x`), `x + 0` and `x - 0`, `x >>> 0` |
| `literal-truth` | an edit of a constant test that keeps its truth, such as `while (1)` to `while (true)`; a literal edit or a `!` removal that gives the same flip as a kept `negate-condition` mutant | a literal whose value leaves the test (`y = a \|\| "x"`), a run with one operator |
| `void-operand` | an edit of the literal in `void "x"` | an operand with a call, a member read or an assignment |
| `bare-string` | an edit of a string statement in a function or in a file with `import` or `export` | a directive, each string that starts with `use `, a template with an expression, a top-level statement of a script |
| `proven-comparison` | an edit that keeps the result of a comparison of two primitive literals of one type, such as `1 < 2` to `1 <= 2`; the `!=` or `==` swap of a zero comparison on a proven size, such as `text.length > 0` to `text.length != 0` | a name (also `NaN` and `undefined`), an object, a template with an expression, two types; a size without a proof (see below) |
| `never-nullish` | the `nullish-fallback` edit when the left operand of `??` is a non-null literal, an object, an array, a named function or class, `new`, a template, an arithmetic or comparison expression, a unary expression other than `void`, an update, or a `? :` with two such branches | the default edit of `??` to `&&`; a name, a call, a member read, `await`, `void x`; an anonymous function or class, because it can get the name of its variable without the fallback |

The rules read syntax only. They do not use a type or the value of a name,
except for the size comparisons (see "Zero comparisons on a proven size").
Two edits look equivalent but are not:

- `x + 0` and `x - 0` differ for `x = -0`: the results are `0` and `-0`.
- `1 / x` and `1 * x` differ for almost each `x`.

A test in this table is the condition of `if`, `while`, `do`, `for` or `? :`,
the operand of `!`, or an operand of `&&` or `||` in such a position.

The second half of `literal-truth` finds duplicates, not equivalent mutants.
For `if ("a")`, the edits to `""` and to `false` give the same program, and a
test can kill both. The run keeps the `false` mutant of `negate-condition`.
A run with one operator, such as `--operators string-literal`, keeps each
`literal-truth` mutant, because no other mutant then makes the same flip.

#### Zero comparisons on a proven size

The length of an array or a string and the size of a `Map` or a `Set` are
non-negative integers. So `n > 0` and `n != 0` give the same result, and also
`n <= 0` and `n == 0`. The constant mutants and the `>=` or `<` swap do not
change. The rule for known arrays (see "Operators") also covers `n < 0` and
`n >= 0`.

`n` is `value.length` for an array or a string, and `value.size` for a `Map`
or a `Set`. The rule needs a proof for `value`. These expressions have one:

- an array literal, a string, a template, and a `+` with a string literal or
  a template as an operand;
- `new Array`, `new Map`, `new Set`, `Array.from(...)`, `Array.of(...)`,
  `Object.keys(...)`, `Object.values(...)`, `Object.entries(...)` and
  `String(...)`;
- a built-in method that gives an array or a string, such as `.filter()`,
  `.map()`, `.split()` or `.trim()`, on an expression with a proof. For
  `.split()`, `.replace()` and `.replaceAll()`, the first argument must be a
  string with a proof or a regular expression literal;
- `a ?? b`, `a || b`, `a && b` and `c ? a : b`, when `a` and `b` have a proof;
- a name that resolves to a binding with a proof.

A binding has a proof when it is one of these:

- a `const` whose value has a proof;
- in a TypeScript file, a `let` or a `var` that has no type annotation and
  gets its type from a value with a proof;
- a variable or parameter with an array, tuple, `string`, string literal,
  `Map`, `Set`, `ReadonlyMap` or `ReadonlySet` type, or with a union of such
  types that have the same size property;
- a rest parameter (`...items`) or the rest element of an array pattern
  (`[first, ...items]`) with no assignment to it.

A type can also include `null` or `undefined`. The read of `.length` then
throws in the original and in the mutant.

These values keep each mutant: an object with a `length` property, a value of
an unknown type, a parameter that has only a default value, an optional chain
(`items?.length`), a computed access (`items["length"]`), and a binding with a redeclaration. A `with` statement or
a direct `eval` call stops each proof in the file. A local binding with the
name of a global, such as `Map`, stops each proof through that global. In a
script block of a Vue, Svelte or Astro component, no global gives a proof,
because another block can declare its name. A long chain of constants
(`const b = a; const c = b; ...`) also has no proof after the first steps.

The rule accepts these risks:

- A type is a type-level proof. A cast such as `as any` can pass another
  value.
- A program can replace a built-in method, or change the constructor that an
  array method uses (`Symbol.species`).

#### Ids of the skipped mutants

The other mutants keep their ids: Fallow assigns the ids before it applies the
rules. The rules do not apply to a mutant that a command names by its id. So
`inspect`, `inspect --replay` and `--recheck` also accept a mutant of a saved
report that a new plan leaves out. Examples are a report of a run with one
operator and a report of an older version. `--compare` lists such a mutant as
removed.

`fallow mutation --plan --skipped` lists the skipped mutants of the scope. The
JSON adds two fields, and both are absent without the flag:

- `skipped` has one record for each mutant, by file and position: `mutant_id`,
  `operator`, `reason`, `location` (`file`, `line`, `column`, `span`) and
  `change`. A record has no source text.
- `counts.skipped_by_reason` has the number of records for each reason. The
  records are not in `counts.total`.

A `prune_reason` is different: a pruned mutant is in `mutants`, because a test
could kill it. The human output shows the count for each reason and the first
20 records. `--skipped` without `--plan` exits with code 2. The MCP tool
`mutation` with kind `plan` has the parameter `skipped`.

No absolute-value operator (`x` to `-x`) is planned. Without types, it applies
to each operand of an arithmetic or relational expression. The same corpus has
114119 mutants, and the operator adds 6473 mutants (5.7 %), 24 % of them on
numeric literals. Each one is on an expression that already has an arithmetic
or relational mutant, so it adds little test-strength signal for its run time.

## Safety boundary

- Only `fallow mutation` without `--plan` runs code. Project config cannot
  start a run. The MCP tool `mutation` has the kinds `plan`, `inspect` and
  `tasks` only. None of them starts a run.
- The run refuses a dirty git worktree unless `--allow-dirty` is set. After the
  run, it compares the worktree with the start state and reports each changed
  path.
- The check covers tracked and untracked paths. For ignored files, it covers
  the files that `git status --ignored=matching` lists at the start, up to
  10000 files in path order: a write to one of them or a delete is a change.
  Git lists an ignored directory such as `node_modules/` or `coverage/` as one
  entry, so the check does not see the files below it. A new ignored file is
  not a change, because test runs make such files (coverage, logs).
- The check leaves out `<cache>/mutation` and the output files of the run. For
  ignored files it also leaves out the whole cache directory, because the
  analysis writes its own cache files there. The run refuses a cache directory
  that is the project root or a directory above it, or that holds a planned
  source or test file (`FALLOW_MUTATION_UNSAFE_CACHE_DIR`, exit code `2`). Such
  a cache directory would hide the writes of the tests from the check.
- The run also refuses a symlink on the way to `<cache>/mutation/runs` or
  `<cache>/mutation/companion` that resolves outside the project, or into Git
  metadata or `node_modules` (`FALLOW_MUTATION_UNSAFE_CACHE_DIR`). A symlink
  at `<cache>/mutation`, `<cache>/mutation/runs` or
  `<cache>/mutation/companion` stops the run with the same code before the
  first write, also when its target is inside the project. The removal of old
  run directories skips each symlink, and the run does not open a lock file
  through a symlink.
- Mutants of code that can reach a side-effect sink are pruned
  (`side-effect-sink`). A sink is a call that writes to the file system, starts
  or stops a process, or reaches the network or a database.
  - The rule covers the outermost function that holds the sink, with each
    function in it. In `if (allowed.some((x) => x === path)) fs.rmSync(path)`,
    a mutant of the callback opens the guard, so the callback is pruned too.
  - A mutant in top-level code is pruned when the module calls a sink at the top
    level. A callback that a top-level call gets, such as the argument of
    `paths.some(...)`, is then pruned too.
  - The rule reads one module and does not follow calls into project functions.
    A mutant in a function that calls a helper, which then calls a sink, still
    runs.
- The plan has its own analyzer for file system, process, shell and network
  calls. It follows a callee to the module that it comes from, whatever its
  local name is, and it ignores whether an argument is a literal.
  - It follows an `import`, a `require()` call, an `import()` call, an alias, a
    destructured name, an assignment, and a property that the module sets. A
    property matches by its name only.
  - File system: each member of `fs`, `fs/promises`, `fs-extra` and
    `graceful-fs` is a sink, except the members that only read. `readFile`,
    `createReadStream` and `open` are sinks when the call can open the file for
    a write. Examples are `readFileSync(path, { flag: "w+" })` and
    `open(path, "a")`. Options that the call does not show, such as
    `readFileSync(path, options)`, count as a write.
  - Process and shell: `child_process`, `execa`, `zx`, `rimraf` and similar
    packages, and `process.kill`, `process.exit`, `process.abort` and
    `process.chdir`.
  - Network: `fetch`, `XMLHttpRequest`, `WebSocket`, `navigator.sendBeacon`, the
    clients `axios`, `got`, `ky`, `superagent` and `undici`, and the requests of
    `node:http`, `node:https` and `node:http2`. A read request is a sink too.
    `http.createServer` and `axios.isAxiosError` are not.
  - `Bun` and `Deno`: the members that write a file, run a command or open a
    connection.
  - A sink function that a call gets as an argument counts, such as
    `paths.forEach(fs.unlinkSync)` or `Reflect.apply(fs.openSync, null, args)`.
  - A value with the name of a file system, such as `this.fs` or the parameter
    `fsp`, counts as one. So do a parameter `fetch` and a value `axios`.
- The security catalogue adds other network clients and database calls. The
  catalogue matches injection shapes only, so the plan also finds database write
  calls by name. A database write call with safe arguments, such as
  `db.insert(table)`, `db.insertInto("person")` or `prisma.user.create(...)`, is
  a sink too. The call must be a member call or a tagged template with a write
  method name (`insert`, `insertOne`, `update`, `delete`, `del`, `create`,
  `upsert`, `save`, `$transaction`, `$executeRaw` and similar). A call whose
  first argument is a path, such as the route `app.delete("/items/:id",
  handler)`, does not count. A prepared statement run (`run`, `all`, `get`,
  `iterate`, `each`) counts when the receiver is a `.prepare(...)` call, such as
  `db.prepare(INSERT_SQL).run(value)`, or a name or a property that the same
  module sets to one. A declarator, an assignment, a class field (also a
  `static` or a `#private` field) and an object literal property each set one.
  Examples are `insertStmt.run(value)` after `const insertStmt =
  db.prepare("INSERT ...")`, `this.insert.run(value)` after the class field
  `insert = db.prepare("INSERT ...")`, and `statements.insert.run(value)` after
  `const statements = { insert: db.prepare("INSERT ...") }`. A property matches
  by its name only, whatever object holds it. A prepared statement whose static
  SQL text starts with `select` is a read and does not count. The check matches
  names in the same module only, so a statement that a function gets as a
  parameter, or that the module imports, does not count. In a module that loads a database client package
  itself, every `run` and `exec` call counts too, except `exec` on a regular
  expression, such as `/(\d+)/.exec(text)`. A computed member with a string key,
  such as the callee `db["insert"]`, counts too. A tagged template, or a call
  whose first argument is a string or a template, is also a sink when its first
  SQL text starts with a write verb (`insert`, `update`, `delete`, `merge`,
  `replace`, `upsert`, `truncate`, `create`, `drop`, `alter`): ``sql`insert into
  ...` ``, `pool.query("DELETE ...")`, `lite.prepare("INSERT ...").run(value)`.
  The module must load a database client package (`drizzle-orm`,
  `@prisma/client`, `kysely`, `knex`, `pg`, `mongodb` and similar), or load a
  project module that loads one. An ES import, a `require()` call and an
  `import()` call with a literal source each count. A type-only import counts
  too, because a function that takes the client as a parameter often imports
  only its type. The check follows one import only. A client that a module
  reaches through two or more project imports does not count, and a package that
  is not in the list does not count. In a module with database reach,
  `map.delete(key)` and `log.info("update done")` are also sinks: the plan does
  not know the type of the receiver or the purpose of the text.
  `--allow-side-effects` keeps the pruned mutants. This override is a flag only:
  the config rejects `allowSideEffects`, so a project config cannot widen what a
  run executes.
- Mutants in framework config are pruned (`framework-config`). Framework
  config is an export that an active plugin marks as used, for example
  `export const revalidate = 60` in a Next.js page. It is also the default
  export of a tool config file, which is a file that the `config_patterns`
  or the `always_used` globs of an active plugin match (`vite.config.ts`,
  `eslint.config.js`, `.eslintrc.js`, and the VitePress config file in
  `.vitepress`). Some plugins list their config file only as always used. Only a glob whose file name holds `config`, `.conf.` or an
  `rc` suffix counts, because some plugins also list application files as
  config, for example `codegen*.ts`, `src/module.ts` or `app/routes.ts`.
  The config and always-used globs of external plugins count too. In a tool config file, a
  top-level `module.exports = ...` statement counts as the default export.
  When no runner test and no other entry point reaches a tool config file,
  each of its mutants is pruned, also a mutant in a function such as an inline
  Vite plugin hook or a middleware callback. That code runs only in the build
  tool. When a test or an application entry imports the tool config file, only
  the config object is pruned, because that code can call the functions. An
  example is an Angular `src/app/app.config.ts` that `src/main.ts` imports. In a framework config export of another file,
  a mutant inside a function is not pruned. The rule lives in
  `framework_config_exports` (`crates/engine/src/mutation/mod.rs`),
  `framework_regions` and `file_prune` (`crates/engine/src/mutation/plan.rs`).
- Mutants in a file that only tool config files reach are pruned
  (`build-tool-only`). An example is a Vite plugin module that only
  `vite.config.ts` imports, and the modules that it imports. The plan walks
  the module graph from the tool config files of the `framework-config` rule,
  and a second time from each other entry point. A file that the second walk
  reaches is not pruned, so a file that a test, a setup file or application
  code also imports keeps its normal status. The rule runs only when the plan
  applies the `framework-config` rule. Like `dead-code` and `generated`, the
  reason holds for the full file, so it comes before `side-effect-sink`. The
  plan counts report these mutants as `pruned_build_tool_only`, a field that
  is absent when it is 0. The rule lives in `build_tool_reach`
  (`crates/engine/src/mutation/build_tool.rs`).
- The instrumented copy of a file holds only the mutants that the plan does
  not prune. A pruned mutant keeps its original text, so a build plugin that
  parses the copy reads each config value as written. An example is the
  `codeSplitGroupings` of a TanStack Router route, which the code splitter
  reads as string literals. The ids of the other mutants do not change
  (`without_pruned` in `crates/engine/src/mutation/plan.rs`). A
  `fallow-ignore` comment does not prune a mutant, so the copy keeps it.
- The arguments of a call that a build tool evaluates at compile time get no
  mutant, because the tool reads them with a static parse of the copy. These
  calls are `feature()` from `bun:bundle`, a call of a Bun macro (an import
  `with { type: "macro" }`), and `import.meta.glob()` of Vite. The code
  around the call keeps its mutants, for example the condition of
  `if (feature("FLAG"))` (`compile_time` in
  `crates/mutation/src/collect/compile_time.rs`).
- Fallow does not write to project files. The instrumented files live in the
  Fallow cache. The report lists any path that the tests changed.
- The companions run in their own process group on Unix and in a Job Object on
  Windows. Fallow ends that group when a run ends, and when it receives
  SIGINT, SIGTERM, SIGHUP or SIGQUIT. When Fallow starts with SIGHUP ignored,
  as under `nohup`, it keeps SIGHUP ignored. The release binary aborts on a
  panic, and a panic hook ends the group first. A companion whose stdin closes
  without a `shutdown` request kills its own process group and exits, so it
  does not outlive a Fallow process that ended in another way.
- Each companion gets its own temp directory, named `fallow-mt-<id>` in the
  system temp directory. Fallow sets `TMPDIR`, `TMP` and `TEMP` of the
  companion to it, so the runner and the test processes write their temp
  files there. Fallow deletes the directory when the companion ends, also
  after a kill, because a killed test run cannot run its teardown. On SIGINT,
  SIGTERM, SIGHUP or SIGQUIT, Fallow ends the companions and then deletes
  their directories. A lock file next to the directory marks a live Fallow
  process. The next run deletes a directory whose lock is free, for example
  after a crash, a `SIGKILL`, or a file that Fallow could not delete. On Unix, only the owner can read the
  directory, and Fallow deletes only a directory whose lock file is a regular
  file of the same user.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | The plan, the run or inspect finished. Survivors do not fail a run. |
| `1` | `--min-score` / `mutation.minScore` is set and the score is lower, or `--min-coverage` / `mutation.minCoverage` is set and mutant coverage is lower. Also when `--fail-on-regression` is set with `--compare`, and this run no longer detects a mutant that the saved report detects (see Regression gate). |
| `2` | Invalid input or an execution error: a dirty worktree without `--allow-dirty`, a cache directory that hides project files, a missing runtime or runner, a companion file with a wrong digest, an invalid verdict document, `--typecheck` without a type-aware companion, a run in which baseline failures leave each mutant without a test result, a run with a minimum whose tests lost a resource of the host (`FALLOW_MUTATION_UNRELIABLE_BASELINE`, see Baseline failures), a run path that fails the self-check (see Run-path self-check), a `--resume` journal of other inputs (`FALLOW_MUTATION_RESUME_MISMATCH`), a `--kill-matrix-for` run in which no target selects a test of the dry run (`FALLOW_MUTATION_TARGET_UNMATCHED`), a `--kill-matrix-for` test ID target that names a duplicate test ID (`FALLOW_MUTATION_TARGET_DUPLICATE_TEST_ID`), a `--recheck` with a changed source file, an unknown mutant id or no open task (see Recheck), a `--compare` with a saved report or a run that is not complete, or a regression gate without a verdict (`FALLOW_MUTATION_COMPARE_INCOMPLETE`, see Compare), a replay of a stale mutant, a runner with no replay, or a replay companion that fails (see Replay), `--reach-selection` with `--no-cache`, or a `--reach-selection check` run in which a dropped test file covers a mutant (a defect of the selection, with a `reach-selection-violation` issue, see Reach selection). |
| `128 + signal` | SIGINT, SIGTERM, SIGHUP or SIGQUIT stopped the run (`130` for SIGINT). A run that a signal stops during the mutant runs prints the report of the finished mutants, with the completion `partial` and the reason `interrupted`. Each mutant whose run did not end before the signal is `pending`, and `--resume` continues the run from its journal. The signal also ends the end-of-run worktree check, so the report also has the reason `worktree-unchecked`. A second signal ends the run at once, without the report. A run with `--compare` is not complete after a signal, so it prints no report. A run that a signal stops earlier prints no report and no error. |

The `exit_code` of the JSON report is the exit code of the process, also when
a run that fails with code `2` or that a signal stops writes a report. The
report on stdout, the `-o` file and `last-report.json` have the same value.
When the `-o` file cannot be written, the command exits `2`, and
`last-report.json` has that code. A signal that arrives after the command
decided the exit code does not change it: the command writes the rest of its
report and ends with that code. A second signal, or 10 seconds without the end
of the write, ends the process with the code of the signal.

Each flag wins over its config key, and both minimums use percent (0 to 100).
A run with a minimum writes the results into the report as
`gate_outcomes["mutation-min-score"]` and
`gate_outcomes["mutation-min-coverage"]`, and exit code `1` reads those entries
(see [Gate](#gate)). A run in which no mutant has a test result has no score,
so `mutation-min-score` reports `skipped` and exits `0` when it has no baseline
failure and no `unproven-kill` error. With an `unproven-kill` error, the gate
compares 0%. When that run has `no_coverage` mutants, `summary.coverage` is `0`, so
a positive `--min-coverage` or `mutation.minCoverage` fails with exit code `1`.
When no mutant is covered or unreached, `summary.coverage` is `null` and
`mutation-min-coverage` reports `skipped`.

A run in which baseline failures leave each mutant without a test result
exits `2` with `FALLOW_MUTATION_BASELINE_FAILED`, the same code as a dry run
that fails outside each test file. The failed tests cannot detect a mutant,
so the run measured nothing.

- A mutant has a test result when it is `killed`, `timeout`, `survived`,
  `flaky` or `not_killed_by_target`. A run with only `runtime_error`, `compile_error` and
  `no_coverage` mutants and a baseline failure exits `2`.
- A `pending` mutant keeps the exit code at `0`. The time budget,
  `--mutant-time-cap`, `--max-mutants` or `--mutants-per-line` stopped that run, so the baseline
  failure is not the cause. The completion is `partial`.
- The error names the first baseline failure and the first line of its
  message.
- The run always saves the full report to
  `<cache dir>/mutation/last-report.json`, and to the `-o` file when `-o`
  is given. The `help` field of the error gives these paths.
- With `--format json`, stdout gets the error envelope. When the run cannot
  save `last-report.json` and has no `-o`, stdout gets the report, so the
  data stays available, and the error goes to stderr.
- The human output prints the report and then the error on stderr.
- This check uses the statuses before `--verdicts`. An `equivalent`
  verdict for a survivor does not change the exit code to `2`. The
  `--min-score` check uses the statuses after the verdicts.
- `fallow_mutation_runner::mutation::baseline_blocked_run_error` gives the same error
  to a caller of the programmatic API. MCP does not run mutants.

## Mutant limit

`--max-mutants N` limits the run to the covered mutants. The plan applies
the limit in rank order before the dry run, so the plan cannot know the
coverage. The scheduler corrects this after the dry run:

- A planned mutant that a dry-run test covers keeps its place.
- A planned mutant that no dry-run test covers is `no_coverage` and does not
  use the limit.
- Each free place goes to the next covered `pending` mutant in rank order.
  That mutant runs and gets a normal status.
- `min(N, covered mutants)` mutants are inside the limit. Each of them gets
  a job or a result from the cache, so a run with the cache can execute
  fewer mutants. The covered mutants after the filled limit stay `pending`.
- A statically `no_coverage` mutant that the dry run hits (a static map
  miss) runs outside the limit.
- The completion has `mutant-limit` only when a covered mutant stays
  `pending`. When the limit leaves only `no_coverage` mutants, the limit cut
  nothing.

`--plan` runs no dry run, so its `planned` and `pending` dispositions are a
view before the coverage is known. A run can execute a mutant that the plan
shows as `pending`.

## Runner version check before a run

A run gets the runner version from the `ready` response of the companion.
It stops with `FALLOW_MUTATION_RUNNER_UNSUPPORTED` when the version is
outside the range of `crates/mutation-runner/mutation-runner-protocol.json`. `--plan` and
`fallow doctor` start no companion. They read the `package.json` of the
installed Vitest (`crates/mutation-runner/src/mutation/runner_version.rs`). The lookup
follows the Node resolution of the companion: the `node_modules` directory of
the project root, then the `node_modules` directory of each ancestor. It runs
no project code.

- The `mutation-plan` JSON has a `runner` object: `name`, `package`,
  `installed_version`, `supported_range`, `supported`, `message` and `help`.
  `supported` is false for a version outside the range and for a Vitest that
  is not installed. It is `null` for `node-test` and `bun-test`, because their
  range applies to the runtime that the run selects.
- The human plan prints a `Runner:` line and a `hint:` line only when the run
  starts a runner: the plan has a test file and a mutant.
- The plan exits 0 also when `supported` is false. A plan is not a run, and
  the exit code table promises 0 for a finished plan.
- `fallow doctor` has the advisory `mutation-runner` check, with the same
  message and help. It is skipped when `mutation.runner` does not select
  Vitest, the root `package.json` declares no Vitest, and the root
  `node_modules` holds no Vitest. The root install counts because a
  workspace package can declare a Vitest that the package manager installs
  at the root.

## Function scope

The changed-code scope mutates the added lines of the diff only. A change to
a parameter or a signature line holds no mutant, so the default scope can
select nothing for it. `--function-scope` (config key
`mutation.functionScope`) widens the scope:

- Each added line selects the whole function that holds it. A parameter line,
  a signature line and a body line all select the same function.
- The function is the innermost function that holds the first non-blank
  byte of the line. When no function holds it, the largest function that
  starts on the line counts, for example `export function f() {`. A line with
  no such function, for example a top-level `const`, selects its own mutants
  only.
- A mutant of a nested function is part of the outer function.
- The plan reads the function spans from the syntax tree. The `--operators`
  filter does not hide a function that holds no emitted mutant.
- The ranking still puts the mutants on added lines first, because the
  `in_diff` fact of a mutant is not widened.
- `--all` and positional paths do not use the option, and the flag is an
  error with them. `--recheck` does not accept the flag.

## Reverted changes

The opt-in operator `reverted-change` checks whether a test detects the
behavior change of each changed function. Its mutant replaces the body of a
changed function with the body at the base ref. A surviving mutant reports an
unprotected change, not a defect.

- The operator needs a changed scope with a git base ref
  (`--changed-since`). The base text is the text at the merge base of the
  base ref and `HEAD`, the same base as the diff. A scope from `--diff-file`,
  `--all` and positional paths have no base text. The `reverted_changes`
  section then has a `note` and no mutant.
- The plan pairs the functions of the head text and the base text by a name
  path, for example the class name, then the method name. A function without
  a stable name has no pair, so a change in an anonymous callback belongs to
  the innermost named function around it. A name path that occurs more than
  one time in a file has no pair. A renamed file reads its old path.
- A pair is changed when its text differs. The comparison ignores comments
  and the white space that cannot change the program. The text of string,
  template, regular expression and JSX literals stays as it is, and a line
  break that automatic semicolon insertion can read stays. The comparison
  leaves out the text of each paired inner function: a change in an inner
  function gives one mutant, for the inner function only, and the mutant of
  an outer function keeps the head text of its paired inner functions.
- A change that only removes lines selects the function too. The added-line
  filter of the changed scope does not apply to this operator.
- The mutant replaces the body only. A pair gives no mutant, and gets an
  entry in `reverted_changes.skipped`, when the parameter list
  (`signature-changed`), the function form (arrow or not), the `async` or
  the generator flag (`kind-changed`), the body form (`body-form-changed`, a
  concise head body with a block base body) or the directive prologue
  (`directives-changed`) differs, or when the head body is empty
  (`empty-body`). A block head body can take a concise base body as
  `return (expr);`.
- The instrumented file holds both bodies, one in each branch of the switch.
  A pair whose bodies hoist different `var` or function names to the
  function scope gets `hoisting-changed`, because such a name of one body
  would change the other body. A pair whose base body makes the head file
  fail to parse or fail the syntax checks, for example a private name or a
  `super()` call that the head class no longer allows, gets
  `base-does-not-fit`.
- The side-effect rule reads the base body too: a mutant whose base body
  calls a file system, child process, network or database sink is pruned
  unless the run passes `--allow-side-effects`.
- A component script block (Vue, Svelte, Astro) gives no mutant.
- `inspect`, `replay` and `--recheck` read the head text only, so they
  cannot rebuild a `reverted-change` mutant. A recheck does not select one
  and keeps its earlier result in the merged report.

The mutants stay outside the score. `summary`, `functions`, the
`mutation-min-score` gate, the per-line sample and the mutant limit leave
them out. The human `Survived` section, `fallow mutation tasks`, the export,
`--compare`, the kill matrix and the CI survivor findings do not count them
as weak tests. The mutants stay in `mutants`, and the
`reverted_changes` section of the report gives one entry for each changed
function with an `outcome`:

| Outcome | Meaning |
|---|---|
| `detected` | a test failed or timed out with the base body |
| `unprotected` | each test passed, and a recorded input gives a different result on the two bodies; `witness` of the mutant holds the input reference |
| `no_difference_found` | each test passed, and each recorded input gave the same result on both bodies; the change can be a refactor |
| `survived` | each test passed, and no replay decided the change; run with `--record-args values` |
| `compile_error` | the base body does not type-check in the head file (`--typecheck`) |
| `no_coverage` | no test file reaches the function |
| `inconclusive` | the mutant has no final result |

The witness search of `--record-args values` takes the `reverted-change`
survivors before the other survivors. When the replay of a survivor does not run
each recorded input, the survivor gets no witness, so its outcome is
`survived`, not `no_difference_found`. The search of a `reverted-change`
survivor runs each recorded input in the cache, not the first 3. An input
whose module load throws, or whose base body throws a `ReferenceError` for a
name that the head file no longer declares, is no witness: the search goes
on to the next input. Precision on real fix commits is not
measured yet, so the operator stays opt-in.

### Divergences

`--divergences` replays the recorded inputs of each changed function on its
base body and on its head body. It needs a changed scope,
`--operators reverted-change` and `--record-args values`. Without them the
run exits 2, and `--plan` refuses it. It is a flag only, because
`--record-args` is a flag only.

The base body runs in the head file, like each `reverted-change` mutant. The
rest of the file and each import stay at head. A divergence is therefore the
behavior change of this function alone. When the change also edits a
constant or a helper that the function reads, the real base revision can
give another result than the base body in the head file.

- Each `reverted-change` mutant runs, whatever its test result: a change that
  a test detects also lists its divergences. A pruned or pending mutant does
  not run.
- Each recorded input in the cache runs 3 times on each body, with the fixed
  clock and seed of the replay. The record pass keeps the first calls of each
  function, so an input that only a later test passes is not in the cache.
- An input is a divergence when each call of a side gives the same result and
  the two sides differ. These inputs count in `inputs_unstable` and are never
  a divergence:
  - the calls of one side differ, or a call does not end before the call
    timeout;
  - the module load throws, or the export is not a function, so no body ran;
  - the base body throws a `ReferenceError` for an undeclared name that the
    head body does not throw. The base body then reads a name that the head
    file no longer declares, for example a helper that the change removed.
    With `--typecheck`, the mutant of such a change is `compile_error`.
- A divergence is a behavior change, not a defect: an intended change
  diverges too. Read `outcome` next to it. An `unprotected` change with a
  divergence is a behavior change that no test pins.
- The run replays at most 50 changed functions, in report order. A function
  gets the replay fields only when each of its recorded inputs ran, also
  when the time budget ends first.
- The replay needs the inputs of this run. When the run cannot write its
  recording to the cache, no change gets the replay fields and the witness
  search does not run.
- The score, the exit codes and `schema_version` do not change.

Each entry of `reverted_changes.changes` then has these fields:

| Field | Meaning |
|---|---|
| `divergences` | each recorded input with another result, by `input_id`: `input_id`, `export`, `base` and `head` |
| `inputs_replayed` | the recorded inputs that ran on both bodies |
| `inputs_unstable` | the recorded inputs without a comparable result |

`base` and `head` have `outcome` (`returned`, `threw`, `timed_out` or
`not_callable`), `value` in the replay encoding with sorted keys, and `text`.
When the calls of a side give different display texts, `text` is the
canonical value, so a repeat run gives the same bytes. The values come
from project code, so keep the report local when the inputs are private.

## Mutants per line

`--mutants-per-line N` (config key `mutation.mutantsPerLine`) keeps at most
`N` planned mutants on each source line. The flag wins over the config key.
`N` must be at least 1.

- The plan makes the choice, before the dry run and before `--max-mutants`.
  The result cache does not change it.
- A line keeps non-logger mutants ahead of structured logger noise
  (`in_logger_call: true`), then keeps mutants in this operator order:
  `relational-operator`,
  `negate-condition`, `arithmetic-operator`, `logical-operator`,
  `unary-operator`, `update-operator`, `return-value`, `removed-call`,
  `optional-chaining`, `boolean-literal`, `string-literal`, `regex-literal`
  and `removed-chain-link`, then the opt-in operators `method-expression`,
  `call-expression`, `throw-statement`, `switch-case`, `nullish-fallback`,
  `regex-assertion`,
  `regex-constructor`, `array-literal`, `object-literal` and
  `block-statement`.
- Mutants of the same operator on one line keep the order of a SHA-256 hash
  of the mutant id. A second run on the same code keeps the same mutants.
- Each mutant that the limit leaves out is `pending` with
  `pending_reason: "sampled-out"`. The run never executes it. `--plan` shows
  the same mutant as `pending` with the same `pending_reason`.
- A left-out mutant that no dry-run test covers is `no_coverage`, so the
  coverage does not depend on the limit. The coverage counts the other
  left-out mutants as covered.
- `summary.sampled_out` and `plan.counts.sampled_out` give the number of
  left-out mutants. They are part of the `pending` count. A left-out mutant
  that becomes `no_coverage` is in `plan.counts.sampled_out`, but not in
  `summary.sampled_out`. To count the `pending` mutants that the mutant limit
  stopped, subtract `sampled_out` from `pending`.
- The completion is `partial` with the reason `sampled-out` when a left-out
  mutant stays `pending`.
- `--recheck` does not accept the flag, and a run of selected mutant ids never
  samples, also through the API.

## Score and coverage

- `summary.score` covers the executed mutants only:
  `score = (killed + timeout) / (killed + timeout + survived)`.
- `summary.coverage` reports the unreached mutants apart:
  `coverage = covered / (covered + no_coverage)` over the whole plan.
  `covered` counts each executed mutant (`killed`, `timeout`, `survived`,
  `runtime_error`, `flaky`, `compile_error`, `not_killed_by_target`) with a
  covering test. It also counts each `compile_error` mutant that
  `--typecheck=all` rejected before its tests, and each
  `pending` mutant
  that a passing dry-run test covers. The dry run loads each mutant of the
  plan, also a mutant after the `--max-mutants` limit. A test covers a
  mutant when it hits the mutant, or when its file loads the module of a
  mutant that the module load hits. A static import path alone is not a
  cover. When a module loads at collection time in one test file and inside
  a test of another file (for example through a dynamic `import()`), the
  mutant is static and runs the tests of both files. A `pending` mutant that no dry-run test covers is `no_coverage`.
  A run that `--max-mutants` caps therefore reports the coverage and the
  `no_coverage` mutants of the full run.
- `no_coverage` never enters the score. A capped run of 200
  mutants in a project with 20000 unreached mutants still gets a score that
  describes the 200 tested mutants.
- `pending`, `equivalent`, `flaky`, `runtime_error`, `pruned`,
  `compile_error` and `not_killed_by_target` mutants never count in the
  score. `equivalent` mutants and `pruned` mutants other than `ignored-static`
  never count in the coverage; `ignored-static` mutants stay counted as covered
  because the dry run proved test reach.
- Both values are fractions from 0 to 1 in JSON. `--min-score`,
  `mutation.minScore`, `--min-coverage`, and `mutation.minCoverage` use
  percent.
- `--min-coverage` and `mutation.minCoverage` compare `summary.coverage * 100`
  against the minimum and emit `gate_outcomes["mutation-min-coverage"]`. The
  gate applies to both capped (`--max-mutants`) and uncapped runs because
  `summary.coverage` measures the full plan. When no mutant is covered or
  unreached, `summary.coverage` is `null` and the gate reports `skipped`.
  `--min-coverage` conflicts with `--recheck`, and `--recheck` ignores
  `mutation.minCoverage`.
- A `timeout` mutant counts as detected. Its `timeout_cause` tells what
  stopped the run that gave the status (issue #5994):
  - `loop_check`: the loop check of the mutant switch stopped a test. The
    check reads the CPU time of the test thread, so load from other
    processes on the host does not move it (see Timeouts).
  - `clock`: a wall clock stopped the run: the test timeout of the runner,
    the watchdog, or a loop check on a runtime with no thread CPU clock.
    Host load can cause such a timeout.
  A retried timeout has the cause of its retry. A report from an older
  version has no field.
- `summary.clock_timeouts` counts the `timeout` mutants with the cause
  `clock`. They stay in the score. The human score line adds the count and
  the score points that they give, for example
  `timeout 2 (1 by the clock, 25.0 points of the score)`. The score falls
  by these points when each clock timeout is a survivor.
- Only `completion.status: "complete"` makes an empty survivor list
  conclusive.
- The runner can leave out a static test file, for example a test that only
  a second Vitest config includes. The tests of that file never run. The
  `errors` entry `test-files-not-discovered` names each such file, and the
  completion is `partial` (`test-files-not-discovered`). A survivor or a
  `no_coverage` mutant that such a file reaches is then not proof of a
  test gap.
- Two tests of one file can have the same full name, for example
  `test.each` with a title that has no placeholder. The runner keeps the
  first test ID as it is and numbers the next ones in report order
  (`name (2)`). A change in the report order moves the numbers, so the kills
  and survivors of these IDs are not reliable. Only tests that ran count: a
  skipped or todo twin gives no evidence, so it makes no duplicate. A file
  that an unhandled error excludes reports no duplicate. The `errors` entry
  `duplicate-test-ids` names the IDs, and the human output shows it as a
  warning. The run does not stop, and the verdicts of the other tests stay
  valid. Give each test a unique title to remove the warning.
- The `low-signal-test` rule gives each finding the test ID of this rule,
  from the source (`crates/extract/src/test_signals/names.rs`). The
  fixture `tools/mutation-runner/test/fixtures/vitest-basic/names/low-signal-ids.json`
  holds the IDs of a real Vitest run. The runner tests and the fallow-extract
  tests both check against it, so a change of the naming rule must change
  both sides.
- A test file can leave a test out of the run, for example with `it.skip`.
  Such a test runs no assertion, so it cannot kill a mutant. The run warns
  about these tests in each runner test file that the diff of the
  changed-code scope changes. A file counts when the diff adds, changes or
  removes a line in it, also when it reaches no changed source. A deleted
  file has no test. A scan of the syntax tree finds the tests, so a change
  to the tests alone starts no runner and no companion. A run without a
  diff scope (`--all` or paths) gives no such warning, and `--plan` does not
  print it.
- The scan recognizes `it`, `test`, `describe` and `suite` with `.skip` or
  `.todo`, also after `.concurrent`, `.sequential` or `.shuffle`. It
  recognizes `xit`, `xtest` and `xdescribe`. It recognizes the `node:test`
  options `{ skip: true }` and `{ todo: true }`, and a non-empty string
  value of either key. The last write to a key wins, as in an object
  literal. A condition that the run decides, such as `it.skipIf(flag)`,
  `{ skip: process.env.CI }`, or a spread or a computed key after the last
  literal write, is not a skipped test. A spread before the last literal
  write does not matter.
  A call such as `t.skip()` inside a test is not recognized.
- The `errors` entry `skipped-tests` names up to ten of these tests with
  file, line and name. The name is present when the first argument is a
  string literal. The human output shows the entry as a warning. The run
  does not stop, and the completion and the exit code do not change. Run
  each test or remove it to remove the warning.
- The `node-test` and `bun-test` adapters find test files with the default
  patterns of the runner. These glob patterns do not go into a dot
  directory, such as `.github/`. Fallow therefore sends the static test files
  in `init.options.extra_test_files`. The adapter adds each file that exists,
  is not in `node_modules` or `.git`, and matches a default pattern when its
  directory names have no leading dot. A static test file that the adapter
  does not add stays a `test-files-not-discovered` error. The Vitest adapter
  does not get this list, because Vitest has its own `include` setting.
- A run with reach selection gives the companion a copy with only entry
  probes of each reached file that has no mutant. Fallow names these files
  in `init.options.probe_only_files`. The run reads no loaded path of them,
  so the Vitest adapter keeps their copies in the transform cache of the run
  directory, with a hash of the copy in the cache key. Each other copy that
  the overlay serves stays out of the cache.
- A `partial` completion does not change the exit code. The run exits `0`,
  or `1` when the score is under `--min-score`, or `2` when baseline
  failures leave each mutant without a test result (see Exit codes).

## Redundant test candidates

`--kill-matrix` records which tests kill each mutant. It runs all covering tests with bail disabled, which can increase execution time.

```bash
fallow mutation --all --kill-matrix --format json --quiet
```

The report separates matrix evidence from mutation completion. Normal mode reports unavailable evidence with the reason `kill-matrix-disabled`.
With `--kill-matrix`, incomplete matrix evidence produces no redundant test candidates. With `--kill-matrix-for`, only the tests of complete targets can be candidates. Check the status and reasons before you review tests.

`kills` and `unique_kills` are arrays of mutant IDs.
A unique kill belongs to one test only. Individual subsumers kill every mutant that the candidate kills.
A candidate can also have collective coverage: other tests together kill all its mutants without one individual subsumer.

Review each candidate separately. Equal kill sets can make both tests candidates, so removing both can remove the remaining protection.
The evidence describes observed mutants only. A candidate does not prove that you can safely remove the test.

The report lists tests with runtime coverage and no observed kills separately. Zero kills do not prove that a test has no assertions.
Survivors and timeouts do not count as kills. Baseline-failing tests do not qualify as candidates or subsumers.

Sole-file notes describe observed runtime coverage of instrumented files. Public-export notes use static test-file reach, which does not prove per-test export coverage.

The `mutation` and `mutation-inspect` JSON envelopes use schema version `"2"`. The `mutation-plan` and `mutation-tasks` envelopes and the verdict document use schema version `"1"`.

The `kill_matrix` object has these fields:

| Field | Meaning |
|---|---|
| `status` | `complete`, `incomplete`, or `unavailable`, separate from mutation completion. |
| `reasons` | Evidence limitations, such as `kill-matrix-disabled`, `incomplete-mutant-results`, `baseline-failure`, `partial-mutation-run`, `missing-test-file-metadata`, or `unmatched-target`. |
| `tests` | Entries with `test_id`, `file`, `kills`, `unique_kills`, `subsuming_tests`, and `notes`. In target mode, also `target_only_kills`. |
| `candidates` | Test IDs whose observed kill sets other tests cover. |
| `coverage_without_kills` | Test IDs with runtime coverage and no observed kills. |
| `targets` | Only in target mode: each `--kill-matrix-for` target with the `test_ids` that it selects, and the `status` (`complete` or `incomplete`) and `reasons` of its own evidence. A target that selects no test is `incomplete` with the reason `unmatched-target`. |

Each mutant and attempt records `killing_tests` and `kill_matrix_complete`. The existing `killed_by` field keeps the first observed killer. Outside matrix mode, `killing_tests` is empty.

The result cache and outcome journal distinguish matrix mode from normal mode. Normal-mode results cannot supply complete matrix evidence.

Matrix mode does not add the other tests of the covering test files to the retry of a survivor. A survivor that normal mode kills in that retry can stay `survived` in matrix mode, so the two modes can give different scores.

### Named target tests

`--kill-matrix-for <target>` checks whether named tests are redundant. It does
not run the full kill matrix. Repeat the flag for each target. The flag and
`--kill-matrix` are exclusive.

```bash
fallow mutation src/math.ts --kill-matrix-for test/math.test.ts --format json --quiet
fallow mutation src/math.ts \
  --kill-matrix-for "test/math.test.ts::adds" \
  --kill-matrix-for "test/math.test.ts::adds again" --format json --quiet
```

- A target is a test file, which selects each test in the file, or a test ID
  (`file::name`), the same string as `kill_matrix.tests[].test_id`. Fallow
  removes a leading `./`, changes `\` to `/` in the file part, and makes an
  absolute path inside the root relative.
- The dry run runs the test files that reach the planned code, so the scope
  must include code that the target tests load. A target that selects no
  test of the dry run does not stop the run. Its entry in
  `kill_matrix.targets` has empty `test_ids`, the status `incomplete`, and
  the reason `unmatched-target`. One more reason tells why:

  | Reason | Meaning |
  |---|---|
  | `not-a-test-file` | The runner does not list the file of the target as a test file. |
  | `no-planned-code` | The runner lists the file, but the file reaches no planned code, so the dry run does not run it. A test that runs the code only in a child process, through a path that the plan cannot resolve, is an example (see "Child process coverage"). |

  With only `unmatched-target`, the dry run ran the file, but no test of the
  file has the target ID, or each test of the file has a duplicate ID.
- When no target selects a test, the run stops with exit `2`
  (`FALLOW_MUTATION_TARGET_UNMATCHED`). A run with one target stops in the
  same way. The message names each target and its reason. When the dry run
  runs the file of no target, the run stops before the dry run. This is also
  true when no test file reaches the planned code.
- A test ID target that names a duplicate test ID stops the run with exit
  `2` (`FALLOW_MUTATION_TARGET_DUPLICATE_TEST_ID`). The message names each
  such ID. A test file target drops the duplicate IDs and keeps its other
  tests. The `duplicate-test-ids` error above names the dropped IDs. A file
  whose tests are all duplicates is unmatched, as a file with no test is.
- A mutant that no target test covers in the dry run does not run. It is
  `pruned` with `prune_reason: "no-target-coverage"`. It does not count in
  the score, the coverage, or the `--max-mutants` limit. The score therefore
  describes only the mutants that the targets cover.
- Fallow runs each other mutant against its covering target tests, with bail
  disabled. A timeout or an error of the target run ends the attempt. The
  next step depends on the mode. `kill_matrix.target_mode` names the mode:

  | Mode | When no target kills the mutant | After a target kill | Retry |
  |---|---|---|---|
  | `target-first` (default) | The mutant is `not_killed_by_target`. No other test runs. | The other covering tests run fastest first, with bail. The first other test that fails stops that run. | Only a kill by exactly one target test and no other test: a unique kill. |
  | `full` (`--kill-matrix-full`) | The other covering tests run with bail, as after a kill. | As in `target-first`. | As in normal mode: each timeout, and each survivor except a static survivor that ran each covering test. A target kill gets no retry. |

- `not_killed_by_target` is a final status of the `target-first` mode. It
  answers the question of the mode: no target test kills the mutant. It
  gives no answer about the other tests, which can kill the mutant or let it
  survive. Its evidence is complete, because the target run gave an exact
  result for each target test. A run in which each mutant has a final
  status, `not_killed_by_target` included, is `complete`.
- The `target-first` mode has no score. No mutant can be `survived` in this
  mode, so a score would always be 100%. `summary.score` and the score of
  each function are `null`, and the human and CI reports show no score.
  `--min-score` with the `target-first` mode exits `2`
  (`FALLOW_INVALID_MUTATION_OPTIONS`), and the message names
  `--kill-matrix-full`. A `mutation.minScore` in the config does not stop
  the run: the gate gets no score and is `skipped`. Use
  `--kill-matrix-full` for a score.
- In the `target-first` mode, the retry of a unique kill must kill the
  mutant again with the same tests. A retry that does not kill the mutant,
  or that kills it with other tests, makes the mutant `flaky`, and its
  evidence becomes incomplete. For example, an other test that passes in the
  first run and fails in the retry would make the kill shared in one run and
  unique in the other. The journal records a confirmed unique kill, so
  `--resume` does not retry it again.
- In the `full` mode, the mutant status has the same meaning as in normal
  mode: `killed` when any covering test kills the mutant.
- `killing_tests` of a mutant holds each target test that kills it, and the
  first other test that kills it. `kill_matrix_complete` is true when the
  target run gave an exact result for each target test and, after a target
  kill, the other run gave a final result. Each run holds only a part of the
  covering tests. A test can fail in such a run because it depends on the
  order of the tests. After a target kill, Fallow runs the target tests with
  no active mutant. When another test also kills the mutant, Fallow runs
  those other tests with no active mutant too. When a control run does not
  pass, the evidence of the mutant is incomplete.

Each entry of `kill_matrix.targets` has its own `status` and `reasons`. A
target is `incomplete` with the reason `incomplete-mutant-results` when one
of its tests covers a mutant with incomplete evidence. Only the tests of a
complete target can be candidates. One incomplete mutant therefore removes the
candidates of the targets that cover it, not of all targets. The top-level
`status` stays `incomplete` when any evidence is incomplete, so `candidates`
can be nonempty while `status` is `incomplete`.

A baseline failure (a test or a test file that fails with no active mutant)
gives a target the reason `baseline-failure` only when the failure can affect
the target:

- the failing test is a test of the target;
- the failing test, or a file error, is in the test file of a test of the
  target;
- the failing test failed a control run or the dry run of a restarted
  companion. It covers or kills a mutant that a test of the target covers or
  kills, or that mutant ran without it (`mutant_ids` of the failure).

A failure in the first dry run drops the coverage of the failing test. For
such a failure, only the test file can connect it to a target. Shared state
across test files, for example a global or a database, is outside this rule.
The human report names the failures of each target under its line.

When baseline failures are the only cause of a partial run, only the targets
with `baseline-failure` also get `partial-mutation-run`. Each other cause of
a partial run, for example the time budget, gives each target
`partial-mutation-run`. `missing-test-file-metadata` also applies to each
target.

A failing test gives no kill evidence. A passing test in the test file of a
baseline failure can share state with the failure. Neither test makes the kill
of a target test shared. This is also true for a test of another target. A
kill that only such tests also make stays in `unique_kills`, and the target
test is not a candidate. The `target_only_kills` of the target test do not
name such a test.

Each target test with coverage gets a row in `kill_matrix.tests`. Other tests
get no row.

| Field | Meaning in target mode |
|---|---|
| `kills` | The mutants that the test kills. |
| `unique_kills` | The kills that no other test kills, target or not. |
| `target_only_kills` | The kills that other target tests also kill and no other test kills. Each entry has `mutant_id` and the other `targets` that kill it. |
| `subsuming_tests` | Always empty. The note `subsumers-not-computed` says so, because bail hides the other killers. |

A target with kills and no `unique_kills` is a candidate. When the candidate
has `target_only_kills`, it stays redundant only while the suite keeps, for
each entry, one of the `targets` of that entry. A change that adds several
equal tests makes each of them a candidate. Keep one test of each shared
kill.

For deterministic tests, the two modes give the same `kills`, `unique_kills`
and `target_only_kills` for each target. Only the `target-first` mode
retries a unique kill, so a flaky test can make a unique kill `flaky` in
that mode and leave it unique in the `full` mode. The reasons for the
deterministic case:

- A mutant that no target test kills is in the `kills` of no target, so it
  can change no count of a target. The `target-first` mode skips only the
  other tests of such a mutant.
- After a target kill, both modes run the other tests with bail. Only the
  first other killer matters: one other killer is enough to make the kill
  shared, and a shared kill is in no `unique_kills` and no
  `target_only_kills`. With no other killer, each other test ran and passed,
  so the kill is unique or target-only in both modes.
- Both modes run the same test set for each mutant. Target mode never widens
  a retry to the whole test files, so the `full` mode does not add a test
  that the `target-first` mode does not run.

The evidence covers the planned mutants only. A test can have a unique kill
outside the scope of the run, for example outside the changed code. Use a
scope that holds each source file that the targets test.

The cache key and the journal header include the targets and the mode. A
normal or full matrix result never supplies target evidence, a result of one
target mode never supplies the other mode, and `--resume` with other targets
or another mode is a mismatch. The order of the targets does not matter.

## Timeouts

The dry run executes the instrumented code, which is slower than the
original code. The adapters therefore multiply the test timeout of a dry run
by `DRY_RUN_TIMEOUT_FACTOR` (3, in `adapters/common.mjs`):

- The Vitest adapter multiplies the `testTimeout` and `hookTimeout` of each
  project. A value of 0 stays 0, because Vitest reads 0 as no limit.
- The `bun test` adapter passes `--timeout` with 3 times the Bun default of
  5 seconds. Bun reads no default timeout from `bunfig.toml`.
- The `node:test` adapter sets no run timeout in a dry run, so only the
  timeouts in the test files apply.

A timeout that a test file sets on one test stays as it is in each adapter.

Each mutant run has two time limits:

- `timeout_ms` is `1.5` times the dry-run time of the covering tests, plus
  5 seconds. The runner gets it as the test timeout. The watchdog of the
  companion waits `timeout_ms`, the setup time of the covering test files,
  and 2 seconds. When the watchdog fires, Fallow stops the companion, starts
  a new one, and dry-runs again.
- `loop_budget_ms` is `1.5` times the same dry-run time, plus 500 ms. It is
  part of the `run` request. The Vitest, `node:test`, and `bun test` adapters
  check it. The fixed 500 ms also covers CPU work that the dry run did not
  measure for the covering tests. An example is a fixture that an earlier
  test of the file prepared in the dry run: the mutant run of the covering
  test alone prepares it again. With a fixed part of 100 ms, such a mutant
  with no change in behavior became a final `timeout` (issue #6075).

A synchronous endless loop blocks the test worker, so the test timeout of
the runner cannot stop it. In a mutant run, each instrumented site calls the
mutant switch on each evaluation. The switch counts these calls inside a
test. At every 128th call, it compares the CPU time of the tests of the file
so far with `loop_budget_ms`. The CPU time is the time that the test thread
works between `beforeEach` and `afterEach` of the tests of the run. When the
time is more, the switch throws an error, and the adapter reports the test
as a `timeout` with `loop_timeout: true` in the `run_result`. The companion
stays alive, so the next mutant needs no new companion and no new dry run.

- The switch reads the CPU time of the test thread
  (`process.threadCpuUsage`). A test that waits uses no CPU time, load from
  other processes on the host does not count, and fake timers in a test do
  not move the clock. A runtime without `process.threadCpuUsage` (Node
  before 22.19 and 23.9, or browser mode) uses the wall time. Its loop
  timeout has no `loop_timeout` flag, so it never settles at once. It gets
  the load check, and the retry when the load check does not settle it.
- A loop through code with no instrumented site, such as test code or a
  dependency, still waits for the watchdog. So does a loop outside a test:
  at module scope (each static mutant), or in a `beforeAll` or `afterAll`
  hook.
- A `catch` block of the project can catch the error. The loop then
  continues, the switch throws again after 128 more calls, and an
  endless loop that catches each error waits for the watchdog.
- The retry of a timeout doubles both limits. The retry of a survivor
  computes both limits from the time of its retry tests.
- A loop timeout on the thread CPU clock gets no retry when the covering
  tests take more than 0 ms and at most 200 ms in the dry run, so when
  `loop_budget_ms` is more than 500 ms and at most 800 ms. The budget is
  then at least four times the CPU time that the tests need, and host load
  does not use it. Each other timeout gets the load check.
- A loop timeout with bail stops the run before its other tests run. A
  test of another file can kill the same mutant, and the runner can order
  the files differently from run to run. After a loop timeout, the worker
  runs the tests that did not run, with the same mutant and limits. A kill
  of that run makes the mutant `killed`. Any other result keeps the loop
  timeout (issue #5528).

The load check runs after each other timeout of the first pass that has a
`run_result` (issue #5527). A test that waits (a promise that never
settles, a timer, an event that never comes) uses no CPU time, so the loop
budget cannot end it, and the test ends at `timeout_ms`. Host load alone can
also make a test pass `timeout_ms`. The check runs the same tests with no
active mutant on the same companion, at once, with the same `timeout_ms`
and with bail:

- When this control run passes in at most half of `timeout_ms`, the host
  runs these tests in half the time that the mutant run had, so the load at
  that moment does not explain the timeout. The timeout is then final and
  gets no retry.
- The control run measures the host, not the mutant. A mutant that makes a
  test slower but finite, by more than `timeout_ms`, is `timeout` where the
  doubled retry could give `killed`. Both count as detected.
- A slower control run, a control run that does not pass, and a control
  run with no result keep the doubled retry.
- A timeout from the watchdog gets no check, also when a new companion is
  ready after it. A fast control run does not show that the mutant run
  needed more than the watchdog time. It keeps the doubled retry.
- The retry phase runs no check: a retry is the last attempt of a mutant.
  After the time budget, a timeout gets no check and keeps its first
  status, as before.

A mutant that makes a test do much more work can also pass
`loop_budget_ms`. Its status is then `timeout` in place of `killed` or
`survived`. A `survived` mutant that becomes `timeout` raises the score.

## Retries

A `survived` or `timeout` result gets one retry in a new companion. Host
load can make a test time out, so a single timeout is not proof that the
tests detect the mutant. A loop timeout of short covering tests is the
exception (see [Timeouts](#timeouts)).

| First result | Retry result | Final status |
|---|---|---|
| `survived` | `survived` | `survived` |
| `survived` | `timeout` | `survived` |
| `timeout` | `timeout` | `timeout` |
| `timeout` | `killed` | `killed` (after confirmation when an error kill occurs under load) |
| `timeout` | `survived` | confirmation pass: `survived` on clean survival, `killed` on a new confirmation killer, else `flaky` |
| `survived` | `killed` by a test that the first run did not execute | `killed` (after confirmation when an error kill occurs under load) |
| `killed` (non-assertion error under load) | `killed` by the same test, or by an assertion failure | `killed` |
| `killed` (non-assertion error under load) | `killed` by an error of another test | one more run with the two killing tests: `killed` when one of them fails again, else `flaky` |
| `killed` by an error of a test that then fails without the mutant | any | the retry result, `flaky` for a `timeout` with no proof |
| any | `runtime_error` | `runtime_error` |
| any | other result | `flaky` |

- A `survived` result with a `timeout` retry stays `survived`. The first
  run finished all tests with the mutant active. Host load alone can make
  the retry time out, so the timeout is no proof that the tests detect the
  mutant. A `killed` retry of a survivor gives `flaky` when a test of the
  first run kills it. The exception is a kill in the runs of each `node:test`
  or `bun test` file alone after a shared process passed: that kill is `killed`
  (see "`node:test` and `bun test`").
  After a `node:test` first run in a unit, the retry alone decides.
- An unsettled first-pass `timeout` whose doubled-timeout retry returns
  `survived` runs a confirmation pass instead of becoming `flaky`
  (issue #6127). When the mutant has whole-file confirmation tests, the
  confirmation pass widens to those tests and keeps the timeout and loop
  budget at least doubled. A second clean survival confirms `survived` and
  lets the cache and journal store it. A kill by a new confirmation test is
  `killed` after its control check. A non-assertion `error` kill under load
  must also repeat in one more run. A timeout or a kill by a covering test
  that passed in the retry gives `flaky`. If the `--time-budget` deadline
  ends before the confirmation pass runs, the mutant keeps `survived` as an
  unretried result so the cache does not store it. A staged mutant that
  timed out before all covering tests ran stays `flaky` on a surviving
  retry.
- The retry of a survivor runs each passing test of the files of its
  covering tests, not only the covering tests (issue #3670). The per-test
  hits of the dry run name only the tests that execute the mutated code. A
  test can read a value that an earlier test of its file computed and
  cached, so the dry run gives that test no hit. The first run stays
  narrow, because most mutants are killed. A runner without `test_filter`
  already runs whole files, so its retry runs the same tests.
- A static mutant that survives gets no retry when its first run ran each
  covering test (issue #5607). Its first run already runs each test of the
  files that load its module, so the retry runs the same tests again in a
  new companion. That retry can give only `flaky`, never a new killer. Of
  135 such retries in saved reports, none changed the status, and on a
  large project one retry cost as much as the first run. When the
  companion dropped a covering test, the survivor keeps its retry. The
  result cache and the journal keep the survivor as final. A retry also ran
  in a new companion, but with the same reload rules, so it gave no second
  check of how the companion loads the mutated module.
- A kill in the retry by a test that the first run did not execute is no
  disagreement with the first run, so the status is `killed`. A test can
  fail in a run of part of its file because it depends on the order of the
  tests. Thus the scheduler keeps this kill only when the retry tests pass
  in a control run with no active mutant (one control run for each test
  set, the same memo as for a kill with no executed test). When the control
  run fails, the first run decides: the mutant stays `survived`, and the
  failed tests are baseline failures.
- The retry of a survivor stops at the first failing test, and that test
  decides the status. The companion runs the tests of each file in file
  order, so a new test can fail before a test of the first run. The result
  is then `killed`, also when the test of the first run would fail too.
  Before, such a pair of runs was `flaky`. The control run still guards the
  kill, and the mutant fails a test in both cases.
- `covering_tests` of a retried survivor stays the dry-run hits of the
  first run. It names the tests that reached the mutant and need an
  assertion. A kill by a test of the retry can thus name a `killed_by` test
  that is not in `covering_tests`.
- The retry of a `timeout` waits twice as long, and it doubles
  `loop_budget_ms`. Host load often lasts into the retry, and a real
  infinite loop still times out.
- The watchdog stops the companion. Before the retry, the retry
  companion runs the same tests with no active mutant (issue #5561). This
  control run can wait up to 8 times the doubled watchdog wait, but not past
  the `--time-budget` deadline. Its tests passed in the dry run, so it does
  not hang. When twice the window of its measured time is wider than the
  doubled window, the retry gets that window. The setup time of the retry
  is at least twice the time that the control run needed outside its tests.
  Thus a mutant that a test kills on a quiet host gets `killed` also on a
  host that is more than twice as slow.
  - A control run that gives no result, or that does not pass, keeps the
    doubled window.
  - The retry gets only the time budget that the control run left, and
    never less than the doubled window.
  - A runner with no hot switch reloads before a control run. When that
    reload restarts the companion, the worker runs no more control runs
    and keeps the doubled window.
  - The retry of a watchdog timeout runs as one job, also when the runner
    can split it over idle workers.
  - If the retry also gives no result, Fallow runs the same tests without
    the mutant. A pass confirms the timeout. If the control fails or cannot
    run, the mutant stays `pending` with `pending_reason` set to
    `clock-unconfirmed`. It does not enter the score or the cache.
- A worker failure gets one retry in an isolated worker. A test failure
  takes precedence over a worker failure. If the worker fails again,
  Fallow runs the tests without the mutant. If they pass, the mutant is
  `killed` with `failure_kind` set to `crash`. This kill counts in the
  score. Fallow excludes it from the result cache and the journal.
  If the control fails or cannot run, the mutant gets `runtime_error`
  with code `runner-host-failure`. The run is partial. This error alone
  does not change the exit code.
- An assertion `killed` result gets no retry. In repeated runs under host
  load, assertion kills stayed stable, and a retry of every kill doubles the
  run time. Under recent host load or timeouts (or after a slow run), a
  non-assertion `error` kill runs a fresh control check on the failing test
  (issue #6127). If the control run reproduces the failure, the scheduler
  marks that test as a baseline failure and reruns the remaining covering
  tests. When none remain, the mutant is `runtime_error` with an `errors[]`
  entry of the code `unproven-kill` (see below). The control run also
  has each earlier test of the file of the failing test that the mutant run
  had, because the test can depend on it. If the control run
  passes, the mutant runs again in a new companion so a transient error that
  does not repeat under the mutant becomes `flaky` instead of a cached
  `killed` verdict. The same rule applies to such a kill in the retry of a
  timeout or a survivor, also after a pass in a shared process. When the
  `--time-budget` deadline ends before the repeat of a retry kill, the kill
  does not count. The mutant keeps the status that it had before that kill.
- The test files of a run do not always finish in the same order. Thus two
  runs of one detected mutant can name different first killing tests (issue
  #7301). These rules decide the repeat of a non-assertion `error` kill:
  - A kill by the same first killing test is `killed`.
  - An assertion failure of another test is also `killed`, because an
    assertion kill needs no repeat.
  - For an `error` of another test, the mutant runs one more time with the
    two killing tests. A test can need an earlier test of its file, so the
    run also has each earlier test of these files. A runner without
    `test_filter` runs the whole files. The mutant is `killed` when one of
    the two tests fails again, or when a test fails with an assertion. An
    `error` kill in this run always gets a control run. Two unrelated
    transient errors do not repeat, so that mutant is `flaky`.
  - When the `--time-budget` deadline or a signal ends the retries before
    this run is complete, the mutant is `flaky`. The report keeps the two
    earlier runs in `attempts`, and the completion is `partial`.
  - In kill-matrix mode, the two runs must have the same killing tests, or
    the second run must be a kill by an assertion failure. Otherwise the
    mutant is `flaky`.
  - A target run of `--kill-matrix-for` must have the same killing tests.

  The added time is one confirmation pass for the mutants with two `error`
  kills by different tests. For each such mutant, the pass usually has one run
  of at most two test files, and one control run when that run ends in an
  `error` kill. When the control run fails, the mutant runs again without the
  failed test. The pass also starts its companions, and they dry-run these test
  files. A run without such a mutant has no added time.
- A first run executes only the covering tests, so a killing test can run
  without a test that ran before it in the dry run of its file. A test
  that depends on the state of that earlier test then fails with no active
  mutant (issue #6253). For such a kill, the scheduler runs the killing
  test alone with no active mutant. The memo gives each killing test at
  most one control run, so the check costs at most one run of one test for
  each distinct killing test. A test that passes alone needs no earlier
  test of its file, and the kill stays. When the test fails alone, the
  scheduler runs it after each earlier test of its file, with no active
  mutant, one time for each killing test. When it fails there too, it is a
  baseline failure, and the mutant runs again without it. A mutant with no
  other covering test is then `runtime_error` with an `errors[]` entry of the
  code `unproven-kill`. When the test passes after its earlier tests, the
  mutant runs again with the left-out earlier tests of the file, and that
  run decides the status. The test stays a covering test of each other
  mutant. A control run that times out or gives no result keeps the kill.
  The check needs no control run when each earlier test of the file ran.
  It does not apply to a runner that runs whole test files, or to the
  target runs of `--kill-matrix-for`. In kill-matrix mode it checks only
  the first killing test. The check also misses two cases, and such a kill
  stays: a test that passes alone but fails after only some of its earlier
  tests, and a file whose tests run concurrently, where the report order is
  not the run order.
- A test can throw because of the mutant, or because the host has no free
  network port. Both give a kill by an `error` (issue #7324). Such a kill is
  thus open until its killing test passes in a later control run. This run
  has no active mutant, and it has the earlier tests of the file, as in the
  dry run. One control run proves each open kill of its test file.
  - A worker does these control runs when it has no more jobs. It also does
    one between two mutant runs when a file has an open kill that is 10
    seconds old and gets one more. Such a control run starts only when its
    estimate keeps these runs below 5% of the worker time.
  - When an error comes from no test, the test file of the error must run
    without it. When the runner does not name the file, each file of the
    mutant run must do so.
  - When the killing test fails in the control run, the kill is no evidence,
    and the test is a baseline failure. The mutant runs again without the
    test, and that run decides the status. After the retries there is no
    more run, and a mutant can also have no other covering test. The mutant is
    then `runtime_error`, with one `errors[]` entry of the code
    `unproven-kill`. A mutant that another test also killed stays `killed`,
    and `killing_tests` names only the tests with a proof.
  - A control run can end without a result, for example because the companion
    stopped. It then repeats one time. When both give no result, the mutant
    runs again. When its second kill also gets no result, it has the entry
    `unproven-kill`.
  - The mutant of an `unproven-kill` entry is not in the score. For
    `--min-score`, it counts as a survivor, because no test detects it. Thus a
    gate does not pass because a flaky test took a mutant out of the score.
    The `observed_adjustment` of the gate entry gives the number of these
    mutants, and the human report shows it below the minimum. When each kill
    of a run is unproven, the gate compares 0%.
  - A mutant that `--mutant-time-cap` ran in stages can lose the kill that
    ended its stages. When the tests of these stages do not detect it again,
    it is `pending` with the reason `mutant-time-cap`.
  - The result cache does not store a kill without proof. When the
    `--time-budget` deadline or a signal comes before the control run, the
    mutant is `pending` with the reason `time-budget` or `interrupted`, and a
    later run does it again. `summary.unchecked_kills` gives the number of
    these mutants, and the human report shows it after the `pending` count.
    The first pass keeps time free for the control runs.
  - For an edit of `--mutants`, the control run is a dry run of the test file
    with no edit. When more than one test has the ID of the killing test, each
    test of the file must pass there. When only the run with the edit has the ID
    two times, `killed_by` is also `null`. An edit that survives its first run
    and has an `error` kill in its retry is `flaky` only after such a proof.
    When the test also fails with no edit, the edit is `runtime_error` with the
    entry `unproven-kill`.
  - A kill by an assertion failure, and a kill for which the runner gives no
    failure kind, get no such control run. A loss that starts and ends between
    two control runs is not seen.

  A short run gets one more run of each test file with an `error` kill, for
  each phase of the run. A longer run also gets the control runs between the
  mutant runs, inside the 5% limit.
- A retry starts only before the `--time-budget` deadline. A mutant that
  gets no retry keeps its first status, and the completion is `partial`
  (`time-budget`).
- The first pass starts the mutants with the lowest estimated test time
  first, also without `--time-budget`. The estimate is the sum of the
  dry-run times of the tests that cover the mutant. Thus a budget settles
  more mutants, and the widest mutants run last, when the run knows the most
  kills. Static mutants stay last. A worker whose companion dry-ran a share of the test files first
  takes the jobs of that share (see Baseline failures), so with more than
  one worker the start order follows this order only inside each share.
- With `--time-budget`, the first pass keeps time free for the retries of
  the survivors and timeouts that it found. Before each new mutant run, it
  adds these parts to the current time: the estimated retry time of each
  suspect (the measured run time, divided by `--concurrency` or by the
  suspect count when that count is smaller), the
  setup and dry-run time of the retry companions, and
  twice the mean run time. When the sum reaches the deadline, the next
  mutants stay `pending`. Thus a budgeted run confirms its survivors, the
  result cache stores them, and a repeat run with the same budget continues
  with the next mutants. A survivor that the deadline keeps from its retry
  is not stored, so a repeat run does it again. The reserve uses measured
  run times, so the
  first run of each worker starts without a reserve. A budget that is
  shorter than one wave of runs can still end before any retry.
  For a survivor, the reserve adds to its measured run time the dry-run
  time that the other tests of its files add to its retry. A timeout
  reserves twice its run time. The control run that confirms a kill by a
  new test is not in the reserve. When no time is left for it, the retry
  gets no result and the mutant keeps its first status. A `node:test`
  survivor of a shared process has no first status, so it is `pending`.
- A run that started before the deadline continues until its watchdog
  fires, so the command can end after the deadline. For a mutant run, the
  overrun is at most `timeout_ms` plus the setup time plus 2 seconds. For
  a timeout retry, it is at most twice `timeout_ms` and the setup time,
  plus 2 seconds. The measured window of the retry of a watchdog timeout
  ends at the deadline, so it does not make the overrun longer. A worker check stops at the deadline: its sets run with
  a new worker for each test file.
- `retried: true` on a mutant result marks a status from a first run and
  a retry. `unretried: true` marks a `survived` or `timeout` mutant that got
  no retry, because the time budget ended first. It also marks a doubtful
  `killed` mutant with no serial repeat. A static survivor with no
  retry has neither field.
- A retried mutant result has an `attempts` array: the first run, then the
  retry. Each entry has the `status` and the `duration_ms` of that run
  alone. A `killed` entry has `killed_by` and a `failure_kind`
  (`assertion`, `error`, `crash` or `timeout`). A `timeout` entry has the
  `failure_kind` `timeout`. A `runtime_error` entry has a `detail` with the
  first line of the reason. An entry has `watchdog: true` when the
  watchdog stopped that run before the runner gave a result. A test
  timeout of the runner has no `watchdog` field. A mutant without a retry,
  and a `cached` mutant, have no `attempts`. No fingerprint or baseline
  comparison uses the field.
- When the watchdog stopped a `timeout` mutant in each run, also in the
  retry with the doubled or measured window, the human output gives a `Watchdog:` line
  with the count. The control passed without the mutant. `timeout`
  and `killed` both count as detected, so the score does not change
  (issue #5561).
- A real infinite loop through instrumented code gets no retry when its
  covering tests take more than 0 ms and at most 200 ms. Else it gets the
  load check. Its retry costs twice `loop_budget_ms`, and it runs only when
  the load check does not settle the timeout. A retry of another infinite loop costs two more
  timeout windows.
- A `runtime_error` retry takes the mutant out of the score, also after a
  first `timeout`. The completion is then `partial` (`runtime-error`).
- A `killed` result after a retry reports the duration of the retry. Each
  other status keeps the duration of the first run.

### Serial repeat of doubtful kills

Parallel companions can share files, a database or a port. One companion can
then fail a test of another companion, and a mutant that no test detects
becomes `killed` (issue #7464). The control run usually passes, because the
collision is over when it starts. Thus one worker runs the doubtful kills again
after the retries, while no other companion works. A kill is doubtful in these
cases:

- An earlier run of the mutant passed.
- The killing test does not cover the mutant.
- Its killing test failed with no active mutant during the mutant runs.
- A test of the same file gave another kill that did not repeat, in the retries
  or in the serial repeat.
- It names no killing test, and the run has one of the two cases above.

| Kill | Repeat | Final status |
|---|---|---|
| each doubtful kill | `killed` by any test | `killed`, with the killing test of the repeat |
| after a pass | `survived` or `timeout` | `survived` |
| other | `survived` or `timeout` | `flaky` |
| each doubtful kill | `runtime_error` or `no_coverage` | the status of the repeat |
| each doubtful kill | `killed` by an `error` with no proof | as in [Retries](#retries): `runtime_error` or `pending` |
| after a pass | none, the time budget or a signal ended the run | `flaky` |
| other | none, the time budget or a signal ended the run | `killed`, with `unretried: true` |

- The repeat can remove a kill. It never adds one.
- The repeat of a kill after a pass, or by a test that does not cover the
  mutant, runs each test of the files of the covering tests. Each other repeat
  runs the covering tests. All repeats have twice the time limit.
- `attempts` has the repeat as its last entry.
- An `error` kill of a repeat needs its own control run, after the last repeat
  of its round. A test that fails there makes its other kills doubtful.
- A run without the repeat of each doubtful kill is `partial` (`time-budget`).
- The score does not count a `flaky` mutant. The score can thus stay above the
  score of a run with one companion. It is never above the score with the wrong
  kill.
- The result cache and the journal do not keep a kill that did not repeat. The
  journal loses a kill when it becomes doubtful, and gets it back after its
  repeat. A run that stops before the retries end keeps its other kills, and
  `--resume` does not know the doubts of that run.
- A run in which only one worker ran at a time has no repeat. A
  `--kill-matrix-for` run and the whole-file edits of `--mutants` have none
  either. A `cached` kill gets no repeat.
- The added time is one run for each doubtful kill, on one worker, and the start
  of a companion for each round. A round with an `error` kill also has one
  control run for each test file of these kills. A run with no doubtful kill has
  no added time. The time reserve of `--time-budget` does not include the
  repeats.
- The repeat does not find each wrong kill. When a covering test gives a wrong
  kill in the first run, the kill stays when no other signal exists. The signals
  are a failure of that test with no active mutant, and a kill of the same test
  file that did not repeat. When the tests share files and you need an exact
  score, use `--concurrency 1 --no-cache`. The cache can hold a wrong kill of an
  earlier parallel run.

### Retry scope

`--retry-scope` (config key `mutation.retryScope`) selects the tests of the
retry that confirms a survivor. The flag wins over the key.

| Scope | Retry tests of a survivor | Cost of the retry |
|---|---|---|
| `file` (default) | each passing test of the files of its covering tests | can be many times the first run |
| `covering` | the tests of its first run only, again in a fresh companion | about the first run |

The `covering` scope makes a survivor weaker evidence. Example: a test file
has two tests. The first test calls a function that computes a list and
keeps it in a module variable. The second test reads the kept list and
checks its content. The dry run gives the hit of the function only to the
first test, so the first run of a mutant of the list runs only the first
test, and that test does not check the content. The `file` retry also runs
the second test, and that test kills the mutant. The `covering` retry runs
the first test again, and the mutant stays `survived` (issue #3670).

Use `covering` when the time of a sweep counts more than each survivor, for
example to find the functions with the most survivors. Use `file` for a
result that a person acts on, and for a gate. A `covering` run can only add
survivors, so its score is a lower bound of the `file` score. A
`--min-score` threshold that you set on `file` runs can fail more often
with `covering`.

- The retry of a timeout and of a target kill does not change with the
  scope.
- A run with `covering` has the top-level field `retry_scope: "covering"`
  in the JSON report, and a `Retry scope:` line in the human output. A
  report without the field used `file`, also a report of an older version.
- With `--time-budget`, the reserve of the first pass uses the cost of the
  chosen scope. With `covering`, a survivor reserves its measured run time
  only, so more first runs fit in the budget.
- With `covering`, `timings.retry_wide_worker_ms` is zero.
- The result cache key of a survivor whose files hold other tests has the
  prefix `retry-covering:` in a `covering` run, so a narrow survivor never
  answers a run with the `file` scope. A mutant whose covering tests are
  each test of their files runs the same retry in each scope and keeps one
  key.
- The outcome journal records the scope. `--resume` refuses a journal of
  the other scope with `FALLOW_MUTATION_RESUME_MISMATCH`.
- `--compare` refuses a `covering` run against a saved report of the `file`
  scope with `FALLOW_MUTATION_COMPARE_RETRY_SCOPE`: a mutant that only a
  wider test detects would show as `regressed`.
- `--recheck` uses the scope of its own run. When the saved report has
  `retry_scope: "covering"` and the merged report carries a survivor of it,
  the merged report keeps the field. A recheck without `--mutant` runs each
  survivor again, so a recheck with `--retry-scope file` clears the field.
- `fallow mutation tasks` copies `retry_scope` from the report. With
  survivors, its text and Markdown output say that a test of the same file
  can already detect a survivor.
- `fallow mutation export` writes no scope: the open report format has no
  field for it.

### Mutant time cap

A mutant with thousands of covering tests costs minutes when it survives,
because a survivor runs each covering test. `--mutant-time-cap` (config key
`mutation.mutantTimeCap`) caps the measured test time of one mutant.

- The estimate of a mutant is 1.5 times the dry-run time of its covering
  tests and the setup time of their test files. Dry-run times grow with host
  load and with the worker count, so the cap does not decide on the
  estimate.
- The default is `3m`. A `--kill-matrix` run has no default cap, because a
  capped mutant gives no complete kill evidence; an explicit value still
  applies there. A `--kill-matrix-for` run has no cap. `off` turns the cap
  off. The flag wins over the key.
- A mutant whose estimate fits in the cap runs as before. A wider mutant runs
  its covering tests in stages on one worker, in its run order (the killers
  of the run first, then the fastest). The first stage is the test files of
  the first tests whose estimate fits in the cap, at least one file. Each
  next stage gets the cap time that is left, converted with the ratio of
  measured time to estimate of the stages that ran. A wider mutant does not
  split into parts.
- A kill in a stage is `killed`. A mutant that runs each covering test
  within the cap gets the status of a full run, also `survived`.
- When the measured time of the stages reaches the cap before each covering
  test ran, the mutant is `pending` with
  `pending_reason: "mutant-time-cap"`. It is never `survived`, because the
  tests after the cap did not run. `tests_run` gives the count of the tests
  that ran, `covering_tests` lists each covering test, `estimated_test_ms`
  gives the estimate, `time_cap_ms` gives the cap, and `duration_ms` gives
  the measured time. The mutant gets no retry, and the result cache and the
  resume journal do not store it. With `--kill-matrix`, a mutant that did not
  run each covering test has `kill_matrix_complete: false`.
- `summary.mutant_time_capped` counts these mutants. They are part of the
  `pending` count. The completion is `partial` with the reason
  `mutant-time-cap`, and the exit code stays `0`. A CI gate that must see
  each mutant reads `completion.status`.
- Each capped mutant costs up to the cap, so a run with `N` capped mutants
  needs up to `N` times the cap, divided by `--concurrency`, for them. Set a
  higher cap, or `off`, to give the wide mutants a final status.
- The prefix of a capped mutant depends on the kills that the run knows when
  the mutant starts. With more than one worker it can differ between two
  runs, so a capped mutant can be `killed` in one run and `pending` in the
  next. A capped kill is a real kill, and the result cache stores it.
- Each stage holds whole test files: the files of the first tests whose
  estimate fits in the time that is left, with each covering test of these
  files. The covering tests of a file never span two stages. Each stage runs
  in new test processes, and the run order is not the order of the tests in
  their file, so a stage with part of a file could run a test without an
  earlier test of its file. A test that depends on the state of that earlier
  test then fails with no active mutant (issue #6271).
- A timeout in a stage ends the stages. The timeout keeps its status, and its
  retry with the doubled timeout runs the tests that ran. A capped mutant
  whose tests that ran all failed in a control run is `pending` with the cap
  reason, not `no_coverage`.
- `--kill-matrix-for` ignores the cap, also an explicit value.
- The human report adds `(N over the mutant time cap)` to the `pending`
  count. `fallow mutation export` gives a capped mutant the text `Mutant time
  cap: R of C covering tests ran with no kill.`

### Measure the flaky rate

`scripts/mutation-flaky-rate.mjs` compares the saved reports of repeated runs
with the same scope:

```bash
fallow mutation --all --no-cache --root <project>
cp <project>/.fallow/mutation/last-report.json run-1.json
# Repeat for run-2.json and run-3.json, then:
node scripts/mutation-flaky-rate.mjs run-1.json run-2.json run-3.json
```

- `--no-cache` makes each run execute each mutant. A result from the result
  cache did not run: the script leaves it out of `compared`, and `cached`
  gives its count for each report.
- `compared` counts the mutants that each run executed.
- `unstable` counts the compared mutants with a different status between runs
  or a `flaky` status in one run.
- `score_flips` counts the unstable mutants that one run detected and another
  run did not. `timeout_flips` counts the score flips with a `timeout` in one
  run.
- Each count has a rate over `compared`.

## Test reach of no-coverage mutants and static survivors

Each `no_coverage` mutant has a `test_reach` object in the run report and in
the plan. It gives the static reason why no test covers the mutant. A
`survived` mutant with `static_mutant: true` in a value export declaration
also has the object in the run report. The other mutants do not have the
field. It never changes the score or the coverage.

A static mutant runs while a module loads. Each test that loads the module
covers it, so `covering_tests` can list hundreds of tests. For such a
survivor, `test_reach.tests` names the test files that reference the
export. A test in one of these files can assert the value. A static survivor
outside each value export declaration gets no `test_reach`: the file class
`none` gives no more facts than `covering_tests`.

- `reach` uses the classes of the `audit` test reach: `mocked-only`, `none`,
  `none-file`, `transitive` and `direct`. Treat the set as open.
- A mutant in the top-level statement that declares a value export gets the
  class of that export, and `export_name` names the export.
- A mutant outside each value export declaration gets the class of its file
  and has no `export_name`. The class is `none-file` when no test loads the
  file, `mocked-only` when no test loads the file and a mock explains an
  export of the file, and `none` when a test loads the file.
- `tests` lists the test files that name the export. For `direct`, these
  are the test files whose references a test covers. For `mocked-only`,
  these are the test files whose references a mock removed. The other
  classes have no `tests`. A `transitive` export has no list, because no
  test file names it: a test reaches it only through other modules.
- `mocked_targets` is present only for `mocked-only`. It lists the mocked
  modules.
- `fallow mutation tasks` and `fallow mutation inspect` copy the
  `test_reach` object of the report. The human output of the run, of
  `tasks` and of `inspect` shows the test files under a static survivor.
- A project with no test files gives `none-file` to each mutant.
- `direct` or `transitive` on a `no_coverage` mutant is not a conflict. The
  graph has a covered reference to the export, but no test ran the code of
  the mutant.

The plan classifies the exports of each instrumented file once, with
`module_graph::module_exports` (the per-file part of
`changed_exports_for_changed_paths`) and
`module_graph::classify_export_test_reach` (the per-export part of the `audit`
test reach). `ModuleGraph::test_entry_points_reaching` stays a separate query:
it names each test entry point that loads a file, with the mask of that test,
and the runner selects the tests from that list. `export_test_reach` reads
the shared profiles of the reachability index. It names only the test files
that reference the export, so it cannot give that list.

## Setup timeout

`--setup-timeout` (config key `mutation.setupTimeout`) limits the start, each
dry-run test file, and each reload of a runner process. The default is 2
minutes, and units from `ms` to `h` are valid. `--setup-timeout` wins over
`mutation.setupTimeout`.

- During a multi-file dry run, the companion emits a `dry_run_progress`
  notification after each completed test file. Each notification resets the
  stall timer to the setup timeout, so a healthy batch whose files each finish
  below the limit does not time out when the combined batch exceeds it. A
  single hung test file still fails at the limit.
- For the first runner process, a timeout stops the run with exit code 2 and
  `FALLOW_MUTATION_RUNNER_FAILED`, and the help names `--setup-timeout`.
- The dry run of a restarted runner process uses the same `--setup-timeout`
  per-file stall limit with per-file `dry_run_progress` resets.
- For a restarted runner process, the mutant is `runtime_error`, and its error
  names `--setup-timeout`. The run continues.
- A reload that passes the limit restarts the runner process.

## Baseline failures

`baseline_failures` lists the tests and test files that fail with no active
mutant. Their results decide no mutant status.

- A test that fails in the first dry run never covers a mutant. Its message
  is the first error of the test, in the shape that the next item describes.
- `--repeat-dry-run` (off by default) dry-runs the test files a second
  time, in new companions, before the mutant runs (issue #5994). The first
  dry run is then always fresh: the run reuses no stored dry run and adds no
  dry-run entry, because a test can read an input that changed since. The comparison reads the same
  facts that decide the jobs, so an excluded file, a file-level hit and a
  hit that the runner pools for a file count as in a normal run.
  - A test that passed in the first dry run and does not pass in the
    second, that gets a new duplicate id there, or that reaches other
    mutants there, is nondeterministic. It becomes a baseline failure, so
    no run path selects it: not the covering tests, not the whole-file
    retry of a survivor, and not the tests of a static mutant.
  - A runner that pools the hits of a file (Vitest with concurrent tests)
    gives each test of the file the same hits. A change of one such test
    then drops each test of the file. The mutants of these tests become
    `no_coverage`, never a kill that does not repeat.
  - A mutant that only one dry run reaches while a module loads is not
    static.
  - The kill matrix leaves out each such test, as each other baseline
    failure: a test whose result can change gives no kill evidence.
  - A test of a file that a dry run marks as incomplete keeps its hits.
  - A global error in the second dry run stops the run, as in the first.
    So does a `--kill-matrix-for` target that names a test id that only
    the second dry run duplicates.
  - The flag cannot run with `--reach-selection check` (or
    `mutation.reachSelection: check`), because the check compares the
    coverage that the flag changes. The run exits with code 2.
  - Each such message starts with `nondeterministic:`. A mutant that no
    covering test is left for is `no_coverage`. When the second dry run
    changes a fact, the run stores no reach record.
  - The flag costs one more dry run. It does nothing after the
    `--time-budget` deadline, and a second dry run that started before the
    deadline runs to its end.
  Use it before a score gate on a project with flaky tests, and to find
  the tests that make repeated runs differ (see Measure the flaky rate).
- A test that fails in a control run (see Run-path self-check) is also a
  baseline failure. Its message says that the test fails in a mutant run
  with no active mutant but passed in the dry run of its whole file. A test
  that depends on another test of its file gives this result.
- The message of a control-run failure keeps the first error of the test
  after that reason: the error name and message on the first line, then the
  stack frames of the project. The companion removes the frames of the
  runner, Node and dependencies, makes paths relative to the project, and
  removes color codes. The companion cuts the error at 4096 UTF-16 code
  units, and fallow keeps at most 8 KiB of it. The first line of the
  message, with the assertion, also goes into the
  `FALLOW_MUTATION_BASELINE_FAILED` error. The human footer shows the
  reason on the `Message:` line and the first line of the error on the
  `Error:` line. A companion that sends no error gives the reason only.
- Each restarted companion runs its own dry run. A covering test that does
  not pass there is a baseline failure of that companion, with the ids of the
  affected mutants in `mutant_ids`. The mutant runs with its other covering
  tests. A mutant with no covering test left does not run. It is `pending`
  with the reason `no-passing-test`, and `summary.no_passing_test` gives the
  number of these mutants. The completion is thus `partial`. **A gate compares
  only the mutants with a result, so it can pass although these mutants did not
  run.** When a test killed the mutant before, the mutant has the entry
  `unproven-kill` (see [Retries](#retries)). A survivor whose first run had each
  test stays `survived`. The message of the baseline failure says that the test
  did not pass in the dry run of a restarted companion, then gives the first error
  of the test from the first restarted companion that sent one. The error
  has the same shape and bounds as the error of a control-run failure, and
  the human footer splits it in the same way. A test that passes in the
  first dry run and fails after a restart can depend on state outside the
  test, for example a file or the process id of the runner.
- A runner with the `adopt` capability (Vitest) does no dry run in a
  restarted companion. The first dry run gives an index entry for each test,
  and a new companion takes the entries of the test files of its jobs with
  an `adopt` request. The passing tests also come from the first dry run. A companion that took a test has not shown
  that the test passes in it. So a kill or a timeout by a taken test counts
  only after a control run, with no active mutant, of the taken tests of the
  test files of the killing tests. A test that fails in that control run is
  a baseline failure of that companion, as above, and the mutant runs again
  with its other covering tests. The message then says that the test did
  not pass in a control run of a restarted companion that took it from the
  first dry run. `node:test` and `bun test` keep the dry run of each
  restarted companion.
- Parallel companions use the same project root and can share files or a
  database. Vitest's `fileParallelism: false` serializes tests inside each
  companion, but several companions can still run at once. Each Vitest
  companion runs one worker. The companion removes `VITEST_MAX_WORKERS` from
  its environment, so `--concurrency` sets the number of parallel tests. When
  a phase has more than one worker, restarted init and dry-run faults and
  baseline mismatches suggest `--concurrency 1` or `mutation.concurrency: 1`.
  Shared state is a possible cause; the report keeps the original error.
  Serial phases and the first companion's setup do not receive this hint.
- The first dry run divides the test files over up to `--concurrency`
  companions. The companions dry-run at the same time and take the files in
  batches from one queue, so a companion that ends its batch takes the next
  batch, and a companion with slow files does not decide the wall time. A
  batch holds files that are far apart in the sorted list, and the batches
  become smaller as the queue empties. The share of a companion is each file
  of its batches. Each companion keeps its share for the mutant runs. A worker first takes a job whose test files
  are all in the share of its companion. Then it takes a job that no share of
  another worker holds. It takes a job of another share only when that share
  holds more than one queued job, and it takes that job from the end of the
  queue. With `--concurrency 1`, one companion dry-runs each file.
- With the `adopt` capability, a mutant whose covering tests are in more
  than one test file can run on more than one worker. When a worker takes a
  job, the scheduler compares the estimated time of the job (1.5 times the
  dry-run time of its tests plus the setup time of their files) with the
  work of each worker if the job and the queue spread evenly. When the job
  is longer, and it is at least 2 s, the scheduler divides it into parts of
  whole test files with about equal time, one part for each share of work
  and at most one for each worker. The other parts go to the front of the
  queue. The parts give one result with the rules of one run: a kill in a
  part decides `killed`, and `killed_by` is the killing test with the
  smallest test id, so neither the part that ends first nor the measured
  test durations change it. The mutant is `survived` only when each part
  passes. A timeout, a runtime error or a pending part wins over a
  survivor. A part whose smallest test id comes after a known killer does
  not run. A kill-matrix run runs each part
  and keeps each killing test. `duration_ms` is the wall time from the split
  to the end of the last part. A static mutant splits only when the runner
  loads fresh modules for each run. A `--kill-matrix-for` job does not
  split. The survivor retry uses the same rule. The time reserve of a
  budget counts the split mutant one time, and the result cache key does not
  depend on the split. Each part keeps the timeout of the whole mutant.
- A mutant run stops at its first failing test, so the test order decides
  how many tests a kill needs. When a worker starts a job of the first pass,
  up to 3 of its covering tests move to the front: first the tests that
  killed other mutants of the same function in this run, then the tests that
  killed other mutants of the same file. More kills come first, then the
  smaller test id. The other tests keep their fastest-first order. The kills
  of the result cache and of a resumed run count from the start. When the
  job splits, the moved tests run first as a small probe part. The other
  parts start only when the probe does not kill the mutant, and after a
  kill they do not run. While a probe runs, an idle worker waits for its
  other parts, so they still run on more than one worker. The kill of each
  part counts at once. Vitest orders the test files of a run with its own
  sequencer: in each companion, the files that failed in an earlier run
  come first, then the slowest files. So with Vitest, the moved tests run
  first only in a probe part. A kill-matrix run
  and a `--kill-matrix-for` job keep the fastest-first order, and the retry
  phase keeps the order of the first run. The order changes no verdict: a
  survivor still runs each covering test. When more than one covering test
  kills a mutant, `killed_by` can name another of them than in an earlier
  version. With more than one worker, the kills that a job sees depend on
  which jobs ended first, so `killed_by` can then also differ between two
  runs of the same input.
- A fault of any companion in the first dry run stops the run, the same as a
  fault of the first companion.
- Companions that dry-run at the same time can fail on shared outside state,
  for example a port or a fixed file. After each share ended, a new
  companion dry-runs each test file with a failed test or an error again,
  and its result counts. An error outside each test file runs each file
  again. Only a failure that stays is a baseline failure.
- When a runner does not guarantee fresh modules for each test file
  (`fresh_modules_per_run: false`), the scheduler sends `reload` before and
  after each static mutant. Vitest with `isolate: false` returns `invalidate`
  for built-in Node pools (`forks`, `threads`, `vmForks`, `vmThreads`) and
  keeps the companion alive. Browser mode, custom pools, and custom sequencers
  with `isolate: false` still return `restart_required`. When a runner returns
  `restart_required`, the scheduler replaces the companion. Without a reusable
  test index, a replacement for such a mutant dry-runs only its covering test
  files, whereas other replacements dry-run all covering test files of the
  phase. A kept companion with a narrow dry run restarts when a later job
  needs a test file outside it.
- The dry run of a restarted companion uses `--setup-timeout` (2 minutes by
  default) as the per-file stall limit, reset after each completed test file
  by `dry_run_progress`. The time budget does not stop a dry run in progress,
  so a companion that hangs in its dry run can extend the run past the budget.
- A baseline failure makes the completion `partial` (`baseline-failure`).
- A run can lose a resource of the host while the mutants run (issue #7302).
  For example, tests that open many short network connections can use each
  free port of the host. Linux keeps the port of a closed connection for 60
  seconds, and the default range has 28,232 ports. Tests then fail with no
  active mutant.
  - A test contradicts the dry run when it fails with no active mutant,
    although it ran after the same tests of its file as in the dry run. A
    test that a control run lost for the same cause can be absent. A test
    that depends on the test order does not contradict the dry run: it fails
    only without an earlier test. A test whose ID more than one test has does
    not count.
  - A test counts only when it also passed a second time in one process of the
    runner, with or without a mutant. A test that never does this fails in
    each run of the project. For example, it creates a file and fails when the
    file exists. It stays a baseline failure only, so it does not stop a gate.
  - When 5 or more such tests contradict the dry run, the run is not reliable.
    The count is for the full run, not for one moment. The report then has an
    `errors[]` entry with the code `unreliable-baseline`, which gives the count
    and one example.
  - In such a run, a mutant that lost a covering test and that no other test
    detects is `runtime_error`, not `no_coverage`, `survived`,
    `not_killed_by_target` or `pruned`. Its `covering_tests` list the tests of
    the dry run. A mutant past a limit stays `pending`. A mutant stays
    `survived` when each covering test passed in one of its runs, also when a
    later retry lost a test.
  - In such a run, a mutant is also `runtime_error` when it has only `error`
    kills that no control run proves (see [Retries](#retries)). A control run can
    pass by chance while the host has almost no free port. A kill up to 60
    seconds before or after a control run that contradicts the dry run is
    thus not proven.
  - `baseline_failures[]` names each test that contradicts the dry run. The
    completion is thus `partial`, and `--compare` does not accept the report.
  - A run with a minimum score or a minimum coverage then exits `2` with
    `FALLOW_MUTATION_UNRELIABLE_BASELINE`. The `runtime_error` mutants are in
    neither value, so the values can be higher than the minimum without a
    reason. Each gate entry is `skipped`.
  - Without a minimum, or with `--report-only`, the run gets no error for the
    entry alone. When no mutant has a test result, the run exits `2` with
    `FALLOW_MUTATION_BASELINE_FAILED`, as in each other run.
  - **A run without this entry is not proof of a reliable run.** Fallow sees
    the problem only when control runs fail. When the tests lose the resource
    before 5 of them pass a second time, the run has only baseline failures.
    A kill by an assertion failure has no control run, so it can also come
    from this cause, with or without the entry.
  - Run again with a lower `--concurrency`. The tests then use fewer ports at
    the same time. This makes the problem less probable, but it does not
    exclude it. A single test file can also use all ports.
- A run in which baseline failures leave each mutant without a test
  result exits `2` (see Exit codes).

## Run-path self-check

The dry run selects whole test files. A mutant run selects the covering
tests by id, so it uses another path of the runner API. When a runner
release changes that path, each mutant run can fail with an error before a
test starts. An error outside a test kills a mutant, so each mutant looks
killed and the score is a false 100%. Vitest 4.0 had this fault.

A control run is a `run` request with `mutant_id: null`. The companion runs
the requested tests through the run path of a mutant run, with no active
mutant. A control run does not stop at the first failure, so it names each
covering test that fails. Its timeout is the timeout of the mutant job, and
at least `--setup-timeout`. The scheduler uses control runs in two places:

1. The self-check. After the dry run and before the first mutant job, the
   first companion runs the tests of the first job as a control run.
   When the tests of the first job are in the dry-run shares of more than
   one companion, each of these companions runs its own tests as a control
   run, at the same time, with the timeout of the whole job. The parts give
   one result: a fault, a timeout or a run with no executed test in any part
   stops the run as below, and the failed tests of all parts add up.
   - The control run passes when each requested test runs and passes, with
     no error.
   - When no test ran, the run path is broken. The run stops with exit
     code 2 and `FALLOW_MUTATION_RUNNER_FAILED`, and no mutant gets a
     status. The message says that the runner executes no tests in a mutant
     run. It names the runner and its version, and the help asks you to
     report it.
   - When tests ran and some of them failed, the run continues. Each failed
     test is a baseline failure, the same as a test that fails in the dry
     run: it covers no mutant. A mutant with no covering test left is
     `no_coverage`, or `runtime_error` when the run is not reliable (see
     Baseline failures). A failed test that ran without a test that passed
     before it in the dry run of its file is no baseline failure (issue
     #6262). It can depend on the state of that earlier test, so it stays
     a covering test, and the check of a kill in a run of part of a test
     file decides each of its kills. A run with `--kill-matrix-for`
     targets keeps such a test as a baseline failure, because a target run
     has no such check. When this leaves each mutant without a test result,
     the run exits `2` with `FALLOW_MUTATION_BASELINE_FAILED` (see Exit
     codes).
   - When tests ran and none failed, but the result is still not a pass
     (an error, or a requested test that did not run), the run stops with
     `FALLOW_MUTATION_RUNNER_FAILED`. The message says that the runner gives
     no trustworthy result in a mutant run.
   - When the control run times out, the run stops with
     `FALLOW_MUTATION_RUNNER_FAILED`. The message says that the self-check
     timed out, and the help names `--setup-timeout` and a less loaded host.
     A timeout is not reported as a broken run path.
   - Each case of a parameterized test (`it.each`, `describe.each`,
     `test.each`) and each `node:test` subtest is its own test id, so the
     self-check counts it once.
   - A lone UTF-16 surrogate in a test name becomes U+FFFD in the test id,
     because the protocol carries only well-formed text. Two names that then
     match get the ` (2)` suffix, as two equal names do.
   - The check needs no run when no job exists: no mutant is covered, or
     each covered mutant has a result from the cache. The check also needs
     no run when the time budget ended before it.
   - The check costs one run of the tests of one mutant. Its time is part of
     `timings.mutants_ms`.
   - The check runs only the tests of the first job. A test outside that set
     that depends on another test of its file can still kill a mutant. The
     check does not examine that kill again. A later control run can list
     such a test as a baseline failure after it killed a mutant earlier in
     the run.
   - With `--max-mutants`, a planned mutant whose covering tests the check
     drops becomes `no_coverage`. The jobs are built again after the check,
     so the next covered `pending` mutant takes the free place, the same as
     for a dry-run baseline failure. A mutant that becomes `no_coverage`
     during the mutant runs (see item 2) leaves its place free: the jobs
     already exist.
2. A kill with no executed test. A mutant run that executes no test and
   reports an error is `killed` only when the same tests pass in a control
   run.
   - A mutant that throws when its module loads gives this result. Its
     tests pass with no active mutant, so it stays `killed`, with no killer
     test.
   - When the control run does not pass, the mutant is `runtime_error`, and
     its `errors[]` entry gives the reason. The mutant gets no retry.
   - A test that ran and failed in such a control run is a baseline
     failure for the rest of the run. Each later mutant run leaves it out,
     and `mutant_ids` of the failure lists those mutants. A later mutant
     whose covering tests are all such failures is `no_coverage`, with no
     retry, the same as after a drop by the self-check.
   - The scheduler stores the control result of each test set for the run.
     Each distinct test set gets at most one control run, and the test set
     of the self-check gets none. A fault of the companion is not stored.
   - A control run that times out is stored for its test set. The mutant
     is `runtime_error` with no retry, and each later mutant of this kind
     with the same tests gets the same reason at once. A test set that
     hangs therefore costs one control run.
   - After the `--time-budget` deadline, a control run that has no stored
     result does not start, and the mutant is `pending`.

A control result is never a mutant result, so the result cache never stores
it.

## Runners

The companion has three runner adapters. The `mutation.runner` config key
selects one. The default `auto` reads the project in this order:

1. `vitest` in the root `package.json` dependencies selects Vitest.
2. Otherwise the test module that the most static test files import:
   `vitest` or `vite-plus/test`, `bun:test` or `node:test`. A tie goes to
   Vitest, then `bun test`.
3. Otherwise `vite-plus` in the root `package.json` dependencies selects
   Vitest. Vite+ runs Vitest through `vp test`, but a project can use Vite+
   only to build, lint or format, so the test imports come first.
4. Otherwise a `bunfig.toml`, `bun.lock` or `bun.lockb` at the root selects
   `bun test`.
5. Otherwise a `node --test` or `borp` command in a `package.json` script
   selects `node:test`.
6. Otherwise Vitest.

The analysis finds the test files of a project through its plugins, for
example a `vitest` dependency, and through the test commands in the
`package.json` scripts. When this gives no test file and `mutation.runner`
names a runner, the plan uses the test files that the runner runs at the
project root without file arguments:

- `node-test`: the default patterns of `node --test`, with each source file
  below a `test` directory.
- `bun-test`: the default patterns of `bun test`, inside the `[test] root`
  directory of `bunfig.toml`.
- `vitest`: the `include` of the selected `runnerConfig`, else of the Vitest
  or Vite config at the root, else the default `include` of Vitest.

These files are never added in the following cases:

- The analysis found a test file.
- A script names test files, also when `ignorePatterns` excludes them.
- Production mode is on, because it excludes the tests on purpose.
- The runner is `auto`, because `auto` names no runner.

When the plan has no test file, `no_test_files` is `true`, and the human
output names the settings that select the test files. The exit code stays 0,
because a project without tests is not an error. Set a `--min-coverage` above
0 to fail a run without tests.

| Runner | Config value | Versions | Runtime of the companion |
|---|---|---|---|
| Vitest | `vitest` | 4.1 to 5 | `node`, then `bun` |
| `node:test` | `node-test` | Node.js 22.23 to 26 | `node` |
| `bun test` | `bun-test` | Bun 1.4 and later 1.x releases | `bun` |

The companion refuses a runner version outside this range. The run exits
with code 2 and `FALLOW_MUTATION_RUNNER_UNSUPPORTED`. The message names the
installed version and the supported range. The help gives the install step
for the range. When the minimum version is not a `.0.0` release, the help
also says that a release of that major version is enough. For Vitest, the
help is:

```text
install vitest 4.1.0 or a later version below 6.0.0; a vitest 4.x release from 4.1.0 is in the range
```

Vitest 4.0 is not supported. It reads the test-id filter of a test
specification as a list of test lines. Each mutant run then fails with an
error, and each mutant looks killed. Vitest 4.1 added the test-id filter.

Bun 1.3 is not supported. Bun 1.3.0 to 1.3.9 write no JUnit report when
`--bail` is set, so a run gets no test results. Bun 1.3 also gives each
failed test the JUnit type `AssertionError`, so a runtime error looks like
an assertion failure. Bun 1.4 fixes both.

Node.js 22.18 to 22.22 are not supported for `node-test`. When a child
process of a test registers async loader hooks (for example
`node --import tsx child.js`), these versions run each CommonJS file that
the overlay hook serves in the CommonJS wrapper of the ESM loader. In that
wrapper, `require` cannot load JSON, `require.cache` is `undefined`, and a
loader such as tsx does not compile a required file. Node.js 22.23 has the
fix. The help of the refusal is:

```text
install node 22.23.0 or a later version below 27.0.0; a node 22.x release from 22.23.0 is in the range
```

`borp` is a test runner that runs `node:test`. The script parser reads the
test files of a `borp` command in the order of `borp` 1.0:

1. The positional arguments. A glob that starts with `!` excludes files.
2. Otherwise the glob of `-p` or `--pattern`.
3. Otherwise the default glob `**/*.test.{js,mjs,cjs,ts,mts,cts}`.

These files are test entry points, so the plan finds the static test files
of the project. The parser does not apply a `!` exclusion glob: a file that
the exclusion removes stays a test entry point when another glob matches it.
The parser does not read a `.borp.yaml` file. A project that sets its test
files in `.borp.yaml` and runs a bare `borp` command gets the default glob.

### Runner config

`--runner-config <path>` (or the `mutation.runnerConfig` config key) selects
the config file of the test runner. Use it for a project that keeps its
integration, UI or browser tests in a separate Vitest config, for example:

```bash
fallow mutation src/math.ts --runner-config vitest.integration.config.mjs
```

- The flag wins over the config key. `--config` is not this flag: it selects
  the Fallow config.
- A relative flag path resolves against the project root, then against the
  current directory. A relative config key path resolves against the project
  root.
- The file must exist inside the project root. Otherwise the run exits with
  code 2, `FALLOW_INVALID_MUTATION_OPTIONS` and the context
  `mutation.runnerConfig`.
- Only the Vitest adapter reads a config file. With the `node-test` or
  `bun-test` runner, a selected config exits with code 2.
- Without a selection, Vitest finds its config the usual way.
- The companion starts Vitest from the project root, as `vitest run` does
  there. The `root` and `test.root` of the config stay in effect. A relative
  root resolves against the project root. Test files, test ids and report
  paths stay relative to the project root, also when the Vitest root is a
  subdirectory.
- The selected config sets the test files that Vitest lists. A static test
  file of the plan that the selected config does not include stays visible as
  a `test-files-not-discovered` error, and the run is `partial`.

### Runner projects

`--runner-project <name>` (or the `mutation.runnerProjects` config key)
selects the Vitest projects of a run, as the Vitest `--project` flag does.
Repeat the flag for more projects. Use it for a root config that also holds
projects that the companion cannot instrument, for example:

```bash
fallow mutation src/math.ts --runner-project unit --runner-project api
```

- The companion gives the names to the `project` option of Vitest. Vitest
  keeps only the matching projects. A name can hold a `*` wildcard.
- A project that comes from a separate config file never gets the overlay
  plugin, so `init` fails with `config-load-failed` when the run uses such a
  project. A selection that leaves those projects out lets the inline
  projects of the same root config run.
- A selection that matches no project fails `init` with `config-load-failed`
  and the message of Vitest.
- The flag wins over the config key. The run trims the names, sorts them and
  removes duplicates. The result cache key and the resume journal hold the
  selection, so another selection never reuses a result and a resume with
  another selection is refused.
- Only the Vitest adapter has projects. With the `node-test` or `bun-test`
  runner, a selection exits with code 2, `FALLOW_INVALID_MUTATION_OPTIONS`
  and the context `mutation.runnerProjects`. An empty name exits with code 2
  too.
- A static test file of the plan that no selected project includes stays
  visible as a `test-files-not-discovered` error, and the run is `partial`.

`--runtime` takes a name or a file path. A bare name such as `node` or
`bun`, without a path separator, is a `PATH` lookup, as in a shell. A path
with a separator, such as `./bin/node`, is a file path. A relative file path
resolves against the working directory. On Unix, the `PATH` lookup skips a
file without an execute bit, as a shell does.

`--runtime` must name a runtime that the runner accepts. A Bun runtime for
`node-test`, or a Node runtime for `bun-test`, exits with code 2 and
`FALLOW_MUTATION_RUNTIME_NOT_FOUND`.

### Test environment

Each adapter gives the tests the environment variables that the native
runner command sets. Code that reads `NODE_ENV` then behaves as in a normal
test run.

| Runner | Variables | Source |
|---|---|---|
| Vitest | `TEST=true`, `VITEST=true`, `NODE_ENV=test` when it is not set | The adapter sets them as the `vitest` command does |
| `node:test` | None | `node --test` sets no `NODE_ENV` |
| `bun test` | `NODE_ENV=test` when it is not set | `bun test` sets it in each test process |

- The Vitest adapter calls `createVitest` directly and not the `vitest`
  command. Without these variables, Vite sets `NODE_ENV=development`, and
  the test workers inherit it.
- A `NODE_ENV` value of the environment wins, the same as with the Vitest
  CLI. For example, `NODE_ENV=production fallow mutation` runs the tests
  under `NODE_ENV=production`.
- Internal protocol detail: the companion applies the `options.env` values
  of the init request after these variables, so they win. The API sends an
  empty `options.env`.

### Vitest module loading

- A Vite plugin of the adapter serves the instrumented files to each
  `import` that the Vite module runner handles. The plugin gives each copy in
  the `load` hook, as if the copy were the file on disk. Each `transform`
  hook of Vite, Vitest and the project then runs on the copy, as with
  `vitest run`. For example, Vitest rewrites each `import.meta.env` read to
  the environment object that `vi.stubEnv` changes. When a project plugin
  with `enforce: "pre"` loads a mapped script file first, the plugin replaces
  the code of that file with the copy in its `transform` hook.
- A native `require`, for example through `createRequire(import.meta.url)`,
  does not go through Vite. The setup file of the adapter registers a
  synchronous module hook (`module.registerHooks`) in each worker, so that
  load also gets the instrumented file. The hook replaces only the files of
  the overlay, and it reports each served path in the test meta
  (`fallowLoaded`). The adapter adds these paths to the loaded set, so
  `unloaded_paths` stays correct.
- The adapter gives the overlay to each project with `project.provide`. A
  worker that runs more than one test file (`isolate: false`) registers the
  hook once.
- The hook needs Node 22.15 or later. On an older Node, and in browser mode,
  a native `require` loads the original file, and the path stays in
  `unloaded_paths`. A static `import` of the file is the workaround.
- On Node 22.18 to 22.22, a Node child of a test that registers async loader
  hooks has the `require` limits of the `node:test` runner on those versions
  (see "Runners"). Use Node 22.23 or later for such a child.
- The setup file also adds the subprocess preload to `NODE_OPTIONS` of the
  worker, with the overlay path and the active mutant (see the `node:test`
  section). So a Node process
  that a test starts (`spawn`, `exec`, `execFile` or `fork`) loads the
  instrumented files with the same mutant, as with `node:test`. The setup
  file sets the value again before each test and removes the value of an
  earlier run, so a worker with `isolate: false` gives each child the
  current mutant. The adapter clears the integrity log of the overlay
  before each run and reads it after the run, so a copy that matches more
  than one planned file reports `overlay-incomplete`. In a dry run, the
  hits of a child process count for the test that started it (see "Child
  process coverage" below). Without the hook API (Node older than 22.15)
  and in browser mode, the value stays as it is and a child loads the
  original files.

### Vitest shared workers

Vitest starts one worker for each test file of a run when module isolation
is on (the default). The scheduler decides for each set of covering test
files whether its runs can share one worker. A set of files that 3 or more
mutants share gets a check: a `check_workers` request with each test that a
mutant of the set runs. A check costs about two runs of these tests and of
the setup of their files (from the dry run), and a run in a shared or
reused worker saves at most the setup of its files. So the first check of a
set starts only when the jobs of the set that did not start yet can save
more than the check costs: a set with slow tests and a fast setup gets no
check. The first check of a phase holds each such set, so
it costs about one shared run of the covering tests of the phase. The
companion runs the tests with no active mutant in one worker with
`isolate: false`. When each test passes, as in the dry run, and the run has
no error outside a test, the later mutant runs of that set use
`isolate: false`. The scheduler keeps the mode for the run and sends it with
each `run` request of the set, also to the other companions. A run with a
test that the check did not run keeps a new worker for each file. A later
phase with new tests for a set whose check passed (the retry of a survivor)
gets a new check with no estimate: a wide retry with a new worker for each
file costs more than that check. A set whose check failed keeps a new worker for each file
for the rest of the run, also when a later phase adds tests to it.

- Vitest then gives the test files of the run that have the same project,
  environment and `sequence.groupOrder` to one worker. Each run still
  starts a new worker, and Vitest loads the source modules again for each
  test file. Files can still share globals and state in dependencies loaded
  directly by Node.
- A mutant can change state on the global object that a later file of the
  worker reads. When a shared run detects a mutant in a test file that did
  not run first in the worker, the companion runs that file again alone,
  with the mutant. When that run does not detect the mutant, the companion
  runs the whole request again with each file in its own worker, and that
  result counts.
- State left by an earlier file can hide a failure in a later file. So a
  pass of more than one file in a shared worker is provisional when the
  scheduler plans a retry. The retry gives each file its own worker, also
  when a new check allows sharing, and it decides the result. The run of a
  static mutant has no such retry, so it can still miss a hidden failure.
- A run without bail (`--kill-matrix`) gives each file its own worker.
- A test that depends on a fresh worker for each file, for example a
  global that another test file sets, fails in the check. When the check
  held more than one set, each set then gets a check of its own, so only
  the runs of a set with such a test keep a new worker for each file.
- The check of a set finds only the interactions between the test files of
  that set. That is enough for a shared worker: it holds the files of one
  run, so two files that no run has together never share it.
- A set that fewer than 3 mutants share gets no check, and its runs keep a
  new worker for each file. A part of a split wide mutant uses the mode of
  the set of its whole mutant, because its test files and tests are subsets
  of the checked set, and the parts of one mutant count as one job for that
  set. While one worker checks a set, the other workers
  run that set with a new worker for each file. A check that gives no answer
  restarts the companion, and the set keeps isolated runs for the rest of
  the run. No check starts after the time budget ends.
- When any project has `isolate: false`, the companion does not share
  workers. A project in browser mode keeps its own setting.
- The dry run runs each test file one time. The check costs about two runs
  of the checked tests of each set, in the time of the mutant runs.

The companion runs the test files of each check round and each shared or
reused run in a fixed order: the order rules of the default Vitest sequencer
for `sequence.groupOrder`, projects and isolation, then the module id. The
default sequencer runs the files that failed in the last run first, so a
failed check round would make the next round run in another order, and a
check could pass for an order that later shared runs do not use. A run with
a new worker for each file keeps the default order. A config with its own
sequencer or with `sequence.shuffle` keeps its order. A test file that bail stops before it
starts gives no result in the run, so a result of an earlier run of the file
never counts.

A check sends a test timeout from the dry-run time of its tests, with the
margin of a mutant run (1.5 times the time, plus 5 seconds), not the setup
timeout. A test that waits forever in the shared worker, for example
because another file of the worker set a global, then fails at that
timeout, and the check fails. The scheduler waits for the answer at most
two test timeouts and three times the dry-run setup of the files for each
round of the check, and never past the time budget. A check whose first
round cannot end before the time budget does not start: its sets run with a
new worker for each test file. A check with no answer counts as a failed
check: the scheduler starts a new companion. A set of a failed check of one
set runs with a new worker for each test file. The sets of a failed check of
more than one set each get a check of their own, as after any failed check.
Each round stops at the first failing test, so a second test that waits
forever does not add a second test timeout.

### Vitest reused workers

When the check of a set passes in a reused process, the companion also
keeps one Vitest worker process for many mutant runs of that set and of other
sets with that mode. Vitest stops the worker of a run when
the run ends, and a new process costs more CPU than most mutant runs. A
custom pool of the adapter (`adapters/vitest-reuse.mjs`) wraps the `forks`
or `threads` worker of Vitest and answers its `start` and `stop` messages
itself, so the next mutant run gets the same process.

- When the check covers only one test file, the companion chooses isolation
  immediately. A worker cannot narrow the confirmation to fewer files.
  A check of several sets can still send a single file to a reused process.
- Otherwise the check runs the tests of the set two times in one reused process,
  with no active mutant. The first round shares one worker for all files of
  the set in a new process, so it also decides the shared workers above.
  When a test fails there, the plain shared check of the section above
  decides, and each run gets a new process. The second round loads each
  module a second time in the same process. When a test then fails, for
  example because a module fails when it loads a second time, the runs of
  the set share a worker but get a new process for each run.
- A mutant can take a branch that the check never ran. For example, it can
  change the locale in a dependency that Node keeps in memory. Even the same
  test file can then fail or pass for the wrong reason on the next mutant.
- Only mutant runs with bail and a scheduled retry for survivors can reuse a
  process. A pass is provisional. The retry runs each file in a fresh worker
  and decides the result. Dry runs, controls and full kill matrices start a
  new worker.
- A fresh worker reruns the file that detected the mutant. Its result supplies
  the killing test and error. If it passes, the companion discards the reused
  process and runs any remaining confirmation with each file in its own
  worker. Without a deciding test, it repeats the whole request in isolation.
- The scheduler allows up to three execution windows for a reused run.
  If they do not fit before the deadline, it starts with isolated workers.
- Vitest sends the active mutant with each run. At the start of each test
  file of a reused run, the setup file calls `vi.resetModules()` and removes
  the overlay files from the CommonJS cache, so the source modules load
  again with the current mutant. A static mutant is therefore active when
  its module loads. A file that a native ESM `import` loads outside Vite
  stays in the ESM cache of the process.
- The first test of a process records the state outside the modules, after
  each setup file of the project ran: the global object, the main built-in
  prototypes, `process.env`, the `process` listeners, the working directory,
  the exit code and the active timers. When a test changes this state, the
  companion ends the reused process after the run.
- When a mutant run times out, the companion closes the reused worker.
  A pending promise can escape the state check and affect the next mutant
  in the same process.
- The worker sets up its test environment only when it starts, so a run
  with another environment gets a new process. The worker also reads
  `testTimeout`, `hookTimeout` and `bail` only at start. A reused run rounds
  `timeout_ms` up to a whole second, and a run with other values gets a new
  process. A test can therefore run up to 1 second longer than `timeout_ms`
  before Vitest stops it, which stays inside the 2-second grace of the
  watchdog.
- A process ends after 200 runs. A process that ends by itself (for example
  because a mutant kills it), a process that Vitest stops without a stop
  message, and a process that sends a message between runs are not reused.

### `node:test` and `bun test`

- Each dry run starts one test process for each test file. The `node:test`
  adapter uses `run()` of `node:test` with process isolation. The `bun test`
  adapter starts `bun test` with a JUnit report.
- A `node:test` mutant run puts the covering files in one unit child: a
  process that runs one mutant and its files in run order, then exits
  (`adapters/node-test-unit.mjs`). The child calls `run()` with
  `isolation: "none"` one time for each file, because one call with more files
  loads all of them before the first test. So the first file runs before any
  other file loads, and a failed test of that file decides the run.
- The adapter keeps one spare unit child (`adapters/node-test-pool.mjs`). It
  starts and loads the runtime while the unit before it runs.
- The adapter kills each unit child when the companion exits or gets a stop
  signal. After a `SIGKILL` of the companion alone, each unit child sees the
  closed pipe and ends itself. A child whose test code blocks the event loop
  cannot see it. The scheduler ends that child, because it kills the process
  group of the companion.
- Each `node:test` file has a state. A file starts as `cold`: it runs in a
  process of its own. A mode check runs files in a unit child with no mutant
  and makes a file `unit` or `refused`. The test ids, the statuses and the hits
  of each test must equal the dry run. There are two checks:
  - A joint check runs when the first file of a mutant passes and 3 or more
    `cold` files remain. It runs these files in one child. A file that does
    not pass it stays `cold`.
  - A check alone runs one file when the cold runs of the file cost as much as
    the check. It also compares the hits outside each test and the loaded
    source files. Only this check can refuse a file.
- A file that did not pass a check alone does not start a unit, so the first
  file of a mutant runs cold until then. Most kills come from that file.
- A file whose dry run takes more than 1 second stays `cold`. The refusal
  reasons are:
  - `require-hook` or `loader-flag`: the test script flags or `NODE_OPTIONS`
    have `--require`, `--import` or a loader flag. Such a module loads before
    the child knows its mutant.
  - `unsupported-node`: units need Node.js 24.23 or a later 24 release, or
    Node.js 26.12 or a later 26 release. An earlier release ignores the name
    patterns of an in-process run, or hides a load error of a file.
  - `mode-check-mismatch`: the check differs from the dry run.
  - `child-fault`: the child did not finish the check, for example because the
    file awaits a test at its top level.
- In these cases, the files of the unit run again, each in a process of its
  own, and these runs decide:
  - a test fails after the first file of the unit;
  - a test fails in a file with no passed check alone;
  - a file fails outside a test;
  - a requested test has no result;
  - the child does not finish.
- The file that failed in the unit runs first, so a kill needs one more
  process only.
- An earlier file of a unit can also make a later file pass with the mutant
  active. So a pass in a unit never decides a mutant.
- The scheduler sends `share_process: true` only for a first run whose
  survivor gets a retry. Each of these runs uses a process for each file:
  - the run of a static mutant;
  - a run with `--kill-matrix` or `--kill-matrix-for`;
  - each retry and each control run.
- A survivor of a unit has `shared_process: true` in the run result. A job
  that runs in stages or in parts keeps this mark when one of its runs has it.
- The retry of such a survivor gets twice the time limits, and it alone
  decides:
  - a pass of each file alone gives `survived`;
  - a kill gives `killed`, not `flaky`, after the control run of issue #6280;
  - a timeout gives `timeout`.
- A kill stops the retry before each file ran. When the control run fails too,
  the other tests run again alone, and that run decides.
- The mutant is `runtime_error` when that control run names no failed test,
  for example after a timeout. It is also `runtime_error` when the retry cannot
  run a test of the first run.
- When the time budget ends before the retry, the mutant is `pending`. It does
  not have `unretried: true`, because its first run proves no status.
- A `bun test` mutant run puts the covering files of one `bunfig.toml`
  folder in one process, in the run order. An earlier file of such a process
  can leave global state, for example `process.env.NODE_ENV`, that makes a
  later file fail. The dry run never shows this state, so a test that fails
  in a file after the first file of the process does not decide the run.
  The files of that process then run again, each file in a process of its
  own, and these runs decide (issue #6271).
- Global state of an earlier file can also make a later file pass with the
  mutant active. So some runs ask the adapter to check a process of more
  than one file that passes: each file of that process then runs again in a
  process of its own, and these runs decide (issue #6280). These runs are:
  - the retry of a survivor;
  - the run of the targets in the target-first mode of `--kill-matrix-for`,
    because its survivor gets no retry.
- A static survivor gets no retry, so this check does not run for it. Its
  first run covers many test files, and the runs of each file alone cost as
  much as that run again. On a Bun project with 11 static survivors that
  each covered about 1,400 tests, the check doubled the `bun test` processes,
  and each of these mutants passed `--mutant-time-cap` and stayed `pending`.
- Such a run gets the watchdog wait of two passes of its tests.
- A kill in these runs of each file alone counts only when the tests of the
  file of the killer pass alone in a control run with no active mutant. Then
  the kill is `killed`, also in the retry of a survivor: the first run had
  the state of the earlier files, and the dry run had none. When the control
  run fails, the mutant stays `survived`.
- Bun reads the project `bunfig.toml` only from its working folder and does
  not search the parent folders. The `bun test` adapter starts each test
  file in the folder of the nearest `bunfig.toml` from the test file up to
  the root, else at the root. A workspace package with its own `bunfig.toml`
  then gets its `[test] preload` and its other settings, as
  `cd <package> && bun test` does. Bun does not merge that file with the
  root `bunfig.toml`. For the tests of such a package, `process.cwd()` is
  the package folder, and Bun loads the `.env` files of the package folder,
  not of the root. The test ids stay relative to the root (`bunfigFolder`
  in `tools/mutation-runner/src/adapters/bun-test.mjs`).
- A preload file serves the instrumented files. `node:test` uses a
  synchronous module hook (`module.registerHooks`), so `import` and
  `require` both get the instrumented file. Node strips the types of a
  TypeScript file. `bun test` uses a `Bun.plugin` load hook.
- `bun test` runs the `[test] preload` entries of `bunfig.toml` first, then
  the preloads of `BUN_OPTIONS`, and then `--preload` of the command line
  (measured on Bun 1.4.3). A load hook does not change a module that Bun
  loaded before the hook existed. So the `bun test` adapter writes a config
  file for each working folder: a copy of the project `bunfig.toml` with the
  adapter preload first in `[test] preload`. It passes the file with
  `--config`, and Bun then does not read the project file. Bun resolves the
  relative paths of a config file from the working folder, so the copy keeps
  their meaning. A `--config=<path>` option in `BUN_OPTIONS` names the
  project file in place of `bunfig.toml`; Bun 1.4.3 reads no other form of
  that option from `BUN_OPTIONS`. When the project file does not parse, the
  adapter uses `--preload` instead (`writeBunConfig`, issue #6030).
- The `node:test` adapter loads its preload with `--require`, not with
  `--import`. An `--import` flag makes Node load the test file through the
  ESM loader. That loader does not call a require hook such as
  `@babel/register`, so a test file with only ESM syntax then does not
  compile. With `--require`, Node keeps the CommonJS loader for a test
  file that Node does not treat as ESM. An `--import` in the flags of the
  project still selects the ESM loader. The preload is an ES module, so
  the flag `--no-experimental-require-module` stops it from loading.
- A Node process that a test starts, and a replay process, also get the
  subprocess preload through `--require` in `NODE_OPTIONS`. So a require
  hook of the child command compiles an entry file with only ESM syntax.
- A replay process loads the source module with `require()` when Node
  loads the file through the CommonJS loader by default: a `.cjs` or `.cts`
  file, or a file outside `.mjs` and `.mts` whose nearest `package.json`
  has no `"type": "module"`. So a require hook of the project flags compiles
  the module. Another file, and a module that `require()` cannot load (for
  example one with top-level await), loads with `import()`.
- The `node:test` adapter gives each test process the module loading flags
  of the project test script. The API reads the `package.json` scripts at
  the root: the `test` script first, then the other scripts in name order.
  The first `node ... --test` command gives the flags
  (`crates/mutation-runner/src/mutation/node_args.rs`). The init request carries them
  in `options.node_args`, each flag with a value as two entries.
- These flags pass: `--experimental-transform-types`,
  `--experimental-strip-types`, `--no-experimental-strip-types`,
  `--import`, `--require` (`-r`), `--experimental-loader` (`--loader`) and
  `--conditions` (`-C`). Other flags of the command are ignored. A
  relative `--import`, `--require` or loader value resolves against the
  project root. The preload of the adapter comes before these flags, so a
  loader of the project wraps the hook of the preload.
- The detection reads only a command whose program is `node`. A wrapper
  command, for example `cross-env X=1 node --test` or `tsx --test`, gives
  no flags. `npm run` indirection needs no special step, because the API
  reads every script.
- `NODE_OPTIONS` of the `fallow mutation` process also reaches each test
  process. Use it for a flag that the script detection does not read, for
  example when the baseline fails with `ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX`.
- A test file that does not load (for example a TypeScript `enum` without
  `--experimental-transform-types`) is a baseline failure. Its message
  starts with the error line of the test process stderr, for example
  `SyntaxError [ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX]: TypeScript enum is not
  supported in strip-only mode`. The last lines of the stderr follow.
- The test files are the files that the default patterns of the runner
  match, without `node_modules` and `.git`. A static test file that the
  patterns do not match is not run, and the report says so.
- A test id is `<file>::<suite> > <test>`, as for Vitest.
- `node:test` reports the hits of a test in a test diagnostic. Bun hooks get
  no test context, so the `bun test` adapter joins the hits to the JUnit
  results by order. When the order is not safe, each test that ran in the
  file gets the hits of the file: tests that overlap (`concurrency` in
  `node:test`, `test.concurrent` in Bun), a count that differs, or
  `randomize = true` in `bunfig.toml`. The scheduler then runs a mutant
  against each test of the file that can kill it.
- A run selects the requested tests with a name pattern. Each whitespace
  run in the pattern matches any whitespace, because a Node test process
  matches a name without its trailing whitespace.
- The pattern also selects each parent test of a requested `node:test`
  subtest, because a parent test registers its subtests when its body runs.
  `node:test` then runs each subtest of that parent. The run reads only the
  results of the requested tests.
- With `bail`, a run stops the test process at the first failure of a
  requested test. Node 22
  applies the run timeout to the whole test file process. A requested test
  with no result after that timeout counts as a timeout.
- The `node:test` preload adds `--require` of a start file to
  `NODE_OPTIONS` of the test process. So a Node process that a test starts
  (`spawn`, `exec`, `execFile` or `fork`) also loads the instrumented files
  with the active mutant. The start file is a CommonJS file in the
  `<overlay>.preload` directory of the run. It loads
  `runtime/node-subprocess-preload.mjs` with the overlay path and the
  mutant id, so the test environment has no `FALLOW_MUTATION_*` variable.
  The file name is a hash of the content, so a file never changes after a
  process writes it. The flag is `--require`, because an `--import` flag
  makes Node load the entry file of the child through the ESM loader, past
  a require hook of the child command.
- When `NODE_OPTIONS` already has an `--import`, `--loader` or
  `--experimental-loader` flag of the project, the preload uses
  `--import` of its URL, after that flag. Node then uses the ESM loader in
  any case, and Node runs each `--require` before each `--import`. With
  `--require`, a load hook of the project would run ahead of the overlay
  hook and could serve the original file.
- On Node 22, a `--require` preload also runs in the internal thread of the
  async loader hooks that `module.register` starts. The start file does
  nothing in that thread. In a dry
  run, the hits of such a child process count for the test that started it
  (see "Child process coverage" below). A child that is not Node (for
  example `bun`), or a child that gets an environment without
  `NODE_OPTIONS`, loads the original files and reports no hits.
- A Node overlay also recognizes byte-identical copies of planned source
  files, including renamed temporary files. It serves the instrumented
  source only when the bytes identify one planned file. Original paths keep
  their own attribution even when other planned files have identical bytes.
  A copy that matches several planned files reports `overlay-incomplete`,
  including when the test ignores its child's output or exit status. The
  baseline then fails, or the mutant has a runtime error and the run is
  incomplete. Edited or transformed copies cannot be attributed by bytes.
- A project that runs its own tests with the in-process mode of `node:test`
  (`isolation: "none"`) is not supported: the dry run starts one process for
  each file.
- Neither runtime can load a Vue, Svelte or Astro component file. The
  `node:test` hook calls the default loader first, and that loader refuses
  the file type. The Bun hook serves the copy with a TypeScript loader, and
  a project plugin that serves the file first serves the original. So the
  plan leaves each component file out, with the skip reason
  `runner-cannot-load` in `skipped_files`. Its mutants are not in the plan
  and not in the coverage.
- The runner decision reads the static test files of the plan. When the
  first plan has a component mutant and the runner cannot load components,
  the plan is built again from the same analysis without the component
  files (`plan_mutations_for_session_with`). The run keeps the runner of
  the first decision. `--plan` uses the same rule, so the plan and the run
  agree.

### Child process coverage

A test can assert only on the output of a child process, for example a CLI
test. The Vitest and `node:test` adapters count the hits of a Node child for
the test that started it. The `bun test` adapter counts the hits of a Bun
child and of a Node child. The scheduler then selects that test for the mutants that the child
reaches (`tools/mutation-runner/src/runtime/child-coverage.mjs`).

- The dry run runs only the static test files of the plan. A static test
  file reaches a mutated file through its static imports, or through a path
  in its text. The plan reads the code of each runner test file for paths
  of graph modules, for example `./src/a` in the script of `bun -e` or
  `src/cli.js` in the command of a `node` child.
  - A path is a run of path characters that holds a `/` or a `\`, or that
    ends with a source extension. The plan reads a `\` as a `/`.
  - The plan skips a path that is the specifier of an import, a re-export,
    a `require()` or a `vi.mock` of the test file. The test process itself
    loads or replaces that module. A child that loads the same module with
    another spelling (for example `src/cli.ts` next to
    `import type ... from "../src/cli"`) still counts.
  - The plan resolves the path from the directory of the test file and from
    each directory above it, up to the project root. Each directory that
    gives a module counts. The plan tries the path as it is, with a source
    extension, as a directory with an `index` file, and with the TypeScript
    extension of a `.js`, `.jsx`, `.mjs` or `.cjs` path.
  - The imports of the named module count too, except type-only imports.
    A test that runs `src/cli.ts` in a child is then a static test file of
    each file that `src/cli.ts` loads at runtime.
  - A path in a comment or in the hashbang line does not count. In a Vue,
    Svelte or Astro file, only the script blocks count. After a syntax error
    that stops the parser, the comments below the error still count.
  - A path that a child never loads, for example a path in an assertion, makes
    the test file a static test file of that module. The module then counts
    as covered in the plan, which can change the plan ranks and the
    selection of `--max-mutants`. The dry run records no hit of the test in
    the module, so the run gives the module the result that its real tests
    give.
  - A path that the plan cannot resolve, for example a path that a test
    builds at runtime, does not count. Add a side-effect import of the
    source file (`import "./a"`) to make the test file a static test file.

- Before each test of a dry run, the test process sets a new token in the
  start file of the subprocess preload in `NODE_OPTIONS`. Tests that run at the
  same time share one token, as they share the hits of the test process.
  Outside each test (for example in a `before` hook), the preload has the
  file token of the test process.
- At exit, a child with a token writes its hits and its loaded paths to one
  file in `<overlay file>.hits/` of the private work directory. The child
  writes under a temporary name and renames the file, so the test process
  never reads a part of a file.
- After the test, the test process takes the files of its token. The hits
  join the hits of the test, and the loaded paths join `loaded`, so a path
  that only a child loads is not in `unloaded_paths`.
- All hits of a child count as test hits, also its module-scope hits,
  because the child runs for the test.
- The hits of a child with the file token, and of a child that exits after
  the end of its test, belong to the test file. They count like the hits of
  the test process outside each test: a mutant id is a static hit, and a
  reach probe joins the record of the file. The `node:test` preload takes
  these files when the test process exits, and the Vitest setup file takes
  them in its `aroundAll` hook. Each takes only the files of its own tokens.
- A mutant run gives no token, so a child writes no file.
- At start, a child with a token writes a run marker, and it removes the
  marker after its hits file. The test process also tracks the Node children
  that it starts itself. The record of the test file is not complete when a
  marker stays, when a child still runs at the end of the file, or when a
  signal ended a child. The dry run then lists the file in
  `incomplete_files`, and reach selection keeps the file. The hits of such a
  child are lost.
- The `bun test` adapter starts each test process with `BUN_OPTIONS` that
  preload a start file of `bun-subprocess-preload.mjs`. Bun reads
  `BUN_OPTIONS` in each `bun` process, so each Bun child and grandchild
  serves the instrumented files with the active mutant. The preload comes
  before the project value of `BUN_OPTIONS`, and Bun runs the preloads in
  order, so a project preload that imports a source file gets the
  instrumented file. The value is quoted, so a path with a space works. The
  test process also reads `BUN_OPTIONS`. Its parent is the companion, so the
  subprocess preload does nothing there.
- A Bun child runs the preloads of its config before the preloads of
  `BUN_OPTIONS`: a `bun test` child runs `[test] preload`, and another Bun
  child runs the top-level `preload` (measured on Bun 1.4.3). A config
  preload that imports a source file then loads the original file. So the
  test process and each Bun child wrap `Bun.spawn` and `Bun.spawnSync`. For
  each Bun child, the wrapper reads the config of the working folder of the
  child, or the file of a `--config=<path>` option. When that config has a
  preload, the wrapper writes a copy with the start file first in each
  preload list (`withChildSpawnArgs` in
  `tools/mutation-runner/src/runtime/bun-config.mjs`, issues #6037 and
  #6058). The copy goes to `BUN_OPTIONS` as `--config=<copy>`. A
  `--config=<path>` option of the command line wins over `BUN_OPTIONS`, so
  the wrapper changes that option to the path of the copy.
- Bun runs `node:child_process` through the `Bun.spawn` and `Bun.spawnSync`
  globals at call time, so the wrapper also covers a Bun child of
  `node:child_process`.
- The wrapper changes only a command whose program is Bun. A shell, or
  another program that starts Bun, can start Bun in another folder, so its
  Bun child gets no copy. When the config of that child has a preload that
  imports a source file, the child runs the original code. Bun reads no
  other config file that the wrapper can give such a child: `--config`
  replaces the config of the folder, and Bun 1.4.3 reads no global
  `.bunfig.toml` for `bun run` or `bun test`. To mutate the code of such a
  child, start Bun directly with `Bun.spawn`, `Bun.spawnSync` or
  `node:child_process` without `shell`, and set the folder with `cwd`.
- A nested `bun test` child emits no `exit` event, so the subprocess preload
  writes the hits of that child in an `afterAll` hook. Outside `bun test`,
  `afterAll` throws, and the preload uses the `exit` event. Bun runs the
  `afterAll` hooks of the preloads in the order of the preloads, and the
  start file is the first preload. So a hit in an `afterAll` hook of a
  project preload of that child comes after the write, and is lost.
- In a dry run, a Bun child gets the token of its test in the
  `FALLOW_MUTATION_CHILD_TOKEN` variable. `Bun.spawn` and `Bun.spawnSync`
  without an `env` option give a child the environment of the process start,
  not the current `process.env`. The test process wraps both functions: a
  call without `env` gets that start environment with the token of the
  running test. A `node:child_process` child and a shell get the token from
  `process.env`. A grandchild keeps the variable of its parent.
- The wrapper also tracks each Bun or Node child that `Bun.spawn` or
  `Bun.spawnSync` starts. A child that a signal ends makes the record of the test file
  incomplete, also when the signal comes before its run marker.
- `bun test` emits no `exit` event, so the `bun test` preload takes the
  files of the file token in an `afterAll` hook. Bun runs that hook after the
  `afterAll` hooks of the test file.
- A call with its own `env` option that leaves out `BUN_OPTIONS` starts a
  child without the preload, as a Node child without `NODE_OPTIONS` does.
  A `Bun.spawn` or `Bun.spawnSync` call with its own `env` that forwards a
  Fallow preload in `BUN_OPTIONS` or `NODE_OPTIONS` gets the token of the
  running test. A `node:child_process` call with its own `env` gets no token.
- The `bun test` adapter also adds the Node subprocess preload to
  `NODE_OPTIONS` of each test process, after the project value (issue
  #6031). Bun does not read `NODE_OPTIONS`, so only a Node child loads it.
  The preload has no test token, because one test process runs many tests.
  In a dry run, a Node child takes the token of its test from
  `FALLOW_MUTATION_CHILD_TOKEN`, as a Bun child does.
- The start file of the Node subprocess preload does nothing in a Node
  version without `module.registerHooks` (Node 20, or Node 22 before 22.15).
  A Node child of a `bun test` test can run such a version. That child loads
  the original files and gives no hits. In Bun, the start file of the Bun
  subprocess preload runs, because that preload uses a Bun plugin.
- With an `--import` or loader flag of the project in `NODE_OPTIONS`, the
  preload is an `--import` flag, and the start file cannot check the version.
  The adapter then asks the `node` on `PATH` once. Without
  `module.registerHooks`, the adapter adds no preload. A Node child that runs
  another old Node version ends with an error.
- A project `--import` that loads a source file before the preload runs
  gives the original file to the Node child, as in the Vitest and `node:test`
  adapters.
- A Node child writes a copy that its overlay hook cannot serve for certain
  to the error file of the overlay. The adapter reads that file after each
  test process, and reports `overlay-incomplete`.

### Type tests

A type test (`*.test-d.ts`, `*.spec-d.ts`, or a TypeScript file below a
`test-d` directory) is not a test file of the plan. A compiler checks it (`tsd`,
`expect-type`, the Vitest type check), and no runner executes it. Before this
rule, a `tsd` file was the only static test file of some projects. The dry run
then ran it as a runtime test, it failed as a baseline failure, and runner
detection read its imports. A project whose only test entry points are type
tests has `no_test_files: true`. A file that only type tests reach has no
coverage, and its mutants get the test reach `none-file`.

### Bench files and test helpers

Two other kinds of test entry points are not test files of the plan, because
`vitest run`, `node --test` and `bun test` do not run them:

- a Vitest bench file (`*.bench.*` or `*.benchmark.*`). `vitest bench` runs
  it. A bench file with a test marker, such as `perf.bench.test.ts`, stays a
  test file;
- a test helper: a module below a `__tests__` directory whose name has no
  test marker (`.test.`, `.spec.`, `_test.`, `-test.` or `_spec.`), and that
  no test pattern of a runner selects. Examples are `src/__tests__/utils.ts`
  and `src/__tests__/support/test-gateway.ts`. The helper rule applies also
  when no module imports the file.

The Vitest plugin adds `**/__tests__/**/*` as a test entry pattern, so that
the analysis does not report a helper as unused. The Vitest default include
does not select these files, so the plan does not read that pattern as a test
pattern. The other test patterns stay: a configured Vitest `include`, a Jest
or tap default, and a file that a `node --test` script names. The `test.` and
`test-` prefixes are `node --test` defaults, so they do not make a file below
`__tests__` a test file.

Without this rule the runner did not list these files, and each run was
`partial` with `test-files-not-discovered`. The rules of type tests for
`no_test_files` and for a file that only these entry points reach apply the
same way.

### End-to-end specs

A spec that only an end-to-end runner runs is not a test file of the plan,
also when it imports a source file or names one in its text. The test
patterns of the Playwright, Cypress, WebdriverIO, Cucumber and k6 plugins give
the candidates. These patterns are no proof, because Playwright also selects
each `*.spec.*` and `*.test.*` file.

The plan then reads the code of the candidate. A candidate always stays a test
file in these cases:

- it loads a unit test runner, for example `vitest`, `node:test` or
  `bun:test`. A type-only import does not count;
- it calls a test function, such as `test` or `describe`, that is a global or
  that the plan cannot trace to an end-to-end framework.

Otherwise, one of these facts removes the candidate:

- its test function comes from `@playwright/test`, `playwright/test` or
  `@cucumber/cucumber`. The plan follows the function through local modules
  that import, extend or re-export it;
- it calls the `cy` or `Cypress` global, or loads `@wdio/globals` or `k6`, and
  no pattern of a unit test runner selects it. For this fact, a global `test`
  or `describe` does not keep the file;
- it calls no test function, has no test-file name, and no pattern of a unit
  test runner selects it. An example is a page object in the Playwright
  `testDir`.

Each other candidate stays a test file. When the runner does not list such a
file, the run is `partial` and `test-files-not-discovered` names it. A wrong
removal has no message and can give a false survivor, so a doubt keeps the
file. The plan does not trace these test functions:

- a function that CommonJS code exports, for example
  `module.exports = { test }`;
- a function from another package, for example a shared fixture package;
- a function that a condition selects, or that a `let` or `var` holds.

A WebdriverIO spec that uses only globals also stays a test file.

A Storybook story is not a test entry point, so it is not a test file of the
plan. The rules of type tests for `no_test_files` and for a file that only
these entry points reach apply the same way.

## Runner notes

`runner.notes` lists facts of the runner setup that limit the result. The key
is absent when the runner states no fact.

- `typecheck-not-run`: the project config enables the Vitest type-check pass
  (`typecheck.enabled`). The run does not execute it, so a mutant that only a
  type test kills is not counted as killed. The human output prints one line
  for this note.

`runner` is absent when no companion started, for example in a project with
no test files.

## Worker modes

`runner.worker_modes` tells how the Vitest companion used worker processes
for the mutant runs. It has one object for each mode, with `runs` (the number
of runner executions in that mode) and `duration_ms` (the sum of their run times). The
object `checks` gives `requests` (the number of `check_workers` requests,
also a request with no answer), `duration_ms` (their time, measured by
the scheduler) and `timeouts` (the requests that gave no answer before
their wait or the time budget ended).

- `isolated`: each covering test file of the run had a new worker process.
- `shared`: the test files of the run shared one new worker process (see
  [Vitest shared workers](#vitest-shared-workers)).
- `reused`: the test files of the run shared the kept worker process of the
  companion (see [Vitest reused workers](#vitest-reused-workers)).

Each runner execution in a mutant `run` request that gives a `run_result`
counts, also when the scheduler rejects the result. A mutant can send more than one
request: the retry of a survivor, the run again after a check of the taken
tests, and the second request of the target mode. A run with no mutant (a
control run) does not count. A request that the watchdog stops gives no
`run_result` and does not count.

The companion can repeat a shared or reused run inside one request, for
example in isolated workers to confirm a kill in a later test file or after
switching file sets. Each execution counts in `runner.worker_modes` under its
own worker mode and run time, and `duration_ms` on the mutant result includes
all executions of the request.

The object is absent when no mutant run stated a mode and no check ran: the
runner is `node:test` or `bun test`, the result cache or the journal gave
each result, or no run gave a result. The values depend on the host load, the schedule and
the cache, so do not compare them in a gate. A high `isolated` value explains
slow mutant runs. The shared-worker check decides the mode (see
[Vitest shared workers](#vitest-shared-workers)).

## Result cache

A run stores the result of each `killed` mutant and each `survived` mutant
that a retry confirmed. A budgeted run keeps time for these retries (see the
retry section), so a repeat run with the same `--time-budget` continues
after the stored results. The file is `<cache dir>/mutation/results.json`. A
later run uses a stored result when the key is equal, and does not run that
mutant. A stored kill counts only when its killing test still passes in the
dry run of this run. The key covers the tests of the first run, not each
test of the wider retry of a survivor, so a kill by a retry test that a
control run or `--repeat-dry-run` dropped makes the mutant run again. The
journal of `--resume` follows the same rule. The covering tests of a mutant come from the dry run, so the
dry-run cache (see "Dry-run cache") lets a repeat run skip the dry run of
each unchanged test file.

The key hashes these parts:

- the key format and the Fallow version;
- the runner name, the runner version and the runtime version;
- the mutant id, and the content of the mutated source file;
- the covering test ids of the first run. The retry of a survivor adds
  only tests of the same files, so the file digests below also cover the
  tests of the retry;
- the content of the covering test files, and of the files that they reach
  through static imports in the module graph (`MutationPlan::test_file_reach`).
  The reach also holds each file inside the project that a test file or a
  reached module imports, re-exports, requires or dynamically imports, but
  that has no node in the module graph, for example a JSON fixture. The
  resolver finds such a file also through a `tsconfig` path alias. A file
  below `node_modules` is not in the reach. The run computes one digest for
  each test file and its reach, and each mutant key combines the digests of
  its covering test files;
- the content of the runner setup files (Vitest `setupFiles` and `globalSetup`,
  the `preload` files of the root `bunfig.toml`, also when no `@types/bun` or
  `bun-types` package enables the Bun plugin. A Vitest run keys on them too,
  because a project can start Vitest through `bun run`, and Bun then runs a
  top-level preload first. A Vitest project with such a file gets more misses,
  never a stale hit), of the runner config modules at the root
  (`vitest.config.*`, `vite.config.*` and `vitest.workspace.*`), and of the
  files that they reach through static imports (`MutationPlan::support_files`),
  with the files without a graph node that these files import. A change to a
  config fragment or a JSON file that the runner config imports changes the
  key. A runner config that `--runner-config` or `mutation.runnerConfig`
  selects, its `setupFiles` and `globalSetup`, and their static imports are
  support files too. The selected Vitest projects (`--runner-project`) are a
  key part too;
- the lockfiles of the root and of each directory above it, because a module
  can resolve a package from the `node_modules` folder of each of these
  directories. Of `bun.lock`, `package-lock.json` and `npm-shrinkwrap.json`,
  the key leaves out these parts: the `version` of the root package and of
  each workspace package, the range of a dependency on a linked workspace
  package, and the layout of the file. The package manager links a workspace
  package from its source folder, so these fields select no code. Each
  resolved package, each link, each package name, each other dependency range
  and each other field stays in the key. The key hashes the full content of a
  lockfile that does not parse, that has a duplicate key, or that has a
  `lockfileVersion` other than 0 to 2 (Bun) or 2 and 3 (npm). It also hashes
  the full content of `bun.lockb`, `pnpm-lock.yaml` and `yarn.lock`. The last
  two do not record the version of a workspace package, but they record the
  range of a dependency on it. `workspace:*` does not change in a release. A
  release that changes an explicit range makes each entry miss. A test that
  reads the version from the `package.json` of a workspace package through
  `fs` is a `file-reads` input. An import of that file puts it in the reach;
- for each covering test file, the `bunfig.toml` in each folder between the
  root and the test file. An absent file is also a key fact, because a new
  file changes the working folder of the `bun test` adapter;
- for each covering test file, its default snapshot file:
  `__snapshots__/<test file name>.snap` in the folder of the test file. An
  absent file is also a key fact, because a new snapshot file can change the
  result of the test;
- the runner config and Vite test-mode env files at the root:
  `vitest.config.*`, `vite.config.*`, `vitest.workspace.*`, `bunfig.toml`,
  `package.json`, `tsconfig.json`, `.env`, `.env.local`, `.env.test`, and
  `.env.test.local` (plus configured `envDir` and `mode` env files). An absent
  file is also a key fact, so a new config or env file changes the key;
- of the root `package.json`, only the fields that a test run can read. The
  key leaves out `keywords`, `author`, `contributors`, `maintainers`,
  `license`, `homepage`, `bugs`, `repository`, `funding`, `private`,
  `publishConfig`, `files` and `scripts`, and the layout of the file. Each
  other field stays in the key, also a field that Fallow does not know.
  `name`, `version`, `description` and `engines` stay in the key, because a
  CLI library can read them from the nearest manifest at run time, and the
  key cannot see such a read. Of `scripts`, the key keeps the module loading
  flags of the `node --test` command that the `node:test` adapter passes to
  each test process. The key hashes the full file in three cases: the file
  does not parse as a JSON object, an `imports` or `exports` entry maps to a
  `package.json`, or a test file, a file that it reaches, or a support file
  imports the root `package.json` (`MutationPlan::imports_root_manifest`).
  An import that resolves to the root manifest also puts the manifest in the
  reach, so the digest of the test file hashes the full file. A test that
  reads a left-out field at run time is a `file-reads` input;
- the configs of the `extends` chain of the root `tsconfig.json`, at most 32
  files. A relative `extends` resolves to the path, or to the path with
  `.json`. A package `extends` resolves in each `node_modules` directory from
  the config upward, to the path, the path with `.json`, or `tsconfig.json`
  in the path. The `exports` map of a package is not read. An `extends` that
  does not resolve adds only its text to the key.

The reach ignores `vi.mock`, so a replaced module is still in the key. This
gives more misses, never a stale hit.

Known limit: dynamic imports that the module graph does not resolve, and files
that a test or a runner config reads, are not in the key. A file that a test
reads through `fs` is such a file. The key holds the default snapshot file of
each covering test file, `__snapshots__/<test file name>.snap` in the folder of
the test file, also when the file is absent. A snapshot file at another path is
a file read: a path that `resolveSnapshotPath` or `snapshotResolver` gives, and
the file of `toMatchFileSnapshot`. An inline snapshot is in the test file, so
the key holds it. Runner configs and tsconfig files below the root, for
example in a workspace package, are not in the key. A change to them does not
invalidate a stored result. Each cache entry records this limit in
`not_keyed`, and the report repeats it in `cache.not_keyed`.

### Ignore comments and layout in the key

By default, a comment or layout edit of a source file runs the affected
mutants again. To keep their results, set `mutation.cacheKey` to `code`:

```json
{ "mutation": { "cacheKey": "code" } }
```

The key then hashes the code of the mutated source file and of each JavaScript
or TypeScript source file that a covering test file reaches: the syntax tree
nodes, the tokens, and the types. It leaves out plain comments and the white
space between tokens. Do not use `code` when a test reads one of these:

- a line position, for example from a stack trace;
- the text of a function;
- a source file in a way that the module graph does not show, for example
  through `fs`.

A comment or layout edit can then give a stale result that Fallow does not
detect.

These parts stay in the key with their full text:

- a string, a template, a regular expression and JSX text;
- a comment that a tool can read. This is a comment with a mark of a
  transform or a macro (`@jsx`, `#__PURE__`, `@__PURE__` and the other `#__` and
  `@__` annotations, `@bun`, `@ngInject`, `i18n`), of a bundler
  (`@vite-ignore`, `webpack`, `turbopack`), of a runner
  (`@vitest-environment`, `@jest-environment`), of a coverage tool
  (`v8 ignore`, `c8 ignore`, `istanbul ignore`, `node:coverage`), of
  TypeScript (`@ts-expect-error`, `@ts-ignore`, `@ts-nocheck`, `@ts-check`,
  `<reference`, `<amd-`), of a source map (`sourceMappingURL`, `sourceURL`), of
  ESLint or Oxlint (`eslint-`, `oxlint-`, which the React Compiler reads), or
  of Fallow (`fallow-`);
- each test file, also when another test file imports it, and its snapshot
  file;
- each source file that a test file or a reached module imports, but not only
  as code (`MutationPlan::content_files`). Examples are an import with a query
  (`./a.ts?raw`) or an inline loader (`raw-loader!./a.ts`), an import
  attribute other than `type: "json"`, a match of an `import.meta.glob` or of a
  template `import()`, `new URL("./a.ts", import.meta.url)` and
  `require.resolve("./a.ts")`. The file keeps its text in the key also when
  another module imports it as code;
- each setup file, and a component file such as `.vue`;
- a source file that does not parse;
- the source file of an authored mutant (`--mutants`), because the edit finds
  its place by text.

The rules for the lockfiles, the root `package.json`, the runner config and
the other JSON files are the same in the two modes (see the list of key parts
in [Result cache](#result-cache)).

A formatter edit that adds or removes a token, for example a semicolon or a
trailing comma, changes the key. The two modes have different keys, so the
first run after a change of `cacheKey` runs each mutant again. The keys of the
default mode, `bytes`, do not change. With `code`, the report has
`cache.source_key: "code"`.

### Result cache rules

- A `flaky`, `runtime_error`, or `pending` result is never stored. A control
  run (see Run-path self-check) is never stored. A kill by an `error` whose
  test did not pass in a later control run is not stored. A confirmed
  `timeout` result
  is stored with its `timeout_cause` (from a settled loop budget, a fast
  control run, or a doubled-timeout retry). A survivor or timeout that the
  time budget left without a retry is not stored. A survivor or timeout of a
  run that dropped a covering test (see Baseline failures), or a timeout that
  left covering tests unchecked because of a time cap, halted split, or
  expired budget, is not stored, because the key covers all covering tests.
- A reused result has `cached: true` in `mutants[]`. It counts in the score
  and the coverage the same as a result of this run.
- `cache` in the report gives `hits`, `stored`, `dry_run_hits`,
  `dry_run_misses`, `dry_run_stored` and `not_keyed`. It is absent with `--no-cache` and when
  no companion started.
- The human output prints one `Cache:` line when a result or the dry run of
  a test file came from the cache.
- The global `--no-cache` flag turns the result cache off. The run then reads
  and writes no entry.
- The file keeps one entry for each mutant id, and at most 20000 entries. It
  drops the entries that no recent run stored or used. A file that does not
  parse, or that has another format version, gives an empty cache.
- A failed write of the file adds a `cache-write-failed` error and keeps the
  run result.
- The scheduler talks to the cache through the `ResultLookup` trait in
  `crates/mutation-runner/src/mutation/scheduler`. The key and the file live in
  `crates/mutation-runner/src/mutation/result_cache`.

## Dry-run cache

The dry run gives the tests of each test file, the mutants that each test
hits, and the setup time of each file. A run stores these facts for each
test file in `<cache dir>/mutation/dry-runs.json`. A later run uses the
stored facts of a file when its key is equal, and dry-runs only the other
files. When each file has stored facts, no dry run starts. A repeat run with
no change and each result in the result cache then runs no test.

The key of a test file hashes these parts:

- the format version of the cache file;
- the parts of the result cache key that a test file gives: the Fallow
  version, the runner name, the lockfile, the runner config and setup files,
  the selected Vitest projects, the content of the test file and of each file
  that it reaches through static imports, and the `bunfig.toml` files between
  the root and the test file;
- the runner version, the runtime version and the runner capabilities;
- the instrumented code of each source file that the test file reaches, so a
  change of a mutated file or of the operators changes the key. The
  instrumented code holds the comments of the source file. With
  `mutation.cacheKey` set to `code`, the key hashes this code without plain
  comments and layout (see
  [Ignore comments and layout in the key](#ignore-comments-and-layout-in-the-key));
- the selected operators;
- the project root;
- the `init` options of the runner (the runner, the selected config file, the
  environment and the Node flags), without the test file selection, which
  changes with the scope.

The runner reports two facts only for all files of one dry run together,
not for each file: the mutants that ran when a module loaded (static hits),
and the instrumented files that loaded. A stored file keeps the part of
these facts that belongs to the source files that it reaches.

The test files of one dry run that reach the same source file are a group.
Another file of the group can be the file that gave the fact, for example
when a test file imports only types from the module. So a stored file keeps
the keys of the other files of its group. When the key of one of them
changes, the file dry-runs again. This rule keeps the result of a warm run
equal to the result of a `--no-cache` run.

- The store keeps only a file with no failed test and no error. A file with a
  baseline failure dry-runs again in each run, so a fixed or flaky test shows
  in the next run. The other files of its group keep their stored facts while
  its key stays the same: its dry run gives the same facts from the same
  inputs.
- Facts that name a mutant id outside the plan are not used.
- A stored test keeps its test index entry. A runner with the `adopt`
  capability then gives a new companion the stored entries, so a warm run
  starts its mutant runs with no dry run. The worker mode is not stored: the
  check of each set of test files runs in each run (see
  [Vitest shared workers](#vitest-shared-workers)). A runner without the capability dry-runs the test files of the jobs in each
  new companion, also for a file with stored facts.
- The test index entries hold absolute module paths, so the project root is
  a key part.
- The limits of the result cache apply: dynamic imports that the module
  graph does not resolve, and files that a test reads, are not in the key.
- `cache.dry_run_hits` counts the test files with stored facts,
  `cache.dry_run_misses` the files that the first dry run ran, and
  `cache.dry_run_stored` the files that the run stored.
  `cache.dry_run_miss_reasons` gives the misses for each reason: `no-entry`
  (a new or changed file, or a file whose last dry run failed),
  `unknown-mutant` (the facts name a mutant outside the plan) and
  `bound-file-changed` (a file of the group changed its key, or is not in
  the dry run).
  `timings.dry_run_ms` is the time of that first dry run, so it is near zero
  when each file had stored facts.
- The human `Cache:` line gives the count, for example `the dry run of 3 of
  10 test files came from an earlier run`.
- `--no-cache` turns the dry-run cache off. The file keeps one entry for each
  test file, and at most 20000 entries. A file that does not parse, or that
  has another format version, gives an empty cache.
- The scheduler talks to the store through the `DryRunLookup` trait in
  `crates/mutation-runner/src/mutation/scheduler/dry_store.rs`. The key and the file live
  in `crates/mutation-runner/src/mutation/dry_run_cache`.

## Test run facts

Use this when one CI job runs your Vitest tests and then `fallow mutation`. It
is not for `node:test`, `bun test` or other runners: the wrapper then runs your
tests plain and prints why. It is not for a test step in another CI job, or a
step with `--shard`.

A CI job that runs `fallow mutation` runs the tests of a change two times: in
the test step and in the dry run. With Vitest, the test step can give the
dry-run facts, so the mutation step does not dry-run those test files again.

1. Add `fallow` to the `devDependencies` of the project, with the version of
   the CLI that runs the mutation step. The Vitest config imports
   `fallow/vitest`, so each Vitest run needs the package. Without it, the
   config does not load and each test run fails.
2. Add the plugin to the Vitest config, and commit the line:

   ```js
   import { defineConfig } from "vitest/config";
   import { fallowMutation } from "fallow/vitest";

   export default defineConfig({ plugins: [fallowMutation()] });
   ```

   Without a plan in `FALLOW_MUTATION_TEST_RUN`, `fallowMutation()` gives an
   empty list and loads no other module.
3. Run the test step through the wrapper, with the scope flags of the mutation
   step, then the mutation step in the same workspace:

   ```bash
   fallow mutation test-run --base origin/main -- npx vitest run
   fallow mutation --base origin/main
   ```

The mutation step finds the facts in `<cache dir>/mutation/test-runs/<plan id>/`
by itself. No flag is necessary. `--no-cache` ignores them.

On a project with 7 test files and 240 mutants, these two commands gave the
same verdict for each mutant as `fallow mutation --no-cache`, and the dry run
went from about 20 s to below 0.1 s.

The facts remove the dry run only. The gain is large when the dry run is a
large part of the mutation step. Measured on a Linux container with 4 cores
and 16 GB, 3 runs of each step for each change (6 runs of the plain test
job), minimum to maximum:

| Project | Test job, plain | Test job, wrapper | Mutation step, own dry run | Mutation step, facts |
|---|---|---|---|---|
| Monorepo, about 8,000 unit tests, change 1 (115 mutants) | 162.5 s to 165.6 s | 169.5 s to 174.8 s | 52.2 s to 57.2 s | 6.0 s to 7.0 s |
| Same monorepo, change 2 (73 mutants) | 175.6 s to 181.5 s | 182.6 s to 190.6 s | 101.4 s to 107.4 s | 41.2 s to 44.2 s |

The wrapper adds 3 % to 6 % to the test job. The plugin line without the
wrapper adds no measurable time. The test job plus the mutation step went
down by 20 % for each change.

On a small package (9 test files, 15 mutants, a change in the module that
each test file imports, 5 runs on a loaded macOS host), the test job went
from 1.1 s to 1.9 s plain to 1.4 s to 2.4 s through the wrapper, and the
mutation step went from 9.0 s to 11.8 s to 8.0 s to 11.6 s. The dry run of
such a package is short, so the facts save almost no time. Each mutant had
the same verdict in each of the 5 pairs.

The per-test hit flag of the test run (`seen`, which the
`hits-not-recorded` check reads) costs 8 ns to 36 ns for each test, and
0.3 µs to 0.5 µs for each test with 100 reach probe ids and no mutant id
(a micro benchmark, 5 rounds of 200,000 tests). For 8,000 tests that is
below 4 ms.

### The wrapper

`fallow mutation test-run` plans as `fallow mutation` does, writes
`plan.json`, and runs the command after `--` with `FALLOW_MUTATION_TEST_RUN`
set to the plan file. On Unix it replaces itself with the command, so its exit
code and its signals are the ones of the command. The exit code is 2 when the
command does not start.

The wrapper runs the command without the plan, and prints one line on stderr
that says why, when:

- fallow cannot plan, for example because the base ref does not exist;
- the plan has no covered mutant;
- the runner is not Vitest;
- `--no-cache` is set;
- `--kill-matrix-for` is set;
- the dry-run cache already holds the facts of each test file of the plan.

With an explicit `--reach-selection on` or `check` (or `mutation.reachSelection`),
the wrapper adds probes to the test run. In the default mode, the wrapper and
a mutation run at the same commit plan without probes, so the run uses the
facts.

A fault of fallow never fails the tests or changes their result. At the end of the test run, the
plugin prints one line: the count of test files with facts, or the reason why
the run gave none.

The `fallow/vitest` entry only reads the plan and imports the plugin module of
the companion that the binary installed (`plan.plugin`). So the plugin code is
always the code of the binary that reads the facts. When the npm package and
the CLI have other versions, the facts work while the plan format is the same.
When the formats differ, the entry prints a warning and gives no plugin, and
the mutation step dry-runs as before.

### CI examples

The steps must run in one CI job, because the facts stay in the workspace.
`--base` needs the base branch in the clone.

GitHub Actions:

```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: actions/setup-node@v4
        with:
          node-version: 22
      - run: npm ci
      - run: npx fallow mutation test-run --base origin/${{ github.base_ref }} -- npx vitest run
      - run: npx fallow mutation --base origin/${{ github.base_ref }}
```

GitLab CI:

```yaml
test:
  image: node:22
  variables:
    GIT_DEPTH: 0
  rules:
    - if: $CI_PIPELINE_SOURCE == "merge_request_event"
  script:
    - npm ci
    - git fetch origin "$CI_MERGE_REQUEST_TARGET_BRANCH_NAME"
    - npx fallow mutation test-run --base "origin/$CI_MERGE_REQUEST_TARGET_BRANCH_NAME" -- npx vitest run
    - npx fallow mutation --base "origin/$CI_MERGE_REQUEST_TARGET_BRANCH_NAME"
```

### GitHub Action and GitLab template

The Action and the template compute the scope of the mutation step
themselves, so a test step of your own cannot name the same scope. Give the
test command to the Action or the template, and the job runs it through the
wrapper with the scope of the mutation step:

```yaml
# GitHub Actions
- run: npm ci
- uses: fallow-rs/fallow@v4
  with:
    mutation: true
    mutation-test-command: npx vitest run
```

```yaml
# GitLab CI
fallow:
  extends: .fallow
  variables:
    FALLOW_MUTATION: "true"
    FALLOW_MUTATION_TEST_COMMAND: "npx vitest run"
  script:
    - npm ci
    - bash /tmp/fallow-run.sh
```

- The job runs the command after the scope step and the restore of the
  mutation cache, and before the mutation step. Do not run the same tests in
  another step of the job.
- The command runs with `bash -eo pipefail -c` in the root directory
  (`root`, `FALLOW_ROOT`), because the facts are valid only for a Vitest
  process that starts in the root of the mutation run.
- The command gets the environment of the mutation step: the job removes the
  GitHub and GitLab tokens and the GitHub workflow command files.
- A failed command fails the job with its exit code, and the mutation step
  does not run.
- The command must leave the git worktree clean, because the mutation step
  refuses a dirty worktree (`FALLOW_MUTATION_DIRTY_WORKTREE`). Add the
  folders that the tests write, for example `coverage/`, to `.gitignore`.
- The command runs only where the mutation step may run the code of the
  change: the event rules of the Action and the fork rule of the template
  apply. A refused job runs no test command, and the mutation result fails
  the job.
- When the changed scope has no diff, or the CLI has no `test-run` command,
  the job runs the command without the plan and prints why.
- The job summary of the Action and the job log of the template show the
  `Test run:` line of the mutation step.

Give both steps the same scope flags (`--base`, paths, `--all`, `--root`,
`--max-mutants`, `--runner-project`). Other scope flags give another plan id,
and the mutation step reports `other-scope`. Run the wrapped step only in a
job that may run the code of the pull request.

### Monorepos

- Each Vitest process that loads the plugin writes its own facts file in the
  plan directory. The mutation step joins the files by test file. A test file
  in two files falls back (`file-in-two-runs`).
- A process that a run reason refuses gives no fact; the files of the other
  processes stay usable. With module isolation each test file has its own
  module state, so the static hits of a file are its own, and the loaded files
  of the run are the union of the loaded files of the used test files.
- The facts are used only when the process ran from the root of the mutation
  step, with the same Vitest config file and the same projects. A package
  Vitest with its own config gives `config-differs` or `root-differs`.
- Each package config that runs tests needs the plugin line.
- The variable must reach the Vitest process. A task runner in strict
  environment mode drops it: add `FALLOW_MUTATION_TEST_RUN` to the variables
  that the runner passes through.
- A task runner that replays a cached task runs no Vitest, so it writes no
  facts. Run the test task without the task cache in the wrapped step.
- When a task runner starts Vitest in each package directory, give the
  package directory as `--root` to both steps. The wrapper can start the task
  runner from the repository root:

  ```bash
  fallow mutation test-run --root packages/store --base origin/main -- npx nx run-many -t test --skip-nx-cache
  fallow mutation --root packages/store --base origin/main
  ```

  The facts of the Vitest process in `packages/store` are used. The Vitest
  processes of the other packages ran in another directory, so the mutation
  step does not use their facts.

This was checked on a public nx monorepo with two packages, each with its own
Vitest config and the plugin line, both started by one `nx run-many`. The
plan variable reached both Vitest processes, and each one wrote a facts file.
The mutation step used the facts of each of the 9 test files of the package
of `--root`, and each mutant had the same verdict as with `--no-cache`. A
second wrapped step with the nx task cache gave `no-facts` for the 9 files.

### What the mutation step uses

For each test file of the dry run:

- The facts stand in for the dry run of the file when the dry-run key of the
  file in the run equals the key of the facts. The plan step writes the key
  part of each test file that needs no runner answer (see "Dry-run cache");
  the mutation step adds the runner version, the runtime version and the
  capabilities that the test run wrote. A change of the test file, of a file
  that it imports, of the config, of the lockfile or of a version after the
  test run falls back (`key-changed`).
- The test command must use the same Node.js as the mutation step. Some
  package managers start the tests with another Node.js, for example pnpm
  with `devEngines.runtime` and `onFail: "download"`. Each file then falls
  back with `key-changed`. Start Vitest with the Node.js of the mutation step,
  for example `node node_modules/vitest/vitest.mjs run`.
- A file with a failed or retried test, an error, a browser project, a test
  with no hit record, or a file in two projects falls back. A file that the
  test run did not run falls back.
- A file that falls back takes its facts from the dry-run cache or from the
  dry run. A baseline failure is then reported as before.

The facts of a process are not used when the run used `isolate: false`, a vm
pool, a test name filter, `--shard`, watch mode, a `--bail` that stopped the
run, coverage on without the opt-in, a custom coverage provider, or a Vitest option on the command line that
is not on the allow list of the plugin. The allow list holds the options that
cannot change which tests run, their result or their hits: the output options
(`--reporter`, `--outputFile`, `--silent`, `--color`), the worker options
(`--maxWorkers`, `--minWorkers`, `--fileParallelism`, `--pool`), `--coverage`,
`--retry`, `--passWithNoTests`, `--cache`, and the file filters (positional
filters, `--dir`, `--changed`, `--related`, `--exclude`), which give facts for
the files that ran. `--project`, `--config` and `--root` are compared with the
plan. Each other option gives `cli-option`, and the plugin line names it. A
tool that starts Vitest through its API passes its options in the same way, so
the same allow list applies to it.

The mutation step also refuses facts that cannot be true. The runtime records
for each test and each test file whether instrumented code reported a hit. A
test or a file with such a hit but no hit in its facts refuses each fact of its
process (`hits-not-recorded`). A test that runs no mutated code recorded no
hit, so a project with no covering test passes this check.

### Durations

The test run uses file parallelism and its own pool, so the duration of a test
can differ from its duration in a companion. On the two changes of a public
monorepo with about 8,000 unit tests, the test-run duration of a test was 0.4
times (p10) to 2.3 times (p90) its dry-run duration. The timeout window of a
mutant is 1.5 times the duration of its covering tests plus 5 s, so for these
changes the window differed by at most 8 ms in the wider direction.

- A shorter window: a timeout of a mutant whose covering-test durations come
  from a test run is not final. A control run with no active mutant measures
  the tests on the companion. When that time gives a wider window, the mutant
  runs again in it, and that attempt decides. The control run is also the load
  check of the timeout, so an endless loop costs one control run and one
  attempt more than with a dry run of its own.
- A wider window: a test that is slower in the test run gives a wider window.
  A mutant that makes such a test slower by less than the difference can then
  be `survived` where its own dry run gives `timeout`. For tests of some
  seconds, compare with a `--no-cache` run when a `timeout` verdict matters.

Tests of some seconds were measured on a project with 12 CPU-bound tests of
0.7 s to 9 s (6 test files, Vitest 5, 3 runs with reach selection `on` and 1
run with `off`, on a loaded macOS host):

- With `--reach-selection off`, the test-run duration of a test was 0.90 to
  1.26 times its dry-run duration. The sum over the 12 tests was 27.1 s in
  the test run and 24.1 s in the dry run, so the window of a mutant that all
  12 tests cover was 4.5 s wider on the facts.
- With reach selection `on` (the default), the dry run was 5 to 10 times
  slower than the test run (0.09 to 0.40 times per test). The tests call a
  small exported function about a billion times, and #6298 tracks the cost
  of reach selection on such a function. The window on the facts is then
  narrower, and the control run decides each `timeout`.
- The one mutant of the change was `killed` in each run, on the facts and
  with the own dry run.

### Cost of the test step

The wrapper makes the test step slower, because the step loads the
instrumented copies of the planned files. With `--reach-selection on`, the
copies also hold the entry probes of each reached script file.

These numbers come from a hosted CI runner (4 cores, 16 GB, Node.js 26) and
one change of a public monorepo with about 8,000 unit tests. The change has
115 mutants in 609 planned test files, and the test step runs 1,979 test
files. Each series has 5 paired runs. The table gives the median and the range
of the pairs.

| Test step | Wall time | CPU time |
|---|---|---|
| wrapper with `off`, against the plain step | +9.2 % (+7.2 % to +9.7 %) | +8.8 % |
| wrapper with `on`, against the wrapper with `off` (series 1) | +7.4 % (+3.6 % to +9.0 %) | +7.8 % |
| wrapper with `on`, against the wrapper with `off` (series 2) | +9.5 % (+6.8 % to +9.7 %) | +9.3 % |

- The plain step took 441 s to 464 s on this runner.
- The peak memory of the process tree (the sum of the resident memory,
  sampled each 100 ms) did not change with `off`. With `on`, the change per
  pair was -2 % to +17 %. Two series of the same binary did not agree, so
  this sample gives an upper bound only.
- The mutation step on these facts runs no dry run. It took 19 s on the
  facts of `off` and 21 s on the facts of `on`, with equal verdicts. Each of
  the 512 dry-run test files used its facts, and the facts of `on` wrote
  the reach record of 464 files.
- After a body edit of one function, a `check` run with that record left out
  397 of the 512 test files, with 0 violations and equal verdicts.

So with test-run facts, the mutation step does not pay for the probes. The
test step pays for them instead.

On three other public Vitest projects (5 changes each), records from the test
step gave 0 violations in `check` runs. On the one project where the rule left
out files, a record from the test step left out 49, 15 and 2 files on three
changes. A record from a dry run left out 50, 15 and 2 files. The difference
is one file with a failed test in the test step, which gets no record.

### Coverage reports

A test step with coverage on (in the config or with `--coverage`, any
provider) stays a plain run by default. The plugin serves no instrumented
copy, adds no setup file and writes no facts. The run reason is
`coverage-enabled`, and the mutation step does its own dry run. So a wrapped
step never changes a coverage report or a coverage threshold. The plugin
decides in `configureVitest`, the first hook that sees the resolved coverage
setting, before Vite serves a module.

To get facts from a run with coverage, opt in with
`fallowMutation({ coverage: true })`. The V8 and the Istanbul providers then
give the same facts and verdicts as a dry run; a custom provider stays refused
(`coverage-custom`). With the opt-in, the coverage report counts the
instrumented copies of the planned files, so their coverage numbers are not
valid: on a small project, both providers reported 1,504 branches in place of
60 for the one planned file. Do not upload or gate on the coverage of such a
step.

### Report

`cache.test_run` reports the use: `used` (the dry-run test files whose facts
came from the test run), `fell_back`, `fallback_reasons` (a count for each
reason) and `refused` (the reason when the run used no fact). The files of
`used` are not in `cache.dry_run_hits`. When `cache.test_run` is absent, no
test step planned this scope or another scope of the same commit. The human
report has a `Test run:` line, and a `hint:` line for a refusal.

Reasons (`crates/output/src/mutation_test_run.rs` holds the same list):

| Reason | Scope | Cause | What to do |
|---|---|---|---|
| `no-facts` | run | The plan of this scope exists, but no Vitest process wrote facts. | Check that the Vitest config loads fallowMutation() from fallow/vitest, and that FALLOW_MUTATION_TEST_RUN reaches the Vitest process. |
| `other-scope` | run | A test run of this commit used other scope flags. | Give the test step the scope flags of the mutation step. |
| `format-mismatch` | run | The facts or the plan have a format of another fallow version. | Use one fallow version for the test step and the mutation step. |
| `other-plan` | run | The facts belong to an earlier plan step of the same scope. | Run the test step again through fallow mutation test-run. |
| `unreadable` | run | A facts file is not a regular file, or does not parse. | Run the test step again; a test run that stopped can leave such a file. |
| `root-differs` | run | The test run started in another directory, or with --root. | Start the test command from the root of the mutation run, with no --root. |
| `config-differs` | run | The test run used another Vitest config file than the mutation run. | Use the same config, or give it to the mutation run with --runner-config. |
| `projects-differ` | run | The test run ran other Vitest projects than the mutation run. | Give both steps the same projects (--project for Vitest, --runner-project for fallow). |
| `unhandled-error` | run | The test run had an error outside each test file. | Fix the error; the mutation run reports it as a baseline failure. |
| `hits-not-recorded` | run | A test recorded a hit of instrumented code, but its facts have no hit. | Report a bug; the mutation run did its own dry run. |
| `watch-mode` | run | The test run used watch mode. | Run the tests with vitest run. |
| `test-name-filter` | run | The test run used a test name filter (-t). | Run each test in the test step. |
| `shard` | run | The test run used --shard. | Run one test step without --shard, or do not wrap a sharded step. |
| `isolate-false` | run | The config sets isolate: false, so module state crosses test files. | No fix; do not wrap such a test step. |
| `vm-pool` | run | The test run used a vmThreads or vmForks pool. | Use another pool, or do not wrap such a test step. |
| `coverage-enabled` | run | The test run had coverage on, so it ran the original code and gave no facts. | Run coverage in a plain step, or opt in with fallowMutation({ coverage: true }) and do not use the coverage report of that step. |
| `coverage-custom` | run | The test run used a custom coverage provider. | Use the v8 or the istanbul provider in the test step. |
| `cli-option` | run | The test command gave a Vitest option that can change the tests, their results or their hits. | Move the option to the Vitest config, or remove it from the test command; the plugin line names the option. |
| `unknown-options` | run | Vitest gave the plugin no start options. | Start the tests with the Vitest command line or its API. |
| `run-interrupted` | run | The test run stopped before its end. | Run the test step to its end. |
| `bail` | run | --bail stopped the test run after a failure. | Fix the failure, or run the test step without --bail. |
| `setup-file-count` | run | The setup file of fallow ran more than one time in a test file. | Report a bug; the mutation run did its own dry run. |
| `not-in-test-run` | file | The test run did not run the test file. | Run each test file of the plan in the test step. |
| `not-in-plan` | file | The test run ran a file that is not a test file of the plan. | No action; the file is not in the dry run. |
| `key-changed` | file | An input of the dry-run key changed after the test run (a test file, a file that it imports, the config, the lockfile or a version). | Run both steps on the same commit, with no build or install between them. |
| `file-in-two-runs` | file | Two Vitest processes of the test step ran the test file. | Run each test file in one process. |
| `failed-test` | file | A test of the file failed in the test run. | No action; the dry run of the file reports the failure. |
| `retried-test` | file | A test of the file passed only after a retry. | No action; the dry run of the file shows the flaky test. |
| `file-error` | file | The test file had an error. | No action; the dry run of the file reports the error. |
| `browser-project` | file | The test file ran in a browser project. | No action; browser projects get their own dry run. |
| `file-in-two-projects` | file | Two Vitest projects of one run ran the test file. | No action; the dry run runs the file in each project. |
| `no-hit-record` | file | A test ran without the setup file of fallow. | Check that no setupFiles entry of the config replaces the list. |
| `module-not-finished` | file | The test file did not finish. | No action; the dry run runs the file. |
| `unknown-mutant` | file | The facts name a mutant outside the plan. | No action; the dry run runs the file. |
| `bound-file-changed` | file | A test file of the same earlier dry run changed its key. | No action; the dry run runs the file. |

### Limits

- Vitest only.
- One CI job: facts that travel between jobs are not supported.
- `--shard` is refused. The join by test file would make shards in one
  workspace safe, but version 1 keeps the refusal.

### Reach selection in the test step

With `--reach-selection on` or `check` (or `mutation.reachSelection`), the
plan step serves the probed copies of the reached files to the test run, so
the test step also gives the reach probes of each test file. `on` and
`check` give the same plan. A plan step with reach selection and a mutation
run without it (or the reverse) have different plans, so the run reports
`other-scope`.

The mutation run takes the probe ids out of the facts before it checks the
mutant ids. Then it writes the reach record of each test file whose facts it
used. The record has the same format and the same rule as the record of a
dry run. With module isolation, each test file of the test run has its own
module state, so its probes belong to that file only.

A test file gets no record in these cases, and the next run keeps it with
the reason `no-record`:

- The file cannot prove that it has each probe of its own run. The
  conditions are the same as for a dry run: no `aroundAll` mark,
  `sequence.hooks` not `"stack"`, `sequence.setupFiles` `"parallel"` in the
  project config or in the root config, or a runtime that saw an earlier
  test file.
- No test of the file passed.
- A test of the file was skipped or is a `todo` test. The test command can
  run with another environment than a later dry run, so such a test can run
  there.

The record does not hold the environment variables of the test command. A
function that runs only when a variable of the test command is set is in
the record, and a function that runs only without it is not. When the test
step sets variables that change which code runs, give the mutation step the
same variables.

The cost of the probes in the test step is not measured yet (#5595).

## Reach audit

Use `fallow mutation --reach-audit src/math.ts` when a test loads a module
through a path that Fallow cannot resolve, such as `import(path)`. The
default dry run can miss the test and report `no_coverage`. The audit keeps
the same mutation scope and runs each test file that the runner lists for
the selected projects. It bypasses reach selection, saved test-run facts
and the dry-run cache. The result cache still applies to mutant runs.
Use `--no-cache` to measure those runs again.

The JSON report lists the test files in `reach_audit.test_files`. Each
entry in `reach_audit.unplanned_edges` pairs a `test_file` with a source
`file` and lists the IDs of the `mutants` that the test file hit. A hit
during module load identifies a test file only when the runner reports
it for that file alone. Each affected mutant has `unplanned-reach` in
`reliability_notes`. The note does not change the status or score.
Without the flag, the report omits `reach_audit`.

## Reach selection

A changed-code run dry-runs each test file that reaches a changed file
through static imports. Through barrel files, that is most of the suite,
but only a small part of it runs the changed code. A narrower set by a rule
such as "direct importers only" gives false survivors, so the selection
comes from recorded execution facts.

`--reach-selection` (config key `mutation.reachSelection`) selects the mode:

- `off`: no probes and no selection. This is the default for runners other
  than Vitest.
- `on`: the run records which functions each test file enters, and leaves a
  test file out of the dry run when its record proves that the file cannot
  run a mutant of the run. This is the default for Vitest.
- `check`: the run records in the same way, dry-runs each test file, and
  lists each mutant that a test file covers although the record drops the
  file. A non-empty list adds a `reach-selection-violation` issue and exits
  2, because the selection is wrong. A scheduled job with `check` finds such
  a defect before it hides a survivor.

The flag wins over the config key. When neither is set, the mode is `on` for
Vitest and `off` for other runners. The run reports where the mode comes from
in `cache.reach_selection.source` (`flag`, `config` or `default`). A default
run that the default does not cover (another runner, `--no-cache`, kill matrix
targets, test-run facts at the same commit, or Vitest workers that keep modules
from the second run on) adds no probes and reports as an `off` run.

The selection keeps its record in the dry-run cache. `--reach-selection`
with `--no-cache` is an input error, and `--no-cache` turns the config key
off. A run of kill matrix targets does not select by reach, because a target
needs the dry run of its file (`disabled: "kill-matrix-targets"`). A runner
whose workers keep the modules of one test file for the next one, for
example Vitest with `isolate: false`, gives no record
(`disabled: "runner-shares-modules"`).

### What to expect

- The first run of a set of test files has no record. It dry-runs each test
  file and writes the record.
- The entry probes make a first run with no record cost more than a run with
  `off`. On two changes of a large project (495 and 673 dry-run test files,
  hosted CI runner), a first run was about 7 % slower in paired runs. The
  record makes `dry-runs.json` larger.
- A later run that restores the cache can leave test files out of the dry
  run. On the same change, after an edit of one function body, the run took
  23 s with the setting and 92 s without it, and it left out 421 of the 495
  test files. Compare `timings.dry_run_ms` of your own runs to see the
  effect on your project.
- A later run leaves out no test file when the change is in top-level module
  code or in an import (`changed-skeleton`, `mutant-in-loaded-code`), or in
  an export that test support code can read (`changed-binding`). That run
  still has the cost of the probes.
- A runner whose workers keep the modules of one test file for the next one
  (for example Vitest with `isolate: false`) never leaves out a file. In
  default mode, the first run records this in `shares-modules.json`, and later
  runs add no probes. An explicit `on` or `check` still adds the probes on
  each run.
- A run of kill matrix targets never leaves out a file.
- The setting cannot run with `--no-cache`.

### Status

Reach selection is `on` by default for Vitest and `off` by default for other
runners. Set `--reach-selection off` or `mutation.reachSelection: "off"` to
turn it off. It is a rule with a soundness argument (see "Rule"). A wrong drop
removes a covering test, so the run can report a mutant that a test kills as
`survived`.

A generated differential test checks the rule in the test suite of the
repository. It writes the record on small Vitest projects, changes them, and
compares a run with `--reach-selection on` with a run that dry-runs each test
file (see `docs/development/quality-gates.md`).

Use `--reach-selection check` in a scheduled job to verify the selection on
your project. The check run dry-runs each test file and reports each wrong
drop.

### Record

The plan adds an entry probe to the start of each module and to the start of
the body of each outer function, in each script file that a dry-run test
file reaches. An outer function is a function that no other function holds.
A file with a mutant gets the probes in its instrumented code, and each other
script file a copy with only the probes. The runtime records a probe like a
mutant hit, so the dry run gives the probes of each test and the probes
outside each test (for example while a module loads). The dry run divides
its test files over the companions; the files of one companion are a share.
The Bun and Node test adapters start a fresh process for each test file.
Probes that the test process runs in module loads, setup, and cleanup belong to the file that ran them.
The probes of a Node child process outside a test belong to the file that started it (see "Child process coverage").
A file with a child that ended without its hits gets no record.
A serial recheck replaces the records of the rechecked files and preserves the original shares of passing files.
When an adapter reports probes without a file, each test file of the same share keeps them.
With Vitest, a test file gets its own probes instead when the companion can
prove that it has each probe of its run: an `aroundAll` hook of the companion
setup file takes the probes after `runSuite`, so after the `afterAll` hooks,
the cleanups that `beforeAll` hooks return and the cleanup of file fixtures,
and marks the file. The probes of a module load or a hook then go to the
file that ran it. The share keeps the probes outside each test of a file
when the Vitest version has no `aroundAll` hook, when `sequence.hooks` is not
`"stack"`, when `sequence.setupFiles` is `"parallel"` in the project config
or in the root config (a project setup file can then run after the hook of
the companion; Vitest 4.1 reads the order from the root config), and when the runtime of the file
saw an earlier test file (a pool that keeps its runtime across files can
keep the modules too). A repeated test (`repeats`) keeps the hits of each
repetition. A test file with no test that passed gets no record, because a
file whose tests were all skipped runs no hook that gives its probes. A record
that holds the module loads of each file of a large share keeps each test
file on a change of module code in any module of the share.

The outline of a file sorts its top-level statements into five groups:

- Type-only statements (interfaces, type aliases, `import type`,
  `export type`, `declare` statements). The runtime never sees them, so the
  outline leaves them out.
- Imports. The skeleton holds the source of each import, in order, because
  that order is the load order. Each imported name is a binding.
- Pure declarations: a function declaration, and a `const`, `let` or `var`
  whose initializers run no code (literals, arrays and objects of them,
  functions and arrows), with or without `export`. An exported value must
  not hold a getter or a setter. Each declared name is a binding. A function
  declaration gives the hash of its name and parameters; its body counts
  only for a test file that entered it. A variable gives the hash of its
  declarator and the count of module code statements before it, because
  module code before the declaration meets the name before its value.
- Re-exports by name (`export { a as b } from './m'`). The skeleton holds
  the source, as for an import. Each exported name is a binding of the
  exports.
- Each other statement is module code. The skeleton holds its text with each
  outer function body replaced by a marker. A class, an enum, a namespace,
  `export default`, an export list (`export { a }`) and `export *` are
  module code. A binding with the name of a module code declaration, or a
  second binding of one name, changes the skeleton.

The outline also lists the exported names, the imported name and the source
of each import, the names that the re-exports forward, each use of a
namespace import with the member that it reads, the export names that code
takes from a dynamic import (`const { a } = await import('./m')`,
`import('./m').then(({ a }) => ...)`), and the code that can read each
export of a module: another dynamic import, a `require` call,
`import m = require()`, `import.meta.glob`, `importActual`, a mock factory
with a parameter, the `exports` and `module` objects, `eval`, a call of
`Function`, and `export * as ns`. An import of such a name under another
local name (`import { createRequire as load } from 'node:module'`)
counts too. Such code for a `node:` module does not
count.

A module object that code holds reads fewer exports when the file uses it
only in these ways. The module object comes from an awaited dynamic import,
from the `importOriginal` argument of a mock factory (an arrow with one
plain parameter, called with no arguments and awaited), from
`await vi.importActual()`, or from `jest.requireActual()`. The mock API must
be `vi`, `vitest` or `jest`, as a global or as an import of `vitest` or
`@jest/globals`. A conditional or a logical expression passes the module
object on (`flag ? await import('./m') : undefined`).

- A static member (`actual.run`, `(await import('./m')).run`,
  `actual?.run`) reads one export. A call of the member gives the module
  object to the function as `this`, which the `this` rule below checks.
- A `const` that holds the module object (and that the file does not
  export) reads the exports of its static members and the names of an
  object pattern without a rest element. A truth test (`if (actual)`, `!`,
  `typeof`) and a strict comparison read no export.
- A spread into the object that a Vitest mock factory returns
  (`({ ...(await importOriginal()), run: vi.fn() })`) reads no export. It
  copies each export into the mock module, and other code can get a copied
  value only through an import of its name, a namespace, a dynamic import,
  or `this` in a call of a member of the mock, which the rule checks. The
  copy runs no code of the module. The object must have no method, getter,
  setter, function expression or `__proto__` key, because such a function
  gets the mock as `this` when code reads a property. Each other property
  of the object can hold any function, so the rule counts it as an export
  that module code gives. A Jest mock copies no export in this way: Jest
  runs the file as CommonJS, and a default import of a mock without
  `__esModule` gives the whole mock object.
- Each other use reads each export: a write, a spread into another object,
  and the module object as a value.

`vi.mock(import('./m'))` is no dynamic import when the object is named `vi`
or `vitest`: Vitest replaces the import with its source text before the
file runs.

A `const` that holds the result of `createRequire()` (an import from
`node:module`) can load a module only where code uses it, so only such a
use counts as code that reads each export. A local binding named
`require`, `exports`, `module` or `eval` holds no CommonJS wrapper value,
unless it is a `declare` binding.

Comments do not count. Each outer function gets a key that stays the same
when other code moves (the name of its declaration, or the hash of the
statement that holds it and its index there), the hash of its name,
parameters and body, and the names that its text references.

The record of a test file is in `dry-runs.json`, next to the dry-run facts:

- the environment part of the key: the result cache key without the reached
  files and the support files, the runner and runtime versions and
  capabilities, and the shared part of the dry-run key;
- the digest of the runner config modules and the files that they load. The
  runner loads them in its main process, where no probe records, so the
  record holds their content. A change of such a file keeps each test file
  (`runner-config-changed`). The digest follows each import of the config
  except an `import type` or `export type` declaration and an `import()`
  type: the TypeScript transform always removes these, so the main process
  never runs a file that the config reaches only through them. Such a file
  gets probes in the test workers. An import with only inline `type` names
  (`import { type A }`) counts as a load, because `verbatimModuleSyntax`
  keeps its module;
- the outline key of each reached file of the run, or the content hash of a
  file without probes (a JSON file, a component file, a file that does not
  parse);
- the probes of the test file and of its share.

A test file with a failed test or an error gets no record. A runner whose
workers keep the modules of one test file for the next one gives no record,
because a test file can then use code that an earlier file ran.

### Rule

A test file T stays out of the dry run only when each of these holds:

1. T has a record, the environment part is equal, and the runner config
   digest is equal. The setup files and the files that they reach count as
   files that T reaches, because each test worker loads them.
2. Each file that T reaches now is in the record, and each probe of the
   record names a file of the record.
3. Each such file passes one of these:
   - the file is equal to the record;
   - the file has probes, and T did not load it;
   - the file has probes, and T runs the same code of it: the skeleton is
     equal, each function that T entered has the same text under the same
     key, and each binding that changed is named by no module code and by no
     function that T entered. A new binding must not take a name that the
     recorded text used, because it would hide a global. An export that
     changed (a new, removed or changed exported binding or re-export) must
     be read by no code that T runs in another module (see below).
4. No mutant of the run is in module code of a file that T loaded, in a
   function that T entered, or in a file without probes that T reaches. A
   mutant in a pure variable declaration counts only when module code or a
   function that T entered names the variable, or, for an export, when code
   that T runs can read the export: T runs the declaration when
   it loads the module, but no code of T reads the value. A dropped file then
   no longer counts as a covering test of that mutant. For each such mutant,
   one file that loads the module stays in the dry run
   (`loads-mutated-declarator`), so the mutant keeps a covering test and the
   verdict of a run without the selection.

Code that T runs can read export `N` of a module only through one of these:

- an import of `N` from any module, which module code or a function that T
  entered names, in a file that T loaded;
- a re-export of a loaded file that forwards `N` as `M`, when code that T
  runs can read `M`;
- a namespace import (not of a `node:` module) whose member `N`, or whose
  whole object, module code or a function that T entered uses;
- a dynamic import that takes `N` apart, in module code or in a function
  that T entered;
- code that reads each export of a module (see the outline above), in module
  code or in a function that T entered;
- each of these in the test file or in a reached script file without probes
  (a file that the runner config also loads). Such a file has no record of
  what ran, so each part of it counts. A file without an outline, such as a
  component file, reads each export;
- an export named `then`, because a module runner awaits a module object;
- `this` in a function that T ran, when code that T runs calls a member of
  a module object (`ns.run()`) and that function can be the called member.
  The call gives the module object to the function as `this`, so `this.N`
  or another use of `this` can read `N`. The call can have parentheses, an
  optional member or a TypeScript expression around the member
  (`(ns?.run as Run)()`). The function of a top-level function declaration
  or variable named `run`, when no code assigns `run`, can be the member
  `run`, or a member that a re-export forwards from `run`. Another function,
  such as a method, can be a member only when module code exports it
  (`export default`, an export list, a class, a `const` that runs code) or
  when code assigns a top-level binding of the called name, so it counts
  when code calls such a name. A call of a named import (`run()`) gives no
  `this`: Vite and Babel call it as `(0, m.run)()`. A constructor, a field
  initializer and a static block never get a module object as `this`.
  `this` outside each function is `exports` in a CommonJS output of the
  TypeScript compiler, so it reads each export.

The rule does not resolve the source of an import, so an import of `N` from
each module counts. A module scope is private, and each other way to get a
binding names it, so a re-export chain ends in one of these. When none
exists, a new export, a new value of an exported constant, or new parameters
of an exported function cannot change the run of T before T enters a changed
function.

A name clash of two `export *` statements is the exception. Babel CommonJS
(for example `node:test` with `--require @babel/register`) defines each name
of an `export *` as a property that is not configurable. When two `export *`
statements of one file give the same name from two different bindings, the
load of that file throws, and no code has to read the name. The rule does
not resolve names, so when a file that T runs has two or more `export * from`
statements, a new or a removed export name of a loaded file keeps T
(`changed-binding`). This is true for each runner, also for a runner that
does not throw on such a clash. A new value of an existing name does not
count. `export * as ns` and `export type *` do not count as such statements.

Each other case keeps T. With an equal environment, equal module code of
each loaded file, equal entered functions and equal values of each name that
this code reads, T runs the code of the recorded run until it enters a
function that changed. The record shows that T entered no such function, so
T runs no changed code and, by rule 4, no mutant.
A dropped test file keeps its record, because its run is the same.

Limits:

- The rule assumes that a test gives the same run for the same inputs, as
  the result cache does.
- The limits of the result cache apply: dynamic imports that the module
  graph does not resolve, and files that a test reads. A package outside
  the project that loads a project module and reads its exports is outside
  the record too.
- Code that reads the text of a function that it never calls
  (`fn.toString()`), or that runs the text in another realm, is outside the
  record. A function that another module gets as a value and whose
  parameters it reads (`fn.length`) is module code or an export, so a change
  of its parameters keeps the test file.
- A project module that Node loads itself, outside the runner, keeps its
  state between the test files of one worker process when the pool reuses
  the process.

### Report

The `cache.reach_selection` object of the JSON report is present when the
mode is not `off`. It gives `mode` (`on` or `check`), `source` (where the
mode comes from: `flag`, `config` or `default`), `disabled` (the reason when
the run did not select by reach: `kill-matrix-targets` or
`runner-shares-modules`), `dropped` (the count of test files
that the record left out, or would leave out in a check run),
`dropped_files` (their paths), `kept` (a count for each reason that kept a
file: `no-record`,
`environment`, `runner-config-changed`, `new-reach-file`, `unknown-loaded-file`,
`changed-file-without-probes`, `changed-skeleton`,
`changed-entered-function`, `changed-binding`, `mutant-in-loaded-code`,
`loads-mutated-declarator`,
`mutant-in-entered-function`, `mutant-in-file-without-probes`), `kept_by`
(the changed item that kept test files, see below), `recorded`
(the test files whose record the run wrote), and `violations` (each
`test_file` and `mutant_id` of a check run where a dropped file covers a
mutant; for a mutant that runs when its module loads, where a dropped file
kills it, because each file that loads the module runs such a mutant and
only a kill shows that the file reads its value).

The selection stops at the first check that fails for a test file. So
`kept_by` gives the first cause that it finds for each kept file, not each
cause. A file that two changes keep counts only under the first. Each entry
of `kept_by` has these fields:

- `reason`: the key of `kept`.
- `file`: the changed file, or the file of the mutant.
- `name` (optional): the changed binding or export for `changed-binding`,
  the function key for `changed-entered-function` and
  `mutant-in-entered-function`, and the variable for
  `mutant-in-loaded-code`. A cause of the whole file, such as
  `changed-skeleton`, has no `name`.
- `via` (optional): for `changed-binding`, the file whose code reads `name`.
  This is the changed file itself when its module code or a function that
  the test file ran names the binding. A file without an outline (a
  component file, a file that does not parse) reads each name.
- `rule` (optional): the rule that keeps the files when no code reads
  `name`. `then-export` is for an export named `then`, because a module
  runner awaits each module object. `export-star-clash` is for a new or a
  removed export when a file that the test file runs has two or more
  `export * from` statements. Then `via` is that file, or a file without an
  outline. A new value can come in a minor release.
- `mutant_id` (optional): the mutant of a `loads-mutated-declarator` cause.
  When more than one mutant has the same span, it is the first mutant of the
  plan.
- `count`: the test files with this first cause.

The list is sorted by `count` from high to low, then by the order of the
reasons above, then by `file` and `name`. It holds at most 50 entries.
`kept_by_omitted` gives the count of test files (not of entries) of the
other causes. The `count` values plus `kept_by_omitted` equal the sum of
`kept` over the reasons with a changed item. The reasons `no-record`,
`environment`, `runner-config-changed` and `unknown-loaded-file` have no
changed item, so they have no entry. An empty or a short list next to a
large `kept` count means such a reason. Read `name` together with `reason`,
because its meaning depends on the reason. A `check`
run gives the same list. A run with `disabled` has no list.

The human report adds one line:

- A run that left out test files:
  `Reach selection: left out the dry run of 12 of 40 test files. Pass --reach-selection check to verify, or off to dry-run each test file.`
- A run that left out no test file because no file had a record:
  `Reach selection: no record yet. This run wrote the record of 40 test files for the next run.`
  When the run wrote no record, for example because a test failed, the line
  is `Reach selection: no record yet for 40 test files.`
- A run that left out no test file for other reasons names the reason that
  kept the most files:
  `Reach selection: kept all 40 test files (changed top-level code or imports: 3, and 37 for other reasons).`
  When `kept_by` has an entry, the line adds its first entry. Its reason
  can differ from the reason in the parentheses, because a reason such as
  `no-record` has no entry. For example
  `Top cause: changed-binding: src/m.ts x via src/lazy.ts (24 test files). Pass --format json to see each cause in kept_by.`
- A run that did not select by reach gives the reason
  (`Reach selection: off for this run, because ...`). A check run gives the
  result of the check.

An `on` run whose dry run had no test file to select from prints no line. A
run with `source: "default"` and `disabled: "runner-shares-modules"` also
prints no line.

### Records in CI

A run reads the record from `dry-runs.json` in `<cache dir>/mutation`, so a
CI job must restore that file to leave out test files. A cold cache gives only
`no-record` reasons, and the run dry-runs each file, with no error.

- The GitHub Action restores `results.json`, `dry-runs.json` and
  `shares-modules.json` from the
  newest cache entry of the same runner config files. A pull
  request can read its own entries and the entries of the default branch.
  The action saves a new entry after each run that is not refused or
  skipped. It does not save an entry for a pull request from a fork, so a
  fork pull request never reads a record of its own earlier pushes. The
  action passes `--reach-selection off` there, to the test-run wrapper and
  to the mutation run, because such a run would pay for the probes on each
  push and never keep the record.
- The GitLab template caches `.fallow/` under the key
  `fallow-${CI_COMMIT_REF_SLUG}-${CI_JOB_NAME_SLUG}`, with no fallback key.
  The key is per ref, so a merge request pipeline gets only the record of
  the earlier pipelines of its own branch. Its first pipeline has no record.

A CI job of its own must save and restore `<cache dir>/mutation`. For
example, with GitHub Actions:

```yaml
- uses: actions/cache@v4
  with:
    path: .fallow/mutation
    key: fallow-mutation-${{ github.sha }}
    restore-keys: fallow-mutation-
- run: npx fallow mutation
```

For verification, `--reach-selection check` dry-runs each test file and
reports a wrong drop. Run it in a scheduled job.

The probes live in `crates/mutation/src/reach.rs`, the plan part in
`crates/engine/src/mutation/probes.rs`, the record and the rule in
`crates/mutation-runner/src/mutation/dry_run_cache/reach/mod.rs`, and the scheduler part in
`crates/mutation-runner/src/mutation/scheduler/reach_select.rs`.

## Outcome journal and resume

The result cache saves the results only after the last retry. An interrupted
run, for example by Ctrl-C or a machine crash, then loses each result. The
outcome journal keeps them.

- Each run writes `<cache dir>/mutation/journal.jsonl`. The first line is a
  header with the fingerprint of the run. Each next line is one final result
  with its mutant id and the key of the result cache (see "Result cache").
- A result is final when the mutant is `killed`, or when it is `survived`
  and a retry confirmed it without a dropped covering test. A static
  survivor that ran each covering test is final after its first run, because
  it gets no retry. The run writes the line of a kill and of such a static
  survivor after the first run of the mutant, and the line of another
  survivor after its retry. The run writes one line with one write call and
  flushes it to disk.
- A kill by an `error` waits for its control run (see [Retries](#retries)), and
  for 60 seconds after the kill. After this time, no later control run can show
  that the kill is wrong. The other such kills get their line at the end of the
  run. A run that a crash ends thus loses the `error` kills that have no line
  yet, and a resumed run does them again.
- A `timeout`, `flaky`, `runtime_error`, `no_coverage` or `pending` result
  is never in the journal. A survivor that the deadline kept from its retry
  is not in it. These mutants run again in a resumed run.
- The journal is not a report. The saved report and the `-o` file stay the
  report of a run.
- The run writes the journal with and without `--no-cache`. `--no-cache`
  turns off only the result cache.

`fallow mutation --resume` continues a run:

- The run reads the journal before the mutant runs. The dry run always
  runs, because it gives the covering tests.
- The header must match the run. The fingerprint has the journal format,
  the Fallow version, the runner, the runtime name and version, the run
  directory hash (each planned path and its instrumented text), the runner
  config, the scope, the operators and `--allow-side-effects`. A header of
  other inputs exits `2` with `FALLOW_MUTATION_RESUME_MISMATCH`. The message
  names each input that differs, with both values. The reach selection
  probes change the run directory hash, so the journal of a run with other
  probes does not match, for example a run with `--no-cache` after a run
  without it, or the first run after an upgrade.
- The fingerprint sorts the operators and removes duplicates. It writes the
  paths of a `paths` scope relative to the root, without `.` parts, sorted
  and without duplicates. `./src/a` and `src/a` give one fingerprint.
- `--max-mutants`, `--mutants-per-line`, `--time-budget`,
  `--mutant-time-cap` and `--concurrency` are not in the fingerprint. A run that `--max-mutants` or the time budget
  stopped can continue with other limits. A resumed result takes a place in
  the `--max-mutants` limit, the same as a cached result.
- `--function-scope` can add mutants. That changes the instrumented text and
  the run directory hash, so a resume that changes the option exits `2` in
  this case.
- The entry probes of `--reach-selection on` and `check` are part of the run
  files, so a journal of a run with `off` does not match a run with `on` or
  `check`, and the reverse. A run of kill matrix targets has no probes, so
  the mode does not change its journal.
- A journal result whose key does not match the key of this run is
  rejected, for example after a change to a covering test file. The result
  is not reused from the journal. The mutant runs again, or its status comes
  from the result cache.
- With no journal, or a journal without a valid header, the run starts from
  the beginning. It does not exit. The `resume.note` field says why, and the
  human output prints it.
- The run checks the journal size before it reads the file. A journal over
  64 MiB, or a journal that does not read, is not read. The run moves it to
  `journal.jsonl.unread`, so no earlier result is erased, and starts from
  the beginning with a note. When the move fails, the file stays and the run
  writes no journal.
- The run parses each line as bytes. A last line that an interrupt cut, also
  inside a multibyte character, is one bad line. The other lines stay.
- A resumed result has `resumed: true` in `mutants[]`, not `cached: true`.
  It counts in the score and the coverage the same as a result of this run.
  The result cache stores it, because the interrupted run did not save its
  cache.
- A run with no mutant that needs a test run reads no journal. Its
  `resume.note` says so.

The report of a `--resume` run has a `resume` object: `journal`, `reused`,
`rejected`, and `note` when the run did not read a journal. `journal` is
relative to the root. When the cache directory is outside the root, it is
absolute, because the report has no other cache path to follow. The file
stays only when the run did not complete. The object is absent without
`--resume`. The human output prints one `Resumed:` line.

The lifecycle of the journal:

- A run without `--resume` replaces the journal when its runner starts.
- A `--resume` run keeps the valid lines of a matching journal and appends
  its new results. It drops a last line that an interrupt cut.
- A run with `completion.status: complete` removes the journal after it
  saves `last-report.json`. When the save fails, the journal stays. A run
  that started no test runner did not write or check the journal, so it
  never removes it.
- A `partial` run, for example after `--time-budget` or `--max-mutants`,
  keeps the journal, so a later `--resume` continues it. An interrupted run
  and a run that exits `2` also keep it.
- A failed journal write adds a `journal-write-failed` error and keeps the
  run result.
- A start writes the journal to `journal.jsonl.<pid>.tmp` and renames it. A
  failed start removes its temporary file. A start also removes each
  temporary journal file older than one hour, which a run that ended before
  its rename leaves.
- Two concurrent runs on one project write the same journal file, so the
  journal of one run can replace the journal of the other.
- The scheduler talks to the journal through the `OutcomeJournal` trait in
  `crates/mutation-runner/src/mutation/scheduler`. The file lives in
  `crates/mutation-runner/src/mutation/journal`. The CLI removes a finished journal
  through `fallow_mutation_runner::mutation::remove_finished_mutation_journal`. MCP does
  not run mutants, so it has no resume option.

## Run directory

The run writes the instrumented files, `paths.json` and the runtime hooks to
`<cache dir>/mutation/runs/<content hash>/`. The hash covers each planned
path and its instrumented text, so two runs of the same plan share one
directory.

- The write goes to a `.staging-*` directory below `runs/`, which the run
  renames into place. A crash or a concurrent run never leaves a partial
  directory, and a run that reads the directory never sees a partial file.
- A directory whose files have the expected content is used again without a
  write. A directory with other content is replaced in one rename.
- Each run records its use in a `.last-used` marker file. At the start of a
  run, Fallow removes the run directories that are not among the 5 most
  recently used ones and that no run used in the last hour. The hour keeps
  the directory of a concurrent run. The run never removes its own
  directory. A `.staging-*` directory older than one hour, which a crash can
  leave, is also removed.
- A run with authored mutants uses an `authored-*` directory instead. These
  rules do not apply to it (see "Authored mutants").
- The Vitest companions keep the persistent transform cache of Vitest in a
  `vitest-transforms-<digest>` folder of the run directory. Each companion of
  a run, and each later run on the same run directory, then reads the
  transform of a module that another companion made, so the shared modules
  are transformed one time and not one time for each companion. The cache
  holds no request of a file that the run directory maps: the key of an
  entry covers the original file text, and a cached module skips the copy
  of the run directory. The digest covers each lockfile that Vitest reads
  for the key of its cache and the Vitest version. A changed lockfile gives
  a new, empty folder, so Vitest never clears a folder that a running
  companion reads. The folders go with the run directory. Each inline
  project uses this folder, also when its config sets another one.

## Type check of survivors

`--typecheck` (or `mutation.typecheck: true`) sends each `survived` mutant to
the TypeScript-Go companion of `--type-aware` after the tests. Other mutants
are not checked, so the cost grows with the number of survivors only. The
value `--typecheck=all` also checks the mutants before their tests. See
[Type check before the tests](#type-check-before-the-tests).

- The companion applies one mutant at a time to an in-memory copy of its file.
  It never writes a project file.
- It compares the error diagnostics of the mutated file with the diagnostics
  of the original file. The comparison uses the diagnostic code and message,
  because the positions move. An error that the original file already has
  does not count.
- A survivor with a new error gets the status `compile_error`, and
  `type_error_codes` lists the codes (at most 8). The mutant does not count in
  the score, and it counts as covered.
- The check reads only the mutated file. A mutant that breaks only another
  file, for example a caller of a function with an inferred return type,
  stays `survived`. The check also does not run Vitest type tests, so the
  `typecheck-not-run` note stays.
- A survivor that removes an optional-chaining link or a nullish fallback
  can get an advisory hint. The mutants `a?.b` to `a.b`, `a?.()` to `a()`,
  `a?.[k]` to `a[k]` and `a ?? b` to `a` (`nullish-fallback`) change nothing
  when `a` is never `null` or `undefined` at run time. The companion reads
  the declared type of `a` in the original file. When the
  type excludes `null` and `undefined`, and the mutated file type-checks, the
  survivor gets `equivalence_hint: "type-non-nullish"`. The status stays
  `survived`, and the mutant stays in the score. `typecheck.hinted` counts the
  hinted survivors, and `typecheck.checked` counts them too. The human report
  and `fallow mutation tasks` show one line under a hinted survivor: if no
  runtime value can be nullish, the mutant is equivalent, and a verdict file
  (`--verdicts`) records it.
- The hint is advisory and can be wrong. A type does not prove a run-time
  value. Two examples: a method that a caller detaches
  (`const read = box.read; read()`) loses its `this`, so `this?.value` returns
  `undefined` and `this.value` throws; and a function that declares the
  return type `{ b: number }` but returns the result of `JSON.parse("null")`,
  so `parse(s)?.b` returns `undefined` and `parse(s).b` throws. The hint
  rules are conservative on purpose, but they do not cover each such case.
  Read the code before you write a verdict.
- A verdict for a hinted survivor sets the status `equivalent` and removes the
  hint. `typecheck.hinted` counts the hints that stay in the final report.
- The hint needs `strictNullChecks` (or `strict`) and
  `noUncheckedIndexedAccess` in the `tsconfig.json` of the file, because
  without the second option `xs[0]` has a non-nullable type and is `undefined`
  for an empty array. The file must be a TypeScript file.
- The hint reads the declared type of the receiver, not the type that control
  flow narrowing gives at the use. A call can invalidate a narrowing that the
  checker keeps, so `if (a) { reset(); a?.b }` gets no hint when `a` is
  declared as `T | undefined`. The receiver can be a parameter, a local
  binding with an initializer, a property, a call to a function with a
  declared return type, `this`, or a fresh value (`new`, a literal).
- The hint does not apply to `any`, `unknown`, a type parameter, or a union
  with `null` or `undefined`. It does not apply to an assertion (`as`,
  `<T>x`, `x!`) anywhere in the receiver, or in the initializer of a local
  binding that the receiver reads. It looks through parentheses and
  `satisfies`.
- For `a ?? b`, the hint does not apply when `a` is an optional chain, for
  example `o?.items.map(f) ?? []`. The chain gives `undefined` when a link
  short-circuits, whatever the declared type of its last call.
- The hint does not apply to a declaration that no code in the project
  checks: a `declare` variable, a variable in a `.d.ts` file, a binding
  without an initializer, a `for` or `catch` variable, a destructured
  binding, a class property with `!` or `declare`, and a class property
  without an initializer that the constructor does not assign in its body. An
  element access (`xs[0]`) and a call without a declared return type get no
  hint either. A `let`, `var` or parameter binding that any code assigns
  after its declaration gets no hint: the check counts `=`, compound
  assignment, `++`, `--`, destructuring targets, `for` loop targets and
  assignments in closures. A top-level `let` or `var` of a script file gets
  no hint.
- A hinted survivor still gets the compile check. A hinted mutant whose
  mutated file does not type-check is a `compile_error` without a hint. The
  report names a code, not the expression, because the report holds no
  project text. The `file`, `line` and `column` of the mutant locate the
  receiver. The hint comes from the same companion request as the compile
  check, and only a survivor gets it.
- A survivor that the checker cannot check stays `survived`. The reasons are
  `no-project` (no `tsconfig.json` includes the file), `not-type-checked`
  (`// @ts-nocheck`, or a JavaScript file without `checkJs`),
  `source-changed`, `file-missing` and `unsupported-file` (a Vue, Svelte or
  Astro component). `typecheck.skipped` counts them.
- The run does not send a component survivor to the companion. The
  TypeScript checker cannot read a component file, so the run gives it the
  reason `unsupported-file` directly.
- The run looks for the companion before the tests start. When no trusted
  companion exists, the run exits with code 2 and
  `FALLOW_MUTATION_TYPECHECK_UNAVAILABLE`. Discovery is the same as for
  `--type-aware`: `FALLOW_TYPE_AWARE_BIN`, the npm wrapper, or a sibling of
  the Fallow executable.
- When the companion fails after the tests, the survivors keep the status
  `survived`. The report has `typecheck.completed: false`, an error with the
  code `typecheck-failed`, and the completion reason `typecheck-failed`.
  `typecheck.skipped` still counts the component survivors, because they
  never go to the companion.
- `typecheck` is absent from the report when the option is off. A run
  without the option never sets `compile_error`.
- `--plan --typecheck` exits with code 2, because a plan has no survivors and
  runs no mutant. The config key has no effect on a plan.
- The protocol operation is `mutant-typecheck` in
  `crates/engine/type-aware-protocol.json`. It is a one-shot request; a semantic
  session refuses it.

### Type check before the tests

`--typecheck=all` (or `mutation.typecheck: "all"`) checks each covered mutant
before its tests run. A mutant with a new type error gets the status
`compile_error` and runs no test. `--typecheck` and `--typecheck=survivors`
are the same mode, and they check the survivors only.

| Mode | A mutant with a type error that a test would kill | A mutant with a type error that survives |
|---|---|---|
| off | `killed` | `survived` |
| `survivors` | `killed` | `compile_error` after its tests |
| `all` | `compile_error`, no test run | `compile_error`, no test run |

- The score of the two modes can differ. The `all` mode removes each mutant
  with a type error from the score, also one that a test would kill. Compare
  scores of the same mode only, and set `--min-score` for the mode that the
  project uses.
- The check runs after the dry run and before the first mutant run. It reads
  only the mutants that need a test run: a mutant with a result from the
  result cache or from the journal of `--resume` keeps that result. So an
  `all` run after a `survivors` run can report a cached `killed` for a mutant
  with a type error. `--no-cache` gives each mutant a new result.
- The file whose mutants have the most estimated test time goes first. One
  companion request has at most 500 mutants, and the requests run one after
  the other. The mutant runs start after the last request.
- A mutant that type-checks runs its tests. When it survives, the run does not
  check it again, and it keeps the `type-non-nullish` hint of the first check.
- A mutant that the checker cannot check runs its tests as usual. When it
  survives, the check of the survivors reads it and reports the reason.
- An error that the original file already has does not count, as in the check
  of the survivors. A mutant in such a file runs its tests unless it adds
  another error.
- When a request fails or times out, the check stops. The mutants with a
  result keep it, and the other mutants run their tests. The report gets an
  error with the code `typecheck-before-tests-failed`. This error does not
  make the run partial, because the check of the survivors reads the
  remaining mutants.
- The check starts no request after the end of `--time-budget`. A request
  that already runs can end after it.
- The result cache and the journal do not store a `compile_error`, because a
  type can come from a file that no part of the cache key covers. Each run
  checks such a mutant again. A `--resume` run checks only the mutants
  without a stored result.
- A mutant that the check removes keeps its place under `--max-mutants`, so
  the same mutants are selected in each mode.
- A whole-file overlay edit of `--mutants` gets its check after the tests in
  each mode.
- The report has the mode in `typecheck.mode`. In the `all` mode,
  `typecheck` also has `prechecked`, `compile_errors_before_tests`,
  `unchecked_before_tests` and `precheck_ms`. The fields `survivors`,
  `checked`, `compile_errors` and `skipped` count the check after the tests
  only, so the total of the type errors is `compile_errors` plus
  `compile_errors_before_tests`. `hinted` counts all the hints.
- A mutant that the check removes has `rejected_before_tests: true`. The
  counts of the report and of its function have the number of these mutants in
  `compile_error_before_tests`, as a part of `compile_error`. Each field is
  absent when no such mutant exists. The CI summary does not count these
  mutants as mutants that ran.
- A kill matrix needs a test run of each mutant. With `--kill-matrix`, a
  mutant that the check removes has `kill_matrix_complete: false`. The matrix
  then has the status `incomplete` with the reason
  `incomplete-mutant-results`, and it has no redundant test candidates. With
  `--kill-matrix-for`, this applies to each target with a test that covers
  the mutant. Use `--typecheck` without `all` for matrix evidence.
- `timings.typecheck_ms` includes `precheck_ms`. `timings.mutants_ms` does
  not.

`all` does not always make a run faster. It saves time when this value is
larger than the check time of one mutant:

    share of mutants with a type error * mean test time of one such mutant / workers

A measurement on `src/math` of
[`es-toolkit`](https://github.com/toss/es-toolkit) (commit `8858353`,
`strict`, Vitest 4.1.10, 205 mutants, 4 workers, `--mutant-time-cap 20s`)
shows a project without a gain. Each value is the median of 4 runs, with the
range in parentheses. The modes ran in alternating order on a shared host
with 32 cores and a load average of 53 to 528, so the ranges are wide.

| Run | `survivors` wall time | `all` wall time |
|---|---|---|
| Cold | 228 s (189 to 247) | 235 s (206 to 260) |
| Warm (second run, same cache) | 182 s (164 to 202) | 161 s (103 to 252) |

- The ranges overlap, so the measurement shows no difference in wall time.
- The check of 204 mutants took 12.5 s (5.4 to 24.4), or 61 ms (26 to 120)
  for each mutant.
- 49 of the 204 mutants (24%) had a type error. In one `survivors` run, their
  tests took 588 ms on average (median 61 ms) and 28.8 s in total, which is
  about 7 s with 4 workers. The tests killed 46 of them, and 3 were `flaky`.
- The score was 0.886 to 0.888 in the cold `all` runs and 0.912 to 0.914 in
  the cold `survivors` runs.
- A warm `all` run checked 64 mutants again: the 49 mutants with a type error
  and 15 mutants without a stored result.

Use `all` for a project with slow tests, or to keep mutants with a type error
out of the score.

## Constant parameter hint

A `negate-condition` survivor can get the advisory hint
`equivalence_hint: "constant-parameter"`. The hint needs no option and no
companion.

```ts
export const load = (id: string, strict: boolean) => {
  if (!strict) return fallback(); // each call passes `true`
  return read(id);
};
```

Each visible call passes `true` for `strict`, so `!strict` is always `false`.
The mutant `if (false)` changes nothing for these calls, and no test can kill
it through a real caller. The mutant `if (true)` changes the result, so it
gets no hint.

- The test of the condition must be a parameter `p`, `!p` or `!!p`: the test
  of an `if`, a `?:` or a loop. A test that combines the parameter with other
  values, such as `p && q`, gets no hint.
- Each visible call must pass the same literal for the parameter. The hint
  uses the call evidence and the closed-world gate of the `constant-parameter`
  dead-code rule, also when the project sets the rule to `off`. A function
  that the gate blocks gets no hint. For example, a value reference to the
  function, an export of an entry point, a public API export, or fewer calls
  than the rule needs blocks it. When `dynamicallyLoaded` matches at least one
  analyzed JS, TS, or component module, the gate scopes computed `import()` and
  `require()` loads to those matched files. A module that only tests reach gets no hint,
  because the rule reads runtime code only. A test call counts as a call.
- An inline or file suppression of `constant-parameter` removes the hint for
  that function too. A severity in `rules` or in `overrides` does not change
  the hint, because the severity decides only what `fallow dead-code`
  reports.
- A run computes the call evidence only when it runs `negate-condition`.
- The literal decides the value of the test as JavaScript does: `false`,
  `null`, `undefined`, `0`, `-0`, `NaN` and `""` are falsy. When each call
  passes `undefined` for a parameter with a default value, the default
  applies, and the survivor gets no hint.
- The hint is advisory. The status stays `survived`, and the score does not
  change. A caller outside the project, for example a user of a published
  package, can still pass another value. Read the callers before you write
  a verdict. A verdict for a hinted survivor sets the status `equivalent` and
  removes the hint.
- `typecheck.hinted` counts only the `type-non-nullish` hints.
- The human report and `fallow mutation tasks` show one line under a hinted
  survivor.

## Mutant ID epochs

The integer `id_epoch` identifies the rules that produce a mutant ID.
New reports and plans use epoch 2. A report, plan or verdict document
without this field also uses epoch 1. The epoch is independent of
`schema_version`. Copy the epoch and the review keys from the same report
when you write a verdict document.

### What keeps an ID stable in epoch 2

An operator mutant has a 16-digit lowercase hexadecimal ID. Fallow hashes
the project-relative path, the chain of enclosing names, the anchor
fingerprint, the edited token range within the anchor, the operator, the
edit recipe and an occurrence number. The anchor is the innermost function,
a field or property for its initializer, or the top-level statement.
Names distinguish bindings, methods, getters, setters, fields and static
members. An anonymous default export gets a default segment. Other anonymous
functions and computed keys add no name.

Whitespace and ordinary comments can move a mutant without changing its ID.
Fallow keeps literal content, type annotations, directives, JSX pragmas and
the syntax tree structure. A line break that changes automatic semicolon
insertion can therefore change IDs. Copied operands use the same fingerprint
rules. Inserted text, including base text in a `reverted-change` edit, uses
its exact bytes. Padding and statement guards added during emission have no
effect. Authored edits retain their own byte-based identity.

Equal inputs get occurrence numbers starting at zero in source order across
all script blocks of the file. Assignment precedes filtering, so selecting
only the second of two equal statements gives it the same ID as a full run.
A collision between distinct inputs stops planning with exit code 2.

### Reading earlier results

Fallow discards earlier result and dry-run caches. A journal from another
epoch cannot resume. Start a run without `--resume` to replace it.

If the saved epoch differs from the current epoch, CI summaries and human
output can still show the saved results. Tasks and inspect packets keep the
saved epoch and omit the code and cached witness values. Inspect returns
`status: stale` and `stale_reason: id-epoch-mismatch`.

Export, replay, `--compare`, `--recheck` and `--verdicts` require the current
epoch. A mismatch exits with code 2 and `FALLOW_MUTATION_ID_EPOCH_MISMATCH`.
Run `fallow mutation --format json` to get a new report. Check the new IDs
before you use them in a verdict document.

Each mutant ID must be unique in a plan or saved report. When two runs
share an ID, `--compare` requires the same file and operator in both rows.
A duplicate ID in the saved report or an inconsistent pair exits with
code 2 and `FALLOW_MUTATION_REPORT_INVALID`.

## Verdicts for equivalent mutants

A verdict document replaces an inline suppression comment:

```json
{
  "schema_version": "1",
  "id_epoch": 2,
  "verdicts": [
    { "review_key": "af2c40e2af23f131", "verdict": "equivalent", "note": "same result for each input" }
  ]
}
```

- `review_key` is the `mutant_id` from the report. Use the same `id_epoch`
  as that report.
- For an authored mutant (`--mutants`), `review_key` is the entry `id` or the
  `mutant_id` of its result. The effects are the same, and a verdict for a
  `does_not_apply` entry is `deferred`. The verdict changes only the
  `authored` section, so the score stays the same.
- A verdict for a `survived`, `no_coverage` or `flaky` mutant sets the status
  `equivalent`. A verdict for a killed, timed-out or `compile_error` mutant is
  `contradicted`, and the status stays. A verdict for a `pending`, `runtime_error` or `pruned`
  mutant is `deferred`. A verdict that matches no mutant is `unmatched`; one
  document can serve many scoped runs.
- A malformed document, an empty `review_key` or a duplicate `review_key` stops
  the command with exit code 2 before any test runs. Unknown fields are
  refused. The check is `fallow_mutation_runner::validate_mutation_verdicts`.
- The join is `fallow_mutation_runner::apply_mutation_verdicts`. The report records the
  document digest and each list under `verdicts`. A run without `--verdicts`
  has no `verdicts` key.
- Version 1 still runs the mutants that a verdict marks. The join happens after
  the run.

## Authored mutants

`--mutants <file>` reads a JSON array of authored edits:

```json
[
  {
    "id": "retry-skips-write",
    "source": "src/retry.ts",
    "find": "const ok = write(i);",
    "replace": "const ok = i > 1;",
    "intent": "the retry reports success without a write",
    "author": "reviewer"
  }
]
```

- `source_sha256` is optional. When it is set, the edit binds to that file
  digest, and another digest gives `source-changed`.
- The document is checked before any test runs. A malformed document, an
  unknown field, an empty or repeated `id`, an empty `find`, a `source` that
  is absolute or leaves the root, and a `source_sha256` that is not 64 hex
  digits exit 2 with `FALLOW_MUTATION_AUTHORED_INVALID`. The check is
  `fallow_mutation_runner::parse_authored_mutants`.
- The plan binds each edit to its file. `find` must occur exactly once,
  also when two matches overlap (`aa` occurs twice in `aaa`), and the
  patched file must parse. Otherwise the entry is `does_not_apply` with the
  reason `no-match`, `multiple-matches` or `parse-error`. A component file
  gives `unsupported-file`, a file that the scope does not select gives
  `out-of-scope`, and a selected file that the plan skips gives
  `file-skipped`.
- The plan applies an edit through the mutation switch of the instrumented
  copy (`crates/mutation/src/authored.rs`). The switch wraps a host node: an
  expression, or the statements of a function body or block. The host is
  the smallest such node around the edit whose patched text is a node of the
  same kind in the parse of the patched source. So an edit of `3` to
  `3 + 1` in `2 * 3` gets the host `2 * 3`, and the active switch runs
  `2 * 3 + 1`, not `2 * (3 + 1)`.
- A host never changes what the inactive switch runs. The finder skips a
  member callee or a tag (also `(a.b)()`), the operand of `delete`, an
  identifier operand of `typeof`, a direct `eval` callee, a link of an
  optional chain, and a function or class expression, also inside
  parentheses and TypeScript wrappers. When an edit has no host, crosses an
  operator site, or breaks the parse of the instrumented copy, the plan
  compares the original and patched syntax trees after removing comments
  and erasable TypeScript syntax (`crates/mutation/src/runtime_eq.rs`).
  Equal runtime trees give `does_not_apply` with the reason
  `no-runtime-change`. A runtime edit without a switch host binds as an
  overlay edit in the plan (`AuthoredBinding::Overlay`) and runs in the
  whole-file overlay pass after the switch run and its retries finish
  ([#6084](https://github.com/fallow-rs/fallow/issues/6084)):
  - The scheduler stops every switch companion first, then runs up to
    `concurrency` overlay processes in entry `id` order.
  - Each overlay process writes `<run dir>/overlays/<n>/<source path>` with
    the patched file immediately before starting, maps that file in
    `init.path_map`, runs the covering tests, shuts down the companion, and
    removes the overlay file. On a runner with `adopt` and `bail` (Vitest),
    the companion adopts the baseline test index and runs covering test files
    fastest-file-first with `mutant_id: null` and `bail: true`, stopping at
    the first failed test (within a single test file, Vitest preserves
    declaration order; `killed_by` is the first failing test observed before
    bail). When an overlay shifts positional task identities (for example
    `test.each` over an imported array), the adapter flags a mismatch and the
    scheduler falls back to `dry_run` on the same companion so tests match by
    fresh collected names. Runners without `adopt` run `dry_run` over the
    covering test files and pick the lexicographically smallest failing test
    id.
  - Covering tests follow the static-mutant rule: each passing dry-run test of
    the test files that reach the source file. No covering test or an unloaded
    source file gives `no_coverage` without starting a process.
  - A survivor and a timeout each get one retry in a new process (doubled
    watchdog limit for a timeout). A confirmed survivor and a kill store
    under `overlay:<patch_sha256>` in `results.json` and the outcome journal.
  - Overlay runs use the remaining `--time-budget` and respect
    `--mutant-time-cap`; an edit that does not start is `pending` and does
    not mark the scored `completion` as `partial`.
  - In `--kill-matrix-for` mode the overlay pass does not run, so an overlay
    edit reports `does_not_apply` with `not-switchable`.
  - Report entries of overlay runs carry `result.mode: "overlay"`, and
    `timings.overlay_ms` records the wall time of the overlay pass.
- The instrumented copy in the run directory holds the authored text while
  the tests run. No authored text stays after the run ends or after a
  signal stops the run. After a `SIGKILL` or a power loss, the text stays
  until the next `fallow mutation` run with the same cache directory
  starts. Fallow writes no patched project file and no patch file.
  - A run with authored mutants writes its own run directory
    `runs/authored-<unique name>/`, which no other run reuses.
  - The run removes the directory at the end, also after an error. A
    signal removes it after the companions end.
  - The run holds a lock on the owner file `runs/authored-<unique
    name>.owner`. Each later run removes each authored run directory whose
    lock is free, of any age.
  - The record pass of `--record-args` and the observe pass of
    `--survivor-causes` write their own authored run directories in the
    same way. `fallow mutation laws` does the same for its challenge
    entries.
  - `fallow mutation test-run` gives no dry-run facts for a plan with
    authored mutants, because the test command reads the run directory
    after Fallow ends. The mutation run then does its own dry run.
- The mutant id hashes the path, the entry `id`, the region and both texts.
  An edit with other text never reuses a cached result.
- The operators, the changed-line ranges, `--mutants-per-line` and
  `--max-mutants` do not filter authored mutants. An authored mutant never
  takes or frees a place of `--max-mutants`, so the operator mutants that
  run do not depend on it. The side-effect and the other prune rules still
  apply.
- With `--typecheck`, the check reads each authored mutant, whatever its
  test status. An authored mutant that does not type-check is
  `does_not_apply` with the reason `type-error`, also when a test killed it.
  The check runs after the tests. With `--typecheck=all`, the check of a
  covered switch edit runs before its tests.
- The report moves the authored mutants out of `mutants`, `functions` and
  `summary` into `authored`, so the score, the exit code, the completion
  and the gates do not change. Each entry has `id`, `author`, `intent`,
  `file`, `patch_sha256` (over the path, `find` and `replace`),
  `source_sha256`, `status`, `reason` and `result`. `result` holds
  `mutant_id`, `line`, `column`, `span`, `function`, `killed_by` and the sorted
  `covering_tests`: no time and no cache fact, so a repeat run gives the
  same bytes. The report never holds the `find` or `replace` text.
  `authored.counts` gives `total`, `detected`, `survived`,
  `does_not_apply` and `other`.
- The runner applies the same document rules to entries that a Rust caller
  builds. The API plan refuses authored entries.
- `--mutants` conflicts with `--plan`.

### Tasks, inspect and recheck of authored mutants

The report holds no text of an authored edit. The readers take the authored
mutants document of the run with `--mutants <file>`
(`crates/mutation-runner/src/mutation_authored_saved.rs`).

- A document entry is the patch of the report only when its
  `patch_sha256` is the digest of the report entry. The code needs the
  current file with the `source_sha256` of the report entry, and the `find`
  text exactly once, at the `span` of the report. A report of version 3.56
  has no `span`, so the binding of `find` gives it.
- `fallow mutation tasks` lists each `survived` or `no_coverage` authored
  mutant (including whole-file overlays) as a task with `operator: "authored"`
  and an `authored` object (`id`, `author`, `intent`, and optional
  `mode: "overlay"`). Without the entry, the task is stale with
  `patch-missing`. With another patch, it is stale with `patch-changed`.
- `fallow mutation inspect <id>` takes the entry `id` or the `mutant_id`. The
  packet has the `authored` object (with `mode: "overlay"` for whole-file
  overlays). A report of version 3.56 needs the document for the span of a
  packet and omits `mode`.
- `fallow mutation --recheck --mutants <file>` selects each open authored
  mutant (including whole-file overlays), or the authored mutants of `--mutant`,
  by entry `id` or `mutant_id`. `--mutant` splits its value at each comma, so
  name an entry whose `id` holds a comma by its `mutant_id`. Without `--mutants`,
  a recheck selects no authored mutant.
  Before a test runs, each selected entry must have the patch of the report
  (else exit 2, `FALLOW_MUTATION_AUTHORED_INVALID`), and its file the
  `source_sha256` of the report (else `FALLOW_MUTATION_SOURCE_CHANGED`). The
  run binds the entry to that digest, so the mutant id stays the id of the
  report. The recheck section lists the entry with `authored_id`. The merged
  report keeps `result.mode` on new and carried entries while each file keeps
  its digest; otherwise the file joins `stale_files`. Earlier `does_not_apply`
  entries (including `not-switchable` entries from older reports) are not
  selected.
- `--typecheck` checks selected whole-file overlay edits as it checks switch
  authored edits: a type error reports `does_not_apply` with
  `reason: "type-error"`. `--verdicts` matches overlay entries by entry `id` or
  `mutant_id`, and defers `no-runtime-change` entries.

## Claim validation

`fallow mutation claims --claims <file>` checks defect claims that a person
or a tool outside Fallow wrote. Fallow does not write the test and does not
judge the authority. It decides only facts that a run shows.

```json
{
  "schema_version": "1",
  "claims": [
    {
      "id": "proto-attributes",
      "test": {
        "file": "src/Parser.spec.ts",
        "id": "src/Parser.spec.ts::API > should preserve prototype-named attributes"
      },
      "authority": {
        "file": "README.md",
        "line": 92,
        "text": "`attribs` is an object mapping attribute names to values."
      },
      "control": { "ref": "8cfe1b888a" }
    }
  ]
}
```

- `test.id` is the test id of the runner, the same id as in `killed_by`.
- `control` has exactly one key: `ref` (a git ref) or `patch` (a
  root-relative patch that `git apply` applies to the current code). A
  patch must not change the test file, because the control runs the test
  of the claim.
- The command checks the document before any test runs. An invalid
  document, an unknown field, an empty or repeated `id`, a path that leaves
  the root (also through a symbolic link), a missing test file, a ref that
  is not a commit, a patch that does not apply, and a patch that changes the
  test file exit 2 with `FALLOW_MUTATION_CLAIMS_INVALID`. The check is
  `fallow_mutation_runner::validate_mutation_claims`, and the document schema is
  `MutationClaimsInput`.
- The command needs a git repository. It accepts a dirty worktree, because a
  new claim test is often not committed.

Each run is a dry run of the test file in a new companion, with no mutant.
The result of the named test counts: `pass`, `assertion`, `error`, `timeout`
or `missing` (the file did not load, the test does not exist, the runner
skipped it, or two tests share the id). Each side runs 3 times:

- current: the project root as it is.
- control `ref`: a detached snapshot of the ref, with the test file of the
  worktree copied in, so both sides run the same test on other code.
- control `patch`: a snapshot of `HEAD` with the changed and untracked files
  of the worktree, and the patch applied.
- placebo: a snapshot of `HEAD` with the changed and untracked files of the
  worktree, so the same code in another directory. A test that fails on the
  current code and passes on the placebo depends on its checkout (an ignored
  file, a cache, an absolute path), not on the code.

The snapshots use the snapshot code of `fallow audit`: they link the
`node_modules` folders of the worktree, and the command removes them at the
end. Unlike an audit snapshot, each file holds the exact bytes of the
commit, also a binary file. Each claim gets its own control snapshot, and
claims share one only when they have the same ref and the same test file.
The command makes each snapshot before the first test runs, so a file that
a test writes in the project never reaches a snapshot. A write that passes
a symbolic link of a snapshot is refused.

Fallow writes no project file. A test that runs on the current code can.
The command compares the worktree before and after the runs, and
`changed_paths` lists each path that changed (relative to the git
toplevel, sorted). The human output shows a warning for them.

The first rule that matches gives the verdict:

1. `error-not-assertion`: a run on the current code failed, and the failure
   was not an assertion.
2. `passes-on-current`: each run on the current code passed.
3. `unstable`: the current runs mix passes and assertion failures, or the
   control runs mix passes and failures.
4. `fails-on-control`: each control run failed.
5. `stale-authority`: `authority.text` does not start on line
   `authority.line` of `authority.file` in the worktree. Line ends compare as
   `\n`, and the text can span lines.
6. `placebo-flip`: a placebo run did not fail with an assertion. Only the
   kind of the failure counts, not its message.
7. `confirmed`.

- The control runs only when the current runs did not decide, and the
  placebo runs only for a claim that reaches rule 6. `control` and `placebo`
  are absent when they did not run.
- The claims come back sorted by `id`, and the report holds no duration, so
  a repeat run and a run of the same claims in another order give the same
  bytes.
- The exit code is 0 for each valid document, also when no claim is
  confirmed. The verdicts are data. The command changes no mutation score
  and no gate.
- A companion that does not start on the current code stops the command,
  because then no claim can get a verdict. On a control or a placebo it
  gives the run `error`.
- The command runs the tests of the project on the code of the control
  ref. Run it only on a ref that you trust as you trust `npm test`.


## Changed test verification

`fallow mutation verify-tests --base <ref>` checks that the test files of a
change detect the production change. A test detects the change when it
passes on the head code and fails with an assertion on the base code. The
command answers one question: does the new or changed regression test fail
without the fix?

- The base code is the merge base of `--base` and `HEAD`. Without `--base`,
  the command finds the base ref the same way as `fallow mutation`.
- The command selects the runner test files that the diff adds or changes,
  with the changed and untracked files of the worktree. A type test, a bench
  file and a test helper are not runner test files. A deleted test file is
  not selected.
- The head side is a snapshot of `HEAD` with the changed and untracked files
  of the worktree. The base side is a snapshot of the merge base with the
  head version of each selected test file. Other changed files, such as
  fixtures and test helpers, stay at their base version.
- The snapshots are the exact snapshots of `fallow mutation claims`. Both
  sides run in a snapshot, so both sides see the same kind of checkout, and
  the command makes both snapshots before the first test runs.
- `production_changed` compares the worktree with the merge base, so a
  change that a later commit or the worktree undoes does not count. When
  each file that differs is a selected test file, the base code is the head
  code and `production_changed` is false. Then the tests run only on the
  head side, and each test that passes there is `passes-on-base`.
- A package manager links a workspace package in `node_modules` with a
  relative link. In each snapshot, the command links such a package to its
  copy inside the snapshot, so a test that imports the package by name runs
  the code of that side. Other dependencies stay linked to the worktree.
- A worktree file that a symbolic link replaced gets the content of the
  link target in the head snapshot.

Each selected file runs 3 times on the head side, as a dry run in a new
companion. The test ids of the head runs are the tests of the file. A file
whose head runs report no test gets the status `no-tests`, and `head_runs`
tells for each run whether it reported no test, passed the timeout, or gave
no result. A run that reports an error outside each test, such as a throw
in an `after` hook, gives each passed or failed test of that run the outcome
`error`. When a test passes on each head run, the file runs 3 times on
the base side. The first rule that matches gives the verdict of a test:

1. `fails-on-head`: each head run failed with an assertion.
2. `timeout`: a run on the deciding side passed the timeout.
3. `setup-or-import-error`: a run on the deciding side failed outside an
   assertion, or the test was missing or skipped. On the base side this is
   often a test that imports an export that the base code does not have.
4. `flaky`: the runs on the deciding side mix passes and assertion failures.
5. `fail-to-pass`: each base run failed with an assertion.
6. `passes-on-base`: each base run passed.

The deciding side is the head side for rules 1 to 4 when a head run did not
pass, and the base side otherwise. `base` is absent when the base side did
not run.

`summary.passed` is the gate. It is true when no file was selected, or
when each test passes on each head run, each file reports tests, and at
least one test is `fail-to-pass` or `production_changed` is false. The
command exits with code 1 when `summary.passed` is false, and with code 2
for a base ref that is not a commit or has no merge base with `HEAD`
(`FALLOW_MUTATION_VERIFY_TESTS_INVALID`)
or a snapshot that git cannot make
(`FALLOW_MUTATION_VERIFY_TESTS_SNAPSHOT_FAILED`). The output kind is
`mutation-verify-tests` with its own `schema_version` `"1"`. The files come
back in path order and the tests in id order, and the report holds no
duration. The human output lists each test that is not `passes-on-base`,
and one count of the `passes-on-base` tests for each file.

- `changed_paths` lists each project path that the test runs changed, as in
  `fallow mutation claims`.
- The command runs the tests of the project on the base code. Run it only
  on a ref that you trust as you trust `npm test`. The GitHub Action and the
  GitLab template do not run it.
- `scripts/mutation-signal.mjs` measures the same fact (fact c) on the fix
  commits of a corpus. That script also runs a placebo pair. This command
  checks one change and has no placebo, because both sides already run in
  snapshots.

## Adopted laws

`fallow mutation laws --laws <file>` checks laws that a project adopts. A
law is a rule over the results of one exported function, for example "a
swap of the two colors keeps the contrast ratio". The project writes the
law, so the law is the authority. Fallow does not infer or generate laws or
inputs. It decides only what the calls show.

```json
{
  "schema_version": "1",
  "laws": [
    {
      "id": "contrast-symmetry",
      "target": { "file": "laws/contrast.ts", "export": "contrast" },
      "predicate": { "kind": "symmetry", "swap": [0, 1] },
      "equality": { "kind": "exact" },
      "cases": [
        { "id": "purple-peach", "args": ["hsl(258 24% 36%)", "hsl(13 62% 77%)"] }
      ],
      "calibration": {
        "case": { "id": "black-white", "args": ["#000", "#fff"] },
        "wrong": 1
      },
      "challenge": [
        {
          "id": "round-second-color",
          "source": "src/plugins/a11y.ts",
          "find": "getContrast(this.rgba, instance2.rgba)",
          "replace": "getContrast(this.rgba, instance2.toRgb())",
          "intent": "rounds only the second color",
          "author": "maintainer"
        }
      ]
    }
  ]
}
```

- `target` names a module and an export. A method or a plugin is no export,
  so the project can add a small module that calls it, as in the example.
- `args`, `expected` and `wrong` are JSON values in the replay encoding of
  `fallow mutation inspect --replay`: plain JSON, or a `$replay` tag for a
  value that JSON has no form for.
- Each predicate compares a left and a right value:
  - `equals` (`expected`): left `expected`, right `f(...args)`.
  - `symmetry` (`swap`, two 0-based argument positions): left `f(...args)`,
    right `f` with the two arguments exchanged.
  - `round-trip` (`inverse`, an export of the same module): left the first
    argument, right `inverse(f(...args))`.
  - `idempotent`: left `f(...args)`, right `f` with the first argument
    replaced by the left value.
- `equality` is `exact` (the default: equal JSON values, with numbers as
  JavaScript numbers, so `1` equals `1.0`, and with object keys, set items
  and map entries in sorted order) or `absolute` with a finite
  `tolerance` of at least 0 (two numbers, at most `tolerance` apart; other
  values compare as `exact`).
- `challenge` holds authored mutants in the entry format of `fallow mutation
  --mutants`, without `source_sha256`. Each id occurs one time in the
  document.
- The command checks the document before any call runs. An invalid
  document, an unknown field, an empty or repeated id, a case with too few
  arguments for its predicate, an argument with a `$replay` tag that no
  argument can hold, a path that leaves the root, a missing target
  or challenge file, and a challenge entry that gives no mutant exit 2 with
  `FALLOW_MUTATION_LAWS_INVALID`. The check is
  `fallow_mutation_runner::validate_mutation_laws`, and the document schema is
  `MutationLawsInput`.

Each observation is one replay request of the runner companion: the export
runs 3 times on each side, each call in a fresh worker with a fixed clock
and a fixed seed of `Math.random`. An observation of the unchanged code
uses a mutant id that no file holds, so all 6 calls run the unchanged code.
An observation of a challenge mutant reads its 3 mutant calls. Each read
call must give the same outcome and value. The JSON output lists these
fixed values in `parameters`.

For each law, the calibration runs first. The law must hold on the
calibration case, and it must reject `wrong` in place of the right value of
that case. A calibration that fails, also when the calibration case throws
or the export is not a function, gives each case of the law the verdict
`not-checked` and runs no challenge. A calibration shows that the predicate
and the equality can reject a wrong observation, so a tolerance that is too
wide cannot hide a defect.

The first rule that matches gives the verdict of a case:

1. `not-checked`: the calibration failed.
2. `error`: a call threw, timed out or did not load its module, or the
   export is not a function. One call that throws is enough, also when the
   other calls return. A violation whose repeat throws is an `error` too.
   `reason` says which.
3. `unstable`: the calls of one observation gave different results, or a
   violation did not repeat with a clock one day later and the next seed.
4. `violated`: the predicate rejected the two values. `left` and `right`
   hold them.
5. `holds`.

Each challenge mutant gets one result:

- `caught`: on a case that holds on the unchanged code, the mutant gives
  stable values that the predicate rejects, also with the second clock and
  seed. `case` names the first such case.
- `error-not-predicate`: no case caught the mutant, and on a case the mutant
  threw, timed out or gave unstable values. A throw is not a catch.
- `missed`.

- The laws, the cases and the challenge results come back sorted by id, and
  the report holds no duration, so a repeat run and a run of a reordered
  document give the same bytes.
- The exit code is 0 for each valid document, also when a case is
  `violated`. The verdicts are data. The command changes no mutation score
  and no gate.
- A companion that does not start stops the command. A companion that a
  call stopped starts again for the next call. When it does not start
  again, the command stops too.
- Two document paths of one file, for example through a symbolic link, run
  one module. `target_file` keeps the path of the document.
- `left` and `right` hold the values in a fixed form: numbers as
  JavaScript numbers, object keys, set items and map entries sorted.
- The calls run project code. `changed_paths` lists each project path that
  the calls changed.

## The change of a mutant

Each mutant of the `mutation` report and of the `mutation-plan` document has a
`change` object, for example `{"from": "??", "to": "&&"}`. The object tells
which edit the mutant makes, and it keeps the rule that a report holds no
source text.

- The collector sets the change when it makes the candidate. The type of each
  side is `&'static str` (`fallow_mutation::MutantChange`), so a side cannot
  hold text of the source file.
- A side is an operator token, a fixed literal (`true`, `false`, `undefined`,
  `void 0`, `""`, `''`, `"fallow"`, `'fallow'`), or a regular expression token
  (`^`, `$`, `[`, `[^`, a quantifier, or a class escape such as `\d`).
- A side that is project code is a placeholder. A `negate-condition` test is
  `<condition>`, also the missing test of `for (;;)`. A `removed-call`
  statement is `<call>`, and a `removed-chain-link` link is `<call>` with an
  empty `to`. A `return-value` argument or arrow body and a relational
  expression that becomes `true` or `false` are `<expression>`. A non-empty
  `string-literal` is `<string>`, and a non-empty template literal is
  `<template>`.
- The opt-in operators use `<statements>` for the statements of a block,
  function body or `case` clause, `<statement>` for a `throw` statement,
  `<array>` and `<object>` for a non-empty literal, and `<call>` for a
  replaced or removed call. A `method-expression` pair is the two method
  names, for example `{"from": "startsWith", "to": "endsWith"}`. A
  `nullish-fallback` change is `{"from": "?? <expression>", "to": ""}`. A
  `reverted-change` change is `{"from": "<function body>", "to": "<base body>"}`.
- A `regex-assertion` side is `(?=`, `(?!`, `(?<=`, `(?<!`, `\b` or `\B`.
- A `regex-literal` quantifier side is `+`, `*` or `?`, and a shortened
  range is `{"from": "{n,m}", "to": "{n}"}`.
- An empty side means that the edit removes the token, for example
  `{"from": "!", "to": ""}` for `unary-operator`.
- A report that an older version wrote has no `change`. `inspect` copies the
  saved value and does not add one.

## Inspect

`inspect` reads a saved `mutation` or `mutation-plan` document and the current
file. Without `--report`, it reads the report that the last run saved in the
Fallow cache. Pass the same `--root` and `--config` as the run, because the
config can move the cache directory. Without `--root` and `--config`, a
search from a subdirectory walks up to the git worktree root, so it finds the
report of a run at the project root and reads the files of that root. When no run saved a report, inspect exits
with code 2 and `FALLOW_MUTATION_NO_REPORT`. Each run replaces the saved
report, so an id from an earlier run exits with code 2 and
`FALLOW_MUTATION_UNKNOWN_MUTANT`. Pass `--report <file>` to read another saved
report. The report holds no source text,
so inspect instruments the current file in memory and finds the mutant by id
and span.

- `fresh`: the file has the SHA-256 digest of the report, and the instrumented
  file gives the mutant. The packet shows the original and mutated lines.
- `stale`: `file-missing`, `no-digest`, `source-changed` or
  `mutant-not-reproduced`. The packet shows no code, so a changed file never
  gives a wrong answer.

The run report lists a digest for each mutated file. The plan lists digests
only for the files that it instruments, so a plan mutant in a file that no test
reaches inspects as `no-digest`.

## Replay

`fallow mutation inspect <mutant_id> --replay` calls one export of the file of
the mutant with one input on the original code and on the mutant, and shows
the results side by side. Use it to find a ready test input for a survivor.
The replay runs project code: the module of the file and each module that it
imports. It runs no test.

- `--args <json>` gives the arguments as a JSON array, for example
  `--args '[2, 3]'`. Without `--args`, the replay runs up to 3 inputs that a
  `--record-args values` run recorded for the export (see Argument
  recording). It stops at the first witness, a timeout or an export that is
  not a function. An unstable input does not stop it, and when no input
  shows a witness, an unstable input is the result. `replay.inputs_checked`
  counts the inputs that ran, and `replay.input` is the input of the result,
  with its `input_id` and `source: "recorded"`. With no usable recorded
  input, the verdict is `not_replayable`, and the reason names the recording
  or the reasons of the calls.
- `--export <name>` names the export to call. The default is the export
  whose declaration holds the function of the mutant: `export function f`,
  `export const f = () => {}`, `export default`, or a local function that an
  `export { f as g }` list exports. A mutant in a nested function calls the
  outer export. A class or an object literal is not a function, so a mutant
  in a method needs `--export`. A mutant in top-level code, or in a function
  that no callable export holds, needs `--export` too, for example the
  export that reads the value.
- `--call-timeout <duration>` sets the limit of one call (default `5s`, at
  most `10m`). Another value exits with code 2 and
  `FALLOW_INVALID_MUTATION_OPTIONS`.
- The replay needs a `fresh` packet. A stale mutant exits with code 2 and
  `FALLOW_MUTATION_REPLAY_STALE`. The replay finds the mutant by its id and
  its span. When the current file gives no such mutant, it exits with code 2
  and `FALLOW_MUTATION_UNKNOWN_MUTANT`. `--args` that is not a JSON array
  exits with code 2 and `FALLOW_INVALID_MUTATION_OPTIONS`.
- The Vitest and `node:test` runners replay. The `bun test` runner exits
  with code 2 and `FALLOW_MUTATION_REPLAY_UNSUPPORTED`. A companion failure
  exits with code 2 and `FALLOW_MUTATION_REPLAY_FAILED`.

### Verdicts

The replay calls each side three times, in turns: original, mutant,
original, mutant, original, mutant. A side is stable when each of its calls
gives the same outcome and the same value. The comparison ignores the key
order of an object and the order of a set and a map, because a deep
equality check of a test does not see it. An outcome is part of the value:
a `threw` call never equals a `returned` call.

| Verdict | Meaning |
|---|---|
| `witness` | Both sides are stable, and they differ. A test with this input can kill the mutant. |
| `no_witness_found` | Both sides are stable and equal for each input. The reason says `no witness found (N inputs, source, 3 calls of each side)`. Another input can still show a difference. |
| `unstable` | The calls of one side differ, for example from a source of random values that the replay does not fix. A difference that does not repeat is never a witness. |
| `timeout` | A call did not end before the call limit, or the replay did not end before its wall limit. The module load, the original or the mutant can block. |
| `not_callable` | The export is not a function. |
| `not_replayable` | The replay did not run: no export holds the mutant, or the file is a component file. `reason` says why. |

A replay never gives the verdict `equivalent`. Equal results say only that
this input shows no difference. Use `--verdicts` to record an equivalent
mutant after a review.

### Replay contract

The runner companion owns the replay contract. Its version is
`replay.contract_version` in `crates/mutation-runner/mutation-runner-protocol.json`, and
the output gives it as `replay.contract_version`. Version 1 has these rules:

- The API sends one `replay` request with the file, the export, the mutant
  id, the arguments, the number of calls of each side, the call limit, the
  fixed clock and the seed. The companion answers with `replay_result`: one
  record for each call, in call order, with the side, the 1-based index, the
  outcome (`returned`, `threw`, `timed_out` or `not_callable`), the value and
  a short text. The API decides the verdict.
- Each call runs in a new worker with new modules: Vitest runs the replay
  test file once for each call, and `node:test` starts a new Node process
  for each call. So module state, globals, the environment and the timers of
  one call never reach the next call or the other side. A switch in
  top-level code runs once at import, so the load counts as part of the
  call: the mutant is active when the module evaluates, and an error that
  the load throws is a `threw` outcome.
- Each call runs in an `AsyncLocalStorage` store with its own active mutant.
  A timer or a promise of one call reads the mutant of that call, also when
  it runs during a later call.
- A Node process that a call starts inherits the side through the
  subprocess preload in `NODE_OPTIONS`, for the original and for the mutant.
- In each call, the clock starts at 2026-01-01T00:00:00Z for `Date.now()`,
  `new Date()` and `Date()`, and at 0 for `performance.now()`. Each read
  moves the clock by 1 ms, so a busy wait on the clock ends. `Math.random`
  starts from seed 1. The runner can read the clock while it loads the
  module, so a value can be some milliseconds after the start, but it is
  the same on each call of a side. Values from the clock gave false
  witnesses before this rule. Other sources (for example
  `crypto.randomUUID()`, the network or the file system) are not fixed.
  They give `unstable`, never `witness`.
- A call that runs past the call limit is `timed_out`. The call timer uses
  the timers of `node:timers`, so fake timers of the project do not stop it.
  A synchronous endless loop of the mutant through instrumented code ends at
  the loop check. A loop that blocks the worker in other code ends at the
  wall limit of the request (the call limit and 20 seconds for each call,
  and 30 seconds more): the API stops the companion, and the verdict is
  `timeout`. A process that a `node:test` call starts and that outlives the
  call runs until the request ends, because the API stops the companion and
  its process tree after each replay request.
- Arguments use the replay encoding: JSON values, and objects with a
  `$replay` tag for `undefined` (`{"$replay": "undefined"}`), `NaN`,
  `Infinity` and `-0` (`{"$replay": "number", "value": "NaN"}`), bigints,
  dates, regular expressions, maps, sets and typed arrays (`{"$replay":
  "bytes", "type", "values"}`, with tagged special numbers). A plain object
  with an own `$replay` key is `{"$replay": "object", "entries"}`. A
  function, a symbol, a class instance (also a subclass of a built-in class,
  such as `Buffer`), a proxy, a stream, a DOM node, a cyclic value and an
  accessor property are not replayable as an argument. A hole of a sparse
  array becomes `undefined`, and the extra own properties of an array, a map
  or a date are not part of the value.
- Results use the same encoding, with more tags for values that cannot be
  arguments: `error` (`name` and `message`, no stack), `instance` (`class`
  and the own enumerable `fields`), `function` (`name`), `symbol`
  (`description`), `proxy`, `cycle`, `accessor`, `truncated` (more than 32
  levels or 10,000 values) and `unreadable`. A `timed_out` call has the value
  `null`, so read `outcome` before `value`. `text` is a short display text,
  and `duration_ms` is wall time, so these two fields can differ between two
  replays of the same input.

## Argument recording

`fallow mutation --record-args <shapes|values>` records the arguments of the
changed exported functions. A replay without `--args` uses them. Recording is
off by default.

- The record pass wraps each exported function that holds a planned mutant: an
  `export function`, an `export const` with a function value, and a local
  function or function value that an `export { a as b }` list exports. A
  default export declaration, a class, a method and an object literal get
  no wrap. A local that an export list names twice gets the wrap of its
  first name only.
- The arguments come from a record pass: after the mutant runs, a new
  companion runs the test files once more with the recorder on, from its
  own run directory. Only the files of this pass hold the wraps, and its
  test results count for nothing. The dry run and each mutant run load the
  files without the wraps, so recording never changes a result of the run
  or a key of the result cache. A wrap is a plain function that keeps
  `this`, `new`, the return value, the thrown error, `name` and `length`, but
  not the own properties, `toString` or the stack frames of the function.
- Only calls with no active mutant count. A function keeps up to 8 distinct
  inputs, in the order of the first call, and the pass encodes at most 64
  calls of each function. An input with a JSON text of more than 16 KiB, or
  a collection with more than 10,000 values, is "a value that is too large".
- A call whose arguments cannot be replayed counts under one fixed reason:
  `a function`, `a symbol`, `a proxy`, `a cyclic value`, `a class instance`,
  `a value that is too large`, `an accessor property`, `an object with a
  symbol key`, `an object that this runtime cannot check for a proxy`, `a
  value that cannot be read`, `a value under a secret key name` or `a string
  that looks like a secret`. A reason never holds text of the code or of a
  value. Without `util.types.isProxy` (Vitest browser mode, Node before
  20.16), each argument object is not replayable, because a read could run
  the traps of a proxy.
- The cache file `<cache dir>/mutation/recorded-args.json` keeps the inputs
  for 7 days. The file is readable only by its owner, and the cache
  directory has a `.gitignore` with `*`. Each `fallow mutation` run removes
  the expired entries, and a recording run replaces the entries of its
  functions.
- Before an input goes into the cache, the redaction removes each input
  that holds a value under a secret key name (a name that holds `token`,
  `secret`, `password`, `passwd`, `pwd`, `authorization`, `auth`, `bearer`,
  `jwt`, `apikey`, `accesskey`, `signature`, `cookie`, `credential`,
  `privatekey` or `session`, in any case and with `-` or `_`), also the key
  of a `Map`. It also removes each input with a string that looks like a
  secret: an `Authorization` scheme (`Bearer`, `Basic`), a PEM block, a URL
  with a password, a JSON Web Token, or a word of at least 24 characters
  with an entropy of at least 4.2 bits for each character, or a hex text of
  at least 32 characters. A word splits at `/`, `\`, `:`, `?`, `&`, `=`,
  `#`, `,` and `;` first, so a file path is no secret, but a word of base64
  characters also counts as a whole. A typed array of 16 to 512 bytes with
  a byte entropy of at least 3.5 bits counts as a key too. The input then
  counts as not replayable. The redaction is a heuristic: do not record in a
  project whose tests pass real credentials.
- `shapes` keeps only the types of the arguments, for example
  `["number", {"name": "string"}]`. A replay needs `values`.
- The report gets the object `recording`: the `mode`, `saved`, an `error`
  when the run recorded or saved nothing (for example `the runner records no
  arguments` for `bun test`), and for each recorded function its `file`,
  `export`, `input_count` and the `not_replayable` reasons, sorted by reason.
  The report, the export, SARIF, a PR comment and an uploaded artifact never
  hold an argument value.
- The output of `fallow mutation inspect --replay` is the exception: it is
  local output on stdout, and it shows the recorded input that it replays,
  with the results of both sides. Do not paste it where the values must not
  go.

## Tasks

`tasks` reads a saved `mutation` report and lists its open tasks as one
batch. A task is a `survived` or `no_coverage` mutant: a small change to the
code that made no test fail. The batch is the input for the next tests that a
person or a coding agent writes. `tasks` runs no code.

- The report comes from `--report <file>`, or else from the last run, with the
  same search as `inspect`. A `mutation-plan` document has no test results,
  so `tasks` exits with code 2 and `FALLOW_MUTATION_REPORT_INVALID`.
- Each task has the `mutant_id`, `file`, `line`, `column`, `operator`,
  `function` and `status` (the status of the mutant in the report), the
  source lines before and after the change
  (`original_lines`, `mutated_lines`), and the `covering_test_files`. A task
  holds no other source text. `inspect` gives the test ids and the static
  test files of one mutant.
- `covering_tests` has the files of `covering_test_files` with a count. Each
  entry has the `file` and the number of `tests` in it that reached the
  mutant. The highest count is first, and files with an equal count are
  sorted by path. The field is absent when no test reached the mutant. The
  count shows which file already runs the code. It does not show that a test
  there checks the result.
- `recheck` is the shell command that runs this one mutant again with the
  current tests: `fallow mutation --recheck --mutant <id>`. Run it from the
  project root. A stale task has no `recheck`, because a recheck refuses a
  changed file or patch.
- The `recheck` command repeats the `--report` and `--config` of the `tasks`
  call. For an authored task, it also repeats `--mutants`. A path inside the
  project root is relative to the root, and each other path is absolute.
  Fallow quotes a path for the shell when necessary. The command does not
  have `--allow-remote-extends`: add it when the config needs it.
- The source lines come from the current file, with the freshness rule of
  `inspect`. A task whose file changed after the run has a `stale_reason` and
  no lines.
- The tasks are sorted by operator priority tier (behavioral operators ahead of
  non-string literals, regular string literals, and structured logger noise),
  then execution rank, file, line, column and mutant id. `summary` counts
  the tasks, the `survived` and `no_coverage` tasks, and the stale tasks.
  `report_completion` is the completion status of the report: a `partial`
  report can miss tasks, because a `pending` mutant is not a task.
- `scope` is the scope of the run of the report: `kind` (`changed`, `all` or
  `paths`), the `base_ref` of a `changed` scope, and `files`. `files` lists
  each file with a mutant result in the report, sorted, also a file without
  a task. A result is each status other than `pruned` and `pending`. A mutant
  of a listed file that is not a task left the open tasks: a test killed it,
  or the report gives it another status that is not open. A mutant of a file
  that is not listed has no result in the report. In a `partial` report a
  listed file can still have a `pending` mutant. After a `--recheck`, the
  report keeps the results of the earlier run, so their files stay listed.
  `scope` is absent when the report has no scope.
- The exit code is `0`, also when the batch has tasks. The gate of a run is
  `--min-score`. A task path outside the project root fails the command with
  code 2 and `FALLOW_MUTATION_REPORT_INVALID`, as for `inspect`.

The human and the markdown output start with a short header, then one item
for each task:

```text
1. src/math/inRange.ts:48, function inRange (survived)
   current: if (minimum >= maximum) {
   changed: if (minimum > maximum) {
   tests: src/math/inRange.spec.ts (4 tests)
   recheck: fallow mutation --recheck --mutant 1f0c5d2ab9e47c36
```

The `tests` line shows the first three files of `covering_tests` and the
number of the other files.

The header says that one test can cover several items, and that an item that
no input can detect can be skipped. The markdown output puts the two code
lines and the `recheck` command in fenced blocks. The MCP tool `mutation` with kind `tasks` returns the JSON batch. It runs
no mutants.

### Witnesses

After a `fallow mutation --record-args values` run, the run replays the
recorded inputs of up to 20 open tasks, in rank order, in one companion of
the run, with a call limit of 5 seconds and within the time budget. Each
task with recorded inputs gets `witness` in the report: the `verdict`, the
`input_id`, `inputs_checked` and the `reason` of a verdict other than
`witness`. The report holds no value. The values of each witness go to
`<cache dir>/mutation/witnesses.json`, with the time to live and the file
mode of the recorded inputs, and a run replaces the witnesses of the
earlier run.

`fallow mutation tasks` adds `witness` to such a task: the reference of the
report, `replay_command` (`fallow mutation inspect <id> --replay`), and for
a `witness` verdict the cached `args` with the result of the current code
(`original`) and of the changed code (`mutant`). Read `witness.verdict`
first: only `witness` can have these values. A test with these arguments
that asserts the `original` value should kill the mutant. Run it on the
current code to confirm, because the replay ran with a fixed clock and seed
and a new worker for each call. A `threw` outcome means that the test
asserts the throw. The values use the replay encoding (see Replay
contract). A stale task, and a task whose cache entry expired, keeps the
reference and the command, but no value. A saved witness with a verdict
that the reader does not know reads as absent. The human output shows the input and both results. The markdown
output can go into a PR comment, so it shows only that a recorded input
shows a difference, and the command. The MCP tool `mutation` with kind
`tasks` gives the JSON packets, and its guide `fallow://tools/mutation` explains
the field. A verdict other than `witness` never means that the mutant is
equivalent.

The search covers the open tasks with recorded inputs in rank order. Each
task replays its recorded inputs in full, up to the first input that ends
the search, so its `verdict` and `inputs_checked` depend only on the inputs
and the calls, not on the clock (issue #5994). The time budget can only end
the list early, at a task boundary: a task starts only when the time left
gives a minute for each of its recorded inputs. A task after that point has
no `witness`. The check comes again after a companion start, because the
start uses time. Two limits stay wall clocks: the call limit of 5 seconds,
and the limit of one replayed input as a whole. A replay that passes either
limit gives the verdict `timeout`, which is never a witness, and the task
replays no more inputs. The search runs only after a record pass
that succeeded. The end check of the worktree comes after the search,
because the replays run project code. Two runs in one cache directory at
the same time can replace the witnesses of each other.

## Survivor causes

`fallow mutation --survivor-causes` runs an observe pass after the mutant
runs. The pass says why a test did not detect a `survived` mutant. It never
changes a status, the score or the exit code.

- The observe pass is one more dry run of each test file in a new
  companion, from its own run directory. Only the files of this pass hold
  the observers. The test results of the pass count for nothing, and no
  result cache key changes.
- An observer goes on each expression site with the purity of the
  logging-only rule: no call, no construction, no assignment, no update,
  no `delete`, no `await`, no `yield` and no function. At each evaluation,
  the observer evaluates each mutant of the site at the same program state,
  compares the value with the original value, and gives the original value
  back to the code. A getter, a proxy or a `valueOf` method can still run
  code, with the same accepted risk as the logging-only rule. A statement
  site gets no observer.
- The compare uses `Object.is`: `NaN` equals `NaN`, and `0` and `-0` differ.
  A `negate-condition` mutant sits on a condition or on an operand of `&&`
  or `||`, where only the truthiness decides the branch, so its observer
  compares truthiness.
- Only the passing tests of the observe pass give facts. An observation
  outside each test, also in the last `afterAll` hook of a file, counts as
  the module load. A runner that gives concurrent tests the union of their
  hits can name a concurrent test of the same file in `infected_by`.
- The observers send their facts as hit ids that start with `o`, so each
  runner supports the pass with no new request.
- Each `survived` mutant of an observed site gets `cause`:
  - `not-observed`: in a test, the mutant gave another value or threw, and
    the test passed. `wanted` is `assertion`. `infected_by` lists up to 3 of
    these tests, sorted.
  - `branch-never-taken`: the mutant replaces a boolean expression (a
    condition or a comparison) with `true` or `false`, and the expression
    had that value at each evaluation. `wanted` is `true-condition` or
    `false-condition`: the value that no test gave.
  - `not-infected`: the mutant gave the original value at each evaluation.
    `wanted` is `different-value`. `operands` lists up to 3 observed operand
    pairs of a binary or logical expression: the smallest in text order, so
    the order of the evaluations does not change them. A pair holds only
    numbers, booleans, `null`, `undefined` and big integers with a text of
    at most 32 characters, so a string never goes into the report.
- A survivor with no observation has no `cause`. `survivor_causes` counts
  the `classified` and the `unclassified` survivors, and its `error` says
  why the pass gave no observation, for example the end of the time budget.
- The observe pass compares values at the program state of the original
  code. A mutant that changes the state of a later evaluation can behave
  differently in a mutant run, so a cause is a hint, not a proof.

The deciding run gives a killed mutant its `failure_kind`. The values
are `assertion`, `error`, `crash` and `timeout`. A kill by `error` (a
thrown error that is not an assertion, also at module load) can come from a
crash of the changed code and not from a check of its result.
`summary.killed_by_error` counts these mutants. They still count as killed
in the score. The result cache and the journal keep no `failure_kind`, so a
`cached` or `resumed` kill has none, and `killed_by_error` does not count
it. A kill that a `--recheck` carries from the earlier report keeps its
`failure_kind`, so `killed_by_error` counts it when that kind is `error`.

A verdict that makes a survivor `equivalent` removes its `cause`, and a
`--recheck` merge counts the causes of the merged report again.
`fallow mutation tasks` copies the `cause` of a survived task into the
task.

## Export

`export` writes a saved `mutation` report in the open
`mutation-testing-report-schema` format, schema version 2. Mutation
dashboards and HTML report viewers read this format, so a team can keep the
dashboard that it uses. `export` runs no code.

```bash
fallow mutation src/utils.ts                     # run, and save the report
fallow mutation export -o mutation-report.json   # the report in the schema format
fallow mutation export --export-format html -o mutation-report.html   # one HTML page
```

- The report comes from `--report <file>`, or else from the last run, with the
  same search as `inspect`. A `mutation-plan` document has no test results,
  so `export` exits with code 2 and `FALLOW_MUTATION_REPORT_INVALID`. The
  report paths are relative to the project root, so pass `--root` when you
  run `export` from another directory.
- The schema needs the full source of each mutated file. The source comes
  from the current file. Each mutated file must have the SHA-256 digest of
  the report. Otherwise `export` exits with code 2 and
  `FALLOW_MUTATION_REPORT_INVALID`, and the message names each changed or
  missing file, with the cause. Thus a location never points into changed
  code. The `source` does not hold a leading byte order mark, because the run
  instruments the file without it.
- `--export-format` selects `json` (the default) or `html`. `--format`
  accepts `human` and `json`, and selects only the form of an error. `-o`
  writes the export to a file.
- `mutatorName` is the operator, and `replacement` is the text of the change.
  `location` has 1-based lines and columns. A column counts UTF-16 code units,
  the unit of a source string in a browser. Lines break at `\r\n`, `\r`,
  `\n`, U+2028 and U+2029, the same as in a browser report viewer. The
  mutants of a file are in source order.
- `coveredBy` holds the covering tests. `killedBy` holds the killing tests of
  a kill matrix run, or else the first killing test. `testFiles` lists each
  test by its file. A test id with no test file is under the key `unknown`.
- `static` is the `static_mutant` field of the report. `duration` is the
  `duration_ms` field: the time of one run of the mutant, with the time of
  the runner. `export` writes `statusReason` from the status (see the
  table). `thresholds` is `high: 80`, `low: 60`. `framework.name` is
  `fallow`.
- `config.completion` holds the `completion` of the report: the status and
  the reasons of a partial run.

The schema has fewer statuses than Fallow. The export maps each status so
that a mutant counts as killed or survived only when the run showed it:

| Fallow status | Schema status | `statusReason` |
|---|---|---|
| `killed` | `Killed` | none |
| `timeout` | `Timeout` | none |
| `survived` | `Survived` | none, or the partial-run note |
| `no_coverage` | `NoCoverage` | none, or the partial-run note |
| `runtime_error` | `RuntimeError` | the runner failed outside the tests |
| `compile_error` | `CompileError` | each covering test passed but the mutated file does not type-check, or no test ran because the type check came first; with the TypeScript codes |
| `flaky` | `Ignored` | `Flaky:` a second run changed the result |
| `pruned` | `Ignored` | `Pruned:` the static rule, or `Ignored:` for `ignored-static` |
| `equivalent` | `Ignored` | `Equivalent:` a verdict marks the mutant |
| `pending` | `Pending` | the mutant did not run |
| `not_killed_by_target` | `Ignored` | `Not killed by a target:` the other covering tests did not run |

The schema score leaves out `Ignored`, `Pending`, `CompileError` and
`RuntimeError`, the same as the Fallow score. `NoCoverage` counts in the
schema score, but not in `summary.score` (see "Score and coverage"), so a
dashboard can show a lower score than Fallow.

A partial run (`completion.status: "partial"`) can miss kills. Each
`Survived` and `NoCoverage` mutant of a partial run gets a `statusReason`
that names the reasons and says that the result is not conclusive. The
status stays `Survived` or `NoCoverage`, because the run found no test that
detects the mutant, and `Ignored` would hide a real test gap. A dashboard
reads only the status, so the score of a partial run can be lower than the
score of a complete run. Read `config.completion` before you compare the
score of a partial run.

### HTML page

`--export-format html` writes the export document as one HTML file. A browser
opens the file with no network. `crates/cli/src/mutation_export_html.rs`
renders it.

- The page has no script, and its content security policy blocks each request.
  The status filters are checkboxes with CSS `:has()` rules. A browser without
  `:has()` shows each mutant and no filter.
- The export document is the only input of the page. The same document gives
  the same bytes.
- The page shows two scores with their formulas: `summary.score`, and the
  schema score that also counts `NoCoverage`. A score with no scored mutant is
  `Not scored`. The page shows no coverage value, because `Ignored` holds
  statuses with different coverage rules.
- A partial run shows its reasons above the scores.
- Each file has its score and its count for each status. Survived mutants and
  mutants with no coverage are visible at first.
- The page holds file names, test names and code excerpts of the project. The
  excerpts can together show a whole file, so share the page only with readers
  who can see the code. An excerpt shows at most 160 characters of code on each
  side of the change, and at most 12 lines or 1000 characters of the change.
- Each project string is escaped text. A control character or a bidirectional
  override shows as a visible escape such as `\u{202E}`.

## Recheck

`--recheck` reruns mutants of a saved report against the current tests. It
closes the loop of `tasks`: write tests for the open tasks, recheck, and the
mutants that still survive are the next batch.

```bash
fallow mutation src/utils.ts       # run, and save the report
fallow mutation tasks              # the open tasks as one batch
# write or change tests
fallow mutation --recheck          # rerun the open tasks
fallow mutation tasks              # what is still open
```

- The mutants come from the report: the ids of `--mutant` (comma-separated
  or repeated, any status), else each `survived` and `no_coverage` mutant.
  The report is `--report <file>`, or else the report of the last run, with
  the same search as `inspect`.
- Each selected file must have the SHA-256 digest of the report. A changed
  file changes its mutants, so the recheck exits with code 2 and
  `FALLOW_MUTATION_SOURCE_CHANGED`. Run `fallow mutation` again for new
  results.
- The worktree can be dirty, but each dirty path must be a test file: a path
  that the test path rules match, or a test file of the plan. Another dirty
  path exits with code 2 and `FALLOW_MUTATION_NON_TEST_CHANGE`.
- These two checks cover the selected files and the uncommitted changes. The
  report stores no commit, so a recheck does not see a change that was
  committed after the report to another file, for example a module that a
  selected file imports or the runner config. Run `fallow mutation` again
  after such a commit.
- The run plans the files of the selected mutants only. The report then
  merges the earlier report: each mutant that the recheck did not select
  keeps its earlier status and evidence, and gets `carried: true`. This is
  also true for the mutants of the files outside the run. The summary, the
  score and `functions` count the merged set. The kill matrix stays the
  evidence of this run, so it has no data of a carried mutant.
- A carried mutant counts in the `functions` entry whose `span` equals the
  `function_span` of the mutant. Two callbacks on one line, for example
  `xs.map((x) => x + 1).filter((y) => y > 0)`, have the same path, name and
  first line, and the span tells them apart. An earlier report without these
  spans counts each mutant of such a pair in the first entry.
- An earlier result applies only while its file has the SHA-256 digest of
  the earlier report. An earlier kill also needs each test file of its
  killing tests (`killed_by` and `killing_tests`). The report leaves out the
  mutants of a file outside the run when one of its earlier results does
  not apply, and `recheck.stale_files` names the file. This is also true
  for a file outside the run with an earlier entry that does not parse.
- In a file of the run, a mutant without an earlier result that applies
  stays `pruned` with `prune_reason` `not-selected`. Examples are an entry
  that does not parse, a kill whose test file is gone, and a mutant that
  the earlier report does not list. A recheck resets `--mutants-per-line`
  and `--function-scope`, so it can plan a mutant that an earlier run with
  these options did not list.
- The recheck does not run a carried mutant again. A test that you removed
  from a test file that still exists, or a test that you made weaker, does
  not change a carried kill. After such a change, run `fallow mutation`
  without `--recheck` for a score that the current tests support.
- An id that the report does not have exits with code 2 and
  `FALLOW_MUTATION_UNKNOWN_MUTANT`. A report without an open task exits with
  code 2 and `FALLOW_MUTATION_NOTHING_TO_RECHECK`.
- `--recheck` conflicts with `--all`, paths, `--changed-since`, `--plan`,
  `--resume`, `--allow-dirty`, `--max-mutants` and `--min-score`. The run
  tests only the rechecked mutants, so `mutation.minScore` does not apply.
  The other run flags apply.
- The output is a normal `mutation` report with the optional `recheck`
  object. A recheck without `--mutant` replaces the saved report of the last
  run and, with `--report <file>`, also that file, so `tasks` then lists the
  mutants that are still open. The write goes to a temporary file first,
  then a rename replaces the file. A failed write is a warning. A recheck
  with `--mutant` keeps the saved report and the `--report` file. Pass
  `-o <file>` to keep a copy of the output.

The `recheck` object has `report_sha256` (the digest of the earlier report),
a count for each outcome, `mutants`: each selected mutant with its
`mutant_id`, `file`, `line`, `previous_status`, `status` and `outcome`,
`carried`: the number of mutants with an earlier result, and the optional
`stale_files`.

| `outcome` | Meaning |
|---|---|
| `killed` | A test now fails on the mutant (`killed` or `timeout`). |
| `survived` | Each covering test still passes on the mutant. |
| `no_coverage` | No test reaches the mutant. |
| `tests_fail_on_original` | A test of the run fails on the original code (a baseline failure), so the run proves no survivor. Fix that test first. |
| `unsettled` | No final result, for example `runtime_error`, `flaky` or `pending`. `status` gives the reason. |

## Compare

`--compare <file>` compares the run with a saved report. It shows if a
change of the tests weakens the detection of mutants: a mutant that a test
killed before and that survives now.

```bash
fallow mutation src/utils.ts --format json -o .fallow/before.json   # save a report
# change, move or remove tests, then commit
fallow mutation src/utils.ts --compare .fallow/before.json
```

- The saved report is a `fallow mutation --format json` report, for example
  the `-o` file of an earlier run. Keep it in a file of its own: each run
  replaces the report of the last run in the Fallow cache.
- The compare matches the mutants of the two runs by `mutant_id`. A mutant id
  stays the same until its enclosing function changes, so an edit of a test
  file keeps the ids. Run the two runs over the same files.
- The saved report and this run must have `completion.status: complete`.
  The mutants of a partial run have no final status. A saved report that is
  not complete exits with code 2 and `FALLOW_MUTATION_COMPARE_INCOMPLETE`
  before the run starts. A run that is not complete writes its report, then
  exits with code 2 and the same code, and the report has no `compare`
  object.
- A regression does not change the exit code. To fail a CI job on a
  regression, add `--fail-on-regression` (see Regression gate).
- `--compare` conflicts with `--plan` and `--recheck`. The other run flags
  apply. A verdict document applies before the compare, so an `equivalent`
  mutant is not a regression.

The `compare` object has `report_sha256` (the digest of the saved report),
`compared` (the number of mutant ids in both runs), a count for each change,
and `mutants`: each mutant with a change, sorted by file, line and mutant id.
Each entry has `mutant_id`, `file`, `line`, `change`, `previous_status`
(absent for `added`), `status` (absent for `removed`) and
`previous_killing_tests`: the `killing_tests` of the saved report, else its
`killed_by`. A mutant in both runs without a change is not in the list.

| `change` | Meaning |
|---|---|
| `regressed` | The saved report detects the mutant (`killed` or `timeout`), and this run does not (`survived` or `no_coverage`). |
| `inconclusive` | The mutant is `flaky` in one of the two runs, so the compare of this mutant proves nothing. |
| `added` | Only this run has the mutant id. |
| `removed` | Only the saved report has the mutant id. |

The human output adds a compare section after the run report. Each
regressed mutant names the test that killed it in the saved report. When
no mutant id is in both runs, the section says so, because the compare
checked no mutant. Without `--fail-on-regression`, the exit code stays 0.

### Regression gate

`--fail-on-regression` with `--compare` fails a run that no longer detects a
mutant that the saved report detects. Use it for a pull request that removes
or changes tests over unchanged production code.

```bash
# On the base commit, with the old tests
fallow mutation src --format json -o .fallow/before.json
# On the pull request, with the same paths and options
fallow mutation src --compare .fallow/before.json --fail-on-regression
```

| Verdict | Meaning | Exit code | `gate_outcomes["mutation-regression"].status` |
|---|---|---|---|
| `pass` | This run detects each mutant that the saved report detects. | `0` | `pass` |
| `fail` | At least one of these mutants is now `survived` or `no_coverage`. | `1` | `fail` |
| `incomplete` | The two runs do not support a verdict. | `2`, `FALLOW_MUTATION_COMPARE_INCOMPLETE` | `skipped` |

The gate gives a verdict only when the runs have this overlap:

- Each file of the saved report is in this run with the same SHA-256 digest.
- Each mutant that the saved report detects has a result in this run:
  detected, `survived` or `no_coverage`.
- Each mutant that is `survived` or `no_coverage` in this run has a test
  result or an `equivalent` verdict in the saved report. The report of a
  `--recheck` can have `pending` mutants, so save the report of a full run.

This run can have more files and more mutants. The gate does not judge them.
When the overlap is not complete, `compare.gate.reasons[]` has one entry for
each reason, with its `files` or its `mutants`:

| `reason` | Meaning | Repair |
|---|---|---|
| `no-detected-mutant` | The saved report detects no mutant, so there is no protection to compare. | Save a report of a run in which the tests detect mutants. |
| `production-changed` | The digest of a file differs. | Save a report of the current production code with the old tests, or pass only the unchanged files to both runs. |
| `file-not-in-run` | This run did not mutate a file of the saved report. | Run with the files of the saved report. |
| `no-digest` | One of the reports has no digest for a file. | Save the report again with this version of Fallow. |
| `mutant-not-in-run` | This run does not have a mutant that the saved report detects. | Use the operators and limits of the saved run. |
| `no-test-result` | A mutant that the saved report detects is now, for example, `compile_error`, `equivalent` or `pruned`. A mutant without a test result in the saved report, for example `pending` or `not_killed_by_target`, has this reason when it is now undetected. | Use the `--verdicts`, `--typecheck`, `--ignore-static` and `--kill-matrix-for` options of the saved run. Save the report of a full run, not of a `--recheck`. |
| `flaky` | A detected mutant is now `flaky`, a `flaky` mutant is now undetected, or each named killing test of a mutant is flaky: its kill of a retried mutant did not repeat. The named tests are those of this run, or those of the saved report for a lost mutant. | Fix the flaky test. When the runs use `--kill-matrix`, run both without it: that mode also makes a mutant `flaky` when its set of killing tests changes. |
| `clock-timeout` | The saved report detects a lost mutant only by a `timeout` with the cause `clock`. Host load can cause such a timeout. | Save the report again with a lower `--concurrency`. |

- A reason has priority over a loss. `compare.regressed` still counts each
  lost mutant, and the error message gives the number.
- A partial run and a partial saved report also exit `2` with the same code.
  A partial run has no `compare` object, and its gate entry is `skipped`.
- With `--format json` and no `-o` file, stdout has the error envelope on exit
  code 2. The saved report of the run then has `compare.gate`. The `help` text
  of the error names its path.
- `compare.gate.previously_detected` is the number of mutants that the saved
  report detects. In the gate entry, `observed` is `compare.regressed` and
  `threshold` is `0`.
- `--report-only` keeps the verdict, sets `enforced: false` and exits `0` for a
  `fail`. An incomplete compare still exits `2`.
- `--fail-on-regression` without `--compare` exits `2`.

What the gate proves:

- `fail`: the saved run detected these mutants, and this run does not. The
  tests lost protection for this production code.
- `pass`: each of these mutants is still detected.

What the gate does not prove:

- **A pass does not prove that a removed test is safe to delete.** A test can
  protect a contract that no mutant changes, or a mutant that the saved run
  did not have. Kill-matrix candidates have the same limit.
- The gate checks the digests of the files with mutants. It does not see a
  change of another file, a dependency, the runner config or the environment.
  Such a change can also cause a loss.

## Health join

`fallow health --mutation-report <file>` reads a saved run report and adds
the mutation score of each complexity finding next to its CRAP score. It
reads files only. It runs no test.

- The file is the saved report (`<cache dir>/mutation/last-report.json`) or
  the `-o` file of a run. A plan has no results, so health refuses it with
  exit code 2 and `FALLOW_MUTATION_REPORT_INVALID`. A missing or invalid file
  gets the same exit code and code.
- A finding matches one entry of `functions[]` when the path, the first line
  and the name are equal. Two entries with the same key make the match
  ambiguous, and the finding gets no evidence.
- The finding gets `mutation.state`. `fresh` means the file has the SHA-256
  digest of the report. Then `mutation.counts` has the counts of the function
  and `mutation.score` has its score. The score is absent when no mutant of
  the function ran to a tested result.
- `stale` means the file changed (`source-changed`), is missing
  (`file-missing`) or has no digest in the report (`no-digest`). A stale
  finding has `stale_reason` and no score and no counts, so a changed
  function never shows an old value.
- The top-level `mutation` object has the completion status of the run, the
  number of function results, the number of fresh, stale and unmatched
  findings, and the stale files. `sections` then has `mutation`.
- The join runs after the health report is complete. The mutation score
  never changes `crap`, the health score, the vital signs or a gate.
- Only complexity findings get a score. A function under each threshold has
  no finding, so its score stays in the mutation report. The findings of
  each `--group-by` group get the same evidence.
- The human output prints one line under the CRAP line of each matched
  finding, and one note line with the matched and stale counts. The other
  output formats (SARIF, CodeClimate, markdown, compact) do not show it.
- The score uses the final statuses after the retries (see Retries).

## Progress

- A run with human output and no `--quiet` prints phase lines on stderr.
  Each line starts with `fallow: mutation:` and ends with the run time, for
  example `fallow: mutation: 8/20 mutants done (1m25s)`.
- The phases are the runner setup, the baseline run, the type check before
  the tests (`--typecheck=all` only), the mutant runs, the retries of
  survivors and timeouts, and the final worktree check and report. A run with no covered mutant and no test file prints only the
  final phase.
- The start of each phase prints at once. A mutant count prints at most
  once in each interval and at the end of its phase. A phase that prints
  nothing for one interval prints a line that says it continues. The
  interval is 5 seconds on a terminal and 15 seconds in captured output.
- `--format json` and `--quiet` print no progress lines. Stdout never gets
  a progress line.
- `fallow_type_aware::run_mutation_with_progress` sends the same phases as
  `fallow_mutation_runner::MutationProgress` events to a caller of the programmatic
  API.

## Human output

- The output uses the section headers and colors of the other commands.
  `NO_COLOR`, a pipe and `-o` remove the colors.
- The header says `(ran the project tests)` only when a companion started or a
  mutant has a tested result. Otherwise it says `(no test ran)`.
- The score line: the score, killed, survived, timeout, and the completion
  status. The target-first mode of `--kill-matrix-for` has no score, so its
  line starts at `killed`. The line adds `pending`, `equivalent`,
  `runtime error`, `flaky`, `compile error` and `not killed by target` only
  when the count is not zero. A run with
  `--mutants-per-line` shows the left-out part of the `pending` count as
  `pending 12 (10 sampled out)`.
- The scope line shows a full 40-character base SHA as its first 12
  characters, as `audit` does. No other line repeats the base ref.
- The coverage line: the coverage and the no-coverage count.
- One line when `runner.notes` has `typecheck-not-run`: type-level kills are
  not counted. When the survivor type check ran, the line says that only type
  errors in the mutated file are counted.
- With `--typecheck=all`, one line for the type check before the tests: the
  checked count, the count that does not type-check and ran no test, and the
  count that was not checked. The line of the survivor type check then shows
  only when a survivor had no result from before its tests. The hints of both
  checks have their own line.
- One line for the survivor type check: the checked count, the count that
  does not type-check, and the skipped count by reason. A failed check says
  that the survivors keep the status `survived`.
- One `Cache:` line when a result came from the result cache. It names
  `--no-cache`.
- One `Resumed:` line for a `--resume` run: the count of results from the
  journal and the count of journal results that were not reused from the
  journal because their inputs changed. When the run read no journal, the line gives the reason and the
  journal path.
- The 10 best-ranked survivors grouped by file, files and mutants in rank
  order, and one `and N more survivors` line. Each survivor has the location,
  the operator, the original and mutated code, and one line with the count of
  covering tests and the first test name, cut to 60 characters. A long code
  line shows a window around the changed token, the text that differs
  between the original and the replacement. Both sides use the same window
  start. The JSON report lists all survivors and all covering tests.
- The `inspect` output shows the first 10 covering tests under a
  `Covering tests (N)` header, or the first 10 static test files under a
  `Test files that reach the file (N)` header, and one `and N more` line. The
  `--format json` packet lists all of them.
- The plan lists the first 20 planned mutants under a `Planned (N)` header,
  in run order, and one `and N more mutants` line.
- The minimum-score line uses the status prefixes of the other commands:
  `[OK]` when the score meets the minimum, `[X]` when it misses the minimum,
  and `[-]` when no score is measured.
- One line for the baseline failures. It names the failing test when there
  is one, and the count and the first test when there are more. A `Message`
  line under it shows the first line of the message of the first failure, at
  most 120 characters, for example `Invalid environment variables`.
- Each `Error` line names its mutant when the error belongs to one mutant.
- A separate no-coverage section with one line for each file and its count.
  The line adds the counts by test reach class, for example
  `test reach: 2 mocked-only, 1 none-file`, in the class order of the
  `audit` test reach. The section shows the 10 files with the most
  mutants and one `and N more files` line. The JSON report has the full list.
- The plan prints one `No coverage by test reach` line with the same counts
  when a mutant is `no_coverage` and the project has test files.
- One `Skipped files:` line with the count of each skip reason, in the run
  and in the plan. The JSON report lists each path. A `runner-cannot-load` skip adds
  one line that names `mutation.runner` and Vitest as the next step.
- The pruned counts by reason, and one line for "no tests" or "no mutation
  data", never one line for each function. A project with no test files gets
  the one "no tests" line with the mutant count, and no no-coverage section.
  An empty changed-code scope names `fallow mutation --plan --all`, which
  lists the mutants of each file and runs no code.
- The next step is read-only: `fallow mutation inspect <id>` for the first
  survivor. It reads the saved report of the run, so no step runs the tests
  again. The step repeats `--root` and `--config` when the run used them.

## Config

```json
{
  "mutation": {
    "runner": "auto",
    "operators": ["arithmetic-operator", "relational-operator"],
    "minScore": 80,
    "concurrency": 4,
    "mutantsPerLine": 2,
    "functionScope": true,
    "typecheck": true,
    "runnerConfig": "vitest.integration.config.mjs",
    "runnerProjects": ["unit"]
  }
}
```

- `runner` is `auto`, `vitest`, `node-test` or `bun-test`. See
  [Runners](#runners).
- `operators`, `minScore`, `concurrency` and `mutantsPerLine` apply to each run.
  A CLI flag wins.
- Without `concurrency` or `--concurrency`, a run starts one runner process
  (a companion) for each usable core up to 4 cores, and half the cores above
  4 (at least 4). A hosted CI runner with 2 or 4 cores thus uses all its
  cores. The human output and `runner.concurrency` in the JSON report state
  the number of processes that ran, which is lower when the run has fewer
  jobs.
  - The usable cores are the cores in the CPU set and the CPU quota of the
    container. A pod with a CPU request and no CPU limit sees each core of
    the node. Set `concurrency` there.
  - The memory caps the count at one process for each GiB above 1 GiB. The
    limit is the cgroup memory limit, else the physical memory (not on
    Windows). The 1 GiB for each process is an estimate. Set
    `concurrency` by hand when the tests start browsers, databases or other
    large child processes.
  - A 2-core machine runs 2 companions at the same time. Tests that share
    files, a port or a database can then need `concurrency: 1` (see
    [Baseline failures](#baseline-failures)).
- `mutantsPerLine` and `functionScope` are config keys of the shared API, so
  the CLI and the MCP tools select the same mutants for one project. The
  MCP tool `mutation` with kind `plan` also takes `mutants_per_line`, `function_scope` and `skipped`.
  The score ignores a `pending` mutant, so `--min-score` judges only the
  mutants that the run executed. A run of
  selected mutant ids (`--recheck`) never samples and never widens, whatever
  the config says.
- `functionScope: true` widens the changed-code scope to whole functions for
  each run. `--function-scope` does the same for one run. No flag turns it
  off. See [Function scope](#function-scope).
- `runnerConfig` selects the runner config file for each run.
  `--runner-config` wins. See [Runner config](#runner-config).
- `runnerProjects` selects the Vitest projects for each run.
  `--runner-project` wins. See [Runner projects](#runner-projects).
- `retryScope` is `file` (default) or `covering`. `--retry-scope` wins.
  See [Retry scope](#retry-scope).
- `mutantTimeCap` is a duration such as `90s` or `3m`, or `off`.
  `--mutant-time-cap` wins. See [Mutant time cap](#mutant-time-cap).
- `setupTimeout` is a duration such as `2m` or `5m`. `--setup-timeout` wins.
  See [Setup timeout](#setup-timeout).
- `typecheck` is `false` (default), `true`, `"survivors"` or `"all"`. `true`
  and `"survivors"` are the same mode. Another value exits with code 2, and
  the message lists the valid values. `--typecheck` and `--typecheck=all` win
  over the config for one run. No flag turns the check off. See
  [Type check before the tests](#type-check-before-the-tests).
- `ignoreStatic: true` skips covered static mutants (module-load code) without
  running tests, marks them `pruned` with `prune_reason: "ignored-static"`,
  excludes them from the mutation score, keeps them counted as covered in
  `summary.coverage`, and reports their count in `summary.ignored_static`.
  Defaults to `false`. `--ignore-static` and `--no-ignore-static` override it.
  `--recheck` ignores it, and `--plan` refuses both flags.
- `include` and `ignore` are project-root-relative glob lists that narrow
  mutation runs without changing `dead-code`, `health`, or `duplication`. `include`
  filters `--all` and changed-code runs when non-empty; explicit positional
  CLI paths override `include`. `ignore` excludes matching files from `--all`,
  changed-code, and explicit path runs and takes precedence over `include`.
  Top-level `ignorePatterns` still run first during discovery.
- The section has no per-test timeout multiplier keys and rejects unknown keys,
  so a config with `exclude`, `timeoutFactor` or `timeoutMs` fails to load. Add
  a key only together with its run option.
- The section is not part of the detection digest of dead-code findings.

## CI

The GitHub Action and the GitLab template run `fallow mutation` before the
analysis. `fallow report --mutation-report` then renders the result into the
sticky comment, the inline review, the annotations, the job summary and the
Code Quality report. The shell scripts only run the step and pass the result
file to `fallow report`. Rust owns all the text. The step is off by default.

| Setting | Action input | GitLab variable | Default |
|---|---|---|---|
| Turn the step on | `mutation` | `FALLOW_MUTATION` | `false` |
| Scope | `mutation-scope` | `FALLOW_MUTATION_SCOPE` | `changed` |
| `--time-budget` | `mutation-time-budget` | `FALLOW_MUTATION_TIME_BUDGET` | `10m` |
| `--max-mutants` | `mutation-max-mutants` | `FALLOW_MUTATION_MAX_MUTANTS` | none |
| `--min-score` | `mutation-min-score` | `FALLOW_MUTATION_MIN_SCORE` | none |

The scope is `changed`, `all`, or a list of files and directories relative to
the root, separated by spaces or commas. The `changed` scope uses the diff of
the change-scope step (`--diff-file`). Without a diff, it uses the base ref of
that step (`--changed-since`). A job with neither, for example a push to the
default branch, skips the run. The section then says that the run did not
run, with the reason `no-change-scope`.

```yaml
# GitHub Actions
permissions:
  contents: read
  pull-requests: write
steps:
  - uses: actions/checkout@v6
  - uses: actions/setup-node@v6
    with:
      node-version: 24
  - run: npm ci
  - uses: fallow-rs/fallow@vX.Y.Z
    with:
      comment: true
      mutation: true
```

```yaml
# GitLab CI
fallow:
  extends: .fallow
  variables:
    FALLOW_COMMENT: "true"
    FALLOW_MUTATION: "true"
  script:
    - npm ci
    - bash /tmp/fallow-run.sh
```

### Step order

The run refuses a dirty worktree, and the CI step never passes
`--allow-dirty`. Put the steps of your job in this order:

1. Check out the code.
2. Install the dependencies. `node_modules/` is ignored, so it does not make
   the worktree dirty.
3. Run the code generation and the build steps that the tests need. Each file
   that they write must be committed or ignored by `.gitignore`. Otherwise the
   run stops with exit code 2 and `FALLOW_MUTATION_DIRTY_WORKTREE`. A package
   manager cache inside the project is such a file too, for example a pnpm
   store at `.pnpm-store/` (the usual GitLab cache setup). Ignore it in
   `.gitignore`, or put the store outside the project.
4. Run the Fallow step.

Inside the Fallow step, the parts run in this order:

1. **Change scope.** The Action step `Resolve change scope`
   (`action/scripts/scope.sh`) or the inline `Change scope` block of the
   GitLab template resolves the base ref and writes one diff. The analysis,
   the mutation run, the comment and the review all read this diff.
2. **Mutation run.** The run writes its report with `-o` to the runner temp
   directory. A shell redirect into the workspace would make the worktree
   dirty before the run starts (see [Command surface](#command-surface)).
3. **Analysis.** The analysis writes its result files into the workspace,
   so it runs after the mutation run.
4. **Posting.** The comment, the annotations, the job summary, the review and
   the Code Quality report render with `fallow report --from <results>` and
   the mutation flag.
5. **Result step.** The last step of the Action, or the end of the GitLab
   job, applies the mutation outcome to the job result (see
   [Exit codes in CI](#exit-codes-in-ci)).

### Change scope

On GitHub, the scope step resolves the auto changed-since, the merge base,
the changed files and the unified diff. It writes only to
`$RUNNER_TEMP/fallow-scope/` (`pr.diff`, `changed-files.json`) and to `.git`
(a fetch). It exports `FALLOW_DIFF_FILE`, `FALLOW_SCOPE_CHANGED_SINCE`,
`FALLOW_CHANGED_FILES_FILE`, `FALLOW_ARTIFACTS_DIR`, `HAS_NATIVE_REPORT` and
`HAS_MUTATION_REPORT` through `GITHUB_ENV`. The paths in the diff are
relative to the `root` input. The `gh pr diff` fallback is rebased to the
root, and the step drops each file section outside the root. The analysis
step copies the diff and the changed files to `fallow-pr.diff` and
`fallow-changed-files.json` in `artifacts-dir`.

A pull request with `auto-changed-since: false` and no `changed-since` has no
base ref, so the analysis covers the whole project. The step still writes the
PR diff (`gh pr diff`), so the comment and the review keep their line filter,
and the `changed` mutation scope uses the lines of the pull request.

On GitLab, the base is `FALLOW_CHANGED_SINCE`, or else
`CI_MERGE_REQUEST_DIFF_BASE_SHA`. The block exports it as
`FALLOW_SCOPE_CHANGED_SINCE`. When `FALLOW_CHANGED_SINCE` is set and
`FALLOW_DIFF_FILE` is empty, the block writes
`${TMPDIR:-/tmp}/fallow-scope/mr.diff` with
`git diff --unified=0 --relative` from `FALLOW_ROOT`, and exports
`FALLOW_DIFF_FILE`. After the mutation run, the job copies this diff to
`fallow-mr.diff` for the earlier file name. A `fix` job has no auto
changed-since, so its mutation run gets `--changed-since <merge request base>`
and no diff.

`FALLOW_DIFF_FILTER=diff_context` or `file` widens the finding filter of the
comment and the review. It does not widen the mutation scope: a changed-scope
run plans mutants only on the added lines.

### Result files

The step writes these files to `artifacts-dir` (Action) or to the job
workspace (GitLab) after the run:

| File | Content |
|---|---|
| `fallow-mutation.json` | The report of the run. When the run wrote no report, the JSON error envelope of the run. When the run wrote neither, a fixed-text error envelope with the code `FALLOW_MUTATION_NO_REPORT`, `FALLOW_MUTATION_INVALID_SCOPE` (a scope path that starts with `-`) or `FALLOW_MUTATION_UNAVAILABLE` (Action: the installed fallow has no `mutation` command) |
| `fallow-mutation-status.json` | `{"outcome", "exit_code", "not_run_reason"}`, with closed values only |
| `fallow-mutation-stderr.log` | The stderr of the run, which can hold test output |

Only the shell reads the status file. The values of `not_run_reason` are
`event-refused`, `fork-refused`, `no-change-scope`, `interrupted` and `null`.
The stderr log never reaches a rendered surface.

To inspect a survivor on your machine, download `fallow-mutation.json` and
run `fallow mutation inspect <mutant-id> --report fallow-mutation.json`. Or
run `fallow mutation` with the same scope on the same commit, then
`fallow mutation inspect <mutant-id>`. The GitLab job keeps the files as
artifacts. The Action writes them to `artifacts-dir`; add an upload step to
keep the report:

```yaml
- uses: actions/upload-artifact@v4
  if: always() && steps.fallow.outputs.mutation-results != ''
  with:
    name: fallow-mutation
    path: ${{ steps.fallow.outputs.mutation-results }}
```

### Render with `fallow report`

The posting steps pass one of two flags to `fallow report --from <results>`:

- `--mutation-report <file>`: the `fallow-mutation.json` of the job. The file
  is a `kind: "mutation"` report or the error envelope of a failed run.
- `--mutation-not-run <reason>`: `event-refused`, `fork-refused`,
  `no-change-scope` or `interrupted`. `interrupted` applies only when the run
  left no report and no error envelope.

The two flags conflict. They apply to the `pr-comment-github`,
`pr-comment-gitlab`, `review-github`, `review-gitlab`, `github-summary`,
`github-annotations`, `codeclimate` and `sarif` formats. With another format,
or with a saved `fallow fix` envelope, `report` exits 2. The paths in the
report are relative to the root of the mutation run, so the `--root` of the
`report` call must be the same root.

`report` exits 2 with `FALLOW_MUTATION_REPORT_INVALID` for these input
errors only:

- the file is missing, cannot be read, or is larger than 64 MiB;
- the JSON is valid, but it is not a `mutation` report and not an error
  envelope;
- the document is a `mutation-plan`, `mutation-tasks` or `mutation-inspect`
  document, or a `--lean` report;
- a mutant path is absolute or contains `..`.

Other faults do not stop the render. A file that is not valid JSON, or a
`mutation` report that does not parse (wrong types, a missing `summary`, or
a `gate_outcomes["mutation-min-score"]` entry that does not parse), gives the
unreadable state. `report` then prints
`warning: FALLOW_MUTATION_REPORT_INVALID: <reason>` on stderr, renders the
analysis output and the unreadable section, and exits 0. A failed mutation
gate never changes the exit code of `report`.

Without either flag, the output of `report` is byte-identical to the output
without mutation testing.

### The section

The sticky comment and the review summary get a `#### Mutation testing`
section. The job summary gets a `## Mutation testing` section. The section
goes after the findings, before the section of config patterns that matched
nothing, and above `Generated by fallow.`. The comment section has no elapsed
time and no cache count, so the same report gives the same bytes. A partial
run with a failed gate and no-coverage mutants gives this comment section:

```markdown
#### Mutation testing

**Partial run** (`time-budget`). The counts cover only the mutants that ran. The next run with the same budget continues from the result cache.

**Score below the minimum.** The score is 62.5%, and the minimum is 80%.

| Killed | Survived | No coverage | Not measured | Score |
| --- | --- | --- | --- | --- |
| 10 | 6 | 2 | 0 | 62.5% |

Scope: the changed lines.

Each survived mutant is a small code change that made no test fail. The **Tests** findings above show the survived mutants on the changed lines. Add a test that fails on the change.

<details>
<summary>No test reaches these lines (2)</summary>

- `src/age.ts:30`, function `formatAge`
- `src/age.ts:41`

</details>

To inspect a mutant, run `fallow mutation inspect <mutant-id> --report fallow-mutation.json` with the `fallow-mutation.json` file of this job.
```

The job summary adds `The run took 4m 12s. 3 results came from the cache.`
after the scope line. It leaves out the sentence about the **Tests**
findings, because the summary has no findings tables.

The headline is the first match of this table:

| State | Headline |
|---|---|
| Unreadable report | `**Fallow could not read the mutation report** (`FALLOW_MUTATION_REPORT_INVALID`).` and the reason in a text block |
| Gate failed | `**Score below the minimum.** The score is X%, and the minimum is Y%.` |
| No mutant in the scope | `The scope has no mutant.` |
| Target-first `--kill-matrix-for` run | `**The target-first kill matrix has no score.** N mutants were not killed by a target; pass `--kill-matrix-full` to score each mutant.` |
| No score, gate set | `**No mutant was counted.** The score gate was skipped.` |
| No score, no gate | `**No mutant was counted.**` |
| Survivors | `**N mutants survived.** Score X%.`, with ` (minimum Y%)` when a gate is set |
| Clean | `The tests detected each mutant that ran.` |

Other rules of the section:

- The score shows with one decimal and is rounded down, so a score just below
  the minimum never shows as equal to it.
- Killed counts `killed` and `timeout`. Not measured counts `pending`,
  `runtime_error`, `flaky`, `compile_error` and `not_killed_by_target`.
- The partial-run line comes before the headline. The result-cache sentence
  shows only for the `time-budget` reason. For the `interrupted` reason, the
  line ends with ``--resume` continues the run from its journal.``.
- `N survived mutants are not shown because their file changed after the run.`
  shows when the digest check hides survivors (see
  [Survivor findings](#survivor-findings)).
- `N survived mutants are on lines that this change did not add, so they have
  no finding.` shows when the diff filter removes survivors, for example in a
  run with the `all` scope.
- The sentence that points at the **Tests** findings (or, in a review, at the
  inline comments) shows only when the render has at least one survivor
  finding.
- `N more survived mutants are not shown inline. The fallow-mutation.json file
  of this job lists them.` shows when the inline cap applies.
- The gate lines and the decision row show the mutation score with one decimal,
  rounded down. The `observed` value of the gate entry keeps the full number.
- The no-coverage list shows 10 lines at most, with `(10 of N)` in the
  summary line.
- The inspect command adds `--root <root>` when the `--root` of `report` is
  not `.`.
- A section over 6000 characters keeps the heading, the partial-run line,
  the headline and the table, then
  `The mutation section is shortened. The fallow-mutation.json file of this job has all results.`

When the run did not finish, one text replaces the body of the section:

| State | Text |
|---|---|
| `event-refused` | `**Mutation testing did not run.** This event can run the code of a fork with the secrets of the base repository. Mutation testing runs only for the pull_request, push, schedule, workflow_dispatch and merge_group events.` |
| `fork-refused` | `**Mutation testing did not run.** The merge request comes from a fork, and the pipeline runs in the target project.` |
| `no-change-scope` | `**Mutation testing did not run.** The changed scope needs a pull request diff or a base ref, and this job has neither. Run the job in a pull request, set a base ref, or use the all scope.` |
| `interrupted` | `**Mutation testing stopped.** A signal stopped the run, and the run wrote no report.` |
| Error envelope | `**Mutation testing failed** (exit code 2, `FALLOW_X`).`, then the message in a text block, then the help in a second text block when present |

The message is capped at 1000 characters and ends in ` ... (shortened)` when
cut. The text blocks use a fence of four backticks.

No source line and no mutated line reaches a CI body. `fallow mutation
inspect` shows the code on your machine.

### Survivor findings

Each `survived` mutant is a finding with the rule `fallow/mutation-survived`
in the category **Tests**. The finding goes through the same diff filter,
tables, decision annotations, review comments and Code Quality entries as
an analysis finding, so in a pull request only the survivors on the diff
show. The description is plain text, for example:

```text
Changing >= to > in isAdult made no test fail. Mutant 9f3c2a1b.
```

- `report` sorts the survivors by file, line, column and mutant id, applies
  the shared diff filter, and keeps the first 20 (`MUTATION_MAX_INLINE`). The
  section counts the rest.
- `report` compares the SHA-256 digest of each file in the report with the
  file under `--root`. A survivor in a file that changed, or that is missing,
  is hidden and counted in the section. So a render in a later job on
  another commit shows no stale survivor.
- The CodeClimate severity is `minor` and the category is `Bug Risk`. The
  fingerprint is a hash of the rule, the path, the operator and the mutant
  id, not of the line. A review thread therefore stays when the function
  moves.
- The inline review gets one comment for each survivor on an added line, in
  the layout of the other findings. The comment never has a `suggestion`
  block. With `FALLOW_REVIEW_GUIDANCE=1`, it adds the guidance of the rule:
  "Add or change a test so that it fails on this change. To see the code,
  run `fallow mutation inspect` with the mutant ID that the finding names."
  A survivor on the
  same line as an analysis finding merges into one comment.
- The review summary gets one line, for example
  `Mutation testing: score 62.5%, 6 survivors (4 inline).`, then the section.
  In the review summary, the section says that the inline comments show the
  survived mutants.
- `github-annotations` prints one
  `::warning file=<path>,line=<line>,title=fallow/mutation-survived::<description>`
  line for each survivor, after the analysis annotations and inside the
  annotation budget. The line has no column.
- `no_coverage` mutants are not findings. They stay in the capped list of the
  section.

### SARIF

Two commands write the survivors as SARIF 2.1.0:

- `fallow mutation --format sarif` runs the tests and writes a document with
  one run. The exit codes are the same as with `--format json`. The run also
  saves its JSON report, so `fallow mutation inspect` works after it.
- `fallow report --from <results> --mutation-report <file> --format sarif`
  adds the same run after the analysis runs. The analysis runs do not change.

The linked runner and the signed extension give the same document, because
the CLI renders both from the JSON report.

- The run has the category `fallow/mutation/` (`automationDetails.id`), so
  its alerts are separate from the analysis alerts.
- The run has one result for each survivor, without the inline cap and
  without the diff filter. GitHub code scanning closes each alert that a new
  run does not list, so a shorter list would close the alerts of live
  survivors.
- `reverted-change` mutants are not in the run. A survivor in a file that
  changed after the mutation run is not in it either. The run property
  `staleFiles` counts these files.
- The run property `completion` has the `status` and the `reasons` of the
  report. A partial run can lack a survivor that an earlier run found, and
  code scanning then closes its alert. Read `completion` before you upload
  the document of a partial run.
- A report without survivors gives a run with `results: []`, which closes the
  old alerts. A failed run, a report that Fallow cannot read and
  `--mutation-not-run` give no run, so the old alerts stay open. A
  `fallow mutation` run that exits 2, or that a signal stops, writes no SARIF
  and does not change the `--output-file`.
- A failed run can still write a JSON report. `report` adds no run for it and
  prints a warning. A report is from a failed run in one of these cases:
  - its `exit_code` is not `0` or `1`
  - baseline failures left each mutant without a test result
  - `--reach-selection check` found a violation
- Each result has the rule `fallow/mutation-survived` and the level `note`.
  `startColumn` counts UTF-16 code units.
- The fingerprints `tools.fallow.fingerprint/v1` and
  `primaryLocationLineHash/v1` are the CodeClimate fingerprint: a hash of the
  rule, the path, the operator and the mutant id, not of the line.
  `fallowFinding/v1` is the mutant id.
- The result properties are `mutant_id`, `operator`, `original`,
  `replacement` and `covering_tests` (the number of covering tests).
  `original` and `replacement` are absent when the report has no `change`.

The default scope of a run is the changed code. For the alerts of a default
branch, use `--all`, because a changed scope closes the alerts of the other
files:

```bash
fallow mutation --all --format sarif -o mutation.sarif
```

`fallow explain fallow/mutation-survived` shows the rule. `fallow schema`
lists it with the command `mutation`.

### Check run and decision

The PR decision (`fallow-pr-decision/v1`) gets a `mutation` row (label
"Mutation testing") after the command row. Its scope is `changed lines`,
`all files`, `selected paths`, or `-` when the report has no scope.

| State | Status | Observed |
|---|---|---|
| Complete run, no survivor, no no-coverage mutant | `success` | `100.0% score` |
| No mutant in the scope | `success` | `no mutant` |
| Survivors | `neutral` | `62.5% score, 6 survived` |
| No-coverage mutants, no survivor | `neutral` | `100.0% score, 2 not covered` |
| Partial run | `neutral` | `partial: 40 of 120 mutants ran` |
| `event-refused`, `fork-refused`, `no-change-scope` | `skipped` | `not run` |
| Error envelope, `interrupted`, unreadable report | `failure` | `failed` |

When the report has a gate entry, the existing gate rows add a
`Mutation score` row with the observed score and the minimum, with the scope
`this run`. The survivor annotations of the decision come after the analysis
annotations.

A failed mutation gate or a failed mutation run changes the aggregate
conclusion of the check run from `success` to `neutral`, and never to
`failure`. GitHub accepts `neutral` for a required check. To block a merge on the score, post
the gates as separate checks with `--split-gates` and make
`Fallow / mutation-min-score` a required check. The job itself fails in the
result step.

`github-annotations` also prints one run-state line before the analysis
annotations: `::error title=Mutation testing::` for a failed run, an
interrupted run or an unreadable report, and
`::notice title=Mutation testing::Partial run (<reasons>). The annotations cover only the mutants that ran.`
for a partial run.

### Gate

`fallow mutation` writes the gate into its report as
`gate_outcomes["mutation-min-score"]` when `--min-score` or
`mutation.minScore` sets a minimum:

```json
"gate_outcomes": {
  "mutation-min-score": { "status": "fail", "enforced": true, "observed": 62.5, "threshold": 80.0 },
  "mutation-min-coverage": { "status": "fail", "enforced": true, "observed": 50.0, "threshold": 80.0 }
}
```

- `mutation-min-score`: `status` is `fail` when `summary.score * 100` is lower
  than the minimum, `pass` otherwise, and `skipped` when `summary.score` is
  null and no mutant has an `unproven-kill` error.
- A mutant with an `unproven-kill` error is not in `summary.score`, but the
  score gate counts it as a survivor. `observed` can thus be lower than
  `summary.score * 100`. The entry then has
  `"observed_adjustment": { "reason": "unproven-kill", "count": 1 }`. `count` is
  the number of these mutants. A later version can add more values of `reason`.
  When each kill of a run is unproven, `summary.score` is null and `observed`
  is `0`, so the gate fails for each minimum above 0.
- The score gate does not count the `pending` mutants, because they have no
  result. The completion is then `partial`, and the human report gives their
  number below the minimum score.
- `mutation-min-coverage`: `status` is `fail` when `summary.coverage * 100` is
  lower than the minimum, `pass` otherwise, and `skipped` when
  `summary.coverage` is null. Because `summary.coverage` covers the full plan,
  this gate works on both capped (`--max-mutants`) and uncapped runs. A
  `skipped` entry has `observed: null` and keeps the `threshold`.
- Both entries are `skipped` when the report has an `unreliable-baseline`
  error. The run then exits `2`, so a gate does not pass on such a run.
- `enforced` is `true`, and `false` with `--report-only`. An enforced `fail`
  entry gives the exit code 1 of `fallow mutation`.
- A `--recheck` run drops both configured minimums, so its report has no entry.

`fallow report --mutation-report` merges `mutation-min-score`,
`mutation-min-coverage` and `mutation-regression` into the `gate_outcomes` of
the analysis envelope. No other gate key of the mutation report is merged. The status note, the summary
gate line, and the annotation gate notice then name them, for example
`mutation-min-score (62.5 against 80)` and
`mutation-min-coverage (50 against 80)`. The Action outputs `gates-failed`,
`gates-warned`, `gates-skipped` and `gates-passed`, and the GitLab
`FALLOW_GATES_*` dotenv lists, name these gates.

Any configured gate is enforced in CI. For an advisory run, leave
`mutation-min-score` (`FALLOW_MUTATION_MIN_SCORE`), `mutation.minScore`, and
`mutation.minCoverage` unset.

### Exit codes in CI

The mutation step itself always finishes, so the analysis and the posting
steps still run. The result step applies the outcome:

| Outcome | `fallow mutation` exit code | Job result |
|---|---|---|
| `ok` | `0` (complete or partial) | passes |
| `skipped` | not run (`no-change-scope`) | passes |
| `gate-failed` | `1` | fails with exit code 1 |
| `tool-failed` | `2`, or no usable result | fails with exit code 2 and the error code and message |
| `interrupted` | `128 + signal` | fails with exit code 2 |
| `refused` | not run (`event-refused` or `fork-refused`) | fails with exit code 2 |

An invalid mutation input is a `tool-failed` outcome: fallow validates the
input, exits 2 and prints its error envelope. A `fallow` without the
`mutation` command is also `tool-failed`, with the message
`fallow <version> has no mutation command.`

The Action has the outputs `mutation-outcome`, `mutation-completion`,
`mutation-score`, `mutation-results` and `mutation-report-rendered`. The
GitLab dotenv report has `FALLOW_MUTATION_OUTCOME`.

### Version compatibility

The scripts probe the capability, not the version. The Action scope step and
the GitLab change-scope block read `fallow report --help` and look for
`--mutation-report`. The result is `HAS_MUTATION_REPORT` (Action, also the
output `mutation-report-rendered`) or `FALLOW_HAS_MUTATION_REPORT` (GitLab).

| Scripts | CLI | Behavior |
|---|---|---|
| Current | Has `--mutation-report` | Rust renders all mutation output. |
| Current | Has `fallow mutation`, no `--mutation-report` | The run, the cache, the result files and the result step work. The gate fails closed: the result step still fails the job on exit code 1. The comment, the review, the annotations and the summary have no mutation content. The job summary says `Mutation results are not in this summary: fallow <version> cannot render them. Use fallow <version> or later.` The GitLab job log prints a warning with the same advice. |
| Current | No `fallow mutation` | The probe `fallow mutation --help` fails. The outcome is `tool-failed`, and the result step exits 2. The analysis still runs and posts. |
| Earlier | Current | The earlier scripts pass no flag and keep their own section. The `gate_outcomes` member of the report is additive. |

The lowest version with `--mutation-report` is `MUTATION_REPORT_VERSION` in
`ci/scripts/mutation_common.sh`. The GitLab template pins its scripts to the
installed CLI version. The change-scope block is inline in the template, so
a custom `FALLOW_SCRIPTS_REF` needs no new script.

### Fork safety

The run executes the tests of the pull request. A test can read each secret
that the job has. The event and fork checks below are the security boundary.
They run in the shell, before any test.

- GitHub: the step runs only for the `pull_request`, `push`, `schedule`,
  `workflow_dispatch` and `merge_group` events. A `pull_request` job from a
  fork gets no secrets and a read-only token. The other four events run code
  of the repository itself. Each other event, for example
  `pull_request_target`, `issue_comment` or `workflow_run`, runs with the
  secrets and a write token of the base repository, and the job can check out
  the code of a fork. The payload of `issue_comment` and `workflow_run` does
  not always name the pull request, so the step refuses these events
  (`event-refused`). Do not check out the head of a fork pull request in a
  `pull_request_target` job: each later step runs the code of the fork with
  your secrets.
- GitHub: a private repository can send secrets to the workflows of fork pull
  requests (the setting "Send secrets and variables to workflows from fork
  pull requests"). The step cannot see that setting. Do not turn on mutation
  testing in such a repository for fork pull requests.
- GitLab: a merge request pipeline from a fork that runs in the target project
  has the CI/CD variables of the target project. The job refuses it
  (`fork-refused`). A pipeline that runs in the fork project has only the
  variables of the fork, and the job runs.

The run also removes values from the environment of the tests. This is
defense in depth, not a boundary:

- `GH_TOKEN`, `GITHUB_TOKEN`, `GITLAB_TOKEN`, `FALLOW_MUTATION_GH_TOKEN`, the
  GitHub OIDC request token and the Actions runtime token;
- `GITHUB_ENV`, `GITHUB_OUTPUT`, `GITHUB_PATH`, `GITHUB_STEP_SUMMARY`,
  `GITHUB_STATE` and `BASH_ENV`, so a test cannot write to the files of
  the later steps through these paths.

The mutation step gets no token. Only the scope step, which runs no project
code, gets `GH_TOKEN` for `gh pr diff`. `CI_JOB_TOKEN` stays, because a test
can need it for a package registry. Other secrets that the workflow puts into
the environment of the job stay visible to the tests.

A test process can live until the job ends, and it can change files that
later steps read. `fallow report` therefore treats `fallow-mutation.json`,
the status file and the scope diff as untrusted input. It caps the size,
checks the kind and the paths, checks the file digests, escapes each value
for markdown and for workflow commands, and caps each list. The read-only
token of a fork pull request limits the impact.

### Result cache in CI

The result cache (`<root>/.fallow/mutation/results.json`) makes the next run
faster, and a budgeted run continues after the stored results. The render
reads only the report of the job, never the cache.

- GitHub: `actions/cache/restore` and `actions/cache/save` keep the file. The
  key has the runner OS, the root, a digest of the runner config files,
  and the run id. A restore takes the newest entry of the same
  digest. The analysis cache leaves out `.fallow/mutation`. A fork pull
  request restores the cache but never saves it, so its tests cannot write
  results that a later trusted run reads. For the same reason, the Action
  passes `--reach-selection off` for a fork pull request.
- GitLab: the job cache keeps `.fallow/`. A GitLab cache key cannot hash
  files that the template does not know, so the job writes the same digest to
  `.fallow/mutation/ci-cache-key`. A restored cache with another digest is
  removed before the run. A fork pipeline that runs in the fork project
  writes only to the cache of the fork project.

The digest covers `vitest.config.*`, `vite.config.*`, `vitest.workspace.*`,
`bunfig.toml` and `tsconfig.json` at the root. The digest leaves out
`package.json` and the lockfiles, so a script change or a release of a
workspace package keeps the CI cache. The keys of the entries in the file stay
the authority (see [Result cache](#result-cache)). They hash the lockfile and
the `package.json` fields that a test run can read, so a dependency change
makes each entry miss.
A config that moves the cache directory moves the file out of the CI cache.

### Base ref on GitLab

The change-scope block fetches the base commit with `--depth=1` when the
clone does not have it. The diff uses three dots (from the merge base)
first, and two dots when the shallow clone has no merge base. When both
fail, the job prints a `[shallow-clone]` warning, and the run uses
`--changed-since`, which can stop with `FALLOW_CHANGED_FILES_FAILED` (a
missing commit or merge base) or `FALLOW_MUTATION_BASE_NOT_FOUND` (a ref
that does not resolve). Set `GIT_DEPTH: "0"` for that job.

## Signal on fix commits

`scripts/mutation-signal.mjs` measures how the output of `fallow mutation`
relates to real fixes in public projects (issue #5992). The script does not
change Fallow. The ledger is `benchmarks/mutation-signal.json`.

```bash
node scripts/mutation-signal.mjs select
node scripts/mutation-signal.mjs measure --bin <fallow> --out benchmarks/mutation-signal.json
node scripts/mutation-signal.mjs fixture
```

The work directory is `~/.cache/fallow-mutation-signal` by default. The
script refuses a work directory inside the Fallow checkout, because an
ancestor `node_modules` directory changes the module resolution of a project.
`measure` saves the result of each project and each repeat in the work
directory. A second run continues from these results. `--fresh` starts again.

### Selection

The corpus is the `manifest.json` files of the pinned commit of the TanStack
oracles repository (`packages/bug-search/bench`). Each manifest gives a public
repository `url` and a `cutoff` commit. The rule is frozen in `SELECTION`:

- First-parent commits after the cutoff, oldest first, with no merge commits.
- A committer date on or before `2026-12-09T00:00:00Z`.
- A subject with `fix`, `fixes`, `fixed` or `fixing` as the first word, in
  any case. A word such as `fixture` does not count.
- At least one changed source file and one changed test file.
- At most 5 commits for each project.

A fix commit with a source file and no test file gives no fact (c). The
ledger counts these commits apart (`fix_without_test`).

The package of a commit is the nearest directory with a `package.json` that
holds each changed file, else the repository root. The runner follows the
`auto` selection of `fallow mutation` for that package at the parent of the
fix (see Runners). A package where that selection finds no runner signal and
has no Vitest dependency is `unsupported-runner`.

### Facts

The script installs the dependencies without install scripts and runs the
changed test files of the fix with the runner of the package. A run that
cannot start (no test file, a missing build artifact in `dist/`, `lib/`,
`build/` or `node_modules`, or a config that does not load) is `error`, not
`fail`.

- Fact (a): at the parent of the fix, `fallow mutation --diff-file` runs on
  the reverse diff of the source files. The mutants are on the lines of the
  parent that the fix removes or changes. A renamed file keeps its parent
  name.
  - `hit`: at least one of these mutants is `survived` or `no_coverage`.
  - `miss`: each of them is `killed` or `timeout`.
  - `undecided`: no `hit`, and at least one has another status, for example
    `runtime_error`.
  - `no-mutants`: no mutant is on these lines, for example in a fix that only
    adds lines.
- Fact (b): the changed test files run on the parent sources (the revert).
  `survived` means they pass. The verdict needs tests that pass on the fix.
- Fact (c): `fail-to-pass` means the changed test files fail on the revert,
  pass on the fix, and also fail on the grandparent. The grandparent and the
  parent form the placebo pair: a test that passes on the grandparent changed
  its result without the fix (`placebo-flip`). `fails-on-fix` means the tests
  fail on the fix itself.
- `a_confirmed`: for a `hit`, the mutation run is repeated with the changed
  test files added to the parent. `confirmed` means a changed test file is
  one of the killers of a flagged mutant. A test that fails on the parent is
  a baseline failure there and kills no mutant. So only the changed tests
  that pass on the parent can confirm, and this fact does not confirm the
  defect itself.

The first 10 commits with a `hit` or `miss` and passing tests on the fix get
3 more fresh runs of fact (a), the revert, the fix and the placebo. The
confirm run is not repeated. `repeats` records the verdicts (a), (b) and (c)
of each run and the count of mutants with a different status.

The colord fixture checks the WCAG contrast ratio of `hsl(258 24% 36%)` and
`hsl(13 62% 77%)` in both orders, in 3 fresh processes for each revision. At
`42528dbb` the ratios are 4.50 and 4.48, and `isReadable` is `true` and
`false`. At `2ac7d8ed` both ratios are 4.49.

Each saved result carries a key of its inputs: the Fallow version, the time
budget, the oracles commit, the selection rule and the repeat count. A saved
result with another key is measured again.

### Results

Fallow 3.55.0 on 2026-12-09. Each rate has a Wilson 95% interval.

| Measure | Count | Rate | Interval |
|---|---|---|---|
| (a) `hit` of `hit` and `miss` | 59 of 78 | 0.76 | 0.65 to 0.84 |
| (a) `hit` of `hit` and `miss`, `fail-to-pass` commits only | 48 of 65 | 0.74 | 0.62 to 0.83 |
| (b) the revert survives the tests of the fix | 2 of 104 | 0.02 | 0.01 to 0.07 |
| (c) `fail-to-pass` of the commits whose tests pass on the fix | 102 of 104 | 0.98 | 0.93 to 1.00 |
| `a_confirmed` of the checked `hit` commits | 8 of 56 | 0.14 | 0.07 to 0.26 |

- The corpus has 70 projects. After the cutoffs it has 4,644 fix commits
  with a test and 454 fix commits without a test. The rule selected 286
  commits from 60 projects.
- 121 commits have no supported runner, for example Jest, Mocha or AVA.
  5 commits failed to install, because the npm config of the host refuses a
  remote tarball dependency. 160 commits have a measurement.
- Fact (a) failed on 54 of the 160 commits: 30 with a Vitest version below
  4.1, 13 with a baseline failure, 7 with a Vitest config that did not load,
  and 4 where the run starts at the root of a workspace that installs Vitest
  only in its packages. 26 commits had no mutant on the changed lines, and 2
  were `undecided`.
- 26 commits fail their tests on the fix. In the logs that were read, the
  cause is a setup gap: a workspace package that is not built, or a
  generated file. Fact (b) and the fact (c) rate leave these commits out.
- The 2 reverts that survive: one fix commit reverts an earlier change, and
  in the other the changed tests pass with and without the fix.
- The 10 repeated commits gave the same verdicts (a), (b) and (c) and the
  same status for each mutant in all 4 runs.
- The colord fixture passed.

### Limits

- Fact (a) has no base rate. The ledger does not give the rate of survivors
  on lines that the fix does not change. A `hit` shows that the tests did not
  protect the changed lines before the fix. It does not show that the
  survivor points at the defect.
- Fact (b) and fact (c) use only the changed test files. A test file that
  only the fix changes can depend on a helper that the fix also changes.
- The install runs no build step, so a test that needs build output cannot
  run. The setup patterns catch only some of these runs.
- The corpus holds small libraries. The results do not describe large
  applications.

## Ownership

| Part | Path |
|---|---|
| Mutant sites and instrumentation | `crates/mutation` |
| Component script blocks | `crates/mutation/src/blocks.rs`, `crates/engine/src/mutation/layout.rs` |
| Selection, test map, prune and rank | `crates/engine/src/mutation` |
| Runner protocol, companion, scheduler, report, verdict join, survivor type check, outcome journal | `crates/mutation-runner/src/mutation` |
| Type check request and response | `crates/type-aware/src/type_aware/mutant_typecheck.rs` |
| Type check in the companion | `tools/type-aware-sidecar/src/mutant-typecheck.mjs` |
| Envelopes | `crates/output/src/mutation.rs` |
| Config section | `crates/config/src/config/mutation.rs` |
| Saved report reader | `crates/engine/src/programmatic/mutation_report.rs` |
| Inspect and tasks | `crates/mutation-runner/src/runtime/mutation_report.rs`, `crates/mutation-runner/src/mutation_inspect.rs`, `crates/mutation-runner/src/mutation_tasks.rs` |
| CLI adapter and human output | `crates/cli/src/mutation_cli.rs`, `mutation_human.rs`, `mutation_tasks.rs` |
| Health join | `crates/cli/src/health/mutation_report.rs`, `crates/output/src/health_mutation.rs` |
| MCP tool `mutation` | `crates/mcp/src/tools/mutation.rs` |
| Node companion and runner adapters | `tools/mutation-runner` |
| Runner selection | `crates/mutation-runner/src/mutation/runner_select.rs` |
| Score gate entry | `crates/cli/src/gates.rs` (`mutation_gate_outcomes`) |
| Rule `fallow/mutation-survived` | `crates/output/src/explain/mod.rs` (`MUTATION_RULES`) |
| CI section, decision row and survivor text | `crates/output/src/mutation_ci.rs` |
| Report reader for `report --mutation-report` | `crates/cli/src/report/mutation_evidence.rs` |
| SARIF run of the survivors | `crates/output/src/mutation_sarif.rs`, `crates/cli/src/report/sarif_mutation.rs` |
| Join of the mutation evidence to the render | `crates/cli/src/cli_report.rs` |
| CI step, status file, render flags and cache digest | `ci/scripts/mutation_common.sh` |
| GitHub Action change scope | `action/scripts/scope.sh` |
| GitHub Action step and render flags | `action/scripts/mutation.sh`, `action/scripts/render-common.sh`, `action.yml` |
| GitLab template step and change scope | `ci/scripts/mutation.sh`, `ci/gitlab-ci.yml` |

## Tests

- `cargo test -p fallow-cli mutation` runs the CLI unit tests and the
  integration tests in `crates/cli/tests/integration/mutation_tests.rs`.
- The integration tests use a project with no test files for the exit policy,
  the verdict join and inspect, so they need no JavaScript runtime.
- The Vitest end-to-end test needs `node` on `PATH` and `npm ci` in
  `tools/mutation-runner`. Without them it prints a skip message and passes.
  The type check end-to-end test also needs `npm ci` in
  `tools/type-aware-sidecar`.
- `node --test test/mutant-typecheck.test.mjs` in `tools/type-aware-sidecar`
  tests the companion side of the type check.
- The `node:test` end-to-end test needs a supported `node` on `PATH`, and
  the `bun test` end-to-end test needs a supported `bun`. Without it, the
  test prints a skip message and passes.
- `cargo test -p fallow-output mutation_ci` runs the snapshot tests of the
  CI section, one for each state.
- `crates/cli/tests/integration/report_mutation_tests.rs` tests
  `fallow report --mutation-report` and `--mutation-not-run` on each format,
  with git projects that the tests build in temp directories.
- `bash ci/tests/run.sh` and `bash action/tests/run.sh` test the CI step,
  the render flags, the change scope, the exit codes and the fork refusal
  with a fake `fallow` binary (`ci/tests/mutation.sh`,
  `action/tests/mutation.sh`, `action/tests/scope.sh`).
- `npm test` in `tools/mutation-runner` runs the companion suites. The
  `bun test` suite is skipped when `bun` is not on `PATH`.
