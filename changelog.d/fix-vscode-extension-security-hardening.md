### Security

- **Hardened VS Code extension binary resolution, Workspace Trust gates, and managed binary verification.**
  `fallow.lspPath` now uses `machine` scope and reads user settings (`globalValue`) only, ignoring workspace and folder overrides.
  `fallow.allowRemoteExtends` and `fallow.codeConfig` also read `globalValue` only and require a trusted workspace.
  Managed binary verification now requires both Ed25519 and ML-DSA-65 signatures even when `.fallow-version` is absent.
  `findBinaryInPath` skips relative `PATH` entries, non-file entries, and paths inside untrusted workspaces, and strips quotes on Windows.
  `fallow.setBaselineAtHead` requires a trusted workspace, scrubs `GIT_*` environment variables, and passes hardened Git flags.
  CLI analysis, fix, and license subprocesses share centralized case-insensitive environment scrubbing, and license commands run in the home directory with `FALLOW_CODE_CONFIG=deny`.
