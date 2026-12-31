# Fallow: Critical Gotchas

Common pitfalls and their correct solutions when working with fallow.

---

## Use an approved plan for unattended fixes

Save the complete preview. Review the edits and obtain approval before application.

```bash
fallow fix --dry-run --format json --quiet > plan.json
# After approval
fallow fix --plan plan.json --format json --quiet
```

A stale plan exits with code 2. Get a new preview and approval. Both `--yes` and `--force` require `--plan <FILE>` or `--plan -`, even in a pseudo-terminal.

---

## Don't Create Config Unless Needed

Fallow works with zero configuration for most projects thanks to auto-detecting framework plugins. Read the `plugins` field of `fallow schema` for the current registry. Creating an unnecessary config file can mask findings or override detection behavior.

```bash
# WRONG: creating config for a standard Next.js project
fallow init
# This may override auto-detected settings

# CORRECT: run analysis first with zero config
fallow dead-code --format json --quiet
# Only create config if you need to customize rules, ignore patterns, or entry points
```

Only create a config when you need to:
- Change rule severity levels for incremental adoption
- Add custom ignore patterns or ignore dependencies
- Specify additional entry points not auto-detected
- Configure duplication detection settings

---

## Use `--format json` for Agent Consumption

Human-formatted output contains ANSI colors, progress bars, and timing info. Never parse it programmatically.

```bash
# WRONG: parsing human output
fallow dead-code | grep "unused"

# CORRECT: use structured JSON
fallow dead-code --format json --quiet
```

The `--quiet` flag suppresses progress bars on stderr. Keep stderr separate from stdout when parsing JSON.

---

<a id="--changed-since-shows-only-new-findings"></a>

## `--changed-since` Scopes Findings to Changed Files

The `--changed-since` flag scopes findings to files modified since a git ref. It works with both `dead-code` and `duplication`. Existing findings in those files can remain; dead-code dependency findings remain project-wide. Use `fallow audit --gate new-only` to distinguish introduced findings from inherited ones.

```bash
# File-scoped findings are limited to files changed since main
fallow dead-code --format json --quiet --changed-since main

# Same for duplication, only clone groups involving changed files
fallow duplication --format json --quiet --changed-since main

# This shows ALL findings in the project
fallow dead-code --format json --quiet
```

Don't use `--changed-since` when auditing the full project. Use it for PR checks and incremental CI.

---

## Svelte Event Findings Are Project-Wide Listener Checks

`unused-svelte-event` reports a Svelte `createEventDispatcher` event that has no reachable listener in the project. This is different from `unused-component-emit`, which checks whether a Vue component ever emits its declared event.

```bash
fallow dead-code --format json --quiet --only-rules unused-svelte-event
```

Dynamic event names, dispatcher values that escape the component, and projects without a declared Svelte dependency are abstained to avoid false positives.

---

## Combining rules

Use `--only-rules` to include the rules in a list. Use `--skip-rules` to exclude them. Repeat the option or separate names with commas.

```bash
# Shows only unused exports
fallow dead-code --format json --quiet --only-rules unused-export

# Shows unused exports AND unused files
fallow dead-code --format json --quiet --only-rules unused-export,unused-file

# Shows ALL rules (default when no filter is specified)
fallow dead-code --format json --quiet
```

---

## Syntactic Analysis: No TypeScript Compiler

Default analysis uses Oxc for syntactic references. The optional `--type-aware` mode adds TypeScript checker evidence. Syntactic analysis has these limits:

- **Fully dynamic imports** (`import(variable)`) are not resolved. Only static strings, template literals with static prefixes, `import.meta.glob`, and `require.context` patterns
- **General type narrowing** is outside syntactic analysis. Fallow does recognize `if (x instanceof Foo)` guards and credits member calls on `x` as uses of `Foo` members
- **Conditional exports** based on runtime values are not analyzed
- **Function overload signatures are deduplicated**: TypeScript function overloads (multiple signatures for the same function name) are merged into a single export. They are not reported as separate unused exports

```typescript
// RESOLVED: static pattern with prefix
import(`./locales/${lang}.json`);

// RESOLVED: import.meta.glob
const modules = import.meta.glob('./modules/*.ts');

// NOT RESOLVED: fully dynamic
const mod = import(someVariable);
```

If fallow falsely flags something due to dynamic patterns, use inline suppression:

```typescript
// fallow-ignore-next-line unused-export
export const dynamicallyUsed = createHandler();
```

---

## Re-Export Chains Are Resolved

Fallow fully resolves `export *` and named re-export chains through barrel files. An export consumed through a chain of barrel files is NOT falsely flagged.

