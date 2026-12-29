# `fix`: Auto-Remove Unused Code

Auto-removes unused exports, dependencies, enum members, and pnpm catalog entries.

## Flags

<!-- generated:flags:fix:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--dry-run` | `bool` | `false` | Preview planned edits without modifying files. For a fix that adds a config rule, the preview shows a unified diff of the config file. In JSON output, the fix entry holds this diff in `proposed_diff`. |
| `--plan` | `string` | - | Apply an approved JSON preview from --dry-run --format json. Use --plan - to read it from standard input. Repeat the scope and policy flags. A change to the plan stops all writes |
| `--restore-journal` | `bool` | `false` | Restore files from a pending fix journal left by an interrupted apply |
| `--discard-journal` | `bool` | `false` | Remove a pending fix journal without modifying workspace files |
| `--yes` | `bool` | `false` | Require an approved --plan, even at a terminal. The same rule applies to --force |
| `--no-create-config` | `bool` | `false` | Do not create a new config file if none exists. Recommended for pre-commit hooks, CI bots, and `fallow watch`. Source-file edits still apply. When no config file exists, fallow skips the duplicate-export config rules and gives a `skip_reason`. An existing config file still gets the rules. |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md).
<!-- generated:flags:fix:end -->

`--force` is an alias for `--yes`.

`fix` plans only the findings that `dead-code` reports with the same scope: the positional path, `--workspace`, `--changed-workspaces`, `--changed-since`, the package baselines of `workspaces.changedSince`, and a diff from `--diff-file`, `--diff-stdin` or `FALLOW_DIFF_FILE`. An unknown workspace or a `--changed-workspaces` ref that does not resolve exits with code 2. When `fix` receives a diff, a `--changed-since` ref or package baselines, the JSON report has `request_outcomes`. An entry with `status: "not-applied"` means that `fixes` covers more than the request, so read it before you approve the preview. The MCP fix tools read the diff from `FALLOW_DIFF_FILE` only.

## What gets fixed

- Unused value and type exports. Fallow removes the `export` keyword from declarations, including type aliases and interfaces. It can remove a whole enum when every member is unused. When a file loses its last import or export, the plan appends `export {};` to keep the file a module. Its `remove_export` entries carry `adds_module_marker: true`. Fallow removes unused names from single-line and multiline export lists. It keeps the layout and comments of the other names. If a local `export { ... }` list becomes empty, Fallow deletes the statement. When Fallow removes the last value re-export, it preserves module side effects. For example, it replaces `export { value } from "./origin";` with `import "./origin";` if the module still needs to load. The same rule applies to an `import` that only a removed export list uses. In a TypeScript file, Fallow deletes the statement when there is no module to load: the package has only type declarations, the source is a declaration file without a code file beside it, or each removed name is only a type. Fallow keeps the bare import when it cannot prove this. It does not read the old compiler options `importsNotUsedAsValues` and `preserveValueImports`.
- Unused dependencies (removed from `package.json`). Fallow keeps a dependency when an entry of the pnpm `patchedDependencies` has no installed package without it, because `pnpm install` then stops. The entry has `skip_reason: "low_confidence_off_graph"`, and its `help` names the patch to remove first. After a removal, the human output names the install command that updates the lockfile of pnpm, Yarn or Bun.
- Unused enum members (removed from the declaration). A kept member that counts on from a removed member gets an initializer with its old value, as in `Medium = 1`, so no kept value changes. When that old value is not a known integer (a computed initializer, or an ambient enum: a `declare enum`, an enum in a `declare` block, or an enum in a `.d.ts` file), the whole enum stays as it is. An auto-fixable member that has no safe edit gets a skip record.
- Unused pnpm catalog entries (removed from `pnpm-workspace.yaml` by line-aware deletion). Object-form entries are removed as one block. By default, fallow also removes a contiguous YAML comment block immediately above the entry when it clearly belongs to that entry; configure this with `fix.catalog.deletePrecedingComments` (`"auto"`, `"always"`, or `"never"`). Two escape hatches keep curated comments safe regardless of policy: a `# fallow-keep` marker on any line in the block preserves it, and the `auto` policy additionally preserves section-banner blocks whose body starts with three or more `=`, `-`, `*`, `_`, `~`, `+`, or `#` characters (e.g. `# === React 18 production pins ===`). Other comments and stylistic choices are preserved. When the last entry of a catalog group is removed, the header is rewritten to `catalog: {}` / `<name>: {}` so pnpm doesn't reject the resulting null value. Entries with non-empty `hardcoded_consumers` are skipped to avoid breaking `pnpm install`; the skip is surfaced in the JSON fix output as `{"type": "remove_catalog_entry", "applied": false, "skipped": true, "skip_reason": "hardcoded_consumers", "consumers": [...]}`. The JSON action carries both `line` (first deleted line, the leading comment when policy absorbs one) and `entry_line` (the catalog entry's original 1-based line); use `entry_line` as a stable anchor across policy changes. After a successful catalog edit the CLI emits a one-line `Run pnpm install to refresh pnpm-lock.yaml` reminder, and the human stderr summary appends `(+M catalog comment lines)` to the fixed-finding count when comment lines were absorbed. The JSON envelope carries a top-level `"skipped"` count alongside `"total_fixed"` for partial-fix gating.
- Duplicate exports (appends an `ignoreExports` rule to your fallow config file). Fallow plans rules only for duplicates that remain after the source edits. Each rule lists the duplicate export names of its file, not `"*"`, so other unused exports of the file are still findings. Names for a file that has a rule in that config go into that rule. An export with the literal name `*` gets no rule. Fallow escapes glob characters in the paths. When the config is above the analysis root, paths are relative to the config directory. The edit includes `config_above_root: true` and `config_root`. Other configs use the analysis root. When no fallow config file exists, `.fallowrc.json` is created using the same scaffolding `fallow init` would emit (framework detection, `$schema`, `entry`, `ignorePatterns`, etc.) and the rules are layered on top. Inside a monorepo subpackage (`pnpm-workspace.yaml`, `package.json#workspaces`, `turbo.json`, `lerna.json`, or `rush.json` above the invocation directory) the create-fallback refuses to fire and emits `skip_reason: "monorepo_subpackage"` with a relative `workspace_root` path pointing at the workspace root. When the fallow config file is a symbolic link that resolves outside the project scope base (the git top level of the root), the config-add path does not write through it and emits `skip_reason: "config_link_outside_scope"`. The applied entry carries `created_files: [".fallowrc.json"]` so consumers can detect file-creation side effects programmatically.

