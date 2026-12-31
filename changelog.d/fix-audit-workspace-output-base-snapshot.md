### Fixed

- **`fallow audit` keeps workspace build output aliases anchored in the base snapshot.**
  A `tsconfig.json` path alias can target a linked workspace package's ignored
  build output (for example `../types/dist/src/index.d.ts`). The base snapshot
  now maps that symlinked output path back into the snapshot before
  output-to-source resolution. `fallow audit` no longer reports existing
  findings in that package as introduced after an unrelated manifest change.
  The audit also no longer falls back to syntactic attribution in this case.
  (Closes [#8127](https://github.com/fallow-rs/fallow/issues/8127))
