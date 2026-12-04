### Performance

- **The duplication analysis spends less time on one thread.** The prefilter that drops files without a repeated token sequence now runs on all cores. The check for symlinked clone instances now reads the state of each directory one time, not one time for each file in it. The output does not change. (Refs [#5793](https://github.com/fallow-rs/fallow/issues/5793))
