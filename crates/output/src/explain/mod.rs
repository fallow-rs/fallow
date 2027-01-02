//! Metric and rule definitions for explainable CLI output.
//!
//! Provides structured metadata that describes what each metric, threshold,
//! and rule means, consumed by the `_meta` object in JSON output and by
//! SARIF `fullDescription` / `helpUri` fields.

use serde_json::Value;

mod defaults;
pub mod examples;
mod guides;
mod mirrored_directory;
mod rationale;
mod shared_state;

pub use defaults::{default_rule_severities, is_rule_severity_key};

/// Rule definition for SARIF `fullDescription` and JSON `_meta`.
pub struct RuleDef {
    /// Canonical rule id, such as `fallow/unused-export` or
    /// `fallow/sql-injection`; used as the SARIF rule id.
    pub id: &'static str,
    /// Coarse category label used by the sticky PR/MR comment renderer to
    /// group findings into collapsible sections (Dead code, Dependencies,
    /// Duplication, Health, Architecture, Suppressions). One source of
    /// truth so the CodeClimate / SARIF / review-envelope path and the
    /// renderer never drift; a unit test below asserts every RuleDef has
    /// a non-empty category.
    pub category: &'static str,
    /// Human-readable rule title.
    pub name: &'static str,
    /// One-line description used as the SARIF `shortDescription`.
    pub short: &'static str,
    /// Paragraph-length description used as the SARIF `fullDescription`.
    pub full: &'static str,
    /// Path under the docs site base URL for the rule's `helpUri`: the rule
    /// page `rules/<id>`, where `<id>` is the id without its prefix.
    pub docs_path: &'static str,
}