A comment that applies to the next line only (`@ts-ignore`, `@ts-expect-error`, `eslint-disable-next-line`, `oxlint-disable-next-line`, `biome-ignore` or `fallow-ignore-next-line`) goes with the removed statement. Fallow does not rewrite an export list below `@ts-expect-error`, because the shorter list can have no error.

## Approval for unattended fixes

Save the complete JSON preview in a trusted file. It can contain source text. Review the `fixes` and the byte replacements in `plan.files`. The offsets refer to the original bytes. A new file has `content_hash: "missing"`. Existing files have SHA-256 hashes.

After approval, repeat the scope and policy flags with `--plan <FILE>`. Fallow computes the edits again. If the finding ids, policy, file contents, targets or edits differ, Fallow exits with code 2 before it writes any fix. Get approval for a new preview. Both `--yes` and `--force` require a plan in every terminal. Without a plan they exit with code 2. A person at a terminal can omit both flags and confirm at the prompt.

To read an approved preview from standard input, run `fallow fix --plan - < plan.json`. The same 64 MiB limit applies to a file and to standard input. Use `--diff-file <FILE>` if a diff also scopes the edits.

After writes, `recheck.remaining` lists the original ids still in the report. An id in `recheck.hidden` still occurs under the original policy but the new report excludes it. An id in `recheck.absent` no longer occurs under the original policy.

## On-disk drift protection

