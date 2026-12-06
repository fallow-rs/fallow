### Security

- **Release verifiers now require ML-DSA-65 signatures without the `3.53.0` version-label exception.** Removed `MLDSA_REQUIRED_AFTER_VERSION` from the Rust, Zed, VS Code, and npm verifiers so an artifact cannot skip ML-DSA-65 verification by declaring a `3.53.0` or older version label. Every verifier now requires `<file>.mldsa65.sig` whenever the version is known (and the Zed extension requires it unconditionally). The GitHub Action still accepts a missing ML-DSA-65 signature only when the workflow explicitly sets the `version` input to a plain `major.minor.patch` version of `3.53.0` or older.
  (Closes [#5783](https://github.com/fallow-rs/fallow/issues/5783))
