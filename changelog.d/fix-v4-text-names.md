### Fixed

- **Human output of `constant-parameter` and `absent-component-prop` shows the callers on their own line.** The output contained the characters `\n` and not a line break.
- **`fallow config baselines prune` prints one period after the reason for a skipped baseline.**
- **Help and reference text uses the v4 names.** This applies to rule explanations, config and report schema descriptions, trace error help, editor settings and the GitHub Action input `save-baseline`.
- **The CI examples in the README and in the released skills use `fallow-rs/fallow@v4`.** The skills also state the correct source of the CLI version and the correct meaning of the Action output `findings`. The README states that only the Action input `version` selects an exact version.