/// Rule definitions for every dead-code family finding.
pub const CHECK_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/unused-file",
        category: "Dead code",
        name: "Unused Files",
        short: "File is not reachable from any entry point",
        full: "Source files that are not reachable from any entry point (such as app entries, scripts, tests, or config files). Detection traces imports from configured entry points. If nothing loads these files dynamically, you can safely delete them.",
        docs_path: "rules/unused-file",
    },
    RuleDef {
        id: "fallow/unused-export",
        category: "Dead code",
        name: "Unused Exports",
        short: "Export is never imported",
        full: "Named exports that no other module in the project imports, covering both direct exports and re-exports through barrel files. The symbol may still be used locally inside the same file. Exports with a JSDoc tag listed in `keepExportTags` (by default `public`, `internal`, `alpha`, and `beta`) are skipped. In default mode, test imports count as usage; enable `test-only-export` to report exports used only by test files.",
        docs_path: "rules/unused-export",
    },
    RuleDef {
        id: "fallow/unused-type",
        category: "Dead code",
        name: "Unused Type Exports",
        short: "Type export is never imported",
        full: "Type-only exports (interfaces, type aliases, and enums used only as types) that no other module imports. They emit no runtime code but add maintenance overhead.",
        docs_path: "rules/unused-type",
    },
    RuleDef {
        id: "fallow/private-type-leak",
        category: "Dead code",
        name: "Private Type Leaks",
        short: "Exported signature references a private type",
        full: "Exported values or types whose public TypeScript signature references a non-exported type declared in the same file. Callers cannot name that private type directly, so either export the backing type or remove it from the public signature.",
        docs_path: "rules/private-type-leak",
    },
    RuleDef {
        id: "fallow/deprecated-export-in-use",
        category: "Dead code",
        name: "Deprecated Exports in Use",
        short: "Export marked @deprecated is still referenced",
        full: "Exports with a leading `@deprecated` JSDoc tag that are still referenced by at least one reachable file. Each finding reports the reference count, up to 10 sample call sites sorted by path and line, and the deprecation message. A deprecated export with zero references is reported as an unused export instead, flagged as deprecated. References from unreachable files do not count. `public_api` is true if the export is declared in an entry point or re-exported from one, because external callers are not visible and fallow cannot guarantee safe removal. This rule defaults to `warn`. Per-path overrides match the file that declares the export.",
        docs_path: "rules/deprecated-export-in-use",
    },
    RuleDef {
        id: "fallow/unused-dependency",
        category: "Dependencies",
        name: "Unused Dependencies",
        short: "Dependency listed but never imported",
        full: "Packages listed in `dependencies` that no source file imports or requires. Packages loaded implicitly by a framework or CLI tool may be reported if no fallow plugin recognizes them; add them to `ignoreDependencies` to keep them.",
        docs_path: "rules/unused-dependency",
    },
    RuleDef {
        id: "fallow/unused-dev-dependency",
        category: "Dependencies",
        name: "Unused Dev Dependencies",
        short: "Dev dependency listed but never imported",
        full: "Packages listed in `devDependencies` that no test file, config file, or script imports. Build tools or presets referenced only by name inside an unrecognized config file may be reported; add them to `ignoreDependencies` to keep them.",
        docs_path: "rules/unused-dev-dependency",
    },
    RuleDef {
        id: "fallow/unused-optional-dependency",
        category: "Dependencies",
        name: "Unused Optional Dependencies",
        short: "Optional dependency listed but never imported",
        full: "Packages listed in `optionalDependencies` that are never imported. Because optional dependencies are often platform-specific, verify they are not needed on any supported platform before removing them.",
        docs_path: "rules/unused-optional-dependency",
    },
    RuleDef {
        id: "fallow/type-only-dependency",
        category: "Dependencies",
        name: "Type-only Dependencies",
        short: "Production dependency only used via type-only imports",
        full: "Production dependencies imported only via `import type`. Because type imports are stripped at compile time and emit no runtime code, these packages can move to `devDependencies`.",
        docs_path: "rules/type-only-dependency",
    },
    RuleDef {
        id: "fallow/test-only-dependency",
        category: "Dependencies",
        name: "Test-only Dependencies",
        short: "Production dependency only imported by test files",
        full: "Production dependencies imported only by test files. Because production entry points do not need them at runtime, they can usually move to `devDependencies`.",
        docs_path: "rules/test-only-dependency",
    },
    RuleDef {
        id: "fallow/dev-dependency-in-production",
        category: "Dependencies",
        name: "Dev Dependencies Used in Production",
        short: "devDependency imported by production code with a runtime import",
        full: "A package in `devDependencies` that production code (non-test, non-config files) imports as a runtime value. Whether to move it to `dependencies` depends on how you deploy: a production-only install (`pnpm install --prod`) omits `devDependencies`, breaking runtime imports, whereas a bundled build that inlines the package resolves nothing at runtime. Type-only imports (`import type`) are ignored because types are erased at build time, and packages already listed in `dependencies`, `peerDependencies`, or `optionalDependencies` are skipped. Private apps whose framework plugin proves self-contained production output (SvelteKit, Nuxt, Nitro, Next.js static export, Astro static builds, and pure client Vite SPAs) are also skipped unless a script or Dockerfile runs a production-only install.",
        docs_path: "rules/dev-dependency-in-production",
    },
    RuleDef {
        id: "fallow/unused-enum-member",
        category: "Dead code",
        name: "Unused Enum Members",
        short: "Enum member is never referenced",
        full: "Enum members that are never referenced anywhere in the codebase. Scope-aware binding analysis tracks all references, including computed property access.",
        docs_path: "rules/unused-enum-member",
    },
    RuleDef {
        id: "fallow/unused-class-member",
        category: "Dead code",
        name: "Unused Class Members",
        short: "Class member is never referenced",
        full: "Public class methods and properties that are never referenced anywhere in the project. Members marked `private` and `#private` are skipped; protected members are checked by `unused-protected-class-member`.",
        docs_path: "rules/unused-class-member",
    },
    RuleDef {
        id: "fallow/unused-store-member",
        category: "Dead code",
        name: "Unused Store Members",
        short: "Store member is never accessed by any consumer",
        full: "Pinia store members (`state`, `getters`, or `actions` keys, or keys returned from a setup store) that are never accessed anywhere in the project. The store itself is imported, so the file is reachable, but that member is unused. Defaults to `warn` because Pinia plugins and dynamic dispatch can access store members dynamically. Runs only when `pinia` or `@pinia/nuxt` is a declared dependency.",
        docs_path: "rules/unused-store-member",
    },
    RuleDef {
        id: "fallow/unused-protected-class-member",
        category: "Dead code",
        name: "Unused Protected Class Members",
        short: "Protected class member is never referenced",
        full: "Class methods and properties marked `protected` that neither the declaring class nor any subclass accesses. Reads via `this` or `super` in the class or a subclass count as usage, and subclass overrides count if the base class calls that member. Classes exported as part of a package's public API are skipped because external callers may subclass them. Production mode ignores references in test files. Defaults to `off`. Known limitations: string-key access (`this[\"member\"]()`) is not tracked, and constructor parameter properties (`constructor(protected readonly x: X)`) are skipped.",
        docs_path: "rules/unused-protected-class-member",
    },
    RuleDef {
        id: "fallow/unused-frozen-object-member",
        category: "Dead code",
        name: "Unused Frozen Object Members",
        short: "Static key of an internal Object.freeze literal map is never read",
        full: "Static keys of an exported `const` initialized from `Object.freeze({ ... })` that no code reads, while another key of the same map is read. Objects on a public package entry surface, typed or asserted maps, maps with spreads, computed keys, accessors, or `this` references, and maps that escape as values or are enumerated (`Object.keys`, `for..in`, `keyof typeof`, dynamic bracket access, member calls, or writes) are skipped. Defaults to `off`. No automatic fix is available because initializer expressions can have side effects.",
        docs_path: "rules/unused-frozen-object-member",
    },
    RuleDef {
        id: "fallow/namespace-escape",
        category: "Dead code",
        name: "Namespace Escapes",
        short: "Namespace binding is used as a whole value, so its exports are not checked",
        full: "A namespace import (`import * as Ns`) used as a whole value: passed as a function argument, assigned, cast, spread, read via a computed key, inspected with calls like `Object.keys(Ns)`, or re-exported with `export { Ns }`. Because fallow cannot determine which members are read, it marks every export of the target module (and its re-exported modules) as used, hiding them from `unused-export` and `unused-type`. Reported on the import with the count of hidden exports; bindings that hide zero exports are skipped. Defaults to `off`.",
        docs_path: "rules/namespace-escape",
    },
    RuleDef {
        id: "fallow/test-only-export",
        category: "Dead code",
        name: "Test-Only Exports",
        short: "Export is used only by test-side files",
        full: "An export used only by test-side files. By default the rule checks values. Set `testOnlyExports.includeTypes` to `true` to include type aliases and interfaces. Test-side files are those excluded by `--production`: tests, stories, fixtures, benchmarks, `production.ignore` globs, and helpers reachable only from tests. Any file reachable from a runtime or support entry point counts as production code. In default mode, test imports count as uses. In `--production` mode, this rule does not run and `unused-export` or `unused-type` can report the export. Entry-point exports, `keepExportTags`, `ignoreExports`, and plugin rules exempt exports just as in `unused-export`. `colocated_only` is true if every test-side importer is in the same directory as the declaring file, which often indicates an intentional test seam. Test-only usage does not mark an `@expected-unused` tag as stale. Defaults to `off`.",
        docs_path: "rules/test-only-export",
    },
    RuleDef {
        id: "fallow/test-only-file",
        category: "Dead code",
        name: "Test-Only Files",
        short: "Source file is reachable only from test-side files",
        full: "A non-test, non-production-entry source file that is not reachable from any production entry point, while at least one test-side file reaches it. Because tests import it, default mode does not report it as `unused-file`. In `--production` mode, this rule does not run because `unused-file` already reports such files. Defaults to `off`.",
        docs_path: "rules/test-only-file",
    },
    RuleDef {
        id: "fallow/unconsumed-workspace-export",
        category: "Dead code",
        name: "Unconsumed Workspace Exports",
        short: "Private workspace package.json#exports subpath is not imported by any other workspace",
        full: "A concrete subpath declared in `package.json#exports` of a private workspace package (`private: true` and not matched by `publicPackages`) that no file outside that workspace imports. Wildcard patterns (`*`), `./package.json`, `null` restricted subpaths, and non-code static assets are skipped. Defaults to `off`.",
        docs_path: "rules/unconsumed-workspace-export",
    },
    RuleDef {
        id: "fallow/unused-package-import",
        category: "Dead code",
        name: "Unused Package Imports",
        short: "Package.json #imports key is not imported by any file in the package",
        full: "A `#...` subpath mapping key declared in `package.json#imports` that no file in the owning package imports. Wildcard patterns (`#utils/*`) are credited when any specifier in that package matches them, and `null` restricted keys are skipped. Production mode skips this rule and reports no findings. Defaults to `off`.",
        docs_path: "rules/unused-package-import",
    },
    RuleDef {
        id: "fallow/missing-package-target",
        category: "Dead code",
        name: "Missing Package Targets",
        short: "Target file referenced by package.json imports or exports does not exist",
        full: "A local target path (`./...`) referenced by a concrete key in `package.json#imports` or `package.json#exports` that does not exist on disk and does not map to a discovered source file or gitignored build output. Wildcard patterns (`*`), `./package.json`, `null` restricted entries, and bare package specifiers in `#imports` are skipped. Defaults to `off`.",
        docs_path: "rules/missing-package-target",
    },
    RuleDef {
        id: "fallow/low-signal-test",
        category: "Dead code",
        name: "Low-Signal Tests",
        short: "Test provides weak or noisy verification signal",
        full: "A test case or test file that matches a test-integrity category: `empty-test-body` (empty callback body; skips `it.todo` and `it.skip`), `smoke` (no assertion, or only weak existence or non-throw assertions; a `@ts-expect-error` comment or a Testing Library throwing query (`getBy*`, `getAllBy*`, `findBy*`, `findAllBy*`) counts as an assertion), `discarded-test-result` (standalone `expect()` without a matcher, or an unawaited `expect().resolves`/`rejects`, `expect.poll()`, `expect.element()`, or `assert.rejects()`/`doesNotReject()` call), `no-production-reach` (a test file whose transitive runtime imports reach zero production modules), `mock-call-mirror` (only call assertions on a spy or a mocked collaborator; a function double that the test file makes, with `vi.fn()`, `jest.fn()` or a same-file factory, and hands to the code under test is an output of that code, so a call assertion on it does not count), `real-timer-wait` (awaits real time without fake timers), `wall-clock-perf` (asserts elapsed wall-clock time), `duplicate-table-case` (a `.each` table repeats an earlier row), or opt-in `unguarded-assertion-loop` (assertions run only inside a loop without a non-empty guard). Defaults to `warn`. When the project does not set or select the rule, only `empty-test-body`, `discarded-test-result` and `duplicate-table-case` run. Set the rule in `rules` to run every category except `unguarded-assertion-loop`. Configure `lowSignalTests.categories` to select categories, and `lowSignalTests.keep` to exempt test files whose static import reach includes a matching source file. Production mode skips test files and reports no findings.",
        docs_path: "rules/low-signal-test",
    },
    RuleDef {
        id: "fallow/missing-unique-constraint",
        category: "Architecture",
        name: "Missing Unique Constraints",
        short: "Create checks for an existing row, but no unique constraint covers the checked fields",
        full: "A Prisma or Drizzle create that runs only when a read of the same table finds no row, while no primary key and no unique constraint covers the compared fields. Two requests at the same time can both find no row, and both create it. The rule reads `.prisma` files, Drizzle tables, and the unique indexes in SQL migrations. A partial unique index covers its columns. A constraint with a field that the read compares with `null` does not cover the check, because a database permits several rows with `NULL`. The rule reports nothing for a function that takes a lock or uses a serializable transaction, for an insert with `onConflict*`, for a create in a loop after a read outside the loop, for a read with `orderBy`, and for test files and seed files. Defaults to `warn`.",
        docs_path: "rules/missing-unique-constraint",
    },
    RuleDef {
        id: "fallow/unused-namespace-member",
        category: "Dead code",
        name: "Unused Namespace Members",
        short: "Namespace member is never referenced",
        full: "Exported members inside an exported TypeScript namespace that nothing references. Nested members use dotted names (`Inner.x`). Using the namespace as a whole value (passing it as an argument, aliasing it, or spreading it) marks all of its members as used. Declaration files, `declare global`, module augmentations, and entry-point public APIs are skipped. Defaults to `warn`.",
        docs_path: "rules/unused-namespace-member",
    },
    RuleDef {
        id: "fallow/unresolved-import",
        category: "Dead code",
        name: "Unresolved Imports",
        short: "Import could not be resolved",
        full: "Import specifiers that cannot be resolved to a file on disk. Common causes include deleted files, path typos, missing `tsconfig` path aliases, and uninstalled packages.",
        docs_path: "rules/unresolved-import",
    },
    RuleDef {
        id: "fallow/unlisted-dependency",
        category: "Dependencies",
        name: "Unlisted Dependencies",
        short: "Dependency used but not in package.json",
        full: "Packages imported without a matching declaration in `package.json`. This includes workspace packages imported from the repository root: npm workspace links make a package resolvable without declaring it as a dependency. Package self-references are allowed. Private packages and tooling may rely on ancestor declarations, while publishable runtime code must declare its own dependencies.",
        docs_path: "rules/unlisted-dependency",
    },
    RuleDef {
        id: "fallow/unlisted-binary",
        category: "Dependencies",
        name: "Unlisted Binaries",
        short: "Binary used but provided by no installed package",
        full: "Binaries invoked with a literal command name in `package.json` scripts or process calls (`spawn`, `execSync`, `execa`, zx or execa `$` templates, `Bun.spawn`) that no installed or declared package provides. A binary counts as provided if it exists in `node_modules/.bin`, is declared in `bin` by a dependency or workspace package, or maps to a declared dependency. Shell builtins, commands fetched via `npx` or `pnpm dlx`, and common operating-system tools are skipped. Requires installed dependencies and reports nothing without a root `node_modules` directory. Defaults to `warn`.",
        docs_path: "rules/unlisted-binary",
    },
    RuleDef {
        id: "fallow/duplicate-export",
        category: "Dead code",
        name: "Duplicate Exports",
        short: "Export name appears in multiple modules",
        full: "The same export name is defined in multiple modules, making it easy to import from the wrong file. Consider renaming or consolidating the duplicates. A name that a framework reads, such as `GET` in a Next.js route file, is not reported, also when the route file forwards it from another module.",
        docs_path: "rules/duplicate-export",
    },
    RuleDef {
        id: "fallow/duplicate-export-alias",
        category: "Dead code",
        name: "Duplicate Export Aliases",
        short: "One module exports one binding under two or more names",
        full: "A module exports the same binding under two or more names, such as `export const layer = make(); export default layer;` or `export { a, a as b }`. Callers can then import the same value under multiple names. fallow groups a file's exports by binding (either a local binding or a named re-export's source and imported name). Value and type-only exports are grouped separately, with plain specifiers for type-only declarations joining the type group. Separate bindings that share an initializer are not reported. `export *`, CommonJS files (`export =`, `module.exports`), component files, and unreachable files are skipped. `ignoreExports` exempts an entire file with `*` or a binding if any of its names is listed. A binding is also skipped when a framework reads each of its names, such as `GET` and `POST` in a Next.js route file. Defaults to `warn`. Unlike `duplicate-export`, which flags the same export name across different files, this rule flags aliases of one binding in the same file.",
        docs_path: "rules/duplicate-export-alias",
    },
    RuleDef {
        id: "fallow/circular-dependency",
        category: "Architecture",
        name: "Circular Dependencies",
        short: "Circular dependency chain detected",
        full: "A cycle in the module import graph. Circular dependencies cause partial module loads in CommonJS and initialization-order bugs in ESM. Break cycles by extracting shared code.",
        docs_path: "rules/circular-dependency",
    },
    RuleDef {
        id: "fallow/re-export-cycle",
        category: "Architecture",
        name: "Re-Export Cycles",
        short: "Two or more barrel files re-export from each other in a loop",
        full: "A barrel file re-exports from another barrel file that loops back to the first. Imports from any file in the cycle can silently resolve to `undefined` because the re-export chain never terminates. Remove any `export * from` or `export { ... } from` statement that points back into the cycle to break the loop. A single barrel file re-exporting from itself (often left behind after a rename) is reported under the same rule with kind `self-loop`.",
        docs_path: "rules/re-export-cycle",
    },
    RuleDef {
        id: "fallow/package-cycle",
        category: "Architecture",
        name: "Package Cycles",
        short: "Two or more workspace packages import each other in a loop",
        full: "Workspace packages whose resolved imports form a cycle. Because fallow builds this graph at the package level, a package cycle can exist even without any file-level circular dependency. Imports from test, spec, story, fixture, and tooling config files are excluded since they are outside the package build. Packages in a cycle cannot be built in topological order. Each hop includes a sample import and a `type_only` flag (type-only hops still affect declaration builds). Break one hop, for example by moving shared code into a third workspace package that both packages import.",
        docs_path: "rules/package-cycle",
    },
    RuleDef {
        id: "fallow/boundary-violation",
        category: "Architecture",
        name: "Boundary Violations",
        short: "Import crosses a configured architecture boundary",
        full: "A module imports from a zone disallowed by configured boundary rules. Boundary rules enforce layered architectures, feature slices, and package ownership.",
        docs_path: "rules/boundary-violation",
    },
    RuleDef {
        id: "fallow/boundary-coverage",
        category: "Architecture",
        name: "Boundary Coverage",
        short: "Source file matches no configured architecture boundary zone",
        full: "An analyzed source file (including unreachable files) does not match any configured boundary zone while `boundaries.coverage.requireAllFiles` is enabled. Add the file to a zone pattern, move it into an existing zone, or allowlist generated and intentionally unzoned paths with `boundaries.coverage.allowUnmatched`.",
        docs_path: "rules/boundary-coverage",
    },
    RuleDef {
        id: "fallow/boundary-call-violation",
        category: "Architecture",
        name: "Boundary Call Violation",
        short: "Zoned file calls a callee its zone forbids",
        full: "A file inside a boundary zone calls or constructs a target matching one of the zone's `boundaries.calls.forbidden` patterns. This syntactic check matches both the written callee path and the import-resolved canonical path on call and `new` expressions, and applies only to files matched by a zone. Move the call behind an allowed abstraction, or update the zone's forbidden patterns.",
        docs_path: "rules/boundary-call-violation",
    },
    RuleDef {
        id: "fallow/policy-violation",
        category: "Policy",
        name: "Policy Violation",
        short: "Usage violates a configured rule-pack or bannedDependencies policy",
        full: "A call, import, export, catalogue-derived effect, proof producer, or banned dependency violates a configured rule pack (`rulePacks`) or top-level `bannedDependencies`. Banned dependencies check root and workspace `package.json` manifests (including `npm:` aliases) and source imports, re-exports, `require()`, literal `import()`, and `require.resolve()` calls, defaulting to `error` severity. Rule-pack call rules match call and `new` expressions against both written and import-resolved canonical callees, effect rules match calls only, and import rules match the raw specifier. Follow the rule's message, replace or remove the banned dependency, scope the rule with `files`, `exclude`, `workspaces`, `allowWorkspaces`, `zones`, or `sections`, or adjust its severity.",
        docs_path: "rules/policy-violation",
    },
    RuleDef {
        id: "fallow/stale-suppression",
        category: "Suppressions",
        name: "Stale Suppressions",
        short: "Suppression comment or tag no longer matches any finding",
        full: "A `fallow-ignore-next-line`, `fallow-ignore-file`, or `@expected-unused` suppression that does not match any active finding. The underlying problem was resolved, leaving an unused comment behind. Remove it.",
        docs_path: "rules/stale-suppression",
    },
    RuleDef {
        id: "fallow/missing-suppression-reason",
        category: "Suppressions",
        name: "Missing Suppression Reason",
        short: "Suppression comment omits a required reason",
        full: "A `fallow-ignore-next-line` or `fallow-ignore-file` suppression omits the reason required by `requireSuppressionReason`. Add a short explanation after the suppression token, or remove the suppression if it is unnecessary.",
        docs_path: "rules/missing-suppression-reason",
    },
    RuleDef {
        id: "fallow/unused-catalog-entry",
        category: "Dependencies",
        name: "Unused catalog entry",
        short: "Catalog entry not referenced by any workspace package",
        full: "An entry in a package manager catalog (`pnpm-workspace.yaml` `catalog:` or `catalogs:`, or Bun root `package.json` `workspaces.catalog` or `workspaces.catalogs`) that no workspace `package.json` dependency or active pnpm override references via the `catalog:` protocol. Active pnpm override sources depend on `packageManager`: `pnpm-workspace.yaml` `overrides` (skipped for pnpm before 10.5.1, or pnpm 10 and earlier when the root `package.json` declares non-empty `pnpm.overrides` or `resolutions`), root `package.json` `pnpm.overrides` (skipped for pnpm 11 and later), and root `package.json` `resolutions` (read only for pnpm 10 and earlier). Delete unused entries once every workspace stops referencing them. See also `fallow/unresolved-catalog-reference`, which reports `catalog:` references missing from the catalog.",
        docs_path: "rules/unused-catalog-entry",
    },
    RuleDef {
        id: "fallow/empty-catalog-group",
        category: "Dependencies",
        name: "Empty catalog group",
        short: "Named catalog group has no entries",
        full: "A named group under `catalogs:` in `pnpm-workspace.yaml` or Bun root `package.json` contains no package entries. Empty named groups are usually left behind after removing the last entry. The default `catalog` map is skipped because some projects keep it as a placeholder.",
        docs_path: "rules/empty-catalog-group",
    },
    RuleDef {
        id: "fallow/unresolved-catalog-reference",
        category: "Dependencies",
        name: "Unresolved catalog reference",
        short: "package.json references a catalog that does not declare the package",
        full: "A workspace `package.json` declares a dependency with the `catalog:` or `catalog:<name>` protocol, but that catalog has no entry for the package, causing installs to fail. Add the package to the named catalog, point the reference to a catalog that declares it, or replace it with an explicit version. fallow scans `dependencies`, `devDependencies`, `peerDependencies`, and `optionalDependencies` in every workspace `package.json`, along with active pnpm override sources: `pnpm-workspace.yaml` `overrides` (skipped for pnpm before 10.5.1, or pnpm 10 and earlier when the root `package.json` declares non-empty `pnpm.overrides` or `resolutions`), root `package.json` `pnpm.overrides` (skipped for pnpm 11 and later), and root `package.json` `resolutions` (read only for pnpm 10 and earlier). It reads `pnpm-workspace.yaml` catalogs when present, otherwise Bun root `package.json` catalogs. See also `fallow/unused-catalog-entry`.",
        docs_path: "rules/unresolved-catalog-reference",
    },
    RuleDef {
        id: "fallow/unused-dependency-override",
        category: "Dependencies",
        name: "Unused dependency override",
        short: "Package-manager override target is not declared or resolved",
        full: "A package-manager override whose target package is neither declared by any workspace package nor present in the active readable lockfile (`pnpm-lock.yaml`, `package-lock.json`, `npm-shrinkwrap.json`, or `bun.lock`). Supported sources are `pnpm-workspace.yaml` `overrides` (skipped for pnpm before 10.5.1, or pnpm 10 and earlier when the root `package.json` declares non-empty `pnpm.overrides` or `resolutions`), `package.json#pnpm.overrides` (skipped for pnpm 11 and later), npm or Bun top-level `package.json#overrides`, and Bun `package.json#resolutions`. Without a readable lockfile, pnpm and npm projects fall back to workspace manifests and attach a `hint` so you can review transitive security pins before removing them; Bun projects with only binary `bun.lockb` report a workspace diagnostic and emit no unused-override finding until a text `bun.lock` exists. Delete the override, refresh a stale lockfile, or add the entry to `ignoreDependencyOverrides` if you keep it intentionally. See also `fallow/misconfigured-dependency-override`.",
        docs_path: "rules/unused-dependency-override",
    },
    RuleDef {
        id: "fallow/misconfigured-dependency-override",
        category: "Dependencies",
        name: "Misconfigured dependency override",
        short: "Package-manager override has an unparsable key or value",
        full: "A package-manager override whose key or value does not match its package manager's override grammar. Supported sources are `pnpm-workspace.yaml#overrides` (skipped for pnpm before 10.5.1, or pnpm 10 and earlier when the root `package.json` declares non-empty `pnpm.overrides` or `resolutions`), `package.json#pnpm.overrides` (skipped for pnpm 11 and later), npm or Bun top-level `package.json#overrides`, and Bun `package.json#resolutions`. Common mistakes include an empty key or value, a malformed version selector (`@types/react@<<18`), or an unbalanced parent matcher (`react>`). The package manager may reject or ignore the entry. Fix the key or value to match the package manager's syntax, or delete the entry. See also `fallow/unused-dependency-override`.",
        docs_path: "rules/misconfigured-dependency-override",
    },
    RuleDef {
        id: "fallow/invalid-client-export",
        category: "Policy",
        name: "Invalid client export",
        short: "\"use client\" file exports a server-only / route-config name",
        full: "A file with the `\"use client\"` directive also exports a Next.js server-only or route-segment config name (such as `metadata`, `generateMetadata`, `revalidate`, `generateStaticParams`, or an HTTP method like `GET` or `POST`). Next.js rejects this at build time. Move the server-only export to a server component, `route.ts`, or separate module without `\"use client\"`, or remove the directive if the file does not need to be a client boundary. Runs only when the project depends on `next`.",
        docs_path: "rules/invalid-client-export",
    },
    RuleDef {
        id: "fallow/mixed-client-server-barrel",
        category: "Policy",
        name: "Mixed client/server barrel",
        short: "Barrel re-exports both a \"use client\" module and a server-only module",
        full: "A barrel file re-exports from both a `\"use client\"` module and a server-only module (a module with `\"use server\"`, an import of `server-only`, or a server-only Next.js API such as `next/headers`). Importing one export from a mixed barrel pulls the other side across the React Server Components boundary. Type-only re-exports are ignored, and re-exporting a client module alongside a plain utility with no directive is allowed. Split the barrel file so client and server-only modules are re-exported separately. Runs only when the project depends on a React Server Components bundler: `next`, `waku`, `@lazarv/react-server`, `react-server-dom-webpack`, `react-server-dom-vite`, `react-server-dom-parcel`, or `@vitejs/plugin-rsc`.",
        docs_path: "rules/mixed-client-server-barrel",
    },
    RuleDef {
        id: "fallow/misplaced-directive",
        category: "Policy",
        name: "Misplaced directive",
        short: "\"use client\" / \"use server\" directive is not in the leading position and is ignored",
        full: "A `\"use client\"` or `\"use server\"` directive appears after another statement such as an `import` or `const`. React Server Components bundlers recognize these directives only at the top of the file before any other statement; placed later, the string is parsed as a no-op expression and ignored, leaving the file treated as a server module. Move the directive to the top of the file, above every import. Runs only when the project depends on a React Server Components bundler: `next`, `waku`, `@lazarv/react-server`, `react-server-dom-webpack`, `react-server-dom-vite`, `react-server-dom-parcel`, or `@vitejs/plugin-rsc`.",
        docs_path: "rules/misplaced-directive",
    },
    RuleDef {
        id: "fallow/unprovided-inject",
        category: "Dead code",
        name: "Unprovided injects",
        short: "inject() / getContext() reads a key that no provide() / setContext() supplies",
        full: "A Vue `inject(KEY)` or Svelte `getContext(KEY)` call reads an imported or module-local symbol key that no matching `provide(KEY)` or `setContext(KEY)` supplies anywhere in the project. The read resolves to `undefined` at render time. Add a matching provider or remove the unused inject. Defaults to `warn` because a provider may be registered outside the analyzed project (for example in a plugin or host app). String-literal keys and keys imported from external packages are skipped.",
        docs_path: "rules/unprovided-inject",
    },
    RuleDef {
        id: "fallow/write-outside-transaction",
        category: "Policy",
        name: "Writes outside a transaction",
        short: "A database write in a transaction callback uses the outer client",
        full: "A direct Prisma or Drizzle write in the callback of an interactive transaction uses the client that opened the transaction, not the transaction client. The write normally runs on another connection. It stays in the database when the transaction rolls back, and it can wait for a lock or for a free connection. Defaults to `warn`. Set the rule to `off`, for the project or in an override, when the project carries the transaction through `AsyncLocalStorage`: the outer client is then in the transaction. The rule skips a callback without a parameter, so it does not report a callback that forgets the transaction client completely. It also does not report reads, `db.execute(...)`, writes in nested functions such as `items.map(...)`, writes in functions that the callback calls, synchronous Drizzle callbacks, test files, or writes in a `catch` clause or before a `throw`. No finding is not proof that all writes are in the transaction. A Drizzle instance on one `pg` `Client` shares its connection with the transaction. Use the transaction client there too.",
        docs_path: "rules/write-outside-transaction",
    },
    RuleDef {
        id: "fallow/unrendered-component",
        category: "Dead code",
        name: "Unrendered components",
        short: "A component is reachable through a barrel but rendered nowhere",
        full: "A component is reachable in the module graph (typically via a barrel file re-export) but rendered nowhere in the project. Covers Vue, Svelte, and Astro single-file components, Angular components with an element selector, and Lit elements. For single-file components, fallow checks for `<Tag>` usage, `:is` or `this=` bindings, `components` or `app.component` registration, `h()` or auto-import calls, and script value reads. The component escapes `unused-file` and `unused-export` because the barrel file re-exports it, yet nothing renders it. Render the component or delete both the component and its re-export. Defaults to `warn` because dynamic rendering (such as `<component :is>` with a non-literal value) cannot be resolved statically. Entry-point components (route pages, layouts, `App.vue`) and components re-exported from a non-private package entry point are skipped.",
        docs_path: "rules/unrendered-component",
    },
    RuleDef {
        id: "fallow/absent-component-prop",
        category: "Dead code",
        name: "Absent optional component props",
        short: "Known reachable callers omit an optional prop consumed inside its component",
        full: "An optional component prop is read inside the component, yet none of its inspected reachable callers ever pass it. Each finding includes the declaration, framework, whether a default exists, and caller locations. Supports React, Preact, Solid, Qwik, Vue, Svelte, Astro, Angular, Lit, and Ember. Components with unknown prop spreads, dynamic or escaped references, ambiguous bindings, incomplete signatures, or public API exports are skipped. Opt-in: enable `absent-component-prop` explicitly (defaults to `off`). Review defaults and API intent manually, since static analysis cannot prove runtime unreachability.",
        docs_path: "rules/absent-component-prop",
    },
    RuleDef {
        id: "fallow/absent-component-slot",
        category: "Dead code",
        name: "Absent component slots",
        short: "Known reachable callers never fill a named slot of a Vue component",
        full: "Set `absent-component-slot` to `warn` or `error` to enable this rule. The default is `off`. A Vue single-file component has a `<slot name=\"...\">` tag, but none of its inspected reachable callers fills that slot. Each finding lists every tag of the slot, whether it has fallback content, and the callers. Fallow reads `#name`, `v-slot:name` and the Vue 2 `slot` attribute. It skips the default slot and slots with a bound name. It also skips a component that is public API or an entry point, that code uses outside a template, or that passes on all of its slots. A caller with a dynamic slot name or a JSX caller makes the component ineligible. A dynamic `<component :is>` makes each component ineligible that its file imports, or that Nuxt registers by name. One Pug or external template, or one file with a parse error in reachable code, makes every Vue component ineligible. So does a dependency that compiles Markdown to Vue, such as `vitepress` or `@nuxt/content`. No findings can therefore mean that fallow could not see every caller. A caller in a test does not count.",
        docs_path: "rules/absent-component-slot",
    },
    RuleDef {
        id: "fallow/absent-component-listener",
        category: "Dead code",
        name: "Absent component listeners",
        short: "Known reachable callers never listen to an event that a Vue component emits",
        full: "Set `absent-component-listener` to `warn` or `error` to enable this rule. The default is `off`. A Vue single-file component declares an event and emits it, but none of its inspected reachable callers listens to it. An event that the component declares and never emits is a finding of `unused-component-emit`, so no event gives both findings. An event without a declaration gives no finding. Fallow reads `@event`, `v-on:event`, `v-model`, `v-model:name`, `:name.sync`, `onEvent` props and Vue 2 `$on` calls. It compares names without case and hyphens. It skips a component that is public API or an entry point, that code uses outside a template, or that computes an event name. A caller with `v-on=\"object\"`, an unknown `v-bind=\"object\"`, a dynamic event name or JSX makes the component ineligible. So does a caller that is the root element of its own component, because Vue passes unknown listeners to it. So does a caller that is the direct slot content of a library component, or of a component that reads or forwards its slots, because such a component can add listeners. A dynamic `<component :is>` makes each component ineligible that its file imports, or that Nuxt registers by name. One Pug or external template, or one file with a parse error in reachable code, makes every Vue component ineligible. So does a `$on` call with a computed event name, and a dependency that compiles Markdown to Vue, such as `vitepress` or `@nuxt/content`. No findings can therefore mean that fallow could not see every caller. A listener in a test does not count.",
        docs_path: "rules/absent-component-listener",
    },
    RuleDef {
        id: "fallow/unused-return-key",
        category: "Dead code",
        name: "Unused return keys",
        short: "Callers read other keys of a returned object but never read this key",
        full: "Set `unused-return-key` to `warn` or `error` to enable this rule. The default is `off`. Fallow checks a module-level function with no declared return type and one object literal as its only return value. Fallow must see every caller, as for `constant-parameter`. When `dynamicallyLoaded` matches at least one analyzed JS, TS, or component module, fallow assumes a computed `import()` or `require()` reaches only those matched files. One call is sufficient. Each caller must read a property by name or destructure the result without a rest element. Fallow follows these reads through `await`, a `const` binding, and a spread into a new object literal that a `const` holds or a module-level function returns. A later property of the new object replaces the key of the result with the same name. A method that reads a key through `this` keeps that key. Fallow skips the function if its returned literal contains a spread or a computed key. It also skips the function if code passes the result elsewhere, changes it, or reads a dynamic key.",
        docs_path: "rules/unused-return-key",
    },
    RuleDef {
        id: "fallow/unused-argument-key",
        category: "Dead code",
        name: "Unused argument keys",
        short: "Callers set this key in an object argument but the function never reads it",
        full: "Set `unused-argument-key` to `warn` or `error` to enable this rule. The default is `off`. Fallow checks each object parameter of a module-level function. It must see every caller, as for `constant-parameter`. When `dynamicallyLoaded` matches at least one analyzed JS, TS, or component module, fallow assumes a computed `import()` or `require()` reaches only those matched files. One call is sufficient. The function must read another key of the parameter by name, or destructure the parameter with static keys and no rest element. Each call must pass an object literal with static keys, or omit the argument. At least one call outside a test file must pass the key. Fallow skips the parameter if the function uses the object in another way: a write, a computed key, a method call on the object, or the object passed on, returned or copied. It also skips the parameter if other code can name its type: an imported, exported, generic or extended type, a type with a second reference, or a JSDoc type. It skips a function whose own type comes from an annotation, `as` or `satisfies`. The finding points to the property in the parameter type, or to the parameter when it has no type. It lists the calls that pass the key.",
        docs_path: "rules/unused-argument-key",
    },
    RuleDef {
        id: "fallow/constant-parameter",
        category: "Dead code",
        name: "Constant parameters",
        short: "Each visible call passes a function parameter in the same way",
        full: "A parameter of a module-scope function receives the same literal at every visible call (`identical-argument`), an optional parameter is never passed (`never-passed`), or a defaulted identifier parameter receives a defined literal or object literal at every visible call (`unused-default`; with `--type-aware`, also non-literal arguments whose type excludes `undefined`). Each finding reports the constant value when applicable, call count, call sites, and how many conditions test that parameter (highlighting branches that cannot run). Opt-in: enable `constant-parameter` explicitly (defaults to `off`). Reported only when every caller is statically visible and at least two calls exist. Skipped for public API and entry-point exports, plugin-referenced exports, dynamic imports, computed `import()` or `require()` loads (scoped to `dynamicallyLoaded` files when those globs match at least one analyzed JS, TS, or component module), CommonJS, escaped namespaces, functions passed as values or invoked via `call`, `apply`, or `bind`, template hosts, direct `eval`, classic scripts, framework auto-imports, open contracts (`arguments`, overloads, reassigned bindings, decorators, generators), and modules with parse errors that could import the function. Recursive self-calls forwarding an optional parameter prevent `never-passed`. For object-pattern parameters, fallow checks each option key independently (never set, or always set to the same literal). For a named parameter such as `options`, fallow reports a key that the function reads as `options.tint` and no call sets (`never-passed`). It skips the keys when the function uses the object in another way: a write, a computed key, a method call on the object, or the object passed on, returned or copied. Reassigned parameters, rest parameters, array patterns, and the option keys of a parameter with a default other than `{}` are skipped. Default mode includes test callers; `--production` counts only production callers. Review manually, because static analysis cannot rule out external callers.",
        docs_path: "rules/constant-parameter",
    },
    RuleDef {
        id: "fallow/unused-component-prop",
        category: "Dead code",
        name: "Unused component props",
        short: "A Vue, Svelte, or React component prop is referenced nowhere in its own component",
        full: "A declared component prop that is never read inside its component. The rule checks a Vue `<script setup>` `defineProps` prop, a Svelte 5 `$props()` prop, and a React or Preact prop. For React, it checks the props that the first parameter destructures. It also checks the members of a same-file props type, and reports a member that no component of the type destructures or reads. Framework type checkers validate caller-side prop types but do not catch unread props inside the component. The rule skips a prop that the component can forward or read dynamically. In Vue, these cases are `$attrs` fallthrough, whole-object props access, `defineExpose`, `defineModel`, and imported prop-type aliases. In Svelte, they are rest, computed, nested, and whole-object `$props()` patterns. In React, they are rest spreads (`{...rest}`), computed keys, spread-forwarded props, props passed as an object to a hook, and a `memo` comparator. The rule skips an imported, exported, generic or extended React props type. It also skips a props type or component that the file uses in another way. It skips an exported public-API component, and each props type that such a component shares with a local component. The rule never reports `key`, `ref`, or a `_props` parameter without a reference. It also skips a member that only selects an arm of a union. For example, `onExport?: never` forbids the prop, and `paged?: false` accepts only `false` or `undefined`. The default severity is `warn`. Remove the prop or suppress the finding.",
        docs_path: "rules/unused-component-prop",
    },
    RuleDef {
        id: "fallow/unused-component-emit",
        category: "Dead code",
        name: "Unused component emits",
        short: "A Vue <script setup> defineEmits event is emitted nowhere in its own component",
        full: "A Vue `<script setup>` `defineEmits` event that is never emitted inside the component (no matching `emit('<name>')` call in the script, and no `emit` or `$emit` call in the template). `vue-tsc` and Volar validate caller-side listeners but do not flag events the component never fires. The `defineEmits` call can have no binding, and its type can be an alias or an interface of the same script block. Skips components that pass the emit function to other code, emit a computed event name, call `defineModel` or `getCurrentInstance`, or use an imported, generic, or composed emit type. Defaults to `warn`; remove the event or suppress the finding.",
        docs_path: "rules/unused-component-emit",
    },
    RuleDef {
        id: "fallow/unused-component-input",
        category: "Dead code",
        name: "Unused component inputs",
        short: "An Angular @Input() / signal input() / model() input is read nowhere in its own component",
        full: "An Angular `@Input()`, signal `input()`, or `model()` declaration that is never read in the component's template (inline or external) or class body. Neither the Angular compiler nor `@angular-eslint` flags unread inputs. Detection errs on the side of caution: any template reference, class-body member access, or bare identifier read with that name counts as used, and components with an unresolved `extends` clause are skipped because a base class may read the input. `model()` declarations are checked only as inputs. Defaults to `warn`; remove the input or suppress the finding. Runs only when the project depends on `@angular/core`.",
        docs_path: "rules/unused-component-input",
    },
    RuleDef {
        id: "fallow/unused-component-output",
        category: "Dead code",
        name: "Unused component outputs",
        short: "An Angular @Output() / signal output() output is emitted nowhere in its own component",
        full: "An Angular `@Output()` or signal `output()` declaration that is never emitted inside the component (no `this.<output>.emit(...)` call). Neither the Angular compiler nor `@angular-eslint` flags unemitted outputs. Any `this.<output>.emit` call or value read of `this.<output>` that could forward the emitter counts as used, and components with an unresolved `extends` clause are skipped. Implicit outputs from `model()` are never flagged. Defaults to `warn`; remove the output or suppress the finding. Runs only when the project depends on `@angular/core`.",
        docs_path: "rules/unused-component-output",
    },
    RuleDef {
        id: "fallow/unused-svelte-event",
        category: "Dead code",
        name: "Unused Svelte events",
        short: "A Svelte component dispatches a createEventDispatcher event whose name is listened to nowhere in the project",
        full: "A Svelte component dispatches a custom event via `createEventDispatcher` (for example `dispatch('save')`) that no component in the project listens for. Single-file tools like `eslint-plugin-svelte` and `svelte-check` cannot detect missing listeners across files. fallow collects every `on:<name>` binding on component tags across the project (including bare event forwarding) and flags dispatched event names with no listener. Components that call `dispatch` with a non-literal event name or pass `dispatch` as a value are skipped. Lowercase DOM element events like `on:click` are ignored, and any listener matching the name on any component marks it as used. Defaults to `warn`; remove the unused event or add a listener. Runs only when the project depends on `svelte`.",
        docs_path: "rules/unused-svelte-event",
    },
    RuleDef {
        id: "fallow/unused-effect-layer",
        category: "Dead code",
        name: "Unused Effect layers",
        short: "An Effect layer is composed only into layers that nothing uses",
        full: "An Effect `Layer` definition (a module-scope `const` or class static property such as `static layer = Layer.effect(this, make)`) referenced only inside other unused layer definitions, never reaching `Effect.provide`, `ManagedRuntime.make`, `Layer.launch`, or any other runtime call. fallow builds a dependency graph from `Layer.*` initializers and `.pipe(Layer.*)` chains, treating any value reference outside a layer definition (including functions and tests) as a root. Layers with zero references are handled by `unused-export` or `unused-class-member`; this rule catches the remaining unused layers in a dead composition and lists the unused layers that reference them. Defaults to `warn`. Runs only when the project depends on `effect`.",
        docs_path: "rules/unused-effect-layer",
    },
    RuleDef {
        id: "fallow/unused-tagged-error",
        category: "Dead code",
        name: "Unused tagged errors",
        short: "An Effect tagged error class is referenced only as a type or a catchTag string, and no code constructs or fails with it",
        full: "A class extending `Data.TaggedError(\"X\")` or `Schema.TaggedError<Self>()(\"X\", ...)` that appears in type positions or `catchTag(\"X\")` handlers but is never used as a runtime value. Any value reference counts as producing the error, including `new X()`, `X.make`, `Schema.Union(X)`, API or RPC error declarations, or passing the class to a function. Classes with zero references are reported by `unused-export` instead. Each finding lists the matching `catchTag` handlers. Defaults to `warn`. Runs only when the project depends on `effect`.",
        docs_path: "rules/unused-tagged-error",
    },
    RuleDef {
        id: "fallow/unproduced-catch-tag",
        category: "Dead code",
        name: "Unproduced catch tags",
        short: "A catchTag handler names a project error tag that no code produces",
        full: "A `catchTag(\"X\", ...)` or `catchTags({ X: ... })` handler whose matching project error classes are never constructed or failed with, and where no `_tag: \"X\"` object literal or tagged constructor produces that tag. Tags not declared by any project class are skipped because they may come from dependencies, and built-in Effect tags such as `TimeoutException` are ignored. Reported only when `unused-tagged-error` does not already report the class (because that rule is off or suppressed). Defaults to `warn`. Runs only when the project depends on `effect`.",
        docs_path: "rules/unproduced-catch-tag",
    },
    RuleDef {
        id: "fallow/unused-server-action",
        category: "Dead code",
        name: "Unused server actions",
        short: "A Next.js Server Action exported from a \"use server\" file is referenced by no code in the project",
        full: "A Next.js Server Action exported from a `\"use server\"` file that no code in the project references via an import call, `action={fn}` prop, or `<form action={fn}>`. Next.js still registers a generated action ID for exported server actions, so an unused action remains a reachable HTTP endpoint even when nothing in the app calls it. Single-file linters like `eslint-plugin-next` cannot detect cross-file usage. Defaults to `warn`; connect the action to a caller or delete it. Runs only when the project depends on `next`.",
        docs_path: "rules/unused-server-action",
    },
    RuleDef {
        id: "fallow/unused-load-data-key",
        category: "Dead code",
        name: "Unused load data keys",
        short: "A SvelteKit load() or React Router / Remix loader return-object key is read by no consumer",
        full: "A key returned by a SvelteKit route `load()` (`+page.ts`, `+page.server.ts`, and `.js` variants) or a React Router or Remix route `loader` or `clientLoader` that no component reads. Unused keys still execute server fetches or database queries on every request even though nothing renders them. For SvelteKit, fallow tracks `data.<key>` in the sibling `+page.svelte` and `page.data.<key>` (`$app/state`) or `$page.data.<key>` (`$app/stores`) project-wide. For React Router and Remix, it tracks `useLoaderData()` and `loaderData.<key>` reads in the route module. Skips spreads, non-literal, multi-return, computed-key, or wrapped return values; routes forwarding the whole `data` object; `+page.server.ts` files whose universal `+page.ts` sibling forwards `data`; resource routes without a default export component; `Response.json(...)` returns; and all SvelteKit routes if `page.data` or `$page.data` is used as a whole object anywhere. Defaults to `warn` with no auto-fix (fetches can have side effects); remove the key or read it in a component. Runs only when the project depends on `@sveltejs/kit`, `react-router`, `react-router-dom`, `@react-router/dev`, or a `@remix-run/*` package.",
        docs_path: "rules/unused-load-data-key",
    },
    RuleDef {
        id: "fallow/prop-drilling",
        category: "Dead code",
        name: "Prop drilling",
        short: "A React/Preact prop is forwarded unchanged through 2 or more components to a distant consumer",
        full: "A React or Preact prop is forwarded unchanged through two or more components before a component actually reads it (at least one pass-through component between the source and target). Detection matches when the received identifier appears only as the root of forwarded JSX attributes (so `<Child userName={user.name}/>` counts as forwarding `user`), regardless of attribute renaming. Each finding records the source, every pass-through hop, and the final component with file, line, and name, so you can colocate the component with its data, move the value into React context, or use component composition instead. Opt-in health signal (defaults to `off`): set `prop-drilling: \"warn\"` or `\"error\"` in `rules`. Warnings never fail a gate even with strict flags. Per-file overrides match the source hop and can enable the rule locally; suppressed and baselined chains do not gate. Chains containing `{...props}` spreads, `cloneElement`, render props, children-as-function, context providers (`*.Provider`), or ambiguous hops are skipped. Runs only when the project depends on `react`, `react-dom`, `next`, or `preact`.",
        docs_path: "rules/prop-drilling",
    },
    RuleDef {
        id: "fallow/thin-wrapper",
        category: "Dead code",
        name: "Thin wrapper",
        short: "A React/Preact component whose whole body is a single spread-forwarded child render (a candidate for inlining)",
        full: "A React or Preact component whose entire body returns a single capitalized component forwarding its own props via a bare spread (`return <Child {...props}/>`), with no host wrapper, extra children, named attributes, hooks, branches, or other statements. Because it adds no behavior, it is a candidate for inlining at call sites or deleting. Opt-in (defaults to `off`): enable with `thin-wrapper: \"warn\"` in `rules`. Skips `forwardRef` and `memo` wrappers, exported components, context providers (`*.Provider`), `cloneElement` and render-prop forwards, wrappers passing any named attribute alongside the spread, self-renders, and unresolvable or member-expression children. TypeScript-only type-narrowing wrappers (`const StrictButton = (p: StrictProps) => <Button {...p}/>`) are a known limitation because fallow analyzes syntax without resolving types; suppress them inline. Runs only when the project depends on `react`, `react-dom`, `next`, or `preact`.",
        docs_path: "rules/thin-wrapper",
    },
    RuleDef {
        id: "fallow/duplicate-prop-shape",
        category: "Dead code",
        name: "Duplicate prop shape",
        short: "Three or more React/Preact components across two or more files declare an identical prop-name set (a missing shared Props type)",
        full: "Three or more React or Preact components across at least two files that declare the exact same set of prop names after excluding common DOM and passthrough props (`className`, `style`, `id`, `children`, `key`, `ref`, standard event handlers, and `data-*` or `aria-*` prefixes), with at least four remaining props. Comparison checks prop names only, not TypeScript types. Each participating component gets a finding listing the shared `shape`, `group_size`, and sibling components in `sharing_components`, pointing to a candidate shared `Props` type or base component. Opt-in (defaults to `off`): enable with `duplicate-prop-shape: \"warn\"` in `rules`. Components with rest or spread props or `forwardRef` or `memo` over an imported interface are skipped because their full prop list is not statically visible. Matching is exact: a four-prop group and a five-prop superset stay separate so each group maps cleanly to one shared type. Runs only when the project depends on `react`, `react-dom`, `next`, or `preact`.",
        docs_path: "rules/duplicate-prop-shape",
    },
    RuleDef {
        id: "fallow/route-collision",
        category: "Policy",
        name: "Route collision",
        short: "Two or more Next.js App Router route files resolve to the same URL",
        full: "Two or more Next.js App Router route files (`page` or `route` handlers) resolve to the same URL within an app root. Route groups `(name)` and parallel slots `@name` do not affect the URL, so `app/(marketing)/about/page.tsx` and `app/(shop)/about/page.tsx` both map to `/about`. Next.js fails the build when a URL maps to more than one page or route handler; fallow reports all colliding files at once instead of only the first. Checks are scoped per app root, so independent Next.js apps in a monorepo can share paths. Files under private `_folder` directories or intercepting markers `(.)`, `(..)`, and `(...)` are excluded. Move or merge the conflicting files manually. Runs only when the project depends on `next`.",
        docs_path: "rules/route-collision",
    },
    RuleDef {
        id: "fallow/dynamic-segment-name-conflict",
        category: "Policy",
        name: "Dynamic segment name conflict",
        short: "Sibling Next.js dynamic route segments use different slug names at the same position",
        full: "Two or more sibling dynamic segments at the same Next.js App Router path level use different parameter names (such as `[id]` and `[slug]`, or a catch-all `[...x]` alongside an optional catch-all `[[...x]]`). Next.js builds succeed, but both dev and production throw \"You cannot use different slug names for the same dynamic path\" on the first request. Each level allows one name for single segments and one for either a catch-all or an optional catch-all (not both). A single segment beside a catch-all (`[slug]` and `[...rest]`) is valid. Route groups are transparent and parallel slots branch independently, so only true sibling segments conflict. Rename the conflicting segments to one consistent parameter name. Runs only when the project depends on `next`.",
        docs_path: "rules/dynamic-segment-name-conflict",
    },
];