`fallow fix` captures every parsed source file's xxh3 content hash during the in-process analysis and recomputes it at fix time. Files whose hash drifted between analysis and write (parallel editor save, CI rebase, concurrent tool) are skipped with `{"type": "skipped", "path": "...", "skipped": true, "skip_reason": "content_changed"}` in the JSON output and `Skipping <path>: file content changed since fallow dead-code ran. Re-run fallow fix to refresh the analysis first.` on stderr (gated on non-quiet). A run with any content-changed skip exits with code 2 so CI does not treat the partial run as a clean no-op. The JSON envelope's top-level `skipped_content_changed: number` is always present and disjoint from `skipped` (which includes catalog guards and skipped edits without a dedicated counter). Per-file writes are batched: each rewrite is staged to a sibling temp file, and the orchestrator promotes the batch only after every stage succeeds. A stage failure leaves every target file at its original content. Hash precondition covers source files (TS, JS, Vue, Svelte, Astro, MDX); `package.json` and `pnpm-workspace.yaml` are not in the captured hash map because the extract layer does not parse them, but the dep and catalog fixers re-parse those files at fix time as the natural safety net.

## Low-confidence removals

Issue #602: `fallow fix` withholds removals when the consumer may be invisible to static analysis, because stripping a real export breaks `tsc` and the build. Three cases are skipped:

- **Off-graph consumer directories.** The file is under any of `__mocks__`, `__fixtures__`, `fixtures`, `e2e`, `e2e-tests`, `cypress`, `playwright`, `examples`, `evals`, `golden` (matched on any path segment). Catches Vitest mock aliases, off-workspace e2e suites, and fixture / golden harnesses. Plain `test` / `tests` / `__tests__` are deliberately NOT on the list, so genuinely-dead test helpers still auto-remove.
- **Files with an unresolved import.** The file itself imports something fallow could not resolve, so its local usage graph is incomplete.
- **Findings a file the run never fully analyzed could have distorted.** The dead-code finding carries `reachability_caveats`, meaning some source file was skipped before it was read, could not be read, or did not parse cleanly, so the import that would have credited the export or the package may never have been seen. A file over the per-file size limit is the case that fires at default settings: its first line can import the very module now reported unused. This case also covers `remove-dependency`, the most destructive write `fallow fix` performs: a package is reported unused only when no module imports its specifier, and an unread file hides exactly that import. Resolve the files named in `workspace_diagnostics[]`, then re-run.

JSON output carries `{"type": "skipped", "path": "...", "skipped": true, "skip_reason": "low_confidence_off_graph"}` (or `"low_confidence_unresolved_imports"`, or `"low_confidence_incomplete_analysis"`) plus a top-level counter `skipped_low_confidence_exports: number` (always present), disjoint from `skipped`. A withheld `remove_dependency` entry keeps its own shape (`type`, `package`, `location`, `file`) with `applied: false`, `skipped: true`, the same `skip_reason`, and is counted by the sibling `skipped_low_confidence_dependencies: number`. Those entries also repeat the finding's `reachability_caveats` token array, so gate on that rather than on the reason string. For `low_confidence_incomplete_analysis`, the top-level `incomplete_analysis_diagnostics` array names each path that the run did not fully analyze and the `action` that unblocks the fix (for example `!.claude/**` in `ignorePatterns`); it is omitted when no fix is held back for this reason. Unlike the drift and encoding skips this is INTENTIONAL and does NOT change the exit code; the finding stays reported by `fallow dead-code` for manual review. High-confidence exports in normal source files are removed unchanged. The AI agent should report kept exports and packages to the user and let them decide whether the finding is truly unused before removing it by hand.

## Exports that a kept re-export names

`fallow fix` never removes the `export` of a declaration while a re-export that the run keeps still names it, because the type check of the fixed code then fails (TS2459). A re-export stays when `fix` does not remove it: for example, the file is skipped as low confidence, `ignoreExports` hides its names, the positional path scope excludes it, or the list statement has no safe text edit. Each withheld removal is a `remove_export` entry with `applied: false`, `skipped: true` and `skip_reason: "kept_re_export"`, counted by the top-level `skipped_kept_re_exports: number` (always present), disjoint from `skipped`. Remove the re-export first, then run `fallow fix` again. This is intentional and does not change the exit code.

