### Fixed

- **Linked Git worktrees now share one `fallow audit` base-snapshot cache per scope, and binary assets materialize as 0-byte stubs.**
  Reusable snapshots key on the common Git directory and materialization scope, and `.last-used` records the common Git directory so sibling worktrees keep the cache alive.
  A sibling `.overlays` sidecar tracks applied host overlays (`node_modules`, `.nuxt`, `.astro`, `.svelte-kit`), clears stale overlays on each run, and removes Windows directory symlinks safely.
  Base `.fallow` caches now live in a sibling `.cache` directory outside the shared tree.
  Unregistered base snapshots stub known binary extensions and large (>1 MiB) NUL-byte binaries to 0 bytes, while `fallow audit --staged` keeps full bytes.
  The repository sweep now reclaims pre-upgrade per-worktree caches of sibling worktrees instead of keeping them as live foreign entries, thanks to [@rorybush](https://github.com/rorybush).
  (Closes [#5754](https://github.com/fallow-rs/fallow/issues/5754))
