### Added

- **The audit decision surface now raises a `public-api-contract` decision for changed public export signatures.** A type-aware run that fills `deltas.public_api_changed` adds one decision per change, with a `signal_key` prefix of `changed:`. The question says that the signature differs. It does not claim a breaking change, because a wider type can stay compatible. The decision anchors to the declaration line of the first changed export, as the type checker reports it, also for a re-exported alias. A `// fallow-ignore-next-line decision-surface` comment above that line suppresses the decision. `internal_consumer_count` counts the in-repo modules outside the diff that import the declaration file, also when only a dependency of that file changed. A run without type-aware analysis raises no such decision. (Closes [#6136](https://github.com/fallow-rs/fallow/issues/6136))

### Fixed

- **`fallow decision-surface` now reads the type-aware options.** Before, the command ignored `--type-aware`, `--no-type-aware`, `--type-aware-require` and `audit.typeAware`, rejected `--type-aware-project`, and used only `typeAware.enabled`. It now resolves them as `fallow audit` does. With `--type-aware-require`, an incomplete type-aware analysis now fails the command with the gate exit code, as it fails `fallow audit --brief`.
