### Performance

- **Smaller CLI binary without JSON report regressions.** The hot JSON streaming
  writer and string serializer compile at `opt-level = 3` inside `fallow-types`,
  while cold report formatters in `fallow-output` compile at `opt-level = "z"`.
  All report formats keep byte-equal output.
