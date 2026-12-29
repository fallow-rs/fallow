### Security

- **The commit gate no longer runs repository Git hooks, filters, diff drivers, pagers, or promisor fetches.** During commit classification, the gate now disables repository hooks (including `post-index-change` and config-defined hooks), configured filter drivers, external diff and textconv helpers, pagers, and lazy promisor fetches so untrusted repository configuration cannot execute programs. In repositories with content-transforming clean filters such as Git LFS, a stat-dirty file now triggers the staged audit instead of running the filter.

### Fixed

- **The commit gate detects unstaged edits outside the current subdirectory when `diff.relative` is enabled.** Staged-content detection now ignores `diff.relative=true` so plain commits from a subdirectory still audit the staged index when files elsewhere in the repository differ.