/// Look up a rule definition by its SARIF rule ID across all rule sets.
#[must_use]
pub fn rule_by_id(id: &str) -> Option<&'static RuleDef> {
    all_rules().find(|rule| rule.id == id)
}

/// Every registered rule in registry order: dead-code, health, duplication,
/// flags, security, audit and mutation. The order is the `fallow schema`
/// `rules` order and the `fallow://rules` resource order.
pub fn all_rules() -> impl Iterator<Item = &'static RuleDef> {
    CHECK_RULES
        .iter()
        .chain(HEALTH_RULES.iter())
        .chain(DUPLICATION_RULES.iter())
        .chain(FLAGS_RULES.iter())
        .chain(SECURITY_RULES.iter())
        .chain(AUDIT_RULES.iter())
        .chain(MUTATION_RULES.iter())
}

/// The command that reports the rule. Architecture rules share the
/// analysis registry with dead code and have their own CLI selectors.
#[must_use]
pub fn rule_command(rule: &RuleDef) -> &'static str {
    let owns = |rules: &[RuleDef]| rules.iter().any(|candidate| candidate.id == rule.id);
    if owns(HEALTH_RULES) {
        "health"
    } else if owns(DUPLICATION_RULES) {
        "duplication"
    } else if owns(FLAGS_RULES) {
        "flags"
    } else if owns(SECURITY_RULES) {
        "security"
    } else if owns(AUDIT_RULES) {
        "audit"
    } else if owns(MUTATION_RULES) {
        "mutation"
    } else if fallow_types::finding_meta::finding_meta_by_code(bare_rule_id(rule))
        .is_some_and(|meta| meta.architecture_flag().is_some())
    {
        "architecture"
    } else {
        "dead-code"
    }
}

