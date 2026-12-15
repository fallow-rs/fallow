# Rust review: subsystem checks

Each check below applies only when the diff meets its condition. Skip a
check whose condition does not apply.

## Glob matching on user patterns

Use when: the diff calls `GlobSet::is_match()` or `GlobMatcher::is_match()`
with a user pattern (`ignorePatterns`, `health.ignore`, `duplication.ignore`,
`overrides.files`, or boundary zone patterns).

User patterns are relative, for example `src/generated/**`. Walker entries and
graph paths are absolute. Match against the path with the project root
removed: `path.strip_prefix(&config.root).unwrap_or(path)`. Without this, a
pattern without a `**/` prefix never matches.

## Line endings in extraction regexes

Use when: the diff adds or changes a regex in `crates/extract/` that matches a
line boundary.

Use `\r?\n`, not `\n`. Windows CI checks out files with CRLF line endings, and
an `\n`-only pattern does not match there. The SFC, Astro frontmatter, MDX,
and HTML extractors use such regexes.

## Decorator-based credit

Use when: the diff credits an export, sets a flag, or skips a check because of
a class decorator (for example `@customElement`, `@Component`, `@Injectable`,
`@Controller`, `@Entity`).

- Gate the credit on an import whose `source` is the module of the framework
  (for example `lit/decorators.js`, `@angular/core`, `@nestjs/common`, or
  `typeorm`).
- Compare both sides: `ImportInfo.local_name` equals the callee name, and the
  imported name is the canonical decorator name or a namespace import.
- Follow aliased imports (`import { customElement as ce }`) and namespace
  calls (`@decorators.customElement('x')`) through the local binding.
- Add a negative fixture: a local function with the same name decorates a
  class, and the export stays reported as unused.

A match on the callee name alone credits any local function with that name.
This gives a false negative on unused exports. `extract_angular_inject_target`
shows the correct gate for the `inject` callee.

## Node builtin import gates

Use when: the diff gates a callee on an import from a Node builtin, for example
`register` from `node:module`.

When Node resolves the builtin without the prefix, accept both `node:M` and
the bare `M`, and use one helper that checks both sources. Some builtins
exist only with the prefix, for example `node:test`, `node:sqlite`, and
`node:sea`. For those, accept only `node:M`: a bare `test` is an npm package.
`is_builtin_module` in `crates/core/src/analyze/predicates/import.rs` holds
the list.

## Plugin discovery phases

Use when: the diff changes plugin registry path rules
(`crates/core/src/plugins/registry/`) or workspace bucketing
(`bucket_files_by_workspace` in `crates/core/src/lib.rs`).

- List the discovery phases: dependency activation, static patterns, the
  `relative_files` matcher, and the filesystem fallback. Name the phases that
  the change affects.
- Write a test where only the changed phase can find the config file. A
  sibling phase can cover the same file and hide a regression.
- A globset literal or brace pattern can match a basename across path
  components. Check this with a probe, not from memory.

## Project root rebinding

Use when: a fix resolves a relative path against a `project_root` value, and a
caller runs the pipeline again with a different root (for example the base
worktree of `audit --base`).

Make the path absolute at the outer public entry point, before the recursion.
Otherwise the inner run resolves the path against the wrong root. Test with a
working directory, a `--root`, and a base worktree that all differ.

## Attribution surfaces of a new issue type

Use when: the diff adds an issue type whose finding has a path.

The new array must appear in each of these places:

1. `retain_in_scope` in `crates/engine/src/result_scope.rs`. It anchors the
   array for the changed-file, diff, and workspace scopes.
2. `apply_rule_severities` in `crates/engine/src/dead_code.rs`, in the
   per-file override branch and in the base branch.
3. A `RuleSeverity` implementation in `crates/engine/src/effective_severity.rs`.
   The exit code, the CI format severities, and the audit ledger read it.
4. `dead_code_keys`, `retain_introduced_dead_code`, and
   `annotate_dead_code_json` in `crates/engine/src/audit/audit_keys.rs`.

A missing place is a `BLOCK`. The audit count comes from `dead_code_keys`
alone, so it can look correct while the findings array is empty and the
`introduced` field is missing. Check each place with a search for the new
field name:

```bash
for file in crates/engine/src/result_scope.rs crates/engine/src/dead_code.rs \
  crates/engine/src/effective_severity.rs crates/engine/src/audit/audit_keys.rs; do
  grep -nE "<new_field_name>" "$file" || echo "missing in $file"
done
```

Store the `path` of the finding as an absolute path. Strip the root only in
JSON serialization, with `#[serde(serialize_with = "serde_path::serialize")]`.

## Plugin enablers in fixtures

Use when: the fix lives in code that runs only for an active plugin, for
example `Plugin::resolve_config`, `Plugin::path_aliases`, or
`Plugin::config_patterns`.

The `package.json` of the fixture must list the enabler dependency of that
plugin (for example `typescript`, `vite`, `vitest`, `next`, or
`@angular/core`). Without it, the plugin does not run, and the test passes on
the old code. Run the test without the fix and confirm that it fails.
