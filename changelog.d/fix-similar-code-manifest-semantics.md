### Fixed

- **`fallow similar-code` accepts installed model files across protocol and embedding-semantics upgrades.** `inspect_cache` ignores `protocol_version` and `embedding_semantics_version` in `manifest.json` while continuing to verify model revision and artifact SHA-256 digests on every call. (Closes [#7758](https://github.com/fallow-rs/fallow/issues/7758))
