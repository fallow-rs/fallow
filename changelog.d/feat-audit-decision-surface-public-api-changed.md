### Added

- **The audit decision surface now raises a `public-api-contract` decision for changed public export signatures.** A type-aware run that fills `deltas.public_api_changed` adds one decision per change, with a `signal_key` prefix of `changed:`. The question says that the signature differs. It does not claim a breaking change, because a wider type can stay compatible. The decision anchors to the declaration line of the first changed export, so a `// fallow-ignore-next-line decision-surface` comment above that line suppresses it. `internal_consumer_count` counts the in-repo modules outside the diff that import the declaration file, also when only a dependency of that file changed. A run without type-aware analysis raises no such decision. (Closes [#6136](https://github.com/fallow-rs/fallow/issues/6136))

### Fixed

- **`fallow decision-surface` now reads the type-aware options.** Before, the command ignored `--type-aware`, `--no-type-aware`, `--type-aware-project`, `--type-aware-require` and `audit.typeAware`, and used only `typeAware.enabled`. It now resolves them as `fallow audit` does.
