### Fixed

- **Worktree admin lock fails closed for non-regular paths across platforms.** `PermissionDenied` errors while opening `<git-common-dir>/fallow-worktrees.lock` now fall back to a read-only handle or unlocked execution only after `symlink_metadata` confirms the existing entry is a regular file, preventing directories on Windows or unreadable non-regular files on Unix from bypassing lock refusal.