Limit: the check reads the re-exports from the module graph. A file that `ignorePatterns` excludes is not in the graph, so a re-export in such a file cannot hold a removal back. When an ignored file re-exports project code, run the type check after `fallow fix`.

## Exports that a file imports without a use

The analysis does not count an import binding that its file never reads as a use, so `import { A } from './lib'` with no read of `A` leaves the export of `A` unused. When `fallow fix` removes that export, it also removes the binding from the import, or the full import declaration when no binding is left. Otherwise the kept import fails the type check (TS2459). The human `--dry-run` preview shows each such edit as `Would remove import from <path>:<line>`. The same rule applies to an import whose only use is an `export { A }` list that `fix` changes. When `fix` cannot remove the binding, it keeps the export: for example, the import shares a line with other code, the importing file is a Vue, Svelte or Astro file, or the file changed after the analysis. It also keeps the export when the removal can change which modules a TypeScript file loads. For example, `import { type A } from './lib'` has no other binding, or `import { a, type B } from './lib'` keeps only `B`. In an `export { A }` list, the kept name has its own entry. Each kept export is a `remove_export` entry with `applied: false`, `skipped: true` and `skip_reason: "kept_import"`, counted by the top-level `skipped_kept_imports: number` (always present), disjoint from `skipped`. Remove the import, and each `export { A }` entry that uses it, by hand. Then run `fallow fix` again. This is intentional and does not change the exit code.

`fallow fix` also keeps an export that a hidden import needs, with the same `skip_reason: "kept_import"`. An unreachable file can read the export, for example when `unused-file` is off or with `--show-cascade`. An import that does not resolve can also name the export, for example `import { pad } from "@/format"` with a broken `tsconfig.json`. The `help` of the entry names the file. Other unused exports of the same source file stay removable. When a file has an unresolved import, `fix` keeps all its exports, also when a rule severity, a suppression comment or a diff hides the finding. An entry of `ignoreUnresolvedImports` lifts this limit for the file.

## Declarations that export more than one name

One `export` keyword can export several names: `export const { a, b } = x;`, `export const [a, b] = x;` or `export const a = 1, b = 2;`. `fallow fix` removes that keyword only when every name of the declaration is unused. While one name is in use or kept, each unused name of the declaration is a `remove_export` entry with `applied: false`, `skipped: true` and `skip_reason: "shared_declaration_in_use"`, counted by the top-level `skipped_shared_declarations: number` (always present), disjoint from `skipped`. `fix` does not split the declaration, because a split evaluates the initializer twice and changes the value of a rest element. Move each unused name to a declaration without `export` by hand. This is intentional and does not change the exit code.

## Post-edit check

Before `fallow fix` writes a file, it applies the planned edits to the text and checks the result. It keeps an edit only when:

- the edited file still parses;
- each kept class member and enum member stays, in the same order;
- each kept enum member keeps its constant value;
- each name that the code uses still has a declaration or an import;
- no import stays whose name only a removed export list used;
- declarations that TypeScript merges (function overloads, a class with its interface or namespace, a function with its namespace) stay all exported or all local;
- each removed export is an unused export, and no kept re-export or import names it.

An edit that fails this check leaves the source unchanged. Its JSON entry has `applied: false`, `skipped: true`, `skip_reason: "post_edit_check"` and the reason in `help`. The human output explains why it kept the code at `<path>:<line>` on stderr, and no `Would remove` or `Removed` line for that edit. The finding stays in the next report. The editor quick fix and the `suggestion` blocks of the GitHub and GitLab review comments use the same check. A one-line suggestion cannot append a separate module marker, so the review comment omits that suggestion.

## Reading skip records

For an auto-fixable export, class member or enum member, check `fixes` for a planned edit or a skip record. A whole-file skip covers all findings in the file. A whole-enum removal covers its members. When no safe edit exists, the record carries `skip_reason: "no_safe_edit"` and `help`. Both this reason and `post_edit_check` count toward `skipped`.

## Generated files