/// The rule id without its `fallow/` or `fallow/` namespace prefix, which
/// is the canonical finding code (`unused-export`, `sql-injection`).
#[must_use]
pub fn bare_rule_id(rule: &RuleDef) -> &'static str {
    rule.id.split_once('/').map_or(rule.id, |(_, bare)| bare)
}

/// Build the docs URL for a rule.
#[must_use]
pub fn rule_docs_url(rule: &RuleDef) -> String {
    let docs_path = rule_result_meta(rule).map_or(rule.docs_path, |meta| meta.meta_docs_path);
    crate::rule_docs_url(docs_path)
}

fn rule_result_meta(
    rule: &RuleDef,
) -> Option<&'static fallow_types::finding_meta::FindingResultMeta> {
    let code = rule.id.strip_prefix("fallow/")?;
    fallow_types::finding_meta::finding_result_meta_by_code(code)
}

fn rule_explain_name(rule: &RuleDef) -> &'static str {
    rule_result_meta(rule).map_or(rule.name, |meta| meta.meta_name)
}

fn rule_explain_summary(rule: &RuleDef) -> &'static str {
    rule_result_meta(rule).map_or(rule.short, |meta| meta.sarif_description)
}

/// Extra educational content for the standalone `fallow explain <rule>`
/// command. Kept separate from [`RuleDef`] so SARIF and `_meta` payloads remain
/// compact while terminal users and agents can ask for worked examples on
/// demand.
pub struct RuleGuide {
    /// Worked code example illustrating the finding.
    pub example: &'static str,
    /// Step-by-step remediation guidance.
    pub how_to_fix: &'static str,
}

/// Resolve an exact report code or its namespaced SARIF ID.
#[must_use]
pub fn rule_by_token(token: &str) -> Option<&'static RuleDef> {
    all_rules().find(|rule| rule.id == token || bare_rule_id(rule) == token)
}

/// The "Why it matters" text of `rule`: what goes wrong when the finding
/// stays. A rule without a text of its own uses its full description.
#[must_use]
pub fn rule_rationale(rule: &RuleDef) -> &'static str {
    rationale::rule_rationale(rule.id).unwrap_or(rule.full)
}

/// Return worked-example and fix guidance for a rule.
#[must_use]
pub fn rule_guide(rule: &RuleDef) -> RuleGuide {
    own_rule_guide(rule.id).unwrap_or_else(fallback_rule_guide)
}

/// Whether [`rule_guide`] has a guide of its own for `rule`. When it has
/// none, it returns a generic guide that fits every rule.
#[must_use]
pub fn rule_has_guide(rule: &RuleDef) -> bool {
    own_rule_guide(rule.id).is_some()
}

fn own_rule_guide(id: &str) -> Option<RuleGuide> {
    source_dead_code_rule_guide(id)
        .or_else(|| member_rule_guide(id))
        .or_else(|| import_rule_guide(id))
        .or_else(|| architecture_rule_guide(id))
        .or_else(|| catalog_rule_guide(id))
        .or_else(|| health_runtime_rule_guide(id))
        .or_else(|| duplication_rule_guide(id))
        .or_else(|| security_rule_guide(id))
        .or_else(|| audit_rule_guide(id))
        .or_else(|| mutation_rule_guide(id))
        .or_else(|| flags_rule_guide(id))
}

fn flags_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/feature-flag" => RuleGuide {
            example: "`src/checkout.ts` checks `process.env.FEATURE_NEW_CHECKOUT === 'true'`, or calls a flag SDK method like `client.variation('new-checkout', user, false)`.",
            how_to_fix: "Check whether the flag still switches real behavior. Run `fallow flags --retirement` to list retirement candidates, then remove the flag check and the inactive branch.",
        },
        "fallow/flag-retirement-candidate" => RuleGuide {
            example: "`FEATURE_NEW_CHECKOUT` has a single read site, and `--flag-state` shows the vendor rolled it out to 100% of users.",
            how_to_fix: "Confirm with the flag owner that rollout is complete. Remove the flag check, keep the active production branch, delete the inactive branch, and clean up the flag in your vendor dashboard.",
        },
        _ => return None,
    })
}

fn audit_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/weakened-test" => RuleGuide {
            example: "A change turns `it('charges tax', ...)` into `it.skip('charges tax', ...)`, or lowers `coverage.thresholds.lines` from 90 to 70.",
            how_to_fix: "Check whether weakening the test, threshold, or guardrail is intentional. Where the file type allows comments, add `// fallow-ignore-next-line weakened-test` or `// fallow-ignore-file weakened-test`, or disable `weakened-test` in `overrides`. Rule-severity, ignore-entry, and other config-locked findings (where `actions` is empty) ignore inline comments and keep the stricter of the base and head severities. For those findings, restore the base setting or verify whether the guardrail change is intentional.",
        },
        "fallow/added-suppression" => RuleGuide {
            example: "A change adds `// @ts-expect-error` above a call instead of fixing the underlying type error.",
            how_to_fix: "Check whether the suppression is necessary. If it is, acknowledge it with `// fallow-ignore-next-line added-suppression` or disable the rule for that path in `overrides`.",
        },
        "fallow/test-only-branch" => RuleGuide {
            example: "A change adds `if (process.env.NODE_ENV === 'test') return cached;` to `src/pricing.ts`.",
            how_to_fix: "Inject test behavior through a parameter or module mock instead. If the branch is intentional, suppress it with `// fallow-ignore-next-line test-only-branch`.",
        },
        "fallow/introduced-clone-group" => RuleGuide {
            example: "A change copies the tax calculation from `cart.ts` into `invoice.ts`, creating a new clone group.",
            how_to_fix: "Extract the calculation into a shared function if both copies should change together. Set `rules.introduced-clone-group` to `error` to fail the audit on new duplication.",
        },
        "fallow/diverged-clone-sibling" => RuleGuide {
            example: "`src/a/total.ts` and `src/b/total.ts` shared the same function, and the change fixes a bug in only the first instance.",
            how_to_fix: "Inspect the unchanged instances listed in `related`. Apply the same fix there or extract a shared function. If they are meant to diverge, suppress with `// fallow-ignore-next-line diverged-clone-sibling`.",
        },
        "fallow/added-dependency" => RuleGuide {
            example: "A change adds `\"left-pad\": \"^1.3.0\"` to `dependencies`.",
            how_to_fix: "Verify that the package exists, is actively maintained, and does not duplicate an existing dependency. Approve a reviewed addition in `audit.approvedDependencies` (matching exact `package`, optional `manifest`, and optional `section`, with optional `reason` review metadata) while keeping the rule enabled for other packages. In a monorepo, set `audit.addedDependencyScope` to `repository` to report only external packages that are new to the project.",
        },
        "fallow/dropped-mapped-column" => RuleGuide {
            example: "A change removes `legacyName` from the `User` model in `schema.prisma` and adds a migration with `ALTER TABLE \"User\" DROP COLUMN \"legacyName\"`. The version that still runs during the deploy selects `legacyName` in each query of `User`, so those queries fail.",
            how_to_fix: "Stop mapping the column in an earlier release, then drop it in a later one. In Prisma, make a required column optional or give it a default, add `@ignore` to the field, and deploy. In Drizzle, make a required column nullable or give it a default, remove it from the table definition, deploy, and hold back the generated drop migration until the next release. To rename only the property in the code, keep the database name with `@map(\"old_name\")` or `text('old_name')`. To rename the column, add the new column, copy the data, switch the code, and drop the old column in a later release. If the project accepts downtime during a deploy, set `rules.dropped-mapped-column` to `off`.",
        },
        _ => return None,
    })
}

fn source_dead_code_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/unused-return-key" => RuleGuide {
            example: "`getStats()` returns `total` and `sorted`. The only caller reads `total`, so fallow reports `sorted`.",
            how_to_fix: "Check the value for side effects before you remove the key. Fallow offers no automatic fix. To keep the key, put `// fallow-ignore-next-line unused-return-key` above it.",
        },
        "fallow/unused-argument-key" => RuleGuide {
            example: "Each call of `describe` passes `name` and `source`. The function reads only `input.name`, so fallow reports `source`.",
            how_to_fix: "Check the value of the key in each call for side effects. Then remove the key from the parameter type and from each call. Fallow offers no automatic fix. To keep the key, put `// fallow-ignore-next-line unused-argument-key` above the reported line.",
        },
        "fallow/absent-component-slot" => RuleGuide {
            example: "`Notice.vue` has `<slot name=\"footer\">End</slot>`, yet every inspected reachable caller renders `<Notice />` without `#footer`.",
            how_to_fix: "When the slot has fallback content, put that content in the place of the `<slot>` tag. When it has none, remove the tag and the `$slots` checks that only serve it. To keep an intentional extension point, put `<!-- fallow-ignore-next-line absent-component-slot -->` above the tag. No automatic fix is available.",
        },
        "fallow/absent-component-listener" => RuleGuide {
            example: "`Notice.vue` calls `emit('reset')`, yet every inspected reachable caller renders `<Notice />` without `@reset`.",
            how_to_fix: "First check whether a caller must handle the event, and add the listener there. For an `update:` event, check for a missing `v-model`. If the event is obsolete, remove its declaration and each place that emits it. To keep an intentional event, put `// fallow-ignore-next-line absent-component-listener` above its declaration. No automatic fix is available.",
        },
        "fallow/unused-file" => RuleGuide {
            example: "`src/old-widget.ts` is not imported by any entry point, route, script, or config file.",
            how_to_fix: "Delete the file if nothing uses it. If a framework or tool loads it implicitly, add it to `entry`, use `supportEntry` for files loaded only by tests or tooling, or use `dynamicallyLoaded` for files loaded at runtime via computed paths.",
        },
        "fallow/unused-export" => RuleGuide {
            example: "`export const formatPrice = ...` is declared in `src/money.ts`, but no other module imports `formatPrice`.",
            how_to_fix: "Remove the export or make it file-local. If it is part of a public API, re-export it from an entry point or add a suppression comment with a reason. To treat exported Effect schemas as type contracts, enable `effect.schemaExportsAsTypes` so fallow reports them as unused types instead.",
        },
        "fallow/unused-type" => RuleGuide {
            example: "`export interface LegacyProps` is exported, but no other module imports it.",
            how_to_fix: "Remove the type export, inline it, or re-export it from an explicit API entry point if external callers rely on it. When `effect.schemaExportsAsTypes` is enabled, this rule also covers unused Effect schema exports.",
        },
        "fallow/private-type-leak" => RuleGuide {
            example: "`export function makeUser(): InternalUser` exposes `InternalUser` even though `InternalUser` is not exported.",
            how_to_fix: "Export the referenced type, update the public signature to use an exported type, or keep the function unexported.",
        },
        "fallow/deprecated-export-in-use" => RuleGuide {
            example: "`/** @deprecated Use formatMoney. */ export function formatPrice()` is still imported by `src/cart.ts` and `src/checkout.ts`.",
            how_to_fix: "Migrate each caller to the replacement named in the deprecation message, then remove the export. Run `fallow dead-code --trace <file>:<export>` to list all callers.",
        },
        "fallow/unused-dependency"
        | "fallow/unused-dev-dependency"
        | "fallow/unused-optional-dependency" => RuleGuide {
            example: "`package.json` lists `left-pad`, but no source file, script, config file, or plugin-recognized file imports it.",
            how_to_fix: "Verify no runtime tool or plugin loads the package implicitly, then remove it. If another workspace uses it, move the dependency to that workspace's `package.json`.",
        },
        "fallow/type-only-dependency" => RuleGuide {
            example: "`zod` is listed in `dependencies` but appears only in `import type` statements.",
            how_to_fix: "Move the package to `devDependencies` unless runtime code imports it as a value. An import counts only for the nearest `package.json` that installs the package. When a workspace declares the package and imports it at runtime, that import does not count for the root declaration: the finding names that workspace in `declared_and_imported_in`, and the root entry can still move to `devDependencies`.",
        },
        "fallow/test-only-dependency" => RuleGuide {
            example: "`vitest` is listed in `dependencies`, but only test files import it.",
            how_to_fix: "Move the package to `devDependencies` unless production code imports it at runtime.",
        },
        "fallow/dev-dependency-in-production" => RuleGuide {
            example: "`yaml` is in `devDependencies`, yet `src/config.ts` imports `{ parse } from 'yaml'` at runtime.",
            how_to_fix: "Move the package to `dependencies` if your deployment runs a production-only install. Leave it in `devDependencies` if the build bundles it into the output, if production code uses only `import type`, or if `dependencies`, `peerDependencies`, or `optionalDependencies` already provides it.",
        },
        _ => return None,
    })
}

