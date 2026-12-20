### Fixed

- **GitHub Action scope resolution preserves empty three-dot diffs.** A successful empty three-dot diff (for example `changed-since: HEAD` on a full checkout) skips two-dot and GitHub API fallbacks. It no longer emits a false `[shallow-clone]` warning.
- **GitHub Action scoped job summaries describe only scoped results.** Scoped `health` and combined summaries no longer claim that health metrics cover the whole project.
- **Combined `github-summary` reports count actual health findings.** Combined summaries count split multi-rule complexity rows, invalid threshold overrides, styling findings, health-only prop-drilling chains, and static coverage gaps instead of `functions_above_threshold`. They also distinguish truncated or unlisted complexity runs, file-length violations, and failed gates on empty scopes, and use singular labels for one file or one function.
- **`action.yml` `artifacts-dir` documentation matches current behavior.** Removes the deleted `fallow-analysis-args.sh` reference. Notes that only current step outputs identify fresh reports and advises a unique directory per invocation.
