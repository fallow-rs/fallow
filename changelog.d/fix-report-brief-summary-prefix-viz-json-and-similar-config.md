### Fixed

- **`fallow report --from` accepts high-risk `audit --brief` envelopes.**
  The validator now accepts the canonical `deep_dive` review effort value and keeps `deep-dive` as a compatibility alias.
- **Security CodeClimate findings keep unique fingerprints on the same line.**
  The CodeClimate fingerprint hash now includes the column and finding identifier for security findings.
- **`github-summary` applies `--report-path-prefix` to visible table labels.**
  Project-relative paths in summary tables now include the configured prefix once without double-prefixing link URLs or changing absolute-path guards.
- **`fallow viz --format json` emits JSON errors for write failures.**
  Directory targets and in-project symlinks now return the JSON error envelope on stdout with exit code 2 for `html`, `dot`, and `mermaid`.
- **`similarCode` configuration rejects positional arrays.**
  Configuration parsing now requires a map or object for `similarCode` instead of accepting JSON or TOML arrays.
