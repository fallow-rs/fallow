### Added

- **v4 rule names and per-code security config on v3.59.** Config files now
  accept the v4 complexity aliases (`high-cyclomatic-complexity`,
  `high-cognitive-complexity`, `high-crap-score`, `long-file`), the v4 security
  groups (`security-sinks`, `server-leaks`), all 50 individual security rule
  codes, and `security.candidates`. Explicit `off` under any v4 security code
  or group stays `off` on every command, including `fallow security`. Group
  settings never enable opt-in rules (`hardcoded-secret`, `secret-to-network`).
  Mixing legacy v3 and v4 security settings fails with exit code 2.
- **Security rule selection and per-code suppressions.** `fallow security` now
  accepts `--only-rules` and `--skip-rules` with rule codes and the
  `security-sinks` and `server-leaks` groups. Inline and file suppression
  comments accept `security-sinks`, `server-leaks`, and all 50 security rule
  codes.
- **`fallow migrate v4` migrates the security settings.** The migration
  rewrites `security.categories` into per-code `rules` entries. It removes a
  legacy top-level `"off"` on `security-sink` and
  `security-client-server-leak`. It rewrites the four complexity keys and
  both security group names, and keeps `coverage-gaps`. With
  `--preserve-v3-defaults`, the migration pins the v3 rule defaults without
  a pin on either security family. It then writes `security.candidates`, and
  creates `.fallowrc.json` when no config file exists.
