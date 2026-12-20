# `decision-surface`: Structural Decisions

Surface only the consequential structural decisions a change embeds (the apex of the review brief): a ranked, capped (3 to 5, default 4) set of coupling/boundary, public-API/contract, and dependency decisions, each framed as a judgment question with the routed expert to ask, plus a trade-off clause and the count of in-repo consumers that already depend on the anchor. Runs the same changed-code analysis as `fallow audit --brief` but emits only the decisions, separable and cheap. Always exits 0 (advisory, never a gate); every decision is suppressible with `// fallow-ignore`. Use `--base` / `--changed-since` to pick the comparison point, exactly like `fallow audit`.

```bash
fallow audit --decisions --base main
fallow audit --decisions --base main --format json --quiet
```

<!-- generated:flags:decision-surface:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--decisions` | `bool` | `false` | Report only the structural decisions in the change |
| `--max-decisions` | `string` | `4` | Limit the number of decisions to report (3 to 5) |

Common global flags for this command: [`--changed-since`](global-flags.md), [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--workspace`](global-flags.md), [`--root`](global-flags.md), [`--config`](global-flags.md).
<!-- generated:flags:decision-surface:end -->