fn test_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/test-only-export" => RuleGuide {
            example: "`src/price.ts` exports `legacyFormat`, which only `src/price.test.ts` imports and no production file calls.",
            how_to_fix: "For a type, derive it from the public API or move it into test code. If a value is unused production code kept around only by its tests, remove both the export and those tests. If it is a test-only seam, test the behavior through the module's public functions and make the helper internal. If the export is intentional, add `// fallow-ignore-next-line test-only-export` above it. See also `unused-export`.",
        },
        "fallow/test-only-file" => RuleGuide {
            example: "`src/legacy.ts` is not reachable from any production entry point, but `src/legacy.test.ts` still imports it.",
            how_to_fix: "If the file is dead production code kept alive only by its tests, remove both the file and those tests. If it is a shared test helper, move it into a test directory or match it in `production.ignore`. To keep the file intentionally, add `// fallow-ignore-file test-only-file` at the top.",
        },
        "fallow/unconsumed-workspace-export" => RuleGuide {
            example: "`packages/shared/package.json` is private and exports `./legacy`, which no other workspace imports.",
            how_to_fix: "Remove the unused subpath entry from `package.json#exports`, or add the package to `publicPackages` if external consumers import it.",
        },
        "fallow/unused-package-import" => RuleGuide {
            example: "`package.json` declares `#legacy` under `imports`, and no file in the package imports `#legacy`.",
            how_to_fix: "Remove the unused `#...` entry from `package.json#imports`, or update imports in the package to use it.",
        },
        "fallow/missing-package-target" => RuleGuide {
            example: "`package.json` maps `./legacy` under `exports` to `./src/missing.ts`, which does not exist on disk.",
            how_to_fix: "Update the target path in `package.json#imports` or `package.json#exports`, create the missing file, or remove the stale entry.",
        },
        "fallow/low-signal-test" => RuleGuide {
            example: "`src/price.test.ts` defines a test `applies the discount` that calls `applyDiscount(100)` with no assertion.",
            how_to_fix: "Add an assertion on the returned value or observable state, await or return async assertions, import and exercise the production module under test, replace real timer waits with fake timers, or remove duplicate `.each` rows. To keep an intentional test, add `// fallow-ignore-next-line low-signal-test` above the reported line, or add a covered module glob to `lowSignalTests.keep`.",
        },
        "fallow/missing-unique-constraint" => RuleGuide {
            example: "`src/subscribe.ts` calls `prisma.subscription.findFirst({ where: { userId, planId } })` and then `prisma.subscription.create(...)`, but the `Subscription` model has no `@@unique([userId, planId])`.",
            how_to_fix: "Remove the duplicate rows, then add `@@unique([userId, planId])` to the Prisma model or `unique().on(t.userId, t.planId)` to the Drizzle table. Handle the conflict: catch the Prisma error code `P2002`, or use `onConflictDoNothing()` in Drizzle. When the check compares a field with `null`, use a partial unique index. When another mechanism prevents the duplicate, add `// fallow-ignore-next-line missing-unique-constraint` above the create.",
        },
        _ => return None,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "flat lookup table mapping member rule IDs to guides"
)]
fn member_rule_guide(id: &str) -> Option<RuleGuide> {
    if let Some(guide) = test_rule_guide(id) {
        return Some(guide);
    }
    Some(match id {
        "fallow/unused-enum-member" => RuleGuide {
            example: "`Status.Legacy` is declared in an exported enum, but nothing reads it.",
            how_to_fix: "Verify serialized and API compatibility, then remove the member. If external data still uses that value, suppress the finding with a reason. Run the type check after the removal: code that already compares with every remaining member gets the type `never` for other values.",
        },
        "fallow/unused-class-member" => RuleGuide {
            example: "`class Parser` declares a public `parseLegacy` method that nothing in the project calls.",
            how_to_fix: "Remove the member or make it private. For reflection or framework lifecycle hooks, add it to `usedClassMembers` or suppress it with a reason.",
        },
        "fallow/unused-store-member" => RuleGuide {
            example: "`useCartStore` defines a `discountTotal` getter that no component, composable, or store ever reads.",
            how_to_fix: "Remove the unused state property, getter, or action. If accessed dynamically via a Pinia plugin, `$onAction`, or dynamic dispatch, suppress the line with `// fallow-ignore-next-line unused-store-member`.",
        },
        "fallow/unused-protected-class-member" => RuleGuide {
            example: "`class Shape` declares `protected unusedHelper()`, and neither `Shape` nor any subclass calls `this.unusedHelper()` or `super.unusedHelper()`.",
            how_to_fix: "Remove the member, or make it `private` if only the declaring class uses it. If external subclasses depend on it, suppress the line with `// fallow-ignore-next-line unused-protected-class-member`.",
        },
        "fallow/unused-frozen-object-member" => RuleGuide {
            example: "`src/palette.ts` exports `const palette = Object.freeze({ accent: \"blue\", divider: \"gray\" })`, and consumers read `palette.accent` but never `palette.divider`.",
            how_to_fix: "Verify the initializer expression has no side effects, then remove the unread key. If external or reflective code reads it, suppress the line with `// fallow-ignore-next-line unused-frozen-object-member`.",
        },
        "fallow/namespace-escape" => RuleGuide {
            example: "`src/index.ts` imports `import * as formats from \"./formats\"` and spreads `formats` into an object, preventing fallow from checking `formatDate` and `formatPrice`.",
            how_to_fix: "Access members directly (`formats.formatDate`) or switch to named imports so fallow can check the remaining exports. If you intentionally need the whole namespace object, add `// fallow-ignore-next-line namespace-escape` above the import.",
        },
        "fallow/unused-namespace-member" => RuleGuide {
            example: "`src/lib/legacy.ts` exports `namespace Legacy` with a member `unusedInner` that nothing reads as `Legacy.unusedInner`.",
            how_to_fix: "Remove the unused member, or drop its `export` keyword if only the namespace body uses it. For generated code, disable the rule for those paths in `overrides`, or suppress an intentional member with `// fallow-ignore-next-line unused-namespace-member`.",
        },
        "fallow/unprovided-inject" => RuleGuide {
            example: "A component calls `inject(ThemeKey)` in Vue or `getContext(ThemeKey)` in Svelte with an imported symbol key, but no matching `provide(ThemeKey)` or `setContext(ThemeKey)` exists in the project.",
            how_to_fix: "Add a matching `provide()` or `setContext()` for the key, or remove the unused call. If a provider is registered outside the analyzed project (such as in a plugin or host app), suppress the line with `// fallow-ignore-next-line unprovided-inject`.",
        },
        "fallow/unrendered-component" => RuleGuide {
            example: "`components/Orphan.vue` is re-exported from a barrel file (`export { default as Orphan } from './Orphan.vue'`), yet no template, registration, `h()` call, or dynamic import renders it.",
            how_to_fix: "Render the component where needed, or delete it along with the unused barrel re-export. If it is rendered dynamically (for example via `<component :is>` with a variable), suppress the line with `// fallow-ignore-next-line unrendered-component`.",
        },
        "fallow/constant-parameter" => RuleGuide {
            example: "`format(value, compact, locale?)` is called 14 times, always as `format(n, true)`. `compact` is always `true` (so its `false` branch cannot run), and `locale` is never passed.",
            how_to_fix: "Review the call sites and parameter intent. Inline the constant value and remove the parameter, or suppress it with `// fallow-ignore-next-line constant-parameter` above the parameter or function if you intentionally keep it configurable. No automatic fix is available.",
        },
        "fallow/absent-component-prop" => RuleGuide {
            example: "`Card` declares `highlight?: boolean` with a `false` default and reads it during render, yet every inspected reachable caller renders `<Card />` without `highlight`.",
            how_to_fix: "Review the callers, defaults, and API intent. Remove the prop and simplify the component manually, or keep an intentional API prop with `// fallow-ignore-next-line absent-component-prop` on the declaration line. No automatic fix is available.",
        },
        "fallow/unused-component-prop" => RuleGuide {
            example: "`Widget.vue` declares `defineProps<{ size: string }>()`, or a React component `Widget({ size })` destructures `size`, without reading `size` anywhere in the component. In `({ label }: { label: string; size: string })`, no code can read `size`.",
            how_to_fix: "Remove the unused prop or use it inside the component. If it is kept for a stable public component API, suppress the line with `// fallow-ignore-next-line unused-component-prop`.",
        },
        "fallow/unused-component-emit" => RuleGuide {
            example: "`Widget.vue` declares `defineEmits<{ close: [] }>()`, but the script never calls `emit('close')`.",
            how_to_fix: "Remove the unused emit or call it in the script. If it is kept for a stable public component API, suppress the line with `// fallow-ignore-next-line unused-component-emit`.",
        },
        "fallow/unused-component-input" => RuleGuide {
            example: "`user-card.component.ts` declares `@Input() size: string` (or `size = input<string>()`) without reading `size` in the template or class body.",
            how_to_fix: "Remove the unused input or read it in the template or class body. If it is kept for a stable public component API, suppress the line with `// fallow-ignore-next-line unused-component-input`.",
        },
        "fallow/unused-component-output" => RuleGuide {
            example: "`user-card.component.ts` declares `@Output() close = new EventEmitter<void>()` (or `close = output<void>()`) without calling `this.close.emit(...)` in the class.",
            how_to_fix: "Remove the unused output or emit it from the class. If it is kept for a stable public component API, suppress the line with `// fallow-ignore-next-line unused-component-output`.",
        },
        "fallow/unused-svelte-event" => RuleGuide {
            example: "`Child.svelte` calls `dispatch('dead')` via `createEventDispatcher()`, but no component in the project listens with `<Child on:dead>`.",
            how_to_fix: "Remove the unused event or handle it in a parent (`<Child on:dead={...}>` or forward it with `<Child on:dead>`). If it is part of a public component API, suppress the line with `// fallow-ignore-next-line unused-svelte-event`.",
        },
        "fallow/unused-effect-layer" => RuleGuide {
            example: "`services.ts` defines `const CacheLive = Cache.layer.pipe(Layer.provide(Db.layer))` and `export const OrphanLive = Layer.mergeAll(CacheLive)`, but nothing provides `OrphanLive`.",
            how_to_fix: "Remove the unused layers referencing it first and then delete this layer, or compose it into a layer that reaches a runtime. If external code composes it, suppress the line with `// fallow-ignore-next-line unused-effect-layer`.",
        },
        "fallow/unused-tagged-error" => RuleGuide {
            example: "`errors.ts` declares `class Expired extends Data.TaggedError(\"Expired\")`, signatures reference it as an error type, and a handler calls `catchTag(\"Expired\")`, yet nothing constructs `Expired` or fails with it.",
            how_to_fix: "Fail with the error where the condition occurs, or remove the class, its type references, and its `catchTag` handlers. If external callers construct or decode it, suppress the line with `// fallow-ignore-next-line unused-tagged-error`.",
        },
        "fallow/unproduced-catch-tag" => RuleGuide {
            example: "`main.ts` calls `Effect.catchTag(\"Expired\", ...)`, the only project class with tag `Expired` is never constructed, and its `unused-tagged-error` finding is suppressed.",
            how_to_fix: "Remove the dead handler or fail with the error where the condition occurs. If an external package produces the tag, suppress the line with `// fallow-ignore-next-line unproduced-catch-tag`.",
        },
        "fallow/unused-server-action" => RuleGuide {
            example: "`app/actions.ts` has `\"use server\"` and exports `submitForm`, yet nothing imports it or binds it to `action={submitForm}` or `<form action={submitForm}>`.",
            how_to_fix: "Call the action from a component (via import, `action={fn}`, or `<form action={fn}>`), or delete it. If it is invoked dynamically via an action registry or non-JS caller, suppress the line with `// fallow-ignore-next-line unused-server-action`.",
        },
        "fallow/unused-load-data-key" => RuleGuide {
            example: "`src/routes/blog/+page.ts` returns `{ posts, draftCount }`, but `+page.svelte` reads only `data.posts` and nothing reads `page.data.draftCount`. In React Router, a loader in `app/routes/home.tsx` returns `{ posts, draftCount }` while the component reads only `posts` from `useLoaderData()`.",
            how_to_fix: "Remove the unused key from the `load()` or `loader` return value and drop its query, or read it in `+page.svelte` (`data.<key>`), a shared Svelte component (`page.data.<key>`), or the route component (`useLoaderData()`). If the fetch has a required side effect, suppress the line with `// fallow-ignore-next-line unused-load-data-key`.",
        },
        "fallow/prop-drilling" => RuleGuide {
            example: "`Page` passes `user` to `<Layout user={user}/>`, which forwards it to `<Sidebar user={user}/>`, which forwards it to `<Profile user={user}/>`, where `user.name` is finally read.",
            how_to_fix: "Shorten the chain by colocating the reading component with its data, moving the value into a React context provider higher in the tree, or passing rendered elements via `children` composition. Enable with `rules.prop-drilling = \"warn\"` (defaults to `off`). To allow a specific chain, add `// fallow-ignore-next-line prop-drilling` on the source prop.",
        },
        "fallow/thin-wrapper" => RuleGuide {
            example: "`const ButtonWrapper = (props) => <Button {...props}/>` adds no markup, hooks, or logic and only forwards props to `Button`.",
            how_to_fix: "Inline `<Button .../>` at each call site and delete the wrapper. Exported wrappers are already skipped. Enable with `rules.thin-wrapper = \"warn\"` (defaults to `off`). To keep an intentional internal wrapper, add `// fallow-ignore-next-line thin-wrapper` above the component.",
        },
        "fallow/duplicate-prop-shape" => RuleGuide {
            example: "`FieldText`, `FieldNumber`, and `FieldSelect` across three files each declare `{ name, label, value, error, hint, onChange }`. Their four significant prop names (`label`, `value`, `error`, `hint`) match identically.",
            how_to_fix: "Extract a shared `Props` type (such as `type FieldProps = { name; label; value; error; hint; onChange }`) or a shared base component that each variant reuses. Enable with `rules.duplicate-prop-shape = \"warn\"` (defaults to `off`). To ignore one component, add `// fallow-ignore-next-line duplicate-prop-shape` above its definition (it still appears in its siblings' `sharing_components`).",
        },
        _ => return None,
    })
}

