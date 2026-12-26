### Fixed

- **`fallow health --min-score` no longer passes when a requested hotspot penalty misses full Git history.** When `--min-score` runs with `--hotspots`, `--targets`, `--trend`, or `--save-snapshot` outside a Git repository or in a shallow clone, the missing hotspot penalty (up to 10 points) can move the score below the limit. Fallow now reports `health-min-score` as `skipped` and exits with code 2 when the limit falls inside the unmeasured score range, and omits `hotspot_count`, `hotspot_top_pct_count`, and `penalties.hotspots` when no Git history was read.
