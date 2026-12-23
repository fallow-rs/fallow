### Breaking

- **Some functions get a higher complexity value or another name, so a gate or a baseline can report them after the upgrade.** Three corrections cause this. Your code did not change.
  - **Cyclomatic complexity counts each `?.`.** Version 3 counted at most one for each chain, and only when the last access or call was optional. `a?.b?.c?.d?.e` now adds 4 in place of 1, and `a?.b.c` adds 1 in place of 0. CRAP scores rise with this value.
  - **A method or class field below a decorator with a function or an object keeps its name.** Version 3 reported `recipes` in `@Query(() => [Recipe]) recipes() {}` as `<anonymous>`. Two such methods in one file now have different identities in a baseline.
  - **Cognitive complexity counts each sequence of `&&`, `||` and `??` on its own.** `a && !(b && c)` now adds 2 in place of 1. The value can also fall: `a && b && (c && d)` adds 1 in place of 2. In a component template, `a && f(x) && b` also adds 1 in place of 2.

  Check these points after the upgrade:

  - A function can exceed `health.maxCyclomatic`, `health.maxCognitive` or `health.maxCrap` for the first time. The default severity of these rules is `warn`. With severity `error`, they can fail `fallow health` and `fallow audit`.
  - If you use a saved health baseline, review the new findings and run `fallow health --save-baseline <path>` with version 4. `fallow migrate v4` prints a note when the baseline has a function name that changed.
  - If you use `--min-score` or `health.thresholdOverrides`, compare the limits with a new run. The health score can go down. It has formula version 5, so `--trend` shows no score change between a snapshot from version 3 and a new run.

  (Closes [#7387](https://github.com/fallow-rs/fallow/issues/7387), [#7416](https://github.com/fallow-rs/fallow/issues/7416))