fn import_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/unresolved-import" => RuleGuide {
            example: "`src/app.ts` imports `./routes/admin`, but no matching file exists after extension and index resolution.",
            how_to_fix: "Fix the import path, restore the missing file, install the package, or align `tsconfig` path aliases with the runtime resolver.",
        },
        "fallow/unlisted-dependency" => RuleGuide {
            example: "Root `src/app.ts` imports workspace package `@acme/shared`. The root `package.json` configures `workspaces` without listing `@acme/shared` as a dependency, so the import is unlisted even though npm links it in `node_modules`.",
            how_to_fix: "Add the package to the owning `package.json` (including the root manifest for root code), using `dependencies` for runtime imports or `devDependencies` for tests and tooling. Self-references need no declaration. For intentionally ambient packages, add them to `ignoreDependencies`.",
        },
        "fallow/duplicate-export-alias" => RuleGuide {
            example: "`src/worker.ts` has both `export const handler = createHandler()` and `export default handler`, exporting the same binding as both `handler` and `default`.",
            how_to_fix: "Keep one export name and update callers importing the alias. If both names are intentional public API, add them to `ignoreExports` or suppress the line with `// fallow-ignore-next-line duplicate-export-alias`.",
        },
        "fallow/unlisted-binary" => RuleGuide {
            example: "The `package.json` script `pack` runs `gnome-extensions pack ext`, and `src/capture.ts` calls `spawnSync(\"hyprctl\", [\"version\"])`, while no installed package provides either binary.",
            how_to_fix: "Add the package providing the binary to `devDependencies`. If the operating system or CI image supplies it, add the binary name to `ignoreBinaries`.",
        },
        "fallow/duplicate-export" => RuleGuide {
            example: "`Button` is exported from both `src/ui/button.ts` and `src/components/button.ts`.",
            how_to_fix: "Rename or consolidate the exports so callers have a single unambiguous import target.",
        },
        _ => return None,
    })
}

fn architecture_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/circular-dependency" => RuleGuide {
            example: "`src/cart.ts` imports `src/order.ts`, and `src/order.ts` imports `src/cart.ts`.",
            how_to_fix: "Extract shared code to a third module, invert the dependency, or split initialization-time side effects from type-only contracts.",
        },
        "fallow/boundary-violation" => RuleGuide {
            example: "`features/billing` imports `app/admin` even though the configured boundary allows imports only from `shared` and `entities`.",
            how_to_fix: "Move the shared code to an allowed zone, invert the dependency, or update the boundary config file if the architecture rule is wrong.",
        },
        "fallow/boundary-coverage" => RuleGuide {
            example: "`src/generated/client.ts` is analyzed by fallow but matches no `boundaries.zones[].patterns` entry.",
            how_to_fix: "Add the file to the intended zone pattern, move it into a zoned directory, or add a glob to `boundaries.coverage.allowUnmatched`.",
        },
        "fallow/boundary-call-violation" => RuleGuide {
            example: "`src/domain/policy.ts` calls `execSync` from `node:child_process`, which `boundaries.calls.forbidden` bans in the `domain` zone.",
            how_to_fix: "Move the call into a zone allowed to perform that effect, route it through an allowed abstraction, or narrow the forbidden pattern. To suppress, add `// fallow-ignore-next-line boundary-call-violation`.",
        },
        "fallow/policy-violation" => RuleGuide {
            example: "`package.json` or `src/app.ts` uses `moment` while `bannedDependencies` or a rule pack bans `moment` with `'Use date-fns.'`",
            how_to_fix: "Follow the rule's message to replace or remove the banned dependency, usage, or export. For `package.json` findings under `bannedDependencies`, exempt a manifest with `allowWorkspaces`, `exclude`, `sections`, or a per-file `overrides` rule. In source files, suppress a single rule with `// fallow-ignore-next-line policy-violation:<pack>/<rule-id>` (or the file-level form); use bare `policy-violation` only to suppress all policy findings at that scope.",
        },
        "fallow/stale-suppression" => RuleGuide {
            example: "`// fallow-ignore-next-line unused-export` appears above an export that another module imports, leaving no `unused-export` finding to suppress.",
            how_to_fix: "Remove the unused suppression comment. If a different finding is still intentional, replace it with a specific suppression for that rule.",
        },
        id if guides::is_structure_rule(id) => {
            return guides::structure_rule_guide(id);
        }
        "fallow/missing-suppression-reason" => RuleGuide {
            example: "`// fallow-ignore-next-line unused-export` omits a reason while `requireSuppressionReason` is enabled.",
            how_to_fix: "Add a short reason after the suppression token, or remove the suppression if it is unnecessary.",
        },
        "fallow/write-outside-transaction" => RuleGuide {
            example: "`prisma.$transaction(async (tx) => { await tx.order.update(args); await prisma.payment.create({ data }); })` updates the order in the transaction, but creates the payment outside it.",
            how_to_fix: "Call the write on the callback parameter, for example `tx.payment.create({ data })`. If the write must persist after a rollback, keep the outer client and add `// fallow-ignore-next-line write-outside-transaction` above the call. If the project carries the transaction through `AsyncLocalStorage`, set `\"write-outside-transaction\": \"off\"` in `rules` or in an override.",
        },
        _ => return None,
    })
}

fn catalog_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/unused-catalog-entry" => RuleGuide {
            example: "The catalog declares `catalog: { is-even: ^1.0.0 }`, but no workspace `package.json` references `\"is-even\": \"catalog:\"`.",
            how_to_fix: "Delete the entry from the catalog file. If workspaces listed in `hardcoded_consumers` still pin a hardcoded version, switch them to `catalog:` first to keep versions aligned.",
        },
        "fallow/empty-catalog-group" => RuleGuide {
            example: "The catalog declares `catalogs: { react17: {} }` after the last `react17` entry was removed.",
            how_to_fix: "Delete the empty named group from the catalog file. Any surrounding comments can stay for manual review.",
        },
        "fallow/unresolved-catalog-reference" => RuleGuide {
            example: "`packages/app/package.json` declares `\"old-react\": \"catalog:react17\"`, but `catalogs.react17` does not define `old-react`, causing installs to fail.",
            how_to_fix: "If `available_in_catalogs` is non-empty, switch to one of those catalogs (such as `catalog:react18`). Otherwise add the package to the named catalog or pin an explicit version. For staged migrations where the catalog update merges separately, add the `(package, catalog, consumer)` triple to `ignoreCatalogReferences` in your fallow config file.",
        },
        "fallow/unused-dependency-override" => RuleGuide {
            example: "The root `package.json` declares `overrides: { axios: ^1.6.0 }`, yet no workspace declares `axios` and the active lockfile does not resolve it.",
            how_to_fix: "Delete the override from its declaration file. If the lockfile is stale or missing, refresh the lockfile and rerun fallow. To keep the override intentionally, add it to `ignoreDependencyOverrides` in your fallow config file.",
        },
        "fallow/misconfigured-dependency-override" => RuleGuide {
            example: "The root `package.json` declares `overrides: { \"axios\": \"\" }`. The empty value is invalid, so the package manager will reject or ignore it.",
            how_to_fix: "Update the key or value to match your package manager's override syntax. For pnpm, use valid bare or scoped package names, version selectors, parent matchers, and supported `-`, `$ref`, or `npm:alias` values. For npm or Bun, keep the supported nested object shape, or remove invalid entries.",
        },
        _ => return None,
    })
}

/// The fix text of the two static test reachability rules.
const UNTESTED_FIX: &str = "Add a test that imports the runtime path, or update entry-point and test discovery in your fallow config file if an existing test is not detected.";

/// The fix text of the three function complexity rules.
const COMPLEXITY_FIX: &str = "For function findings, confirm you have tests covering current behavior, then simplify control flow with guard clauses, named predicates, lookup tables, or merged branches for repeating cases. Avoid extracting a single-use helper solely to clear the threshold if it takes many caller locals or mutates caller state; if the domain logic itself is genuinely complex, leave it intact. For `<template>` findings, flatten nested control flow and move branching out of markup: move Angular `@if`/`@for`/`@switch`/`@defer` and `*ngIf`/`*ngFor` into computed signals, Vue `v-if`/`v-else-if`/`v-for` into computed properties, Svelte `{#if}`/`{:else if}`/`{#each}`/`{#await}`/`{#key}` into derived state, and Astro branches into frontmatter props. In Svelte, moving repeated or deeply nested markup into a top-level `{#snippet}` creates a separate `<snippet:NAME>` unit with nesting reset to zero; splitting a large template into child components lowers the score in every framework. For `<component>` rollups, simplify the heavier half first using the breakdown in `component_rollup`. To report findings without failing the run, set `high-cyclomatic-complexity` or `high-cognitive-complexity` to `warn`.";

fn health_runtime_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/high-cyclomatic-complexity" => RuleGuide {
            example: "`function route(req)` has a `switch` with 14 `case` labels and two `if` checks. Its cyclomatic complexity is 17, exceeding `health.maxCyclomatic` when set to 15.",
            how_to_fix: COMPLEXITY_FIX,
        },
        "fallow/invalid-threshold-override" => RuleGuide {
            example: "The comment `// fallow-override-threshold-next-line maxCognitive=40` has no reason.",
            how_to_fix: "Use each threshold key once with a valid value. Add a reason, as in `// fallow-override-threshold-next-line maxCognitive=40 -- legacy parser`. Remove the comment if the project disables inline overrides.",
        },
        "fallow/high-cognitive-complexity" => RuleGuide {
            example: "`applyDiscount` puts an `if` inside a `for` inside another `if`, with a `continue` and a `&&` chain in the inner block. Each nesting level adds to the score, which reaches 21 while `health.maxCognitive` is 15.",
            how_to_fix: COMPLEXITY_FIX,
        },
        "fallow/high-crap-score" => RuleGuide {
            example: "A complex function has little or no Istanbul coverage, pushing its CRAP score above the configured threshold. Template units (`<template>` in Angular, Vue, Svelte, and Astro, plus Svelte `<snippet:NAME>`) are not scored for CRAP because they have no direct coverage and gate on cyclomatic and cognitive complexity instead.",
            how_to_fix: "Add focused tests for untested branches first: `fallow health --coverage-gaps` lists untested files and exports, and `fallow mutation` highlights mutations no test catches. Simplify the function if even full coverage cannot bring the score below the threshold. Template units are never scored for CRAP, so any template-scoped `maxCrap` override can be removed. To report findings without failing the run, set `high-crap-score` to `warn`.",
        },
        "fallow/long-file" => RuleGuide {
            example: "A file reaches 900 physical lines while `health.maxFileLines` is 500 (blank lines and comments count; a trailing newline does not).",
            how_to_fix: "Split cohesive groups of exports into dedicated modules and remove unused code. In `fallow audit`, existing long files stay inherited unless they grow, so you can enable the limit immediately to stop further growth. Set `long-file` to `warn` to report without failing, or raise the limit for generated files via `thresholdOverrides[].maxFileLines`.",
        },
        "fallow/refactoring-target" => RuleGuide {
            example: "A file combines high complexity density, churn, fan-in, and dead-code signals.",
            how_to_fix: "Start with the listed evidence: remove dead exports, make complex functions easier to read, then reduce fan-out or cycles in small steps.",
        },
        "fallow/shallow-directory" => RuleGuide {
            example: "`src/utils` contains 10 functions across 2 files: `src/main.ts` and `src/report.ts` import 8 of them through its barrel file, leaving only 2 internal helpers.",
            how_to_fix: "Group functions by caller domain into smaller modules with focused APIs, or colocate single-caller helpers next to their caller. If a wide helper directory is intentional, add it to `health.shallowDirectories.ignore`.",
        },
        "fallow/untested-file" => RuleGuide {
            example: "`src/routes/checkout.ts` imports `src/billing/invoice.ts`, and no test file imports either module directly or transitively.",
            how_to_fix: UNTESTED_FIX,
        },
        "fallow/untested-export" => RuleGuide {
            example: "`src/cart.ts` calls `roundCents` from `src/money.ts`. `test/money.test.ts` imports only `formatPrice` from that file, so no test reaches `roundCents`.",
            how_to_fix: UNTESTED_FIX,
        },
        id if id.starts_with("fallow/runtime-") || id.starts_with("fallow/css-") => {
            return guides::health_rule_guide(id);
        }
        id if id.starts_with("fallow/coverage-intelligence-") => {
            return guides::health_rule_guide(id);
        }
        _ => return None,
    })
}

fn duplication_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/invalid-suppression-marker" => RuleGuide {
            example: "A file has a fallow-ignore-end marker without a start marker.",
            how_to_fix: "Put `// fallow-ignore-start code-duplication` before the block and `// fallow-ignore-end code-duplication` after it. Use a separate line for each marker.",
        },
        "fallow/code-duplication" => RuleGuide {
            example: "Two files contain the same normalized token sequence across a multi-line block.",
            how_to_fix: "Extract the shared logic when the copies must change together. The default is `warn`. Set `rules.code-duplication` to `error` to fail on a group or `off` to hide it. Each group uses the highest severity of its files. Suppress an intentional instance with `// fallow-ignore-next-line code-duplication`. To fail `fallow audit` on new clone groups, set `introduced-clone-group` to `error`.",
        },
        _ => return None,
    })
}

fn security_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/server-only-import" | "fallow/client-server-leak" => RuleGuide {
            example: "A `\"use client\"` module imports code that statically reads a non-public `process.env` or `import.meta.env` variable.",
            how_to_fix: "Keep non-public environment reads on the server, expose needed values through an API boundary, or rename intentionally public variables with your framework's public prefix. For `server-only-import` findings in a React Router `.server` module, move the call into `loader`, `action`, `middleware`, or `headers`, or move client-needed code out of the `.server` module. In Next.js, keep server-only imports out of the `\"use client\"` import graph (`next/dynamic(..., { ssr: false })`-only loads are excluded automatically, though wrappers fallow does not model may still need suppression).",
        },
        "fallow/hardcoded-secret" => RuleGuide {
            example: "A provider-prefixed token literal is assigned to a secret-named variable while `hardcoded-secret` is enabled in `rules`.",
            how_to_fix: "Rotate any real credentials, move them to a secret manager or environment variable, and make test placeholders clearly fake so they do not resemble real provider tokens.",
        },
        id if SECURITY_RULES.iter().any(|rule|rule.id==id) => RuleGuide {
            example: rationale::security_category_example(id).unwrap_or(
                "A `fallow security` candidate using this category as its SARIF rule ID, such as `fallow/sql-injection` for a matched SQL sink.",
            ),
            how_to_fix: "Inspect the trace before acting. Verify attacker control, missing sanitization, and runtime reachability, then switch to a safer API or add a reviewed suppression with a reason.",
        },
        _ => return None,
    })
}

fn mutation_rule_guide(id: &str) -> Option<RuleGuide> {
    Some(match id {
        "fallow/mutation-survived" => RuleGuide {
            example: "Tests call `isAdult(30)` and `isAdult(10)` but never test the boundary value `18`, so mutating `>=` to `>` in `isAdult` passes every test.",
            how_to_fix: "Add or change a test so that it fails on this change. To see the code, run `fallow mutation inspect` with the mutant ID that the finding names.",
        },
        _ => return None,
    })
}

fn fallback_rule_guide() -> RuleGuide {
    RuleGuide {
        example: "Run the command with `--format json --quiet --explain` to inspect this rule in context.",
        how_to_fix: "Use the finding's action hints, source location, and docs link to decide whether to remove, move, configure, or suppress it.",
    }
}

/// Build the typed standalone explain output for a user-facing finding token.
///
/// # Errors
///
/// Returns a structured programmatic error when the token does not map to a
/// registered rule.
pub fn explain_rule(rule: &str) -> Result<crate::ExplainOutput, crate::ProgrammaticError> {
    explain_with_labels(rule, |rule| {
        (rule_explain_name(rule), rule_explain_summary(rule))
    })
}

/// Build an explanation with the name and short description used in terminal reports.
///
/// # Errors
///
/// Returns a structured error for an unknown finding token.
pub fn explain_rule_for_display(
    rule: &str,
) -> Result<crate::ExplainOutput, crate::ProgrammaticError> {
    explain_with_labels(rule, |rule| (rule.name, rule.short))
}

