### Fixed

- **Include unknown suppression tokens in `fallow project suppressions`.** Unknown
  suppression tokens now appear in the inventory with their spelling, line,
  scope, reason, and `kind_known: false`. They stay out of suppression matching
  and join scoped `summary.stale` counts by marker identity.
- **Disclose skipped off-by-default security rules in `summary.stale_unchecked_kinds`.**
  When `fallow project suppressions` skips stale checks for a security rule or
  security group that defaults to `off`, the scoped summary now lists that kind
  in `stale_unchecked_kinds`.
- **Separate `missing-suppression-reason` from `stale-suppression` in human output.**
  Human reports, summary tables, and footers now render missing suppression
  reasons under "Missing suppression reasons" instead of counting them under
  "Stale suppressions".
- **Emit strict JSON for `fallow migrate --dry-run --format json` and list all accepted `fallow security` formats in `--help`.**
  External config migration previews omit the `// Migrated from` comment header
  when `--format json` is set. `fallow security --help` now lists `human`,
  `json`, `sarif`, `codeclimate`, `github-annotations`, and `github-summary`.
