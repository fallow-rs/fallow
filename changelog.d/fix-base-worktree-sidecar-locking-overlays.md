### Fixed

- **Reusable audit base worktree sidecars now lock sweep seeding, publish atomically, and propagate overlay sync failures.** Owned and foreign cache sweeps acquire the per-entry worktree lock before seeding `.last-used` or `.size`, avoiding partial sidecars during active rebuilds. Sidecar writes publish via a `0o600` temp file with `sync_all` and `rename` while refusing untrusted or symlink targets. When overlay synchronization fails on a shared reusable cache, `fallow audit` falls back to a fresh non-reusable base worktree instead of reusing another checkout's overlays.
