### Fixed

- **SARIF URIs percent-encode path segments per RFC 3986.** All SARIF producers encode `%`, `#`, `?`, spaces, brackets, `;`, `:`, and non-ASCII UTF-8 bytes in file paths while keeping `/` separators. CodeClimate and Git paths stay unchanged. CODEOWNERS matching decodes RFC 3986 URIs once, and the Action SARIF rebase helper keeps empty prefixes, non-empty prefixes, and related locations single-encoded.
- **`fallow report --from` replays saved `audit-brief` envelopes.** Saved `kind: "audit-brief"` envelopes validate `kind`, `command`, `triage`, `graph_facts`, `partition`, and schema strictly, preserve `diff_risk` and `type-aware` gate failures, and render supported CI formats (`sarif`, `codeclimate`, `github-summary`, `github-annotations`, `pr-comment`, and `review`).
