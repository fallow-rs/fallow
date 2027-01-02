### Security

- **The npm launcher and `@fallow-cli/fallow-node` isolate companion packages and never execute companion JavaScript.** Both loaders enforce `installTree` parity on companion lookups so `NODE_PATH` cannot hijack `fallow-type-aware` or `fallow-similar-code`. They resolve the `@fallow-cli/fallow-similar-code-*` binary directly from package manifests and verify signatures and SHA-256 digests without loading scripts from `fallow-similar-code`. In Rust, `fallow-similar` verifies Ed25519 and ML-DSA-65 detached signatures on `adapterProviderPath` before starting the provider.
- **Lazy verification no longer stores sentinels inside `node_modules` and verifies Ed25519 on every run.** Sentinels now live only in user-private (`0700`) cache directories outside `node_modules`, reject relative paths and symlinks, require `mldsa65: "verified"`, and pair every cache hit with direct Ed25519 verification over the single-read binary buffer.
- **The npm launcher enforces exact platform-package version lockstep, single-read verification, and symlink rejection.** The wrapper refuses a platform package whose name or version disagrees with the `fallow` wrapper, rejects symlinked binaries, signatures, and manifests while keeping pnpm and Bun symlinked package directories working, and enforces HTTPS-only redirects plus a 2 MiB response cap on GitHub release digest fetches.

### Fixed

- **The npm launcher forwards `SIGINT`, `SIGTERM`, and `SIGHUP` to the child binary.** Replacing synchronous `execFileSync` with async `spawn` stops `fallow`, `fallow-lsp`, and `fallow-mcp` from leaving orphaned Rust processes on termination while preserving Bun non-blocking pipe safety and synchronous `--version` output.
- **Quoted Windows `PATH` entries resolve `node.exe` under Bun, and `fallow/vitest` caches plugins per `(planPath, coverage)` key.** Failed plugin loads are evicted from the cache so later calls can recover.
