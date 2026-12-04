### Performance

- **A bare `fallow` run uses less peak memory.** When health shares the parse of the dead-code analysis, the duplication analysis now runs before the dead-code analysis. The tokens of the duplication analysis are then free before the dead-code analysis keeps its parsed modules for health. On a monorepo with 3,500 files, the peak RSS went from 424 MB to 374 MB. The output does not change. (Refs [#5771](https://github.com/fallow-rs/fallow/issues/5771))
