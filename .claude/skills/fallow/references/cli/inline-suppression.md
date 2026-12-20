# Inline Suppression Comments

| Comment | Effect |
|---------|--------|
| `// fallow-ignore-next-line` | Suppress any finding on the next line |
| `// fallow-ignore-next-line unused-export` | Suppress specific rule |
| `// fallow-ignore-file` | Suppress all findings in a file |
| `// fallow-ignore-file unused-export` | Suppress specific rule file-wide |
| `// fallow-ignore-start code-duplication` ... `// fallow-ignore-end code-duplication` | Suppress clones only inside the range; a clone that reaches into it is cut at the border |

The `/* */`, JSDoc `/** */` and preserved `/*! */` block forms work the same way. In a multi-line JSDoc comment, the marker can start any ` * ` line. A next-line marker in a block comment applies to the line after the closing `*/`. In a block comment, a line that starts with the marker word is a marker only when each target before an optional `-- reason` is an finding kind or looks like one (lowercase words joined by `-`). A wrapped prose line such as ` * fallow-ignore-next-line is how you hide a finding.` is not a marker. A block comment must start its line, and a single-line block comment must end its line. For `fallow duplication` and for Vue, Svelte, Astro, MDX, HTML and CSS files, a multi-line block comment must open with `/*`, `/**` or `/*!` alone on its line, or with the marker on that line. Markup files also accept `<!-- fallow-ignore-next-line -->` on one line.

A range marker (`fallow-ignore-start`, `fallow-ignore-end`) must be on its own line and supports only `code-duplication`. The reason goes on the start marker. A range marker in a string or template literal does not count. `fallow duplication` reports a range marker with a problem (an end with no start, a nested start, a start with no end, no kind, another kind, or a marker that shares its line with code) as an `invalid-suppression-marker` finding with the cause in `details.problem`, and `fallow project suppressions` lists ranges with `level: "range"` and `end_line`.

When `typeAware.enabled` is active, dead-code analysis and `fallow project suppressions` refine suppressed `unused-class-member`, `unused-export`, `unused-type`, and `test-only-export` markers after unsuppressed candidates within the query budget. A marker becomes a stale suppression with `evidence: "type-aware"` and `auto_fixable: false` only when type-aware analysis proves every suppressed candidate under it is used or contract-preserved. `fallow project suppressions` runs only the dead-code stale pass and honors `--type-aware`, `--no-type-aware`, `--type-aware-project`, and `--type-aware-require`. Its `summary.stale_unchecked_kinds` array lists marker kinds in scope that the dead-code stale pass skips (such as `code-duplication`, `complexity`, or dependency kinds, where `fallow duplication` checks `code-duplication`) and core kinds where type-aware refinement degraded or hit query capacity for at least one group. It exits 2 on invalid input or a `--type-aware-require complete` failure.

## Valid Rule Tokens

`unused-file`, `unused-export`, `unused-type`, `unused-dependency`, `unused-dev-dependency`, `unused-enum-member`, `unused-class-member`, `unused-store-member`, `unresolved-import`, `unlisted-dependency`, `duplicate-export`, `circular-dependency`, `re-export-cycle`, `boundary-violation`, `policy-violation`, `unused-optional-dependency`, `type-only-dependency`, `test-only-dependency`, `code-duplication`
