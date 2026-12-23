# `flags`: Feature Flag Detection

Detects feature flag patterns in the codebase. Identifies environment variable flags (`process.env.FEATURE_*`), SDK calls from common providers (LaunchDarkly, Statsig, Unleash, GrowthBook, Split, PostHog, Vercel Flags, ConfigCat, Flagsmith, Optimizely, Eppo), and config object patterns (opt-in). Reports flag locations, detection confidence, and cross-references with dead code findings.

## Flags

<!-- generated:flags:flags:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--retirement` | `bool` | `false` | Include a retirement report listing each flag and the reasons it can be retired. Advisory only; modifies nothing |
| `--reason` | `single-read-site\|test-only\|literal-constant\|identical-branches\|empty-branch\|guards-dead-code\|defined-never-read\|fully-rolled-out\|archived-in-vendor\|missing-in-vendor\|vendor-only` | - | Keep only retirement rows matching this reason code (repeatable) |
| `--sort` | `age\|sites\|name` | `age` | Sort order for retirement rows |
| `--flag-age` | `blame\|pickaxe\|off` | `blame` | How to measure flag age: `blame` (fast lower bound), `pickaxe` (first commit adding the name, slower), or `off` |
| `--min-age` | `string` | - | Keep only retirement rows for flags at least this many days old |
| `--flag-state` | `string` | - | Path to an offline vendor flag export JSON file, enabling `fully-rolled-out`, `archived-in-vendor`, `missing-in-vendor`, and `vendor-only` reasons |
| `--top` | `string` | - | Show only the top N flags |
| `--max-flag-age` | `string` | - | Exit with code 1 if any flag in scope is older than this many days. Requires `--retirement`, and a `--flag-age` other than `off` |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--workspace`](global-flags.md).
<!-- generated:flags:flags:end -->
## Examples

```bash
# Detect all feature flags with JSON output
fallow flags --format json --quiet

# Top 10 flags
fallow flags --format json --quiet --top 10

# Flags at least 90 days old, oldest first. A row with an empty
# `reasons` array is not a retirement candidate.
fallow flags --retirement --min-age 90 --format json --quiet

# Single workspace package
fallow flags --format json --quiet --workspace my-package
```

## JSON Output Structure

```json
{
  "kind": "feature-flags",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.0.0-rc.1",
  "elapsed_ms": 116,
  "feature_flags": [],
  "total_flags": 0
}
```
