### Performance

- **A bare `fallow` run spends less time on one thread after the analyses.** The health targets, the JSON report and the impact record each compute the clone group fingerprints. Each step now computes them on all cores. A helper thread now frees the parsed modules after the health analysis, so the report thread does not wait for it. On a monorepo with 3,500 files, a bare run took about 30 ms less. The output does not change.
