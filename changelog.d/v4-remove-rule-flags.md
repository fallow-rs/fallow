### Breaking

- **Use lists to choose analyses and rules.** Use `--only-analyses` in place of `--only` and `--skip-analyses` in place of `--skip`. Combine rule codes or groups in one list. To exclude rules, use `--skip-rules`. Run `fallow migrate v4` to preview edits. To keep the v3 dependency checks, use `--only-rules unused-deps,misplaced-deps`.

| Old option | Replacement |
|---|---|
| `--unused-files` | `fallow dead-code --only-rules unused-file` |
| `--unused-exports` | `fallow dead-code --only-rules unused-export` |
| `--unused-deps` | `fallow dead-code --only-rules unused-deps` |
| `--misplaced-deps` | `fallow dead-code --only-rules misplaced-deps` |
| `--unused-types` | `fallow dead-code --only-rules unused-type` |
| `--private-type-leaks` | `fallow dead-code --only-rules private-type-leak` |
| `--deprecated-exports-in-use` | `fallow dead-code --only-rules deprecated-export-in-use` |
| `--unused-enum-members` | `fallow dead-code --only-rules unused-enum-member` |
| `--unused-class-members` | `fallow dead-code --only-rules unused-class-member` |
| `--unused-store-members` | `fallow dead-code --only-rules unused-store-member` |
| `--unused-namespace-members` | `fallow dead-code --only-rules unused-namespace-member` |
| `--unused-protected-class-members` | `fallow dead-code --only-rules unused-protected-class-member` |
| `--namespace-escapes` | `fallow dead-code --only-rules namespace-escape` |
| `--test-only-exports` | `fallow dead-code --only-rules test-only-export` |
| `--low-signal-tests` | `fallow dead-code --only-rules low-signal-test` |
| `--unprovided-injects` | `fallow dead-code --only-rules unprovided-inject` |
| `--unrendered-components` | `fallow dead-code --only-rules unrendered-component` |
| `--unused-component-props` | `fallow dead-code --only-rules unused-component-prop` |
| `--absent-component-props` | `fallow dead-code --only-rules absent-component-prop` |
| `--constant-parameters` | `fallow dead-code --only-rules constant-parameter` |
| `--unused-component-emits` | `fallow dead-code --only-rules unused-component-emit` |
| `--unused-component-inputs` | `fallow dead-code --only-rules unused-component-input` |
| `--unused-component-outputs` | `fallow dead-code --only-rules unused-component-output` |
| `--unused-svelte-events` | `fallow dead-code --only-rules unused-svelte-event` |
| `--unused-effect-layers` | `fallow dead-code --only-rules unused-effect-layer` |
| `--unused-tagged-errors` | `fallow dead-code --only-rules unused-tagged-error` |
| `--unproduced-catch-tags` | `fallow dead-code --only-rules unproduced-catch-tag` |
| `--unused-server-actions` | `fallow dead-code --only-rules unused-server-action` |
| `--unused-load-data-keys` | `fallow dead-code --only-rules unused-load-data-key` |
| `--unresolved-imports` | `fallow dead-code --only-rules unresolved-import` |
| `--unlisted-deps` | `fallow dead-code --only-rules unlisted-dependency` |
| `--unlisted-binaries` | `fallow dead-code --only-rules unlisted-binary` |
| `--duplicate-exports` | `fallow dead-code --only-rules duplicate-export` |
| `--duplicate-export-aliases` | `fallow dead-code --only-rules duplicate-export-alias` |
| `--circular-deps` | `fallow architecture --only-rules circular-dependency` |
| `--re-export-cycles` | `fallow architecture --only-rules re-export-cycle` |
| `--package-cycles` | `fallow architecture --only-rules package-cycle` |
| `--boundary-violations` | `fallow architecture --only-rules boundaries` |
| `--policy-violations` | `fallow architecture --only-rules policy-violation` |
| `--stale-suppressions` | `fallow dead-code --only-rules suppressions` |
| `--unused-catalog-entries` | `fallow dead-code --only-rules unused-catalog-entry` |
| `--empty-catalog-groups` | `fallow dead-code --only-rules empty-catalog-group` |
| `--unresolved-catalog-references` | `fallow dead-code --only-rules unresolved-catalog-reference` |
| `--unused-dependency-overrides` | `fallow dead-code --only-rules unused-dependency-override` |
| `--misconfigured-dependency-overrides` | `fallow dead-code --only-rules misconfigured-dependency-override` |
| `--cycles` | `fallow architecture --only-rules cycles` |
| `--policy` | `fallow architecture --only-rules policy-violation` |
| `--boundaries` | `fallow architecture --only-rules boundaries` |