`fallow fix` does not remove an unused export, enum member or class member in a generated file, because the generator writes the file again on its next run. A file is generated when its path has a `generated` or `__generated__` folder or a `.generated.` or `.gen.` name part, or when its leading comment has `@generated`, or names the generator together with "do not edit" (`// Generated by <tool>. Do not edit.`). The file is a `{"type": "skipped", "path": "...", "skipped": true, "skip_reason": "generated_source"}` entry with a `help` text. This is intentional and does not change the exit code, and the entry is not counted in `skipped`. Change the input of the generator, or add the file to `ignoreExports`. In the JSON of `fallow dead-code`, an unused export or unused type in such a file has `auto_fixable: false` on its `remove-export` action, no `suppress-line` action, and an `add-to-config` action with the `ignoreExports` rule for the file. An unused export in a shadcn/ui folder (the `ui` alias of a `components.json` with the shadcn/ui schema) has the same kind of `add-to-config` action, with a rule for the folder. The human report prints one hint with the config entry for each group of 3 findings or more.

## Exports, enum members and dependencies that test-side files use

`fallow fix --production` does not remove an unused export that a reachable test, story, fixture or bench file, a `production.ignore` file, or a file that only a support entry seeds imports, because the removal breaks that import. The export is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "test_importers"` and `help`, counted by the top-level `skipped_test_importers: number` (always present), disjoint from `skipped`. This is intentional and does not change the exit code. In the JSON of `fallow dead-code --production`, such an `unused-export` or `unused-type` finding keeps `remove-export` as its first action, with `auto_fixable: false` and the reason in `note`, and has a `test_importers` object: `files` (up to 5 root-relative paths) and `remaining` (the number of other importing files). Change or remove the import first, or keep the export.

The same rule keeps two other kinds of unused code, with the same `skip_reason` and the same counter:

- An unused enum member that such a file reads is a `remove_enum_member` entry. A read of the whole enum, such as `Object.values(Kind)` or a class field `kinds = Kind`, keeps each member. An import of the enum without a read of a member does not keep that member.
- An unused dependency that such a file imports is a `remove_dependency` entry. Only the `package.json` that supplies the package to the importing file keeps it. Move the package to `devDependencies`, or change or remove the import first.

The `unused-enum-member`, `unused-dependency`, `unused-dev-dependency` and `unused-optional-dependency` findings of `fallow dead-code --production` have the same `test_importers` object, and the removal action has `auto_fixable: false`.

## File encoding contract

`fallow fix` is UTF-8 only. Two encoding shapes that previously caused silent corruption are handled explicitly (issue #475):

- **UTF-8 BOM round-trip.** Files with a leading UTF-8 byte-order mark (`EF BB BF`, common on Windows-authored TypeScript) are read with the BOM stripped before line-offset computation and parsing, so reported line numbers do not shift by the BOM codepoint, and the BOM is re-prepended on write so the file's encoding is preserved on round-trip. fallow neither adds nor removes a BOM; if your input has one, the output has one.

- **Mixed CRLF / LF rejection.** Files containing both `\r\n` and bare-LF line endings (common after cross-platform edits without `core.autocrlf`), or a bare `\r` line ending, are skipped instead of silently rewritten to the wrong offsets. The stderr message names the remediation: `Skipping <path>: file has mixed CRLF/LF line endings or a bare CR line ending. Normalize it, then re-run fallow fix.`. JSON output carries `{"type": "skipped", "path": "...", "skipped": true, "skip_reason": "mixed_line_endings"}` plus a top-level counter `skipped_mixed_line_endings: number` (always present) disjoint from `skipped_content_changed`. Any non-zero mixed-EOL count exits the run with code 2.

  **The skip is NOT self-healing**. Re-running `fallow fix` produces the same skip; the AI agent or user must run `dos2unix <path>` (or set `git config core.autocrlf input` and re-checkout) before fallow can act on the file. When the same file carries findings for multiple fixers (e.g. an unused export AND an unused enum member), the skip is reported once per file, not once per fixer.

## Examples

```bash
# Preview changes
fallow fix --dry-run --format json --quiet > plan.json

# Review the plan and obtain approval before application.
fallow fix --plan plan.json --format json --quiet
```
