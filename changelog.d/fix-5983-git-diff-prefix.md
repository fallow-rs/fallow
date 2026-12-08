### Fixed

- **`fallow mutation`, `fallow audit`, and `fallow security --gate new` now ignore custom diff prefixes in git config.** Before, git config keys such as `diff.mnemonicPrefix`, `diff.noprefix`, `diff.srcPrefix`, and `diff.dstPrefix` changed the `+++ b/<path>` diff header. The diff reader then found no files, so `fallow mutation` planned 0 mutants and reported a complete run. Now Fallow passes `--src-prefix=a/ --dst-prefix=b/` to tracked and untracked `git diff` commands. These options override all four config keys.
  (Closes [#5983](https://github.com/fallow-rs/fallow/issues/5983))
  Thanks [@ismoiliy98](https://github.com/ismoiliy98) for the report in [#5983](https://github.com/fallow-rs/fallow/issues/5983).
