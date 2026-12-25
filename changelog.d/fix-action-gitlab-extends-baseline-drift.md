### Fixed

- **GitHub Action and GitLab CI now detect config changes through `extends`, symlinks, rule packs, and plugins.** `fallow config show --resolved` now emits a path-independent `config_fingerprint` covering the complete resolved configuration, non-serialized rule defaults state, rule packs, and external plugins. The GitHub Action and GitLab CI template resolve and compare this fingerprint against a temporary worktree of the base commit, and fall back to a whole-project run when the configs differ or cannot be compared. (Closes [#7350](https://github.com/fallow-rs/fallow/issues/7350))