```typescript
// src/utils.ts
export const helper = () => {};  // NOT flagged, used via barrel chain

// src/index.ts (barrel)
export * from './utils';

// src/app.ts
import { helper } from './index';  // Resolves through the chain
```

A re-export alone does not prove that an export is used. If Fallow reports an export from a barrel, trace its consumers before removal. Dynamic imports and external callers may be outside static analysis.

---

## Exit Code 1 vs 2

| Code | Meaning | Action |
|------|---------|--------|
| 0 | No enforced gate failed | Check advisory findings |
| 1 | An enforced gate failed | Read `gate_outcomes` |
| 2 | Invalid input, stale fix plan, execution error or incomplete comparison | Check diagnostics and scope. Review a new plan if needed. |

Error-severity findings can trigger exit code 1. Default severity varies by rule: some rules default to `"warn"` or `"off"`. Use the rules system to control which findings fail CI:

```jsonc
// Warn on unused exports and types; other rules keep their defaults
{
  "rules": {
    "unused-file": "error",
    "unused-dependency": "error",
    "unused-export": "warn",
    "unused-type": "warn"
  }
}
```

Exit code 1 always means that an enforced gate failed. A load warning or a workspace diagnostic (for example `node-modules-missing` or a tsconfig `extends` that does not resolve) never changes the exit code. The only exceptions are `source-parse-degraded` and `source-nesting-too-deep` with `--fail-on-parse-error`. To find the gate, read `gate_outcomes` in the JSON output and look for an entry with `status: "fail"` and `enforced: true`. Under `--quiet` and in every machine format, fallow also prints one stderr line that names the failed gates, for example `[X] Exit code 1: gate health-findings (3 at or above error) failed.` On `health`, the `complexity` rules default to `warn`. Set a rule to `error` to fail the run on its findings.

Bare `fallow` enforces the same gates in every output format. For a job that only uploads a report, use `fallow --format sarif --report-only`. A failed gate keeps `status: "fail"` with `enforced: false`. An incomplete required comparison returns 2 even with this flag. Fetch the base ref and its history, or run the comparison at the scope of the saved baseline.

---

## `--fail-on-findings` Promotes Warn to Error

The `--fail-on-findings` flag promotes all `warn`-severity rules to `error` for that run. This means exit code 1 for ANY reported finding.

```bash
# With rules: { "unused-export": "warn" }

# This exits 0 even with warn-level findings
fallow dead-code --format json --quiet

# This exits 1 if ANY finding is found (warn promoted to error)
fallow dead-code --format json --quiet --fail-on-findings
```

Use `--fail-on-findings` for strict CI gates. Use the rules system for gradual adoption.

---

## Baseline Comparison Tracks Issue Identity

Baselines track findings by identity (file + rule + name), not by count. Adding a new unused export while fixing an old one doesn't cancel out.

```bash
# Save current state as baseline
fallow dead-code --format json --quiet --save-baseline fallow-baselines/dead-code.json

# Later: only fail on NEW findings not in the baseline
fallow dead-code --format json --quiet --baseline fallow-baselines/dead-code.json --fail-on-findings
```

Commit the baseline file to your repo. When a fix removes a finding or lowers a health finding severity, its entry stays in the file until you prune it. `fallow config baselines prune` removes entries that match no current finding, tightens downgraded health severity buckets (reported in `tightened[]`), and never adds an entry, so it is safe to run after each fix. It reads the paths in `baselines.deadCode`, `baselines.health` and `baselines.duplication`. A prune runs in one mode and refuses a file saved in another mode, because the run cannot see the findings of that file. For a file saved with `--production` or `--include-entry-exports`, pass the same flag to the prune. When other configured baselines use a different mode, pass `--only-analyses <dead-code|health|duplication>` to select only the matching kinds. The refusal exits 2 and prints the command to use. Do not save the file again to clear a refusal without a review of its findings.

---

## Duplication Modes Affect What's Detected

Each detection mode normalizes different syntax. Choose the mode that fits the comparison:

```bash
# Match AST tokens (default)
fallow duplication --format json --quiet --mode exact

# Match consistent local renames
fallow duplication --format json --quiet --mode structural

# Normalize all identifiers and literals
fallow duplication --format json --quiet --mode loose
```

`loose` mode produces the most findings but may include false positives where similar structure is coincidental.

Use `--near` separately when you want function-level clones with small inserted,
removed, or changed regions. Exact detection still follows `--mode`; near
detection reports `similarity` in `near_clone_groups`. Near matches do not change the duplication percentage.

---

## Workspace Flag Scopes Output, Not Analysis

The `--workspace` flag scopes **output** to a single package, but the full cross-workspace module graph is still built. This means:

- Imports from other workspace packages are still resolved
- Re-export chains crossing package boundaries are still tracked
- Only findings IN the specified package are reported

