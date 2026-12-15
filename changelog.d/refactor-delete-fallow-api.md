### Breaking

- **Remove the `fallow-api` crate.** Use `fallow_engine::programmatic` for
  typed analysis and `fallow_output` for reports. Use `fallow_type_aware`
  for the TypeScript client and `fallow_similar` for the similar-code client.
  Enable the `mutation` feature of `fallow-type-aware` to run mutation tests.
  The `fallow-api` crate enabled release signature verification by default.
  The `fallow-similar` crate leaves it off by default. Enable its
  `release-signatures` feature to verify the provider that
  `FALLOW_SIMILAR_CODE_PROVIDER` specifies.
