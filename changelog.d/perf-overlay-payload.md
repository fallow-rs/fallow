### Performance

- **The Vitest adapter for `fallow mutation --reach-selection on` now sends the overlay as one NUL-separated string.** The Vitest setup file decodes this string only when a native `require` or `import` can match an entry. In cold runs on a public monorepo (GitHub-hosted runner), extra wall time over `off` dropped from +9.6 % to +7.3 % for 495 test files. For 673 test files, extra wall time dropped from +10.2 % to +9.1 %. Mutant statuses and public contracts do not change. (Refs [#5893](https://github.com/fallow-rs/fallow/issues/5893))