```bash
# Analyze everything, show only findings in "my-package"
fallow dead-code --format json --quiet --workspace my-package
```

---

## Production Mode Excludes Test Files

`--production` excludes test/dev files and only analyzes production scripts. This changes what's reported:

- Test files (`*.test.*`, `*.spec.*`, `*.stories.*`, `__tests__/**`) are excluded
- Only `start`, `build`, `serve`, `preview`, `prepare` scripts are analyzed
- Unused devDependencies are NOT reported (forced to `off`)
- Type-only production dependencies ARE reported (should be devDependencies)

```bash
# WRONG: using --production for a full audit
fallow dead-code --format json --quiet --production
# Misses test-file dead code and devDependency findings

# CORRECT: use --production only for production-focused CI
fallow dead-code --format json --quiet --production --fail-on-findings
```

---

## Watch Mode Is Not for Agents

The `watch` command starts an interactive file watcher that never exits. Never use it in agent workflows.

```bash
# WRONG: this will hang forever
fallow watch

# CORRECT: run one-shot analysis
fallow dead-code --format json --quiet
```

---

## Suppressing Duplication False Positives

Code duplication has its own suppression token: `code-duplication`. Use it for intentionally similar code (e.g., test helpers, generated patterns).

```typescript
// WRONG: using the wrong token
// fallow-ignore-file unused-export
// This suppresses dead code, not duplication

// CORRECT: suppress duplication for a specific line
// fallow-ignore-next-line code-duplication
const handler = createStandardHandler(config);

// CORRECT: suppress all duplication in a file
// fallow-ignore-file code-duplication

// CORRECT: suppress only one clone, with the reason next to the code
// fallow-ignore-start code-duplication -- one field block per locale
export const en = { title: "", body: "", footer: "" };
// fallow-ignore-end code-duplication
```

A next-line marker removes each clone instance that touches the next line. A clone of the code above often ends on that line, so the marker can hide a neighbor clone too. A range removes only the clones inside it, and cuts a neighbor clone at the range border. A cut part below `minTokens` or `minLines` is not reported.

Wrap the whole block or function in the range, not the line range that `fallow duplication` reports. The reported ranges of neighbor clones share border lines. Put each range marker on its own line: a marker after code on the same line has no effect and shows as `not_own_line`. Ranges support only `code-duplication`: `fallow duplication` reports a range marker with another kind, with no kind, an end with no start, a nested start, and a start with no end as an `invalid-suppression-marker` finding with the cause in `details.problem`, and such a marker has no effect. A cut neighbor clone has new lines and content, so it can show as a new clone in a baseline gate and needs a new `ignoredClones` key. Save the baseline again after you add a range.

This is separate from the dead code suppression tokens. See the full list of valid tokens in the [inline suppression reference](cli/inline-suppression.md).

---

## Decorated Members Are Skipped By Default

Class members with decorators (NestJS `@Get()`, Angular `@Input()`, TypeORM `@Column()`, etc.) are excluded from unused member detection by default. Decorator-driven frameworks consume these via reflection at runtime, so reporting them as unused would be a false positive.

```typescript
class UserController {
  @Get('/users')
  getUsers() { ... }  // NOT flagged, has decorator
}
```

### Opt specific decorators out via `ignoreDecorators`

