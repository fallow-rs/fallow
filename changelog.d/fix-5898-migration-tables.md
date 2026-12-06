### Fixed

- **A `tsrs -p <project>` or `tsrs -b <project>` package script now makes the files of that project entry points, as `tsc` and `tsgo` do.** Before, fallow reported a type test that only a `tsrs` project checks as an unused file.
- **`fallow migrate` now recognizes every plugin key and issue type of the current source config schema.** Before, a section such as `tsrs`, `electron-forge`, `supabase` or `mastra` gave the warning for an unknown config key. Now the migration reports each section as auto-detected or as a plugin with no fallow equivalent. The issue types `catalog` and `catalogReferences` now map to `unused-catalog-entries` and `unresolved-catalog-references`. The issue type `subpaths` and the key `includeSubpathExports` now give the warning "no fallow equivalent".
  (Closes [#5898](https://github.com/fallow-rs/fallow/issues/5898))
  Thanks [@VariableVince](https://github.com/VariableVince) for the report in [#5898](https://github.com/fallow-rs/fallow/issues/5898).
