### Added

- **`fallow coverage upload-inventory` now uploads per-file CODEOWNERS owner counts.** When a project defines a CODEOWNERS file (configured via `codeowners` or auto-discovered from `CODEOWNERS`, `.github/CODEOWNERS`, `.gitlab/CODEOWNERS`, or `docs/CODEOWNERS`), the upload includes an optional `ownershipByPath` map with `{ "ownerCount": N }` for each owned inventory file. Unowned files, ownerless rules, and GitLab negation matches are omitted, and no owner names or email addresses are sent.

### Fixed

- **CODEOWNERS parsing now strips inline `#` comments, deduplicates owners, and honors ownerless rules.** Inline `#` comments after owners are no longer counted as owners, duplicate owners on a rule or section header are counted once (ASCII case-insensitive), and an ownerless pattern (such as `/apps/github`) clears ownership inherited from earlier rules.
