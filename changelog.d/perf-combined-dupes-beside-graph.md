### Performance

- **A bare `fallow` run runs the duplication analysis beside the dead-code graph.** When health shares the parse, the duplication analysis now runs on a helper thread while the dead-code analysis builds its module graph and runs its detectors. On three monorepos, the extra time of a bare run over `fallow dead-code` went down by 22% to 40%. The peak memory of a bare run can go up, because the duplication tokens stay in memory during the graph build. The output does not change. `--performance` marks the duplication stage as concurrent.