fn explain_with_labels(
    rule: &str,
    labels: impl FnOnce(&RuleDef) -> (&'static str, &'static str),
) -> Result<crate::ExplainOutput, crate::ProgrammaticError> {
    let token = rule.strip_prefix("fallow/").unwrap_or(rule);
    if let Some(members) = fallow_types::rules::rule_group(token) {
        let codes = members
            .iter()
            .map(|member| {
                let code = member.descriptor().code;
                if member.requires_explicit_enable() {
                    format!("{code} (opt-in)")
                } else {
                    code.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let security = members.iter().any(|member| {
            member.descriptor().surface() == Some(fallow_types::rules::RuleSurface::Security)
        });
        return Ok(crate::ExplainOutput {
            id:format!("fallow/{token}"), name:format!("{token} rule group"), summary:format!("Members: {codes}."),
            rationale:"Use one name to select, suppress or configure related rules. An individual rule takes precedence within the same rules object.".to_owned(),
            example:format!(r#"{{"rules":{{"{token}":"warn"}}}}"#),
            example_files:Vec::default(),example_base_files:Vec::default(),
            how_to_fix:if security {"Enable opt-in rules by naming each code with warn or error. List enabled rules or groups in security.candidates to include matches without source evidence.".to_owned()}else{"Name a member to change only that rule.".to_owned()},
            docs:"https://fallow.tools/docs/rules/".to_owned()
        });
    }
    if matches!(rule, "shared-state" | "fallow/shared-state") {
        return Ok(shared_state::explain());
    }
    if is_mirrored_directory_token(rule) {
        return Ok(mirrored_directory::explain());
    }
    let Some(rule) = rule_by_token(rule) else {
        return Err(unknown_explain_error(rule));
    };
    let guide = rule_guide(rule);
    let (example_files, example_base_files) = examples::visible_example_files(rule);
    let (name, summary) = labels(rule);
    Ok(crate::ExplainOutput {
        id: rule.id.to_string(),
        name: name.to_string(),
        summary: summary.to_string(),
        rationale: rule_rationale(rule).to_string(),
        example: guide.example.to_string(),
        example_files,
        example_base_files,
        how_to_fix: guide.how_to_fix.to_string(),
        docs: rule_docs_url(rule),
    })
}

/// Whether `token` names the mirrored directory pairs of `fallow duplication`, in
/// the singular or plural, with or without the `fallow/` prefix, and with a
/// hyphen, an underscore (the JSON field is `mirrored_directories`) or a space
/// (the label `Mirrored directory`).
fn is_mirrored_directory_token(token: &str) -> bool {
    let trimmed = token.trim();
    let normalized = trimmed
        .strip_prefix("fallow/")
        .unwrap_or(trimmed)
        .replace('_', "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "mirrored-directory" | "mirrored-directories"
    )
}

/// Serialize standalone explain output using the programmatic API contract.
///
/// # Errors
///
/// Returns a structured programmatic error for unknown rule tokens or JSON
/// serialization failures.
pub fn serialize_explain_programmatic_json(
    rule: &str,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, crate::ProgrammaticError> {
    let output = explain_rule(rule)?;
    crate::serialize_explain_json_output(output, analysis_run_id)
        .map_err(|error| {
            crate::ProgrammaticError::new(format!("JSON serialization error: {error}"), 2)
                .with_code("json_serialization")
        })
        .map(crate::wire::into_report)
}

/// Structured error for an unrecognized `fallow explain` rule code, with
/// suggestions matched to whether the token looks security-related.
#[must_use]
pub fn unknown_explain_error(rule: &str) -> crate::ProgrammaticError {
    if let Some(nearest) = nearest_explain_token(rule) {
        return crate::ProgrammaticError::new(
            format!("unknown rule '{rule}'. Did you mean '{nearest}'?"),
            2,
        )
        .with_code("unknown_rule")
        .with_help(format!("fallow explain {nearest}"));
    }
    let message = if looks_security_explain_token(rule) {
        format!(
            "unknown rule '{rule}'. Try values like server-only-import, client-server-leak, hardcoded-secret, sql-injection, or fallow/sql-injection"
        )
    } else {
        format!(
            "unknown rule '{rule}'. Try values like unused-file, unused-export, high-cyclomatic-complexity, or code-duplication"
        )
    };
    crate::ProgrammaticError::new(message, 2).with_code("unknown_rule")
}

/// The registered token closest to an unrecognized one, over the same
/// vocabulary [`rule_by_token`] accepts (bare ids and namespaced rule ids).
/// A hardcoded example list cannot name the token that is one edit away, and
/// that is the token the caller almost always meant.
fn nearest_explain_token(rule: &str) -> Option<&'static str> {
    let normalized = rule
        .trim()
        .strip_prefix("fallow/")
        .unwrap_or_else(|| rule.trim())
        .trim_start_matches("--")
        .replace('_', "-");
    if let Some(code) = fallow_config::replacement_rule_code(&normalized) {
        return Some(code);
    }
    if normalized.eq_ignore_ascii_case("dupes") {
        return Some("duplication");
    }
    let candidates: Vec<&'static str> = all_rules()
        .flat_map(|rule| [bare_rule_id(rule), rule.id])
        .chain(
            fallow_types::rules::RULE_GROUPS
                .iter()
                .map(|(name, _)| *name),
        )
        .chain(["shared-state", "mirrored-directory"])
        .collect();
    fallow_config::levenshtein::closest_match(&normalized, candidates)
}

fn looks_security_explain_token(rule: &str) -> bool {
    let normalized = rule.trim().to_ascii_lowercase().replace('_', "-");
    normalized.contains("security")
        || normalized.contains("secret")
        || normalized.contains("sink")
        || normalized.contains("cwe")
        || normalized.contains("client-server")
        || normalized.contains("injection")
}

/// Rule definitions for complexity and health findings.
pub const HEALTH_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/invalid-threshold-override",
        category: "Health",
        name: "Invalid Threshold Override",
        short: "Invalid inline health threshold override",
        full: "A fallow-override-threshold-next-line comment has no effect if it lacks a threshold or a reason, repeats a key, uses an unknown key or has an invalid value. The rule also reports comments when health.inlineThresholdOverrides is false. See details.problem for the cause.",
        docs_path: "rules/invalid-threshold-override",
    },
    RuleDef {
        id: "fallow/high-cyclomatic-complexity",
        category: "Health",
        name: "High Cyclomatic Complexity",
        short: "Function has high cyclomatic complexity",
        full: "McCabe cyclomatic complexity exceeds the configured threshold. Cyclomatic complexity counts independent paths through a function (1 plus each decision point: `if`/`else`, `switch` cases, loops, ternaries, and logical operators). High scores mean the function takes many test cases to cover thoroughly. fallow also scores `<template>` blocks in Angular (`.html` and inline `@Component({ template: ... })`), Vue SFCs, Svelte, and Astro, counting dialect control-flow blocks (Angular `@if`/`@else if`/`@for`/`@case`/`@defer (when ...)` and `*ngIf`/`*ngFor`; Vue `v-if`/`v-else-if`/`v-for`; Svelte `{#if}`/`{:else if}`/`{#each}`/`{#await}`/`{#key}`; and Astro equivalents) plus ternaries and logical operators in bindings and interpolations. Top-level Svelte `{#snippet name(...)}` blocks are scored separately as `<snippet:NAME>`. Synthetic `<component>` rollups combine the highest class-method score with the template score; ranking and `--targets` use the rollup total, while JSON includes both halves under `component_rollup`.",
        docs_path: "rules/high-cyclomatic-complexity",
    },
    RuleDef {
        id: "fallow/high-cognitive-complexity",
        category: "Health",
        name: "High Cognitive Complexity",
        short: "Function has high cognitive complexity",
        full: "SonarSource cognitive complexity exceeds the configured threshold. Cognitive complexity penalizes nesting depth and non-linear control flow (`break`, `continue`, early returns), reflecting how hard a function is to read from top to bottom. fallow also scores `<template>` blocks in Angular (`.html` and inline `@Component({ template: ... })`), Vue SFCs, Svelte, and Astro, adding nesting penalties for stacked control-flow blocks (Angular `@if`/`@for`/`@switch`, Vue `v-if`/`v-for`, Svelte `{#if}`/`{#each}`/`{#await}`). Top-level Svelte `{#snippet name(...)}` blocks are scored as separate `<snippet:NAME>` units with nesting reset to zero, so extracting nested markup into a snippet lowers the parent template's score. Synthetic `<component>` rollups combine the highest class-method score with the template score; ranking and `--targets` use the rollup total, while JSON includes both halves under `component_rollup`.",
        docs_path: "rules/high-cognitive-complexity",
    },
    RuleDef {
        id: "fallow/high-crap-score",
        category: "Health",
        name: "High CRAP Score",
        short: "Function has a high CRAP score (complexity combined with low coverage)",
        full: "The function's CRAP (Change Risk Anti-Patterns) score meets or exceeds the configured threshold. CRAP combines cyclomatic complexity with test coverage using the Savoia and Evans (2007) formula: `CC^2 * (1 - coverage/100)^3 + CC`. High scores point to complex, poorly tested functions that are risky to edit. Pass `--coverage` for exact per-function coverage; without it, fallow estimates coverage from the module graph. Applies to functions only: `<template>` and Svelte `<snippet:NAME>` units are excluded because templates have no direct line coverage and gate on cyclomatic and cognitive complexity instead.",
        docs_path: "rules/high-crap-score",
    },
    RuleDef {
        id: "fallow/long-file",
        category: "Health",
        name: "Long File",
        short: "File has more lines than the file-length threshold",
        full: "The file exceeds the physical line limit set by `health.maxFileLines`, `--max-file-lines`, or a matching `thresholdOverrides[].maxFileLines` entry. Blank lines and comments count; a trailing newline does not. Disabled (`0`) by default. Emitted as a complexity finding with `exceeded: \"file_lines\"`, name `<file>`, `line_count`, and `max_file_lines`, gated by the `long-file` rule. In `fallow audit`, an already-long file stays inherited unless the change adds at least 5 lines, in which case it is reported as worsened.",
        docs_path: "rules/long-file",
    },
    RuleDef {
        id: "fallow/refactoring-target",
        category: "Health",
        name: "Refactoring Target",
        short: "File identified as a high-priority refactoring candidate",
        full: "File identified as a refactoring candidate based on a weighted combination of complexity density, churn velocity, dead code ratio, fan-in (blast radius), and fan-out (coupling). Categories: urgent churn+complexity, break circular dependency, split high-impact file, remove dead code, extract complex functions, reduce coupling.",
        docs_path: "rules/refactoring-target",
    },
    RuleDef {
        id: "fallow/shallow-directory",
        category: "Health",
        name: "Shallow Directory",
        short: "Directory shows as many interface items as it hides",
        full: "Files outside the directory import at least as many of its interface items as the directory keeps internal, with at least `health.shallowDirectories.minInterface` exported items (default 8). Interface items are module-scope functions and exported classes with methods; types, constants, enums, UI components, and package entry-point exports are excluded. Only runtime imports from non-test, non-story files count. Catalog directories (roughly one item per file), function families sharing one parameter signature, and items with roughly one external caller are skipped. Opt-in via `fallow health --shallow-directories`; does not affect the health score.",
        docs_path: "rules/shallow-directory",
    },
    RuleDef {
        id: "fallow/css-token-drift",
        category: "Health",
        name: "CSS Token Drift",
        short: "CSS or CSS-in-JS hardcoded styling value bypasses the design token system",
        full: "A styling value bypasses the project's design token system, such as a Tailwind arbitrary value or raw hex color. Defaults to `warn` and does not fail `fallow audit` unless `rules.css-token-drift` is set to `error`. Verify the value and replace it with a scale token where appropriate.",
        docs_path: "rules/css-token-drift",
    },
    RuleDef {
        id: "fallow/css-duplicate-block",
        category: "Health",
        name: "CSS Duplicate Block",
        short: "CSS or CSS-in-JS declaration block is duplicated across rules",
        full: "Identical CSS or CSS-in-JS declaration blocks appear under multiple selectors and can often be consolidated. Defaults to `warn` and does not fail `fallow audit` unless `rules.css-duplicate-block` is set to `error`.",
        docs_path: "rules/css-duplicate-block",
    },
    RuleDef {
        id: "fallow/css-selector-complexity",
        category: "Health",
        name: "CSS Selector Complexity",
        short: "CSS selector, nesting, or important usage is structurally complex",
        full: "A CSS or CSS-in-JS rule exceeds the threshold for selector specificity, selector complexity, nesting depth, or `!important` usage. Defaults to `warn` and does not fail `fallow audit` unless `rules.css-selector-complexity` is set to `error`.",
        docs_path: "rules/css-selector-complexity",
    },
    RuleDef {
        id: "fallow/css-dead-surface",
        category: "Health",
        name: "CSS Dead Surface",
        short: "CSS or CSS-in-JS surface appears unused",
        full: "A style rule appears unused in the project, such as a scoped single-file component class referenced nowhere in its component. Defaults to `warn` and does not fail `fallow audit` unless `rules.css-dead-surface` is set to `error`. Check for dynamic class references before deleting.",
        docs_path: "rules/css-dead-surface",
    },
    RuleDef {
        id: "fallow/css-broken-reference",
        category: "Health",
        name: "CSS Broken Reference",
        short: "CSS or CSS-in-JS reference resolves to no stylesheet definition",
        full: "A class name or `@keyframes` reference has no matching stylesheet definition in the project. Defaults to `warn` and does not fail `fallow audit` unless `rules.css-broken-reference` is set to `error`. Check for external stylesheets or CSS-in-JS definitions before changing it.",
        docs_path: "rules/css-broken-reference",
    },
    RuleDef {
        id: "fallow/untested-file",
        category: "Health",
        name: "Untested File",
        short: "Runtime-reachable file has no test dependency path",
        full: "A file is reachable from runtime entry points but not from any test entry point. In the static module graph, no test imports this production file directly or transitively.",
        docs_path: "rules/untested-file",
    },
    RuleDef {
        id: "fallow/untested-export",
        category: "Health",
        name: "Untested Export",
        short: "Runtime-reachable export has no test dependency path",
        full: "A value export is reachable from runtime entry points, yet no test-reachable module references it. This measures static test reachability, identifying exports exercised only through production paths.",
        docs_path: "rules/untested-export",
    },
    RuleDef {
        id: "fallow/runtime-safe-to-delete",
        category: "Health",
        name: "Production Safe To Delete",
        short: "Statically unused and never invoked in production",
        full: "The function is statically unreachable in the module graph and was never called during the runtime coverage window. This is fallow's highest-confidence deletion signal.",
        docs_path: "rules/runtime-safe-to-delete",
    },
    RuleDef {
        id: "fallow/runtime-review-required",
        category: "Health",
        name: "Production Review Required",
        short: "Statically used but never invoked in production",
        full: "The function is reachable in the module graph (or called by tests or untracked sites) but was never invoked during the runtime coverage window. Review it manually to check whether it is seasonal, an error path, or unused.",
        docs_path: "rules/runtime-review-required",
    },
    RuleDef {
        id: "fallow/runtime-low-traffic",
        category: "Health",
        name: "Production Low Traffic",
        short: "Function was invoked below the low-traffic threshold",
        full: "The function ran in production, but at a rate below `--low-traffic-threshold` (default 0.1% of total recorded calls), making it a candidate for deprecation or removal.",
        docs_path: "rules/runtime-low-traffic",
    },
    RuleDef {
        id: "fallow/runtime-coverage-unavailable",
        category: "Health",
        name: "Runtime Coverage Unavailable",
        short: "Runtime coverage could not be resolved for this function",
        full: "The function could not be matched to a V8 runtime coverage entry. Common causes include running in a worker thread (a separate V8 isolate), lazy parsing before JIT compilation, or a source map that did not resolve to this file. Treat this as missing data and do not delete code based on it.",
        docs_path: "rules/runtime-coverage-unavailable",
    },
    RuleDef {
        id: "fallow/runtime-coverage",
        category: "Health",
        name: "Runtime Coverage",
        short: "Runtime coverage gave no verdict for this function",
        full: "A runtime coverage finding with an `unknown` verdict that no specific `runtime-*` rule covers. This happens when runtime coverage does not produce a known verdict, such as when a newer coverage collector emits a verdict this version of fallow does not recognize. Functions with an `active` verdict are not reported.",
        docs_path: "rules/runtime-coverage",
    },
    RuleDef {
        id: "fallow/coverage-intelligence-risky-change",
        category: "Health",
        name: "Coverage Intelligence Risky Change",
        short: "Changed hot path combines high CRAP and low test coverage",
        full: "A changed function is a hot path in production, has low test coverage, and exceeds the CRAP threshold. Add focused tests or split the change before merging.",
        docs_path: "rules/coverage-intelligence-risky-change",
    },
    RuleDef {
        id: "fallow/coverage-intelligence-delete",
        category: "Health",
        name: "Coverage Intelligence Delete",
        short: "Static and runtime evidence indicate code can be deleted",
        full: "Code that is statically unused, never called in runtime coverage, and unreachable from tests, making it a high-confidence deletion candidate.",
        docs_path: "rules/coverage-intelligence-delete",
    },
    RuleDef {
        id: "fallow/coverage-intelligence-review",
        category: "Health",
        name: "Coverage Intelligence Review",
        short: "Cold reachable uncovered code needs owner review",
        full: "Code that is statically reachable, never called in runtime coverage, uncovered by tests, and missing an active owner. Assign an owner to review it before modifying or deleting it.",
        docs_path: "rules/coverage-intelligence-review",
    },
    RuleDef {
        id: "fallow/coverage-intelligence-refactor",
        category: "Health",
        name: "Coverage Intelligence Refactor",
        short: "Hot covered code has high CRAP and should be refactored carefully",
        full: "Hot production code that has test coverage but still exceeds the CRAP threshold. Refactor in small steps while keeping behavior intact.",
        docs_path: "rules/coverage-intelligence-refactor",
    },
];

/// Rule definitions for duplication findings.
pub const DUPLICATION_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/code-duplication",
        category: "Duplication",
        name: "Code Duplication",
        short: "Duplicated code block",
        full: "A code block that appears in two or more locations with identical or near-identical token sequences. `duplication.mode` selects exact AST tokens, structural matching with consistent local renames, or loose matching with normalized names and literals. The code-duplication rule defaults to warn. Set it to error to fail on a clone group, or off to hide the group and skip the duplication gates. Near matches are advisory. Individual `duplication.normalization` settings override those mode defaults. Duplicated line counts and percentages include every instance (including the first), counting overlapping ranges in the same file once, while redundant token counts exclude one retained instance per clone group. In `fallow audit`, `introduced-clone-group` sets the verdict impact (`warn` by default, `error` to fail, or `off` to ignore). Under `--gate new-only`, only clone groups introduced by the change count; under `--gate all`, every clone group in changed files counts. When `overrides` match multiple instance files, the strictest severity applies. The `duplication.threshold` gate checks the percentage when code-duplication is enabled.",
        docs_path: "rules/code-duplication",
    },
    RuleDef {
        id: "fallow/invalid-suppression-marker",
        category: "Duplication",
        name: "Invalid Suppression Marker",
        short: "Invalid range marker for code duplication",
        full: "A range needs a start and an end on separate lines. Each marker must name code-duplication. Ranges cannot nest. The problem field identifies the error.",
        docs_path: "rules/invalid-suppression-marker",
    },
];

