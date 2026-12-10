### Added

- **The audit decision surface now emits a `public-api-contract` decision for changed public export signatures.** When type-aware signature comparison completes on both base and head for at least one published entry point and `deltas.public_api_changed` is non-empty, `extract_decision_surface` emits one grouped `public-api-contract` decision per change with neutral wording ("signature differs"). Runs without type-aware measurement or with no compared entry points omit the decision. (Closes [#6136](https://github.com/fallow-rs/fallow/issues/6136))