If you use utility decorators that DO NOT imply reflective use (Playwright's `@step("label")`, internal labeling decorators like `@measure`, `@log`, `@retry`), list their names in the `ignoreDecorators` config option so the methods carrying them are checked for usage like undecorated methods.

```jsonc
// .fallowrc.json
{
  "ignoreDecorators": ["@step"]
}
```

Conservative semantics: a method carrying any decorator NOT in the list still gets skipped. So `@step` + `@Inject` on the same method stays treated as framework-managed. Matching rule: entries containing `.` (`"decorators.log"`) match the full dotted path; bare entries (`"step"` or `"decorators"`) match the leftmost segment, so a single bare `"decorators"` entry collapses an entire `@decorators.*` namespace. Both `"@step"` and `"step"` round-trip equivalently. Unmatched entries (a decorator name in the config that never appears in your codebase) surface as a one-time warning at end of run.

With the default empty list every decorated method is treated as framework-managed, which is what NestJS, Angular, and TypeORM projects need.

### Angular `@Input()` / `@Output()` are still covered by the component rules

The skip above applies only to generic `unused-class-member` detection. The dedicated Angular component rules (`unused-component-input` for `@Input()` / signal `input()` / `model()`, and `unused-component-output` for `@Output()` / signal `output()`, both default `warn`, gated on `@angular/core`) scope usage to the component itself: an input is dead when it is read by no code in its own class body or template (inline `template` or external `templateUrl`), and an output is dead when it is emitted (`.emit()`) nowhere in its own component. The scope is the component, not the project: an input that a parent binds via `[input]="..."` but the component itself never reads IS flagged, because the parent binding is satisfied while the value goes unused inside the component. These rules abstain on the whole component for any `extends` clause, a `{...this}` spread, JS-reserved-word names, accessor (`get` / `set`) inputs, and observable-stream `@Output`s (only `new EventEmitter()` initializers are harvested); `model()` is treated as input-only. Suppress an individual finding with `// fallow-ignore-next-line unused-component-input` or `-output`.

---

## JSDoc Visibility Tags Keep Exports Alive

By default, exports annotated with `/** @public */`, `/** @internal */`, `/** @beta */`, `/** @alpha */`, or `/** @api public */` are never reported as unused. This is designed for library authors whose exports are consumed by external projects not visible to fallow.

```typescript
// NOT flagged: @public annotation
/** @public */
export const createWidget = () => {};

// NOT flagged: @internal annotation
/** @internal */
export const resetState = () => {};

// NOT flagged: @beta annotation
/** @beta */
export const experimentalFeature = () => {};

// NOT flagged: @alpha annotation
/** @alpha */
export const unstableApi = () => {};

// NOT flagged: @api public variant
/** @api public */
export interface WidgetConfig {}

// STILL flagged: line comments don't count
// @public
export const notProtected = () => {};
```

Only `/** */` JSDoc block comments are recognized. Line comments (`// @public`) are ignored.

The `keepExportTags` config key selects the tags that keep an export. The default is all four tags. When a project uses `@internal`, `@alpha` or `@beta` for code that no consumer outside the project uses (for example `/** @internal Exported for tests. */`), set the key to `["public"]`. fallow then checks those exports like untagged exports:

```jsonc
{
  "keepExportTags": ["public"]
}
```

`fallow dead-code --trace <file>:<export>` names the tag when a tag keeps an export with no consumer (`kept_by_tag` in JSON). When you remove an export that the strict setting reports, also remove its stale `@internal` comment.

---

## `@expected-unused` JSDoc Tag for Intentional Dead Code

Exports annotated with `/** @expected-unused */` are treated as intentionally unused. They are excluded from unused export detection AND tracked for staleness. If the export later becomes used (imported by another module), fallow reports the `@expected-unused` tag as stale via the `stale-suppression` rule.

```typescript
// NOT flagged as unused: @expected-unused annotation
/** @expected-unused */
export const deprecatedHelper = () => {};

// If something starts importing deprecatedHelper,
// fallow reports the @expected-unused tag as stale
```

Use `@expected-unused` instead of `// fallow-ignore-next-line` when you want fallow to notify you if the export becomes referenced again. The `stale-suppression` rule (default: `warn`) controls severity.

Only `/** */` JSDoc block comments are recognized. The tag works on all export types.

---

## Stale Suppression Detection

Fallow detects `// fallow-ignore` comments and `@expected-unused` JSDoc tags that no longer match any finding. This prevents suppression comments from silently hiding findings that have been resolved or moved.

```typescript
// STALE: the export below is actually used now
// fallow-ignore-next-line unused-export
export const helper = () => {};  // imported in app.ts
```

Use `--only-rules stale-suppression` to filter for only stale suppression findings. The `stale-suppression` rule defaults to `warn`. Set to `error` in CI to enforce suppression hygiene:

```jsonc
{
  "rules": {
    "stale-suppression": "error"
  }
}
```

---

## JSDoc `import()` Types Count as References

Types referenced only from JSDoc `import()` annotations are tracked as type-only imports, so the referenced exports are not flagged as unused. This works for plain JavaScript files that want TypeScript types without converting to `.ts`.

```js
// src/app.js

/**
 * @param cfg {import('./types.ts').Config}
 * @returns {import('./types.ts').Result}
 */
function boot(cfg) {
  return { ok: true };
}
```

Fallow treats `Config` and `Result` in `./types.ts` as used. Works with `@param`, `@returns`, `@type`, `@typedef`, `@callback`, union annotations (`{import('./a').A | import('./b').B}`), nested member access, bare package specifiers, and parent-relative paths. Only `/** */` blocks are scanned.

---

## Command File Arguments Are Entry Points

A file that a command names in a `package.json` script or in one of these files becomes an entry point: `node scripts/seed.ts` keeps `scripts/seed.ts` and its imports reachable. A package whose binary the command runs (`eslint .`) counts as used.

- CI files: GitHub Actions, GitLab CI, CircleCI, Bitbucket Pipelines, Azure Pipelines, Buildkite, Drone, Travis CI, Woodpecker.
- Task files at the project root: `Makefile`, `justfile`, `Taskfile.yml`.
- Git hooks and staged-file commands: husky, Lefthook, simple-git-hooks, lint-staged. Production mode skips them.
- Infrastructure files: Dockerfile, Procfile, `fly.toml`.

In a `Makefile` and a `justfile`, Fallow resolves variables that hold plain text. It does not read included files.

Formatters, linters, and checkers are the exception. They read their file arguments but do not run them, so `eslint src/a.ts`, `prettier --check "**/*.ts"`, `oxlint src/`, `biome check`, `stylelint`, `textlint`, and similar tools make no entry points. This applies to the common package-manager and wrapper forms (`npx`, `pnpm exec`, `pnpm --filter web exec`, `pnpm -r exec`, `yarn run`, `cross-env`, `dotenv -e .env --`, `varlock run --`), and to a call of a script that runs the tool (`npm run lint -- src/a.ts`, `npm run lint src/a.ts`, `yarn lint src/a.ts`). The tool stays a used dependency, its `--config` file stays tracked, and a module that it loads through a flag (`eslint -f ./fmt.js`, `prettier --plugin=./plugin.mjs`) stays reachable.

A command in a workspace package that the command selects resolves its file arguments against the directory of that package. `yarn workspace web node scripts/a.ts`, `pnpm --filter web exec tsx scripts/a.ts`, `npm exec -w web -- tsx scripts/a.ts`, and a call of a script of that package (`npm run -w web gen -- scripts/a.ts`) make `scripts/a.ts` of the `web` package an entry point. A pnpm filter can be a name, a name glob (`'@acme/*'`), a directory (`./packages/*`, `{packages/web}`), or an exclusion (`'!web'`). A selection of several packages resolves the file in each package where the file exists. This includes every package: `pnpm -r exec tsx scripts/a.ts`, `yarn workspaces foreach -A exec tsx scripts/a.ts` (narrowed by `--include` and `--exclude`), `yarn workspaces run gen scripts/a.ts`, and `npm --workspaces run gen -- scripts/a.ts`. `yarn workspaces foreach -A` also runs in the root package, as yarn berry does, and its `--include` and `--exclude` match a workspace name or directory (`.` is the root). `pnpm -w` also selects the root package. `--include-workspace-root` adds the root package: in pnpm to `-r` and to a filter that only excludes packages (`--filter '!web'`), and in npm to every workspace selection (`-w web`, `--workspaces`). Without it, `pnpm -r`, `yarn workspaces run`, and `npm --workspaces` leave out the root package. From a workspace package, `npm --workspaces` selects only that package. A `start` script that calls a script in selected packages (`pnpm -r run serve`, `pnpm -C packages/web run serve`) makes that script a runtime script of each package. A script call in the directory of a workspace package (`pnpm -C packages/web run gen scripts/a.ts`, `npm --prefix packages/web run gen -- scripts/a.ts`, `yarn --cwd packages/web gen scripts/a.ts`) runs the script of that package with the forwarded arguments. The formatter and linter rule above still applies in each selected package.

A command that runs in workspace packages that Fallow cannot resolve makes no entry points, because those packages resolve the paths against their own directories. This covers the pnpm dependency and changed-package filters (`web...`, `[origin/main]`), the other `yarn workspaces foreach` selections (`--since`, `--recursive`, `--from`, `--worktree`, `--no-private`), and task runners (`turbo run lint -- src/a.ts`, `nx`, `lerna`). The binary stays a used dependency. A command in another directory (`pnpm -C docs exec tsx scripts/a.ts`, `npm --prefix`, `yarn --cwd`) resolves its file arguments against that directory. `yarn node <file>` runs the file with Node.js, also after `yarn --cwd <dir>` and `yarn workspace <name>`.

A declared script with the name of a tool runs instead of the tool. With `"eslint": "node tools/check.js"`, `yarn eslint src/a.ts` keeps `src/a.ts` as an entry point.

For another command whose file arguments are data, list it in `ignoreCommandEntries`:

```jsonc
{
  "ignoreCommandEntries": ["my-codegen"]
}
```

`["*"]` turns off entry points from all commands, including modules that a linter loads through a flag (`eslint -f ./fmt.js`); declare the real entries in `entry` instead.

---

## JSX `<script src>` and `<link href>` Are Asset References

Inside JSX/TSX files, lowercase intrinsic `<script src="...">` and `<link rel="stylesheet|modulepreload" href="...">` are tracked as asset references, same as in plain HTML files. This is needed for SSR frameworks like Hono where layout components emit HTML via JSX.

```tsx
// src/layout.tsx

export const Layout = () => (
  <html>
    <head>
      <link rel="stylesheet" href="/static/style.css" />
      <script src="/static/app.js"></script>
    </head>
    <body><h1>Hello</h1></body>
  </html>
);
```

Fallow marks `static/style.css` and `static/app.js` as reachable. Root-relative paths (starting with `/`) resolve from the source file's parent directory first, then the project root, matching how Vite/Parcel/Hono serve static assets. Only `StringLiteral` attribute values are captured: expression containers (`href={someVar}`) and capitalized React-style components (`<Script>`, `<Link>`) are intentionally ignored because they have component-specific semantics.

---

## GraphQL `#import` Documents Are Tracked

GraphQL `.graphql` and `.gql` files can keep nearby fragment documents reachable with relative `#import` comments. Fallow tracks `./` and `../` specifiers, including extensionless imports that resolve through `.graphql` and `.gql`; package-style specifiers are ignored.

```graphql
# src/query.graphql

#import "./fragments/user-fields"

query CurrentUser {
  currentUser {
    ...UserFields
  }
}
```

Fallow marks `src/fragments/user-fields.graphql` or `src/fragments/user-fields.gql` as reachable when either file exists. A typo in the relative path is reported as an unresolved import instead of silently dropping the edge.

---

## Tailwind v4 `@theme` Tokens Are Conservative Cleanup Candidates

When `fallow health --css` reports `css_analytics.unused_theme_tokens`, treat the rows as dead-design-token candidates, not as auto-fix instructions. A Tailwind v4 `@theme` token such as `--color-brand` is considered used when fallow sees a generated utility suffix such as `bg-brand` or `text-brand`, a `var(--color-brand)` read, an `@apply` utility, a Tailwind arbitrary value such as `rounded-[--radius-card]`, or another `@theme` token that references it.

The detector intentionally abstains when a Tailwind plugin, a Tailwind `@config` file, or a published CSS surface could consume tokens invisibly. An `@config` file with only literal values does not stop the detector, and a token that its `theme` names is in use. Always run the row's `actions[].command` verification before deleting a token, and do not run `fallow fix` for these rows.

The same Tailwind v4 projects also get `css_analytics.token_consumers`, the reverse index: per `@theme` token, where it is consumed (a `consumer_count` plus a located `consumers[]` sample tagged `theme-var` / `css-var` / `utility` / `apply`), so you can read a token's blast radius before changing it. Treat `consumer_count` as a static lower bound: a computed class name such as `bg-${color}` is invisible to the scan, so a `0` here is the same "nothing fallow can see consumes this" population as `unused_theme_tokens`, not a deletion proof. `token_consumers` is descriptive context with no `actions[]`; drive any deletion off `unused_theme_tokens` and its verification command.

`token_consumers` also covers CSS-in-JS token DEFINITIONS (StyleX `defineVars` / `unstable_defineVarsNested`, vanilla-extract `createTheme` / `createThemeContract` / `createGlobalTheme`, and PandaCSS `defineTokens`). Member reads use `kind` `js-member`; StyleX `createTheme` / `unstable_createThemeNested` calls apply the complete resolved variable group and use `kind` `js-call`, including partial overrides and empty reset themes. `token` is the binding-qualified dotted access path (`vars.color.primary`) and `namespace` is the defining binding (`vars`). PandaCSS entries use the defining binding plus token path (`tokens.colors.brand`) and `token(...)` consumers are also tagged `js-call`. The cross-file scan uses fallow's shared import resolver, so direct named token-contract imports through relative paths, tsconfig `paths` aliases, and workspace packages can resolve to the token definition. Same-file StyleX reads are included. Dynamic import strings, unresolved aliases, generated package state, dynamic computed token access, and dynamic token-object structure still keep `consumer_count` a lower bound, and unlike Tailwind there is no corroborating dead-token finding, so a CSS-in-JS `consumer_count` of `0` is a weaker signal. Detection is gated on imports in the analyzed source files, including workspace packages whose root manifest does not declare the styling library. StyleX's built-in `@stylexjs/stylex` and `stylex` sources are recognized, with named aliases plus namespace/default imports supported for calls to the StyleX API itself. Barrel re-exports and default or namespace imports of token contracts conservatively abstain. Compiler-configured `importSources`, custom package aliases, CommonJS, and `stylex.env`-backed token structures are outside the current support boundary.

## CSS Health Candidates Are Advisory

`fallow health --css` also emits advisory cleanup and typo candidates in `css_analytics.unreferenced_css_classes` (a plain-CSS class defined but matched by no `class`/`className` in project markup), `css_analytics.unresolved_class_references` (the reverse: a markup class one edit away from a defined class, a likely typo), `css_analytics.unused_font_faces`, `css_analytics.undefined_keyframes`, and `css_analytics.font_size_unit_mix`. Treat them like review prompts, not confirmed defects. Run each row's `actions[].command` before changing CSS, because fonts, classes, animations, and type scales can be driven by inline styles, JavaScript, CMS templates, or preprocessor expansion that static analysis intentionally does not execute.

`fallow health --css` also derives `styling_health`, a descriptive A-F grade (and 0-100 `score`) for CSS quality, scored SEPARATELY from the code `health_score`. It is descriptive-only: it never gates an exit code, badge, or CI, and never affects the code score, so do NOT branch automation on it. Read it as a design-system credibility signal. It weights design-token DRIFT over byte-identical repetition: the `token_erosion` penalty includes a hardcoded-value-sprawl term over distinct `box-shadow` / `border-radius` / `line-height` values, but counts only HARDCODED literals: a system that references its scale via `var(--*)` scores 0 sprawl regardless of how many tokens it defines (so "tokenize repeated values" is the remedy the human output suggests). A grade from a thin CSS surface (or predominantly compile-time-atomic CSS-in-JS like StyleX/Panda) is marked `confidence: "low"` with a reason. `styling_health.formula_version` bumps when the rubric is recalibrated; if you diff the score/grade over time, gate on it and re-baseline at a bump rather than reading the step-change as a regression.

---

## Library Packages: Use `publicPackages` Instead of Visibility Tags

In monorepos, shared library packages have exported APIs consumed by external consumers not visible to fallow. Instead of annotating every export with `/** @public */` (or `@internal`, `@beta`, `@alpha`), use the `publicPackages` config to mark entire workspace packages as public libraries. Exports and exported enum/class members from these packages are excluded from unused API detection.

```jsonc
{
  "publicPackages": ["@myorg/shared-lib", "@myorg/ui-kit"]
}
```

When a workspace package is not `"private": true`, has an `exports`, `main` or `module` field, and has findings on the exports or members of its entry, fallow adds a `public-package-candidate` entry to `workspace_diagnostics[]` that names the package. Read it as a question: if the project publishes the package, add it to `publicPackages`. If the package is internal, set `"private": true` in its `package.json`, or leave the findings as they are. The entry changes no finding and no gate.

This is the correct solution for library false positives in monorepos. Only use JSDoc visibility tags (`/** @public */`, `/** @internal */`, etc.) for individual exports in application packages.

---

## Dynamically Loaded Files: Use `dynamicallyLoaded`

Files loaded at runtime via plugin systems, locale directories, or lazy module patterns are not statically reachable from entry points. Use `dynamicallyLoaded` to mark these files as always-used.

```jsonc
{
  "dynamicallyLoaded": ["plugins/**/*.ts", "locales/**/*.json"]
}
```

```bash
# WRONG: suppressing individual files
# fallow-ignore-file unused-file  (in each plugin file)

# CORRECT: declare the pattern in config
# { "dynamicallyLoaded": ["plugins/**/*.ts"] }
```

This is preferable to adding inline suppression comments to every dynamically loaded file.

When `dynamicallyLoaded` matches an analyzed JS, TS, or component module, `constant-parameter`, `unused-return-key` and `unused-argument-key` scope computed `import()` and `require()` loads to those files. List every module that a computed loader can reach.

---

## Class Instance Members Are Tracked

Fallow tracks class member usage through instance variables. If you instantiate a class and call methods on the instance, those members are marked as used.

```typescript
class MyService {
  greet() { return 'hello'; }   // NOT flagged: used via instance
  unused() { return 'bye'; }    // Flagged: never called
}

const svc = new MyService();
svc.greet();
```

This also handles whole-object instance patterns (`Object.values(svc)`, `{ ...svc }`, `for..in`) conservatively (all members marked as used). The tracking is scope-unaware, so same-named variables in different scopes may produce false negatives (not false positives).

---

## Type-Only Dependencies Should Be devDependencies

In `--production` mode, fallow detects production dependencies that are only imported via `import type`. Since TypeScript types are erased at runtime, these packages should be in `devDependencies` instead.

```typescript
// If "zod" is in dependencies (not devDependencies):
import type { ZodSchema } from 'zod';  // Flagged as type-only dependency

// This is a real import, not type-only:
import { z } from 'zod';  // NOT flagged
```

```bash
# Detect type-only dependencies (reported automatically with --production)
fallow dead-code --format json --quiet --production

# Allow one dependency: add the package to `ignoreDependencies` in the config.
# A comment cannot suppress this finding.
```

The `type-only-dependency` rule defaults to `warn`. Suppress with `"type-only-dependency": "off"` in your rules config if you intentionally keep type-only packages in production dependencies.

---

## Test-Only Dependencies Should Be devDependencies

Fallow detects production dependencies that are only imported from test files (`*.test.*`, `*.spec.*`, `__tests__/**`). Since these packages are never used in production code, they should be in `devDependencies` instead.

A test runner config or setup file (`vitest.config.*`, `vitest.unit.config.ts`, `jest.setup.*`, `playwright-ct.config.ts`) counts as a test file. Other config files (`astro.config.mjs`, `vite.config.ts`, `next.config.js`) count as production use, so a package that only they import is not reported as test-only.

```typescript
// If "msw" is in dependencies (not devDependencies):
// src/handlers.test.ts
import { setupServer } from 'msw/node';  // Flagged as test-only dependency

// src/app.ts: no imports of "msw" here
```

```bash
# Detect test-only dependencies (reported automatically)
fallow dead-code --format json --quiet

# Allow one dependency: add the package to `ignoreDependencies` in the config.
# A comment cannot suppress this finding.
```

The `test-only-dependency` rule defaults to `warn`. Suppress with `"test-only-dependency": "off"` in your rules config if you intentionally keep test-only packages in production dependencies.

---

## GitLab CI: `FALLOW_COMMENT` vs `FALLOW_REVIEW`

These are separate features and can be used independently or together:

- **`FALLOW_COMMENT: "true"`**: posts a single summary comment on the MR with finding counts and a findings table
- **`FALLOW_REVIEW: "true"`**: posts inline code review comments on the exact MR diff lines where findings were found

```yaml
# WRONG: expecting inline review comments from FALLOW_COMMENT
variables:
  FALLOW_COMMENT: "true"
# This only posts a summary comment, not inline annotations

# CORRECT: use FALLOW_REVIEW for inline diff comments
variables:
  FALLOW_REVIEW: "true"

# CORRECT: use both for summary + inline
variables:
  FALLOW_COMMENT: "true"
  FALLOW_REVIEW: "true"
```

Both require a `GITLAB_TOKEN` CI/CD variable (project access token with `api` scope). `CI_JOB_TOKEN` is read-only for MR notes in the official GitLab API, so it is not enough for summary comments or inline discussions.

---

## License Errors Include a Machine-Readable Code Suffix

`fallow license refresh` and `fallow license activate --trial` can fail with a backend error. The CLI always appends the raw HTTP status and the backend error code after the human hint, so scripts can grep for the code without parsing prose:

```
fallow license refresh: your stored license is too stale to refresh: set FALLOW_API_KEY to a full-access key and run `fallow license refresh` again (generate one at https://fallow.cloud/settings#api-keys) (HTTP 401, code token_stale)
```

Stable codes the CLI surfaces today:

| Code | Operation | Meaning |
|------|-----------|---------|
| `token_stale` | `refresh` | Stored JWT is more than 45 days past its `exp`. Surfaced only when no full-access API key was available to retry with. |
| `invalid_token` | `refresh` | Stored JWT is missing required claims (e.g. `sub`). Reactivate. |
| `unauthorized` | `refresh` or `trial` | Auth failed. Reactivate. |
| `rate_limit_exceeded` | `trial` | Trial endpoint is capped at 5 per hour per IP. Wait or use a different network. |

To detect a rate-limited trial signup in CI:

```bash
if fallow license activate --trial --email "$EMAIL" 2>&1 | grep -q "code rate_limit_exceeded"; then
  echo "Trial rate-limited; fallback to cached FALLOW_LICENSE" >&2
fi
```

Unknown codes fall back to the backend `message` field when present, otherwise the raw body, so existing scripts that match on HTTP status alone still work.

---

## GitLab CI: Auto `--changed-since` in MR Pipelines

The official GitLab CI template automatically sets `--changed-since $CI_MERGE_REQUEST_DIFF_BASE_SHA` in merge request pipelines. You do not need to set `FALLOW_CHANGED_SINCE` manually unless you want a different ref.

```yaml
# UNNECESSARY: changed-since is auto-detected in MR pipelines
variables:
  FALLOW_CHANGED_SINCE: "origin/main"

# CORRECT: let the template auto-detect
# (no FALLOW_CHANGED_SINCE needed, it reads the merge base of the MR)
```

Override `FALLOW_CHANGED_SINCE` only when you need a specific ref (e.g., a release branch). An empty value does not disable the auto-detection.

---

## GitLab CI: Package Manager Detection

The GitLab CI template auto-detects the project's package manager from lockfiles (`package-lock.json` for npm, `pnpm-lock.yaml` for pnpm, `yarn.lock` for yarn). MR comments and review comments use the correct commands for the detected manager.

This means review comments will show `pnpm remove lodash` instead of `npm uninstall lodash` in a pnpm project. No configuration is needed; detection is automatic.
