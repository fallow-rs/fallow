### Fixed

- Concurrent `fallow audit` runs on one repository (including linked worktrees sharing a Git common directory) now serialize `.git/worktrees` registration, deregistration, and forced removal through a repository-scoped advisory lock in `<git-common-dir>/fallow-worktrees.lock` instead of failing closed when overlapping `git worktree` admin mutations race (Closes [#5886](https://github.com/fallow-rs/fallow/issues/5886))