/// Rule definitions for `fallow audit`.
pub const AUDIT_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/weakened-test",
        category: "Audit",
        name: "Weakened Tests",
        short: "The change weakens tests or a coverage threshold",
        full: "`fallow audit` compares the base and head versions of each changed file and reports how tests or gates were weakened in `kind`: `skip-only` (a new `.skip`, `.only`, `xit`, or `fit`), `removed-tests` (fewer test cases in a file when the total across changed test files also dropped), `assertion-drop` (fewer `expect`, `assert`, or `should` calls in a test file with no test case removed), `coverage-threshold` (a looser coverage or quality threshold), `rule-severity` (a weaker rule severity in the fallow config file, such as `error` to `off`, a removed rule with a weaker default, or a new `overrides` entry disabling a rule for some paths), or `ignore-pattern` (a new or broader ignore entry, or a removed `!` negation in `ignorePatterns`, `ignoreWorkspaces`, or `ignoreFindings`). Tracked config keys are `ignorePatterns`, `ignoreWorkspaces`, `ignoreFindings`, `production.ignore`, `health.ignore`, `duplication.ignore`, `duplication.ignoredClones`, `entry`, `supportEntry`, `dynamicallyLoaded`, `publicPackages`, `usedClassMembers`, `ignoreDependencies`, `ignoreBinaries`, `ignoreUnresolvedImports`, `ignoreExports`, `ignoreCatalogReferences`, `ignoreDependencyOverrides`, and `boundaries.coverage.allowUnmatched`. Entries already covered by the base config file or built-in defaults are skipped. Config checks follow relative `extends` files (skipping `npm:` packages and `https://` URLs that cannot be read at the base commit). For `rule-severity` and `ignore-pattern`, fallow applies the stricter of the base and head `weakened-test` severities and ignores suppression comments in the head config file, so disabling the rule in the same diff still triggers it. Removed tests or assertions are skipped when the deleted lines reference symbols or fixture directories removed in the same diff (excluding names still defined in changed files, names only imported by deleted files, existing directories, and reserved words like `import`). An assertion drop triggers only when assertions make up at least half of the removed code lines, avoiding noise when setup moves into a helper. Defaults to `warn`.",
        docs_path: "rules/weakened-test",
    },
    RuleDef {
        id: "fallow/added-suppression",
        category: "Audit",
        name: "Added Suppressions",
        short: "The change adds a suppression comment",
        full: "`fallow audit` flags newly added lint, type-check, coverage, or fallow suppression comments: `eslint-disable`, `oxlint-disable`, `biome-ignore`, `deno-lint-ignore`, `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `istanbul ignore`, `c8 ignore`, `v8 ignore`, `fallow-override-threshold-next-line`, or `fallow-ignore`. Comments that merely moved within a file and `fallow-ignore` comments targeting only diff-risk rules are skipped. Files under fixture or generated directories (`fixture`, `fixtures`, `__fixtures__`, `__snapshots__`, `generated`, `__generated__`) are excluded. Defaults to `warn`.",
        docs_path: "rules/added-suppression",
    },
    RuleDef {
        id: "fallow/test-only-branch",
        category: "Audit",
        name: "Test-Only Branches",
        short: "The change adds a test-environment branch to source code",
        full: "`fallow audit` flags lines added to non-test source files that branch on the test environment (`process.env.NODE_ENV` compared against `'test'`, `process.env.VITEST`, or `process.env.JEST_WORKER_ID`), letting tests execute code paths that production never runs. Vitest in-source test blocks (`if (import.meta.vitest)`), tool config files, checks that only silence `console` calls in tests (`if (process.env.NODE_ENV !== 'test') console.warn(...)`), and env-file selection (`'.env.test'`) are skipped. Defaults to `warn`.",
        docs_path: "rules/test-only-branch",
    },
    RuleDef {
        id: "fallow/introduced-clone-group",
        category: "Audit",
        name: "Introduced Clone Groups",
        short: "The change introduces a group of duplicated code blocks",
        full: "`fallow audit` uses this severity for clone groups introduced by the change. With `--gate all`, it applies to every clone group in changed files. The strictest severity across matching files determines the verdict. The default is `warn`. The duplication percentage threshold applies independently.",
        docs_path: "rules/introduced-clone-group",
    },
    RuleDef {
        id: "fallow/diverged-clone-sibling",
        category: "Audit",
        name: "Diverged Clone Siblings",
        short: "The change edits one copy of duplicated code but not its siblings",
        full: "`fallow audit` flags a base clone group when a change edits only one instance, breaking its match with the group while every sibling instance stays unchanged. Cosmetic edits that preserve the clone group, deleted instances, changes touching all instances, and edits in test or story files are skipped. Requires the base comparison of `--gate new-only`. Opt-in (defaults to `off`) because instances often diverge intentionally, such as separate input and output types or legacy code; set to `warn` or `error` to review every diverged instance.",
        docs_path: "rules/diverged-clone-sibling",
    },
    RuleDef {
        id: "fallow/added-dependency",
        category: "Audit",
        name: "Added Dependencies",
        short: "The change adds a dependency",
        full: "`fallow audit` flags dependencies added to `package.json` in the change. Defaults to `off` because new dependencies are often intentional; set to `warn` or `error` to review every newly added package. Non-existent package names are already caught as unresolved imports or unlisted dependencies.",
        docs_path: "rules/added-dependency",
    },
    RuleDef {
        id: "fallow/dropped-mapped-column",
        category: "Audit",
        name: "Dropped Mapped Columns",
        short: "The change drops or renames a column or a table that the base schema still maps",
        full: "`fallow audit` reads each SQL migration that the change adds and compares it with the Prisma or Drizzle schema at the merge base. It flags a column or a table that the base schema maps and that is gone after the last added migration. During a rolling deploy, the previous version still runs that schema. Prisma and Drizzle select every mapped column by default, so its queries fail, also after a rollback. The TypeScript compiler does not see this, because it checks the new code against the new schema only. There is one finding for each table and migration file. A migration is an `.sql` file in a folder whose name contains `migration` or `drizzle`. A column that the migrations drop and add again, a column that the change itself added, a Prisma field with `@ignore` or a model with `@@ignore` at the merge base, and a dropped table that no code of the merge base queries give no finding. A table that the code reaches only through a relation of another model gives no finding either. The schema comes from the nearest package that declares a table, so a migration of one package does not report a table of another package that has its own schema. A table in another database schema is another table. The merge base stands in for the deployed version, so two merged changes that go out in one release give no finding. `prisma db push` and `drizzle-kit push` write no migration, so the rule does not see them. Without an added migration that drops or renames something, the rule reads no schema. Defaults to `warn`.",
        docs_path: "rules/dropped-mapped-column",
    },
];

/// Rule definitions for feature-flag findings.
pub const FLAGS_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/feature-flag",
        category: "Flags",
        name: "Feature Flags",
        short: "Detected feature flag pattern",
        full: "A feature flag detected by `fallow flags`, including environment-variable checks, flag SDK calls (such as LaunchDarkly or Unleash), and config-object lookups. Long-lived flags accumulate dead branches; review old flags for retirement and combine with dead-code analysis to find unreachable branches.",
        docs_path: "rules/feature-flag",
    },
    RuleDef {
        id: "fallow/flag-retirement-candidate",
        category: "Flags",
        name: "Flag Retirement Candidate",
        short: "Feature flag is a retirement candidate",
        full: "A feature flag flagged by `fallow flags --retirement` for at least one reason: a single read site, reads only in tests, a literal constant value, identical or empty guard branches, guarded dead code, an unread definition, or a vendor state from `--flag-state` (rolled out, archived, missing from the vendor export, or present only in the export). Removing a flag is always a manual decision; fallow does not delete flag code automatically.",
        docs_path: "rules/flag-retirement-candidate",
    },
];

/// Rule definitions for the findings of `fallow mutation`.
pub const MUTATION_RULES: &[RuleDef] = &[RuleDef {
    id: "fallow/mutation-survived",
    category: "Tests",
    name: "Survived Mutants",
    short: "A small code change made no test fail",
    full: "`fallow mutation` introduces a small code change, such as replacing `>=` with `>`, and runs the tests covering that line. A survived mutant means every test still passed, showing that the test suite does not verify that behavior. CI integrations report survived mutants on changed lines as warnings (CodeClimate severity `minor`) with the mutation operator, function name, and mutant ID, without including source text. SARIF output reports every survived mutant, also outside the changed lines, with the level `note`. Mutants not covered by any test (`no_coverage`) are excluded. Exit codes are controlled by the mutation score gate (`--min-score` or `mutation.minScore`) and mutant coverage gate (`--min-coverage` or `mutation.minCoverage`); no `rules.*` key applies.",
    docs_path: "rules/mutation-survived",
}];

macro_rules! security_catalogue_rule {
    ($id:literal, $name:literal, $cwe:literal) => {
        RuleDef {
            id: concat!("fallow/", $id),
            category: "Security",
            name: $name,
            short: concat!("Catalogue security candidate for CWE-", $cwe),
            full: concat!(
                $name,
                " (`fallow/",
                $id,
                "`, CWE-",
                $cwe,
                ") is a `fallow security` tainted-sink category. fallow reports an unverified candidate whenever a matched sink fits this pattern. Inspect the trace, source, sink, sanitization, and application context before treating a finding as exploitable."
            ),
            docs_path: concat!("rules/", $id),
        }
    };
}

/// Rule definitions for security candidate findings, including the
/// data-driven tainted-sink catalogue categories.
pub const SECURITY_RULES: &[RuleDef] = &[
    RuleDef {
        id: "fallow/server-only-import",
        category: "Security",
        name: "Server-only Import",
        short: "Client code imports a server-only module",
        full: "A client import chain reaches a module that requires server APIs. Review the trace and move server access behind a server boundary.",
        docs_path: "rules/server-only-import",
    },
    RuleDef {
        id: "fallow/client-server-leak",
        category: "Security",
        name: "Client-server Secret Leak Candidates",
        short: "Client-bound code reaches a non-public env read",
        full: "Reports when a `\"use client\"` module can transitively reach a static non-public `process.env` or `import.meta.env` read. Variables with framework-public prefixes are skipped. Verify the final bundle and runtime behavior before treating a finding as a real leak.",
        docs_path: "rules/client-server-leak",
    },
    RuleDef {
        id: "fallow/hardcoded-secret",
        category: "Security",
        name: "Hardcoded Secret Candidates",
        short: "Provider-prefixed or contextual secret literals require verification",
        full: "Opt-in detection for provider-prefixed or contextually named secret literals. Runs only when enabled with `rules.hardcoded-secret`. Matching does not rely on raw entropy alone, but every finding still needs manual review before rotating credentials.",
        docs_path: "rules/hardcoded-secret",
    },
    security_catalogue_rule!("dangerous-html", "Dangerous HTML sink", "79"),
    security_catalogue_rule!(
        "template-escape-bypass",
        "Template escape bypass sink",
        "79"
    ),
    security_catalogue_rule!("command-injection", "OS command injection sink", "78"),
    security_catalogue_rule!("code-injection", "Code injection sink", "94"),
    security_catalogue_rule!("dynamic-regex", "Dynamic regular expression sink", "1333"),
    security_catalogue_rule!("redos-regex", "ReDoS regex sink", "1333"),
    security_catalogue_rule!(
        "resource-amplification",
        "Resource amplification sink",
        "400"
    ),
    security_catalogue_rule!("dynamic-module-load", "Dynamic module load sink", "95"),
    security_catalogue_rule!("sql-injection", "SQL injection sink", "89"),
    security_catalogue_rule!("ssrf", "Server-side request forgery sink", "918"),
    security_catalogue_rule!(
        "secret-to-network",
        "Secret reaches a network request",
        "201"
    ),
    security_catalogue_rule!("path-traversal", "Path traversal sink", "22"),
    security_catalogue_rule!(
        "header-injection",
        "HTTP response header injection sink",
        "113"
    ),
    security_catalogue_rule!("open-redirect", "Open redirect sink", "601"),
    security_catalogue_rule!(
        "postmessage-wildcard-origin",
        "Wildcard postMessage target origin",
        "346"
    ),
    security_catalogue_rule!("tls-validation-disabled", "TLS validation disabled", "295"),
    security_catalogue_rule!("cleartext-transport", "Cleartext transport URL", "319"),
    security_catalogue_rule!(
        "electron-unsafe-webpreferences",
        "Unsafe Electron BrowserWindow preferences",
        "1188"
    ),
    security_catalogue_rule!(
        "world-writable-permission",
        "World-writable chmod mode",
        "732"
    ),
    security_catalogue_rule!(
        "insecure-temp-file",
        "Predictable temporary file path",
        "377"
    ),
    security_catalogue_rule!(
        "mysql-multiple-statements",
        "MySQL multiple statements enabled",
        "89"
    ),
    security_catalogue_rule!("permissive-cors", "Permissive CORS policy", "942"),
    security_catalogue_rule!("insecure-cookie", "Insecure cookie options", "614"),
    security_catalogue_rule!("mass-assignment", "Mass assignment sink", "915"),
    security_catalogue_rule!("weak-crypto", "Runtime-selectable crypto algorithm", "327"),
    security_catalogue_rule!("insecure-randomness", "Insecure randomness sink", "338"),
    security_catalogue_rule!("jwt-alg-none", "JWT alg none", "347"),
    security_catalogue_rule!(
        "jwt-verify-missing-algorithms",
        "JWT verify missing algorithms allowlist",
        "347"
    ),
    security_catalogue_rule!("deprecated-cipher", "Deprecated cipher constructor", "327"),
    security_catalogue_rule!(
        "unsafe-buffer-alloc",
        "Unsafe Buffer allocation sink",
        "1188"
    ),
    security_catalogue_rule!(
        "unsafe-deserialization",
        "Unsafe deserialization sink",
        "502"
    ),
    security_catalogue_rule!(
        "angular-trusted-html",
        "Angular bypassSecurityTrust sink",
        "79"
    ),
    security_catalogue_rule!("nextjs-open-redirect", "Next.js open redirect sink", "601"),
    security_catalogue_rule!(
        "react-router-open-redirect",
        "React Router open redirect sink",
        "601"
    ),
    security_catalogue_rule!("remix-open-redirect", "Remix open redirect sink", "601"),
    security_catalogue_rule!("dom-document-write", "DOM document.write sink", "79"),
    security_catalogue_rule!("jquery-html", "jQuery .html() sink", "79"),
    security_catalogue_rule!(
        "route-send-file",
        "Route file-send path traversal sink",
        "22"
    ),
    security_catalogue_rule!("webview-injection", "WebView injected-script sink", "94"),
    security_catalogue_rule!("prototype-pollution", "Prototype pollution sink", "1321"),
    security_catalogue_rule!("zip-slip", "Archive path-traversal (zip-slip) sink", "22"),
    security_catalogue_rule!("nosql-injection", "NoSQL injection sink", "943"),
    security_catalogue_rule!("ssti", "Server-side template injection sink", "1336"),
    security_catalogue_rule!("xxe", "XML external entity (XXE) sink", "611"),
    security_catalogue_rule!("secret-pii-log", "Secret or PII logged", "532"),
    security_catalogue_rule!("xpath-injection", "XPath injection sink", "643"),
    security_catalogue_rule!(
        "llm-call-injection",
        "Untrusted input reaches an LLM call",
        "1427"
    ),
];

/// Build the `_meta` object for `fallow security --format json --explain`.
#[must_use]
pub fn security_meta() -> fallow_types::envelope::Meta {
    crate::security_meta(SECURITY_RULES.iter().map(|rule| crate::SecurityRuleMeta {
        id: rule.id,
        name: rule.name,
        description: rule.full,
        docs_path: rule.docs_path,
    }))
}

/// Build the `_meta` object for `fallow coverage setup --json --explain`.
#[must_use]
pub fn coverage_setup_meta() -> Value {
    crate::coverage_setup_meta()
}

/// Build the `_meta` object for `fallow coverage analyze --format json --explain`.
#[must_use]
pub fn coverage_analyze_meta() -> Value {
    crate::coverage_analyze_meta()
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "registry tests intentionally index fixture JSON"
)]
mod tests;
