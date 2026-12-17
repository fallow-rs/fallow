### Breaking

- **`fallow config show --resolved` exits 2 for invalid type-aware environment settings that the run reads.**
  The view shows the completeness policy in `settings.type_aware_require`
  and TypeScript project paths in `settings.type_aware_projects`, each with
  its source. Duplication ignores the type-aware variables.
  (Closes [#6890](https://github.com/fallow-rs/fallow/issues/6890))
